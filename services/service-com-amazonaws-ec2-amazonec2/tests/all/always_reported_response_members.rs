// SPDX-License-Identifier: CC0-1.0

//! Cover for the members an ec2Query response carries WHATEVER the record holds, driven over
//! the wire the service actually speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=<Operation>`, answered
//! with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: a member whose value the service ALWAYS knows in full is written on
//! every answer that reports its shape — a collection it knows the contents of is written as
//! a PRESENT-AND-EMPTY element when it holds nothing, and the envelope's `<return>` flag is
//! written for every operation AWS documents it among the response elements of. An absent
//! element says the member was not reported, which is a different answer from "it holds
//! nothing": a client that reads it unconditionally to decide what to do next is handed
//! nothing to act on.
//!
//! Two operations carry the rule here, each with a table whose rows differ along what the
//! rule generalises over:
//!
//! * `AssignPrivateIpAddresses` — the flag and the empty `assignedIpv4PrefixSet`, over rows
//!   that differ in whether the request named its addresses or counted them, how many, and
//!   whether the interface already held secondary addresses;
//! * `GetIpamPoolAllocations` — every reported allocation's `tagSet`, `allocationId`,
//!   `cidrBlock` and `status`, over rows that differ in what HOLDS the range (a caller, a VPC,
//!   a pool within a pool), whether the caller named the range or only its size, and whether
//!   anything tagged the allocation.
//!
//! A third table asserts the `<return>` flag's two sides at once — written for the operations
//! whose documented response elements include it and for every mutation modelled with no
//! output of its own, and NOT written by an operation that reports a created resource
//! instead.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use ec2::state::{
    ADDRESS_FAMILY_IPV4, IPAM_POOL_ALLOCATION_ID_DIGITS, IPAM_POOL_ALLOCATION_ID_PREFIX,
    IPAM_POOL_ALLOCATION_RESOURCE_TYPE_CUSTOM, IPAM_POOL_ALLOCATION_RESOURCE_TYPE_IPAM_POOL,
    IPAM_POOL_ALLOCATION_RESOURCE_TYPE_VPC,
};

use super::ec2_query::{element, emulator, envelope_children, indexed};
use super::wire::{Param, child, child_text, document, is_hex_id, param, set_items};

/// The Region every call here is signed for, and the locale of every IPAM pool it creates.
const REGION: &str = "us-east-1";

/// The block the fixture VPC of the assignment table holds; every row cuts its own `/24` out
/// of it, so no two rows share a subnet.
const VPC_BLOCK: &str = "10.81.0.0/16";

/// The space provisioned to the IPAM pool the allocation table reads.
const POOL_SPACE: &str = "10.92.0.0/16";

/// `status` of a live IPAM pool allocation, as the recorded wire reports one: an allocation
/// holds its range from the instant it is made until it is released.
const ALLOCATION_STATUS_ACTIVE: &str = "active";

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

/// Whether the response envelope carries a child element `name` holding no entries at all —
/// the `<name/>` an ec2Query response writes for a collection that is present and empty.
///
/// Read off the TREE rather than by searching the text, because an empty element is written
/// `<name/>` and a text search for `<name>` finds nothing at all: the absence this asserts
/// against and the emptiness it asserts for look the same to a reader of the bytes.
fn envelope_set_is_present_and_empty(case: &str, body: &str, name: &str) -> bool {
    let parsed = document(case, body);
    child(parsed.root_element(), name)
        .is_some_and(|set| !set.children().any(|node| node.is_element()))
}

// ---------------------------------------------------------------------------
// AssignPrivateIpAddresses: the flag and the empty prefix set
// ---------------------------------------------------------------------------

/// One row of the assignment table: what the request asks for, and how many addresses that
/// is.
struct AssignCase {
    /// The case name every assertion of the row names.
    name: &'static str,
    /// The `/24` of [`VPC_BLOCK`] this row's own subnet holds.
    subnet_block: &'static str,
    /// The addresses the request NAMES, if any.
    named: &'static [&'static str],
    /// How many secondary addresses the request asks the service to choose, or zero.
    count: i32,
    /// Whether the row assigns once more first, so the interface already holds secondary
    /// addresses when the assertion is made.
    already_holds: &'static [&'static str],
}

/// Every successful assignment answers the envelope's `<return>true</return>` flag and an
/// `assignedIpv4PrefixSet` — empty, this slice assigning no delegated prefix — beside the
/// addresses it assigned.
///
/// The rows differ in whether the request named its addresses or counted them, how many it
/// asked for, and whether the interface already held secondary addresses: none of those
/// changes what the answer reports, which is the point of the rule.
#[tokio::test]
async fn an_assignment_always_reports_the_return_flag_and_the_prefix_set() {
    let (router, _engine) = emulator();
    let created = ok(
        "the fixture",
        &router,
        "CreateVpc",
        &[param("CidrBlock", VPC_BLOCK)],
    )
    .await;
    let vpc_id = member("the fixture", &created, "vpcId");

    let cases = [
        AssignCase {
            name: "one named address",
            subnet_block: "10.81.1.0/24",
            named: &["10.81.1.10"],
            count: 0,
            already_holds: &[],
        },
        AssignCase {
            name: "three named addresses",
            subnet_block: "10.81.2.0/24",
            named: &["10.81.2.10", "10.81.2.11", "10.81.2.12"],
            count: 0,
            already_holds: &[],
        },
        AssignCase {
            name: "one address the service chooses",
            subnet_block: "10.81.3.0/24",
            named: &[],
            count: 1,
            already_holds: &[],
        },
        AssignCase {
            name: "four addresses the service chooses",
            subnet_block: "10.81.4.0/24",
            named: &[],
            count: 4,
            already_holds: &[],
        },
        AssignCase {
            name: "an interface that already holds a secondary address",
            subnet_block: "10.81.5.0/24",
            named: &["10.81.5.20"],
            count: 0,
            already_holds: &["10.81.5.10"],
        },
    ];

    for case in cases {
        let name = case.name;
        let subnet = ok(
            name,
            &router,
            "CreateSubnet",
            &[
                param("VpcId", &vpc_id),
                param("CidrBlock", case.subnet_block),
            ],
        )
        .await;
        let subnet_id = member(name, &subnet, "subnetId");
        let interface = ok(
            name,
            &router,
            "CreateNetworkInterface",
            &[param("SubnetId", &subnet_id)],
        )
        .await;
        let network_interface_id = member(name, &interface, "networkInterfaceId");

        if !case.already_holds.is_empty() {
            let mut params = vec![param("NetworkInterfaceId", &network_interface_id)];
            params.extend(indexed("PrivateIpAddress", case.already_holds));
            ok(name, &router, "AssignPrivateIpAddresses", &params).await;
        }

        let mut params = vec![param("NetworkInterfaceId", &network_interface_id)];
        params.extend(indexed("PrivateIpAddress", case.named));
        if case.count != 0 {
            params.push(param(
                "SecondaryPrivateIpAddressCount",
                &case.count.to_string(),
            ));
        }
        let body = ok(name, &router, "AssignPrivateIpAddresses", &params).await;

        assert_eq!(
            envelope_children(name, &body, "AssignPrivateIpAddresses", "return"),
            vec!["true".to_string()],
            "case {name:?}: expected the envelope's success flag, got {body}"
        );
        assert!(
            envelope_set_is_present_and_empty(name, &body, "assignedIpv4PrefixSet"),
            "case {name:?}: expected a present-and-empty assignedIpv4PrefixSet, got {body}"
        );

        // The answer is otherwise the real one: the addresses this call assigned, which is
        // what makes the two members above a report of this assignment rather than a fixed
        // body.
        let parsed = document(name, &body);
        let assigned: Vec<String> = set_items(parsed.root_element(), "assignedPrivateIpAddressesSet")
            .into_iter()
            .filter_map(|item| child_text(item, "privateIpAddress"))
            .collect();
        let wanted = if case.named.is_empty() {
            usize::try_from(case.count).unwrap_or_default()
        } else {
            case.named.len()
        };
        assert_eq!(
            assigned.len(),
            wanted,
            "case {name:?}: expected {wanted} assigned addresses, got {assigned:?} in {body}"
        );
    }
}

// ---------------------------------------------------------------------------
// The envelope's success flag, written for the operations that document it
// ---------------------------------------------------------------------------

/// One row of the flag table: an operation, the parameters it needs and whether its answer
/// carries the envelope's `<return>` flag.
struct FlagCase {
    name: &'static str,
    action: &'static str,
    /// Whether the row's parameters name the fixture VPC under `VpcId`.
    needs_vpc: bool,
    /// Whether they name it as the RESOURCE the call acts on, which a tagging call carries
    /// instead of a `VpcId` member.
    names_resource: bool,
    params: &'static [(&'static str, &'static str)],
    writes_flag: bool,
}

/// The `<return>` flag is written exactly where it belongs: for a mutation whose modelled
/// output declares nothing of its own, for the operations AWS documents it among the response
/// elements of beside their own members, and for no operation that answers a created resource
/// instead.
#[tokio::test]
async fn the_return_flag_is_written_for_the_operations_that_document_it() {
    let (router, _engine) = emulator();
    let created = ok(
        "the fixture",
        &router,
        "CreateVpc",
        &[param("CidrBlock", "10.82.0.0/16")],
    )
    .await;
    let vpc_id = member("the fixture", &created, "vpcId");

    let cases = [
        FlagCase {
            name: "a security group, which documents the flag beside its own members",
            action: "CreateSecurityGroup",
            needs_vpc: true,
            names_resource: false,
            params: &[
                ("GroupName", "flagged"),
                ("GroupDescription", "the flag table"),
            ],
            writes_flag: true,
        },
        FlagCase {
            name: "a placement group, which documents the flag beside the group",
            action: "CreatePlacementGroup",
            needs_vpc: false,
            names_resource: false,
            params: &[("GroupName", "flagged"), ("Strategy", "cluster")],
            writes_flag: true,
        },
        FlagCase {
            name: "a mutation modelled with no output of its own",
            action: "CreateTags",
            needs_vpc: false,
            names_resource: true,
            params: &[("Tag.1.Key", "Name"), ("Tag.1.Value", "flagged")],
            writes_flag: true,
        },
        FlagCase {
            name: "a subnet, which answers the created resource instead",
            action: "CreateSubnet",
            needs_vpc: true,
            names_resource: false,
            params: &[("CidrBlock", "10.82.7.0/24")],
            writes_flag: false,
        },
    ];

    for case in cases {
        let name = case.name;
        let mut params: Vec<Param> = case
            .params
            .iter()
            .map(|(key, value)| param(key, value))
            .collect();
        if case.needs_vpc {
            params.push(param("VpcId", &vpc_id));
        }
        if case.names_resource {
            params.push(param("ResourceId.1", &vpc_id));
        }
        let body = ok(name, &router, case.action, &params).await;
        let flags = envelope_children(name, &body, case.action, "return");
        let expected: Vec<String> = if case.writes_flag {
            vec!["true".to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            flags, expected,
            "case {name:?}: expected the envelope's return flag to be {expected:?}, got \
             {flags:?} in {body}"
        );
    }
}

// ---------------------------------------------------------------------------
// GetIpamPoolAllocations: every allocation's tags, id, range and status
// ---------------------------------------------------------------------------

/// One IPAM pool allocation as `GetIpamPoolAllocations` reports it, read through the XML tree
/// so a member of one item is never confused with a member of another.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportedAllocation {
    /// `ipamPoolAllocationId`, the allocation's own id.
    id: String,
    /// `allocationId`, the second name the live wire writes that id under.
    allocation_id: Option<String>,
    /// `cidr`, the range the allocation assigns.
    cidr: String,
    /// `cidrBlock`, the second name the live wire writes that range under.
    cidr_block: Option<String>,
    /// `status`, which a client polls to see the allocation is live.
    status: Option<String>,
    /// `resourceType`, what holds the range.
    resource_type: String,
    /// Whether the item carried a `tagSet` element at all — the member a client reading an
    /// allocation's tags unconditionally finds or does not.
    reports_tag_set: bool,
    /// The tags the item reported, in report order.
    tags: Vec<(String, String)>,
}

/// Every allocation `body` reports, in the order it reported them.
fn reported_allocations(case: &str, body: &str) -> Vec<ReportedAllocation> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "ipamPoolAllocationId").is_some())
        .map(|item| ReportedAllocation {
            id: child_text(item, "ipamPoolAllocationId").unwrap_or_default(),
            allocation_id: child_text(item, "allocationId"),
            cidr: child_text(item, "cidr").unwrap_or_default(),
            cidr_block: child_text(item, "cidrBlock"),
            status: child_text(item, "status"),
            resource_type: child_text(item, "resourceType").unwrap_or_default(),
            reports_tag_set: child(item, "tagSet").is_some(),
            tags: set_items(item, "tagSet")
                .into_iter()
                .map(|tag| {
                    (
                        child_text(tag, "key").unwrap_or_default(),
                        child_text(tag, "value").unwrap_or_default(),
                    )
                })
                .collect(),
        })
        .collect()
}

/// The allocations the pool `pool_id` names holds, as `GetIpamPoolAllocations` reports them.
async fn allocations_of(
    router: &MultiServiceRouter,
    case: &str,
    pool_id: &str,
) -> Vec<ReportedAllocation> {
    let body = ok(
        case,
        router,
        "GetIpamPoolAllocations",
        &[param("IpamPoolId", pool_id)],
    )
    .await;
    reported_allocations(case, &body)
}

/// Every KIND of allocation `IpamPoolAllocation` names, out of one pool: a caller naming the
/// range and tagging it, a caller naming only a size, a VPC created out of the pool, and a
/// pool created within it.
///
/// The rows of the table below are the items this fixture's read answers, which is why it is
/// built once: what the rule generalises over is WHAT HOLDS the range, and every holder the
/// shape names is here.
#[tokio::test]
async fn every_reported_ipam_pool_allocation_carries_its_tags_id_range_and_status() {
    let case = "every kind of allocation";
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

    // A caller naming the range, with a tag on the allocation.
    let named = ok(
        case,
        &router,
        "AllocateIpamPoolCidr",
        &[
            param("IpamPoolId", &pool_id),
            param("Cidr", "10.92.128.0/24"),
            param("TagSpecification.1.ResourceType", "ipam-pool-allocation"),
            param("TagSpecification.1.Tag.1.Key", "Name"),
            param("TagSpecification.1.Tag.1.Value", "the named range"),
        ],
    )
    .await;
    let named_id = member(case, &named, "ipamPoolAllocationId");
    // A caller naming only how large a range it wants, and tagging nothing.
    ok(
        case,
        &router,
        "AllocateIpamPoolCidr",
        &[param("IpamPoolId", &pool_id), param("NetmaskLength", "24")],
    )
    .await;
    // A VPC created out of the pool, which holds its CIDR block as an allocation.
    ok(
        case,
        &router,
        "CreateVpc",
        &[
            param("Ipv4IpamPoolId", &pool_id),
            param("Ipv4NetmaskLength", "20"),
        ],
    )
    .await;
    // A pool created WITHIN the pool, with a range provisioned to it out of that space.
    let inner = ok(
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

    let reported = allocations_of(&router, case, &pool_id).await;
    // Every holder the modelled `IpamPoolAllocationResourceType` names is a row of this
    // table, so the rule is asserted over what holds the range rather than over one holder.
    let holders: Vec<&str> = reported
        .iter()
        .map(|allocation| allocation.resource_type.as_str())
        .collect();
    for wanted in [
        IPAM_POOL_ALLOCATION_RESOURCE_TYPE_CUSTOM,
        IPAM_POOL_ALLOCATION_RESOURCE_TYPE_VPC,
        IPAM_POOL_ALLOCATION_RESOURCE_TYPE_IPAM_POOL,
    ] {
        assert!(
            holders.contains(&wanted),
            "case {case:?}: expected an allocation held by a {wanted}, got {reported:?}"
        );
    }
    assert_eq!(
        reported.len(),
        4,
        "case {case:?}: expected the four allocations the fixture made, got {reported:?}"
    );

    for allocation in &reported {
        let row = format!("{case}: the {} allocation", allocation.resource_type);
        assert!(
            is_hex_id(
                IPAM_POOL_ALLOCATION_ID_PREFIX,
                &allocation.id,
                IPAM_POOL_ALLOCATION_ID_DIGITS
            ),
            "case {row:?}: expected an id of {IPAM_POOL_ALLOCATION_ID_PREFIX}- and \
             {IPAM_POOL_ALLOCATION_ID_DIGITS} lowercase hex digits, got {allocation:?}"
        );
        assert_eq!(
            allocation.allocation_id.as_deref(),
            Some(allocation.id.as_str()),
            "case {row:?}: expected the allocation's id under both names it is written \
             under, got {allocation:?}"
        );
        assert_eq!(
            allocation.cidr_block.as_deref(),
            Some(allocation.cidr.as_str()),
            "case {row:?}: expected the range under both names it is written under, got \
             {allocation:?}"
        );
        assert_eq!(
            allocation.status.as_deref(),
            Some(ALLOCATION_STATUS_ACTIVE),
            "case {row:?}: expected a live allocation's status, got {allocation:?}"
        );
        assert!(
            allocation.reports_tag_set,
            "case {row:?}: expected a tagSet element whatever the allocation is tagged \
             with, got {allocation:?}"
        );
        let wanted_tags: Vec<(String, String)> = if allocation.id == named_id {
            vec![("Name".to_string(), "the named range".to_string())]
        } else {
            Vec::new()
        };
        assert_eq!(
            allocation.tags, wanted_tags,
            "case {row:?}: expected the tags the allocation carries, got {allocation:?}"
        );
    }

    // A read is a REPORT: the second call answers the same allocations as the first, so
    // nothing here was materialised by being read.
    let again = allocations_of(&router, case, &pool_id).await;
    assert_eq!(
        again, reported,
        "case {case:?}: expected the read to report the same allocations twice, got {again:?}"
    );
}
