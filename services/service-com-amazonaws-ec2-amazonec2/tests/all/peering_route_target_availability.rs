// SPDX-License-Identifier: CC0-1.0

//! What a route whose target is a VPC PEERING CONNECTION reports, driven over the wire the
//! service actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body
//! carries `Action=DescribeRouteTables`, answered with XML (README.md / OPERATIONS.md "Wire
//! protocol").
//!
//! The rule under test: a route's state is a fact of its TARGET'S AVAILABILITY — "the
//! `blackhole` state indicates that the route's target isn't available" (`Route$State`) — and a
//! peering connection carries the two VPCs' traffic only while it is ACTIVE, the one state in
//! which they are joined ("CIDR block information is only returned when describing an ACTIVE
//! VPC peering connection", `VpcPeeringConnection$AccepterVpcInfo`). So the route reads
//! `blackhole` in every other member of the connection's own state catalog — a request on its
//! way in, one waiting for its accepter, one being set up, one refused, one that could not be
//! set up, one nobody answered and one on its way out — and `active` only in `active`.
//!
//! The rows are the WHOLE modelled `VpcPeeringConnectionStateReasonCode` catalog rather than any
//! one state, read from the model's own value list, so no row is the specification; the states
//! no implemented operation can leave a connection in are seeded through the store the
//! operations write into. Beside the table, the same rule is driven end to end: a route created
//! before the peering is accepted carries nothing, and carries traffic once the acceptance the
//! clock owes has made the connection active — looked for AGAIN until it holds, never waited
//! out.

use std::time::{Duration, Instant};

use ec2::ops::types::{
    VPC_PEERING_CONNECTION_STATE_REASON_CODE_VALUES, VpcPeeringConnectionStateReason,
};
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, ROUTE_STATE_ACTIVE, ROUTE_STATE_BLACKHOLE,
    TRANSITION_DELAY, VPC_PEERING_CONNECTION_STATE_ACTIVE,
    vpc_peering_connection_state_message,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element};
use super::wire::{Param, child_text, document, param, set_items};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The two VPCs the peering joins. The accepter's block is the destination of the route under
/// test: a peering route sends the peer's own space across the connection.
const REQUESTER_CIDR: &str = "10.80.0.0/16";
const ACCEPTER_CIDR: &str = "10.81.0.0/16";

/// The deadline the poll below gives up at: a large multiple of the service's own transition
/// span, so an assertion is about the state the clock owes and never about how fast the host
/// runs.
fn move_deadline() -> Duration {
    TRANSITION_DELAY * 60
}

/// One successful call of `action`, as its body.
async fn ok_body(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// The VPC `CreateVpc` makes for `cidr_block`.
async fn create_vpc(case: &str, router: &MultiServiceRouter, cidr_block: &str) -> String {
    let body = ok_body(case, router, "CreateVpc", &[param("CidrBlock", cidr_block)]).await;
    element(&body, "vpcId").unwrap_or_else(|| panic!("CreateVpc answered no vpcId: {body}"))
}

/// The network every row is driven against: two VPCs, a peering between them, and a route
/// table of the requester holding one route across that peering.
struct Fixture {
    route_table_id: String,
    vpc_peering_connection_id: String,
}

/// Seed [`Fixture`] over the wire: the route is created by `CreateRoute` against the peering
/// the create of a peering minted, so what is reported below is a route the service really
/// holds.
async fn fixture(router: &MultiServiceRouter) -> Fixture {
    let requester = create_vpc("the fixture", router, REQUESTER_CIDR).await;
    let accepter = create_vpc("the fixture", router, ACCEPTER_CIDR).await;
    let body = ok_body(
        "the fixture",
        router,
        "CreateVpcPeeringConnection",
        &[param("VpcId", &requester), param("PeerVpcId", &accepter)],
    )
    .await;
    let vpc_peering_connection_id = element(&body, "vpcPeeringConnectionId")
        .unwrap_or_else(|| panic!("the create answered no vpcPeeringConnectionId: {body}"));
    let body = ok_body(
        "the fixture",
        router,
        "CreateRouteTable",
        &[param("VpcId", &requester)],
    )
    .await;
    let route_table_id = element(&body, "routeTableId")
        .unwrap_or_else(|| panic!("CreateRouteTable answered no routeTableId: {body}"));
    ok_body(
        "the fixture",
        router,
        "CreateRoute",
        &[
            param("RouteTableId", &route_table_id),
            param("DestinationCidrBlock", ACCEPTER_CIDR),
            param("VpcPeeringConnectionId", &vpc_peering_connection_id),
        ],
    )
    .await;
    Fixture {
        route_table_id,
        vpc_peering_connection_id,
    }
}

/// Write `code` into the stored connection `id`, the way the operation that moves a connection
/// into that state would — through the store those operations write into, which is what lets
/// the table below cover every member of the catalog, including the ones no implemented
/// operation reaches.
fn seed_status(engine: &engine::InMemoryEngine, id: &str, code: &str) {
    let store = engine.state::<Ec2State>();
    let mut guard = store.lock();
    let record = guard
        .vpc_peering_connections
        .get_mut(id)
        .unwrap_or_else(|| panic!("the store holds no peering connection {id}"));
    record.view.status = Some(VpcPeeringConnectionStateReason {
        code: Some(code.to_string()),
        // Through the service's own mapping from a status to the sentence beside it, so a
        // seeded connection is worded exactly as one an operation moved there.
        message: vpc_peering_connection_state_message(code, engine::emulator_account_id()),
    });
    // A connection parked in a state for a row owes the clock nothing: what is under test is
    // the state it IS in.
    record.pending = None;
}

/// The state the table `route_table_id` reports for the route to `destination`.
async fn route_state(
    case: &str,
    router: &MultiServiceRouter,
    route_table_id: &str,
    destination: &str,
) -> Option<String> {
    let body = ok_body(
        case,
        router,
        "DescribeRouteTables",
        &[param("RouteTableId.1", route_table_id)],
    )
    .await;
    let parsed = document(case, &body);
    set_items(parsed.root_element(), "routeTableSet")
        .into_iter()
        .flat_map(|table| set_items(table, "routeSet"))
        .find(|route| child_text(*route, "destinationCidrBlock").as_deref() == Some(destination))
        .and_then(|route| child_text(route, "state"))
}

/// Over the WHOLE state catalog: the route across the peering carries traffic in `active` and
/// nothing in every other state, while the table's own local route — whose target is the VPC
/// itself — is untouched by any of it.
#[tokio::test]
async fn a_route_across_a_peering_carries_traffic_only_while_it_is_active() {
    for code in VPC_PEERING_CONNECTION_STATE_REASON_CODE_VALUES {
        let case = *code;
        let (router, engine) = super::ec2_query::emulator();
        let seeded = fixture(&router).await;
        seed_status(&engine, &seeded.vpc_peering_connection_id, code);

        let expected = if *code == VPC_PEERING_CONNECTION_STATE_ACTIVE {
            ROUTE_STATE_ACTIVE
        } else {
            ROUTE_STATE_BLACKHOLE
        };
        let seen = route_state(case, &router, &seeded.route_table_id, ACCEPTER_CIDR).await;
        assert_eq!(
            seen.as_deref(),
            Some(expected),
            "case {case:?}: a peering in {code:?} must leave the route to it {expected:?}, got \
             {seen:?}"
        );
        let local = route_state(case, &router, &seeded.route_table_id, REQUESTER_CIDR).await;
        assert_eq!(
            local.as_deref(),
            Some(ROUTE_STATE_ACTIVE),
            "case {case:?}: the local route is about the VPC's own space, so no peering state \
             moves it, got {local:?}"
        );
    }
}

/// End to end: the route created before the acceptance carries nothing, and carries the peer's
/// traffic once the connection the acceptance started has become active.
#[tokio::test]
async fn the_route_is_a_blackhole_until_the_peering_has_been_accepted() {
    let case = "a route created before the acceptance";
    let (router, _engine) = super::ec2_query::emulator();
    let seeded = fixture(&router).await;

    let before = route_state(case, &router, &seeded.route_table_id, ACCEPTER_CIDR).await;
    assert_eq!(
        before.as_deref(),
        Some(ROUTE_STATE_BLACKHOLE),
        "case {case:?}: a request nobody has accepted joins no VPCs, so the route to it carries \
         nothing, got {before:?}"
    );

    ok_body(
        case,
        &router,
        "AcceptVpcPeeringConnection",
        &[param(
            "VpcPeeringConnectionId",
            &seeded.vpc_peering_connection_id,
        )],
    )
    .await;

    // The acceptance STARTS the peering ("provisioning"), and the connection becomes active as
    // the move the clock owes it falls due: the CONDITION is looked for again until it holds.
    let deadline = Instant::now() + move_deadline();
    loop {
        let seen = route_state(case, &router, &seeded.route_table_id, ACCEPTER_CIDR).await;
        if seen.as_deref() == Some(ROUTE_STATE_ACTIVE) {
            break;
        }
        assert_eq!(
            seen.as_deref(),
            Some(ROUTE_STATE_BLACKHOLE),
            "case {case:?}: a peering that is not active yet must leave the route a blackhole, \
             got {seen:?}"
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the route never reached {ROUTE_STATE_ACTIVE:?}, last saw {seen:?}"
        );
        tokio::time::sleep(TRANSITION_DELAY / 10).await;
    }
}
