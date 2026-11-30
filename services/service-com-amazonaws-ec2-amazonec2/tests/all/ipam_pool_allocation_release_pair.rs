// SPDX-License-Identifier: CC0-1.0

//! Which allocation a RELEASE names, driven over `ec2Query` (README.md / OPERATIONS.md "Wire
//! protocol").
//!
//! THE RULE: `ReleaseIpamPoolAllocation` names its allocation by the PAIR its two required
//! members make — "the ID of the allocation" (`IpamPoolAllocationId`) and "the CIDR of the
//! allocation you want to release" (`Cidr`) — inside the pool `IpamPoolId` names. A pair that
//! does resolve gives the range back; a pair that resolves to no allocation of that pool is
//! refused with HTTP 400 `InvalidParameterCombination` and the one sentence EC2 words for that
//! answer, whichever half of the pair is at fault.
//!
//! The rows of each table differ along HOW the pair resolves or fails to: how the allocation
//! was made, how its range is spelled, and — for the refusals — whether the id, the range or
//! the pool is the part that does not line up. A release already served and asked for a second
//! time is one row of that table, not a case of its own: the allocation it named is gone, so
//! its pair resolves to nothing like any other.

use ec2::state::INVALID_PARAMETER_COMBINATION;
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, emulator, error_code, error_message};
use super::wire::{Param, param};

/// The Region every call here is signed for, and the locale of every pool it creates.
const REGION: &str = "us-east-1";

/// The space provisioned to the pool every test here allocates out of.
const POOL_SPACE: &str = "10.90.0.0/16";

/// A second range provisioned to the same pool, so a row can name a range of the pool's own
/// space that the allocation under test does not hold.
const MORE_POOL_SPACE: &str = "10.91.0.0/16";

/// The HTTP status EC2 answers a refused request with.
const REFUSAL_STATUS: u16 = 400;

/// The release under test.
const RELEASE: &str = "ReleaseIpamPoolAllocation";

/// The read every allocation here is proved through.
const GET_ALLOCATIONS: &str = "GetIpamPoolAllocations";

/// The address family every pool here hands out.
const ADDRESS_FAMILY: &str = "ipv4";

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

/// One IPAM pool of this Region with [`POOL_SPACE`] and [`MORE_POOL_SPACE`] provisioned to it:
/// the router, the scope the pool lives in and the pool id.
async fn pool_with_space(case: &str) -> (MultiServiceRouter, String, String) {
    let (router, _engine) = emulator();
    let ipam = ok(case, &router, "CreateIpam", &[]).await;
    let scope_id = element(&ipam, "privateDefaultScopeId")
        .unwrap_or_else(|| panic!("case {case:?}: no private scope in {ipam}"));
    let created = ok(
        case,
        &router,
        "CreateIpamPool",
        &[
            param("IpamScopeId", &scope_id),
            param("AddressFamily", ADDRESS_FAMILY),
            param("Locale", REGION),
        ],
    )
    .await;
    let pool_id = element(&created, "ipamPoolId")
        .unwrap_or_else(|| panic!("case {case:?}: no pool id in {created}"));
    for space in [POOL_SPACE, MORE_POOL_SPACE] {
        ok(
            case,
            &router,
            "ProvisionIpamPoolCidr",
            &[param("IpamPoolId", &pool_id), param("Cidr", space)],
        )
        .await;
    }
    (router, scope_id, pool_id)
}

/// The ids of every allocation `GetIpamPoolAllocations` reports for `pool_id`, sorted.
async fn held_ids(case: &str, router: &MultiServiceRouter, pool_id: &str) -> Vec<String> {
    let body = ok(
        case,
        router,
        GET_ALLOCATIONS,
        &[param("IpamPoolId", pool_id)],
    )
    .await;
    let mut ids = elements(&body, "ipamPoolAllocationId");
    ids.sort();
    ids
}

/// The one allocation `AllocateIpamPoolCidr` answers with, as its id and the range it holds.
async fn allocate(case: &str, router: &MultiServiceRouter, params: &[Param]) -> (String, String) {
    let body = ok(case, router, "AllocateIpamPoolCidr", params).await;
    let id = element(&body, "ipamPoolAllocationId")
        .unwrap_or_else(|| panic!("case {case:?}: no allocation id in {body}"));
    let cidr = element(&body, "cidr")
        .unwrap_or_else(|| panic!("case {case:?}: no allocation range in {body}"));
    (id, cidr)
}

/// The sentence EC2 answers a pair that names no allocation with, for the values a request
/// named: the expectation this suite holds the emulator to, spelled out here rather than taken
/// from the code under test.
fn no_allocation_found(allocation_id: &str, cidr: &str) -> String {
    format!("No allocation found with ID {allocation_id} and CIDR {cidr}.")
}

// ---------------------------------------------------------------------------
// A pair that resolves
// ---------------------------------------------------------------------------

/// THE RULE, on the pairs that DO resolve: the pool hands the range back, answers the release
/// successful, and stops reporting the allocation.
///
/// The rows differ along how the allocation was made (the caller naming the range, the caller
/// naming only a size) and along how the request spells the range it names (canonically, and
/// with host bits set, which names the block the address is part of).
#[tokio::test]
async fn a_pair_that_resolves_gives_the_range_back() {
    // (case, the parameters that make the allocation, how the release spells its range)
    #[allow(clippy::type_complexity)]
    let rows: [(&str, &[(&str, &str)], fn(&str) -> String); 3] = [
        (
            "a caller's allocation of a named range, released by that range",
            &[("Cidr", "10.90.3.0/24")],
            |cidr: &str| cidr.to_string(),
        ),
        (
            "a caller's allocation of a chosen range, released by that range",
            &[("NetmaskLength", "28")],
            |cidr: &str| cidr.to_string(),
        ),
        (
            "an allocation released by a range spelled with host bits set",
            &[("Cidr", "10.90.4.0/22")],
            // The same block, written through an address inside it: a range names the block it
            // is part of, so this pair resolves to the same allocation.
            |_cidr: &str| "10.90.5.9/22".to_string(),
        ),
    ];

    for (case, allocation_params, spelling) in rows {
        let (router, _scope_id, pool_id) = pool_with_space(case).await;
        let mut params = vec![param("IpamPoolId", &pool_id)];
        for (name, value) in allocation_params {
            params.push(param(name, value));
        }
        let (allocation_id, cidr) = allocate(case, &router, &params).await;
        assert_eq!(
            held_ids(case, &router, &pool_id).await,
            vec![allocation_id.clone()],
            "case {case:?}: expected the pool to report the allocation it just made"
        );

        let released = spelling(&cidr);
        let body = ok(
            case,
            &router,
            RELEASE,
            &[
                param("IpamPoolId", &pool_id),
                param("IpamPoolAllocationId", &allocation_id),
                param("Cidr", &released),
            ],
        )
        .await;
        let success = element(&body, "success");
        assert_eq!(
            success.as_deref(),
            Some("true"),
            "case {case:?}: expected the release reported successful, got {body}"
        );
        let still = held_ids(case, &router, &pool_id).await;
        assert!(
            still.is_empty(),
            "case {case:?}: the released allocation is gone from the pool, got {still:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// A pair that resolves to nothing
// ---------------------------------------------------------------------------

/// Which half of the pair one refusal row gets wrong.
#[derive(Debug, Clone, Copy)]
enum Wrong {
    /// The id of an allocation the pool holds none of: well formed, minted by nothing.
    UnknownId(&'static str),
    /// The id of the allocation that was RELEASED a moment ago — the second release of one
    /// allocation.
    ReleasedId,
    /// A range of the pool's own space that this allocation does not hold.
    OtherRangeOfThePool(&'static str),
    /// A range the pool was never provisioned at all.
    RangeOutsideThePool(&'static str),
    /// The allocation named through a SECOND pool of the same IPAM, which holds none of it.
    ThroughAnotherPool,
}

/// THE RULE, on the pairs that resolve to NOTHING: HTTP 400 `InvalidParameterCombination` and
/// the one sentence EC2 words for that answer, built from the two values the request named —
/// and the pool's other allocations left exactly as they were.
///
/// The rows differ along which part of the request does not line up: the id, the range (inside
/// the pool's space and outside it) and the pool the pair is resolved in. The released-id row
/// is a release asked for twice, which is the same fact about the second request as an id that
/// was never minted.
#[tokio::test]
async fn a_pair_that_resolves_to_no_allocation_is_refused_in_one_sentence() {
    let case = "a pool holding two allocations";
    let (router, scope_id, pool_id) = pool_with_space(case).await;
    // The allocation under test, and a second one that no row names: what proves a refused
    // release gives nothing back.
    let (allocation_id, cidr) = allocate(
        case,
        &router,
        &[param("IpamPoolId", &pool_id), param("Cidr", "10.90.6.0/24")],
    )
    .await;
    let (untouched_id, _untouched_cidr) = allocate(
        case,
        &router,
        &[param("IpamPoolId", &pool_id), param("Cidr", "10.90.7.0/24")],
    )
    .await;
    // A second pool of the same IPAM, so one row can resolve the pair in a pool that holds no
    // such allocation.
    let other_pool_id = {
        let created = ok(
            case,
            &router,
            "CreateIpamPool",
            &[
                param("IpamScopeId", &scope_id),
                param("AddressFamily", ADDRESS_FAMILY),
                param("Locale", REGION),
            ],
        )
        .await;
        let other_pool_id = element(&created, "ipamPoolId")
            .unwrap_or_else(|| panic!("case {case:?}: no pool id in {created}"));
        ok(
            case,
            &router,
            "ProvisionIpamPoolCidr",
            &[
                param("IpamPoolId", &other_pool_id),
                param("Cidr", "10.92.0.0/16"),
            ],
        )
        .await;
        other_pool_id
    };

    // The released-id row comes LAST: it is the one row that first gives the allocation back,
    // so every row before it names an allocation the pool still holds.
    let rows: [(&str, Wrong); 5] = [
        (
            "an allocation id nothing minted",
            // Well formed as an allocation id, so the form question is not what refuses it.
            Wrong::UnknownId("ipam-pool-alloc-0123456789abcdef0"),
        ),
        (
            "a range of the pool the allocation does not hold",
            Wrong::OtherRangeOfThePool("10.91.6.0/24"),
        ),
        (
            "a range the pool was never provisioned",
            Wrong::RangeOutsideThePool("192.0.2.0/24"),
        ),
        ("the pair resolved in another pool", Wrong::ThroughAnotherPool),
        ("the same release asked for twice", Wrong::ReleasedId),
    ];

    for (row_case, wrong) in rows {
        // The allocation the released-id row names is given back first, which is what makes its
        // second release a pair that resolves to nothing.
        let mut expected_held = vec![allocation_id.clone(), untouched_id.clone()];
        if matches!(wrong, Wrong::ReleasedId) {
            ok(
                row_case,
                &router,
                RELEASE,
                &[
                    param("IpamPoolId", &pool_id),
                    param("IpamPoolAllocationId", &allocation_id),
                    param("Cidr", &cidr),
                ],
            )
            .await;
            expected_held = vec![untouched_id.clone()];
        }
        expected_held.sort();

        let (request_pool, request_id, request_cidr) = match wrong {
            Wrong::UnknownId(id) => (pool_id.clone(), id.to_string(), cidr.clone()),
            Wrong::ReleasedId => (pool_id.clone(), allocation_id.clone(), cidr.clone()),
            Wrong::OtherRangeOfThePool(other) | Wrong::RangeOutsideThePool(other) => {
                (pool_id.clone(), allocation_id.clone(), other.to_string())
            }
            Wrong::ThroughAnotherPool => {
                (other_pool_id.clone(), allocation_id.clone(), cidr.clone())
            }
        };
        let (status, body) = call(
            &router,
            RELEASE,
            &[
                param("IpamPoolId", &request_pool),
                param("IpamPoolAllocationId", &request_id),
                param("Cidr", &request_cidr),
            ],
        )
        .await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}/{row_case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with \
             body {body}"
        );
        let answered = error_code(&body);
        assert_eq!(
            answered, INVALID_PARAMETER_COMBINATION,
            "case {case:?}/{row_case:?}: expected the code {INVALID_PARAMETER_COMBINATION:?}, \
             got {answered:?} in {body}"
        );
        let message = error_message(&body);
        let expected = no_allocation_found(&request_id, &request_cidr);
        assert_eq!(
            message, expected,
            "case {case:?}/{row_case:?}: expected {expected:?}, got {message:?}"
        );

        let still = held_ids(case, &router, &pool_id).await;
        assert_eq!(
            still, expected_held,
            "case {case:?}/{row_case:?}: a refused release changes nothing, expected \
             {expected_held:?}, got {still:?}"
        );
    }
}
