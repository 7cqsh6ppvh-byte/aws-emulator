// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `RegisterTransitGatewayMulticastGroupSources`, and for the
//! `SearchTransitGatewayMulticastGroups` read its own documentation points at ("After you add
//! the source, use SearchTransitGatewayMulticastGroups to verify that the source was added to
//! the multicast group"), driven over the wire the service actually speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=…`, answered with XML
//! (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: a register of group sources records, in the multicast domain the
//! request names, ONE group entry per (group address, network interface) it names — each
//! resolved through the domain's own settled subnet association, so every other member of the
//! entry (the subnet, the attachment reaching it, the resource that attachment attaches and
//! the account owning it) is read off that association and the entry reports the interface as
//! a group SOURCE — and the search of that domain reports back exactly the entries the store
//! holds, narrowed by the filters it documents and cut into pages in one stable order; a
//! request naming no group address or one that is no multicast address, a domain or an
//! interface the account does not hold, or an interface the domain does not reach is refused
//! and stores nothing.
//!
//! Each table row is a distinct input along what that generalises over: which group address
//! (both published bounds of the IPv4 multicast range, an address inside it, and an IPv6
//! multicast address), how many interfaces one call names, in which order, with an id repeated,
//! the same registration made twice, which documented filter narrows the search (matched
//! exactly, with several values, with EC2's wildcards, and two at once), and which page size is
//! asked for (each published bound and one past it). Every registration here is MADE over the
//! wire by the register call and read back through the search, so a report of anything the
//! store does not hold fails the suite.

use std::time::Duration;

use ec2::ops::types::{
    MEMBERSHIP_TYPE_VALUES, TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VALUES,
    TRANSIT_GATEWAY_MULITCAST_DOMAIN_ASSOCIATION_STATE_VALUES, TransitGatewayVpcAttachment,
};
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, DRY_RUN_OPERATION, INCORRECT_STATE,
    INVALID_MAX_RESULTS,
    INVALID_NETWORK_INTERFACE_ID_MALFORMED, INVALID_NETWORK_INTERFACE_ID_NOT_FOUND,
    INVALID_PAGINATION_TOKEN, INVALID_PARAMETER_VALUE,
    INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_MALFORMED,
    INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_NOT_FOUND, MISSING_PARAMETER,
    MULTICAST_ASSOCIATION_STATE_ASSOCIATED, MULTICAST_ASSOCIATION_STATE_ASSOCIATING,
    MULTICAST_MEMBERSHIP_TYPE_STATIC, MulticastDomainAssociationRecord,
    NETWORK_INTERFACE_ID_PREFIX, TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC,
    TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE, TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_PREFIX,
    TRANSIT_GATEWAY_MULTICAST_DOMAIN_STATE_AVAILABLE, TransitGatewayAttachmentView,
    TransitGatewayMulticastDomainRecord,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, filters, indexed};
use super::wire::{Param, child, child_text, document, param, set_items};

/// The ec2Query `Action` under test.
const ACTION: &str = "RegisterTransitGatewayMulticastGroupSources";

/// The `Action` that READS the registrations back, which this operation's own documentation
/// points at for exactly that.
const SEARCH: &str = "SearchTransitGatewayMulticastGroups";

/// The `Action` that associates the subnets a registration is resolved through.
const ASSOCIATE: &str = "AssociateTransitGatewayMulticastDomain";

/// The `Action` that reports those associations, which the fixture polls for the state the
/// clock owes them.
const REPORT_ASSOCIATIONS: &str = "GetTransitGatewayMulticastDomainAssociations";

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The HTTP status EC2 answers `DryRunOperation` with: the request was refused because a
/// precondition the CALLER set holds, not because it was malformed.
const DRY_RUN_STATUS: u16 = 412;

/// The HTTP status EC2 answers every other refusal here with.
const REFUSAL_STATUS: u16 = 400;

/// A well-formed EC2 id suffix — 17 lowercase hex digits — that nothing in this store mints,
/// so an id built from it is well formed and names no resource.
const UNKNOWN_SUFFIX: &str = "00000000000000000";

/// The smallest page the model lets a request ask for: the minimum of the `@range` of
/// `TransitGatewayMaxResults`, the shape this search's `MaxResults` targets
/// (`smithy_query(query="operation",operation="SearchTransitGatewayMulticastGroups")`,
/// `range 5..1000`).
const PUBLISHED_MIN_MAX_RESULTS: u32 = 5;

/// The largest page that same published range allows.
const PUBLISHED_MAX_MAX_RESULTS: u32 = 1000;

/// How many associated subnets — and so how many registrable interfaces — the fixture holds:
/// one more than the smallest page the model publishes, so a page of that size leaves exactly
/// one entry behind it.
const REGISTRABLE_INTERFACES: usize = PUBLISHED_MIN_MAX_RESULTS as usize + 1;

/// The deadline the poll below gives up at: generous, because what is under test is the state
/// an association reaches rather than how fast it reaches it.
fn move_deadline() -> Duration {
    Duration::from_secs(60)
}

/// How long the poll below waits between two reads.
fn poll_interval() -> Duration {
    Duration::from_millis(25)
}

/// A member of a modelled enum's catalog, or a panic: nothing here writes an enum member out by
/// hand, so a model that renames one fails the suite rather than passing against a stale
/// spelling.
fn catalog_word(values: &[&'static str], shape: &str, name: &str) -> &'static str {
    values
        .iter()
        .find(|value| **value == name)
        .unwrap_or_else(|| panic!("{name:?} is no {shape} member"))
}

/// One call of `action` signed for the Region above.
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One successful call of `action`, as its body.
async fn ok_body(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// A well-formed id of the kind `prefix` names that no resource of this store has.
fn unknown_id(prefix: &str) -> String {
    format!("{prefix}-{UNKNOWN_SUFFIX}")
}

/// The VPC `CreateVpc` makes for `cidr_block`.
async fn create_vpc(router: &MultiServiceRouter, cidr_block: &str) -> String {
    let body = ok_body(
        "the network",
        router,
        "CreateVpc",
        &[param("CidrBlock", cidr_block)],
    )
    .await;
    element(&body, "vpcId").unwrap_or_else(|| panic!("CreateVpc answered no vpcId: {body}"))
}

/// The subnet `CreateSubnet` makes in `vpc_id`.
async fn create_subnet(router: &MultiServiceRouter, vpc_id: &str, cidr_block: &str) -> String {
    let body = ok_body(
        "the network",
        router,
        "CreateSubnet",
        &[
            param("VpcId", vpc_id),
            param("CidrBlock", cidr_block),
            param("AvailabilityZone", "us-east-1a"),
        ],
    )
    .await;
    element(&body, "subnetId").unwrap_or_else(|| panic!("CreateSubnet answered no subnetId: {body}"))
}

/// The network interface `CreateNetworkInterface` makes in `subnet_id`.
async fn create_interface(router: &MultiServiceRouter, subnet_id: &str) -> String {
    let body = ok_body(
        "the network",
        router,
        "CreateNetworkInterface",
        &[param("SubnetId", subnet_id)],
    )
    .await;
    element(&body, "networkInterfaceId")
        .unwrap_or_else(|| panic!("CreateNetworkInterface answered no networkInterfaceId: {body}"))
}

/// An `available` VPC attachment of `vpc_id`, as it is stored.
fn vpc_attachment(vpc_id: &str) -> TransitGatewayAttachmentView {
    TransitGatewayAttachmentView::Vpc(TransitGatewayVpcAttachment {
        transit_gateway_id: Some("tgw-0123456789abcdef0".to_string()),
        vpc_id: Some(vpc_id.to_string()),
        // The VPC is one this account created over the wire, so the attachment names this
        // account as the owner of what it attaches.
        vpc_owner_id: Some(engine::emulator_account_id().to_string()),
        state: Some(TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE.to_string()),
        ..Default::default()
    })
}

/// A stored multicast domain holding the associations `associations`.
fn domain_holding(
    associations: Vec<MulticastDomainAssociationRecord>,
) -> TransitGatewayMulticastDomainRecord {
    TransitGatewayMulticastDomainRecord {
        // The store mints the id; what a writer puts here is replaced by it.
        transit_gateway_multicast_domain_id: String::new(),
        transit_gateway_id: "tgw-0123456789abcdef0".to_string(),
        // Seeded rather than created, so the facts a create records carry no value here.
        transit_gateway_multicast_domain_arn: None,
        owner_id: engine::emulator_account_id().to_string(),
        options: None,
        state: TRANSIT_GATEWAY_MULTICAST_DOMAIN_STATE_AVAILABLE.to_string(),
        creation_time: None,
        tags: None,
        associations,
        pending: None,
    }
}

/// One association of `subnet_id` that is still being carried out and that the clock owes
/// nothing, so it stays in that transient state however long the suite takes.
fn unsettled_association(
    attachment_id: &str,
    vpc_id: &str,
    subnet_id: &str,
) -> MulticastDomainAssociationRecord {
    MulticastDomainAssociationRecord {
        transit_gateway_attachment_id: attachment_id.to_string(),
        resource_id: vpc_id.to_string(),
        resource_type: TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC.to_string(),
        resource_owner_id: engine::emulator_account_id().to_string(),
        subnet_id: subnet_id.to_string(),
        state: MULTICAST_ASSOCIATION_STATE_ASSOCIATING.to_string(),
        pending: None,
    }
}

/// The network, the domains, the associations and the interfaces every row is read against.
struct Fixture {
    /// The domain whose subnets are all associated: the one sources are registered in.
    domain_id: String,
    /// A second domain of the same account, whose one association for [`Self::subnets`]`[0]`
    /// has not settled.
    unsettled_domain_id: String,
    /// The VPC every subnet belongs to, which the attachment attaches.
    vpc_id: String,
    /// The attachment the subnets are associated through.
    attachment_id: String,
    /// The associated subnets, in the order they were created.
    subnets: Vec<String>,
    /// One interface per associated subnet, in the same order.
    interfaces: Vec<String>,
    /// An interface in a subnet no domain is associated with, so no domain reaches it.
    unreached_interface_id: String,
}

impl Fixture {
    /// The interfaces the indexes `named` stand for, in the order they are named.
    fn named_interfaces(&self, named: &[usize]) -> Vec<String> {
        named
            .iter()
            .map(|index| self.interfaces[*index].clone())
            .collect()
    }
}

/// Seed [`Fixture`]: the VPC, its subnets and their interfaces over the wire, the attachment
/// and the two domains through the store's own writers, then the associations over the wire —
/// so every association a registration resolves through was MADE by the operation that makes
/// them — and poll until the clock has settled each one.
async fn fixture(router: &MultiServiceRouter, engine: &engine::InMemoryEngine) -> Fixture {
    let vpc_id = create_vpc(router, "10.80.0.0/16").await;
    let mut subnets = Vec::new();
    let mut interfaces = Vec::new();
    for index in 0..REGISTRABLE_INTERFACES {
        let subnet_id = create_subnet(router, &vpc_id, &format!("10.80.{}.0/24", index + 1)).await;
        interfaces.push(create_interface(router, &subnet_id).await);
        subnets.push(subnet_id);
    }
    // A subnet no domain is associated with, and an interface in it: the domain reaches an
    // interface only through an association, so this is the interface no registration may
    // name.
    let unreached_subnet_id = create_subnet(router, &vpc_id, "10.80.200.0/24").await;
    let unreached_interface_id = create_interface(router, &unreached_subnet_id).await;

    // The attachment and the domains are seeded through the store's own writers, inside a scope
    // of their own so the store's guard is released before the next call is awaited.
    let (attachment_id, domain_id, unsettled_domain_id) = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        let attachment_id = guard
            .insert_transit_gateway_attachment(vpc_attachment(&vpc_id))
            .expect("the store holds the seeded attachment");
        let domain_id = guard
            .insert_transit_gateway_multicast_domain(domain_holding(Vec::new()))
            .expect("the store holds the seeded multicast domain");
        let unsettled_domain_id = guard
            .insert_transit_gateway_multicast_domain(domain_holding(vec![unsettled_association(
                &attachment_id,
                &vpc_id,
                &subnets[0],
            )]))
            .expect("the store holds the second seeded multicast domain");
        (attachment_id, domain_id, unsettled_domain_id)
    };

    let mut params = vec![
        param("TransitGatewayMulticastDomainId", &domain_id),
        param("TransitGatewayAttachmentId", &attachment_id),
    ];
    let named: Vec<&str> = subnets.iter().map(String::as_str).collect();
    params.extend(indexed("SubnetIds", &named));
    ok_body("the fixture's associations", router, ASSOCIATE, &params).await;

    // The move to `associated` the associate owed is POLLED rather than waited for, so nothing
    // here depends on how fast the host runs.
    let case = "the fixture's associations settle";
    let associated = catalog_word(
        TRANSIT_GATEWAY_MULITCAST_DOMAIN_ASSOCIATION_STATE_VALUES,
        "TransitGatewayMulitcastDomainAssociationState",
        MULTICAST_ASSOCIATION_STATE_ASSOCIATED,
    );
    let deadline = tokio::time::Instant::now() + move_deadline();
    loop {
        let mut report = vec![param("TransitGatewayMulticastDomainId", &domain_id)];
        report.extend(filters(&[("state", &[associated])]));
        let body = ok_body(case, router, REPORT_ASSOCIATIONS, &report).await;
        let parsed = document(case, &body);
        let settled = set_items(parsed.root_element(), "multicastDomainAssociations").len();
        if settled == subnets.len() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "case {case:?}: every association must reach {associated:?}, {settled} of \
             {expected} had",
            expected = subnets.len()
        );
        tokio::time::sleep(poll_interval()).await;
    }

    Fixture {
        domain_id,
        unsettled_domain_id,
        vpc_id,
        attachment_id,
        subnets,
        interfaces,
        unreached_interface_id,
    }
}

/// The request members of one register of `named` as sources of `group_ip_address` in
/// `domain_id`.
fn register_params(domain_id: &str, group_ip_address: &str, named: &[String]) -> Vec<Param> {
    let mut params = vec![
        param("TransitGatewayMulticastDomainId", domain_id),
        param("GroupIpAddress", group_ip_address),
    ];
    let named: Vec<&str> = named.iter().map(String::as_str).collect();
    params.extend(indexed("NetworkInterfaceIds", &named));
    params
}

/// The request members of one search of `domain_id`, with `extra` beside them.
fn search_params(domain_id: &str, extra: Vec<Param>) -> Vec<Param> {
    let mut params = vec![param("TransitGatewayMulticastDomainId", domain_id)];
    params.extend(extra);
    params
}

/// What one register call answered, read out of the response tree so a member of the result is
/// never confused with one of the same name elsewhere in the body.
struct Registered {
    /// `TransitGatewayMulticastRegisteredGroupSources$TransitGatewayMulticastDomainId`.
    domain_id: Option<String>,
    /// `$GroupIpAddress`.
    group_ip_address: Option<String>,
    /// `$RegisteredNetworkInterfaceIds`, in the order the body reported them.
    interface_ids: Vec<String>,
}

/// One successful register call, as what it answered.
async fn registered(case: &str, router: &MultiServiceRouter, params: &[Param]) -> Registered {
    let body = ok_body(case, router, ACTION, params).await;
    let parsed = document(case, &body);
    let reported = child(parsed.root_element(), "registeredMulticastGroupSources")
        .unwrap_or_else(|| panic!("case {case:?}: the register answered no sources: {body}"));
    Registered {
        domain_id: child_text(reported, "transitGatewayMulticastDomainId"),
        group_ip_address: child_text(reported, "groupIpAddress"),
        interface_ids: set_items(reported, "registeredNetworkInterfaceIds")
            .into_iter()
            .map(|item| item.text().unwrap_or_default().to_string())
            .collect(),
    }
}

/// One group entry as the search answers it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ReportedGroup {
    /// `TransitGatewayMulticastGroup$GroupIpAddress`.
    group_ip_address: Option<String>,
    /// `$NetworkInterfaceId`.
    network_interface_id: Option<String>,
    /// `$SubnetId`.
    subnet_id: Option<String>,
    /// `$TransitGatewayAttachmentId`.
    attachment_id: Option<String>,
    /// `$ResourceId`.
    resource_id: Option<String>,
    /// `$ResourceType`.
    resource_type: Option<String>,
    /// `$ResourceOwnerId`.
    resource_owner_id: Option<String>,
    /// `$GroupMember`.
    group_member: Option<String>,
    /// `$GroupSource`.
    group_source: Option<String>,
    /// `$MemberType`.
    member_type: Option<String>,
    /// `$SourceType`.
    source_type: Option<String>,
}

/// The group entries and the `NextToken` one search answered.
struct Page {
    /// The entries of `multicastGroups`, in the order the body reported them.
    groups: Vec<ReportedGroup>,
    /// The envelope's `nextToken`, absent when the search carried none.
    next_token: Option<String>,
}

impl Page {
    /// The network interface ids this page reported, in order.
    fn interface_ids(&self) -> Vec<String> {
        self.groups
            .iter()
            .map(|group| group.network_interface_id.clone().unwrap_or_default())
            .collect()
    }

    /// The same ids, sorted, for a row whose rule is about WHICH entries were selected rather
    /// than about the order they came in.
    fn selected_interface_ids(&self) -> Vec<String> {
        let mut ids = self.interface_ids();
        ids.sort();
        ids
    }
}

/// One successful search, as the page it answered.
async fn searched(case: &str, router: &MultiServiceRouter, params: &[Param]) -> Page {
    let body = ok_body(case, router, SEARCH, params).await;
    let parsed = document(case, &body);
    let root = parsed.root_element();
    let groups = set_items(root, "multicastGroups")
        .into_iter()
        .map(|item| ReportedGroup {
            group_ip_address: child_text(item, "groupIpAddress"),
            network_interface_id: child_text(item, "networkInterfaceId"),
            subnet_id: child_text(item, "subnetId"),
            attachment_id: child_text(item, "transitGatewayAttachmentId"),
            resource_id: child_text(item, "resourceId"),
            resource_type: child_text(item, "resourceType"),
            resource_owner_id: child_text(item, "resourceOwnerId"),
            group_member: child_text(item, "groupMember"),
            group_source: child_text(item, "groupSource"),
            member_type: child_text(item, "memberType"),
            source_type: child_text(item, "sourceType"),
        })
        .collect();
    Page {
        groups,
        next_token: child_text(root, "nextToken"),
    }
}

/// The entries of one group of `domain_id`, read back through the search this operation's
/// documentation points at.
async fn group_entries(
    case: &str,
    router: &MultiServiceRouter,
    domain_id: &str,
    group_ip_address: &str,
) -> Page {
    searched(
        case,
        router,
        &search_params(
            domain_id,
            filters(&[("group-ip-address", &[group_ip_address])]),
        ),
    )
    .await
}

/// One row of the register table: which group address, which interfaces one call names, and
/// which of them the registration holds.
struct Row {
    /// What makes this row a distinct input.
    case: &'static str,
    /// "The IP address assigned to the transit gateway multicast group" the row registers in.
    group_ip_address: &'static str,
    /// The interfaces the call names, by their index in the fixture.
    named: &'static [usize],
    /// The interfaces the registration holds, in the order the answer reports them.
    expected: &'static [usize],
}

/// The register table: the group address varies over both published bounds of the IPv4
/// multicast range (`224.0.0.0/4`), an address inside it and an IPv6 multicast address
/// (`ff00::/8`), and the interface list over its length, its order and a repeated id.
const ROWS: [Row; 6] = [
    Row {
        case: "one interface in one group",
        group_ip_address: "224.0.1.0",
        named: &[0],
        expected: &[0],
    },
    Row {
        case: "three interfaces, answered in the order the request named them",
        group_ip_address: "224.5.6.7",
        named: &[2, 0, 1],
        expected: &[2, 0, 1],
    },
    Row {
        case: "an interface named twice asks for one registration",
        group_ip_address: "232.1.2.3",
        named: &[3, 3],
        expected: &[3],
    },
    Row {
        case: "a group address at the bottom of the IPv4 multicast range",
        group_ip_address: "224.0.0.0",
        named: &[4],
        expected: &[4],
    },
    Row {
        case: "a group address at the top of that range",
        group_ip_address: "239.255.255.255",
        named: &[5],
        expected: &[5],
    },
    Row {
        case: "a group named by an IPv6 multicast address",
        group_ip_address: "ff15::1234",
        named: &[0],
        expected: &[0],
    },
];

/// The rule's storing half: each row's call registers exactly the interfaces it names, once
/// each, and the search reports each registration with every member read off the stored
/// association — the subnet the interface is in, the attachment reaching it, the resource that
/// attachment attaches and the account owning it — as a group SOURCE and not as a member.
#[tokio::test]
async fn the_register_stores_one_source_per_interface_and_the_search_reports_it() {
    let (router, engine) = super::ec2_query::emulator();
    let seeded = fixture(&router, &engine).await;
    let resource_type = catalog_word(
        TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VALUES,
        "TransitGatewayAttachmentResourceType",
        TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC,
    );
    let membership_type = catalog_word(
        MEMBERSHIP_TYPE_VALUES,
        "MembershipType",
        MULTICAST_MEMBERSHIP_TYPE_STATIC,
    );

    for row in &ROWS {
        let case = row.case;
        let named = seeded.named_interfaces(row.named);
        let expected = seeded.named_interfaces(row.expected);
        let answered = registered(
            case,
            &router,
            &register_params(&seeded.domain_id, row.group_ip_address, &named),
        )
        .await;
        assert_eq!(
            answered.interface_ids, expected,
            "case {case:?}: expected the interfaces the request named, once each, got {actual:?}",
            actual = answered.interface_ids
        );
        assert_eq!(
            answered.domain_id.as_deref(),
            Some(seeded.domain_id.as_str()),
            "case {case:?}: expected the domain the request named, got {actual:?}",
            actual = answered.domain_id
        );
        assert_eq!(
            answered.group_ip_address.as_deref(),
            Some(row.group_ip_address),
            "case {case:?}: expected the group the request named, got {actual:?}",
            actual = answered.group_ip_address
        );

        // Read back through the search, which is what makes this a round trip rather than an
        // echo of the request.
        let page = group_entries(case, &router, &seeded.domain_id, row.group_ip_address).await;
        let mut wanted = expected.clone();
        wanted.sort();
        assert_eq!(
            page.selected_interface_ids(),
            wanted,
            "case {case:?}: expected the group to carry exactly the registered interfaces, got \
             {actual:?}",
            actual = page.selected_interface_ids()
        );
        for entry in &page.groups {
            let interface_id = entry.network_interface_id.clone().unwrap_or_default();
            let index = seeded
                .interfaces
                .iter()
                .position(|held| *held == interface_id)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: {interface_id:?} is no interface of the fixture")
                });
            assert_eq!(
                entry,
                &ReportedGroup {
                    group_ip_address: Some(row.group_ip_address.to_string()),
                    network_interface_id: Some(interface_id.clone()),
                    subnet_id: Some(seeded.subnets[index].clone()),
                    attachment_id: Some(seeded.attachment_id.clone()),
                    resource_id: Some(seeded.vpc_id.clone()),
                    resource_type: Some(resource_type.to_string()),
                    resource_owner_id: Some(engine::emulator_account_id().to_string()),
                    group_member: Some("false".to_string()),
                    group_source: Some("true".to_string()),
                    // A registration this call made is of a SOURCE, so the entry carries the
                    // source's type and nothing about a membership it does not hold.
                    member_type: None,
                    source_type: Some(membership_type.to_string()),
                },
                "case {case:?}: expected every member read off the stored association, got \
                 {entry:?}"
            );
        }
    }

    // The same interface registered with the same group a second time is the registration it
    // already has: one entry, reported once.
    let case = "the same source registered twice";
    let named = seeded.named_interfaces(ROWS[0].named);
    let answered = registered(
        case,
        &router,
        &register_params(&seeded.domain_id, ROWS[0].group_ip_address, &named),
    )
    .await;
    assert_eq!(
        answered.interface_ids, named,
        "case {case:?}: expected the interface to be reported registered, got {actual:?}",
        actual = answered.interface_ids
    );
    let page = group_entries(case, &router, &seeded.domain_id, ROWS[0].group_ip_address).await;
    assert_eq!(
        page.selected_interface_ids(),
        named,
        "case {case:?}: expected one entry for the one registration, got {actual:?}",
        actual = page.selected_interface_ids()
    );

    // Every group the rows made is held at once, each with its own entries: one domain carries
    // as many groups as were registered in it.
    let case = "every group the rows registered";
    let all = searched(case, &router, &search_params(&seeded.domain_id, vec![])).await;
    let expected_entries: usize = ROWS.iter().map(|row| row.expected.len()).sum();
    assert_eq!(
        all.groups.len(),
        expected_entries,
        "case {case:?}: expected one entry per registration the suite made, got {actual:?}",
        actual = all.interface_ids()
    );
}

/// One refusal row: the request that is refused, and the status and code EC2 answers it with.
struct Refusal {
    /// What makes this row a distinct input.
    case: &'static str,
    /// The request members, built against the seeded fixture.
    params: fn(&Fixture) -> Vec<Param>,
    /// The HTTP status the refusal carries.
    status: u16,
    /// The `<Code>` of the error envelope.
    code: &'static str,
}

/// The rule's refusing half: a request this operation cannot serve is refused with EC2's own
/// code for what is wrong with it, and the store is left exactly as it was — the group the
/// refused call named carries nothing afterwards.
#[tokio::test]
async fn a_registration_the_domain_cannot_hold_is_refused_and_stores_nothing() {
    let (router, engine) = super::ec2_query::emulator();
    let seeded = fixture(&router, &engine).await;

    /// The group every refusal row names, so one search shows that nothing was stored for it.
    const REFUSED_GROUP: &str = "225.1.1.1";

    let refusals = [
        Refusal {
            case: "a request naming no group address at all",
            params: |seeded| {
                let mut params =
                    vec![param("TransitGatewayMulticastDomainId", &seeded.domain_id)];
                let named: Vec<&str> = vec![seeded.interfaces[0].as_str()];
                params.extend(indexed("NetworkInterfaceIds", &named));
                params
            },
            status: REFUSAL_STATUS,
            code: MISSING_PARAMETER,
        },
        Refusal {
            case: "a group address that is a unicast address",
            params: |seeded| {
                register_params(&seeded.domain_id, "10.0.0.1", &seeded.named_interfaces(&[0]))
            },
            status: REFUSAL_STATUS,
            code: INVALID_PARAMETER_VALUE,
        },
        Refusal {
            case: "a group address one above the top of the IPv4 multicast range",
            params: |seeded| {
                register_params(
                    &seeded.domain_id,
                    "240.0.0.0",
                    &seeded.named_interfaces(&[0]),
                )
            },
            status: REFUSAL_STATUS,
            code: INVALID_PARAMETER_VALUE,
        },
        Refusal {
            case: "a group address that is no IP address at all",
            params: |seeded| {
                register_params(
                    &seeded.domain_id,
                    "not-an-address",
                    &seeded.named_interfaces(&[0]),
                )
            },
            status: REFUSAL_STATUS,
            code: INVALID_PARAMETER_VALUE,
        },
        Refusal {
            case: "a value that is no multicast domain id at all",
            params: |seeded| {
                register_params(
                    "tgw-mcast-domain-not-an-id",
                    REFUSED_GROUP,
                    &seeded.named_interfaces(&[0]),
                )
            },
            status: REFUSAL_STATUS,
            code: INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_MALFORMED,
        },
        Refusal {
            case: "a well-formed domain id the account holds no domain for",
            params: |seeded| {
                register_params(
                    &unknown_id(TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_PREFIX),
                    REFUSED_GROUP,
                    &seeded.named_interfaces(&[0]),
                )
            },
            status: REFUSAL_STATUS,
            code: INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_NOT_FOUND,
        },
        Refusal {
            case: "a value that is no network interface id at all",
            params: |seeded| {
                register_params(
                    &seeded.domain_id,
                    REFUSED_GROUP,
                    &["eni-not-an-id".to_string()],
                )
            },
            status: REFUSAL_STATUS,
            code: INVALID_NETWORK_INTERFACE_ID_MALFORMED,
        },
        Refusal {
            case: "a well-formed interface id the account holds no interface for",
            params: |seeded| {
                register_params(
                    &seeded.domain_id,
                    REFUSED_GROUP,
                    &[unknown_id(NETWORK_INTERFACE_ID_PREFIX)],
                )
            },
            status: REFUSAL_STATUS,
            code: INVALID_NETWORK_INTERFACE_ID_NOT_FOUND,
        },
        Refusal {
            case: "an interface in a subnet the domain holds no association for",
            params: |seeded| {
                register_params(
                    &seeded.domain_id,
                    REFUSED_GROUP,
                    ::std::slice::from_ref(&seeded.unreached_interface_id),
                )
            },
            status: REFUSAL_STATUS,
            code: INVALID_PARAMETER_VALUE,
        },
        Refusal {
            case: "an interface reached through an association that has not settled",
            params: |seeded| {
                register_params(
                    &seeded.unsettled_domain_id,
                    REFUSED_GROUP,
                    &seeded.named_interfaces(&[0]),
                )
            },
            status: REFUSAL_STATUS,
            code: INCORRECT_STATE,
        },
        Refusal {
            case: "one interface the domain reaches beside one it does not",
            params: |seeded| {
                register_params(
                    &seeded.domain_id,
                    REFUSED_GROUP,
                    &[
                        seeded.interfaces[0].clone(),
                        seeded.unreached_interface_id.clone(),
                    ],
                )
            },
            status: REFUSAL_STATUS,
            code: INVALID_PARAMETER_VALUE,
        },
        Refusal {
            case: "an authorized dry run of a request that would have succeeded",
            params: |seeded| {
                let mut params = register_params(
                    &seeded.domain_id,
                    REFUSED_GROUP,
                    &seeded.named_interfaces(&[0]),
                );
                params.push(param("DryRun", "true"));
                params
            },
            status: DRY_RUN_STATUS,
            code: DRY_RUN_OPERATION,
        },
    ];

    for refusal in &refusals {
        let case = refusal.case;
        let (status, body) = invoke(&router, ACTION, &(refusal.params)(&seeded)).await;
        assert_eq!(
            status, refusal.status,
            "case {case:?}: expected HTTP {expected}, got {status} with body {body}",
            expected = refusal.status
        );
        assert_eq!(
            error_code(&body),
            refusal.code,
            "case {case:?}: expected the code {expected:?}, got body {body}",
            expected = refusal.code
        );
    }

    // Nothing any refused call named was stored: neither in the domain it named nor in the one
    // whose association has not settled.
    for domain_id in [&seeded.domain_id, &seeded.unsettled_domain_id] {
        let case = "the store after every refusal";
        let page = searched(case, &router, &search_params(domain_id, vec![])).await;
        assert!(
            page.groups.is_empty(),
            "case {case:?}: expected a refused register to store nothing, got {actual:?}",
            actual = page.interface_ids()
        );
    }
}

/// One filter row: the filters a search names and the interfaces their entries carry.
struct FilterRow {
    /// What makes this row a distinct input.
    case: &'static str,
    /// The filters, as `(name, values)` pairs.
    filters: fn(&Fixture) -> Vec<Param>,
    /// The interfaces of the entries the search must select, by fixture index.
    expected: &'static [usize],
}

/// The first group the filter fixture registers sources in.
const FIRST_GROUP: &str = "224.2.2.2";

/// The second group it registers sources in, in a different part of the multicast range so a
/// wildcard can tell the two apart.
const SECOND_GROUP: &str = "239.9.9.9";

/// The search narrows to the entries every filter it documents holds for — and only to those:
/// a filter value nothing carries selects nothing, a filter on the member side selects nothing
/// while only sources are registered, and a name the operation does not document is refused.
#[tokio::test]
async fn the_search_narrows_by_every_documented_filter() {
    let (router, engine) = super::ec2_query::emulator();
    let seeded = fixture(&router, &engine).await;
    let membership_type = catalog_word(
        MEMBERSHIP_TYPE_VALUES,
        "MembershipType",
        MULTICAST_MEMBERSHIP_TYPE_STATIC,
    );
    registered(
        "the filter fixture's first group",
        &router,
        &register_params(
            &seeded.domain_id,
            FIRST_GROUP,
            &seeded.named_interfaces(&[0, 1, 2]),
        ),
    )
    .await;
    registered(
        "the filter fixture's second group",
        &router,
        &register_params(
            &seeded.domain_id,
            SECOND_GROUP,
            &seeded.named_interfaces(&[3, 4]),
        ),
    )
    .await;

    let rows = [
        FilterRow {
            case: "group-ip-address naming one group",
            filters: |_| filters(&[("group-ip-address", &[FIRST_GROUP])]),
            expected: &[0, 1, 2],
        },
        FilterRow {
            case: "group-ip-address naming both groups, joined with OR",
            filters: |_| filters(&[("group-ip-address", &[FIRST_GROUP, SECOND_GROUP])]),
            expected: &[0, 1, 2, 3, 4],
        },
        FilterRow {
            case: "group-ip-address matched with EC2's wildcard",
            filters: |_| filters(&[("group-ip-address", &["239.*"])]),
            expected: &[3, 4],
        },
        FilterRow {
            case: "group-ip-address naming an address no group here has",
            filters: |_| filters(&[("group-ip-address", &["224.0.0.9"])]),
            expected: &[],
        },
        FilterRow {
            case: "is-group-source naming the side every registration here is on",
            filters: |_| filters(&[("is-group-source", &["true"])]),
            expected: &[0, 1, 2, 3, 4],
        },
        FilterRow {
            case: "is-group-source naming the other side",
            filters: |_| filters(&[("is-group-source", &["false"])]),
            expected: &[],
        },
        FilterRow {
            case: "is-group-member naming a side no registration here is on",
            filters: |_| filters(&[("is-group-member", &["true"])]),
            expected: &[],
        },
        FilterRow {
            case: "is-group-member naming the side every entry here reports",
            filters: |_| filters(&[("is-group-member", &["false"])]),
            expected: &[0, 1, 2, 3, 4],
        },
        FilterRow {
            case: "source-type naming the type of a registration a caller made",
            filters: |_| filters(&[("source-type", &[MULTICAST_MEMBERSHIP_TYPE_STATIC])]),
            expected: &[0, 1, 2, 3, 4],
        },
        FilterRow {
            case: "member-type, which no entry carries while only sources are registered",
            filters: |_| filters(&[("member-type", &[MULTICAST_MEMBERSHIP_TYPE_STATIC])]),
            expected: &[],
        },
        FilterRow {
            case: "subnet-id naming the subnet one registered interface is in",
            filters: |seeded| filters(&[("subnet-id", &[seeded.subnets[1].as_str()])]),
            expected: &[1],
        },
        FilterRow {
            case: "transit-gateway-attachment-id naming the attachment reaching them all",
            filters: |seeded| {
                filters(&[(
                    "transit-gateway-attachment-id",
                    &[seeded.attachment_id.as_str()],
                )])
            },
            expected: &[0, 1, 2, 3, 4],
        },
        FilterRow {
            case: "resource-id naming the VPC that attachment attaches",
            filters: |seeded| filters(&[("resource-id", &[seeded.vpc_id.as_str()])]),
            expected: &[0, 1, 2, 3, 4],
        },
        FilterRow {
            case: "resource-type naming that resource's type",
            filters: |_| {
                filters(&[(
                    "resource-type",
                    &[TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC],
                )])
            },
            expected: &[0, 1, 2, 3, 4],
        },
        FilterRow {
            case: "two filters at once, joined with AND",
            filters: |seeded| {
                filters(&[
                    ("group-ip-address", &[FIRST_GROUP]),
                    ("subnet-id", &[seeded.subnets[0].as_str()]),
                ])
            },
            expected: &[0],
        },
        FilterRow {
            case: "two filters at once that no entry satisfies together",
            filters: |seeded| {
                filters(&[
                    ("group-ip-address", &[FIRST_GROUP]),
                    ("subnet-id", &[seeded.subnets[3].as_str()]),
                ])
            },
            expected: &[],
        },
    ];

    for row in &rows {
        let case = row.case;
        let page = searched(
            case,
            &router,
            &search_params(&seeded.domain_id, (row.filters)(&seeded)),
        )
        .await;
        let mut expected = seeded.named_interfaces(row.expected);
        expected.sort();
        assert_eq!(
            page.selected_interface_ids(),
            expected,
            "case {case:?}: expected the entries the filters hold for, got {actual:?}",
            actual = page.selected_interface_ids()
        );
    }

    // The type each entry reports for the side it is on comes from the model's catalog, so a
    // filter on it compares against what the entries actually carry.
    let case = "the source type every entry reports";
    let page = searched(case, &router, &search_params(&seeded.domain_id, vec![])).await;
    for entry in &page.groups {
        assert_eq!(
            entry.source_type.as_deref(),
            Some(membership_type),
            "case {case:?}: expected {membership_type:?}, got {actual:?}",
            actual = entry.source_type
        );
    }

    // A name this operation does not document is refused whether or not an entry would have
    // matched it, so an unsupported filter can never read as "no results".
    for (case, name) in [
        ("a filter this operation does not document", "group-address"),
        ("a documented filter, misspelled", "Group-Ip-Address"),
    ] {
        let (status, body) = invoke(
            &router,
            SEARCH,
            &search_params(&seeded.domain_id, filters(&[(name, &[FIRST_GROUP])])),
        )
        .await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_PARAMETER_VALUE,
            "case {case:?}: expected {INVALID_PARAMETER_VALUE:?}, got body {body}"
        );
    }
}

/// The search cuts the entries into pages of the size asked for, in one stable order, with a
/// token only while a further entry follows — and refuses a page size outside the published
/// range and a token it did not mint.
#[tokio::test]
async fn the_search_pages_the_entries_in_one_stable_order() {
    let (router, engine) = super::ec2_query::emulator();
    let seeded = fixture(&router, &engine).await;
    let group = "226.3.4.5";
    let every: Vec<usize> = (0..REGISTRABLE_INTERFACES).collect();
    registered(
        "the paging fixture",
        &router,
        &register_params(&seeded.domain_id, group, &seeded.named_interfaces(&every)),
    )
    .await;
    // The order the search reports and pages over: the group's address, then the interface.
    let mut ordered = seeded.named_interfaces(&every);
    ordered.sort();

    let case = "one page holding every entry";
    let page = searched(
        case,
        &router,
        &search_params(
            &seeded.domain_id,
            vec![param("MaxResults", &PUBLISHED_MAX_MAX_RESULTS.to_string())],
        ),
    )
    .await;
    assert_eq!(
        page.interface_ids(),
        ordered,
        "case {case:?}: expected every entry once, in ascending order, got {actual:?}",
        actual = page.interface_ids()
    );
    assert_eq!(
        page.next_token, None,
        "case {case:?}: one page holds them all, so no token is due, got {token:?}",
        token = page.next_token
    );

    let case = "the smallest page the model publishes, which one entry follows";
    let first = searched(
        case,
        &router,
        &search_params(
            &seeded.domain_id,
            vec![param("MaxResults", &PUBLISHED_MIN_MAX_RESULTS.to_string())],
        ),
    )
    .await;
    assert_eq!(
        first.interface_ids(),
        ordered[..PUBLISHED_MIN_MAX_RESULTS as usize].to_vec(),
        "case {case:?}: expected the first page of that size, got {actual:?}",
        actual = first.interface_ids()
    );
    let token = first
        .next_token
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: an entry follows, so a token is due"));

    let case = "the page that token leads to";
    let second = searched(
        case,
        &router,
        &search_params(
            &seeded.domain_id,
            vec![
                param("MaxResults", &PUBLISHED_MIN_MAX_RESULTS.to_string()),
                param("NextToken", &token),
            ],
        ),
    )
    .await;
    assert_eq!(
        second.interface_ids(),
        ordered[PUBLISHED_MIN_MAX_RESULTS as usize..].to_vec(),
        "case {case:?}: expected the entries that remain, got {actual:?}",
        actual = second.interface_ids()
    );
    assert_eq!(
        second.next_token, None,
        "case {case:?}: nothing follows the last page, so no token is due, got {token:?}",
        token = second.next_token
    );

    let refusals = [
        (
            "a page size one below the smallest the model publishes",
            vec![param(
                "MaxResults",
                &(PUBLISHED_MIN_MAX_RESULTS - 1).to_string(),
            )],
            INVALID_MAX_RESULTS,
        ),
        (
            "a page size one above the largest the model publishes",
            vec![param(
                "MaxResults",
                &(PUBLISHED_MAX_MAX_RESULTS + 1).to_string(),
            )],
            INVALID_MAX_RESULTS,
        ),
        (
            "a token this service did not mint",
            vec![param("NextToken", "not-a-token")],
            INVALID_PAGINATION_TOKEN,
        ),
    ];
    for (case, extra, code) in refusals {
        let (status, body) = invoke(&router, SEARCH, &search_params(&seeded.domain_id, extra)).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            code,
            "case {case:?}: expected {code:?}, got body {body}"
        );
    }

    // A token minted while paging one domain names a position in THAT domain's entries, so
    // presenting it back against another domain is refused rather than resumed from.
    let case = "a token minted for another domain";
    let (status, body) = invoke(
        &router,
        SEARCH,
        &search_params(
            &seeded.unsettled_domain_id,
            vec![param("NextToken", &token)],
        ),
    )
    .await;
    assert_eq!(
        status, REFUSAL_STATUS,
        "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        INVALID_PAGINATION_TOKEN,
        "case {case:?}: expected {INVALID_PAGINATION_TOKEN:?}, got body {body}"
    );
}
