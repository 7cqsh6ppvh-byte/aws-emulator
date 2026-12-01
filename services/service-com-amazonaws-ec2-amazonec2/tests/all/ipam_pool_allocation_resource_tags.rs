// SPDX-License-Identifier: CC0-1.0

//! The REFUSAL a pool's `AllocationResourceTags` gate answers, driven over `ec2Query`
//! (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: a resource takes space out of an IPAM pool only when it carries EVERY
//! key/value pair the pool requires of the resources that use its CIDRs ("resources that do not
//! have these tags will not be allowed to allocate space from the pool",
//! `IpamPool$AllocationResourceTags`); a resource missing any one of them is refused with HTTP
//! 400, `InvalidParameterValue` and the one fixed sentence EC2 answers this class with
//! ([`MISSING_TAGS_MESSAGE`]), leaving the pool's allocation set untouched.
//!
//! The rows differ along what the rule generalises over: how many pairs the pool requires, WHY
//! the resource does not satisfy them (no tags at all, the required key under another value, a
//! value differing only in case, another key entirely, only some of several required pairs),
//! and which keys and values the pool picked. The sentence carries no value of the request or
//! of the pool, so every row is asserted against the same text and against its not naming the
//! pool or the tag the row withheld.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, error_code, error_message, tag_specification};
use super::wire::{param, Param};

/// The Region every call here is signed for, which is therefore the locale a pool a VPC of this
/// Region takes space out of has to name.
const REGION: &str = "us-east-1";

/// The space provisioned to every pool below, large enough for the /24 each row asks for.
const POOL_SPACE: &str = "10.100.0.0/16";

/// The sentence EC2 answers a resource that does not carry the tags the pool requires, spelled
/// out here rather than read off the crate, so a later edit to the constant the handler returns
/// cannot keep this suite green while the wording stops being the service's.
const MISSING_TAGS_MESSAGE: &str =
    "The resource is missing one or more of the resource tags required by the IPAM pool.";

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

/// One element of a response body, or a panic naming the case.
fn member(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// A fresh emulator holding one pool that requires `required`, with [`POOL_SPACE`] provisioned
/// to it: the router and the pool id.
async fn pool_requiring(
    case: &str,
    required: &[(&str, &str)],
) -> (MultiServiceRouter, String) {
    let (router, _engine) = super::ec2_query::emulator();
    let ipam = ok(case, &router, "CreateIpam", &[]).await;
    let scope_id = member(case, &ipam, "privateDefaultScopeId");
    let mut params = vec![
        param("IpamScopeId", &scope_id),
        param("AddressFamily", ec2::state::ADDRESS_FAMILY_IPV4),
        param("Locale", REGION),
    ];
    for (index, (key, value)) in required.iter().enumerate() {
        let index = index + 1;
        params.push(param(&format!("AllocationResourceTag.{index}.Key"), key));
        params.push(param(&format!("AllocationResourceTag.{index}.Value"), value));
    }
    let created = ok(case, &router, "CreateIpamPool", &params).await;
    let pool_id = member(case, &created, "ipamPoolId");
    ok(
        case,
        &router,
        "ProvisionIpamPoolCidr",
        &[param("IpamPoolId", &pool_id), param("Cidr", POOL_SPACE)],
    )
    .await;
    (router, pool_id)
}

/// The CIDRs `GetIpamPoolAllocations` reports for `pool_id`.
async fn allocated_cidrs(case: &str, router: &MultiServiceRouter, pool_id: &str) -> Vec<String> {
    let body = ok(
        case,
        router,
        "GetIpamPoolAllocations",
        &[param("IpamPoolId", pool_id)],
    )
    .await;
    elements(&body, "cidr")
}

/// One row: the pool's requirement, the tags the VPC is created with, and whether the pool
/// allocates to it.
struct Row {
    /// What makes this row different from the ones beside it.
    case: &'static str,
    /// The pairs the pool requires of the resources that use its CIDRs.
    required: &'static [(&'static str, &'static str)],
    /// The resource type the create's one tag specification names.
    tagged_type: &'static str,
    /// The tags the create carries for that type.
    tags: &'static [(&'static str, &'static str)],
    /// Whether the pool allocates to the VPC the row creates.
    served: bool,
}

/// The rows: a pool requiring one pair and a pool requiring two, against every way a resource
/// can fail to carry them and the ways it can carry them.
const ROWS: &[Row] = &[
    Row {
        case: "one required pair, no tags at all",
        required: &[("env", "dev")],
        tagged_type: "vpc",
        tags: &[],
        served: false,
    },
    Row {
        case: "one required pair, the required key under another value",
        required: &[("env", "dev")],
        tagged_type: "vpc",
        tags: &[("env", "prod")],
        served: false,
    },
    Row {
        case: "one required pair, the value differing only in case",
        required: &[("env", "dev")],
        tagged_type: "vpc",
        tags: &[("env", "Dev")],
        served: false,
    },
    Row {
        case: "one required pair, another key entirely",
        required: &[("env", "dev")],
        tagged_type: "vpc",
        tags: &[("Name", "dev")],
        served: false,
    },
    Row {
        case: "one required pair, carried exactly",
        required: &[("env", "dev")],
        tagged_type: "vpc",
        tags: &[("env", "dev")],
        served: true,
    },
    Row {
        case: "two required pairs, only the first carried",
        required: &[("Owner", "TeamA"), ("Tier", "web")],
        tagged_type: "vpc",
        tags: &[("Owner", "TeamA")],
        served: false,
    },
    Row {
        case: "two required pairs, only the second carried",
        required: &[("Owner", "TeamA"), ("Tier", "web")],
        tagged_type: "vpc",
        tags: &[("Tier", "web")],
        served: false,
    },
    Row {
        case: "two required pairs, both carried beside one the pool never asked for",
        required: &[("Owner", "TeamA"), ("Tier", "web")],
        tagged_type: "vpc",
        tags: &[("Owner", "TeamA"), ("Tier", "web"), ("Name", "anything")],
        served: true,
    },
    Row {
        case: "a pool requiring nothing, against an untagged VPC",
        required: &[],
        tagged_type: "vpc",
        tags: &[],
        served: true,
    },
];

/// THE RULE: the pool allocates only to a resource carrying every pair it requires, and every
/// refusal is the one fixed sentence.
#[tokio::test]
async fn a_pool_requiring_resource_tags_allocates_only_to_a_resource_carrying_them() {
    for row in ROWS {
        let case = row.case;
        // A fresh emulator per row, so one row's pool and VPC cannot be what another row reads.
        let (router, pool_id) = pool_requiring(case, row.required).await;
        let mut request = vec![
            param("Ipv4IpamPoolId", &pool_id),
            param("Ipv4NetmaskLength", "24"),
        ];
        // The shared builder leaves the specification out entirely for a row carrying no tag.
        request.extend(tag_specification(row.tagged_type, row.tags));
        let (status, body) = call(&router, "CreateVpc", &request).await;

        if row.served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the VPC to be served, got {status} with body {body}"
            );
            let cidr_block = member(case, &body, "cidrBlock");
            let vpc_id = member(case, &body, "vpcId");
            assert_eq!(
                allocated_cidrs(case, &router, &pool_id).await,
                vec![cidr_block.clone()],
                "case {case:?}: expected the pool to hold the block {cidr_block} it gave \
                 {vpc_id}"
            );
            continue;
        }

        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            ec2::state::INVALID_PARAMETER_VALUE,
            "case {case:?}: expected the parameter-value class, got {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message, MISSING_TAGS_MESSAGE,
            "case {case:?}: expected the required-tags sentence, got {message:?}"
        );
        // The sentence is entirely fixed text: nothing of the request or of the pool is in it.
        assert!(
            !message.contains(pool_id.as_str()),
            "case {case:?}: the sentence must not name the pool, got {message:?}"
        );
        for (key, value) in row.required {
            assert!(
                !message.contains(key) && !message.contains(value),
                "case {case:?}: the sentence must not name the required pair {key}={value}, \
                 got {message:?}"
            );
        }
        assert!(
            allocated_cidrs(case, &router, &pool_id).await.is_empty(),
            "case {case:?}: the refusal must have taken no space out of the pool"
        );
    }
}

/// The refusal is the pool's, not the request's: the SAME untagged create is served by a pool
/// that requires nothing and refused by one that requires a pair, and the pool that refused
/// serves it once the resource carries the pair — so the gate is the pool's stored requirement
/// read against the resource's own tags.
#[tokio::test]
async fn the_same_create_is_served_or_refused_by_the_pools_own_requirement() {
    let case = "one pool requiring Owner=TeamA";
    let (router, pool_id) = pool_requiring(case, &[("Owner", "TeamA")]).await;
    let untagged = vec![
        param("Ipv4IpamPoolId", &pool_id),
        param("Ipv4NetmaskLength", "24"),
    ];

    let (status, body) = call(&router, "CreateVpc", &untagged).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the untagged create to be refused, got {status} with {body}"
    );
    assert_eq!(
        error_message(&body),
        MISSING_TAGS_MESSAGE,
        "case {case:?}: expected the required-tags sentence, got {body}"
    );
    // The constant every caller of the gate answers with is that same sentence, so no other
    // path can refuse this class in wording of its own.
    assert_eq!(
        ec2::state::MISSING_POOL_ALLOCATION_RESOURCE_TAGS, MISSING_TAGS_MESSAGE,
        "case {case:?}: the crate's required-tags sentence must be the service's"
    );

    // The pool's requirement dropped, and the identical untagged create is served.
    ok(
        case,
        &router,
        "ModifyIpamPool",
        &[
            param("IpamPoolId", &pool_id),
            param("RemoveAllocationResourceTag.1.Key", "Owner"),
            param("RemoveAllocationResourceTag.1.Value", "TeamA"),
        ],
    )
    .await;
    let served = ok(case, &router, "CreateVpc", &untagged).await;
    let cidr_block = member(case, &served, "cidrBlock");
    assert_eq!(
        allocated_cidrs(case, &router, &pool_id).await,
        vec![cidr_block.clone()],
        "case {case:?}: expected the pool to hold the block {cidr_block} it served"
    );
}
