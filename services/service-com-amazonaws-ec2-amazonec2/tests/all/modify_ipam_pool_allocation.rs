// SPDX-License-Identifier: CC0-1.0

//! `ModifyIpamPoolAllocation`, driven over the wire the service actually speaks (`ec2Query`,
//! through the crate's shared [`super::ec2_query`] harness).
//!
//! The rule under test: the description a request names REPLACES the one the allocation
//! carried, and a request naming none leaves it carrying none — "if you submit a null value,
//! the description is removed from the allocation"
//! (`ModifyIpamPoolAllocationRequest$Description`) — while every other member of the
//! allocation (its id, the range it assigns, what holds that range) is untouched. A
//! modification that answers 200 is COMMITTED, so `GetIpamPoolAllocations` reports the same
//! text afterwards; a modification that is refused changes nothing at all.
//!
//! The rows of [`a_modified_description_is_what_every_later_read_reports`] differ along what
//! the rule generalises over — whether the allocation had a description already, what kind of
//! text the new one is, and whether the request sets one or leaves it out — and the rows of
//! [`a_modification_reaches_an_allocation_whatever_holds_its_range`] along what holds the range
//! the allocation assigns, because the rule belongs to the ALLOCATION rather than to whichever
//! call made it. No single row is the specification.

use ec2::state::{
    ADDRESS_FAMILY_IPV4, DRY_RUN_OPERATION, DRY_RUN_OPERATION_MESSAGE, DRY_RUN_OPERATION_STATUS,
    INVALID_IPAM_POOL_ALLOCATION_ID_MALFORMED, INVALID_IPAM_POOL_ALLOCATION_ID_NOT_FOUND,
    IPAM_POOL_ALLOCATION_RESOURCE_TYPE_CUSTOM, IPAM_POOL_ALLOCATION_RESOURCE_TYPE_IPAM_POOL,
    IPAM_POOL_ALLOCATION_RESOURCE_TYPE_VPC, id_not_found_message,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{emulator, error_code, error_message};
use super::wire::{Param, child, child_text, document, param};

/// The Region every call here is signed for, and the locale of every pool it creates: "the
/// locale is the Amazon Web Services Region where this IPAM pool is available for allocations"
/// (`AllocateIpamPoolCidr`), so a pool a VPC of this Region takes space out of has to name it.
const REGION: &str = "us-east-1";

/// The space provisioned to the pool every test here allocates out of.
const POOL_SPACE: &str = "10.123.0.0/16";

/// The modification this suite drives.
const MODIFY: &str = "ModifyIpamPoolAllocation";

/// The read every allocation of this suite is proved through.
const GET_ALLOCATIONS: &str = "GetIpamPoolAllocations";

/// The HTTP status EC2 answers a refused request with.
const REFUSAL_STATUS: u16 = 400;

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

/// One element of a response body, or a panic naming the case and showing the body.
fn member(case: &str, body: &str, name: &str) -> String {
    super::ec2_query::element(body, name)
        .unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// What an allocation reports about itself: its id, the range it assigns, what holds that
/// range, and the description it carries — `None` when it carries none, which is how a
/// removed description reads on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportedAllocation {
    id: String,
    cidr: String,
    resource_type: String,
    description: Option<String>,
}

/// Every allocation `body` carries, in the order it reported them.
fn reported_all(case: &str, body: &str) -> Vec<ReportedAllocation> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "ipamPoolAllocationId").is_some())
        .map(|node| ReportedAllocation {
            id: child_text(node, "ipamPoolAllocationId").unwrap_or_default(),
            cidr: child_text(node, "cidr").unwrap_or_default(),
            resource_type: child_text(node, "resourceType").unwrap_or_default(),
            description: child_text(node, "description"),
        })
        .collect()
}

/// The single allocation `body` carries, or a panic naming the case.
fn reported_one(case: &str, body: &str) -> ReportedAllocation {
    let reported = reported_all(case, body);
    assert_eq!(
        reported.len(),
        1,
        "case {case:?}: expected exactly one allocation in {body}"
    );
    reported.into_iter().next().expect("one allocation")
}

/// What `GetIpamPoolAllocations` reports for the one allocation `allocation_id` names.
async fn read_back(
    case: &str,
    router: &MultiServiceRouter,
    pool_id: &str,
    allocation_id: &str,
) -> ReportedAllocation {
    let body = ok(
        case,
        router,
        GET_ALLOCATIONS,
        &[
            param("IpamPoolId", pool_id),
            param("IpamPoolAllocationId", allocation_id),
        ],
    )
    .await;
    reported_one(case, &body)
}

/// One IPAM pool of this Region with [`POOL_SPACE`] provisioned to it: the router, the scope
/// the pool lives in and the pool id.
async fn pool_with_space(case: &str) -> (MultiServiceRouter, String, String) {
    let (router, _engine) = emulator();
    let ipam = ok(case, &router, "CreateIpam", &[]).await;
    let scope_id = member(case, &ipam, "privateDefaultScopeId");
    let created = ok(
        case,
        &router,
        "CreateIpamPool",
        &[
            param("IpamScopeId", &scope_id),
            param("AddressFamily", ADDRESS_FAMILY_IPV4),
            param("Locale", REGION),
        ],
    )
    .await;
    let pool_id = member(case, &created, "ipamPoolId");
    ok(
        case,
        &router,
        "ProvisionIpamPoolCidr",
        &[param("IpamPoolId", &pool_id), param("Cidr", POOL_SPACE)],
    )
    .await;
    (router, scope_id, pool_id)
}

/// Allocate `cidr` out of the pool, with the description `description` if the request names
/// one, and answer the allocation as the allocate reported it.
async fn allocated(
    case: &str,
    router: &MultiServiceRouter,
    pool_id: &str,
    cidr: &str,
    description: Option<&str>,
) -> ReportedAllocation {
    let mut params = vec![param("IpamPoolId", pool_id), param("Cidr", cidr)];
    if let Some(description) = description {
        params.push(param("Description", description));
    }
    let body = ok(case, router, "AllocateIpamPoolCidr", &params).await;
    reported_one(case, &body)
}

/// The `ModifyIpamPoolAllocation` params for `allocation_id`, carrying `description` only when
/// the row names one — a row naming none is the "null value" the member documents.
fn modify_params(allocation_id: &str, description: Option<&str>) -> Vec<Param> {
    let mut params = vec![param("IpamPoolAllocationId", allocation_id)];
    if let Some(description) = description {
        params.push(param("Description", description));
    }
    params
}

// ---------------------------------------------------------------------------
// What a modification does to the description
// ---------------------------------------------------------------------------

/// One row of the modification table: the description the allocation was made with, the one
/// the request carries, and what every later read of the allocation must then report.
struct ModifyCase {
    case: &'static str,
    made_with: Option<&'static str>,
    /// The `Description` the request carries, if any; `None` is a request naming none.
    requested: Option<&'static str>,
    expected: Option<&'static str>,
}

/// RULE: a `ModifyIpamPoolAllocation` that answers 200 has COMMITTED its change, so the
/// allocation it answers and the allocation `GetIpamPoolAllocations` reports afterwards both
/// carry the description the request named — and none at all when the request named none,
/// which is what removes it.
#[tokio::test]
async fn a_modified_description_is_what_every_later_read_reports() {
    let cases = [
        ModifyCase {
            case: "a description on an allocation made without one",
            made_with: None,
            requested: Some("probe allocation"),
            expected: Some("probe allocation"),
        },
        ModifyCase {
            case: "a description replacing the one the allocate stored",
            made_with: Some("probe allocation"),
            requested: Some("probe allocation, renamed"),
            expected: Some("probe allocation, renamed"),
        },
        ModifyCase {
            case: "the same description again",
            made_with: Some("probe allocation"),
            requested: Some("probe allocation"),
            expected: Some("probe allocation"),
        },
        ModifyCase {
            case: "a single-character description",
            made_with: Some("probe allocation"),
            requested: Some("x"),
            expected: Some("x"),
        },
        ModifyCase {
            case: "a description of multibyte characters",
            made_with: Some("probe allocation"),
            requested: Some("réseau privé — 内部"),
            expected: Some("réseau privé — 内部"),
        },
        ModifyCase {
            case: "a request naming no description, on an allocation that had one",
            made_with: Some("probe allocation"),
            requested: None,
            expected: None,
        },
        ModifyCase {
            case: "a request naming empty text, on an allocation that had one",
            made_with: Some("probe allocation"),
            requested: Some(""),
            expected: None,
        },
        ModifyCase {
            case: "a request naming no description, on an allocation that had none",
            made_with: None,
            requested: None,
            expected: None,
        },
    ];

    for row in cases {
        let case = row.case;
        let (router, _scope_id, pool_id) = pool_with_space(case).await;
        let made = allocated(case, &router, &pool_id, "10.123.1.0/24", row.made_with).await;
        assert_eq!(
            made.description.as_deref(),
            row.made_with,
            "case {case:?}: the allocate must store the description it was given, got {made:?}"
        );

        let expected = ReportedAllocation {
            id: made.id.clone(),
            cidr: made.cidr.clone(),
            resource_type: made.resource_type.clone(),
            description: row.expected.map(str::to_string),
        };
        let body = ok(
            case,
            &router,
            MODIFY,
            &modify_params(&made.id, row.requested),
        )
        .await;
        let answered = reported_one(case, &body);
        assert_eq!(
            answered, expected,
            "case {case:?}: the modify must answer the allocation as it now stands, expected \
             {expected:?}, got {answered:?}"
        );

        let read = read_back(case, &router, &pool_id, &made.id).await;
        assert_eq!(
            read, expected,
            "case {case:?}: the read-back must report the modification, expected {expected:?}, \
             got {read:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Whatever holds the range
// ---------------------------------------------------------------------------

/// How the allocation of one row below came to be.
#[derive(Debug, Clone, Copy)]
enum MadeBy {
    /// `AllocateIpamPoolCidr` naming the range itself.
    CallerNamingTheRange(&'static str),
    /// `AllocateIpamPoolCidr` naming only how large a range it wants.
    CallerNamingASize(&'static str),
    /// `CreateVpc` taking the VPC's CIDR block out of the pool.
    AVpc(&'static str),
    /// `CreateIpamPool` within the pool, with a range provisioned to it out of this pool's
    /// space — the other assignment `IpamPoolAllocation` names.
    APoolWithin(&'static str),
}

/// RULE: the description is a member of the ALLOCATION, so a modification reaches one whatever
/// holds the range it assigns and however it came to be — and it reaches that allocation
/// alone, leaving every other allocation of the pool as it stood.
#[tokio::test]
async fn a_modification_reaches_an_allocation_whatever_holds_its_range() {
    // (case, how the allocation was made, the resource type it then reports)
    let rows: [(&str, MadeBy, &str); 4] = [
        (
            "a caller's allocation of a named range",
            MadeBy::CallerNamingTheRange("10.123.2.0/24"),
            IPAM_POOL_ALLOCATION_RESOURCE_TYPE_CUSTOM,
        ),
        (
            "a caller's allocation of a chosen range",
            MadeBy::CallerNamingASize("28"),
            IPAM_POOL_ALLOCATION_RESOURCE_TYPE_CUSTOM,
        ),
        (
            "the allocation a VPC holds",
            MadeBy::AVpc("20"),
            IPAM_POOL_ALLOCATION_RESOURCE_TYPE_VPC,
        ),
        (
            "the allocation a pool within this one holds",
            MadeBy::APoolWithin("18"),
            IPAM_POOL_ALLOCATION_RESOURCE_TYPE_IPAM_POOL,
        ),
    ];

    for (case, made_by, resource_type) in rows {
        let (router, scope_id, pool_id) = pool_with_space(case).await;
        // A second allocation of the same pool, which this modification must leave alone.
        let untouched = allocated(
            case,
            &router,
            &pool_id,
            "10.123.200.0/24",
            Some("the other allocation"),
        )
        .await;

        match made_by {
            MadeBy::CallerNamingTheRange(cidr) => {
                allocated(case, &router, &pool_id, cidr, None).await;
            }
            MadeBy::CallerNamingASize(netmask_length) => {
                ok(
                    case,
                    &router,
                    "AllocateIpamPoolCidr",
                    &[
                        param("IpamPoolId", &pool_id),
                        param("NetmaskLength", netmask_length),
                    ],
                )
                .await;
            }
            MadeBy::AVpc(netmask_length) => {
                ok(
                    case,
                    &router,
                    "CreateVpc",
                    &[
                        param("Ipv4IpamPoolId", &pool_id),
                        param("Ipv4NetmaskLength", netmask_length),
                    ],
                )
                .await;
            }
            MadeBy::APoolWithin(netmask_length) => {
                let within = ok(
                    case,
                    &router,
                    "CreateIpamPool",
                    &[
                        param("IpamScopeId", &scope_id),
                        param("AddressFamily", ADDRESS_FAMILY_IPV4),
                        param("Locale", REGION),
                        param("SourceIpamPoolId", &pool_id),
                    ],
                )
                .await;
                let within_id = member(case, &within, "ipamPoolId");
                ok(
                    case,
                    &router,
                    "ProvisionIpamPoolCidr",
                    &[
                        param("IpamPoolId", &within_id),
                        param("NetmaskLength", netmask_length),
                    ],
                )
                .await;
            }
        }

        // The allocation this row made is the one of the pool that is not the sibling above.
        let body = ok(
            case,
            &router,
            GET_ALLOCATIONS,
            &[param("IpamPoolId", &pool_id)],
        )
        .await;
        let subject = reported_all(case, &body)
            .into_iter()
            .find(|allocation| allocation.id != untouched.id)
            .unwrap_or_else(|| panic!("case {case:?}: the pool reports no second allocation"));
        assert_eq!(
            subject.resource_type, resource_type,
            "case {case:?}: expected the resource type {resource_type:?}, got {subject:?}"
        );

        let wanted = "the range this row allocated";
        let answered = reported_one(
            case,
            &ok(
                case,
                &router,
                MODIFY,
                &modify_params(&subject.id, Some(wanted)),
            )
            .await,
        );
        let expected = ReportedAllocation {
            description: Some(wanted.to_string()),
            ..subject.clone()
        };
        assert_eq!(
            answered, expected,
            "case {case:?}: expected {expected:?} from the modify, got {answered:?}"
        );
        let read = read_back(case, &router, &pool_id, &subject.id).await;
        assert_eq!(
            read, expected,
            "case {case:?}: expected {expected:?} from the read-back, got {read:?}"
        );

        let sibling = read_back(case, &router, &pool_id, &untouched.id).await;
        assert_eq!(
            sibling, untouched,
            "case {case:?}: the modification must leave every other allocation as it stood, \
             expected {untouched:?}, got {sibling:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// What a refused modification does
// ---------------------------------------------------------------------------

/// One row of the refusal table: what the request names instead, and the answer it earns.
struct RefusalRow {
    case: &'static str,
    /// The `IpamPoolAllocationId` the request names, or `None` to name the stored allocation.
    allocation_id: Option<&'static str>,
    /// Whether the request asks for a dry run.
    dry_run: bool,
    status: u16,
    code: &'static str,
}

/// RULE: a `ModifyIpamPoolAllocation` that is refused changes nothing — the allocation still
/// carries the description it carried before the call — and an id this account holds no
/// allocation for is refused as that resource's own `NotFound` rather than as a modification
/// that quietly did nothing.
#[tokio::test]
async fn a_refused_modification_changes_nothing() {
    let case = "a refused modification";
    let (router, _scope_id, pool_id) = pool_with_space(case).await;
    let made = allocated(
        case,
        &router,
        &pool_id,
        "10.123.3.0/24",
        Some("probe allocation"),
    )
    .await;

    let rows: [RefusalRow; 4] = [
        RefusalRow {
            case: "an id that is not an allocation id at all",
            allocation_id: Some("my-allocation"),
            dry_run: false,
            status: REFUSAL_STATUS,
            code: INVALID_IPAM_POOL_ALLOCATION_ID_MALFORMED,
        },
        RefusalRow {
            case: "an allocation this account does not hold",
            allocation_id: Some("ipam-pool-alloc-0123456789abcdef0"),
            dry_run: false,
            status: REFUSAL_STATUS,
            code: INVALID_IPAM_POOL_ALLOCATION_ID_NOT_FOUND,
        },
        RefusalRow {
            case: "an id of the wider opaque form this account does not hold either",
            allocation_id: Some("ipam-pool-alloc-0123456789abcdef0123456789abcdef"),
            dry_run: false,
            status: REFUSAL_STATUS,
            code: INVALID_IPAM_POOL_ALLOCATION_ID_NOT_FOUND,
        },
        RefusalRow {
            case: "the request that would have succeeded, as a dry run",
            allocation_id: None,
            dry_run: true,
            status: DRY_RUN_OPERATION_STATUS,
            code: DRY_RUN_OPERATION,
        },
    ];

    for row in rows {
        let row_case = row.case;
        let mut params = modify_params(
            row.allocation_id.unwrap_or(made.id.as_str()),
            Some("a description nothing must keep"),
        );
        if row.dry_run {
            params.push(param("DryRun", "true"));
        }
        let (status, body) = call(&router, MODIFY, &params).await;
        assert_eq!(
            status, row.status,
            "case {case:?}/{row_case:?}: expected HTTP {expected}, got {status} with body \
             {body}",
            expected = row.status,
        );
        let answered = error_code(&body);
        assert_eq!(
            answered, row.code,
            "case {case:?}/{row_case:?}: expected the code {code:?}, got {answered:?} in {body}",
            code = row.code,
        );
        let still = read_back(case, &router, &pool_id, &made.id).await;
        assert_eq!(
            still, made,
            "case {case:?}/{row_case:?}: a refused modification must change nothing, expected \
             {made:?}, got {still:?}"
        );
    }

    // The two refusals that name a value back to the caller say so in this crate's one
    // sentence for that cause, built from the id the REQUEST named.
    for named in [
        "ipam-pool-alloc-0123456789abcdef0",
        "ipam-pool-alloc-0123456789abcdef0123456789abcdef",
    ] {
        let (_status, body) = call(&router, MODIFY, &modify_params(named, Some("x"))).await;
        let message = error_message(&body);
        let expected = id_not_found_message(ec2::state::IPAM_POOL_ALLOCATION_ID_KIND, named);
        assert_eq!(
            message, expected,
            "case {case:?}: expected the sentence {expected:?} for {named:?}, got {message:?}"
        );
    }

    // The dry run above is the request that would have succeeded, and says so in AWS's own
    // sentence for that answer.
    let mut params = modify_params(&made.id, Some("a description nothing must keep"));
    params.push(param("DryRun", "true"));
    let (_status, body) = call(&router, MODIFY, &params).await;
    let message = error_message(&body);
    assert_eq!(
        message, DRY_RUN_OPERATION_MESSAGE,
        "case {case:?}: expected the dry-run sentence {DRY_RUN_OPERATION_MESSAGE:?}, got \
         {message:?}"
    );
}
