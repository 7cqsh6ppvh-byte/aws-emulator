// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for MULTIPATH RESILIENCE on the two peerings whose options carry it — a
//! transit gateway peering attachment and a VPC peering connection — driven over the wire the
//! service actually speaks (`ec2Query`, through the crate's shared [`super::ec2_query`]
//! harness).
//!
//! The rule under test: a peering records, per END, whether that end ALLOWS multipath
//! resilience and the mode it then takes, and the peering's own
//! `MultipathResilienceStatus` is DERIVED from the pair — `enabled` when both ends allow it,
//! `pending` when one does, `disabled` when neither. A create speaks for the end it is made
//! from, so the other end's choice comes from what happens to the peering afterwards, and a
//! mode may be asked for only by an end that allows multipath resilience.
//!
//! Each row is a distinct input along what that generalises over: whether the end allowed it,
//! whether it named a mode, and — for the VPC peering connection — whether the request has
//! been accepted, which is what gives the ACCEPTER end its choice.

use std::time::{Duration, Instant};

use ec2::ops::types::{
    MULTIPATH_RESILIENCE_MODE_VALUES, MULTIPATH_RESILIENCE_STATUS_VALUES,
    TRANSIT_GATEWAY_PEERING_ATTACHMENT_MULTIPATH_RESILIENCE_MODE_VALUES,
};
use ec2::state::{
    MULTIPATH_RESILIENCE_MODE_ALWAYS_ON, MULTIPATH_RESILIENCE_STATUS_DISABLED,
    MULTIPATH_RESILIENCE_STATUS_ENABLED, MULTIPATH_RESILIENCE_STATUS_PENDING, TRANSITION_DELAY,
    TRANSIT_GATEWAY_STATE_AVAILABLE, VPC_PEERING_CONNECTION_STATE_ACTIVE,
    VPC_PEERING_CONNECTION_STATE_PENDING_ACCEPTANCE,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, indexed};
use super::wire::{Param, child, child_text, document, param};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The deadline the polls below give up at: a large multiple of the service's own transition
/// span, so an assertion is about the state the clock owes and never about how fast the host
/// runs.
fn move_deadline() -> Duration {
    TRANSITION_DELAY * 60
}

/// How long one look waits before looking again — a fraction of that span, so a poll inside
/// the deadline above costs many looks rather than one.
fn poll_interval() -> Duration {
    TRANSITION_DELAY / 10
}

fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// One successful call of `action`, as its body.
async fn ok_body(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// The mode both peerings' `MultipathResilienceMode` enums publish, read off the model rather
/// than written out here — the two catalogs are separate shapes with the same one value, so
/// each side of the suite reads its own.
fn a_mode(published: &[&'static str]) -> &'static str {
    published
        .first()
        .copied()
        .expect("the modelled MultipathResilienceMode enum has at least one value")
}

/// The three statuses this suite asserts are the three the model publishes, so neither side
/// can gain a value the other does not know about.
#[test]
fn the_asserted_statuses_are_the_whole_modelled_catalog() {
    let mut asserted = vec![
        MULTIPATH_RESILIENCE_STATUS_ENABLED,
        MULTIPATH_RESILIENCE_STATUS_PENDING,
        MULTIPATH_RESILIENCE_STATUS_DISABLED,
    ];
    asserted.sort_unstable();
    let mut modelled = MULTIPATH_RESILIENCE_STATUS_VALUES.to_vec();
    modelled.sort_unstable();
    assert_eq!(
        asserted, modelled,
        "expected the suite's statuses to be the modelled catalog, got {asserted:?} against \
         {modelled:?}"
    );
}

// ---------------------------------------------------------------------------
// The transit gateway peering attachment
// ---------------------------------------------------------------------------

/// One transit gateway of the account, once the clock has brought it into service — a peering
/// is only created between gateways that are `available`.
async fn an_available_transit_gateway(case: &str, router: &MultiServiceRouter) -> String {
    let body = ok_body(case, router, "CreateTransitGateway", &[]).await;
    let id = element(&body, "transitGatewayId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateTransitGateway answered no id: {body}"));
    let deadline = Instant::now() + move_deadline();
    loop {
        let body = ok_body(
            case,
            router,
            "DescribeTransitGateways",
            &indexed("TransitGatewayIds", &[&id]),
        )
        .await;
        let state = element(&body, "state").unwrap_or_default();
        if state == TRANSIT_GATEWAY_STATE_AVAILABLE {
            return id;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {id} to reach {TRANSIT_GATEWAY_STATE_AVAILABLE:?}, got \
             {state:?}"
        );
        tokio::time::sleep(poll_interval()).await;
    }
}

/// The `options` of the one peering attachment a response carries, by member name.
fn attachment_options(case: &str, body: &str) -> Vec<(String, String)> {
    let parsed = document(case, body);
    let item = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "requesterTgwInfo").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no peering attachment in {body}"));
    let options = child(item, "options")
        .unwrap_or_else(|| panic!("case {case:?}: the attachment carries no options: {body}"));
    options
        .children()
        .filter(|node| node.is_element())
        .map(|node| {
            (
                node.tag_name().name().to_string(),
                node.text().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// The member `name` of a reported options block, or `None` when it carries none.
fn reported(options: &[(String, String)], name: &str) -> Option<String> {
    options
        .iter()
        .find(|(member, _)| member == name)
        .map(|(_, value)| value.clone())
}

/// What a request ASKS for about multipath resilience, as the form fields it carries: one
/// row's input, named so a table of them is not a tuple of tuples.
type Asked = Vec<(&'static str, &'static str)>;

/// One row of the tables that create a peering and read its options back.
struct Recorded {
    /// What the row is, for every assertion's message.
    case: &'static str,
    /// The multipath-resilience fields the create carries.
    asked: Asked,
    /// Whether the end the create speaks for is reported as allowing it.
    allows: &'static str,
    /// The mode that end is reported with, and `None` where it is reported with none.
    mode: Option<&'static str>,
    /// The status the peering reports before anything speaks for its other end.
    status: &'static str,
    /// The status it reports once that end has spoken, for the surface where something does.
    status_after: &'static str,
}

/// One row of the tables that refuse a mode the end asking for it cannot take.
struct Refusal {
    /// What the row is, for every assertion's message.
    case: &'static str,
    /// The multipath-resilience fields the create carries.
    asked: Asked,
    /// The error code EC2 answers it with.
    code: &'static str,
}

/// A transit gateway peering attachment records the REQUESTER's choice, reports the accepter
/// as allowing nothing until that end says otherwise, and derives the status from the pair.
#[tokio::test]
async fn a_transit_gateway_peering_records_the_requesters_choice_and_derives_the_status() {
    let mode = a_mode(TRANSIT_GATEWAY_PEERING_ATTACHMENT_MULTIPATH_RESILIENCE_MODE_VALUES);
    let cases = vec![
        Recorded {
            case: "a request that asks for nothing",
            asked: vec![],
            allows: "false",
            mode: None,
            status: MULTIPATH_RESILIENCE_STATUS_DISABLED,
            status_after: MULTIPATH_RESILIENCE_STATUS_DISABLED,
        },
        Recorded {
            case: "a request that allows it and names no mode",
            asked: vec![("Options.AllowMultipathResilience", "true")],
            allows: "true",
            mode: Some(MULTIPATH_RESILIENCE_MODE_ALWAYS_ON),
            status: MULTIPATH_RESILIENCE_STATUS_PENDING,
            status_after: MULTIPATH_RESILIENCE_STATUS_PENDING,
        },
        Recorded {
            case: "a request that allows it and names the mode",
            asked: vec![
                ("Options.AllowMultipathResilience", "true"),
                ("Options.MultipathResilienceMode", mode),
            ],
            allows: "true",
            mode: Some(mode),
            status: MULTIPATH_RESILIENCE_STATUS_PENDING,
            status_after: MULTIPATH_RESILIENCE_STATUS_PENDING,
        },
        Recorded {
            case: "a request that declines it outright",
            asked: vec![("Options.AllowMultipathResilience", "false")],
            allows: "false",
            mode: None,
            status: MULTIPATH_RESILIENCE_STATUS_DISABLED,
            status_after: MULTIPATH_RESILIENCE_STATUS_DISABLED,
        },
    ];

    for row in cases {
        let Recorded {
            case,
            asked,
            allows: requester_allows,
            mode: requester_mode,
            status,
            status_after: _,
        } = row;
        let router = emulator();
        let requester = an_available_transit_gateway(case, &router).await;
        let accepter = an_available_transit_gateway(case, &router).await;
        let mut params = vec![
            param("TransitGatewayId", &requester),
            param("PeerTransitGatewayId", &accepter),
            param("PeerAccountId", engine::emulator_account_id()),
            param("PeerRegion", REGION),
        ];
        params.extend(asked.iter().map(|(key, value)| param(key, value)));
        let body = ok_body(
            case,
            &router,
            "CreateTransitGatewayPeeringAttachment",
            &params,
        )
        .await;
        let attachment_id = element(&body, "transitGatewayAttachmentId")
            .unwrap_or_else(|| panic!("case {case:?}: no attachment id in {body}"));

        // Read the options back through the describe, so what is asserted is what the store
        // holds rather than what the create composed.
        let reported_body = ok_body(
            case,
            &router,
            "DescribeTransitGatewayPeeringAttachments",
            &indexed("TransitGatewayAttachmentIds", &[&attachment_id]),
        )
        .await;
        for (source, body) in [("the create", &body), ("the describe", &reported_body)] {
            let case = format!("{case} through {source}");
            let options = attachment_options(&case, body);
            assert_eq!(
                reported(&options, "requesterAllowMultipathResilience").as_deref(),
                Some(requester_allows),
                "case {case:?}: expected the requester's flag, got {options:?}"
            );
            assert_eq!(
                reported(&options, "requesterMultipathResilienceMode").as_deref(),
                requester_mode,
                "case {case:?}: expected the requester's mode, got {options:?}"
            );
            // "Indicates whether the accepter allows multipath resilience": nothing has
            // spoken for that end of an attachment this call only requested.
            assert_eq!(
                reported(&options, "accepterAllowMultipathResilience").as_deref(),
                Some("false"),
                "case {case:?}: expected the accepter to allow nothing yet, got {options:?}"
            );
            assert_eq!(
                reported(&options, "accepterMultipathResilienceMode"),
                None,
                "case {case:?}: expected no mode for an accepter that allows nothing, got \
                 {options:?}"
            );
            assert_eq!(
                reported(&options, "multipathResilienceStatus").as_deref(),
                Some(status),
                "case {case:?}: expected the status the pair of ends makes, got {options:?}"
            );
        }
    }
}

/// A mode may be asked for only by an end that ALLOWS multipath resilience.
///
/// A mode outside the enum the member publishes is refused by the dispatch boundary's own
/// constraint walk, before this operation runs at all, so it is not a row here.
#[tokio::test]
async fn a_transit_gateway_peering_refuses_a_mode_its_end_cannot_take() {
    let mode = a_mode(TRANSIT_GATEWAY_PEERING_ATTACHMENT_MULTIPATH_RESILIENCE_MODE_VALUES);
    let cases = vec![
        Refusal {
            case: "a mode with no flag beside it",
            asked: vec![("Options.MultipathResilienceMode", mode)],
            code: "InvalidParameterCombination",
        },
        Refusal {
            case: "a mode beside a flag that declines it",
            asked: vec![
                ("Options.AllowMultipathResilience", "false"),
                ("Options.MultipathResilienceMode", mode),
            ],
            code: "InvalidParameterCombination",
        },
    ];

    for Refusal {
        case,
        asked,
        code: expected,
    } in cases
    {
        let router = emulator();
        let requester = an_available_transit_gateway(case, &router).await;
        let accepter = an_available_transit_gateway(case, &router).await;
        let mut params = vec![
            param("TransitGatewayId", &requester),
            param("PeerTransitGatewayId", &accepter),
            param("PeerAccountId", engine::emulator_account_id()),
            param("PeerRegion", REGION),
        ];
        params.extend(asked.iter().map(|(key, value)| param(key, value)));
        let (status, body) = call(
            &router,
            REGION,
            "CreateTransitGatewayPeeringAttachment",
            &params,
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            expected,
            "case {case:?}: expected {expected}, got {body}"
        );
        let reported_body = ok_body(
            case,
            &router,
            "DescribeTransitGatewayPeeringAttachments",
            &[],
        )
        .await;
        assert_eq!(
            element(&reported_body, "transitGatewayAttachmentId"),
            None,
            "case {case:?}: a refused create stores nothing, got {reported_body}"
        );
    }
}

// ---------------------------------------------------------------------------
// The VPC peering connection
// ---------------------------------------------------------------------------

/// The `peeringOptions` of one side of the connection a response carries, by member name.
fn side_options(case: &str, body: &str, side: &str) -> Vec<(String, String)> {
    let parsed = document(case, body);
    let item = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "requesterVpcInfo").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no peering connection in {body}"));
    let info = child(item, side)
        .unwrap_or_else(|| panic!("case {case:?}: the connection carries no {side}: {body}"));
    child(info, "peeringOptions")
        .map(|options| {
            options
                .children()
                .filter(|node| node.is_element())
                .map(|node| {
                    (
                        node.tag_name().name().to_string(),
                        node.text().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The connection's own `multipathResilienceStatus`, as a response reports it.
fn connection_status(case: &str, body: &str) -> Option<String> {
    let parsed = document(case, body);
    let item = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "requesterVpcInfo").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no peering connection in {body}"));
    child_text(item, "multipathResilienceStatus")
}

/// The connection `DescribeVpcPeeringConnections` reports for `id`.
async fn described_connection(case: &str, router: &MultiServiceRouter, id: &str) -> String {
    ok_body(
        case,
        router,
        "DescribeVpcPeeringConnections",
        &indexed("VpcPeeringConnectionIds", &[id]),
    )
    .await
}

/// Look at the connection again until the describe reports it in `wanted`.
async fn poll_until_state(case: &str, router: &MultiServiceRouter, id: &str, wanted: &str) {
    let deadline = Instant::now() + move_deadline();
    loop {
        let body = described_connection(case, router, id).await;
        let parsed = document(case, &body);
        let seen = parsed
            .descendants()
            .find(|node| node.is_element() && node.tag_name().name() == "status")
            .and_then(|status| child_text(status, "code"))
            .unwrap_or_default();
        if seen == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {id} to reach {wanted:?}, got {seen:?}"
        );
        tokio::time::sleep(poll_interval()).await;
    }
}

/// A VPC peering connection records the REQUESTER's choice, and the accepter's follows from
/// the acceptance: "accepting the VPC peering connection request also allows multipath
/// resilience for the accepter VPC", so the derived status moves from `pending` to `enabled`
/// when — and only when — the requester allowed it.
#[tokio::test]
async fn a_vpc_peering_derives_the_status_from_the_requesters_choice_and_the_acceptance() {
    let mode = a_mode(MULTIPATH_RESILIENCE_MODE_VALUES);
    let cases = vec![
        Recorded {
            case: "a request that asks for nothing",
            asked: vec![],
            allows: "false",
            mode: None,
            status: MULTIPATH_RESILIENCE_STATUS_DISABLED,
            status_after: MULTIPATH_RESILIENCE_STATUS_DISABLED,
        },
        Recorded {
            case: "a request that allows it and names no mode",
            asked: vec![(
                "RequesterPeeringConnectionOptions.AllowMultipathResilience",
                "true",
            )],
            allows: "true",
            mode: Some(MULTIPATH_RESILIENCE_MODE_ALWAYS_ON),
            status: MULTIPATH_RESILIENCE_STATUS_PENDING,
            status_after: MULTIPATH_RESILIENCE_STATUS_ENABLED,
        },
        Recorded {
            case: "a request that allows it and names the mode",
            asked: vec![
                (
                    "RequesterPeeringConnectionOptions.AllowMultipathResilience",
                    "true",
                ),
                (
                    "RequesterPeeringConnectionOptions.MultipathResilienceMode",
                    mode,
                ),
            ],
            allows: "true",
            mode: Some(mode),
            status: MULTIPATH_RESILIENCE_STATUS_PENDING,
            status_after: MULTIPATH_RESILIENCE_STATUS_ENABLED,
        },
    ];

    for row in cases {
        let Recorded {
            case,
            asked,
            allows: requester_allows,
            mode: requester_mode,
            status: before,
            status_after: after,
        } = row;
        let router = emulator();
        let vpc = element(
            &ok_body(case, &router, "CreateVpc", &[param("CidrBlock", "10.0.0.0/16")]).await,
            "vpcId",
        )
        .unwrap_or_else(|| panic!("case {case:?}: CreateVpc answered no id"));
        let peer = element(
            &ok_body(case, &router, "CreateVpc", &[param("CidrBlock", "10.1.0.0/16")]).await,
            "vpcId",
        )
        .unwrap_or_else(|| panic!("case {case:?}: CreateVpc answered no id"));
        let mut params = vec![param("VpcId", &vpc), param("PeerVpcId", &peer)];
        params.extend(asked.iter().map(|(key, value)| param(key, value)));
        let body = ok_body(case, &router, "CreateVpcPeeringConnection", &params).await;
        let id = element(&body, "vpcPeeringConnectionId")
            .unwrap_or_else(|| panic!("case {case:?}: no connection id in {body}"));

        let requester = side_options(case, &body, "requesterVpcInfo");
        assert_eq!(
            reported(&requester, "allowMultipathResilience").as_deref(),
            Some(requester_allows),
            "case {case:?}: expected the requester's flag, got {requester:?}"
        );
        assert_eq!(
            reported(&requester, "multipathResilienceMode").as_deref(),
            requester_mode,
            "case {case:?}: expected the requester's mode, got {requester:?}"
        );
        assert_eq!(
            connection_status(case, &body).as_deref(),
            Some(before),
            "case {case:?}: expected the status of a request nobody has accepted, got {body}"
        );

        // The request has to be acceptable before it can be accepted, which is the move the
        // clock owes it — waited for as a CONDITION.
        poll_until_state(
            case,
            &router,
            &id,
            VPC_PEERING_CONNECTION_STATE_PENDING_ACCEPTANCE,
        )
        .await;
        ok_body(
            case,
            &router,
            "AcceptVpcPeeringConnection",
            &[param("VpcPeeringConnectionId", &id)],
        )
        .await;
        poll_until_state(case, &router, &id, VPC_PEERING_CONNECTION_STATE_ACTIVE).await;

        let accepted = described_connection(case, &router, &id).await;
        let accepter = side_options(case, &accepted, "accepterVpcInfo");
        assert_eq!(
            reported(&accepter, "allowMultipathResilience").as_deref(),
            Some(requester_allows),
            "case {case:?}: expected the acceptance to give the accepter the requester's \
             choice, got {accepter:?}"
        );
        assert_eq!(
            connection_status(case, &accepted).as_deref(),
            Some(after),
            "case {case:?}: expected the status of an accepted connection, got {accepted}"
        );
    }
}

/// The same mode rule on the VPC peering surface: a mode only from an end that allows
/// multipath resilience. A mode outside the published enum is refused at the boundary, as on
/// the transit gateway surface, so it is not a row here either.
#[tokio::test]
async fn a_vpc_peering_refuses_a_mode_its_end_cannot_take() {
    let mode = a_mode(MULTIPATH_RESILIENCE_MODE_VALUES);
    let cases = vec![
        Refusal {
            case: "a mode with no flag beside it",
            asked: vec![(
                "RequesterPeeringConnectionOptions.MultipathResilienceMode",
                mode,
            )],
            code: "InvalidParameterCombination",
        },
        Refusal {
            case: "a mode beside a flag that declines it",
            asked: vec![
                (
                    "RequesterPeeringConnectionOptions.AllowMultipathResilience",
                    "false",
                ),
                (
                    "RequesterPeeringConnectionOptions.MultipathResilienceMode",
                    mode,
                ),
            ],
            code: "InvalidParameterCombination",
        },
    ];

    for Refusal {
        case,
        asked,
        code: expected,
    } in cases
    {
        let router = emulator();
        let vpc = element(
            &ok_body(case, &router, "CreateVpc", &[param("CidrBlock", "10.0.0.0/16")]).await,
            "vpcId",
        )
        .unwrap_or_else(|| panic!("case {case:?}: CreateVpc answered no id"));
        let peer = element(
            &ok_body(case, &router, "CreateVpc", &[param("CidrBlock", "10.1.0.0/16")]).await,
            "vpcId",
        )
        .unwrap_or_else(|| panic!("case {case:?}: CreateVpc answered no id"));
        let mut params = vec![param("VpcId", &vpc), param("PeerVpcId", &peer)];
        params.extend(asked.iter().map(|(key, value)| param(key, value)));
        let (status, body) = call(&router, REGION, "CreateVpcPeeringConnection", &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            expected,
            "case {case:?}: expected {expected}, got {body}"
        );
        let reported_body = ok_body(case, &router, "DescribeVpcPeeringConnections", &[]).await;
        assert_eq!(
            element(&reported_body, "vpcPeeringConnectionId"),
            None,
            "case {case:?}: a refused create stores nothing, got {reported_body}"
        );
    }
}

/// `ModifyVpcPeeringConnectionOptions` moves the side it names, and the connection's status
/// follows the PAIR of sides from wherever each of them stands: a side that stops allowing
/// multipath resilience takes the status back to `pending`, and a side that starts allowing
/// it carries it to `enabled`.
#[tokio::test]
async fn a_modify_moves_one_side_and_the_status_follows_the_pair() {
    let mode = a_mode(MULTIPATH_RESILIENCE_MODE_VALUES);
    let case = "a connection whose sides are moved one at a time";
    let router = emulator();
    let vpc = element(
        &ok_body(case, &router, "CreateVpc", &[param("CidrBlock", "10.0.0.0/16")]).await,
        "vpcId",
    )
    .unwrap_or_else(|| panic!("case {case:?}: CreateVpc answered no id"));
    let peer = element(
        &ok_body(case, &router, "CreateVpc", &[param("CidrBlock", "10.1.0.0/16")]).await,
        "vpcId",
    )
    .unwrap_or_else(|| panic!("case {case:?}: CreateVpc answered no id"));

    // A connection neither side allows it on: `disabled`.
    let created = ok_body(
        case,
        &router,
        "CreateVpcPeeringConnection",
        &[param("VpcId", &vpc), param("PeerVpcId", &peer)],
    )
    .await;
    let id = element(&created, "vpcPeeringConnectionId")
        .unwrap_or_else(|| panic!("case {case:?}: no connection id in {created}"));
    assert_eq!(
        connection_status(case, &created).as_deref(),
        Some(MULTIPATH_RESILIENCE_STATUS_DISABLED),
        "case {case:?}: expected the status of a connection neither side allows it on, got \
         {created}"
    );

    // One step of the walk: the side the modify names, what it asks of that side, and the
    // status the pair of sides then makes.
    struct Step {
        /// What the step is, for every assertion's message.
        row: &'static str,
        /// The request structure the step's options travel under.
        side: &'static str,
        /// The multipath-resilience members it names inside that structure.
        asked: Asked,
        /// The status the connection reports once the step has been applied.
        status: &'static str,
    }

    let rows = vec![
        Step {
            row: "the requester starts allowing it",
            side: "RequesterPeeringConnectionOptions",
            asked: vec![("AllowMultipathResilience", "true")],
            status: MULTIPATH_RESILIENCE_STATUS_PENDING,
        },
        Step {
            row: "the accepter follows, naming the mode",
            side: "AccepterPeeringConnectionOptions",
            asked: vec![
                ("AllowMultipathResilience", "true"),
                ("MultipathResilienceMode", mode),
            ],
            status: MULTIPATH_RESILIENCE_STATUS_ENABLED,
        },
        Step {
            row: "the accepter stops allowing it",
            side: "AccepterPeeringConnectionOptions",
            asked: vec![("AllowMultipathResilience", "false")],
            status: MULTIPATH_RESILIENCE_STATUS_PENDING,
        },
        Step {
            row: "the requester stops too",
            side: "RequesterPeeringConnectionOptions",
            asked: vec![("AllowMultipathResilience", "false")],
            status: MULTIPATH_RESILIENCE_STATUS_DISABLED,
        },
    ];

    for Step {
        row,
        side,
        asked,
        status,
    } in rows
    {
        let row = format!("{case}: {row}");
        let mut params = vec![param("VpcPeeringConnectionId", &id)];
        params.extend(
            asked
                .iter()
                .map(|(member, value)| param(&format!("{side}.{member}"), value)),
        );
        let answered = ok_body(&row, &router, "ModifyVpcPeeringConnectionOptions", &params).await;
        let allowed = asked
            .iter()
            .find(|(member, _)| *member == "AllowMultipathResilience")
            .map(|(_, value)| *value)
            .unwrap_or("false");
        assert_eq!(
            element(&answered, "allowMultipathResilience").as_deref(),
            Some(allowed),
            "case {row:?}: expected the modify to answer the flag it set, got {answered}"
        );
        // The mode a side that allows it carries: the one the request named, or the
        // documented default where it named none, and none at all where it allows none.
        let expected_mode = (allowed == "true").then(|| {
            asked
                .iter()
                .find(|(member, _)| *member == "MultipathResilienceMode")
                .map(|(_, value)| *value)
                .unwrap_or(MULTIPATH_RESILIENCE_MODE_ALWAYS_ON)
        });
        assert_eq!(
            element(&answered, "multipathResilienceMode").as_deref(),
            expected_mode,
            "case {row:?}: expected the mode the side then takes, got {answered}"
        );

        let reported = described_connection(&row, &router, &id).await;
        assert_eq!(
            connection_status(&row, &reported).as_deref(),
            Some(status),
            "case {row:?}: expected the status the pair of sides makes, got {reported}"
        );
    }
}
