// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the four operations that REGISTER and DEREGISTER the members and
//! sources of a transit gateway multicast group, and for the search that reports them, driven
//! over the wire the service actually speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries
//! `Action=RegisterTransitGatewayMulticastGroupMembers` (and the three beside it), answered
//! with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: a registration is of ONE network interface in ONE group of one
//! multicast domain, and it exists only where the domain REACHES that interface — through an
//! association of the subnet the interface is in. A register persists it on the side it names
//! (member or source) and answers the group as it then stands;
//! `SearchTransitGatewayMulticastGroups` reports exactly the registrations the domain holds,
//! one row per (group address, interface), with the attachment, subnet and resource read off
//! the association that reaches it; a deregister takes the interface off the side it names and
//! leaves the other; and a request naming an address no multicast group can have, an interface
//! the domain cannot reach, or a domain the account does not hold is refused with NOTHING
//! written.
//!
//! Every row is a distinct input along what the rule generalises over: how many interfaces one
//! call registers, which SIDE of the group it registers them on, whether one interface is on
//! both sides, whether an id is repeated, which group address is used (including each bound of
//! the multicast block and one past it), and which filter the search is narrowed by. Nothing
//! waits a fixed time for a state the clock owes: the association the registrations hang off is
//! looked at AGAIN until the report says it is in force.

use std::time::{Duration, Instant};

use ec2::ops::types::TransitGatewayVpcAttachment;
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, MULTICAST_ASSOCIATION_STATE_ASSOCIATED,
    MULTICAST_MEMBERSHIP_TYPE_STATIC, TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC,
    TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE,
    TRANSIT_GATEWAY_MULTICAST_DOMAIN_STATE_AVAILABLE, TRANSITION_DELAY,
    TransitGatewayAttachmentView, TransitGatewayMulticastDomainRecord,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message, indexed};
use super::wire::{Param, child_text, document, param, set_items};

/// The Region every call here is signed for, and the zone the network lives in.
const REGION: &str = "us-east-1";
const ZONE: &str = "us-east-1a";

/// The four operations under test, and the search they are read back through.
const REGISTER_MEMBERS: &str = "RegisterTransitGatewayMulticastGroupMembers";
const REGISTER_SOURCES: &str = "RegisterTransitGatewayMulticastGroupSources";
const DEREGISTER_MEMBERS: &str = "DeregisterTransitGatewayMulticastGroupMembers";
const DEREGISTER_SOURCES: &str = "DeregisterTransitGatewayMulticastGroupSources";
const SEARCH: &str = "SearchTransitGatewayMulticastGroups";

/// The HTTP status EC2 answers every refusal of these operations with, and the one it answers
/// `DryRunOperation` with — the request was refused because a precondition the CALLER set
/// holds.
const REFUSAL_STATUS: u16 = 400;
const DRY_RUN_STATUS: u16 = 412;

/// The code the request boundary refuses an absent `@required` member with, before any handler
/// of this service runs.
const BOUNDARY_MISSING_MEMBER: &str = "MissingParameter";

/// A well-formed EC2 id suffix — 17 lowercase hex digits — that nothing in this store mints, so
/// an id built from it is well formed and names no resource.
const UNKNOWN_SUFFIX: &str = "00000000000000000";

/// The group addresses the rows register with. Each is inside the IPv4 multicast block
/// `224.0.0.0/4` (IANA's IPv4 multicast address space registry), which is the only space a
/// multicast group has.
const GROUP: &str = "239.1.2.3";
const SECOND_GROUP: &str = "224.0.1.40";

/// How many network interfaces the fixture puts in the associated subnet.
const INTERFACES: usize = 3;

/// A well-formed id of the kind `prefix` names that no resource of this store has.
fn unknown_id(prefix: &str) -> String {
    format!("{prefix}-{UNKNOWN_SUFFIX}")
}

/// The deadline the poll below gives up at: a large multiple of the service's own transition
/// span, so an assertion is about the state the clock owes and never about how fast the host
/// runs.
fn move_deadline() -> Duration {
    TRANSITION_DELAY * 60
}

/// One call of one of the operations above, signed for the Region above.
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One successful call of `action`, as its body.
async fn ok_body(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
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
            param("AvailabilityZone", ZONE),
        ],
    )
    .await;
    element(&body, "subnetId")
        .unwrap_or_else(|| panic!("CreateSubnet answered no subnetId: {body}"))
}

/// The network interface `CreateNetworkInterface` makes in `subnet_id`.
async fn create_interface(router: &MultiServiceRouter, subnet_id: &str) -> String {
    let body = ok_body(
        "the interface",
        router,
        "CreateNetworkInterface",
        &[param("SubnetId", subnet_id)],
    )
    .await;
    element(&body, "networkInterfaceId").unwrap_or_else(|| {
        panic!("CreateNetworkInterface answered no networkInterfaceId: {body}")
    })
}

/// An `available` VPC attachment of `vpc_id`, as it is stored.
fn vpc_attachment(vpc_id: &str) -> TransitGatewayAttachmentView {
    TransitGatewayAttachmentView::Vpc(TransitGatewayVpcAttachment {
        transit_gateway_id: Some("tgw-0123456789abcdef0".to_string()),
        vpc_id: Some(vpc_id.to_string()),
        // The VPC was created over the wire by this account, so the attachment names this
        // account as the owner of what it attaches.
        vpc_owner_id: Some(engine::emulator_account_id().to_string()),
        state: Some(TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE.to_string()),
        ..Default::default()
    })
}

/// A stored multicast domain in service, holding no association and no registration.
fn empty_domain() -> TransitGatewayMulticastDomainRecord {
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
        associations: Vec::new(),
        pending: None,
    }
}

/// The network, the domain, the association and the interfaces every row is driven against.
struct Fixture {
    /// The domain the registrations are made in.
    domain_id: String,
    /// A second domain of the account, holding no association at all — so a request naming an
    /// interface of the first domain's subnet is refused against it.
    other_domain_id: String,
    /// The attachment the associated subnet is reached through.
    attachment_id: String,
    /// The VPC that attachment attaches.
    vpc_id: String,
    /// The subnet the domain is associated with.
    subnet_id: String,
    /// [`INTERFACES`] interfaces of that subnet, in creation order.
    interfaces: Vec<String>,
    /// An interface of a subnet NO association of either domain reaches.
    unreachable_interface: String,
}

/// Seed [`Fixture`]: the network and the interfaces over the wire, the attachment and the two
/// domains through the store's own writers, then the subnet association over the wire — so the
/// association the registrations hang off was MADE by the operation that makes one, and is
/// polled to the state the clock owes it.
async fn fixture(router: &MultiServiceRouter, engine: &engine::InMemoryEngine) -> Fixture {
    let vpc_id = create_vpc(router, "10.90.0.0/16").await;
    let subnet_id = create_subnet(router, &vpc_id, "10.90.1.0/24").await;
    let mut interfaces = Vec::with_capacity(INTERFACES);
    for _ in 0..INTERFACES {
        interfaces.push(create_interface(router, &subnet_id).await);
    }
    let other_subnet_id = create_subnet(router, &vpc_id, "10.90.2.0/24").await;
    let unreachable_interface = create_interface(router, &other_subnet_id).await;

    let (attachment_id, domain_id, other_domain_id) = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        let attachment_id = guard
            .insert_transit_gateway_attachment(vpc_attachment(&vpc_id))
            .expect("the store holds the seeded attachment");
        let domain_id = guard
            .insert_transit_gateway_multicast_domain(empty_domain())
            .expect("the store holds the seeded multicast domain");
        let other_domain_id = guard
            .insert_transit_gateway_multicast_domain(empty_domain())
            .expect("the store holds the second seeded multicast domain");
        (attachment_id, domain_id, other_domain_id)
    };

    ok_body(
        "the fixture's association",
        router,
        "AssociateTransitGatewayMulticastDomain",
        &[
            param("TransitGatewayMulticastDomainId", &domain_id),
            param("TransitGatewayAttachmentId", &attachment_id),
            param("SubnetIds.1", &subnet_id),
        ],
    )
    .await;
    // An association is in force only once the move the clock owes it falls due, and a
    // registration can only be made through one that is: the CONDITION is looked for again
    // until it holds, so nothing here depends on how fast the host runs.
    let deadline = Instant::now() + move_deadline();
    loop {
        let body = ok_body(
            "the fixture's association",
            router,
            "GetTransitGatewayMulticastDomainAssociations",
            &[param("TransitGatewayMulticastDomainId", &domain_id)],
        )
        .await;
        let parsed = document("the fixture's association", &body);
        let reached = set_items(parsed.root_element(), "multicastDomainAssociations")
            .into_iter()
            .filter_map(|item| super::wire::child(item, "subnet"))
            .any(|subnet| {
                child_text(subnet, "state").as_deref()
                    == Some(MULTICAST_ASSOCIATION_STATE_ASSOCIATED)
            });
        if reached {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the fixture's association never reached {MULTICAST_ASSOCIATION_STATE_ASSOCIATED}: \
             {body}"
        );
        tokio::time::sleep(TRANSITION_DELAY / 10).await;
    }

    Fixture {
        domain_id,
        other_domain_id,
        attachment_id,
        vpc_id,
        subnet_id,
        interfaces,
        unreachable_interface,
    }
}

/// The request members of one register or deregister call.
fn registration_params(domain_id: &str, group: &str, interfaces: &[&str]) -> Vec<Param> {
    let mut params = vec![
        param("TransitGatewayMulticastDomainId", domain_id),
        param("GroupIpAddress", group),
    ];
    params.extend(indexed("NetworkInterfaceIds", interfaces));
    params
}

/// The interface ids one register or deregister answered, under `set` — the
/// `registeredNetworkInterfaceIds` of a register and the `deregisteredNetworkInterfaceIds` of a
/// deregister.
fn answered_ids(case: &str, body: &str, set: &str) -> Vec<String> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == set)
        .flat_map(|node| node.children().filter(roxmltree::Node::is_element))
        .map(|item| item.text().unwrap_or_default().to_string())
        .collect()
}

/// One row the search reported: every member of `TransitGatewayMulticastGroup` this suite
/// asserts on.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Reported {
    group_ip_address: Option<String>,
    network_interface_id: Option<String>,
    group_member: Option<String>,
    group_source: Option<String>,
    member_type: Option<String>,
    source_type: Option<String>,
    subnet_id: Option<String>,
    attachment_id: Option<String>,
    resource_id: Option<String>,
    resource_type: Option<String>,
    resource_owner_id: Option<String>,
}

/// The rows one search answered, in the order the body reported them.
async fn searched(case: &str, router: &MultiServiceRouter, params: &[Param]) -> Vec<Reported> {
    let body = ok_body(case, router, SEARCH, params).await;
    let parsed = document(case, &body);
    set_items(parsed.root_element(), "multicastGroups")
        .into_iter()
        .map(|item| Reported {
            group_ip_address: child_text(item, "groupIpAddress"),
            network_interface_id: child_text(item, "networkInterfaceId"),
            group_member: child_text(item, "groupMember"),
            group_source: child_text(item, "groupSource"),
            member_type: child_text(item, "memberType"),
            source_type: child_text(item, "sourceType"),
            subnet_id: child_text(item, "subnetId"),
            attachment_id: child_text(item, "transitGatewayAttachmentId"),
            resource_id: child_text(item, "resourceId"),
            resource_type: child_text(item, "resourceType"),
            resource_owner_id: child_text(item, "resourceOwnerId"),
        })
        .collect()
}

/// The `(group address, interface id, member, source)` rows the STORE holds for one domain,
/// read straight out of it.
fn stored_groups(
    engine: &engine::InMemoryEngine,
    domain_id: &str,
) -> Vec<(String, String, bool, bool)> {
    engine
        .state::<Ec2State>()
        .lock()
        .multicast_group_registrations_of(domain_id)
        .map(|held| {
            (
                held.group_ip_address.clone(),
                held.network_interface_id.clone(),
                held.group_member,
                held.group_source,
            )
        })
        .collect()
}

/// One row of the register table: which of the fixture's interfaces the call names, by index,
/// on which side of which group, and the interfaces the group must then hold on that side.
struct Row {
    /// What distinguishes this row.
    case: &'static str,
    /// The operation the row calls.
    action: &'static str,
    /// The group the row registers with.
    group: &'static str,
    /// Indexes into [`Fixture::interfaces`], in the order the request names them.
    named: &'static [usize],
    /// The indexes the answer must report, in order.
    expected: &'static [usize],
}

/// The rows: one interface, two in an order that is not the store's, every interface of the
/// subnet, one named twice — which asks for ONE registration — and the same on the SOURCE side
/// and against a second group address.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one member",
            action: REGISTER_MEMBERS,
            group: GROUP,
            named: &[0],
            expected: &[0],
        },
        Row {
            case: "two members, named in an order of the caller's own",
            action: REGISTER_MEMBERS,
            group: GROUP,
            named: &[2, 0],
            // The group is answered as the store holds it, which is the order the
            // registrations were made in — the request's own.
            expected: &[2, 0],
        },
        Row {
            case: "every interface of the associated subnet as a member",
            action: REGISTER_MEMBERS,
            group: GROUP,
            named: &[0, 1, 2],
            expected: &[0, 1, 2],
        },
        Row {
            case: "one member named twice",
            action: REGISTER_MEMBERS,
            group: GROUP,
            named: &[1, 1],
            expected: &[1],
        },
        Row {
            case: "one source of a group at the other end of the multicast block",
            action: REGISTER_SOURCES,
            group: SECOND_GROUP,
            named: &[1],
            expected: &[1],
        },
        Row {
            case: "two sources",
            action: REGISTER_SOURCES,
            group: GROUP,
            named: &[0, 1],
            expected: &[0, 1],
        },
    ]
}

/// The rule's write half, over every row: the register answers the interfaces the group now
/// holds on the side it named, the store holds one registration per (group, interface), and the
/// search reports each of them under the association that reaches it.
#[tokio::test]
async fn registering_a_group_persists_one_registration_per_interface_named() {
    for row in rows() {
        let case = row.case;
        let (router, engine) = super::ec2_query::emulator();
        let seeded = fixture(&router, &engine).await;
        let named: Vec<&str> = row
            .named
            .iter()
            .map(|index| seeded.interfaces[*index].as_str())
            .collect();
        let expected: Vec<String> = row
            .expected
            .iter()
            .map(|index| seeded.interfaces[*index].clone())
            .collect();
        let registering_members = row.action == REGISTER_MEMBERS;

        let body = ok_body(
            case,
            &router,
            row.action,
            &registration_params(&seeded.domain_id, row.group, &named),
        )
        .await;

        assert_eq!(
            answered_ids(case, &body, "registeredNetworkInterfaceIds"),
            expected,
            "case {case:?}: expected the group to hold exactly the interfaces registered, got \
             {body}"
        );
        assert_eq!(
            element(&body, "groupIpAddress").as_deref(),
            Some(row.group),
            "case {case:?}: expected the group's own address, got {body}"
        );
        assert_eq!(
            element(&body, "transitGatewayMulticastDomainId").as_deref(),
            Some(seeded.domain_id.as_str()),
            "case {case:?}: expected the domain's own id, got {body}"
        );

        // The store holds one registration per interface named and nothing else.
        let mut held = stored_groups(&engine, &seeded.domain_id);
        held.sort();
        let mut owed: Vec<(String, String, bool, bool)> = expected
            .iter()
            .map(|network_interface_id| {
                (
                    row.group.to_string(),
                    network_interface_id.clone(),
                    registering_members,
                    !registering_members,
                )
            })
            .collect();
        owed.sort();
        assert_eq!(
            held, owed,
            "case {case:?}: the store must hold exactly the registrations the call made"
        );

        // And the search reports them, each under the association that reaches it.
        let mut reported = searched(
            case,
            &router,
            &[param("TransitGatewayMulticastDomainId", &seeded.domain_id)],
        )
        .await;
        reported.sort();
        let mut owed: Vec<Reported> = expected
            .iter()
            .map(|network_interface_id| Reported {
                group_ip_address: Some(row.group.to_string()),
                network_interface_id: Some(network_interface_id.clone()),
                group_member: Some(registering_members.to_string()),
                group_source: Some((!registering_members).to_string()),
                member_type: registering_members
                    .then(|| MULTICAST_MEMBERSHIP_TYPE_STATIC.to_string()),
                source_type: (!registering_members)
                    .then(|| MULTICAST_MEMBERSHIP_TYPE_STATIC.to_string()),
                subnet_id: Some(seeded.subnet_id.clone()),
                attachment_id: Some(seeded.attachment_id.clone()),
                resource_id: Some(seeded.vpc_id.clone()),
                resource_type: Some(TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC.to_string()),
                resource_owner_id: Some(engine::emulator_account_id().to_string()),
            })
            .collect();
        owed.sort();
        assert_eq!(
            reported, owed,
            "case {case:?}: the search must report exactly the registrations the register made"
        );

        // The same call again is IDEMPOTENT: a group holds one row per interface, so nothing is
        // added by registering an interface it already holds on that side.
        let repeated = ok_body(
            case,
            &router,
            row.action,
            &registration_params(&seeded.domain_id, row.group, &named),
        )
        .await;
        assert_eq!(
            answered_ids(case, &repeated, "registeredNetworkInterfaceIds"),
            expected,
            "case {case:?}: a repeated register must answer the same group, got {repeated}"
        );
        assert_eq!(
            stored_groups(&engine, &seeded.domain_id).len(),
            expected.len(),
            "case {case:?}: a repeated register must add no registration"
        );
    }
}

/// One interface may be BOTH a member and a source of one group: the two registrations are
/// independent, they are reported as one row carrying both sides, and deregistering one side
/// leaves the other — while an interface left on neither side is no longer part of the group at
/// all.
#[tokio::test]
async fn the_two_sides_of_a_group_are_registered_and_deregistered_independently() {
    let case = "one interface on both sides of one group";
    let (router, engine) = super::ec2_query::emulator();
    let seeded = fixture(&router, &engine).await;
    let both = seeded.interfaces[0].as_str();
    let member_only = seeded.interfaces[1].as_str();

    for (action, named) in [
        (REGISTER_MEMBERS, vec![both, member_only]),
        (REGISTER_SOURCES, vec![both]),
    ] {
        ok_body(
            case,
            &router,
            action,
            &registration_params(&seeded.domain_id, GROUP, &named),
        )
        .await;
    }

    let reported = searched(
        case,
        &router,
        &[
            param("TransitGatewayMulticastDomainId", &seeded.domain_id),
            param("Filter.1.Name", "group-ip-address"),
            param("Filter.1.Value.1", GROUP),
        ],
    )
    .await;
    let on_both = reported
        .iter()
        .find(|row| row.network_interface_id.as_deref() == Some(both))
        .unwrap_or_else(|| panic!("case {case:?}: the search reported no row for {both}"));
    assert_eq!(
        (
            on_both.group_member.as_deref(),
            on_both.group_source.as_deref(),
            on_both.member_type.as_deref(),
            on_both.source_type.as_deref(),
        ),
        (
            Some("true"),
            Some("true"),
            Some(MULTICAST_MEMBERSHIP_TYPE_STATIC),
            Some(MULTICAST_MEMBERSHIP_TYPE_STATIC),
        ),
        "case {case:?}: an interface on both sides must be reported on both, got {on_both:?}"
    );
    assert_eq!(
        reported.len(),
        2,
        "case {case:?}: a group holds one row per interface however many sides it is on, got \
         {reported:?}"
    );

    // Off the SOURCE side: the member registration stays, so the row stays with one side set.
    let body = ok_body(
        case,
        &router,
        DEREGISTER_SOURCES,
        &registration_params(&seeded.domain_id, GROUP, &[both]),
    )
    .await;
    assert_eq!(
        answered_ids(case, &body, "deregisteredNetworkInterfaceIds"),
        vec![both.to_string()],
        "case {case:?}: the deregister must answer the interface it took off, got {body}"
    );
    let mut held = stored_groups(&engine, &seeded.domain_id);
    held.sort();
    let mut owed = vec![
        (GROUP.to_string(), both.to_string(), true, false),
        (GROUP.to_string(), member_only.to_string(), true, false),
    ];
    owed.sort();
    assert_eq!(
        held, owed,
        "case {case:?}: taking an interface off one side must leave the other"
    );

    // Off the MEMBER side too: nothing is left of either interface's registration.
    let body = ok_body(
        case,
        &router,
        DEREGISTER_MEMBERS,
        &registration_params(&seeded.domain_id, GROUP, &[both, member_only]),
    )
    .await;
    let mut answered = answered_ids(case, &body, "deregisteredNetworkInterfaceIds");
    answered.sort();
    let mut expected = vec![both.to_string(), member_only.to_string()];
    expected.sort();
    assert_eq!(
        answered, expected,
        "case {case:?}: the deregister must answer both interfaces, got {body}"
    );
    assert!(
        stored_groups(&engine, &seeded.domain_id).is_empty(),
        "case {case:?}: an interface on neither side is no longer part of the group, got {held:?}"
    );
    assert!(
        searched(
            case,
            &router,
            &[param("TransitGatewayMulticastDomainId", &seeded.domain_id)],
        )
        .await
        .is_empty(),
        "case {case:?}: a domain nothing is registered with reports no group at all"
    );

    // A deregister of an interface the group does not hold takes nothing off, which is
    // different from a refusal: the request names resources the domain reaches.
    let body = ok_body(
        case,
        &router,
        DEREGISTER_MEMBERS,
        &registration_params(&seeded.domain_id, GROUP, &[both]),
    )
    .await;
    assert!(
        answered_ids(case, &body, "deregisteredNetworkInterfaceIds").is_empty(),
        "case {case:?}: nothing was registered, so nothing was deregistered, got {body}"
    );
}

/// One row of the filter table: the filter the search carries, and the interfaces the rows it
/// reports must be of.
struct FilterRow {
    case: &'static str,
    name: &'static str,
    /// The value, or `None` for a value taken from the fixture by [`FilterRow::value`].
    value: Option<&'static str>,
    /// Which fixture value the filter compares against, when it is not a literal.
    fixture_value: fn(&Fixture) -> String,
    /// Indexes into [`Fixture::interfaces`] the report must carry, in ascending id order.
    expected: &'static [usize],
}

/// The search's filters, each narrowing the two registrations the fixture makes: the group
/// address, the two sides, the membership type, the subnet, the attachment and the resource.
fn filter_rows() -> Vec<FilterRow> {
    vec![
        FilterRow {
            case: "the group address of the one group",
            name: "group-ip-address",
            value: Some(GROUP),
            fixture_value: |_| GROUP.to_string(),
            expected: &[0, 1],
        },
        FilterRow {
            case: "the group address nothing is registered with",
            name: "group-ip-address",
            value: Some(SECOND_GROUP),
            fixture_value: |_| SECOND_GROUP.to_string(),
            expected: &[],
        },
        FilterRow {
            case: "the members of the group",
            name: "is-group-member",
            value: Some("true"),
            fixture_value: |_| "true".to_string(),
            expected: &[0],
        },
        FilterRow {
            case: "the sources of the group",
            name: "is-group-source",
            value: Some("true"),
            fixture_value: |_| "true".to_string(),
            expected: &[1],
        },
        FilterRow {
            case: "the membership type a caller's own registration carries",
            name: "member-type",
            value: Some(MULTICAST_MEMBERSHIP_TYPE_STATIC),
            fixture_value: |_| MULTICAST_MEMBERSHIP_TYPE_STATIC.to_string(),
            expected: &[0],
        },
        FilterRow {
            case: "the subnet the registrations are in",
            name: "subnet-id",
            value: None,
            fixture_value: |seeded| seeded.subnet_id.clone(),
            expected: &[0, 1],
        },
        FilterRow {
            case: "the attachment the subnet is reached through",
            name: "transit-gateway-attachment-id",
            value: None,
            fixture_value: |seeded| seeded.attachment_id.clone(),
            expected: &[0, 1],
        },
        FilterRow {
            case: "the resource the attachment attaches",
            name: "resource-id",
            value: None,
            fixture_value: |seeded| seeded.vpc_id.clone(),
            expected: &[0, 1],
        },
        FilterRow {
            case: "the type of that resource",
            name: "resource-type",
            value: Some(TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC),
            fixture_value: |_| TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC.to_string(),
            expected: &[0, 1],
        },
        FilterRow {
            case: "a subnet of the account no registration is in",
            name: "subnet-id",
            value: None,
            fixture_value: |_| unknown_id("subnet"),
            expected: &[],
        },
    ]
}

/// The search's narrowing half: one filter selects exactly the registrations whose own value it
/// names, and selects none where nothing carries that value.
#[tokio::test]
async fn a_search_filter_selects_the_registrations_carrying_its_value() {
    let (router, engine) = super::ec2_query::emulator();
    let seeded = fixture(&router, &engine).await;
    // One interface on the member side and another on the source side, so every filter below
    // has something to narrow and nothing is selected by construction.
    for (action, index) in [(REGISTER_MEMBERS, 0usize), (REGISTER_SOURCES, 1usize)] {
        ok_body(
            "the registrations",
            &router,
            action,
            &registration_params(&seeded.domain_id, GROUP, &[seeded.interfaces[index].as_str()]),
        )
        .await;
    }

    for row in filter_rows() {
        let case = row.case;
        let value = row.value.map_or_else(
            || (row.fixture_value)(&seeded),
            |literal| literal.to_string(),
        );
        let reported = searched(
            case,
            &router,
            &[
                param("TransitGatewayMulticastDomainId", &seeded.domain_id),
                param("Filter.1.Name", row.name),
                param("Filter.1.Value.1", &value),
            ],
        )
        .await;
        let mut expected: Vec<String> = row
            .expected
            .iter()
            .map(|index| seeded.interfaces[*index].clone())
            .collect();
        expected.sort();
        let mut answered: Vec<String> = reported
            .iter()
            .map(|held| held.network_interface_id.clone().unwrap_or_default())
            .collect();
        answered.sort();
        assert_eq!(
            answered, expected,
            "case {case:?}: the filter {name:?}={value:?} must select {expected:?}, got \
             {answered:?}",
            name = row.name
        );
    }
}

/// One row of the refusal table: a request that cannot be served, and the code it earns.
struct Refusal {
    case: &'static str,
    /// The operation the row calls.
    action: &'static str,
    /// The request, built from the seeded fixture.
    params: fn(&Fixture) -> Vec<Param>,
    status: u16,
    code: &'static str,
}

/// The rows: a domain the account holds no domain for, a value that is no domain id at all, an
/// interface the account does not hold, one the domain cannot reach, a request naming no
/// interface, each BOUND of the multicast block and one past it on either side, a value that is
/// no address at all, an undocumented search filter and a dry run.
fn refusals() -> Vec<Refusal> {
    vec![
        Refusal {
            case: "a well-formed domain id this account holds no domain for",
            action: REGISTER_MEMBERS,
            params: |seeded| {
                registration_params(
                    &unknown_id(ec2::state::TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_PREFIX),
                    GROUP,
                    &[seeded.interfaces[0].as_str()],
                )
            },
            status: REFUSAL_STATUS,
            code: ec2::state::INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_NOT_FOUND,
        },
        Refusal {
            case: "a value that is not a multicast domain id at all",
            action: REGISTER_MEMBERS,
            params: |seeded| {
                registration_params(
                    "tgw-mcast-domain-not-hex",
                    GROUP,
                    &[seeded.interfaces[0].as_str()],
                )
            },
            status: REFUSAL_STATUS,
            code: ec2::state::INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_MALFORMED,
        },
        Refusal {
            case: "a well-formed interface id this account holds no interface for",
            action: REGISTER_MEMBERS,
            params: |seeded| {
                registration_params(
                    &seeded.domain_id,
                    GROUP,
                    &[&unknown_id(ec2::state::NETWORK_INTERFACE_ID_PREFIX)],
                )
            },
            status: REFUSAL_STATUS,
            code: ec2::state::INVALID_NETWORK_INTERFACE_ID_NOT_FOUND,
        },
        Refusal {
            case: "a value that is not a network interface id at all",
            action: REGISTER_MEMBERS,
            params: |seeded| registration_params(&seeded.domain_id, GROUP, &["eni-not-hex"]),
            status: REFUSAL_STATUS,
            code: ec2::state::INVALID_NETWORK_INTERFACE_ID_MALFORMED,
        },
        Refusal {
            case: "an interface in a subnet the domain holds no association for",
            action: REGISTER_MEMBERS,
            params: |seeded| {
                registration_params(
                    &seeded.domain_id,
                    GROUP,
                    &[seeded.unreachable_interface.as_str()],
                )
            },
            status: REFUSAL_STATUS,
            code: ec2::state::INVALID_PARAMETER_VALUE,
        },
        Refusal {
            case: "an interface of another domain's subnet, which this domain does not reach",
            action: REGISTER_MEMBERS,
            params: |seeded| {
                registration_params(
                    &seeded.other_domain_id,
                    GROUP,
                    &[seeded.interfaces[0].as_str()],
                )
            },
            status: REFUSAL_STATUS,
            code: ec2::state::INVALID_PARAMETER_VALUE,
        },
        Refusal {
            case: "a request naming no interface at all",
            action: REGISTER_MEMBERS,
            params: |seeded| registration_params(&seeded.domain_id, GROUP, &[]),
            status: REFUSAL_STATUS,
            code: BOUNDARY_MISSING_MEMBER,
        },
        Refusal {
            case: "a request naming no group address",
            action: REGISTER_MEMBERS,
            params: |seeded| {
                vec![
                    param("TransitGatewayMulticastDomainId", &seeded.domain_id),
                    param("NetworkInterfaceIds.1", &seeded.interfaces[0]),
                ]
            },
            status: REFUSAL_STATUS,
            code: BOUNDARY_MISSING_MEMBER,
        },
        Refusal {
            // One address below the multicast block's first (224.0.0.0).
            case: "an address one below the multicast block",
            action: REGISTER_MEMBERS,
            params: |seeded| {
                registration_params(
                    &seeded.domain_id,
                    "223.255.255.255",
                    &[seeded.interfaces[0].as_str()],
                )
            },
            status: REFUSAL_STATUS,
            code: ec2::state::INVALID_PARAMETER_VALUE,
        },
        Refusal {
            // One address above the block's last (239.255.255.255).
            case: "an address one above the multicast block",
            action: REGISTER_SOURCES,
            params: |seeded| {
                registration_params(
                    &seeded.domain_id,
                    "240.0.0.0",
                    &[seeded.interfaces[0].as_str()],
                )
            },
            status: REFUSAL_STATUS,
            code: ec2::state::INVALID_PARAMETER_VALUE,
        },
        Refusal {
            case: "a unicast address of the VPC's own space",
            action: REGISTER_MEMBERS,
            params: |seeded| {
                registration_params(
                    &seeded.domain_id,
                    "10.90.1.17",
                    &[seeded.interfaces[0].as_str()],
                )
            },
            status: REFUSAL_STATUS,
            code: ec2::state::INVALID_PARAMETER_VALUE,
        },
        Refusal {
            case: "a value that is no address at all",
            action: REGISTER_MEMBERS,
            params: |seeded| {
                registration_params(
                    &seeded.domain_id,
                    "not-an-address",
                    &[seeded.interfaces[0].as_str()],
                )
            },
            status: REFUSAL_STATUS,
            code: ec2::state::INVALID_PARAMETER_VALUE,
        },
        Refusal {
            case: "a deregister naming no domain",
            action: DEREGISTER_MEMBERS,
            params: |seeded| {
                vec![
                    param("GroupIpAddress", GROUP),
                    param("NetworkInterfaceIds.1", &seeded.interfaces[0]),
                ]
            },
            status: REFUSAL_STATUS,
            code: BOUNDARY_MISSING_MEMBER,
        },
        Refusal {
            case: "a search of a domain this account holds no domain for",
            action: SEARCH,
            params: |_| {
                vec![param(
                    "TransitGatewayMulticastDomainId",
                    &unknown_id(ec2::state::TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_PREFIX),
                )]
            },
            status: REFUSAL_STATUS,
            code: ec2::state::INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_NOT_FOUND,
        },
        Refusal {
            case: "a search narrowed by a filter this operation does not document",
            action: SEARCH,
            params: |seeded| {
                vec![
                    param("TransitGatewayMulticastDomainId", &seeded.domain_id),
                    param("Filter.1.Name", "group-member"),
                    param("Filter.1.Value.1", "true"),
                ]
            },
            status: REFUSAL_STATUS,
            code: ec2::state::INVALID_PARAMETER_VALUE,
        },
        Refusal {
            case: "an authorized dry run of a register that would have succeeded",
            action: REGISTER_MEMBERS,
            params: |seeded| {
                let mut params = registration_params(
                    &seeded.domain_id,
                    GROUP,
                    &[seeded.interfaces[0].as_str()],
                );
                params.push(param("DryRun", "true"));
                params
            },
            status: DRY_RUN_STATUS,
            code: ec2::state::DRY_RUN_OPERATION,
        },
        Refusal {
            case: "an authorized dry run of a search",
            action: SEARCH,
            params: |seeded| {
                vec![
                    param("TransitGatewayMulticastDomainId", &seeded.domain_id),
                    param("DryRun", "true"),
                ]
            },
            status: DRY_RUN_STATUS,
            code: ec2::state::DRY_RUN_OPERATION,
        },
    ]
}

/// The rule's refusal half, over every row: the request is refused with the code of the
/// resource (or the member) at fault, and the domain holds no registration afterwards.
#[tokio::test]
async fn a_registration_that_cannot_be_served_is_refused_and_writes_nothing() {
    for refusal in refusals() {
        let case = refusal.case;
        let (router, engine) = super::ec2_query::emulator();
        let seeded = fixture(&router, &engine).await;

        let (status, body) = invoke(&router, refusal.action, &(refusal.params)(&seeded)).await;
        assert_eq!(
            status, refusal.status,
            "case {case:?}: expected HTTP {expected}, got {status} with body {body}",
            expected = refusal.status
        );
        assert_eq!(
            error_code(&body),
            refusal.code,
            "case {case:?}: expected the code {expected:?}, got {body}",
            expected = refusal.code
        );
        assert!(
            stored_groups(&engine, &seeded.domain_id).is_empty()
                && stored_groups(&engine, &seeded.other_domain_id).is_empty(),
            "case {case:?}: a refused request must write nothing, got {held:?}",
            held = stored_groups(&engine, &seeded.domain_id)
        );
    }
}

/// The wording of the refusal for an interface the domain does not reach, asserted on an
/// interface the fixture created rather than on any one recording: the sentence names the
/// interface the REQUEST sent and the domain it was asked against.
#[tokio::test]
async fn an_interface_the_domain_cannot_reach_is_refused_naming_both() {
    let case = "an interface in an unassociated subnet";
    let (router, engine) = super::ec2_query::emulator();
    let seeded = fixture(&router, &engine).await;

    let (status, body) = invoke(
        &router,
        REGISTER_MEMBERS,
        &registration_params(
            &seeded.domain_id,
            GROUP,
            &[seeded.unreachable_interface.as_str()],
        ),
    )
    .await;
    assert_eq!(
        status, REFUSAL_STATUS,
        "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
    );
    let message = error_message(&body);
    assert!(
        message.contains(&seeded.unreachable_interface) && message.contains(&seeded.domain_id),
        "case {case:?}: the refusal must name the interface and the domain, got {message:?}"
    );
}
