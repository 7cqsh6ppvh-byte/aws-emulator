// SPDX-License-Identifier: CC0-1.0

//! The EDGE association of an EC2 route table — the one a table has with a GATEWAY — driven
//! over the wire the service speaks: `ec2Query`, an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=<Operation>`,
//! answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: **`AssociateRouteTable` serves the GatewayId form as well as the
//! SubnetId one, and an edge association is a provisioned resource of the table** — the
//! create answers it `associating` and the clock carries it to `associated`, the
//! disassociate answers `disassociating` and the clock carries it to the terminal
//! `disassociated`, in which `DescribeRouteTables` still reports the record while the id no
//! longer names an association an operation can act on. Every association the table holds is
//! reported beside the others, so taking one away leaves the rest exactly as they were.
//!
//! The rows differ along what that rule generalises over: which KIND of gateway the
//! association binds (an internet gateway, a virtual private gateway), how many associations
//! the one table carries, and the order they are made and taken away in — so no single
//! recorded call is the specification.

use ec2::ops::types::ROUTE_TABLE_ASSOCIATION_STATE_CODE_VALUES;
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, error_code};
use super::rbin_retention_rules::poll_until;
use super::wire::{child, child_text, document, param, Param};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The state an association that is on its way IN is reported in — the
/// `RouteTableAssociationStateCode` catalog's `associating` member
/// (`ec2::ops::types::ROUTE_TABLE_ASSOCIATION_STATE_CODE_VALUES`, generated from the model).
const ASSOCIATING: &str = "associating";

/// The state an association that HOLDS is reported in: the same catalog's `associated`.
const ASSOCIATED: &str = "associated";

/// The state the call that takes an association away reports: the same catalog's
/// `disassociating` — the move that call starts.
const DISASSOCIATING: &str = "disassociating";

/// The TERMINAL state of a disassociation: the same catalog's `disassociated`.
const DISASSOCIATED: &str = "disassociated";

/// The `Type` a virtual private gateway is created with: the only value
/// `CreateVpnGatewayRequest$Type` takes (`GatewayType`, whose one member is `ipsec.1`).
const VPN_GATEWAY_TYPE: &str = "ipsec.1";

/// The emulator the tests drive, as [`super::ec2_query::emulator`] builds it.
fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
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

/// The `associationState`'s `state` code a response reports, or `None` when the body carries
/// no such element at all.
fn association_state(case: &str, body: &str) -> Option<String> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "associationState")
        .map(|node| child_text(node, "state").unwrap_or_default())
}

/// One association as `DescribeRouteTables` reports it: its id, the subnet it binds, the
/// gateway it binds, whether it is the implicit association of a main table, and its state.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    id: String,
    subnet_id: Option<String>,
    gateway_id: Option<String>,
    main: bool,
    state: String,
}

/// Every association a `DescribeRouteTables` body reports, in the order it reports them.
fn reported_associations(case: &str, body: &str) -> Vec<Reported> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "associationSet")
        .flat_map(|set| {
            set.children()
                .filter(|item| item.is_element())
                .collect::<Vec<_>>()
        })
        .map(|item| Reported {
            id: child_text(item, "routeTableAssociationId").unwrap_or_default(),
            subnet_id: child_text(item, "subnetId"),
            gateway_id: child_text(item, "gatewayId"),
            main: child_text(item, "main").as_deref() == Some("true"),
            state: child(item, "associationState")
                .and_then(|state| child_text(state, "state"))
                .unwrap_or_default(),
        })
        .collect()
}

/// A VPC with `cidr_block`, as its id.
async fn create_vpc(case: &str, router: &MultiServiceRouter, cidr_block: &str) -> String {
    let body = ok(case, router, "CreateVpc", &[param("CidrBlock", cidr_block)]).await;
    element(&body, "vpcId").unwrap_or_else(|| panic!("case {case:?}: no <vpcId> in {body}"))
}

/// A subnet of `vpc_id` with `cidr_block`, as its id.
async fn create_subnet(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    cidr_block: &str,
) -> String {
    let body = ok(
        case,
        router,
        "CreateSubnet",
        &[param("VpcId", vpc_id), param("CidrBlock", cidr_block)],
    )
    .await;
    element(&body, "subnetId").unwrap_or_else(|| panic!("case {case:?}: no <subnetId> in {body}"))
}

/// A route table of `vpc_id`, as its id.
async fn create_route_table(case: &str, router: &MultiServiceRouter, vpc_id: &str) -> String {
    let body = ok(case, router, "CreateRouteTable", &[param("VpcId", vpc_id)]).await;
    element(&body, "routeTableId")
        .unwrap_or_else(|| panic!("case {case:?}: no <routeTableId> in {body}"))
}

/// The kind of gateway a row's edge association binds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GatewayKind {
    /// An internet gateway, attached to the VPC by `AttachInternetGateway`.
    Internet,
    /// A virtual private gateway, attached to the VPC by `AttachVpnGateway`.
    VirtualPrivate,
}

/// A gateway of `kind` attached to `vpc_id`, as the id a `RouteGatewayId` names it by.
async fn attached_gateway(
    case: &str,
    router: &MultiServiceRouter,
    kind: GatewayKind,
    vpc_id: &str,
) -> String {
    match kind {
        GatewayKind::Internet => {
            let body = ok(case, router, "CreateInternetGateway", &[]).await;
            let gateway_id = element(&body, "internetGatewayId")
                .unwrap_or_else(|| panic!("case {case:?}: no <internetGatewayId> in {body}"));
            ok(
                case,
                router,
                "AttachInternetGateway",
                &[
                    param("InternetGatewayId", &gateway_id),
                    param("VpcId", vpc_id),
                ],
            )
            .await;
            gateway_id
        }
        GatewayKind::VirtualPrivate => {
            let body = ok(
                case,
                router,
                "CreateVpnGateway",
                &[param("Type", VPN_GATEWAY_TYPE)],
            )
            .await;
            let gateway_id = element(&body, "vpnGatewayId")
                .unwrap_or_else(|| panic!("case {case:?}: no <vpnGatewayId> in {body}"));
            ok(
                case,
                router,
                "AttachVpnGateway",
                &[param("VpnGatewayId", &gateway_id), param("VpcId", vpc_id)],
            )
            .await;
            gateway_id
        }
    }
}

/// The `DescribeRouteTables` body for the one table `route_table_id` names.
async fn describe_route_table(
    case: &str,
    router: &MultiServiceRouter,
    route_table_id: &str,
) -> String {
    ok(
        case,
        router,
        "DescribeRouteTables",
        &[param("RouteTableId.1", route_table_id)],
    )
    .await
}

/// Look again at the table until the association `association_id` is reported in `wanted`,
/// then answer the whole association as it is reported then.
///
/// Waits for the STATE rather than for the span the clock owes the move, so a loaded machine
/// looks again instead of reading too early.
async fn polled_association(
    case: &str,
    router: &MultiServiceRouter,
    route_table_id: &str,
    association_id: &str,
    wanted: &str,
) -> Reported {
    let waiting_for = format!("{association_id} to be reported {wanted:?}");
    poll_until(case, &waiting_for, || async {
        let body = describe_route_table(case, router, route_table_id).await;
        reported_associations(case, &body)
            .into_iter()
            .any(|held| held.id == association_id && held.state == wanted)
    })
    .await;
    let body = describe_route_table(case, router, route_table_id).await;
    reported_associations(case, &body)
        .into_iter()
        .find(|held| held.id == association_id)
        .unwrap_or_else(|| panic!("case {case:?}: {association_id} vanished from {body}"))
}

/// An edge association is served, reported beside the table's other associations, carried to
/// `associated` by the clock, and left reported in the terminal `disassociated` once it is
/// taken away.
#[tokio::test]
async fn an_edge_association_is_served_and_runs_its_whole_lifecycle() {
    let router = emulator();
    // Every state code this suite asserts is one the model publishes, not a word it made up.
    for code in [ASSOCIATING, ASSOCIATED, DISASSOCIATING, DISASSOCIATED] {
        assert!(
            ROUTE_TABLE_ASSOCIATION_STATE_CODE_VALUES.contains(&code),
            "expected {code:?} among the modelled catalog \
             {ROUTE_TABLE_ASSOCIATION_STATE_CODE_VALUES:?}"
        );
    }

    // (case, the VPC's block, the gateway kinds associated with the one table, the subnet
    // blocks also associated with it)
    let cases: [(&str, &str, &[GatewayKind], &[&str]); 4] = [
        (
            "one internet gateway",
            "10.70.0.0/16",
            &[GatewayKind::Internet],
            &[],
        ),
        (
            "one virtual private gateway",
            "10.71.0.0/16",
            &[GatewayKind::VirtualPrivate],
            &[],
        ),
        (
            "a gateway beside a subnet",
            "10.72.0.0/16",
            &[GatewayKind::Internet],
            &["10.72.1.0/24"],
        ),
        (
            "both gateway kinds beside two subnets",
            "10.73.0.0/16",
            &[GatewayKind::Internet, GatewayKind::VirtualPrivate],
            &["10.73.1.0/24", "10.73.2.0/24"],
        ),
    ];

    for (case, vpc_cidr, gateway_kinds, subnet_cidrs) in cases {
        let vpc_id = create_vpc(case, &router, vpc_cidr).await;
        let route_table_id = create_route_table(case, &router, &vpc_id).await;

        // Each edge association is served, and answered in the state it STARTS in: it is on
        // its way in, not yet holding.
        let mut edges: Vec<(String, String)> = Vec::new();
        for kind in gateway_kinds {
            let gateway_id = attached_gateway(case, &router, *kind, &vpc_id).await;
            let body = ok(
                case,
                &router,
                "AssociateRouteTable",
                &[
                    param("RouteTableId", &route_table_id),
                    param("GatewayId", &gateway_id),
                ],
            )
            .await;
            let association_id = element(&body, "associationId")
                .unwrap_or_else(|| panic!("case {case:?}: no <associationId> in {body}"));
            assert!(
                association_id.starts_with("rtbassoc-"),
                "case {case:?}: expected an association id under the rtbassoc- prefix, got \
                 {association_id:?} in {body}"
            );
            let reported = association_state(case, &body);
            assert_eq!(
                reported.as_deref(),
                Some(ASSOCIATING),
                "case {case:?}: expected the edge association of {gateway_id} reported \
                 {ASSOCIATING:?}, got {reported:?} in {body}"
            );
            edges.push((association_id, gateway_id));
        }

        // The subnet associations the same table also carries, each of which holds at once.
        let mut subnets: Vec<(String, String)> = Vec::new();
        for subnet_cidr in subnet_cidrs {
            let subnet_id = create_subnet(case, &router, &vpc_id, subnet_cidr).await;
            let body = ok(
                case,
                &router,
                "AssociateRouteTable",
                &[
                    param("RouteTableId", &route_table_id),
                    param("SubnetId", &subnet_id),
                ],
            )
            .await;
            let association_id = element(&body, "associationId")
                .unwrap_or_else(|| panic!("case {case:?}: no <associationId> in {body}"));
            let reported = association_state(case, &body);
            assert_eq!(
                reported.as_deref(),
                Some(ASSOCIATED),
                "case {case:?}: expected the subnet association of {subnet_id} reported \
                 {ASSOCIATED:?}, got {reported:?} in {body}"
            );
            subnets.push((association_id, subnet_id));
        }

        // The clock carries each edge association to `associated`, and the record reports the
        // gateway it binds — the member a client enumerating a table's attachments reads.
        for (association_id, gateway_id) in &edges {
            let held =
                polled_association(case, &router, &route_table_id, association_id, ASSOCIATED)
                    .await;
            assert_eq!(
                (held.gateway_id.as_deref(), held.subnet_id.as_deref(), held.main),
                (Some(gateway_id.as_str()), None, false),
                "case {case:?}: expected {association_id} to bind the gateway {gateway_id} \
                 and no subnet, got {held:?}"
            );
        }

        // Every association the table holds is reported, in the order they were made.
        let read = describe_route_table(case, &router, &route_table_id).await;
        let reported = reported_associations(case, &read);
        let expected: Vec<&str> = edges
            .iter()
            .chain(subnets.iter())
            .map(|(association_id, _)| association_id.as_str())
            .collect();
        let held_now: Vec<&str> = reported.iter().map(|held| held.id.as_str()).collect();
        assert_eq!(
            held_now, expected,
            "case {case:?}: expected the table to report {expected:?}, got {held_now:?} in \
             {read}"
        );

        // Taking the SUBNET associations away leaves the edge associations exactly as they
        // were: removing one attachment does not remove the others.
        for (association_id, subnet_id) in &subnets {
            ok(
                case,
                &router,
                "DisassociateRouteTable",
                &[param("AssociationId", association_id)],
            )
            .await;
            let read = describe_route_table(case, &router, &route_table_id).await;
            let reported = reported_associations(case, &read);
            assert!(
                !reported.iter().any(|held| &held.id == association_id),
                "case {case:?}: expected the subnet association of {subnet_id} gone, got \
                 {reported:?} in {read}"
            );
            for (edge_id, gateway_id) in &edges {
                let edge = reported.iter().find(|held| &held.id == edge_id);
                assert_eq!(
                    edge.map(|held| held.state.as_str()),
                    Some(ASSOCIATED),
                    "case {case:?}: expected the edge association of {gateway_id} still \
                     {ASSOCIATED:?}, got {edge:?} in {read}"
                );
            }
        }

        // And the edge associations themselves: the call reports the move it started, and the
        // clock carries the record to the TERMINAL state, in which it is still reported.
        for (association_id, gateway_id) in &edges {
            let body = ok(
                case,
                &router,
                "DisassociateRouteTable",
                &[param("AssociationId", association_id)],
            )
            .await;
            let reported = association_state(case, &body);
            assert_eq!(
                reported.as_deref(),
                Some(DISASSOCIATING),
                "case {case:?}: expected the disassociate of {association_id} to report \
                 {DISASSOCIATING:?}, got {reported:?} in {body}"
            );
            let settled = polled_association(
                case,
                &router,
                &route_table_id,
                association_id,
                DISASSOCIATED,
            )
            .await;
            assert_eq!(
                settled.gateway_id.as_deref(),
                Some(gateway_id.as_str()),
                "case {case:?}: expected the terminal record to still name {gateway_id}, got \
                 {settled:?}"
            );

            // A record in the terminal state binds nothing, so the id no longer names an
            // association an operation can act on.
            let (status, body) = call(
                &router,
                "DisassociateRouteTable",
                &[param("AssociationId", association_id)],
            )
            .await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "InvalidAssociationID.NotFound"),
                "case {case:?}: expected a second disassociate of {association_id} refused as \
                 unknown, got {status} with {body}"
            );
        }

        // Nothing still binds the table, so it can be deleted — the terminal records are not
        // dependencies.
        ok(
            case,
            &router,
            "DeleteRouteTable",
            &[param("RouteTableId", &route_table_id)],
        )
        .await;
    }
}

/// The gateway an edge association binds can be associated again once the first association
/// has been taken away, and the table then reports ONE record for that gateway.
#[tokio::test]
async fn a_gateway_can_be_associated_again_after_its_disassociation() {
    let case = "an internet gateway associated twice";
    let router = emulator();
    let vpc_id = create_vpc(case, &router, "10.74.0.0/16").await;
    let route_table_id = create_route_table(case, &router, &vpc_id).await;
    let gateway_id = attached_gateway(case, &router, GatewayKind::Internet, &vpc_id).await;

    let associate = [
        param("RouteTableId", &route_table_id),
        param("GatewayId", &gateway_id),
    ];
    let first = ok(case, &router, "AssociateRouteTable", &associate).await;
    let first_id = element(&first, "associationId")
        .unwrap_or_else(|| panic!("case {case:?}: no <associationId> in {first}"));
    polled_association(case, &router, &route_table_id, &first_id, ASSOCIATED).await;

    // While it HOLDS, a second association of the same gateway is refused rather than added
    // beside it.
    let (status, body) = call(&router, "AssociateRouteTable", &associate).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "Resource.AlreadyAssociated"),
        "case {case:?}: expected a second association of {gateway_id} refused, got {status} \
         with {body}"
    );

    ok(
        case,
        &router,
        "DisassociateRouteTable",
        &[param("AssociationId", &first_id)],
    )
    .await;
    polled_association(case, &router, &route_table_id, &first_id, DISASSOCIATED).await;

    // Once it binds nothing, the gateway may be associated again — and the table reports one
    // record for that gateway, the fresh one, rather than a row per attempt.
    let second = ok(case, &router, "AssociateRouteTable", &associate).await;
    let second_id = element(&second, "associationId")
        .unwrap_or_else(|| panic!("case {case:?}: no <associationId> in {second}"));
    assert_ne!(
        second_id, first_id,
        "case {case:?}: expected a fresh association id, got {second_id} again"
    );
    let read = describe_route_table(case, &router, &route_table_id).await;
    let reported = reported_associations(case, &read);
    let of_gateway: Vec<&Reported> = reported
        .iter()
        .filter(|held| held.gateway_id.as_deref() == Some(gateway_id.as_str()))
        .collect();
    assert_eq!(
        of_gateway
            .iter()
            .map(|held| held.id.as_str())
            .collect::<Vec<&str>>(),
        vec![second_id.as_str()],
        "case {case:?}: expected one record for {gateway_id}, got {of_gateway:?} in {read}"
    );
}

/// An edge association goes with the gateway it binds: deleting the gateway leaves no
/// association naming it, an association being the pair.
#[tokio::test]
async fn deleting_the_gateway_takes_its_edge_association_with_it() {
    let case = "the internet gateway deleted";
    let router = emulator();
    let vpc_id = create_vpc(case, &router, "10.75.0.0/16").await;
    let route_table_id = create_route_table(case, &router, &vpc_id).await;
    let gateway_id = attached_gateway(case, &router, GatewayKind::Internet, &vpc_id).await;
    let body = ok(
        case,
        &router,
        "AssociateRouteTable",
        &[
            param("RouteTableId", &route_table_id),
            param("GatewayId", &gateway_id),
        ],
    )
    .await;
    let association_id = element(&body, "associationId")
        .unwrap_or_else(|| panic!("case {case:?}: no <associationId> in {body}"));
    polled_association(case, &router, &route_table_id, &association_id, ASSOCIATED).await;

    // A gateway is detached before it can be deleted, and the delete is what takes the
    // association away with it.
    ok(
        case,
        &router,
        "DetachInternetGateway",
        &[
            param("InternetGatewayId", &gateway_id),
            param("VpcId", &vpc_id),
        ],
    )
    .await;
    ok(
        case,
        &router,
        "DeleteInternetGateway",
        &[param("InternetGatewayId", &gateway_id)],
    )
    .await;

    let read = describe_route_table(case, &router, &route_table_id).await;
    let reported = reported_associations(case, &read);
    assert!(
        reported.is_empty(),
        "case {case:?}: expected no association left once {gateway_id} is gone, got \
         {reported:?} in {read}"
    );
    let (status, body) = call(
        &router,
        "DisassociateRouteTable",
        &[param("AssociationId", &association_id)],
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "InvalidAssociationID.NotFound"),
        "case {case:?}: expected {association_id} to name nothing once the gateway is gone, \
         got {status} with {body}"
    );
}

/// A request the operation cannot serve as an edge association is REFUSED, each cause in its
/// own code, and nothing is associated.
///
/// The rows differ in WHAT is wrong with the pair: the gateway is one this account holds no
/// gateway for, it is attached to another VPC, it is attached to none at all, and — the two
/// halves of the modelled alternative — both endpoints are named at once and neither is.
#[tokio::test]
async fn an_edge_association_the_pair_does_not_allow_is_refused() {
    let case = "setup";
    let router = emulator();
    let vpc_id = create_vpc(case, &router, "10.76.0.0/16").await;
    let route_table_id = create_route_table(case, &router, &vpc_id).await;
    let subnet_id = create_subnet(case, &router, &vpc_id, "10.76.1.0/24").await;
    // A gateway of ANOTHER network, and one attached to no network at all.
    let other_vpc_id = create_vpc(case, &router, "10.77.0.0/16").await;
    let elsewhere = attached_gateway(case, &router, GatewayKind::Internet, &other_vpc_id).await;
    let unattached = {
        let body = ok(case, &router, "CreateInternetGateway", &[]).await;
        element(&body, "internetGatewayId")
            .unwrap_or_else(|| panic!("case {case:?}: no <internetGatewayId> in {body}"))
    };

    // (case, the parameters beside RouteTableId, the code the refusal carries)
    let cases: [(&str, Vec<Param>, &str); 5] = [
        (
            "a gateway id nothing answers to",
            vec![param("GatewayId", "igw-0a1b2c3d4e5f6a7b8")],
            "InvalidGatewayID.NotFound",
        ),
        (
            "a gateway attached to another network",
            vec![param("GatewayId", &elsewhere)],
            "InvalidParameterValue",
        ),
        (
            "a gateway attached to no network",
            vec![param("GatewayId", &unattached)],
            "InvalidParameterValue",
        ),
        (
            "both endpoints at once",
            vec![
                param("GatewayId", &unattached),
                param("SubnetId", &subnet_id),
            ],
            "InvalidParameterCombination",
        ),
        ("neither endpoint", Vec::new(), "MissingParameter"),
    ];

    for (case, params, code) in cases {
        let mut all = vec![param("RouteTableId", &route_table_id)];
        all.extend(params);
        let (status, body) = call(&router, "AssociateRouteTable", &all).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, code),
            "case {case:?}: expected HTTP 400 {code}, got {status} with {body}"
        );
        assert!(
            association_state(case, &body).is_none(),
            "case {case:?}: expected a refusal to report no association state, got {body}"
        );
    }

    // Nothing above associated anything: a refusal writes no record, so the table still
    // carries none.
    let read = describe_route_table("after the refusals", &router, &route_table_id).await;
    let reported = reported_associations("after the refusals", &read);
    assert!(
        reported.is_empty(),
        "expected no association after every refusal, got {reported:?} in {read}"
    );
}
