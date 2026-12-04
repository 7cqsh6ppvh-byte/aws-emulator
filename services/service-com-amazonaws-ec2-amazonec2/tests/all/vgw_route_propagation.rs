// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `EnableVgwRoutePropagation` and `DisableVgwRoutePropagation`, driven
//! over the wire the service actually speaks — `ec2Query`, through the crate's shared
//! [`super::ec2_query`] harness.
//!
//! The rules under test:
//!
//! 1. A (VIRTUAL PRIVATE GATEWAY, ROUTE TABLE) PAIR PROPAGATES EXACTLY WHILE AN ENABLE HAS
//!    BEEN ASKED FOR IT AND NO DISABLE HAS TAKEN IT BACK, and the record of that propagation
//!    is the table's own `PropagatingVgws` — "any virtual private gateway (VGW) propagating
//!    routes" (`RouteTable$PropagatingVgws`) — so `DescribeRouteTables` reports the gateway the
//!    enable named, for that table and no other. Propagation is one flag per pair, so a repeat
//!    enable leaves the single entry it already has and a disable of a pair that does not
//!    propagate changes nothing.
//! 2. PROPAGATION RUNS OVER THE ATTACHMENT: "the virtual private gateway must be attached to
//!    the same VPC that the routing tables are associated with"
//!    (`EnableVgwRoutePropagationRequest$GatewayId`), so a pair whose gateway does not attach
//!    the network the named table routes for is refused 400 `Gateway.NotAttached` with
//!    `resource <gateway-id> is not attached to network <vpc-id>` and nothing is written — and
//!    an attachment that is taken down leaves no propagation behind.
//! 3. AN ID NEITHER WRITE CAN RESOLVE IS REFUSED WITH THE EC2 CODE FOR WHAT IS WRONG, and a
//!    `DryRun` of a request that WOULD have succeeded answers 412 `DryRunOperation` without
//!    touching the table: a parameter the request did not carry is `MissingParameter`, a value
//!    that is no gateway id is `InvalidVpnGatewayID.Malformed`, a well-formed gateway id of no
//!    gateway is `InvalidVpnGatewayID.NotFound`, and a route table id of no table is
//!    `InvalidRouteTableID.NotFound`.
//!
//! Each table row is a distinct input along what the rules generalise over — which VPC of the
//! population and which of its tables is named (a table a create made, a SECOND such table of
//! the same VPC and gateway, and the MAIN table a VPC comes with), the size of that VPC's
//! block, how many times the write is repeated, and which end of the pair cannot be resolved —
//! so no row is the specification. The expected codes and sentences are written out here,
//! independently of the service.

use ec2::state::{
    DRY_RUN_OPERATION, DRY_RUN_OPERATION_STATUS, GATEWAY_NOT_ATTACHED,
    INVALID_ROUTE_TABLE_ID_NOT_FOUND, INVALID_VPN_GATEWAY_ID_MALFORMED,
    INVALID_VPN_GATEWAY_ID_NOT_FOUND, MISSING_PARAMETER,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message, filters, indexed};
use super::wire::{child_text, document, param, set_items, Param};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The HTTP status EC2 answers a refusal about the request with.
const REFUSAL_STATUS: u16 = 400;

/// The `GatewayType` a virtual private gateway is created as — the one member of that enum
/// (`smithy_query(query="shape",shape="GatewayType")`).
const GATEWAY_TYPE: &str = "ipsec.1";

/// A well-formed virtual private gateway id the account holds no gateway for: the mint counts
/// from one, so the all-zero id is never issued.
const UNISSUED_GATEWAY_ID: &str = "vgw-00000000000000000";

/// A well-formed route table id the account holds no table for, for the same reason.
const UNISSUED_ROUTE_TABLE_ID: &str = "rtb-00000000000000000";

/// A value that is no resource id at all: the suffix is neither of the two digit counts an EC2
/// id carries, so it cannot be looked up.
const UNREADABLE_GATEWAY_ID: &str = "vgw-not-an-id";

/// The two writes of one propagation, each exercised by every refusal row: the rule they share
/// is resolved once, so neither may answer a pair differently.
const WRITES: [&str; 2] = [
    "EnableVgwRoutePropagation",
    "DisableVgwRoutePropagation",
];

/// One call of `action` that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One VPC created over the wire, by id.
async fn create_vpc(case: &str, router: &MultiServiceRouter, cidr_block: &str) -> String {
    let body = ok(case, router, "CreateVpc", &[param("CidrBlock", cidr_block)]).await;
    element(&body, "vpcId").unwrap_or_else(|| panic!("case {case:?}: no vpcId in {body}"))
}

/// One route table created in `vpc_id`, by id.
async fn create_route_table(case: &str, router: &MultiServiceRouter, vpc_id: &str) -> String {
    let body = ok(
        case,
        router,
        "CreateRouteTable",
        &[param("VpcId", vpc_id)],
    )
    .await;
    element(&body, "routeTableId")
        .unwrap_or_else(|| panic!("case {case:?}: no routeTableId in {body}"))
}

/// One virtual private gateway created over the wire, by id.
async fn create_vpn_gateway(case: &str, router: &MultiServiceRouter) -> String {
    let body = ok(case, router, "CreateVpnGateway", &[param("Type", GATEWAY_TYPE)]).await;
    element(&body, "vpnGatewayId")
        .unwrap_or_else(|| panic!("case {case:?}: no vpnGatewayId in {body}"))
}

/// The `VpnGatewayId`/`VpcId` pair an attach and a detach are called with.
fn attachment_pair(vpn_gateway_id: &str, vpc_id: &str) -> Vec<Param> {
    vec![
        param("VpnGatewayId", vpn_gateway_id),
        param("VpcId", vpc_id),
    ]
}

/// Attach `vpn_gateway_id` to `vpc_id`, which every propagating pair of the fixture needs.
async fn attach(case: &str, router: &MultiServiceRouter, vpn_gateway_id: &str, vpc_id: &str) {
    ok(
        case,
        router,
        "AttachVpnGateway",
        &attachment_pair(vpn_gateway_id, vpc_id),
    )
    .await;
}

/// The MAIN route table the VPC `vpc_id` came with, by id: the one table of that VPC reporting
/// an association with `main` set — "indicates whether this is the main route table"
/// (`RouteTableAssociation$Main`).
async fn main_route_table(case: &str, router: &MultiServiceRouter, vpc_id: &str) -> String {
    let body = ok(
        case,
        router,
        "DescribeRouteTables",
        &filters(&[("vpc-id", &[vpc_id])]),
    )
    .await;
    let parsed = document(case, &body);
    set_items(parsed.root_element(), "routeTableSet")
        .into_iter()
        .find(|table| {
            set_items(*table, "associationSet")
                .into_iter()
                .any(|association| child_text(association, "main").as_deref() == Some("true"))
        })
        .and_then(|table| child_text(table, "routeTableId"))
        .unwrap_or_else(|| panic!("case {case:?}: no main route table of {vpc_id} in {body}"))
}

/// The gateways `DescribeRouteTables` reports as propagating routes to `route_table_id`, in the
/// order the table reports them.
async fn propagating_gateways(
    case: &str,
    router: &MultiServiceRouter,
    route_table_id: &str,
) -> Vec<String> {
    let body = ok(
        case,
        router,
        "DescribeRouteTables",
        &indexed("RouteTableId", &[route_table_id]),
    )
    .await;
    let parsed = document(case, &body);
    let table = set_items(parsed.root_element(), "routeTableSet")
        .into_iter()
        .find(|table| child_text(*table, "routeTableId").as_deref() == Some(route_table_id))
        .unwrap_or_else(|| panic!("case {case:?}: {route_table_id} is not reported in {body}"));
    set_items(table, "propagatingVgwSet")
        .into_iter()
        .map(|item| child_text(item, "gatewayId").unwrap_or_default())
        .collect()
}

/// One `EnableVgwRoutePropagation` or `DisableVgwRoutePropagation` call for the pair, with
/// `extra` form fields beside it.
async fn write(
    router: &MultiServiceRouter,
    action: &str,
    gateway_id: &str,
    route_table_id: &str,
    extra: &[Param],
) -> (u16, String) {
    let mut params = vec![
        param("GatewayId", gateway_id),
        param("RouteTableId", route_table_id),
    ];
    params.extend_from_slice(extra);
    call(router, REGION, action, &params).await
}

/// One row of the propagation table: a pair of the fixture, and the VPC it is attached over.
struct Pair {
    name: &'static str,
    gateway_id: String,
    route_table_id: String,
}

/// The fixture every propagation row is drawn from: three VPCs of different block sizes, each
/// with a virtual private gateway of its own attached, and the tables the rows name.
async fn propagating_pairs(case: &str, router: &MultiServiceRouter) -> Vec<Pair> {
    let mut pairs = Vec::new();
    // A /16 VPC, whose gateway propagates to TWO tables a create made: one gateway may
    // propagate to more than one table of its network.
    let wide_vpc = create_vpc(case, router, "10.80.0.0/16").await;
    let wide_gateway = create_vpn_gateway(case, router).await;
    attach(case, router, &wide_gateway, &wide_vpc).await;
    pairs.push(Pair {
        name: "a created table of a /16 VPC",
        gateway_id: wide_gateway.clone(),
        route_table_id: create_route_table(case, router, &wide_vpc).await,
    });
    pairs.push(Pair {
        name: "a SECOND created table of that same VPC and gateway",
        gateway_id: wide_gateway,
        route_table_id: create_route_table(case, router, &wide_vpc).await,
    });
    // A /24 VPC, named by the MAIN table it came with rather than by one a create made.
    let narrow_vpc = create_vpc(case, router, "192.168.40.0/24").await;
    let narrow_gateway = create_vpn_gateway(case, router).await;
    attach(case, router, &narrow_gateway, &narrow_vpc).await;
    pairs.push(Pair {
        name: "the MAIN table a /24 VPC came with",
        gateway_id: narrow_gateway,
        route_table_id: main_route_table(case, router, &narrow_vpc).await,
    });
    // A /20 VPC outside the blocks above, named by a created table.
    let third_vpc = create_vpc(case, router, "10.82.0.0/20").await;
    let third_gateway = create_vpn_gateway(case, router).await;
    attach(case, router, &third_gateway, &third_vpc).await;
    pairs.push(Pair {
        name: "a created table of a /20 VPC",
        gateway_id: third_gateway,
        route_table_id: create_route_table(case, router, &third_vpc).await,
    });
    pairs
}

/// What every table of `pairs` reports, given that the first `enabled` rows propagate: the
/// gateway for those, nothing for the rest.
fn expected(pairs: &[Pair], enabled: usize) -> Vec<Vec<String>> {
    pairs
        .iter()
        .enumerate()
        .map(|(index, pair)| {
            if index < enabled {
                vec![pair.gateway_id.clone()]
            } else {
                Vec::new()
            }
        })
        .collect()
}

/// Every table of `pairs` reports exactly `wanted`, which is what makes a write's effect
/// observable for the pair it named AND for every pair it did not.
async fn assert_reported(
    case: &str,
    router: &MultiServiceRouter,
    pairs: &[Pair],
    wanted: &[Vec<String>],
) {
    for (pair, expected) in pairs.iter().zip(wanted) {
        let reported = propagating_gateways(case, router, &pair.route_table_id).await;
        assert_eq!(
            &reported,
            expected,
            "case {case:?}: expected {table} ({row}) to report the propagating gateways \
             {expected:?}, got {reported:?}",
            table = pair.route_table_id,
            row = pair.name,
        );
    }
}

/// RULE 1: each enable makes exactly its own pair propagate, a repeat of it changes nothing,
/// and each disable takes exactly that pair back — read through `DescribeRouteTables` after
/// every write, over a population of four (gateway, table) pairs.
#[tokio::test]
async fn a_vgw_propagation_round_trips_through_describe_route_tables() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "the propagation round trip";
    let pairs = propagating_pairs(case, &router).await;

    // A table nothing has enabled propagates nothing: the baseline every row moves from.
    assert_reported(case, &router, &pairs, &expected(&pairs, 0)).await;

    for (index, pair) in pairs.iter().enumerate() {
        let row = pair.name;
        let (status, body) = write(
            &router,
            "EnableVgwRoutePropagation",
            &pair.gateway_id,
            &pair.route_table_id,
            &[],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {row:?}: expected HTTP 200 enabling propagation, got {status} with body {body}"
        );
        assert_reported(row, &router, &pairs, &expected(&pairs, index + 1)).await;
    }

    // One flag per pair: a repeat enable asks for the state the pair is already in, so no
    // second entry appears for it and no other table moves. Twice over.
    for attempt in 0..2 {
        for pair in &pairs {
            let row = format!("{name}, repeat {attempt}", name = pair.name);
            let (status, body) = write(
                &router,
                "EnableVgwRoutePropagation",
                &pair.gateway_id,
                &pair.route_table_id,
                &[],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {row:?}: expected a repeat enable to be served, got {status} with body \
                 {body}"
            );
            assert_reported(&row, &router, &pairs, &expected(&pairs, pairs.len())).await;
        }
    }

    // The disable takes back exactly the pair it names, leaving every other pair propagating.
    for index in (0..pairs.len()).rev() {
        let pair = &pairs[index];
        let row = pair.name;
        let (status, body) = write(
            &router,
            "DisableVgwRoutePropagation",
            &pair.gateway_id,
            &pair.route_table_id,
            &[],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {row:?}: expected HTTP 200 disabling propagation, got {status} with body {body}"
        );
        assert_reported(row, &router, &pairs, &expected(&pairs, index)).await;
    }

    // A disable of a pair that does not propagate asks for the state it is already in.
    for pair in &pairs {
        let row = pair.name;
        let (status, body) = write(
            &router,
            "DisableVgwRoutePropagation",
            &pair.gateway_id,
            &pair.route_table_id,
            &[],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {row:?}: expected a repeat disable to be served, got {status} with body {body}"
        );
    }
    assert_reported(case, &router, &pairs, &expected(&pairs, 0)).await;
}

/// RULE 2: a pair whose gateway does not attach the network the named table routes for is
/// refused, whichever way the attachment is missing, and nothing is written.
#[tokio::test]
async fn a_gateway_that_does_not_attach_the_tables_network_is_refused() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "a pair that is not attached";

    let attached_vpc = create_vpc(case, &router, "10.84.0.0/16").await;
    let other_vpc = create_vpc(case, &router, "10.85.0.0/24").await;
    let attached_table = create_route_table(case, &router, &attached_vpc).await;
    let other_table = create_route_table(case, &router, &other_vpc).await;
    let holder = create_vpn_gateway(case, &router).await;
    let bystander = create_vpn_gateway(case, &router).await;
    attach(case, &router, &holder, &attached_vpc).await;

    // `(case, the gateway, the table, the network the table routes for)`: each row names a pair
    // that is attached over no network, for a different reason.
    let rows: [(&str, &str, &str, &str); 3] = [
        (
            "a gateway attached to ANOTHER VPC of the account",
            holder.as_str(),
            other_table.as_str(),
            other_vpc.as_str(),
        ),
        (
            "a gateway that attaches nothing, named with the attached VPC's table",
            bystander.as_str(),
            attached_table.as_str(),
            attached_vpc.as_str(),
        ),
        (
            "a gateway that attaches nothing, named with another VPC's table",
            bystander.as_str(),
            other_table.as_str(),
            other_vpc.as_str(),
        ),
    ];

    for action in WRITES {
        for (row, gateway, table, vpc) in rows {
            let row = format!("{row} ({action})");
            let (status, body) = write(&router, action, gateway, table, &[]).await;
            assert_eq!(
                status, REFUSAL_STATUS,
                "case {row:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, GATEWAY_NOT_ATTACHED,
                "case {row:?}: expected the code {GATEWAY_NOT_ATTACHED:?}, got {code:?} in {body}"
            );
            let wanted = format!("resource {gateway} is not attached to network {vpc}");
            let message = error_message(&body);
            assert_eq!(
                message, wanted,
                "case {row:?}: expected the message {wanted:?}, got {message:?}"
            );
            let reported = propagating_gateways(&row, &router, table).await;
            assert!(
                reported.is_empty(),
                "case {row:?}: expected the refusal to write nothing, got {reported:?}"
            );
        }
    }

    // RULE 2: a propagation does not outlive the attachment it runs over. The pair that IS
    // attached propagates, the detach takes that attachment down, and the table then reports
    // no propagating gateway and the enable is refused like any unattached pair.
    let (status, body) = write(
        &router,
        "EnableVgwRoutePropagation",
        &holder,
        &attached_table,
        &[],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture's propagation must be enabled, got {status} with body {body}"
    );
    let reported = propagating_gateways(case, &router, &attached_table).await;
    assert_eq!(
        reported,
        vec![holder.clone()],
        "case {case:?}: expected the attached pair to propagate, got {reported:?}"
    );
    ok(
        case,
        &router,
        "DetachVpnGateway",
        &attachment_pair(&holder, &attached_vpc),
    )
    .await;
    let reported = propagating_gateways(case, &router, &attached_table).await;
    assert!(
        reported.is_empty(),
        "case {case:?}: expected the detach to leave no propagation behind, got {reported:?}"
    );
    let (status, body) = write(
        &router,
        "EnableVgwRoutePropagation",
        &holder,
        &attached_table,
        &[],
    )
    .await;
    assert_eq!(
        status, REFUSAL_STATUS,
        "case {case:?}: expected a detached pair to be refused, got {status} with body {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code, GATEWAY_NOT_ATTACHED,
        "case {case:?}: expected the code {GATEWAY_NOT_ATTACHED:?}, got {code:?} in {body}"
    );
}

/// RULE 3: an id neither write can resolve is refused with the code for what is wrong, the same
/// way for both writes, and nothing is written.
#[tokio::test]
async fn an_unresolvable_end_of_the_pair_is_refused() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "an unresolvable pair";

    let vpc = create_vpc(case, &router, "10.86.0.0/16").await;
    let route_table = create_route_table(case, &router, &vpc).await;
    let gateway = create_vpn_gateway(case, &router).await;
    attach(case, &router, &gateway, &vpc).await;

    // `(case, the gateway, the table, the expected code, the expected message)`.
    let rows: [(&str, &str, &str, &str, String); 5] = [
        (
            "no gatewayId at all",
            "",
            route_table.as_str(),
            MISSING_PARAMETER,
            "The request must contain the parameter gatewayId".to_string(),
        ),
        (
            "no routeTableId at all",
            gateway.as_str(),
            "",
            MISSING_PARAMETER,
            "The request must contain the parameter routeTableId".to_string(),
        ),
        (
            "a value that is no gateway id",
            UNREADABLE_GATEWAY_ID,
            route_table.as_str(),
            INVALID_VPN_GATEWAY_ID_MALFORMED,
            format!("Invalid id: \"{UNREADABLE_GATEWAY_ID}\""),
        ),
        (
            "a well-formed gateway id of no gateway",
            UNISSUED_GATEWAY_ID,
            route_table.as_str(),
            INVALID_VPN_GATEWAY_ID_NOT_FOUND,
            format!("The vpnGateway ID '{UNISSUED_GATEWAY_ID}' does not exist"),
        ),
        (
            "a route table id of no table",
            gateway.as_str(),
            UNISSUED_ROUTE_TABLE_ID,
            INVALID_ROUTE_TABLE_ID_NOT_FOUND,
            format!("The routeTable ID '{UNISSUED_ROUTE_TABLE_ID}' does not exist"),
        ),
    ];

    for action in WRITES {
        for (row, gateway_id, route_table_id, wanted_code, wanted_message) in &rows {
            let row = format!("{row} ({action})");
            let (status, body) = write(&router, action, gateway_id, route_table_id, &[]).await;
            assert_eq!(
                status, REFUSAL_STATUS,
                "case {row:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                &code, wanted_code,
                "case {row:?}: expected the code {wanted_code:?}, got {code:?} in {body}"
            );
            let message = error_message(&body);
            assert_eq!(
                &message, wanted_message,
                "case {row:?}: expected the message {wanted_message:?}, got {message:?}"
            );
        }
    }

    // RULE 3: a DryRun of a request that would have succeeded is answered as the probe it is,
    // and the table is left exactly as it stood — asked of the enable, and then of the disable
    // on a pair that DOES propagate, so neither write is probed in a state that would have
    // refused anyway.
    let probes: [(&str, &str, usize); 2] = [
        ("the enable", "EnableVgwRoutePropagation", 0),
        ("the disable", "DisableVgwRoutePropagation", 1),
    ];
    for (row, action, enabled_first) in probes {
        if enabled_first == 1 {
            let (status, body) = write(
                &router,
                "EnableVgwRoutePropagation",
                &gateway,
                &route_table,
                &[],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {row:?}: the pair must propagate before the probe, got {status} with body \
                 {body}"
            );
        }
        let before = propagating_gateways(row, &router, &route_table).await;
        let (status, body) = write(
            &router,
            action,
            &gateway,
            &route_table,
            &[param("DryRun", "true")],
        )
        .await;
        assert_eq!(
            status, DRY_RUN_OPERATION_STATUS,
            "case {row:?}: expected HTTP {DRY_RUN_OPERATION_STATUS} for a dry run, got {status} \
             with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, DRY_RUN_OPERATION,
            "case {row:?}: expected the code {DRY_RUN_OPERATION:?}, got {code:?} in {body}"
        );
        let after = propagating_gateways(row, &router, &route_table).await;
        assert_eq!(
            after, before,
            "case {row:?}: expected the dry run to write nothing, got {after:?} where the table \
             reported {before:?}"
        );
    }
}
