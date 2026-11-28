// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `DisassociateClientVpnTargetNetwork`, driven over the wire the service
//! actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body
//! carries `Action=DisassociateClientVpnTargetNetwork`, answered with XML (README.md /
//! OPERATIONS.md "Wire protocol"). ec2Query is selected by the `ec2` signing name in the
//! request's SigV4 credential scope, so every call here carries one.
//!
//! The rule under test is that the operation DISASSOCIATES THE ONE STORED ASSOCIATION THE
//! REQUEST NAMES from the endpoint it was made on: it answers that association's id with
//! `disassociating` (the clock owing it `disassociated` a transition span later, which takes
//! it out of the associations the endpoint reports), deletes the route that association
//! automatically added, and — once the endpoint has no target network left — terminates its
//! active client connections and moves it back to `pending-associate`; a request naming no
//! endpoint, no association, an endpoint this account holds none of, an association that
//! endpoint does not hold — including one already on its way out, which is what a repeated
//! call names — or a dry run, is refused and writes nothing.
//!
//! Every table row is a distinct input along what that generalises over: which network the
//! association joined and in which form (a subnet of a VPC-based endpoint, an Availability
//! Zone of a Transit Gateway-based one), how many target networks the endpoint still has,
//! whether a route was added by the association or by a caller, how far through its
//! disassociation the association already is, and which part of the request cannot be
//! resolved.

use std::time::{Duration, Instant, SystemTime};

use ec2::ops::types::{ClientVpnEndpoint, TransitGatewayConfigurationDescribeEndpointStructure};
use ec2::state::{
    ClientVpnConnectionSpec, ComAmazonawsEc2Amazonec2State as Ec2State,
    CLIENT_VPN_CONNECTION_STATUS_ACTIVE, CLIENT_VPN_CONNECTION_STATUS_TERMINATING,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, error_code, error_message, indexed};
use super::wire::{child, child_text, document, param, Param};

/// The Region every call here is signed for. The Client VPN stores are per account rather
/// than per Region, but a zone is named per Region, so this is the Region whose zones a
/// Transit Gateway association names.
const REGION: &str = "us-east-1";

/// The ec2Query actions this suite drives.
const DISASSOCIATE: &str = "DisassociateClientVpnTargetNetwork";
const ASSOCIATE: &str = "AssociateClientVpnTargetNetwork";

/// The range of the VPC whose subnets are the target networks under test.
const VPC_CIDR: &str = "10.20.0.0/16";

/// EC2's answer to an authorized dry run, the status it carries it on, and its wording.
const DRY_RUN_CODE: &str = "DryRunOperation";
const DRY_RUN_STATUS: u16 = 412;
const DRY_RUN_MESSAGE: &str = "Request would have succeeded, but DryRun flag is set.";

/// EC2's answer to a request naming a target network association the endpoint does not have,
/// and its wording — a bare sentence, naming no part of the request.
const ASSOCIATION_NOT_FOUND_CODE: &str = "InvalidClientVpnAssociationIdNotFound";
const ASSOCIATION_NOT_FOUND_MESSAGE: &str = "Association is not found";

/// How long a poll below is given before it reports that an association never finished
/// disassociating — generously past [`ec2::state::TRANSITION_DELAY`], so a slow machine fails
/// nothing, while a state the loop's guard never leaves still ends the test instead of
/// hanging.
const POLL_DEADLINE: Duration = Duration::from_secs(10);

/// How long a poll waits between calls, as a client's own waiter does.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn call(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// One `action` call that has to be served, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = call(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// A VPC with `cidr_block`, as its id.
async fn create_vpc(case: &str, router: &MultiServiceRouter, cidr_block: &str) -> String {
    let body = ok(case, router, "CreateVpc", &[param("CidrBlock", cidr_block)]).await;
    element(&body, "vpcId").unwrap_or_else(|| panic!("case {case:?}: no <vpcId> in {body}"))
}

/// A subnet of `vpc_id` with `cidr_block` in the Availability Zone `zone`, as its id.
async fn create_subnet(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    cidr_block: &str,
    zone: &str,
) -> String {
    let body = ok(
        case,
        router,
        "CreateSubnet",
        &[
            param("VpcId", vpc_id),
            param("CidrBlock", cidr_block),
            param("AvailabilityZone", zone),
        ],
    )
    .await;
    element(&body, "subnetId").unwrap_or_else(|| panic!("case {case:?}: no <subnetId> in {body}"))
}

/// Write one VPC-based Client VPN endpoint, the way `CreateClientVpnEndpoint` would, and
/// answer the `ClientVpnEndpointId` it was minted with.
fn seed_endpoint(engine: &engine::InMemoryEngine, description: &str) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_client_vpn_endpoint(ClientVpnEndpoint {
            description: Some(description.to_string()),
            client_cidr_block: Some("10.100.0.0/22".to_string()),
            ..Default::default()
        })
        .unwrap_or_else(|| panic!("the store must take the Client VPN endpoint {description:?}"))
}

/// Write one Client VPN endpoint that reaches its target networks through a Transit Gateway
/// rather than through a VPC, and answer its id.
fn seed_transit_gateway_endpoint(engine: &engine::InMemoryEngine) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_client_vpn_endpoint(ClientVpnEndpoint {
            description: Some("a Transit Gateway-based endpoint".to_string()),
            client_cidr_block: Some("10.200.0.0/22".to_string()),
            transit_gateway_configuration: Some(
                TransitGatewayConfigurationDescribeEndpointStructure {
                    transit_gateway_id: Some("tgw-00000000000000001".to_string()),
                    transit_gateway_attachment_id: Some("tgw-attach-00000000000000001".to_string()),
                    ..Default::default()
                },
            ),
            ..Default::default()
        })
        .expect("the store must take the Transit Gateway-based Client VPN endpoint")
}

/// One client connection of `endpoint_id`, written the way the endpoint's own VPN data plane
/// records one, answering the `ConnectionId` it was minted with.
fn seed_connection(engine: &engine::InMemoryEngine, endpoint_id: &str, client_ip: &str) -> String {
    let connection = engine
        .state::<Ec2State>()
        .lock()
        .insert_client_vpn_connection(ClientVpnConnectionSpec {
            client_vpn_endpoint_id: endpoint_id.to_string(),
            username: Some("alice".to_string()),
            common_name: Some("alice".to_string()),
            client_ip: Some(client_ip.to_string()),
            established_at: Some(SystemTime::now()),
        })
        .unwrap_or_else(|| panic!("the store must take a connection of {endpoint_id}"));
    connection
        .connection_id
        .unwrap_or_else(|| panic!("a stored connection of {endpoint_id} must carry an id"))
}

/// The `ClientVpnConnectionStatusCode` the STORE holds for `connection_id` — read without any
/// call, so an assertion on it is about persisted state rather than about a response.
fn stored_connection_status(engine: &engine::InMemoryEngine, connection_id: &str) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .client_vpn_connections
        .get(connection_id)
        .map(|record| ec2::state::client_vpn_connection_status_code(record).to_string())
        .unwrap_or_else(|| panic!("the store must still hold the connection {connection_id}"))
}

/// How many target network associations the store holds, whichever endpoint they belong to —
/// what the "nothing was written" assertions read.
fn stored_associations(engine: &engine::InMemoryEngine) -> usize {
    engine
        .state::<Ec2State>()
        .lock()
        .client_vpn_target_networks
        .len()
}

/// Associate `network` (the member naming it, and its value) with `endpoint_id`, as the
/// `AssociationId` the call answered.
async fn associate(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
    network: (&str, &str),
) -> String {
    let (member, value) = network;
    let body = ok(
        case,
        router,
        ASSOCIATE,
        &[param("ClientVpnEndpointId", endpoint_id), param(member, value)],
    )
    .await;
    element(&body, "associationId")
        .unwrap_or_else(|| panic!("case {case:?}: no <associationId> in {body}"))
}

/// The `associationId` and `status/code` a `DisassociateClientVpnTargetNetwork` answer
/// carries, read through the document so the association's own status is never confused with
/// a member of the same name elsewhere in the envelope.
fn answered(case: &str, body: &str) -> (String, String) {
    let parsed = document(case, body);
    let root = parsed.root_element();
    (
        child_text(root, "associationId")
            .unwrap_or_else(|| panic!("case {case:?}: no <associationId> in {body}")),
        child(root, "status")
            .and_then(|status| child_text(status, "code"))
            .unwrap_or_else(|| panic!("case {case:?}: no <status><code> in {body}")),
    )
}

/// Every association `DescribeClientVpnTargetNetworks` reports for `endpoint_id`, as
/// (`associationId`, `targetNetworkId`, `status/code`) — the members a caller reads an
/// association back by.
async fn described_associations(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
) -> Vec<(String, String, String)> {
    let body = ok(
        case,
        router,
        "DescribeClientVpnTargetNetworks",
        &[param("ClientVpnEndpointId", endpoint_id)],
    )
    .await;
    let parsed = document(case, &body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "associationId").is_some())
        .map(|association| {
            (
                child_text(association, "associationId").unwrap_or_default(),
                child_text(association, "targetNetworkId").unwrap_or_default(),
                child(association, "status")
                    .and_then(|status| child_text(status, "code"))
                    .unwrap_or_default(),
            )
        })
        .collect()
}

/// The `status/code` an association is reported in, or `None` once the endpoint no longer
/// reports it at all.
async fn described_association_status(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
    association_id: &str,
) -> Option<String> {
    described_associations(case, router, endpoint_id)
        .await
        .into_iter()
        .find(|(reported, _, _)| reported == association_id)
        .map(|(_, _, status)| status)
}

/// Every route `DescribeClientVpnRoutes` reports for `endpoint_id`, as (`destinationCidr`,
/// `targetSubnet`, `origin`).
async fn described_routes(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
) -> Vec<(String, String, String)> {
    let body = ok(
        case,
        router,
        "DescribeClientVpnRoutes",
        &[param("ClientVpnEndpointId", endpoint_id)],
    )
    .await;
    let parsed = document(case, &body);
    let mut routes: Vec<(String, String, String)> = parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "destinationCidr").is_some())
        .map(|route| {
            (
                child_text(route, "destinationCidr").unwrap_or_default(),
                child_text(route, "targetSubnet").unwrap_or_default(),
                child_text(route, "origin").unwrap_or_default(),
            )
        })
        .collect();
    routes.sort();
    routes
}

/// The `status/code` `DescribeClientVpnEndpoints` reports for `endpoint_id`.
async fn described_endpoint_status(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
) -> String {
    let body = ok(
        case,
        router,
        "DescribeClientVpnEndpoints",
        &indexed("ClientVpnEndpointId", &[endpoint_id]),
    )
    .await;
    let parsed = document(case, &body);
    let endpoint = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "clientVpnEndpointId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no endpoint in {body}"));
    child(endpoint, "status")
        .and_then(|status| child_text(status, "code"))
        .unwrap_or_default()
}

/// Describe `endpoint_id`'s associations again and again, exactly as a client's own waiter
/// does, until `association_id` is no longer among them, and answer the last status it was
/// reported in.
///
/// A describe is a REPORT: polling with it applies only the move the clock already owed the
/// association, so waiting this way neither hurries the disassociation nor hides it.
async fn poll_until_gone(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
    association_id: &str,
) -> Option<String> {
    let deadline = Instant::now() + POLL_DEADLINE;
    let mut reported = described_association_status(case, router, endpoint_id, association_id).await;
    while reported.is_some() && Instant::now() < deadline {
        tokio::time::sleep(POLL_INTERVAL).await;
        reported = described_association_status(case, router, endpoint_id, association_id).await;
    }
    reported
}

// ---------------------------------------------------------------------------
// What one disassociation writes, and what reads it back
// ---------------------------------------------------------------------------

/// One row of the subnet table: the subnet to associate and disassociate, and the
/// Availability Zone it sits in.
struct SubnetRow {
    case: &'static str,
    cidr_block: &'static str,
    zone: &'static str,
}

/// The subnets the suite associates and then disassociates. One per Availability Zone — which
/// is as many as one endpoint may hold — and of three different sizes, so no row is another
/// renamed.
fn subnet_rows() -> Vec<SubnetRow> {
    vec![
        SubnetRow {
            case: "a /24 in the first zone",
            cidr_block: "10.20.1.0/24",
            zone: "us-east-1a",
        },
        SubnetRow {
            case: "a /20 in the second zone",
            cidr_block: "10.20.16.0/20",
            zone: "us-east-1b",
        },
        SubnetRow {
            case: "a /28 in the third zone",
            cidr_block: "10.20.32.0/28",
            zone: "us-east-1c",
        },
    ]
}

/// Every disassociated subnet is answered under the association id the request named with
/// `disassociating`, is reported in that state until the clock owes it `disassociated` — at
/// which point the endpoint no longer reports it at all — and takes the route its association
/// added with it, while every association the request did not name is left exactly as it was.
/// The endpoint goes back to `pending-associate` when, and only when, the LAST of its target
/// networks is disassociated.
#[tokio::test]
async fn every_disassociated_subnet_leaves_its_endpoint_and_takes_its_own_route_with_it() {
    let (router, engine) = super::ec2_query::emulator();
    let vpc = create_vpc("the VPC under test", &router, VPC_CIDR).await;
    let endpoint = seed_endpoint(&engine, "the endpoint under test");
    let other_endpoint = seed_endpoint(&engine, "a second endpoint of the same account");

    let rows = subnet_rows();
    let mut associated: Vec<(&SubnetRow, String, String)> = Vec::new();
    for row in &rows {
        let subnet = create_subnet(row.case, &router, &vpc, row.cidr_block, row.zone).await;
        let association = associate(row.case, &router, &endpoint, ("SubnetId", &subnet)).await;
        associated.push((row, subnet, association));
    }
    // The other endpoint holds a target network of its own, so every assertion below is about
    // the endpoint the request named.
    let other_subnet =
        create_subnet("the other endpoint's subnet", &router, &vpc, "10.20.64.0/24", "us-east-1d")
            .await;
    let other_association = associate(
        "the other endpoint's association",
        &router,
        &other_endpoint,
        ("SubnetId", &other_subnet),
    )
    .await;

    // A route a CALLER added through the first subnet, which is not the route the association
    // added: "add-route indicates that the route was manually added using the
    // CreateClientVpnRoute action" against "associate indicates that the route was
    // automatically added when the target network was associated" (`ClientVpnRoute$Origin`),
    // and it is the automatically added one a disassociation deletes.
    let (first_row, first_subnet, _) = &associated[0];
    let manual_destination = "0.0.0.0/0";
    ok(
        first_row.case,
        &router,
        "CreateClientVpnRoute",
        &[
            param("ClientVpnEndpointId", &endpoint),
            param("DestinationCidrBlock", manual_destination),
            param("TargetVpcSubnetId", first_subnet),
        ],
    )
    .await;

    let status = described_endpoint_status("before any disassociation", &router, &endpoint).await;
    assert_eq!(
        status, "available",
        "before any disassociation: an endpoint with target networks is available, got \
         {status:?}"
    );

    for (index, (row, subnet, association)) in associated.iter().enumerate() {
        let case = row.case;
        let body = ok(
            case,
            &router,
            DISASSOCIATE,
            &[
                param("ClientVpnEndpointId", &endpoint),
                param("AssociationId", association),
            ],
        )
        .await;
        let (answered_id, answered_status) = answered(case, &body);
        assert_eq!(
            &answered_id, association,
            "case {case:?}: expected the association {association:?} answered, got \
             {answered_id:?}"
        );
        assert_eq!(
            answered_status, "disassociating",
            "case {case:?}: a fresh disassociation is answered disassociating, got \
             {answered_status:?}"
        );

        // The association is still reported while it is taken down, so a client can watch the
        // disassociation finish.
        let reported =
            described_association_status(case, &router, &endpoint, association).await;
        assert_eq!(
            reported.as_deref(),
            Some("disassociating"),
            "case {case:?}: the association is reported disassociating until the clock owes it \
             disassociated, got {reported:?}"
        );

        // Disassociating it again names an association this endpoint no longer has: the
        // network is already on its way out, so there is nothing left to disassociate.
        let (repeat_status, repeat) = call(
            &router,
            DISASSOCIATE,
            &[
                param("ClientVpnEndpointId", &endpoint),
                param("AssociationId", association),
            ],
        )
        .await;
        assert_eq!(
            repeat_status, 400,
            "case {case:?}: expected HTTP 400 from a repeated disassociation, got \
             {repeat_status} with body {repeat}"
        );
        let repeat_code = error_code(&repeat);
        let repeat_message = error_message(&repeat);
        assert_eq!(
            repeat_code, ASSOCIATION_NOT_FOUND_CODE,
            "case {case:?}: expected {ASSOCIATION_NOT_FOUND_CODE:?} from a repeated \
             disassociation, got {repeat_code:?} in {repeat}"
        );
        assert_eq!(
            repeat_message, ASSOCIATION_NOT_FOUND_MESSAGE,
            "case {case:?}: expected {ASSOCIATION_NOT_FOUND_MESSAGE:?}, got {repeat_message:?}"
        );

        // The route the association brought with it is gone; the one a caller added, and the
        // routes of the associations this request did not name, are untouched.
        let routes = described_routes(case, &router, &endpoint).await;
        let expected: Vec<(String, String, String)> = associated
            .iter()
            .skip(index + 1)
            .map(|(_, other_subnet, _)| {
                (
                    VPC_CIDR.to_string(),
                    other_subnet.clone(),
                    "associate".to_string(),
                )
            })
            .chain([(
                manual_destination.to_string(),
                first_subnet.clone(),
                "add-route".to_string(),
            )])
            .collect();
        let mut expected_sorted = expected.clone();
        expected_sorted.sort();
        assert_eq!(
            routes, expected_sorted,
            "case {case:?}: after disassociating {subnet:?} the route its association added is \
             gone and nothing else is, expected {expected_sorted:?}, got {routes:?}"
        );

        // "The Client VPN endpoint's status changes to pending-associate" when the LAST target
        // network goes, and not before.
        let is_last = index + 1 == associated.len();
        let status = described_endpoint_status(case, &router, &endpoint).await;
        let expected_status = if is_last {
            "pending-associate"
        } else {
            "available"
        };
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected the endpoint {expected_status:?} with {remaining} target \
             networks left, got {status:?}",
            remaining = associated.len() - index - 1
        );
    }

    // Every association reached `disassociated` and left the endpoint, which is what the
    // endpoint no longer reporting it means.
    for (row, _, association) in &associated {
        let left = poll_until_gone(row.case, &router, &endpoint, association).await;
        assert_eq!(
            left, None,
            "case {case:?}: a disassociated association is no longer reported for its \
             endpoint, got {left:?}",
            case = row.case
        );
    }
    let remaining = described_associations("after every disassociation", &router, &endpoint).await;
    assert!(
        remaining.is_empty(),
        "after every disassociation: the endpoint reports no target network, got {remaining:?}"
    );

    // An association gone from the store is an association this endpoint does not hold.
    let (status, body) = call(
        &router,
        DISASSOCIATE,
        &[
            param("ClientVpnEndpointId", &endpoint),
            param("AssociationId", &associated[0].2),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "a disassociated association: expected HTTP 400, got {status} with body {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code, ASSOCIATION_NOT_FOUND_CODE,
        "a disassociated association: expected the association refusal, got {code:?} in {body}"
    );

    // The other endpoint's association was never touched by any of it.
    let others = described_associations("the other endpoint", &router, &other_endpoint).await;
    assert_eq!(
        others.len(),
        1,
        "the other endpoint: its own association is untouched, got {others:?}"
    );
    assert_eq!(
        others[0].0, other_association,
        "the other endpoint: expected {other_association:?} still associated, got {others:?}"
    );
    let status = described_endpoint_status("the other endpoint", &router, &other_endpoint).await;
    assert_eq!(
        status, "available",
        "the other endpoint: an endpoint that still has a target network is available, got \
         {status:?}"
    );
}

/// The Availability Zone association of a Transit Gateway-based endpoint is disassociated the
/// same way a subnet association is, in either spelling of the zone: answered
/// `disassociating`, reported until the clock owes it `disassociated`, and gone from the
/// endpoint after that — leaving the endpoint back in `pending-associate`.
#[tokio::test]
async fn a_transit_gateway_zone_association_is_disassociated_the_same_way() {
    let (router, engine) = super::ec2_query::emulator();

    // (case, the member naming the zone, its value)
    let cases: [(&str, &str, &str); 2] = [
        ("a zone named by its name", "AvailabilityZone", "us-east-1b"),
        ("a zone named by its id", "AvailabilityZoneId", "use1-az2"),
    ];
    for (case, member, value) in cases {
        let endpoint = seed_transit_gateway_endpoint(&engine);
        let association = associate(case, &router, &endpoint, (member, value)).await;
        let body = ok(
            case,
            &router,
            DISASSOCIATE,
            &[
                param("ClientVpnEndpointId", &endpoint),
                param("AssociationId", &association),
            ],
        )
        .await;
        let (answered_id, answered_status) = answered(case, &body);
        assert_eq!(
            answered_id, association,
            "case {case:?}: expected the association {association:?} answered, got \
             {answered_id:?}"
        );
        assert_eq!(
            answered_status, "disassociating",
            "case {case:?}: a fresh disassociation is answered disassociating, got \
             {answered_status:?}"
        );
        let status = described_endpoint_status(case, &router, &endpoint).await;
        assert_eq!(
            status, "pending-associate",
            "case {case:?}: an endpoint whose last target network went waits in \
             pending-associate, got {status:?}"
        );
        let left = poll_until_gone(case, &router, &endpoint, &association).await;
        assert_eq!(
            left, None,
            "case {case:?}: a disassociated zone association leaves its endpoint, got {left:?}"
        );
    }
}

/// "All active client connections are terminated" when the LAST target network is
/// disassociated, and not while the endpoint still has one — and never the connections of
/// another endpoint.
#[tokio::test]
async fn disassociating_the_last_target_network_terminates_the_endpoints_active_connections() {
    let (router, engine) = super::ec2_query::emulator();
    let vpc = create_vpc("the VPC under test", &router, VPC_CIDR).await;
    let endpoint = seed_endpoint(&engine, "the endpoint under test");
    let other_endpoint = seed_endpoint(&engine, "a second endpoint of the same account");

    let first_subnet =
        create_subnet("the first subnet", &router, &vpc, "10.20.1.0/24", "us-east-1a").await;
    let second_subnet =
        create_subnet("the second subnet", &router, &vpc, "10.20.2.0/24", "us-east-1b").await;
    let other_subnet =
        create_subnet("the other endpoint's subnet", &router, &vpc, "10.20.3.0/24", "us-east-1c")
            .await;
    let first =
        associate("the first association", &router, &endpoint, ("SubnetId", &first_subnet)).await;
    let second = associate(
        "the second association",
        &router,
        &endpoint,
        ("SubnetId", &second_subnet),
    )
    .await;
    associate(
        "the other endpoint's association",
        &router,
        &other_endpoint,
        ("SubnetId", &other_subnet),
    )
    .await;

    let connections = [
        seed_connection(&engine, &endpoint, "10.100.0.10"),
        seed_connection(&engine, &endpoint, "10.100.0.11"),
    ];
    let other_connection = seed_connection(&engine, &other_endpoint, "10.100.0.12");

    // One of two target networks: the endpoint still has a path for a client's traffic, so no
    // connection moves.
    ok(
        "one of two target networks",
        &router,
        DISASSOCIATE,
        &[
            param("ClientVpnEndpointId", &endpoint),
            param("AssociationId", &first),
        ],
    )
    .await;
    for connection in &connections {
        let status = stored_connection_status(&engine, connection);
        assert_eq!(
            status, CLIENT_VPN_CONNECTION_STATUS_ACTIVE,
            "one of two target networks: the connection {connection} stays active while the \
             endpoint has a target network, got {status:?}"
        );
    }

    // The last one: every active connection of THAT endpoint is terminated.
    ok(
        "the last target network",
        &router,
        DISASSOCIATE,
        &[
            param("ClientVpnEndpointId", &endpoint),
            param("AssociationId", &second),
        ],
    )
    .await;
    for connection in &connections {
        let status = stored_connection_status(&engine, connection);
        assert_eq!(
            status, CLIENT_VPN_CONNECTION_STATUS_TERMINATING,
            "the last target network: the connection {connection} is terminated with the \
             endpoint's last target network, got {status:?}"
        );
    }
    let status = stored_connection_status(&engine, &other_connection);
    assert_eq!(
        status, CLIENT_VPN_CONNECTION_STATUS_ACTIVE,
        "the last target network: another endpoint's connection is untouched, got {status:?}"
    );
}

// ---------------------------------------------------------------------------
// What is refused, and writes nothing
// ---------------------------------------------------------------------------

/// One refusal row: what cannot be served, the form fields the request carries, and the HTTP
/// status, code and message EC2 answers it.
struct RefusalRow {
    case: &'static str,
    params: Vec<Param>,
    status: u16,
    code: String,
    message: String,
}

/// The sentence EC2 answers a parameter the request left out, naming the member as the model
/// declares it.
fn missing_parameter_message(member: &str) -> String {
    format!(
        "The request must include the {member} parameter. Add the required parameter and retry \
         the request."
    )
}

/// Every refused request is answered the code and sentence that says why, and writes nothing:
/// the association it named is left associated, the endpoint keeps the state it was in, and
/// the route the association added stays in the route table.
#[tokio::test]
async fn a_refused_disassociation_says_why_and_writes_nothing() {
    let (router, engine) = super::ec2_query::emulator();
    let vpc = create_vpc("the VPC under test", &router, VPC_CIDR).await;
    let endpoint = seed_endpoint(&engine, "the endpoint under test");
    let subnet =
        create_subnet("the subnet under test", &router, &vpc, "10.20.1.0/24", "us-east-1a").await;
    let association =
        associate("the association under test", &router, &endpoint, ("SubnetId", &subnet)).await;
    // The association of ANOTHER endpoint: an id that names a real association, just not one
    // of the endpoint the request names.
    let other_endpoint = seed_endpoint(&engine, "a second endpoint of the same account");
    let other_subnet =
        create_subnet("the other endpoint's subnet", &router, &vpc, "10.20.2.0/24", "us-east-1b")
            .await;
    let other_association = associate(
        "the other endpoint's association",
        &router,
        &other_endpoint,
        ("SubnetId", &other_subnet),
    )
    .await;

    let before = stored_associations(&engine);
    let absent_endpoint = "cvpn-endpoint-0123456789abcdef0";
    let unreadable_endpoint = "not-an-endpoint-at-all";
    let absent_association = "cvpn-assoc-0123456789abcdef0";
    let unreadable_association = "not an association";
    let rows = vec![
        RefusalRow {
            case: "no endpoint id at all",
            params: vec![param("AssociationId", &association)],
            status: 400,
            code: "MissingParameter".to_string(),
            message: missing_parameter_message("ClientVpnEndpointId"),
        },
        RefusalRow {
            case: "an endpoint id the request sent empty",
            params: vec![
                param("ClientVpnEndpointId", ""),
                param("AssociationId", &association),
            ],
            status: 400,
            code: "MissingParameter".to_string(),
            message: missing_parameter_message("ClientVpnEndpointId"),
        },
        RefusalRow {
            case: "no association id at all",
            params: vec![param("ClientVpnEndpointId", &endpoint)],
            status: 400,
            code: "MissingParameter".to_string(),
            message: missing_parameter_message("AssociationId"),
        },
        RefusalRow {
            case: "an association id the request sent empty",
            params: vec![
                param("ClientVpnEndpointId", &endpoint),
                param("AssociationId", ""),
            ],
            status: 400,
            code: "MissingParameter".to_string(),
            message: missing_parameter_message("AssociationId"),
        },
        RefusalRow {
            case: "an endpoint id this account holds no endpoint for",
            params: vec![
                param("ClientVpnEndpointId", absent_endpoint),
                param("AssociationId", &association),
            ],
            status: 400,
            code: "InvalidClientVpnEndpointId.NotFound".to_string(),
            message: format!("Endpoint {absent_endpoint} does not exist"),
        },
        RefusalRow {
            case: "a value that is no endpoint id at all",
            params: vec![
                param("ClientVpnEndpointId", unreadable_endpoint),
                param("AssociationId", &association),
            ],
            status: 400,
            code: "InvalidClientVpnEndpointId.NotFound".to_string(),
            message: format!("Endpoint {unreadable_endpoint} does not exist"),
        },
        RefusalRow {
            case: "an association id this endpoint holds no association for",
            params: vec![
                param("ClientVpnEndpointId", &endpoint),
                param("AssociationId", absent_association),
            ],
            status: 400,
            code: ASSOCIATION_NOT_FOUND_CODE.to_string(),
            message: ASSOCIATION_NOT_FOUND_MESSAGE.to_string(),
        },
        RefusalRow {
            case: "a value that is no association id at all",
            params: vec![
                param("ClientVpnEndpointId", &endpoint),
                param("AssociationId", unreadable_association),
            ],
            status: 400,
            code: ASSOCIATION_NOT_FOUND_CODE.to_string(),
            message: ASSOCIATION_NOT_FOUND_MESSAGE.to_string(),
        },
        // An association of ANOTHER endpoint is refused the same way an unresolvable one is:
        // it is not an association of the endpoint the request named.
        RefusalRow {
            case: "an association of another endpoint",
            params: vec![
                param("ClientVpnEndpointId", &endpoint),
                param("AssociationId", &other_association),
            ],
            status: 400,
            code: ASSOCIATION_NOT_FOUND_CODE.to_string(),
            message: ASSOCIATION_NOT_FOUND_MESSAGE.to_string(),
        },
        RefusalRow {
            case: "a dry run of a disassociation that would be served",
            params: vec![
                param("ClientVpnEndpointId", &endpoint),
                param("AssociationId", &association),
                param("DryRun", "true"),
            ],
            status: DRY_RUN_STATUS,
            code: DRY_RUN_CODE.to_string(),
            message: DRY_RUN_MESSAGE.to_string(),
        },
        RefusalRow {
            case: "a dry run naming an association the endpoint does not hold",
            params: vec![
                param("ClientVpnEndpointId", &endpoint),
                param("AssociationId", absent_association),
                param("DryRun", "true"),
            ],
            status: DRY_RUN_STATUS,
            code: DRY_RUN_CODE.to_string(),
            message: DRY_RUN_MESSAGE.to_string(),
        },
    ];
    for row in &rows {
        let case = row.case;
        let (status, body) = call(&router, DISASSOCIATE, &row.params).await;
        assert_eq!(
            status, row.status,
            "case {case:?}: expected HTTP {expected}, got {status} with body {body}",
            expected = row.status
        );
        let code = error_code(&body);
        assert_eq!(
            code, row.code,
            "case {case:?}: expected the code {expected:?}, got {code:?} in {body}",
            expected = row.code
        );
        let message = error_message(&body);
        assert_eq!(
            message, row.message,
            "case {case:?}: expected the message {expected:?}, got {message:?}",
            expected = row.message
        );

        // Nothing moved: the association is still associated, the endpoint still available,
        // and the route the association added still in the route table.
        assert_eq!(
            stored_associations(&engine),
            before,
            "case {case:?}: a refused disassociation writes nothing, so the store still holds \
             {before} associations"
        );
        let reported = described_association_status(case, &router, &endpoint, &association).await;
        assert!(
            reported
                .as_deref()
                .is_some_and(|status| status == "associating" || status == "associated"),
            "case {case:?}: the named association is still associated, got {reported:?}"
        );
        let endpoint_status = described_endpoint_status(case, &router, &endpoint).await;
        assert_eq!(
            endpoint_status, "available",
            "case {case:?}: the endpoint keeps the state it was in, got {endpoint_status:?}"
        );
        let routes = described_routes(case, &router, &endpoint).await;
        assert_eq!(
            routes,
            vec![(VPC_CIDR.to_string(), subnet.clone(), "associate".to_string())],
            "case {case:?}: the route the association added is still in the route table, got \
             {routes:?}"
        );
    }
}
