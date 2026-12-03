// SPDX-License-Identifier: CC0-1.0

//! What `CreateRoute` does with the TARGET a request names, driven over the wire the service
//! actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=CreateRoute`, answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! Two halves of one rule, over every target member the operation models
//! (`smithy_query(query="operation",operation="CreateRoute")` on this crate's model lists
//! `GatewayId`, `NatGatewayId`, `InstanceId`, `NetworkInterfaceId`, `TransitGatewayId`,
//! `LocalGatewayId`, `CarrierGatewayId`, `VpcPeeringConnectionId`, `VpcEndpointId`,
//! `EgressOnlyInternetGatewayId`, `CoreNetworkArn` and `OdbNetworkArn`):
//!
//! * **a request naming a route table of the account, one destination and exactly one target
//!   the account holds and the table's VPC can reach is ACCEPTED** — HTTP 200 with
//!   `CreateRouteResult$Return` true, "returns true if the request succeeds" — and the table
//!   then reports that route under the member the target's kind belongs in, with
//!   `Route$Origin` `CreateRoute`, "the route was manually added to the route table";
//! * **a target the account holds no resource of THAT member's kind for is refused with that
//!   kind's own error code and noun**, never a neighbouring member's: the same unknown id is
//!   an absent VPC endpoint under `VpcEndpointId` and an absent gateway under `GatewayId`,
//!   because each member resolves against the one resource kind it documents.
//!
//! The suite's last test is what decides whether there is a target to resolve at all: EXACTLY
//! ONE of those members, which EC2 states in one fixed sentence enumerating them and
//! interpolating nothing from the request — the same sentence for a request that names none and
//! for one that names several, each keeping its own error code.
//!
//! The rows differ along what the rule generalises over: which member carries the target,
//! which resource kind that member names, which destination family the route matches on
//! (IPv4, IPv6, a prefix list) and the FORM the IPv4 block is written in — "we modify the
//! specified CIDR block to its canonical form; for example, if you specify 100.68.0.18/18, we
//! modify it to 100.68.0.0/18" (`CreateRouteRequest$DestinationCidrBlock`).
//!
//! [`super::route_target_member_resolution`] drives the same resolution for targets the
//! account DOES hold in another VPC, and
//! [`super::route_target_endpoint_type_and_form`] the endpoint type and the exactly-one-target
//! rule the members share.

use std::collections::BTreeMap;

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, error_code, error_message};
use super::wire::{child, child_text, document, param, set_items, Param};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The address space of the VPC whose table every row routes for, and of the subnet the
/// resources the rows point at live in.
const VPC_CIDR: &str = "10.90.0.0/16";
const SUBNET_CIDR: &str = "10.90.1.0/24";

/// The address space of the second VPC of the account, which one row peers with and routes to.
const PEER_VPC_CIDR: &str = "10.91.0.0/16";

/// An endpoint service of the PARTNER family (`com.amazonaws.vpce.<region>.<service-id>`), the
/// family a Gateway Load Balancer endpoint — the one endpoint type a route may point at
/// (`CreateRouteRequest$VpcEndpointId`) — is created to.
const GATEWAY_LOAD_BALANCER_SERVICE: &str =
    "com.amazonaws.vpce.us-west-2.vpce-svc-0123456789abcdef0";

/// The emulator the rows drive, as [`super::ec2_query::emulator`] builds it.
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

/// One element of a response body, or a panic naming the case.
fn member(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// Everything the rows name a target from: one VPC with a subnet and a route table, and one
/// resource of each kind a route of that table may point at, built through EC2's own
/// operations — every id below is the one EC2 MINTED.
struct Estate {
    route_table_id: String,
    internet_gateway_id: String,
    nat_gateway_id: String,
    network_interface_id: String,
    vpc_peering_connection_id: String,
    vpc_endpoint_id: String,
    egress_only_internet_gateway_id: String,
    prefix_list_id: String,
}

/// Build [`Estate`].
async fn estate(router: &MultiServiceRouter) -> Estate {
    let case = "the estate the targets are named from";
    let vpc = ok(case, router, "CreateVpc", &[param("CidrBlock", VPC_CIDR)]).await;
    let vpc_id = member(case, &vpc, "vpcId");
    let subnet = ok(
        case,
        router,
        "CreateSubnet",
        &[param("VpcId", &vpc_id), param("CidrBlock", SUBNET_CIDR)],
    )
    .await;
    let subnet_id = member(case, &subnet, "subnetId");
    let table = ok(case, router, "CreateRouteTable", &[param("VpcId", &vpc_id)]).await;
    let route_table_id = member(case, &table, "routeTableId");

    // An internet gateway ATTACHED to that VPC: "the ID of an internet gateway or virtual
    // private gateway attached to your VPC" (`CreateRouteRequest$GatewayId`).
    let gateway = ok(case, router, "CreateInternetGateway", &[]).await;
    let internet_gateway_id = member(case, &gateway, "internetGatewayId");
    ok(
        case,
        router,
        "AttachInternetGateway",
        &[
            param("InternetGatewayId", &internet_gateway_id),
            param("VpcId", &vpc_id),
        ],
    )
    .await;

    // A PRIVATE NAT gateway, the one form whose create states no Elastic IP address: "you
    // cannot specify an Elastic IP address with a private NAT gateway"
    // (`CreateNatGatewayRequest$AllocationId`).
    let nat = ok(
        case,
        router,
        "CreateNatGateway",
        &[
            param("SubnetId", &subnet_id),
            param("ConnectivityType", "private"),
        ],
    )
    .await;
    let nat_gateway_id = member(case, &nat, "natGatewayId");

    let interface = ok(
        case,
        router,
        "CreateNetworkInterface",
        &[param("SubnetId", &subnet_id)],
    )
    .await;
    let network_interface_id = member(case, &interface, "networkInterfaceId");

    // A peering connection with a second VPC of the account, whose own space one row routes
    // across it.
    let peer = ok(
        case,
        router,
        "CreateVpc",
        &[param("CidrBlock", PEER_VPC_CIDR)],
    )
    .await;
    let peer_vpc_id = member(case, &peer, "vpcId");
    let peering = ok(
        case,
        router,
        "CreateVpcPeeringConnection",
        &[param("VpcId", &vpc_id), param("PeerVpcId", &peer_vpc_id)],
    )
    .await;
    let vpc_peering_connection_id = member(case, &peering, "vpcPeeringConnectionId");

    let endpoint = ok(
        case,
        router,
        "CreateVpcEndpoint",
        &[
            param("VpcId", &vpc_id),
            param("ServiceName", GATEWAY_LOAD_BALANCER_SERVICE),
            param("VpcEndpointType", "GatewayLoadBalancer"),
            param("SubnetId.1", &subnet_id),
        ],
    )
    .await;
    let vpc_endpoint_id = member(case, &endpoint, "vpcEndpointId");

    let egress_only = ok(
        case,
        router,
        "CreateEgressOnlyInternetGateway",
        &[param("VpcId", &vpc_id)],
    )
    .await;
    let egress_only_internet_gateway_id =
        member(case, &egress_only, "egressOnlyInternetGatewayId");

    // The prefix list one row matches its destination on: "the ID of a prefix list used for
    // the destination match" (`CreateRouteRequest$DestinationPrefixListId`).
    let list = ok(
        case,
        router,
        "CreateManagedPrefixList",
        &[
            param("PrefixListName", "the-destination-list"),
            param("MaxEntries", "5"),
            param("AddressFamily", "IPv4"),
            param("Entry.1.Cidr", "192.0.2.0/24"),
        ],
    )
    .await;
    let prefix_list_id = member(case, &list, "prefixListId");

    Estate {
        route_table_id,
        internet_gateway_id,
        nat_gateway_id,
        network_interface_id,
        vpc_peering_connection_id,
        vpc_endpoint_id,
        egress_only_internet_gateway_id,
        prefix_list_id,
    }
}

/// Every route the table `route_table_id` is reported with, keyed by the destination it
/// matches on, each as the scalar members its `<item>` carries.
///
/// Read through the XML tree out of the TABLE'S OWN `<routeSet>`, so an `<item>` of the
/// table's association or tag sets can never be read as a route.
async fn reported_routes(
    case: &str,
    router: &MultiServiceRouter,
    route_table_id: &str,
) -> BTreeMap<String, BTreeMap<String, String>> {
    let body = ok(
        case,
        router,
        "DescribeRouteTables",
        &[param("RouteTableId.1", route_table_id)],
    )
    .await;
    let parsed = document(case, &body);
    let table = parsed
        .descendants()
        .find(|node| {
            node.is_element()
                && child_text(*node, "routeTableId").as_deref() == Some(route_table_id)
                && child(*node, "routeSet").is_some()
        })
        .unwrap_or_else(|| panic!("case {case:?}: {route_table_id} is not in the report {body}"));
    set_items(table, "routeSet")
        .into_iter()
        .filter_map(|route| {
            let members: BTreeMap<String, String> = route
                .children()
                .filter(roxmltree::Node::is_element)
                .map(|field| {
                    (
                        field.tag_name().name().to_string(),
                        field.text().unwrap_or_default().to_string(),
                    )
                })
                .collect();
            let destination = members
                .get("destinationCidrBlock")
                .or_else(|| members.get("destinationIpv6CidrBlock"))
                .or_else(|| members.get("destinationPrefixListId"))?
                .clone();
            Some((destination, members))
        })
        .collect()
}

/// RULE, first half: a `CreateRoute` naming a table of the account, one destination and exactly
/// one target the account holds and the table's VPC can reach is accepted, and the table then
/// reports the route under the member the target's kind belongs in.
#[tokio::test]
async fn a_reachable_target_is_accepted_and_reported_under_its_own_member() {
    let router = emulator();
    let estate = estate(&router).await;

    // (the row, the target member, the target, the destination member, the destination as the
    //  request writes it, the destination as the table reports it, the reported target member)
    let rows: Vec<(&str, &str, &str, &str, &str, &str, &str)> = vec![
        (
            "an attached internet gateway, for every IPv4 address",
            "GatewayId",
            &estate.internet_gateway_id,
            "DestinationCidrBlock",
            "0.0.0.0/0",
            "0.0.0.0/0",
            "gatewayId",
        ),
        (
            "an attached internet gateway, for a block written off its canonical form",
            "GatewayId",
            &estate.internet_gateway_id,
            "DestinationCidrBlock",
            "100.68.0.18/18",
            "100.68.0.0/18",
            "gatewayId",
        ),
        (
            "a NAT gateway of the VPC's subnet",
            "NatGatewayId",
            &estate.nat_gateway_id,
            "DestinationCidrBlock",
            "198.51.100.0/24",
            "198.51.100.0/24",
            "natGatewayId",
        ),
        (
            "an elastic network interface of the VPC's subnet",
            "NetworkInterfaceId",
            &estate.network_interface_id,
            "DestinationCidrBlock",
            "192.0.2.0/24",
            "192.0.2.0/24",
            "networkInterfaceId",
        ),
        (
            "a peering connection, for the peer VPC's own space",
            "VpcPeeringConnectionId",
            &estate.vpc_peering_connection_id,
            "DestinationCidrBlock",
            PEER_VPC_CIDR,
            PEER_VPC_CIDR,
            "vpcPeeringConnectionId",
        ),
        (
            "a Gateway Load Balancer endpoint of the same VPC",
            "VpcEndpointId",
            &estate.vpc_endpoint_id,
            "DestinationCidrBlock",
            "203.0.113.0/24",
            "203.0.113.0/24",
            // An endpoint target is reported in `Route$GatewayId`, the modelled `Route`
            // carrying no member of its own for a VPC endpoint.
            "gatewayId",
        ),
        (
            "an egress-only internet gateway, for an IPv6 block",
            "EgressOnlyInternetGatewayId",
            &estate.egress_only_internet_gateway_id,
            "DestinationIpv6CidrBlock",
            "2001:db8::/32",
            "2001:db8::/32",
            "egressOnlyInternetGatewayId",
        ),
        (
            "an attached internet gateway, for a prefix list destination",
            "GatewayId",
            &estate.internet_gateway_id,
            "DestinationPrefixListId",
            &estate.prefix_list_id,
            &estate.prefix_list_id,
            "gatewayId",
        ),
    ];

    for (row, target_member, target, destination_member, requested, reported, reported_member) in
        rows
    {
        let created = ok(
            row,
            &router,
            "CreateRoute",
            &[
                param("RouteTableId", &estate.route_table_id),
                param(destination_member, requested),
                param(target_member, target),
            ],
        )
        .await;
        assert_eq!(
            element(&created, "return").as_deref(),
            Some("true"),
            "case {row:?}: expected return=true for a {target_member} target, got {created}"
        );

        let routes = reported_routes(row, &router, &estate.route_table_id).await;
        let route = routes.get(reported).unwrap_or_else(|| {
            panic!("case {row:?}: the table reports no route for {reported}, only {routes:?}")
        });
        assert_eq!(
            route.get(reported_member).map(String::as_str),
            Some(target),
            "case {row:?}: expected <{reported_member}> to name {target}, got {route:?}"
        );
        assert_eq!(
            route.get("origin").map(String::as_str),
            Some(ec2::state::ROUTE_ORIGIN_CREATE_ROUTE),
            "case {row:?}: expected the route a caller added to carry that origin, got {route:?}"
        );
    }
}

/// RULE, second half: a target the account holds no resource of that member's kind for is
/// refused with that kind's own code and noun, and nothing is stored.
///
/// The last two rows carry ONE id nothing minted under two members: under `VpcEndpointId` it is
/// an absent VPC endpoint, under `GatewayId` an absent gateway, because each member resolves
/// against the one resource kind it documents.
#[tokio::test]
async fn an_absent_target_is_refused_with_the_code_and_noun_of_its_own_member() {
    let router = emulator();
    let estate = estate(&router).await;
    let routes_before = reported_routes(
        "the table before the refusals",
        &router,
        &estate.route_table_id,
    )
    .await;

    // Source: the member of `Route` each target kind is reported in, against the error code
    // this service answers an id of that kind it holds nothing for with
    // (`ec2::state`'s `INVALID_*_NOT_FOUND` constants, named here rather than copied). Every
    // id is of the kind's own published form and of no resource of the account.
    //
    // (the row, the target member, the absent id, the destination member, the destination,
    //  the code, the message)
    let unminted_endpoint = "vpce-00112233445566778";
    let rows: Vec<(&str, &str, &str, &str, &str, &str, String)> = vec![
        (
            "an internet gateway id nothing minted",
            "GatewayId",
            "igw-00112233445566778",
            "DestinationCidrBlock",
            "0.0.0.0/0",
            ec2::state::INVALID_GATEWAY_ID_NOT_FOUND,
            "The gateway ID 'igw-00112233445566778' does not exist".to_string(),
        ),
        (
            "a virtual private gateway id nothing minted",
            "GatewayId",
            "vgw-00112233445566778",
            "DestinationCidrBlock",
            "192.0.2.0/24",
            ec2::state::INVALID_GATEWAY_ID_NOT_FOUND,
            "The gateway ID 'vgw-00112233445566778' does not exist".to_string(),
        ),
        (
            "a NAT gateway id nothing minted",
            "NatGatewayId",
            "nat-00112233445566778",
            "DestinationCidrBlock",
            "198.51.100.0/24",
            ec2::state::INVALID_NAT_GATEWAY_ID_NOT_FOUND,
            "The natGateway ID 'nat-00112233445566778' does not exist".to_string(),
        ),
        (
            "an instance id nothing minted",
            "InstanceId",
            "i-00112233445566778",
            "DestinationCidrBlock",
            "203.0.113.0/24",
            "InvalidInstanceID.NotFound",
            "The instance ID 'i-00112233445566778' does not exist".to_string(),
        ),
        (
            "a network interface id nothing minted",
            "NetworkInterfaceId",
            "eni-00112233445566778",
            "DestinationCidrBlock",
            "100.64.0.0/24",
            ec2::state::INVALID_NETWORK_INTERFACE_ID_NOT_FOUND,
            "The networkInterface ID 'eni-00112233445566778' does not exist".to_string(),
        ),
        (
            "a transit gateway id nothing minted",
            "TransitGatewayId",
            "tgw-00112233445566778",
            "DestinationCidrBlock",
            "100.64.1.0/24",
            ec2::state::INVALID_TRANSIT_GATEWAY_ID_NOT_FOUND,
            "The transitGateway ID 'tgw-00112233445566778' does not exist.".to_string(),
        ),
        (
            "a local gateway id nothing minted",
            "LocalGatewayId",
            "lgw-00112233445566778",
            "DestinationCidrBlock",
            "100.64.2.0/24",
            ec2::state::INVALID_LOCAL_GATEWAY_ID_NOT_FOUND,
            "The local-gateway ID 'lgw-00112233445566778' does not exist".to_string(),
        ),
        (
            "a carrier gateway id nothing minted",
            "CarrierGatewayId",
            "cagw-00112233445566778",
            "DestinationCidrBlock",
            "100.64.3.0/24",
            ec2::state::INVALID_CARRIER_GATEWAY_ID_NOT_FOUND,
            "The CarrierGateway ID 'cagw-00112233445566778' does not exist".to_string(),
        ),
        (
            "a peering connection id nothing minted",
            "VpcPeeringConnectionId",
            "pcx-00112233445566778",
            "DestinationCidrBlock",
            "100.64.4.0/24",
            ec2::state::INVALID_VPC_PEERING_CONNECTION_ID_NOT_FOUND,
            "The vpcPeeringConnection ID 'pcx-00112233445566778' does not exist".to_string(),
        ),
        (
            "an egress-only internet gateway id nothing minted, over IPv6",
            "EgressOnlyInternetGatewayId",
            "eigw-00112233445566778",
            "DestinationIpv6CidrBlock",
            "2001:db8::/32",
            ec2::state::INVALID_GATEWAY_ID_NOT_FOUND,
            "The eigw ID 'eigw-00112233445566778' does not exist".to_string(),
        ),
        (
            "a VPC endpoint id nothing minted, under the endpoint's own member",
            "VpcEndpointId",
            unminted_endpoint,
            "DestinationCidrBlock",
            "100.64.5.0/24",
            ec2::state::INVALID_VPC_ENDPOINT_ID_NOT_FOUND,
            format!("The vpcEndpoint ID '{unminted_endpoint}' does not exist"),
        ),
        (
            "the very same id under the gateway member, which names no endpoint",
            "GatewayId",
            unminted_endpoint,
            "DestinationCidrBlock",
            "100.64.6.0/24",
            ec2::state::INVALID_GATEWAY_ID_NOT_FOUND,
            format!("The gateway ID '{unminted_endpoint}' does not exist"),
        ),
    ];

    for (row, target_member, target, destination_member, destination, code, message) in rows {
        let (status, body) = call(
            &router,
            "CreateRoute",
            &[
                param("RouteTableId", &estate.route_table_id),
                param(destination_member, destination),
                param(target_member, target),
            ],
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, code),
            "case {row:?}: expected 400 {code} for a {target_member} naming {target}, got \
             {status} with body {body}"
        );
        assert_eq!(
            error_message(&body),
            message,
            "case {row:?}: expected the refusal to name the resource kind {target_member} \
             resolves, got {actual:?}",
            actual = error_message(&body)
        );
    }

    // A refused create stores nothing: the table holds exactly the routes it held before the
    // rows ran — here the local route its own create came with.
    let routes_after = reported_routes(
        "the table after the refusals",
        &router,
        &estate.route_table_id,
    )
    .await;
    assert_eq!(
        routes_after.keys().collect::<Vec<_>>(),
        routes_before.keys().collect::<Vec<_>>(),
        "case {case:?}: a refused CreateRoute must leave the table's routes alone, got \
         {routes_after:?}",
        case = "the table after the refusals"
    );
}

/// The rule the target members share, which decides WHETHER there is a target to resolve at
/// all: "you must also specify exactly one of the resources from the parameter list"
/// (`CreateRoute`), so naming none and naming several break one rule, which EC2 states in ONE
/// fixed sentence enumerating the members — nothing in it comes from the request, so a pair of
/// members no caller sent is enumerated beside the ones that were. Each refusal keeps its own
/// code: a request that names none is missing a parameter, one that names several carries a
/// combination.
///
/// The rows pair members across the target KINDS — gateways, a NAT gateway, an instance, an
/// interface, an endpoint — and span both destination families, so no row's own members can be
/// what the sentence is built from.
#[tokio::test]
async fn naming_none_or_several_targets_answers_one_fixed_sentence() {
    let router = emulator();
    let estate = estate(&router).await;

    // The sentence EC2 answers, which enumerates the target members and interpolates nothing.
    let expected = "The request must contain exactly one of gatewayId, localGatewayId, \
                    carrierGatewayId, natGatewayId, networkInterfaceId, vpcPeeringConnectionId, \
                    egressOnlyInternetGatewayId, transitGatewayId, vpcEndpointId, \
                    coreNetworkArn or instanceId";

    // (the row, the destination member, the destination, the target members, the code)
    let rows: Vec<(&str, &str, &str, Vec<Param>, &str)> = vec![
        (
            "no target at all, over IPv4",
            "DestinationCidrBlock",
            "0.0.0.0/0",
            Vec::new(),
            "MissingParameter",
        ),
        (
            "no target at all, over IPv6",
            "DestinationIpv6CidrBlock",
            "2001:db8::/32",
            Vec::new(),
            "MissingParameter",
        ),
        (
            "no target at all, for a prefix list destination",
            "DestinationPrefixListId",
            &estate.prefix_list_id,
            Vec::new(),
            "MissingParameter",
        ),
        (
            "a gateway and a NAT gateway, both of which the account holds",
            "DestinationCidrBlock",
            "192.0.2.0/24",
            vec![
                param("GatewayId", &estate.internet_gateway_id),
                param("NatGatewayId", &estate.nat_gateway_id),
            ],
            "InvalidParameterCombination",
        ),
        (
            "an interface and an instance, neither of which the account holds",
            "DestinationCidrBlock",
            "198.51.100.0/24",
            vec![
                param("NetworkInterfaceId", "eni-00112233445566778"),
                param("InstanceId", "i-00112233445566778"),
            ],
            "InvalidParameterCombination",
        ),
        (
            "an endpoint and an egress-only gateway, over IPv6",
            "DestinationIpv6CidrBlock",
            "2001:db8:1::/48",
            vec![
                param("VpcEndpointId", &estate.vpc_endpoint_id),
                param(
                    "EgressOnlyInternetGatewayId",
                    &estate.egress_only_internet_gateway_id,
                ),
            ],
            "InvalidParameterCombination",
        ),
    ];

    for (row, destination_member, destination, targets, code) in rows {
        let mut params = vec![
            param("RouteTableId", &estate.route_table_id),
            param(destination_member, destination),
        ];
        params.extend(targets);
        let (status, body) = call(&router, "CreateRoute", &params).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, code),
            "case {row:?}: expected 400 {code}, got {status} with body {body}"
        );
        assert_eq!(
            error_message(&body),
            expected,
            "case {row:?}: expected the one fixed enumeration of the target members, got \
             {actual:?}",
            actual = error_message(&body)
        );
    }
}
