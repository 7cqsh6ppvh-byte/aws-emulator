// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `DisassociateTransitGatewayRouteTable`, driven over `ec2Query`
//! (README.md / OPERATIONS.md "Wire protocol"), read back through
//! `GetTransitGatewayRouteTableAssociations`, `DescribeTransitGatewayAttachments` and
//! `DeleteTransitGatewayRouteTable`.
//!
//! The rule under test: disassociating a resource attachment from a transit gateway route
//! table takes the association the account holds for that (route table, attachment) pair down
//! — answered in the transient `disassociating` state with the clock owing it `disassociated`,
//! reaching which is what removes the record, so from then on the attachment holds no route
//! table and the table no longer has an association blocking its delete. A pair the account
//! holds no association for, and an id naming a resource the account does not hold, are
//! refused with that resource's own code while nothing is written.
//!
//! Each table row is a distinct input along what the rule generalises over: which kind of
//! attachment is taken down (and so which resource type and resource id the association
//! describes), which id of the request is unresolvable and in which way, and whether the pair
//! holds an association at all, is being taken down already, or belongs to another table.

use std::time::{Duration, Instant};

use ec2::ops::types::{
    PeeringTgwInfo, TransitGatewayClientVpnAttachment, TransitGatewayConnect,
    TransitGatewayPeeringAttachment, TransitGatewayVpcAttachment,
};
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, TRANSIT_GATEWAY_ASSOCIATION_STATE_ASSOCIATING,
    TRANSIT_GATEWAY_ASSOCIATION_STATE_DISASSOCIATING,
    TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_CLIENT_VPN,
    TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_CONNECT,
    TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_PEERING, TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC,
    TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE, TransitGatewayAttachmentView,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message};
use super::wire::param;

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The HTTP status EC2 answers `DryRunOperation` with.
const DRY_RUN_STATUS: u16 = 412;

/// The transit gateway the seeded attachments name as their own.
const ATTACHED_TRANSIT_GATEWAY_ID: &str = "tgw-0123456789abcdef0";

/// How long a clock-owed move is given to fall due before a poll gives up. Generous: the
/// tests poll for the CONDITION, so a slow or loaded host only polls more often, and only a
/// store that never performs the move at all runs this out.
const MOVE_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One call of `action` signed for the Region above.
async fn invoke(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// The `TransitGatewayRouteTableId=` / `TransitGatewayAttachmentId=` pair an association or a
/// disassociation request carries.
fn association_params(route_table_id: &str, attachment_id: &str) -> Vec<(String, String)> {
    vec![
        param("TransitGatewayRouteTableId", route_table_id),
        param("TransitGatewayAttachmentId", attachment_id),
    ]
}

/// One `TransitGatewayRouteTableId=` request member.
fn table_param(route_table_id: &str) -> Vec<(String, String)> {
    vec![param("TransitGatewayRouteTableId", route_table_id)]
}

/// A transit gateway created through the wire, as `(its id, the id of the default ASSOCIATION
/// route table the create owes it)` ("we create a default transit gateway route table and use
/// it as the default association route table" — `CreateTransitGateway`).
async fn transit_gateway(router: &MultiServiceRouter) -> (String, String) {
    let (status, body) = invoke(router, "CreateTransitGateway", &[]).await;
    assert_eq!(
        status, 200,
        "CreateTransitGateway must succeed, got {status} with body {body}"
    );
    let transit_gateway_id = element(&body, "transitGatewayId").expect("a created gateway's id");
    let route_table_id = element(&body, "associationDefaultRouteTableId")
        .expect("a gateway created with the documented defaults has an association route table");
    (transit_gateway_id, route_table_id)
}

/// A second route table of the gateway `transit_gateway_id`, created through the wire — one
/// that is neither of the gateway's defaults, so it is a table a caller may delete.
async fn additional_route_table(router: &MultiServiceRouter, transit_gateway_id: &str) -> String {
    let (status, body) = invoke(
        router,
        "CreateTransitGatewayRouteTable",
        &[param("TransitGatewayId", transit_gateway_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateTransitGatewayRouteTable must succeed, got {status} with body {body}"
    );
    element(&body, "transitGatewayRouteTableId").expect("a created route table reports its id")
}

/// A VPC attachment in service, whose resource is a VPC.
fn vpc_attachment(vpc_id: &str) -> TransitGatewayAttachmentView {
    TransitGatewayAttachmentView::Vpc(TransitGatewayVpcAttachment {
        transit_gateway_id: Some(ATTACHED_TRANSIT_GATEWAY_ID.to_string()),
        vpc_id: Some(vpc_id.to_string()),
        vpc_owner_id: Some("210987654321".to_string()),
        state: Some(TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE.to_string()),
        ..Default::default()
    })
}

/// A transit gateway peering attachment in service, whose resource is the accepter gateway.
fn peering_attachment(accepter_id: &str) -> TransitGatewayAttachmentView {
    TransitGatewayAttachmentView::Peering(TransitGatewayPeeringAttachment {
        accepter_tgw_info: Some(PeeringTgwInfo {
            transit_gateway_id: Some(accepter_id.to_string()),
            owner_id: Some("210987654321".to_string()),
            region: Some(REGION.to_string()),
            ..Default::default()
        }),
        state: Some(TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE.to_string()),
        ..Default::default()
    })
}

/// A Client VPN attachment in service, whose resource is the Client VPN endpoint.
fn client_vpn_attachment(endpoint_id: &str) -> TransitGatewayAttachmentView {
    TransitGatewayAttachmentView::ClientVpn(TransitGatewayClientVpnAttachment {
        transit_gateway_id: Some(ATTACHED_TRANSIT_GATEWAY_ID.to_string()),
        client_vpn_endpoint_id: Some(endpoint_id.to_string()),
        client_vpn_owner_id: Some("210987654321".to_string()),
        state: Some(TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE.to_string()),
        ..Default::default()
    })
}

/// A Connect attachment in service, whose resource is the transport attachment it was made
/// from.
fn connect_attachment(transport_id: &str) -> TransitGatewayAttachmentView {
    TransitGatewayAttachmentView::Connect(TransitGatewayConnect {
        transit_gateway_id: Some(ATTACHED_TRANSIT_GATEWAY_ID.to_string()),
        transport_transit_gateway_attachment_id: Some(transport_id.to_string()),
        state: Some(TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE.to_string()),
        ..Default::default()
    })
}

/// One kind of attachment, with the resource the association of it describes.
struct Kind {
    /// What this row is called in a failure message.
    case: &'static str,
    /// The attachment, as the store holds it.
    view: fn() -> TransitGatewayAttachmentView,
    /// The `ResourceId` an association of this attachment reports: the id of the resource the
    /// attachment attaches.
    resource_id: &'static str,
    /// The `TransitGatewayAttachmentResourceType` it reports.
    resource_type: &'static str,
}

/// Every kind of attachment this crate stores, one row each — so the disassociation is
/// asserted for each resource type rather than for the one kind an issue cited.
fn kinds() -> Vec<Kind> {
    vec![
        Kind {
            case: "vpc attachment",
            view: || vpc_attachment("vpc-0123456789abcdef0"),
            resource_id: "vpc-0123456789abcdef0",
            resource_type: TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC,
        },
        Kind {
            case: "peering attachment",
            view: || peering_attachment("tgw-00000000000000001"),
            resource_id: "tgw-00000000000000001",
            resource_type: TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_PEERING,
        },
        Kind {
            case: "client vpn attachment",
            view: || client_vpn_attachment("cvpn-endpoint-0123456789abcdef0"),
            resource_id: "cvpn-endpoint-0123456789abcdef0",
            resource_type: TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_CLIENT_VPN,
        },
        Kind {
            case: "connect attachment",
            view: || connect_attachment("tgw-attach-00000000000000001"),
            resource_id: "tgw-attach-00000000000000001",
            resource_type: TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_CONNECT,
        },
    ]
}

/// Seed one attachment and answer its minted id.
fn seed_attachment(engine: &engine::InMemoryEngine, view: TransitGatewayAttachmentView) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_transit_gateway_attachment(view)
        .expect("the store holds the seeded attachment")
}

/// How many associations the store holds for one route table right now, read straight out of
/// the store.
fn stored_association_count(engine: &engine::InMemoryEngine, route_table_id: &str) -> usize {
    engine
        .state::<Ec2State>()
        .lock()
        .transit_gateway_route_table_associations(route_table_id)
        .count()
}

/// Associate `attachment_id` with `route_table_id` through the wire, asserting the write the
/// disassociation under test undoes.
async fn associate(router: &MultiServiceRouter, route_table_id: &str, attachment_id: &str) {
    let (status, body) = invoke(
        router,
        "AssociateTransitGatewayRouteTable",
        &association_params(route_table_id, attachment_id),
    )
    .await;
    assert_eq!(
        status, 200,
        "the association this call undoes must succeed, got {status} with body {body}"
    );
}

/// The states `GetTransitGatewayRouteTableAssociations` reports for one route table, in the
/// order it reports them.
async fn reported_states(
    case: &str,
    router: &MultiServiceRouter,
    route_table_id: &str,
) -> Vec<String> {
    let (status, body) = invoke(
        router,
        "GetTransitGatewayRouteTableAssociations",
        &table_param(route_table_id),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the report must succeed, got {status} with body {body}"
    );
    elements(&body, "state")
}

/// Poll the route table's own report until it holds no association at all — the clock owes
/// the record's removal, so this waits for that CONDITION rather than for a span of time.
async fn poll_until_no_association(case: &str, router: &MultiServiceRouter, route_table_id: &str) {
    let deadline = Instant::now() + MOVE_DEADLINE;
    loop {
        let states = reported_states(case, router, route_table_id).await;
        if states.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the clock owed this association its removal, still reported {states:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Disassociating an attachment of ANY kind answers the association being taken down, leaves
/// the record in the store for a caller acting straight after to see, and the clock then takes
/// the record out — which is what frees the attachment to be associated again.
#[tokio::test]
async fn disassociating_takes_the_association_down_for_every_kind_of_attachment() {
    for kind in kinds() {
        let case = kind.case;
        let (router, engine) = super::ec2_query::emulator();
        let (_transit_gateway_id, route_table_id) = transit_gateway(&router).await;
        let attachment_id = seed_attachment(&engine, (kind.view)());
        associate(&router, &route_table_id, &attachment_id).await;

        let (status, body) = invoke(
            &router,
            "DisassociateTransitGatewayRouteTable",
            &association_params(&route_table_id, &attachment_id),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "transitGatewayRouteTableId").as_deref(),
            Some(route_table_id.as_str()),
            "case {case:?}: expected the route table's own id, got {body}"
        );
        assert_eq!(
            element(&body, "transitGatewayAttachmentId").as_deref(),
            Some(attachment_id.as_str()),
            "case {case:?}: expected the attachment's own id, got {body}"
        );
        // The resource and its type come off the STORED attachment: the request names
        // neither.
        assert_eq!(
            element(&body, "resourceId").as_deref(),
            Some(kind.resource_id),
            "case {case:?}: expected the attached resource's id, got {body}"
        );
        assert_eq!(
            element(&body, "resourceType").as_deref(),
            Some(kind.resource_type),
            "case {case:?}: expected the attachment's resource type, got {body}"
        );
        // The association is answered in the TRANSIENT state: the span is never zero, so a
        // caller acting straight after this call still sees it being taken down.
        assert_eq!(
            element(&body, "state").as_deref(),
            Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_DISASSOCIATING),
            "case {case:?}: expected the transient state of a disassociation, got {body}"
        );
        assert_eq!(
            stored_association_count(&engine, &route_table_id),
            1,
            "case {case:?}: the record the response reported is still held while it is taken \
             down"
        );
        assert_eq!(
            reported_states(case, &router, &route_table_id).await,
            vec![TRANSIT_GATEWAY_ASSOCIATION_STATE_DISASSOCIATING.to_string()],
            "case {case:?}: the report must agree with the disassociation"
        );

        // Reaching the terminal state is what REMOVES the record, whether or not anybody
        // calls again.
        poll_until_no_association(case, &router, &route_table_id).await;
        assert_eq!(
            stored_association_count(&engine, &route_table_id),
            0,
            "case {case:?}: a disassociated association is one the account no longer holds"
        );

        // The attachment holds no route table from then on...
        let (status, body) = invoke(
            &router,
            "DescribeTransitGatewayAttachments",
            &[param("TransitGatewayAttachmentIds.1", &attachment_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the attachment describe must succeed, got {status} with {body}"
        );
        assert!(
            elements(&body, "transitGatewayRouteTableId").is_empty(),
            "case {case:?}: a disassociated attachment reports no route table, got {body}"
        );

        // ...so it can be associated again, which is the state the disassociation left
        // behind being real rather than reported.
        let (status, body) = invoke(
            &router,
            "AssociateTransitGatewayRouteTable",
            &association_params(&route_table_id, &attachment_id),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: re-associating must succeed, got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "state").as_deref(),
            Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_ASSOCIATING),
            "case {case:?}: the new association starts in the transient state, got {body}"
        );
    }
}

/// Which table and attachment one refusal row sends, and the code and message it must be
/// refused with.
struct Refusal {
    /// What this row is called in a failure message.
    case: &'static str,
    /// The `TransitGatewayRouteTableId` to send; `None` sends the table holding the
    /// association, `Some(None)` the second, empty table.
    route_table_id: Option<Option<&'static str>>,
    /// The `TransitGatewayAttachmentId` to send; `None` sends the associated attachment,
    /// `Some(None)` the unassociated one.
    attachment_id: Option<Option<&'static str>>,
    /// The EC2 error code the request must be refused with.
    code: &'static str,
    /// The message that refusal must carry; `None` means "the pair holds no association",
    /// whose sentence names the two ids the request sent.
    message: Option<&'static str>,
}

/// An id naming a resource the account does not hold is refused with THAT resource's own
/// code, a malformed one before an unknown one, and the route table — the member the operation
/// names first — before the attachment; a pair the account holds no association for is refused
/// for the state it is in. Nothing is written by any of them, so the association the account
/// does hold is left exactly as it was.
#[tokio::test]
async fn an_unresolvable_id_or_an_unassociated_pair_is_refused_and_writes_nothing() {
    // The ids below are well-formed EC2 ids of their kind (`<prefix>-<8 or 17 hex>`) that no
    // seeded resource has, or text that is not an id of that kind at all.
    let rows = [
        Refusal {
            case: "unknown route table, long id form",
            route_table_id: Some(Some("tgw-rtb-0123456789abcdef0")),
            attachment_id: None,
            code: ec2::state::INVALID_ROUTE_TABLE_ID_NOT_FOUND,
            message: Some(
                "Transit Gateway Route Table tgw-rtb-0123456789abcdef0 was deleted or does not \
                 exist.",
            ),
        },
        Refusal {
            case: "unknown route table, short id form",
            route_table_id: Some(Some("tgw-rtb-01234567")),
            attachment_id: None,
            code: ec2::state::INVALID_ROUTE_TABLE_ID_NOT_FOUND,
            message: Some(
                "Transit Gateway Route Table tgw-rtb-01234567 was deleted or does not exist.",
            ),
        },
        Refusal {
            case: "route table id that is not an id of that kind",
            route_table_id: Some(Some("tgw-rtb-not-hex")),
            attachment_id: None,
            code: ec2::state::INVALID_ROUTE_TABLE_ID_MALFORMED,
            message: Some("Invalid Transit Gateway Route Table id tgw-rtb-not-hex."),
        },
        Refusal {
            // A route table ANNOUNCEMENT id extends the route table's own prefix, so it is
            // not a route table id either.
            case: "route table id of another kind of resource",
            route_table_id: Some(Some("tgw-rtb-ann-0123456789abcdef0")),
            attachment_id: None,
            code: ec2::state::INVALID_ROUTE_TABLE_ID_MALFORMED,
            message: Some("Invalid Transit Gateway Route Table id tgw-rtb-ann-0123456789abcdef0."),
        },
        Refusal {
            case: "unknown attachment",
            route_table_id: None,
            attachment_id: Some(Some("tgw-attach-0123456789abcdef0")),
            code: ec2::state::INVALID_TRANSIT_GATEWAY_ATTACHMENT_ID_NOT_FOUND,
            message: Some(
                "The transit-gateway-attachment ID 'tgw-attach-0123456789abcdef0' does not exist",
            ),
        },
        Refusal {
            case: "attachment id that is not an id of that kind",
            route_table_id: None,
            attachment_id: Some(Some("tgw-attach-not-hex")),
            code: ec2::state::INVALID_TRANSIT_GATEWAY_ATTACHMENT_ID_MALFORMED,
            message: Some(ec2::state::INVALID_TRANSIT_GATEWAY_ATTACHMENT_ID_MESSAGE),
        },
        Refusal {
            case: "neither resource exists: the route table is reported first",
            route_table_id: Some(Some("tgw-rtb-0123456789abcdef0")),
            attachment_id: Some(Some("tgw-attach-0123456789abcdef0")),
            code: ec2::state::INVALID_ROUTE_TABLE_ID_NOT_FOUND,
            message: Some(
                "Transit Gateway Route Table tgw-rtb-0123456789abcdef0 was deleted or does not \
                 exist.",
            ),
        },
        Refusal {
            case: "an attachment that is associated with nothing",
            route_table_id: None,
            attachment_id: Some(None),
            code: ec2::state::INCORRECT_STATE,
            message: None,
        },
        Refusal {
            case: "a table the associated attachment is not associated with",
            route_table_id: Some(None),
            attachment_id: None,
            code: ec2::state::INCORRECT_STATE,
            message: None,
        },
        Refusal {
            case: "a table that holds no association at all",
            route_table_id: Some(None),
            attachment_id: Some(None),
            code: ec2::state::INCORRECT_STATE,
            message: None,
        },
    ];

    for row in rows {
        let case = row.case;
        let (router, engine) = super::ec2_query::emulator();
        let (transit_gateway_id, associated_table) = transit_gateway(&router).await;
        let empty_table = additional_route_table(&router, &transit_gateway_id).await;
        let associated_attachment =
            seed_attachment(&engine, vpc_attachment("vpc-0123456789abcdef0"));
        let unassociated_attachment =
            seed_attachment(&engine, vpc_attachment("vpc-0123456789abcdef1"));
        associate(&router, &associated_table, &associated_attachment).await;

        let sent_table = match row.route_table_id {
            None => associated_table.clone(),
            Some(None) => empty_table.clone(),
            Some(Some(id)) => id.to_string(),
        };
        let sent_attachment = match row.attachment_id {
            None => associated_attachment.clone(),
            Some(None) => unassociated_attachment.clone(),
            Some(Some(id)) => id.to_string(),
        };
        let expected_message = row.message.map(str::to_string).unwrap_or_else(|| {
            format!("{sent_attachment} is not associated with {sent_table}")
        });

        let (status, body) = invoke(
            &router,
            "DisassociateTransitGatewayRouteTable",
            &association_params(&sent_table, &sent_attachment),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected a refusal, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            row.code,
            "case {case:?}: expected {code}, got {body}",
            code = row.code
        );
        assert_eq!(
            error_message(&body),
            expected_message,
            "case {case:?}: expected the refusal's own wording, got {body}"
        );
        // Nothing is written: the association the account holds is still there, in the state
        // the association that made it left it, and the empty table still holds none.
        assert_eq!(
            reported_states(case, &router, &associated_table).await,
            vec![TRANSIT_GATEWAY_ASSOCIATION_STATE_ASSOCIATING.to_string()],
            "case {case:?}: a refused disassociation must leave the association as it was"
        );
        assert_eq!(
            stored_association_count(&engine, &empty_table),
            0,
            "case {case:?}: a refused disassociation must write nothing"
        );
    }
}

/// A dry run of a request that WOULD have succeeded performs nothing: the association is left
/// exactly as it was, and the disassociation that follows is the one that takes it down.
#[tokio::test]
async fn a_dry_run_disassociates_nothing() {
    let (router, engine) = super::ec2_query::emulator();
    let (_transit_gateway_id, route_table_id) = transit_gateway(&router).await;
    let attachment_id = seed_attachment(&engine, vpc_attachment("vpc-0123456789abcdef0"));
    associate(&router, &route_table_id, &attachment_id).await;

    let mut dry_run = association_params(&route_table_id, &attachment_id);
    dry_run.push(param("DryRun", "true"));
    let (status, body) = invoke(&router, "DisassociateTransitGatewayRouteTable", &dry_run).await;
    assert_eq!(
        status, DRY_RUN_STATUS,
        "dry run: expected HTTP {DRY_RUN_STATUS}, got {status} with body {body}"
    );
    assert_eq!(
        reported_states("dry run", &router, &route_table_id).await,
        vec![TRANSIT_GATEWAY_ASSOCIATION_STATE_ASSOCIATING.to_string()],
        "a dry run must not take the association down"
    );

    let (status, body) = invoke(
        &router,
        "DisassociateTransitGatewayRouteTable",
        &association_params(&route_table_id, &attachment_id),
    )
    .await;
    assert_eq!(
        status, 200,
        "a disassociation after a dry run: expected HTTP 200, got {status} with body {body}"
    );
    assert_eq!(
        element(&body, "state").as_deref(),
        Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_DISASSOCIATING),
        "the disassociation after the dry run is the one that takes it down, got {body}"
    );
}

/// A repeat of a call whose work is already owed to the clock is answered as the record
/// STANDS, with nothing written — and once the clock has taken the record out, the pair holds
/// no association, so a third call is refused like any other unassociated pair.
#[tokio::test]
async fn a_repeated_disassociation_answers_the_one_already_owed() {
    let (router, engine) = super::ec2_query::emulator();
    let (_transit_gateway_id, route_table_id) = transit_gateway(&router).await;
    let attachment_id = seed_attachment(&engine, vpc_attachment("vpc-0123456789abcdef0"));
    associate(&router, &route_table_id, &attachment_id).await;
    let params = association_params(&route_table_id, &attachment_id);

    for attempt in ["first", "second"] {
        let (status, body) = invoke(&router, "DisassociateTransitGatewayRouteTable", &params).await;
        assert_eq!(
            status, 200,
            "case {attempt:?}: expected HTTP 200, got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "state").as_deref(),
            Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_DISASSOCIATING),
            "case {attempt:?}: expected the association as it stands, got {body}"
        );
        assert_eq!(
            stored_association_count(&engine, &route_table_id),
            1,
            "case {attempt:?}: the record is held until the move the clock owes falls due"
        );
    }

    // The repeat did not put the terminal state out of reach: the record still goes.
    poll_until_no_association("after the repeat", &router, &route_table_id).await;

    let (status, body) = invoke(&router, "DisassociateTransitGatewayRouteTable", &params).await;
    assert_eq!(
        status, 400,
        "a pair that holds no association must be refused, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        ec2::state::INCORRECT_STATE,
        "expected the state code of a pair holding no association, got {body}"
    );
}

/// The delete of a route table that still holds an association, refused for the state those
/// associations leave the table in and naming the table the request named.
async fn assert_delete_refused(case: &str, router: &MultiServiceRouter, route_table_id: &str) {
    let (status, body) = invoke(
        router,
        "DeleteTransitGatewayRouteTable",
        &table_param(route_table_id),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: a table holding an association cannot be deleted, got {status} with \
         body {body}"
    );
    assert_eq!(
        error_code(&body),
        ec2::state::INCORRECT_STATE,
        "case {case:?}: expected the state code of a table that still holds a part, got {body}"
    );
    assert_eq!(
        error_message(&body),
        format!("{route_table_id} has associated attachments"),
        "case {case:?}: expected the sentence naming the table the request named, got {body}"
    );
}

/// "If there are any route tables associated with the transit gateway route table, you must
/// first run DisassociateRouteTable before you can delete the transit gateway route table":
/// the delete is refused while the table still holds an association — including one that is
/// still being taken down — and succeeds once the clock has taken the record out.
#[tokio::test]
async fn a_route_table_is_deletable_once_its_association_is_gone() {
    let (router, engine) = super::ec2_query::emulator();
    let (transit_gateway_id, _default_table) = transit_gateway(&router).await;
    // A table that is neither of the gateway's defaults: those exist for as long as their
    // gateway does, so a caller cannot delete them.
    let route_table_id = additional_route_table(&router, &transit_gateway_id).await;
    let attachment_id = seed_attachment(&engine, vpc_attachment("vpc-0123456789abcdef0"));
    associate(&router, &route_table_id, &attachment_id).await;

    // While the table holds the association.
    assert_delete_refused("while associated", &router, &route_table_id).await;

    let (status, body) = invoke(
        &router,
        "DisassociateTransitGatewayRouteTable",
        &association_params(&route_table_id, &attachment_id),
    )
    .await;
    assert_eq!(
        status, 200,
        "the disassociation must succeed, got {status} with body {body}"
    );
    // And while that association is still being taken down: the record is held until the
    // move the clock owes falls due, so the table still has a part the caller must clear.
    if stored_association_count(&engine, &route_table_id) == 1 {
        assert_delete_refused("while being taken down", &router, &route_table_id).await;
    }

    poll_until_no_association("after the disassociation", &router, &route_table_id).await;
    let (status, body) = invoke(
        &router,
        "DeleteTransitGatewayRouteTable",
        &table_param(&route_table_id),
    )
    .await;
    assert_eq!(
        status, 200,
        "a table that holds no association can be deleted, got {status} with body {body}"
    );
}
