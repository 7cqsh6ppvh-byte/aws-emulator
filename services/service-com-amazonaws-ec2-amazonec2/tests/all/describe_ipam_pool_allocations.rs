// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `DescribeIpamPoolAllocations`, driven over the wire the service
//! actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=…`, answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rules under test:
//!
//! * the read reports the allocations the account holds ACROSS ALL POOLS — "you can describe
//!   all allocations owned by you across all pools" — every member exactly as the per-pool
//!   `GetIpamPoolAllocations` reports it, so the two reads of one store cannot disagree about
//!   one range;
//! * `IpamPoolAllocationIds` narrows the answer to the named allocations and nothing else —
//!   "if you specify IpamPoolAllocationIds, the results include only the specified
//!   allocations";
//! * a filter selects by the value the report SHOWS for that member, filters joined with AND
//!   and one filter's values with OR, and a filter name the operation does not resolve is
//!   refused rather than read as "no results";
//! * a request the contract does not admit is refused with EC2's own code for the cause — a
//!   malformed id, an id the account holds no allocation for, a page token this service did not
//!   mint, a permission check — and changes nothing a later caller sees;
//! * the read is a REPORT: two calls in a row answer the same thing, and an allocation stops
//!   being reported exactly when it stops holding its range.
//!
//! Each table row is a distinct input along what those generalise over: which pool the range
//! came out of, what holds it (a caller, a VPC, a pool within another), whether the caller
//! named the range or only its size, which KIND of member a filter compares, how many values
//! that filter names, how many filters are joined, and how many ids the request names.

use std::collections::BTreeSet;

use ec2::state::{
    ADDRESS_FAMILY_IPV4, DRY_RUN_OPERATION, DRY_RUN_OPERATION_MESSAGE, DRY_RUN_OPERATION_STATUS,
    INVALID_IPAM_POOL_ALLOCATION_ID_MALFORMED, INVALID_IPAM_POOL_ALLOCATION_ID_NOT_FOUND,
    INVALID_PAGINATION_TOKEN, INVALID_PARAMETER_VALUE,
    IPAM_POOL_ALLOCATION_RESOURCE_TYPE_CUSTOM, IPAM_POOL_ALLOCATION_RESOURCE_TYPE_IPAM_POOL,
    IPAM_POOL_ALLOCATION_RESOURCE_TYPE_VPC,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, emulator, error_code, error_message};
use super::wire::{Param, child_text, document, param};

/// The Region every call here is signed for, and the locale of every pool it creates: "the
/// locale is the Amazon Web Services Region where this IPAM pool is available for allocations"
/// (`AllocateIpamPoolCidr`), so a pool a VPC of this Region takes space out of has to name it.
const REGION: &str = "us-east-1";

/// The space provisioned to the first pool of a fixture.
const POOL_A_SPACE: &str = "10.90.0.0/16";

/// The space provisioned to the second pool of a fixture — a different pool of the same IPAM,
/// which is what makes "across all pools" an observable rule rather than a wording.
const POOL_B_SPACE: &str = "10.91.0.0/16";

/// The HTTP status EC2 answers a refused request with.
const REFUSAL_STATUS: u16 = 400;

/// The read under test.
const DESCRIBE: &str = "DescribeIpamPoolAllocations";

/// The per-pool read whose answer this one has to agree with.
const GET: &str = "GetIpamPoolAllocations";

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
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// One IPAM pool allocation as a response reports it: every member the model declares for the
/// shape, read off the wire.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ReportedAllocation {
    /// `cidr`, the range the allocation assigns — first so a sorted set of these reads in
    /// range order.
    cidr: String,
    /// `ipamPoolAllocationId`, the allocation's own id.
    id: String,
    /// `description`, when the caller gave one.
    description: Option<String>,
    /// `resourceType`, what holds the range.
    resource_type: Option<String>,
    /// `resourceId`, the resource holding it, when one does.
    resource_id: Option<String>,
    /// `resourceRegion`, where the space is held.
    resource_region: Option<String>,
    /// `resourceOwner`, the account that owns it.
    resource_owner: Option<String>,
}

/// Every allocation `body` carries, sorted by range so two reads of one store compare equal
/// whatever order they reported them in.
fn reported(case: &str, body: &str) -> Vec<ReportedAllocation> {
    let parsed = document(case, body);
    let mut found: Vec<ReportedAllocation> = parsed
        .descendants()
        .filter(|node| node.is_element() && child_text(*node, "ipamPoolAllocationId").is_some())
        .map(|node| ReportedAllocation {
            cidr: child_text(node, "cidr").unwrap_or_default(),
            id: child_text(node, "ipamPoolAllocationId").unwrap_or_default(),
            description: child_text(node, "description"),
            resource_type: child_text(node, "resourceType"),
            resource_id: child_text(node, "resourceId"),
            resource_region: child_text(node, "resourceRegion"),
            resource_owner: child_text(node, "resourceOwner"),
        })
        .collect();
    found.sort();
    found
}

/// What `DescribeIpamPoolAllocations` reports for `params`, as a sorted list.
async fn described(
    case: &str,
    router: &MultiServiceRouter,
    params: &[Param],
) -> Vec<ReportedAllocation> {
    let body = ok(case, router, DESCRIBE, params).await;
    reported(case, &body)
}

/// What the per-pool `GetIpamPoolAllocations` reports for one pool, as a sorted list.
async fn held(case: &str, router: &MultiServiceRouter, pool_id: &str) -> Vec<ReportedAllocation> {
    let body = ok(case, router, GET, &[param("IpamPoolId", pool_id)]).await;
    reported(case, &body)
}

/// The ranges of a reported set, which is how a table row names the allocations it expects.
fn ranges(reported: &[ReportedAllocation]) -> BTreeSet<String> {
    reported
        .iter()
        .map(|allocation| allocation.cidr.clone())
        .collect()
}

/// The fixture every test here reads: two pools of one IPAM, each with space provisioned, and
/// the allocations made out of them.
struct Fixture {
    /// The emulator the calls go through.
    router: MultiServiceRouter,
    /// The first pool.
    pool_a: String,
    /// The second pool.
    pool_b: String,
    /// The VPC that holds a range out of the first pool.
    vpc_id: String,
    /// The pool created WITHIN the second pool, which holds a range out of it.
    inner_pool: String,
}

/// Two pools of one IPAM with every kind of allocation `IpamPoolAllocation` names made out of
/// them: a caller naming the range, a caller naming only a size, a VPC created out of a pool,
/// and a pool created within one.
async fn fixture(case: &str) -> Fixture {
    let (router, _engine) = emulator();
    let ipam = ok(case, &router, "CreateIpam", &[]).await;
    let scope_id = member(case, &ipam, "privateDefaultScopeId");

    let mut pools = Vec::new();
    for space in [POOL_A_SPACE, POOL_B_SPACE] {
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
            &[param("IpamPoolId", &pool_id), param("Cidr", space)],
        )
        .await;
        pools.push(pool_id);
    }
    let pool_a = pools[0].clone();
    let pool_b = pools[1].clone();

    // A caller naming the range itself, with a description, out of the first pool.
    ok(
        case,
        &router,
        "AllocateIpamPoolCidr",
        &[
            param("IpamPoolId", &pool_a),
            param("Cidr", "10.90.128.0/24"),
            param("Description", "the named range"),
        ],
    )
    .await;
    // A caller naming only how large a range it wants, out of the second pool.
    ok(
        case,
        &router,
        "AllocateIpamPoolCidr",
        &[param("IpamPoolId", &pool_b), param("NetmaskLength", "24")],
    )
    .await;
    // A VPC created out of the first pool, which holds its CIDR block as an allocation.
    let vpc = ok(
        case,
        &router,
        "CreateVpc",
        &[
            param("Ipv4IpamPoolId", &pool_a),
            param("Ipv4NetmaskLength", "20"),
        ],
    )
    .await;
    let vpc_id = member(case, &vpc, "vpcId");
    // A pool within the second pool, with a range provisioned to it out of that pool's space.
    let inner = ok(
        case,
        &router,
        "CreateIpamPool",
        &[
            param("IpamScopeId", &scope_id),
            param("AddressFamily", ADDRESS_FAMILY_IPV4),
            param("Locale", REGION),
            param("SourceIpamPoolId", &pool_b),
        ],
    )
    .await;
    let inner_pool = member(case, &inner, "ipamPoolId");
    ok(
        case,
        &router,
        "ProvisionIpamPoolCidr",
        &[
            param("IpamPoolId", &inner_pool),
            param("NetmaskLength", "20"),
        ],
    )
    .await;

    Fixture {
        router,
        pool_a,
        pool_b,
        vpc_id,
        inner_pool,
    }
}

// ---------------------------------------------------------------------------
// Every allocation the account holds, across every pool
// ---------------------------------------------------------------------------

/// THE RULE: the read reports the allocations the account holds across ALL pools, each exactly
/// as the per-pool read reports it.
///
/// The rows of this table are the allocations themselves: they differ along which pool the
/// range came out of and along what holds it, which is what decides the resource type and the
/// resource id each one reports.
#[tokio::test]
async fn describe_reports_every_allocation_of_every_pool() {
    let case = "two pools with every kind of allocation";
    let fixture = fixture(case).await;

    let from_pool_a = held(case, &fixture.router, &fixture.pool_a).await;
    let from_pool_b = held(case, &fixture.router, &fixture.pool_b).await;
    assert_eq!(
        from_pool_a.len(),
        2,
        "case {case:?}: the first pool holds the caller's named range and the VPC's, got \
         {from_pool_a:?}"
    );
    assert_eq!(
        from_pool_b.len(),
        2,
        "case {case:?}: the second pool holds the caller's chosen range and the inner pool's, \
         got {from_pool_b:?}"
    );

    let mut union: Vec<ReportedAllocation> = from_pool_a.clone();
    union.extend(from_pool_b.clone());
    union.sort();
    let all = described(case, &fixture.router, &[]).await;
    assert_eq!(
        all, union,
        "case {case:?}: the read must report every allocation of every pool, exactly as the \
         per-pool read does, got {all:?}"
    );

    // What each row carries follows from how its range came to be held, so each is pinned on
    // its own: the resource type of the holder, the holder's id where there is one, the Region
    // the pool allocates in and the account that owns it.
    let account = engine::emulator_account_id().to_string();
    let rows: [(&str, &str, Option<String>, Option<&str>); 4] = [
        (
            "the caller's allocation of a named range",
            "10.90.128.0/24",
            None,
            Some(IPAM_POOL_ALLOCATION_RESOURCE_TYPE_CUSTOM),
        ),
        (
            "the caller's allocation of a chosen range",
            "10.91.0.0/24",
            None,
            Some(IPAM_POOL_ALLOCATION_RESOURCE_TYPE_CUSTOM),
        ),
        (
            "the allocation the VPC holds",
            "10.90.0.0/20",
            Some(fixture.vpc_id.clone()),
            Some(IPAM_POOL_ALLOCATION_RESOURCE_TYPE_VPC),
        ),
        (
            "the allocation the pool within the second pool holds",
            "10.91.16.0/20",
            Some(fixture.inner_pool.clone()),
            Some(IPAM_POOL_ALLOCATION_RESOURCE_TYPE_IPAM_POOL),
        ),
    ];
    for (row, cidr, resource_id, resource_type) in rows {
        let found = all
            .iter()
            .find(|allocation| allocation.cidr == cidr)
            .unwrap_or_else(|| {
                panic!("case {case:?}/{row:?}: expected the range {cidr:?} among {all:?}")
            });
        assert_eq!(
            found.resource_type.as_deref(),
            resource_type,
            "case {case:?}/{row:?}: expected the resource type {resource_type:?}, got {found:?}"
        );
        assert_eq!(
            found.resource_id, resource_id,
            "case {case:?}/{row:?}: expected the resource id {resource_id:?}, got {found:?}"
        );
        assert_eq!(
            found.resource_region.as_deref(),
            Some(REGION),
            "case {case:?}/{row:?}: the range is held in the pool's own Region, got {found:?}"
        );
        assert_eq!(
            found.resource_owner.as_deref(),
            Some(account.as_str()),
            "case {case:?}/{row:?}: expected the owner {account:?}, got {found:?}"
        );
    }

    // "This value is null when there are no more results to return": a page the store can
    // serve whole carries no token at all.
    let body = ok(case, &fixture.router, DESCRIBE, &[]).await;
    assert_eq!(
        element(&body, "nextToken"),
        None,
        "case {case:?}: no token once there are no more results to return, got {body}"
    );

    // An account holding no allocation at all is reported as an empty set rather than refused.
    let (router, _engine) = emulator();
    let empty = described("an account with no allocations", &router, &[]).await;
    assert!(
        empty.is_empty(),
        "case {case:?}: a store with no allocations reports none, got {empty:?}"
    );
}

// ---------------------------------------------------------------------------
// Narrowing to the ids the request names
// ---------------------------------------------------------------------------

/// THE RULE: "if you specify IpamPoolAllocationIds, the results include only the specified
/// allocations".
///
/// The rows differ along how many ids the request names and along which pools those ids come
/// out of, which is what makes "across all pools" hold for a narrowed read too.
#[tokio::test]
async fn describe_narrows_to_the_allocation_ids_the_request_names() {
    let case = "ids named across pools";
    let fixture = fixture(case).await;
    let all = described(case, &fixture.router, &[]).await;
    let by_range = |cidr: &str| -> ReportedAllocation {
        all.iter()
            .find(|allocation| allocation.cidr == cidr)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected the range {cidr:?} among {all:?}"))
    };
    let named = by_range("10.90.128.0/24");
    let chosen = by_range("10.91.0.0/24");
    let vpcs = by_range("10.90.0.0/20");

    // (case, the allocations the request names)
    let rows: [(&str, Vec<ReportedAllocation>); 4] = [
        ("one allocation", vec![named.clone()]),
        (
            "two allocations out of two different pools",
            vec![named.clone(), chosen.clone()],
        ),
        (
            "two allocations out of one pool",
            vec![named.clone(), vpcs.clone()],
        ),
        ("every allocation the account holds", all.clone()),
    ];

    for (row, wanted) in rows {
        let params: Vec<Param> = wanted
            .iter()
            .enumerate()
            .map(|(index, allocation)| {
                param(
                    &format!("IpamPoolAllocationId.{}", index + 1),
                    &allocation.id,
                )
            })
            .collect();
        let answered = described(case, &fixture.router, &params).await;
        let mut expected = wanted.clone();
        expected.sort();
        assert_eq!(
            answered, expected,
            "case {case:?}/{row:?}: the results include only the specified allocations, got \
             {answered:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Filters
// ---------------------------------------------------------------------------

/// THE RULE: a filter selects by the value the report SHOWS for that member, several filters
/// joined with an AND and one filter's values with an OR.
///
/// The rows differ along which member the filter compares — the range, the caller's
/// description, what holds the range, the holder's id, the Region, the owner, the allocation's
/// own id — along whether the value is exact or carries EC2's wildcards, along how many values
/// one filter names, and along how many filters are joined.
#[tokio::test]
async fn describe_filters_select_by_the_reported_value() {
    let case = "filters over the reported members";
    let fixture = fixture(case).await;
    let all = described(case, &fixture.router, &[]).await;
    let account = engine::emulator_account_id().to_string();
    let named_id = all
        .iter()
        .find(|allocation| allocation.cidr == "10.90.128.0/24")
        .map(|allocation| allocation.id.clone())
        .unwrap_or_else(|| panic!("case {case:?}: expected the named range among {all:?}"));

    // (case, the filter parameters, the ranges that must come back)
    let rows: [(&str, Vec<Param>, Vec<&str>); 9] = [
        (
            "an exact range",
            vec![
                param("Filter.1.Name", "cidr"),
                param("Filter.1.Value.1", "10.90.128.0/24"),
            ],
            vec!["10.90.128.0/24"],
        ),
        (
            "a range pattern with EC2's wildcard",
            vec![
                param("Filter.1.Name", "cidr"),
                param("Filter.1.Value.1", "10.91.*"),
            ],
            vec!["10.91.0.0/24", "10.91.16.0/20"],
        ),
        (
            "the caller's description",
            vec![
                param("Filter.1.Name", "description"),
                param("Filter.1.Value.1", "the named range"),
            ],
            vec!["10.90.128.0/24"],
        ),
        (
            "what holds the range",
            vec![
                param("Filter.1.Name", "resource-type"),
                param("Filter.1.Value.1", IPAM_POOL_ALLOCATION_RESOURCE_TYPE_CUSTOM),
            ],
            vec!["10.90.128.0/24", "10.91.0.0/24"],
        ),
        (
            "two values of one filter, joined with an OR",
            vec![
                param("Filter.1.Name", "resource-type"),
                param("Filter.1.Value.1", IPAM_POOL_ALLOCATION_RESOURCE_TYPE_VPC),
                param(
                    "Filter.1.Value.2",
                    IPAM_POOL_ALLOCATION_RESOURCE_TYPE_IPAM_POOL,
                ),
            ],
            vec!["10.90.0.0/20", "10.91.16.0/20"],
        ),
        (
            "the holder's own id",
            vec![
                param("Filter.1.Name", "resource-id"),
                param("Filter.1.Value.1", &fixture.vpc_id),
            ],
            vec!["10.90.0.0/20"],
        ),
        (
            "the Region the space is held in",
            vec![
                param("Filter.1.Name", "resource-region"),
                param("Filter.1.Value.1", REGION),
            ],
            vec![
                "10.90.0.0/20",
                "10.90.128.0/24",
                "10.91.0.0/24",
                "10.91.16.0/20",
            ],
        ),
        (
            "the account that owns the allocations",
            vec![
                param("Filter.1.Name", "resource-owner"),
                param("Filter.1.Value.1", &account),
            ],
            vec![
                "10.90.0.0/20",
                "10.90.128.0/24",
                "10.91.0.0/24",
                "10.91.16.0/20",
            ],
        ),
        (
            "two filters, joined with an AND",
            vec![
                param("Filter.1.Name", "resource-type"),
                param("Filter.1.Value.1", IPAM_POOL_ALLOCATION_RESOURCE_TYPE_CUSTOM),
                param("Filter.2.Name", "ipam-pool-allocation-id"),
                param("Filter.2.Value.1", &named_id),
            ],
            vec!["10.90.128.0/24"],
        ),
    ];

    for (row, params, wanted) in rows {
        let answered = described(case, &fixture.router, &params).await;
        let expected: BTreeSet<String> = wanted.iter().map(|cidr| (*cidr).to_string()).collect();
        assert_eq!(
            ranges(&answered),
            expected,
            "case {case:?}/{row:?}: expected the ranges {expected:?}, got {answered:?}"
        );
    }

    // A filter that matches nothing is an empty answer, not a refusal: the name resolves, the
    // value simply selects no allocation.
    let answered = described(
        case,
        &fixture.router,
        &[
            param("Filter.1.Name", "cidr"),
            param("Filter.1.Value.1", "192.0.2.0/24"),
        ],
    )
    .await;
    assert!(
        answered.is_empty(),
        "case {case:?}: a filter value nothing matches selects nothing, got {answered:?}"
    );
}

// ---------------------------------------------------------------------------
// What the contract does not admit
// ---------------------------------------------------------------------------

/// THE RULE: a request this operation's contract does not admit is refused with EC2's own code
/// for the cause, and a refused read changes nothing a later caller sees.
///
/// The rows differ along the cause: the FORM of an id, an id nothing resolves, a filter name
/// the operation does not resolve, a page token this service did not mint, and the permission
/// check `DryRun` asks for.
#[tokio::test]
async fn describe_refuses_what_its_contract_does_not_admit() {
    let case = "refusals";
    let fixture = fixture(case).await;
    let before = described(case, &fixture.router, &[]).await;

    // (case, the parameters, the status, the code)
    let rows: [(&str, Vec<Param>, u16, &str); 6] = [
        (
            "a value that is not an allocation id at all",
            vec![param("IpamPoolAllocationId.1", "my-allocation")],
            REFUSAL_STATUS,
            INVALID_IPAM_POOL_ALLOCATION_ID_MALFORMED,
        ),
        (
            "an allocation the account does not hold",
            vec![param(
                "IpamPoolAllocationId.1",
                "ipam-pool-alloc-0123456789abcdef0",
            )],
            REFUSAL_STATUS,
            INVALID_IPAM_POOL_ALLOCATION_ID_NOT_FOUND,
        ),
        (
            "one known id beside one nothing resolves",
            vec![
                param("IpamPoolAllocationId.1", &before[0].id),
                param(
                    "IpamPoolAllocationId.2",
                    "ipam-pool-alloc-00000000000000000",
                ),
            ],
            REFUSAL_STATUS,
            INVALID_IPAM_POOL_ALLOCATION_ID_NOT_FOUND,
        ),
        (
            "a filter name this operation does not resolve",
            vec![
                param("Filter.1.Name", "ipam-pool-id"),
                param("Filter.1.Value.1", &fixture.pool_a),
            ],
            REFUSAL_STATUS,
            INVALID_PARAMETER_VALUE,
        ),
        (
            "a page token this service did not mint",
            vec![param("NextToken", "not-a-token-this-service-minted")],
            REFUSAL_STATUS,
            INVALID_PAGINATION_TOKEN,
        ),
        (
            "the request that would have succeeded, as a dry run",
            vec![param("DryRun", "true")],
            DRY_RUN_OPERATION_STATUS,
            DRY_RUN_OPERATION,
        ),
    ];

    for (row, params, status, code) in rows {
        let (answered_status, body) = call(&fixture.router, DESCRIBE, &params).await;
        assert_eq!(
            answered_status, status,
            "case {case:?}/{row:?}: expected HTTP {status}, got {answered_status} with body \
             {body}"
        );
        let answered = error_code(&body);
        assert_eq!(
            answered, code,
            "case {case:?}/{row:?}: expected the code {code:?}, got {answered:?} in {body}"
        );
        let after = described(case, &fixture.router, &[]).await;
        assert_eq!(
            after, before,
            "case {case:?}/{row:?}: a refused read must change nothing, got {after:?}"
        );
    }

    // The refusal for an id nothing resolves names the kind of id and the value the REQUEST
    // gave, which is how EC2 words that cause.
    let unknown = "ipam-pool-alloc-0123456789abcdef0";
    let (_status, body) = call(
        &fixture.router,
        DESCRIBE,
        &[param("IpamPoolAllocationId.1", unknown)],
    )
    .await;
    let message = error_message(&body);
    assert_eq!(
        message,
        format!("The ipam-pool-allocation ID '{unknown}' does not exist"),
        "case {case:?}: expected EC2's sentence for an id nothing resolves, got {message:?}"
    );

    // And the dry run is the request that WOULD have succeeded, in AWS's own sentence for that
    // answer.
    let (_status, body) = call(&fixture.router, DESCRIBE, &[param("DryRun", "true")]).await;
    let message = error_message(&body);
    assert_eq!(
        message, DRY_RUN_OPERATION_MESSAGE,
        "case {case:?}: expected the dry-run sentence {DRY_RUN_OPERATION_MESSAGE:?}, got \
         {message:?}"
    );
}

// ---------------------------------------------------------------------------
// The read is a report
// ---------------------------------------------------------------------------

/// THE RULE: the read reports, and an allocation stops being reported exactly when it stops
/// holding its range.
///
/// The rows differ along how the range was given back: a caller releasing the allocation, and
/// deleting the resource that held it.
#[tokio::test]
async fn describe_reports_and_a_released_allocation_leaves_it() {
    let case = "a report, then the releases";
    let fixture = fixture(case).await;

    // Two reads in a row answer the same thing: the read is not a mutation.
    let first = described(case, &fixture.router, &[]).await;
    let second = described(case, &fixture.router, &[]).await;
    assert_eq!(
        first, second,
        "case {case:?}: two reads in a row must answer the same thing, got {second:?}"
    );

    let by_range = |cidr: &str| -> ReportedAllocation {
        first
            .iter()
            .find(|allocation| allocation.cidr == cidr)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected the range {cidr:?} among {first:?}"))
    };
    let released = by_range("10.90.128.0/24");
    let vpcs = by_range("10.90.0.0/20");

    // A caller releasing its own allocation.
    ok(
        case,
        &fixture.router,
        "ReleaseIpamPoolAllocation",
        &[
            param("IpamPoolId", &fixture.pool_a),
            param("IpamPoolAllocationId", &released.id),
            param("Cidr", &released.cidr),
        ],
    )
    .await;
    let after = described(case, &fixture.router, &[]).await;
    assert!(
        !after.contains(&released),
        "case {case:?}: a released allocation is no longer reported, got {after:?}"
    );
    assert!(
        after.contains(&vpcs),
        "case {case:?}: releasing one allocation leaves the others, got {after:?}"
    );

    // Deleting the resource that holds a range gives that range back too.
    ok(
        case,
        &fixture.router,
        "DeleteVpc",
        &[param("VpcId", &fixture.vpc_id)],
    )
    .await;
    let after = described(case, &fixture.router, &[]).await;
    assert!(
        !after.contains(&vpcs),
        "case {case:?}: the allocation a deleted VPC held is no longer reported, got {after:?}"
    );
    assert_eq!(
        after,
        held(case, &fixture.router, &fixture.pool_b).await,
        "case {case:?}: what is left is exactly what the second pool still holds, got {after:?}"
    );
}
