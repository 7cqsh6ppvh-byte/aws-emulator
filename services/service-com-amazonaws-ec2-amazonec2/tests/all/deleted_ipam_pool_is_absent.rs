// SPDX-License-Identifier: CC0-1.0

//! A DELETED IPAM pool, driven over the wire the service speaks (`ec2Query`: an
//! `application/x-www-form-urlencoded` POST answered with XML, README.md / OPERATIONS.md
//! "Wire protocol").
//!
//! The rule under test: a pool the clock has carried to the terminal `delete-complete` state
//! has been deleted, so its id names no pool of the account any more — every call that acts on
//! the pool it names is refused with the pool's own `InvalidIpamPoolId.NotFound` code and the
//! sentence EC2 words for an id that names nothing, exactly as an id no pool was ever minted
//! for is. The TRANSIENT `delete-in-progress` state is the only one in which a deletion is
//! still under way, and so the only one such a call is refused as a state conflict for.
//!
//! The rows span what that generalises over: WHICH call names the pool — the delete itself,
//! the modify, the two calls that provision and deprovision its space, the two that allocate
//! and release out of it, the create that draws a new pool from it, the two that take a VPC's
//! range out of it, and the move of a brought-along address range into it — and whether the id
//! names a pool that was deleted or one that never existed at all.
//!
//! Nothing here waits for a span of time: a move the clock owes falls due whether or not
//! anybody calls, so the suite looks for the pool's STATE in a loop until it holds.

use std::time::Duration;

use ec2::state::{
    ADDRESS_FAMILY_IPV4, INCORRECT_STATE, INVALID_IPAM_POOL_ID_NOT_FOUND,
    IPAM_POOL_STATE_DELETE_COMPLETE, IPAM_POOL_STATE_DELETE_IN_PROGRESS,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message};
use super::wire::{child, child_text, document, param, Param};

/// The Region every call here is signed for, and so the Region the IPAM is created in.
const REGION: &str = "us-east-1";

/// The VPC a row that takes a range out of a pool for a VPC is run against.
const VPC_CIDR: &str = "10.80.0.0/16";

/// A well-formed `IpamPoolId` the account never minted a pool for, spelled from the top of the
/// hexadecimal range so it cannot collide with an id this run handed out.
const UNKNOWN_POOL_ID: &str = "ipam-pool-0ffffffffffffffff";

/// A well-formed `IpamPoolAllocationId`, for the row that releases an allocation: the pool is
/// what the call is refused for, so the allocation only has to BE an allocation id.
const ALLOCATION_ID: &str = "ipam-pool-alloc-0123456789abcdef0";

/// How long a poll waits for a move the clock owes a pool: far above the span the service
/// gives one, so a loaded host still reaches the state, and nothing is asserted about how long
/// it actually took.
const CLOCK_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between two looks at the pool.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One call of `action` signed for the Region above.
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One call of `action` that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// The network every row is driven against: one IPAM's private default scope — "an IPAM
/// contains two default scopes" (`IpamScope`) — and one VPC.
struct Fixture {
    router: MultiServiceRouter,
    /// The scope every pool of this suite is created in.
    private_scope: String,
    /// The VPC the rows that associate a range with one name.
    vpc_id: String,
}

async fn fixture() -> Fixture {
    let (router, _engine) = super::ec2_query::emulator();
    let body = ok("the IPAM the pools belong to", &router, "CreateIpam", &[]).await;
    let parsed = document("the IPAM the pools belong to", &body);
    let ipam = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "ipamId").is_some())
        .unwrap_or_else(|| panic!("the created IPAM reports an id: {body}"));
    let private_scope = child_text(ipam, "privateDefaultScopeId")
        .unwrap_or_else(|| panic!("the created IPAM reports its private default scope: {body}"));
    let vpc = ok(
        "the VPC a range is taken out of a pool for",
        &router,
        "CreateVpc",
        &[param("CidrBlock", VPC_CIDR)],
    )
    .await;
    let vpc_id = element(&vpc, "vpcId").unwrap_or_else(|| panic!("the created VPC reports an id"));
    Fixture {
        router,
        private_scope,
        vpc_id,
    }
}

/// One IPv4 pool of the fixture's scope, as the id the service minted for it.
async fn create_pool(case: &str, fixture: &Fixture) -> String {
    let body = ok(
        case,
        &fixture.router,
        "CreateIpamPool",
        &[
            param("IpamScopeId", &fixture.private_scope),
            param("AddressFamily", ADDRESS_FAMILY_IPV4),
        ],
    )
    .await;
    element(&body, "ipamPoolId")
        .unwrap_or_else(|| panic!("case {case:?}: the created pool reports an id: {body}"))
}

/// The state `DescribeIpamPools` reports for `pool_id` — the read that MATERIALISES a move the
/// clock already owed the pool, so looking through it is what carries a pool to its terminal
/// state.
async fn described_state(case: &str, fixture: &Fixture, pool_id: &str) -> Option<String> {
    let body = ok(
        case,
        &fixture.router,
        "DescribeIpamPools",
        &[param("IpamPoolId.1", pool_id)],
    )
    .await;
    element(&body, "state")
}

/// Delete the pool `pool_id` and look until the clock has carried it to `delete-complete`, or
/// a generous deadline passes.
///
/// The condition is what this waits for rather than a span of time: a host that takes longer
/// than another still reaches the state, and the deadline is only there so a pool that NEVER
/// gets there fails the test instead of hanging.
async fn delete_and_await_completion(case: &str, fixture: &Fixture, pool_id: &str) {
    ok(
        case,
        &fixture.router,
        "DeleteIpamPool",
        &[param("IpamPoolId", pool_id)],
    )
    .await;
    let deadline = std::time::Instant::now() + CLOCK_DEADLINE;
    loop {
        let reported = described_state(case, fixture, pool_id).await;
        if reported.as_deref() == Some(IPAM_POOL_STATE_DELETE_COMPLETE) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the pool {pool_id} to reach \
             {IPAM_POOL_STATE_DELETE_COMPLETE:?}, got {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One call that NAMES an IPAM pool as the subject or the source of a change: what it is
/// called in a failure message, the operation it drives, and the form fields it carries for a
/// given pool id.
type ActingCall<'fixture> = (
    &'static str,
    &'static str,
    Box<dyn Fn(&str) -> Vec<Param> + 'fixture>,
);

/// The calls that NAME an IPAM pool as the subject or the source of a change, each as the form
/// fields it carries for the pool `pool`.
fn acting_calls<'fixture>(fixture: &'fixture Fixture) -> Vec<ActingCall<'fixture>> {
    vec![
        (
            "deleting the pool again",
            "DeleteIpamPool",
            Box::new(|pool: &str| vec![param("IpamPoolId", pool)]),
        ),
        (
            "modifying the pool",
            "ModifyIpamPool",
            Box::new(|pool: &str| {
                vec![
                    param("IpamPoolId", pool),
                    param("Description", "too late to configure"),
                ]
            }),
        ),
        (
            "provisioning a range to the pool",
            "ProvisionIpamPoolCidr",
            Box::new(|pool: &str| {
                vec![param("IpamPoolId", pool), param("Cidr", "10.10.0.0/16")]
            }),
        ),
        (
            "deprovisioning a range from the pool",
            "DeprovisionIpamPoolCidr",
            Box::new(|pool: &str| {
                vec![param("IpamPoolId", pool), param("Cidr", "10.10.0.0/16")]
            }),
        ),
        (
            "allocating a range out of the pool",
            "AllocateIpamPoolCidr",
            Box::new(|pool: &str| {
                vec![param("IpamPoolId", pool), param("NetmaskLength", "24")]
            }),
        ),
        (
            "releasing an allocation of the pool",
            "ReleaseIpamPoolAllocation",
            Box::new(|pool: &str| {
                vec![
                    param("IpamPoolId", pool),
                    param("IpamPoolAllocationId", ALLOCATION_ID),
                    param("Cidr", "10.10.1.0/24"),
                ]
            }),
        ),
        (
            "creating a pool within the pool",
            "CreateIpamPool",
            Box::new(move |pool: &str| {
                vec![
                    param("IpamScopeId", &fixture.private_scope),
                    param("AddressFamily", ADDRESS_FAMILY_IPV4),
                    param("SourceIpamPoolId", pool),
                ]
            }),
        ),
        (
            "creating a VPC out of the pool",
            "CreateVpc",
            Box::new(|pool: &str| {
                vec![
                    param("Ipv4IpamPoolId", pool),
                    param("Ipv4NetmaskLength", "24"),
                ]
            }),
        ),
        (
            "associating a VPC range out of the pool",
            "AssociateVpcCidrBlock",
            Box::new(move |pool: &str| {
                vec![
                    param("VpcId", &fixture.vpc_id),
                    param("Ipv4IpamPoolId", pool),
                    param("Ipv4NetmaskLength", "24"),
                ]
            }),
        ),
        (
            "moving a brought-along range into the pool",
            "MoveByoipCidrToIpam",
            Box::new(|pool: &str| {
                vec![
                    param("IpamPoolId", pool),
                    param("IpamPoolOwner", engine::emulator_account_id()),
                    param("Cidr", "203.0.113.0/24"),
                ]
            }),
        ),
    ]
}

/// THE RULE: a pool whose deletion has finished names no pool, so every call that acts on the
/// pool it names is refused with the pool's own not-found code and sentence — the same refusal
/// an id no pool was ever minted for earns.
#[tokio::test]
async fn every_call_that_acts_on_a_deleted_pool_is_refused_as_absent() {
    let fixture = fixture().await;
    for (case, action, params) in acting_calls(&fixture) {
        // A FRESH pool per row, deleted and carried to its terminal state, so what the row
        // asserts is about this pool alone.
        let pool_id = create_pool(case, &fixture).await;
        delete_and_await_completion(case, &fixture, &pool_id).await;

        // (which id the call names, the id itself)
        for (named, pool) in [
            ("the deleted pool", pool_id.as_str()),
            ("an id no pool was ever minted for", UNKNOWN_POOL_ID),
        ] {
            let case = format!("{case}, naming {named}");
            let (status, body) = invoke(&fixture.router, action, &params(pool)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 from {action}, got {status} with body {body}"
            );
            assert_eq!(
                error_code(&body),
                INVALID_IPAM_POOL_ID_NOT_FOUND,
                "case {case:?}: expected {INVALID_IPAM_POOL_ID_NOT_FOUND} from {action}, got \
                 body {body}"
            );
            assert_eq!(
                error_message(&body),
                format!("The ipam-pool ID '{pool}' does not exist"),
                "case {case:?}: expected the sentence naming the id the request sent, got body \
                 {body}"
            );
        }

        // The record itself is still READ: a pool in its terminal state has a state to report,
        // which is what a client polling a deletion reads.
        let reported = described_state(case, &fixture, &pool_id).await;
        assert_eq!(
            reported.as_deref(),
            Some(IPAM_POOL_STATE_DELETE_COMPLETE),
            "case {case:?}: the deleted pool is still reported in its terminal state, got \
             {reported:?}"
        );
    }
}

/// The other half of the rule: while the deletion is still UNDER WAY there IS a pool, in a
/// state that has nothing left to act on — so a call that acts on it is refused for that state
/// rather than as an id that names nothing.
#[tokio::test]
async fn a_pool_whose_deletion_is_under_way_is_refused_for_its_state() {
    let fixture = fixture().await;
    // The calls that resolve the pool and then ask what state it is in; the rows the id gate
    // alone decides are covered by the suite above.
    let state_aware = [
        "DeleteIpamPool",
        "ModifyIpamPool",
        "ProvisionIpamPoolCidr",
        "AllocateIpamPoolCidr",
        "CreateVpc",
    ];
    for (case, action, params) in acting_calls(&fixture) {
        if !state_aware.contains(&action) {
            continue;
        }
        let pool_id = create_pool(case, &fixture).await;
        ok(
            case,
            &fixture.router,
            "DeleteIpamPool",
            &[param("IpamPoolId", &pool_id)],
        )
        .await;
        // Read straight after the delete, which is inside the span the service gives the move:
        // the pool is still in the transient state the delete answered with.
        let reported = described_state(case, &fixture, &pool_id).await;
        assert_eq!(
            reported.as_deref(),
            Some(IPAM_POOL_STATE_DELETE_IN_PROGRESS),
            "case {case:?}: expected the pool still on its way out, got {reported:?}"
        );

        let (status, body) = invoke(&fixture.router, action, &params(&pool_id)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 from {action}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INCORRECT_STATE,
            "case {case:?}: expected {INCORRECT_STATE} from {action} while the deletion is \
             under way, got body {body}"
        );
    }
}
