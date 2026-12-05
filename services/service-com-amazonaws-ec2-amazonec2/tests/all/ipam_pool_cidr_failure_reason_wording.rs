// SPDX-License-Identifier: CC0-1.0

//! The WORDING an IPAM pool CIDR's `failureReason` carries once a provision the parent pool had
//! no free space for has settled — driven over `ec2Query` (README.md / OPERATIONS.md "Wire
//! protocol").
//!
//! One rule: the message beside a pool CIDR's failure code is the SERVICE's own fixed sentence
//! for that failure class, so every failure of the class reads the same — nothing of the request
//! and nothing of the store (no pool id, no size asked for) is interpolated into it, and the
//! values that do vary are reported by the record's own members (`netmaskLength`, `cidr`,
//! `ipamPoolCidrId`) rather than by the prose. `GetIpamPoolCidrs` reports that text verbatim,
//! which is also what makes the `failure-reason-message` filter select by it.
//!
//! The rows sweep what the rule generalises over: the address family, the source pool's own
//! space, and every size that pool holds no free block of — including the published lower bound
//! of a netmask length and the one size that DOES fit, which settles as a success and carries no
//! failure at all. A sentence that interpolated any of that would read differently on each row,
//! so one sentence across the whole sweep is what is asserted.
//!
//! What this suite adds to [`super::get_ipam_pool_cidrs`], which asserts the settled failure of
//! ONE provision per pool against that sentence: many sizes fail INSIDE ONE POOL here, so a
//! message carrying any variable part would read differently between records of the same pool —
//! and the text the `failure-reason-message` filter selects by is held to the sentence byte for
//! byte. Only that invariant lives here; everything the sibling suite already covers about a
//! single failed record is left to it.
//!
//! The suite keeps its own `call`/`ok` wrappers over the shared [`super::ec2_query`] harness,
//! which is how every suite in this crate is arranged: each one drives the service through the
//! shared harness and keeps its own assertions to itself.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use ec2::state::{
    ADDRESS_FAMILY_IPV4, ADDRESS_FAMILY_IPV6, IPAM_POOL_CIDR_FAILURE_CODE_NOT_AVAILABLE,
    IPAM_POOL_CIDR_STATE_FAILED_PROVISION, IPAM_POOL_CIDR_STATE_PROVISIONED, TRANSITION_DELAY,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, emulator, filters};
use super::wire::{Param, child, child_text, document, param};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The read this suite proves every provision through.
const GET_CIDRS: &str = "GetIpamPoolCidrs";

/// The write whose settled failures that read reports.
const PROVISION: &str = "ProvisionIpamPoolCidr";

/// The sentence the service reports beside [`IPAM_POOL_CIDR_FAILURE_CODE_NOT_AVAILABLE`]:
/// written out here rather than read off the service's own constant, so a change to the wording
/// fails this suite instead of being re-asserted by it. Fixed text with no variable part —
/// nothing of the request or of the store belongs in it.
const FAILURE_MESSAGE_NOT_AVAILABLE: &str =
    "A CIDR with this netmask length is not available in the parent pool.";

/// The deadline a poll gives up at: a large multiple of the service's own transition span, so an
/// assertion is about the state the clock owes and never about how fast the host runs.
fn settle_deadline() -> Duration {
    TRANSITION_DELAY * 60
}

/// How long one look waits before looking again — a fraction of that span, so a poll inside the
/// deadline above costs many looks rather than one.
fn poll_interval() -> Duration {
    TRANSITION_DELAY / 10
}

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn call(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = call(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// Create one IPAM and answer its default private scope id, the scope every pool here lives in.
async fn create_scope(case: &str, router: &MultiServiceRouter) -> String {
    let body = ok(case, router, "CreateIpam", &[]).await;
    element(&body, "privateDefaultScopeId")
        .unwrap_or_else(|| panic!("case {case:?}: no <privateDefaultScopeId> in {body}"))
}

/// Create one IPAM pool of `family` in `scope_id`, drawing on `source` when there is one, and
/// answer the `IpamPoolId` the service minted.
async fn create_pool(
    case: &str,
    router: &MultiServiceRouter,
    scope_id: &str,
    family: &str,
    source: Option<&str>,
) -> String {
    let mut params = vec![
        param("IpamScopeId", scope_id),
        param("AddressFamily", family),
    ];
    if let Some(source_pool_id) = source {
        params.push(param("SourceIpamPoolId", source_pool_id));
    }
    let body = ok(case, router, "CreateIpamPool", &params).await;
    element(&body, "ipamPoolId")
        .unwrap_or_else(|| panic!("case {case:?}: no <ipamPoolId> in {body}"))
}

/// One CIDR as `GetIpamPoolCidrs` reports it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ReportedCidr {
    /// The `ipamPoolCidrId` the service minted for it.
    id: String,
    /// The range, as the store spells it — empty for a provision no range was ever chosen for.
    cidr: String,
    /// The `IpamPoolCidrState` member it is in.
    state: String,
    /// The `netmaskLength` reported for it, as text.
    netmask_length: Option<String>,
    /// The `failureReason`'s `code`, for a CIDR whose provisioning settled as a failure.
    failure_code: Option<String>,
    /// The `failureReason`'s `message`, for the same.
    failure_message: Option<String>,
}

/// Every CIDR `body` carries: the elements that have an `ipamPoolCidrId` child, so the members
/// read are one CIDR's own rather than the envelope's.
fn reported_all(case: &str, body: &str) -> Vec<ReportedCidr> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child_text(*node, "ipamPoolCidrId").is_some())
        .map(|node| ReportedCidr {
            id: child_text(node, "ipamPoolCidrId").unwrap_or_default(),
            cidr: child_text(node, "cidr").unwrap_or_default(),
            state: child_text(node, "state").unwrap_or_default(),
            netmask_length: child_text(node, "netmaskLength"),
            failure_code: child(node, "failureReason")
                .and_then(|reason| child_text(reason, "code")),
            failure_message: child(node, "failureReason")
                .and_then(|reason| child_text(reason, "message")),
        })
        .collect()
}

/// Every CIDR the pool reports under `extra` request fields, sorted by id so two reads are
/// compared as sets rather than as one order.
async fn held_with(
    case: &str,
    router: &MultiServiceRouter,
    pool_id: &str,
    extra: &[Param],
) -> Vec<ReportedCidr> {
    let mut params = vec![param("IpamPoolId", pool_id)];
    params.extend_from_slice(extra);
    let body = ok(case, router, GET_CIDRS, &params).await;
    let mut reported = reported_all(case, &body);
    reported.sort();
    reported
}

/// Every CIDR the pool reports, sorted by id.
async fn held(case: &str, router: &MultiServiceRouter, pool_id: &str) -> Vec<ReportedCidr> {
    held_with(case, router, pool_id, &[]).await
}

/// Look at the pool's CIDRs AGAIN until it reports `wanted` of them and none of them is still in
/// a transient state, and answer them as they then stand.
///
/// The CONDITION is what is waited for, never a span of wall clock: every move here is one the
/// clock owes, so a loaded host costs more looks rather than a different answer. A move that
/// never lands reports itself here, with the records last seen, rather than surfacing as a
/// confusing assertion further down.
async fn poll_until_settled(
    case: &str,
    router: &MultiServiceRouter,
    pool_id: &str,
    wanted: usize,
) -> Vec<ReportedCidr> {
    let terminal = [
        IPAM_POOL_CIDR_STATE_FAILED_PROVISION,
        IPAM_POOL_CIDR_STATE_PROVISIONED,
    ];
    let deadline = Instant::now() + settle_deadline();
    loop {
        let reported = held(case, router, pool_id).await;
        let settled = reported.len() == wanted
            && reported
                .iter()
                .all(|record| terminal.contains(&record.state.as_str()));
        if settled {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the pool {pool_id} never reported {wanted} settled CIDRs; last seen \
             {reported:?}"
        );
        tokio::time::sleep(poll_interval()).await;
    }
}

/// A provision of a size the parent pool holds no free block of settles as a failure whose
/// message is ONE fixed sentence: the same text for every such failure of the pool, whatever
/// size was asked for and whatever family the pools are of, with nothing of the request or of
/// the store in it — the varying values are reported by the record's own members instead. The
/// one size that DOES fit settles as a success and carries no failure at all, and the sentence
/// is what the `failure-reason-message` filter selects the failures by, so the stored text is
/// byte-for-byte the sentence rather than merely similar to it.
///
/// The rows differ along the address family and the source pool's space; the sizes swept inside
/// each row run from the published lower bound of a netmask length ("possible netmask lengths
/// for IPv4 addresses are 0 - 32. Possible netmask lengths for IPv6 addresses are 0 - 128",
/// `smithy_query(query="doc",shape="CreateIpamPoolRequest",member="AllocationMinNetmaskLength")`)
/// up to the one size the source pool can hand out.
#[tokio::test]
async fn every_failed_provision_of_one_pool_reads_the_same_fixed_sentence() {
    // (case, family, the source pool's space, the sizes it holds no free block of, the size it
    //  does hold one of)
    let rows: [(&str, &str, &str, &[&str], &str); 2] = [
        (
            "an IPv4 source pool holding a /24",
            ADDRESS_FAMILY_IPV4,
            "10.80.0.0/24",
            // Every size larger than the source pool's own space, from the published lower
            // bound of an IPv4 netmask length up to one bit larger than that space.
            &["0", "1", "7", "8", "16", "23"],
            "24",
        ),
        (
            "an IPv6 source pool holding a /48",
            ADDRESS_FAMILY_IPV6,
            "2001:db8:abcd::/48",
            // The same sweep in the other family: the published lower bound, sizes between it
            // and the source pool's space, and one bit larger than that space.
            &["0", "1", "32", "47"],
            "48",
        ),
    ];

    for (case, family, source_space, failing_lengths, fitting_length) in rows {
        let (router, _engine) = emulator();
        let scope = create_scope(case, &router).await;
        let source = create_pool(case, &router, &scope, family, None).await;
        ok(
            case,
            &router,
            PROVISION,
            &[param("IpamPoolId", &source), param("Cidr", source_space)],
        )
        .await;
        let child_pool = create_pool(case, &router, &scope, family, Some(source.as_str())).await;

        // Every size the source pool holds no free block of, then the one it does: asked for in
        // that order, so the sizes that fail do so because the space is too SMALL rather than
        // because the fitting provision had already taken it.
        for netmask_length in failing_lengths {
            ok(
                case,
                &router,
                PROVISION,
                &[
                    param("IpamPoolId", &child_pool),
                    param("NetmaskLength", netmask_length),
                ],
            )
            .await;
        }
        ok(
            case,
            &router,
            PROVISION,
            &[
                param("IpamPoolId", &child_pool),
                param("NetmaskLength", fitting_length),
            ],
        )
        .await;

        let settled = poll_until_settled(
            case,
            &router,
            &child_pool,
            failing_lengths.len() + 1,
        )
        .await;
        let (failed, provisioned): (Vec<ReportedCidr>, Vec<ReportedCidr>) = settled
            .iter()
            .cloned()
            .partition(|record| record.state == IPAM_POOL_CIDR_STATE_FAILED_PROVISION);
        assert_eq!(
            failed.len(),
            failing_lengths.len(),
            "case {case:?}: expected the {} sizes with no free block to settle as \
             {IPAM_POOL_CIDR_STATE_FAILED_PROVISION:?}, got {settled:?}",
            failing_lengths.len()
        );

        for record in &failed {
            assert_eq!(
                record.failure_code.as_deref(),
                Some(IPAM_POOL_CIDR_FAILURE_CODE_NOT_AVAILABLE),
                "case {case:?}: expected the failure to carry \
                 {IPAM_POOL_CIDR_FAILURE_CODE_NOT_AVAILABLE:?}, got {record:?}"
            );
            assert_eq!(
                record.failure_message.as_deref(),
                Some(FAILURE_MESSAGE_NOT_AVAILABLE),
                "case {case:?}: expected the failure to read \
                 {FAILURE_MESSAGE_NOT_AVAILABLE:?}, got {record:?}"
            );
            // Whichever size was asked for, none of it reached the sentence — which is why the
            // sentence carries no digit at all.
            let message = record.failure_message.clone().unwrap_or_default();
            assert!(
                !message.chars().any(|digit| digit.is_ascii_digit()),
                "case {case:?}: expected the sentence to interpolate no size, but {message:?} \
                 carries a digit"
            );
        }

        // ONE sentence across the whole sweep, while the sizes asked for differ: the size
        // reached the record's own member and never the prose.
        let messages: BTreeSet<Option<String>> = failed
            .iter()
            .map(|record| record.failure_message.clone())
            .collect();
        assert_eq!(
            messages.len(),
            1,
            "case {case:?}: expected one sentence for every failure of the class, got {messages:?}"
        );
        let sizes: BTreeSet<Option<String>> = failed
            .iter()
            .map(|record| record.netmask_length.clone())
            .collect();
        assert_eq!(
            sizes,
            failing_lengths
                .iter()
                .map(|length| Some((*length).to_string()))
                .collect::<BTreeSet<Option<String>>>(),
            "case {case:?}: expected each size asked for to be reported by the record that \
             failed for it, got {failed:?}"
        );

        // The size the source pool could hand out settled as a SUCCESS, with no failure beside
        // it: the fixed sentence is reported for the failure class and for nothing else.
        assert_eq!(
            provisioned.len(),
            1,
            "case {case:?}: expected the one size with a free block to settle as \
             {IPAM_POOL_CIDR_STATE_PROVISIONED:?}, got {settled:?}"
        );
        let succeeded = &provisioned[0];
        assert_eq!(
            succeeded.netmask_length.as_deref(),
            Some(fitting_length),
            "case {case:?}: expected the fitting size to be reported, got {succeeded:?}"
        );
        assert_eq!(
            (
                succeeded.failure_code.as_deref(),
                succeeded.failure_message.as_deref()
            ),
            (None, None),
            "case {case:?}: expected no failure reason on a provision that succeeded, got \
             {succeeded:?}"
        );

        // The stored text is the sentence byte for byte: a filter on the message selects every
        // failure, and a filter on text that only RESEMBLES it — the same sentence without its
        // final stop, or only its opening words — selects nothing.
        let by_message = held_with(
            case,
            &router,
            &child_pool,
            &filters(&[("failure-reason-message", &[FAILURE_MESSAGE_NOT_AVAILABLE])]),
        )
        .await;
        let mut expected = failed.clone();
        expected.sort();
        assert_eq!(
            by_message, expected,
            "case {case:?}: expected a filter on {FAILURE_MESSAGE_NOT_AVAILABLE:?} to select \
             every settled failure {expected:?}, got {by_message:?}"
        );
        let unstopped = FAILURE_MESSAGE_NOT_AVAILABLE.trim_end_matches('.');
        let opening = FAILURE_MESSAGE_NOT_AVAILABLE
            .split_once(" netmask")
            .map(|(opening, _)| opening.to_string())
            .unwrap_or_default();
        for near_miss in [unstopped.to_string(), opening] {
            let selected = held_with(
                case,
                &router,
                &child_pool,
                &filters(&[("failure-reason-message", &[near_miss.as_str()])]),
            )
            .await;
            assert!(
                selected.is_empty(),
                "case {case:?}: expected text that only resembles the sentence \
                 ({near_miss:?}) to select nothing, got {selected:?}"
            );
        }
    }
}
