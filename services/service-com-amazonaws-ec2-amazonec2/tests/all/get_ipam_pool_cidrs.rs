// SPDX-License-Identifier: CC0-1.0

//! What `GetIpamPoolCidrs` reports about one IPAM pool — driven over `ec2Query`
//! (README.md / OPERATIONS.md "Wire protocol").
//!
//! One rule: the call REPORTS, out of the store, every CIDR provisioned to the pool the
//! request names — each one as the store holds it, with its minted `IpamPoolCidrId`, its
//! `IpamPoolCidrState`, the netmask length of its range and, once a provision has settled as a
//! failure, the failure catalog's code beside the service's own fixed sentence for that class —
//! narrowed by the request's filters and paged by `MaxResults`/`NextToken`. A pool this account
//! holds none of is refused rather than answered as an empty page, so a dangling reference can
//! be told from a pool with nothing provisioned to it, and nothing a reader does changes what a
//! later reader sees.
//!
//! The rows of each table differ along what that rule generalises over: how many ranges the
//! pool holds, the address family and size of each, which member a filter selects on, the page
//! size asked for, and the form of the pool id or token a refusal is about.
//!
//! The suite keeps its own `call`/`ok`/`refused` wrappers over the shared [`super::ec2_query`]
//! harness, which is how every other suite in this crate is arranged.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use ec2::state::{
    ADDRESS_FAMILY_IPV4, ADDRESS_FAMILY_IPV6, DRY_RUN_OPERATION, DRY_RUN_OPERATION_MESSAGE,
    DRY_RUN_OPERATION_STATUS, INVALID_IPAM_POOL_ID_MALFORMED, INVALID_IPAM_POOL_ID_NOT_FOUND,
    INVALID_PAGINATION_TOKEN, INVALID_PAGINATION_TOKEN_MESSAGE, INVALID_PARAMETER_VALUE,
    IPAM_POOL_CIDR_FAILURE_CODE_NOT_AVAILABLE, IPAM_POOL_CIDR_ID_PREFIX, IPAM_POOL_CIDR_STATE_FAILED_PROVISION,
    IPAM_POOL_CIDR_STATE_PENDING_PROVISION, IPAM_POOL_CIDR_STATE_PROVISIONED, IPAM_POOL_ID_KIND,
    TRANSITION_DELAY,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, emulator, error_code, error_message, filters};
use super::wire::{Param, child, child_text, document, param};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The HTTP status EC2 answers a refused request with.
const REFUSAL_STATUS: u16 = 400;

/// The read this suite drives.
const GET_CIDRS: &str = "GetIpamPoolCidrs";

/// The write whose records that read reports.
const PROVISION: &str = "ProvisionIpamPoolCidr";

/// How many hexadecimal digits an `IpamPoolCidr$IpamPoolCidrId` carries after its prefix:
/// written out here rather than read off the service's own constant, so a change to the width
/// the service mints fails this suite instead of being re-asserted by it. It is the width of
/// an EC2 resource id.
const POOL_CIDR_ID_DIGITS: usize = 17;

/// The sentence the service reports beside [`IPAM_POOL_CIDR_FAILURE_CODE_NOT_AVAILABLE`]:
/// written out here rather than read off the service's own constant, so a change to the wording
/// fails this suite instead of being re-asserted by it. Fixed text with no variable part —
/// nothing of the request or of the store belongs in it.
const FAILURE_MESSAGE_NOT_AVAILABLE: &str =
    "A CIDR with this netmask length is not available in the parent pool.";

/// The deadline a poll gives up at: a large multiple of the service's own transition span, so
/// an assertion is about the state the clock owes and never about how fast the host runs.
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

/// Assert that `action` was refused with `status`, `code` and exactly `message`.
async fn refused_with(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
    status: u16,
    code: &str,
    message: &str,
) {
    let (actual_status, body) = call(router, action, params).await;
    assert_eq!(
        actual_status, status,
        "case {case:?}: expected HTTP {status} from {action}, got {actual_status} with body \
         {body}"
    );
    let actual_code = error_code(&body);
    assert_eq!(
        actual_code, code,
        "case {case:?}: expected the code {code:?} from {action}, got {actual_code:?} in {body}"
    );
    let actual_message = error_message(&body);
    assert_eq!(
        actual_message, message,
        "case {case:?}: expected the message {message:?}, got {actual_message:?}"
    );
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

/// Every CIDR the pool reports, sorted by id so two reads are compared as sets rather than as
/// one order.
async fn held(case: &str, router: &MultiServiceRouter, pool_id: &str) -> Vec<ReportedCidr> {
    held_with(case, router, pool_id, &[]).await
}

/// Every CIDR the pool reports under `extra` request fields, sorted by id.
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

/// Provision the range `cidr` to the pool and answer the CIDR the call reported for it.
///
/// What the WRITE answered is asserted on here rather than read back, because a read is
/// answered out of the store as the clock has left it: the transient state a fresh provision
/// starts in is the write's own answer, so asserting on it cannot depend on how fast the host
/// gets to the next call.
async fn provision(
    case: &str,
    router: &MultiServiceRouter,
    pool_id: &str,
    cidr: &str,
) -> ReportedCidr {
    let body = ok(
        case,
        router,
        PROVISION,
        &[param("IpamPoolId", pool_id), param("Cidr", cidr)],
    )
    .await;
    let mut answered = reported_all(case, &body);
    assert_eq!(
        answered.len(),
        1,
        "case {case:?}: expected the provision to answer one CIDR, got {answered:?}"
    );
    answered.remove(0)
}

/// Look at the pool's CIDRs AGAIN until every record it reports is in `wanted`, and answer them
/// as they then stand — panicking, with the pool and the records last seen, once a deadline far
/// past the service's own transition span has passed, so a move that never lands reports itself
/// rather than surfacing as a confusing assertion further down.
///
/// The CONDITION is what is waited for, never a span of wall clock: the move is one the clock
/// owes, so a loaded host costs more looks rather than a different answer.
async fn poll_until_all(
    case: &str,
    router: &MultiServiceRouter,
    pool_id: &str,
    wanted: &str,
) -> Vec<ReportedCidr> {
    let deadline = Instant::now() + settle_deadline();
    loop {
        let reported = held(case, router, pool_id).await;
        let settled = !reported.is_empty()
            && reported.iter().all(|record| record.state == wanted);
        if settled {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the pool {pool_id} never reported every CIDR in {wanted:?}; last \
             seen {reported:?}"
        );
        tokio::time::sleep(poll_interval()).await;
    }
}

/// Whether `id` is an `IpamPoolCidrId` of the form the service mints.
fn is_pool_cidr_id(id: &str) -> bool {
    id.strip_prefix(IPAM_POOL_CIDR_ID_PREFIX)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|digits| {
            digits.len() == POOL_CIDR_ID_DIGITS
                && digits
                    .chars()
                    .all(|digit| digit.is_ascii_hexdigit() && !digit.is_ascii_uppercase())
        })
}

/// The read reports every range provisioned to the pool, out of the store, and nothing else:
/// each range with its minted id, the netmask length the range itself carries, and the
/// `IpamPoolCidrState` the store holds it in — transient at first, then the one the clock owes.
///
/// The rows differ along how many ranges the pool holds (none, one, several), the address
/// family, and the sizes of those ranges.
#[tokio::test]
async fn every_range_provisioned_to_the_pool_is_reported_out_of_the_store() {
    // (case, the pool's family, the ranges provisioned, their netmask lengths as reported)
    let rows: [(&str, &str, &[&str], &[&str]); 4] = [
        ("a pool holding nothing", ADDRESS_FAMILY_IPV4, &[], &[]),
        (
            "a pool holding one IPv4 range",
            ADDRESS_FAMILY_IPV4,
            &["10.0.0.0/16"],
            &["16"],
        ),
        (
            "a pool holding three IPv4 ranges of different sizes",
            ADDRESS_FAMILY_IPV4,
            &["10.1.0.0/16", "10.2.0.0/24", "10.3.0.0/20"],
            &["16", "24", "20"],
        ),
        (
            "a pool holding two IPv6 ranges",
            ADDRESS_FAMILY_IPV6,
            &["2001:db8::/48", "2001:db9::/56"],
            &["48", "56"],
        ),
    ];

    for (case, family, ranges, lengths) in rows {
        let (router, _engine) = emulator();
        let scope = create_scope(case, &router).await;
        let pool_id = create_pool(case, &router, &scope, family, None).await;
        for cidr in ranges {
            let answered = provision(case, &router, &pool_id, cidr).await;
            assert_eq!(
                answered.state, IPAM_POOL_CIDR_STATE_PENDING_PROVISION,
                "case {case:?}: expected a fresh provision to answer \
                 {IPAM_POOL_CIDR_STATE_PENDING_PROVISION:?}, got {answered:?}"
            );
        }

        let reported = held(case, &router, &pool_id).await;
        assert_eq!(
            reported.len(),
            ranges.len(),
            "case {case:?}: expected {} reported CIDRs, got {reported:?}",
            ranges.len()
        );
        let reported_ranges: BTreeSet<&str> =
            reported.iter().map(|record| record.cidr.as_str()).collect();
        let provisioned_ranges: BTreeSet<&str> = ranges.iter().copied().collect();
        assert_eq!(
            reported_ranges, provisioned_ranges,
            "case {case:?}: expected the ranges {provisioned_ranges:?}, got {reported:?}"
        );
        for (cidr, length) in ranges.iter().zip(lengths) {
            let record = reported
                .iter()
                .find(|record| record.cidr == *cidr)
                .unwrap_or_else(|| panic!("case {case:?}: {cidr} is not reported in {reported:?}"));
            assert_eq!(
                record.netmask_length.as_deref(),
                Some(*length),
                "case {case:?}: expected the netmask length {length:?} of {cidr}, got {record:?}"
            );
            assert!(
                is_pool_cidr_id(&record.id),
                "case {case:?}: expected a minted ipamPoolCidrId, got {record:?}"
            );
            assert!(
                record.failure_code.is_none() && record.failure_message.is_none(),
                "case {case:?}: expected no failure reason on a provision nothing failed on, \
                 got {record:?}"
            );
        }

        if ranges.is_empty() {
            continue;
        }

        // The state the clock owes every one of them, and then the SAME answer again: a report
        // changes nothing a later reader sees.
        let settled = poll_until_all(
            case,
            &router,
            &pool_id,
            IPAM_POOL_CIDR_STATE_PROVISIONED,
        )
        .await;
        for record in &settled {
            assert_eq!(
                record.state, IPAM_POOL_CIDR_STATE_PROVISIONED,
                "case {case:?}: expected the clock to settle the provision as \
                 {IPAM_POOL_CIDR_STATE_PROVISIONED:?}, got {record:?}"
            );
        }
        let again = held(case, &router, &pool_id).await;
        assert_eq!(
            again, settled,
            "case {case:?}: expected a second read to report exactly {settled:?}, got {again:?}"
        );
    }
}

/// A filter narrows the report to the records the named member of which carries one of the
/// filter's values, and a name this resource has no member for is refused.
///
/// The rows differ along WHICH member the filter selects on and how many records it picks.
#[tokio::test]
async fn a_filter_narrows_the_report_to_the_records_it_matches() {
    let case = "a pool holding three ranges";
    let (router, _engine) = emulator();
    let scope = create_scope(case, &router).await;
    let pool_id = create_pool(case, &router, &scope, ADDRESS_FAMILY_IPV4, None).await;
    let ranges = ["10.10.0.0/16", "10.11.0.0/24", "10.12.0.0/24"];
    for cidr in ranges {
        provision(case, &router, &pool_id, cidr).await;
    }
    let settled = poll_until_all(
        case,
        &router,
        &pool_id,
        IPAM_POOL_CIDR_STATE_PROVISIONED,
    )
    .await;
    let one_id = settled
        .iter()
        .find(|record| record.cidr == "10.11.0.0/24")
        .map(|record| record.id.clone())
        .unwrap_or_else(|| panic!("case {case:?}: the pool does not report 10.11.0.0/24"));

    // (case, the filter's name, its values, the ranges it selects)
    let selections: [(&str, &str, &[&str], &[&str]); 6] = [
        (
            "a filter on the range itself",
            "cidr",
            &["10.10.0.0/16"],
            &["10.10.0.0/16"],
        ),
        (
            "a filter naming two ranges",
            "cidr",
            &["10.11.0.0/24", "10.12.0.0/24"],
            &["10.11.0.0/24", "10.12.0.0/24"],
        ),
        (
            "a filter on the netmask length",
            "netmask-length",
            &["24"],
            &["10.11.0.0/24", "10.12.0.0/24"],
        ),
        (
            "a filter on the state the clock settled them in",
            "state",
            &[IPAM_POOL_CIDR_STATE_PROVISIONED],
            &["10.10.0.0/16", "10.11.0.0/24", "10.12.0.0/24"],
        ),
        (
            "a filter on a state none of them is in",
            "state",
            &[IPAM_POOL_CIDR_STATE_PENDING_PROVISION],
            &[],
        ),
        (
            "a filter on a failure code none of them carries",
            "failure-reason-code",
            &[IPAM_POOL_CIDR_FAILURE_CODE_NOT_AVAILABLE],
            &[],
        ),
    ];

    for (selection_case, name, values, selected) in selections {
        let reported = held_with(
            selection_case,
            &router,
            &pool_id,
            &filters(&[(name, values)]),
        )
        .await;
        let reported_ranges: BTreeSet<&str> =
            reported.iter().map(|record| record.cidr.as_str()).collect();
        let wanted: BTreeSet<&str> = selected.iter().copied().collect();
        assert_eq!(
            reported_ranges, wanted,
            "case {selection_case:?}: expected the filter {name:?}={values:?} to select \
             {wanted:?}, got {reported:?}"
        );
    }

    // The id a record was minted with selects that record and no other.
    let by_id = held_with(
        "a filter on the minted id",
        &router,
        &pool_id,
        &filters(&[("ipam-pool-cidr-id", &[one_id.as_str()])]),
    )
    .await;
    assert_eq!(
        by_id.len(),
        1,
        "case {case:?}: expected the id {one_id} to select exactly one record, got {by_id:?}"
    );
    assert_eq!(
        by_id[0].cidr, "10.11.0.0/24",
        "case {case:?}: expected the id {one_id} to select its own range, got {by_id:?}"
    );

    // A name this resource has no member for names nothing to compare against, so it is a fact
    // about the REQUEST and is refused rather than selecting nothing.
    for unknown in ["ipam-pool-id", "tag:Name", "cidrs"] {
        refused_with(
            "a filter this resource has no member for",
            &router,
            GET_CIDRS,
            &[
                param("IpamPoolId", &pool_id),
                param("Filter.1.Name", unknown),
                param("Filter.1.Value.1", "anything"),
            ],
            REFUSAL_STATUS,
            INVALID_PARAMETER_VALUE,
            &format!("The filter '{unknown}' is invalid"),
        )
        .await;
    }
}

/// `MaxResults` bounds one page and `NextToken` continues from where it stopped, so paging a
/// pool's CIDRs reports every record exactly once and names a token only while a record follows.
///
/// The rows differ along the page size asked for, against the same number of stored records:
/// the smallest page the model admits, one that does not divide the count, and the largest.
#[tokio::test]
async fn a_page_is_bounded_by_max_results_and_continued_by_the_next_token() {
    // (case, the page size asked for)
    let rows: [(&str, &str); 3] = [
        ("the smallest page the model admits", "5"),
        ("a page size that does not divide the count", "7"),
        ("a page larger than everything stored", "1000"),
    ];
    let ranges: [String; 12] = std::array::from_fn(|index| format!("10.{}.0.0/24", 20 + index));

    for (case, max_results) in rows {
        let (router, _engine) = emulator();
        let scope = create_scope(case, &router).await;
        let pool_id = create_pool(case, &router, &scope, ADDRESS_FAMILY_IPV4, None).await;
        for cidr in &ranges {
            provision(case, &router, &pool_id, cidr).await;
        }
        let limit: usize = max_results
            .parse()
            .unwrap_or_else(|_| panic!("case {case:?}: {max_results:?} is a page size"));

        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0usize;
        loop {
            let mut params = vec![
                param("IpamPoolId", &pool_id),
                param("MaxResults", max_results),
            ];
            if let Some(next) = token.as_deref() {
                params.push(param("NextToken", next));
            }
            let body = ok(case, &router, GET_CIDRS, &params).await;
            let page = reported_all(case, &body);
            assert!(
                page.len() <= limit,
                "case {case:?}: expected at most {limit} records in one page, got {page:?}"
            );
            seen.extend(page.iter().map(|record| record.cidr.clone()));
            pages += 1;
            assert!(
                pages <= ranges.len() + 1,
                "case {case:?}: paging did not finish after {pages} pages"
            );
            token = element(&body, "nextToken");
            if token.is_none() {
                assert_eq!(
                    seen.len(),
                    ranges.len(),
                    "case {case:?}: expected no token only on the last page, got {seen:?}"
                );
                break;
            }
        }

        let unique: BTreeSet<&str> = seen.iter().map(String::as_str).collect();
        assert_eq!(
            unique.len(),
            seen.len(),
            "case {case:?}: expected every record once across the pages, got {seen:?}"
        );
        let wanted: BTreeSet<&str> = ranges.iter().map(String::as_str).collect();
        assert_eq!(
            unique, wanted,
            "case {case:?}: expected the pages to cover {wanted:?}, got {unique:?}"
        );
        let expected_pages = ranges.len().div_ceil(limit);
        assert_eq!(
            pages, expected_pages,
            "case {case:?}: expected {expected_pages} pages of {limit}, got {pages}"
        );
    }
}

/// A pool id this service cannot resolve is REFUSED: one that is no pool id at all as
/// `.Malformed`, a well-formed one the account holds no pool for as `.NotFound` — never as an
/// empty page, which is what lets a client tell a dangling reference from a pool with nothing
/// provisioned to it. A token that is no position in this read's order is refused ahead of
/// either, so a bogus token is caught whatever the rest of the request says.
///
/// The rows differ along the FORM of the value refused: the id's shape, its prefix, its length,
/// and the token's.
#[tokio::test]
async fn a_pool_or_token_this_read_cannot_resolve_is_refused() {
    let case = "a store holding one pool";
    let (router, _engine) = emulator();
    let scope = create_scope(case, &router).await;
    let pool_id = create_pool(case, &router, &scope, ADDRESS_FAMILY_IPV4, None).await;
    provision(case, &router, &pool_id, "10.40.0.0/16").await;

    // (case, the id named, the code, the message)
    let malformed: [(&str, &str); 4] = [
        ("an id of no kind at all", "not-a-pool"),
        ("the prefix with no digits", "ipam-pool-"),
        ("digits that are not hexadecimal", "ipam-pool-zzzzzzzz"),
        ("another resource's id", "vpc-0123456789abcdef0"),
    ];
    for (malformed_case, id) in malformed {
        refused_with(
            malformed_case,
            &router,
            GET_CIDRS,
            &[param("IpamPoolId", id)],
            REFUSAL_STATUS,
            INVALID_IPAM_POOL_ID_MALFORMED,
            &format!("Invalid id: \"{id}\""),
        )
        .await;
    }

    // Well formed, and no pool of this account: the short and the long id forms alike.
    for unknown in ["ipam-pool-01234567", "ipam-pool-0123456789abcdef0"] {
        refused_with(
            "a well-formed id the account holds no pool for",
            &router,
            GET_CIDRS,
            &[param("IpamPoolId", unknown)],
            REFUSAL_STATUS,
            INVALID_IPAM_POOL_ID_NOT_FOUND,
            &format!("The {IPAM_POOL_ID_KIND} '{unknown}' does not exist"),
        )
        .await;
    }

    // A token that names no position — refused for a pool that exists and for one that does
    // not, which is what shows it is read before anything is resolved.
    for (token_case, named_pool) in [
        ("a bogus token on a pool that exists", pool_id.as_str()),
        (
            "a bogus token on a pool that does not",
            "ipam-pool-0123456789abcdef0",
        ),
    ] {
        for token in ["not-a-token", "!!", "ipam-pool-cidr-0"] {
            refused_with(
                token_case,
                &router,
                GET_CIDRS,
                &[param("IpamPoolId", named_pool), param("NextToken", token)],
                REFUSAL_STATUS,
                INVALID_PAGINATION_TOKEN,
                INVALID_PAGINATION_TOKEN_MESSAGE,
            )
            .await;
        }
    }

    // Everything the pool held is still there: a refused read wrote nothing.
    let reported = held(case, &router, &pool_id).await;
    assert_eq!(
        reported.len(),
        1,
        "case {case:?}: expected the pool to still hold its one range, got {reported:?}"
    );
}

/// A provision the pool could not be given a range for is reported as a SETTLED failure of the
/// range, carrying the failure catalog's code for a range that could not be had and the
/// service's own FIXED sentence for that class — one sentence with no variable parts, naming
/// neither the pool whose space ran out nor the size that was asked for.
///
/// The rows differ along the address family and along WHY there was no free block: a size far
/// larger than the whole of the source pool's space, one larger than it, and one a single bit
/// larger — so a message that interpolated the request or the store would read differently on
/// each row.
#[tokio::test]
async fn a_failed_provision_reports_the_services_fixed_failure_sentence() {
    // (case, the pool's family, the source pool's range, the netmask length asked for)
    let rows: [(&str, &str, &str, &str); 4] = [
        (
            "an IPv4 size far larger than the source pool's space",
            ADDRESS_FAMILY_IPV4,
            "10.50.0.0/24",
            "7",
        ),
        (
            "an IPv4 size larger than the source pool's space",
            ADDRESS_FAMILY_IPV4,
            "10.51.0.0/24",
            "16",
        ),
        (
            "an IPv4 size one bit larger than the source pool's space",
            ADDRESS_FAMILY_IPV4,
            "10.52.0.0/24",
            "23",
        ),
        (
            "an IPv6 size larger than the source pool's space",
            ADDRESS_FAMILY_IPV6,
            "2001:db8::/48",
            "32",
        ),
    ];

    for (case, family, source_range, netmask_length) in rows {
        let (router, _engine) = emulator();
        let scope = create_scope(case, &router).await;
        let source = create_pool(case, &router, &scope, family, None).await;
        provision(case, &router, &source, source_range).await;
        let child_pool = create_pool(case, &router, &scope, family, Some(source.as_str())).await;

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

        let settled = poll_until_all(
            case,
            &router,
            &child_pool,
            IPAM_POOL_CIDR_STATE_FAILED_PROVISION,
        )
        .await;
        assert_eq!(
            settled.len(),
            1,
            "case {case:?}: expected the pool to report the one failed provision, got {settled:?}"
        );
        let record = &settled[0];
        assert_eq!(
            record.state, IPAM_POOL_CIDR_STATE_FAILED_PROVISION,
            "case {case:?}: expected the clock to settle the provision as \
             {IPAM_POOL_CIDR_STATE_FAILED_PROVISION:?}, got {record:?}"
        );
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
        // The same sentence on every row is only proof of a FIXED message if nothing of this
        // row could have been interpolated into it.
        let message = record.failure_message.clone().unwrap_or_default();
        for value in [source.as_str(), child_pool.as_str(), netmask_length] {
            assert!(
                !message.contains(value),
                "case {case:?}: expected the sentence to name nothing of this request, but \
                 {message:?} carries {value:?}"
            );
        }
        // The size asked for is reported by the RECORD, which is where a client reads it.
        assert_eq!(
            record.netmask_length.as_deref(),
            Some(netmask_length),
            "case {case:?}: expected the size asked for to be reported, got {record:?}"
        );
        assert!(
            record.cidr.is_empty(),
            "case {case:?}: expected no range at all on a provision nothing could be chosen \
             for, got {record:?}"
        );

        // The code the failure carries is a member a filter selects on, so the record a client
        // narrows the report to by that code is this one.
        let by_code = held_with(
            case,
            &router,
            &child_pool,
            &filters(&[(
                "failure-reason-code",
                &[IPAM_POOL_CIDR_FAILURE_CODE_NOT_AVAILABLE],
            )]),
        )
        .await;
        assert_eq!(
            by_code,
            settled,
            "case {case:?}: expected the filter on \
             {IPAM_POOL_CIDR_FAILURE_CODE_NOT_AVAILABLE:?} to select {settled:?}, got {by_code:?}"
        );
        let by_other_code = held_with(
            case,
            &router,
            &child_pool,
            // The other member of the failure catalog
            // (`smithy_query(query="shape",shape="IpamPoolCidrFailureCode")`), which nothing
            // here failed with.
            &filters(&[("failure-reason-code", &["limit-exceeded"])]),
        )
        .await;
        assert!(
            by_other_code.is_empty(),
            "case {case:?}: expected a filter on a code nothing carries to select nothing, got \
             {by_other_code:?}"
        );
    }
}

/// A dry run reports the outcome the request WOULD have had and reads nothing: the pool's
/// records are reported exactly as before afterwards.
///
/// The rows differ along how much the pool holds, so the answer is the same whether or not
/// there would have been anything to report.
#[tokio::test]
async fn a_dry_run_reports_the_outcome_and_changes_nothing() {
    // (case, the ranges provisioned to the pool)
    let rows: [(&str, &[&str]); 3] = [
        ("a pool holding nothing", &[]),
        ("a pool holding one range", &["10.60.0.0/16"]),
        (
            "a pool holding two ranges",
            &["10.61.0.0/16", "10.62.0.0/24"],
        ),
    ];

    for (case, ranges) in rows {
        let (router, _engine) = emulator();
        let scope = create_scope(case, &router).await;
        let pool_id = create_pool(case, &router, &scope, ADDRESS_FAMILY_IPV4, None).await;
        for cidr in ranges {
            provision(case, &router, &pool_id, cidr).await;
        }
        // The state the clock owes them first: what this case is about is the dry run, so the
        // two reads around it are compared once no move is still outstanding.
        if !ranges.is_empty() {
            poll_until_all(
                case,
                &router,
                &pool_id,
                IPAM_POOL_CIDR_STATE_PROVISIONED,
            )
            .await;
        }
        let before = held(case, &router, &pool_id).await;

        refused_with(
            case,
            &router,
            GET_CIDRS,
            &[param("IpamPoolId", &pool_id), param("DryRun", "true")],
            DRY_RUN_OPERATION_STATUS,
            DRY_RUN_OPERATION,
            DRY_RUN_OPERATION_MESSAGE,
        )
        .await;

        let after = held(case, &router, &pool_id).await;
        assert_eq!(
            after, before,
            "case {case:?}: expected the dry run to leave {before:?}, got {after:?}"
        );
    }
}
