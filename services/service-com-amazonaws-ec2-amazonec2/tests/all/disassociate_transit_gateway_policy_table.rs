// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `DisassociateTransitGatewayPolicyTable`, driven over `ec2Query`
//! (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: disassociating the (policy table, attachment) pair a request names
//! takes the STORED association of that pair down — it is answered, and left in the store, in
//! the transient `disassociating` state with the clock owing it the terminal `disassociated`
//! that REMOVES the record, which is what frees the attachment to be associated again and
//! the policy table to be deleted — while a request naming a resource the account does not
//! hold is refused with that resource's own code, a pair the account holds no association for
//! is refused for the state it is in, and neither writes anything.
//!
//! Each table row below is a distinct input along what the rule generalises over: which kind
//! of attachment holds the association (and so which resource the association describes),
//! whether the association has reached `associated` before the disassociation or is still
//! `associating`, which of the two ids is unknown or malformed, and whether the pair holds an
//! association at all.

use ec2::ops::types::{
    PeeringTgwInfo, Tag, TransitGatewayClientVpnAttachment, TransitGatewayPeeringAttachment,
    TransitGatewayPolicyTable, TransitGatewayVpcAttachment,
};
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, INCORRECT_STATE,
    INVALID_TRANSIT_GATEWAY_ATTACHMENT_ID_MALFORMED,
    INVALID_TRANSIT_GATEWAY_ATTACHMENT_ID_NOT_FOUND,
    INVALID_TRANSIT_GATEWAY_POLICY_TABLE_ID_MALFORMED,
    INVALID_TRANSIT_GATEWAY_POLICY_TABLE_ID_NOT_FOUND,
    TRANSIT_GATEWAY_ASSOCIATION_STATE_ASSOCIATED, TRANSIT_GATEWAY_ASSOCIATION_STATE_ASSOCIATING,
    TRANSIT_GATEWAY_ASSOCIATION_STATE_DISASSOCIATING,
    TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_CLIENT_VPN,
    TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_PEERING,
    TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC, TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE,
    TRANSIT_GATEWAY_POLICY_TABLE_STATE_AVAILABLE, TransitGatewayAttachmentView,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message};
use super::rbin_retention_rules::poll_until;

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The HTTP status EC2 answers `DryRunOperation` with.
const DRY_RUN_STATUS: u16 = 412;

/// The transit gateway the seeded policy tables and attachments belong to.
const TRANSIT_GATEWAY_ID: &str = "tgw-0123456789abcdef0";

/// One call of `action` signed for the Region above.
async fn invoke(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// The `TransitGatewayPolicyTableId=` / `TransitGatewayAttachmentId=` pair an association or
/// disassociation request carries.
fn association_params(policy_table_id: &str, attachment_id: &str) -> Vec<(String, String)> {
    vec![
        (
            "TransitGatewayPolicyTableId".to_string(),
            policy_table_id.to_string(),
        ),
        (
            "TransitGatewayAttachmentId".to_string(),
            attachment_id.to_string(),
        ),
    ]
}

/// One `TransitGatewayPolicyTableId=` request member.
fn table_param(policy_table_id: &str) -> Vec<(String, String)> {
    vec![(
        "TransitGatewayPolicyTableId".to_string(),
        policy_table_id.to_string(),
    )]
}

/// A policy table of the seeded transit gateway, as the store holds one.
fn available_policy_table() -> TransitGatewayPolicyTable {
    TransitGatewayPolicyTable {
        transit_gateway_id: Some(TRANSIT_GATEWAY_ID.to_string()),
        state: Some(TRANSIT_GATEWAY_POLICY_TABLE_STATE_AVAILABLE.to_string()),
        tags: Some(vec![Tag {
            key: Some("Name".to_string()),
            value: Some("policy".to_string()),
        }]),
        ..Default::default()
    }
}

/// A VPC attachment in service, whose resource is a VPC.
fn vpc_attachment(vpc_id: &str) -> TransitGatewayAttachmentView {
    TransitGatewayAttachmentView::Vpc(TransitGatewayVpcAttachment {
        transit_gateway_id: Some(TRANSIT_GATEWAY_ID.to_string()),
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
        transit_gateway_id: Some(TRANSIT_GATEWAY_ID.to_string()),
        client_vpn_endpoint_id: Some(endpoint_id.to_string()),
        client_vpn_owner_id: Some("210987654321".to_string()),
        state: Some(TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE.to_string()),
        ..Default::default()
    })
}

/// Seed one policy table and one attachment, and answer their ids.
fn seed(engine: &engine::InMemoryEngine, view: TransitGatewayAttachmentView) -> (String, String) {
    let store = engine.state::<Ec2State>();
    let mut guard = store.lock();
    let policy_table_id = guard
        .insert_transit_gateway_policy_table(available_policy_table())
        .expect("the store holds the seeded policy table");
    let attachment_id = guard
        .insert_transit_gateway_attachment(view)
        .expect("the store holds the seeded attachment");
    (policy_table_id, attachment_id)
}

/// Seed one more policy table, and answer its id.
fn seed_policy_table(engine: &engine::InMemoryEngine) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_transit_gateway_policy_table(available_policy_table())
        .expect("the store holds the seeded policy table")
}

/// Seed one more attachment, and answer its id.
fn seed_attachment(engine: &engine::InMemoryEngine, view: TransitGatewayAttachmentView) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_transit_gateway_attachment(view)
        .expect("the store holds the seeded attachment")
}

/// The `State` the STORE holds for the association of `(policy_table_id, attachment_id)`, or
/// `None` when it holds no such association.
///
/// Read straight out of the store rather than through the report, so what it answers is what
/// the write left behind: only a request runs the clock-owed moves, so reading here can never
/// be the thing that takes a record away.
fn stored_association_state(
    engine: &engine::InMemoryEngine,
    policy_table_id: &str,
    attachment_id: &str,
) -> Option<String> {
    engine
        .state::<Ec2State>()
        .lock()
        .transit_gateway_policy_tables
        .get(policy_table_id)
        .and_then(|table| table.associations.get(attachment_id))
        .and_then(|association| association.view.state.clone())
}

/// How many associations the stored policy table holds right now.
fn stored_association_count(engine: &engine::InMemoryEngine, policy_table_id: &str) -> usize {
    engine
        .state::<Ec2State>()
        .lock()
        .transit_gateway_policy_tables
        .get(policy_table_id)
        .map_or(0, |table| table.associations.len())
}

/// Look again, through the report the account reads associations with, until the table holds
/// none — the removal the clock owes a disassociated association, whether or not anybody asks
/// for it.
async fn poll_until_report_is_empty(
    case: &str,
    router: &MultiServiceRouter,
    policy_table_id: &str,
) {
    let waiting_for = format!("the associations of {policy_table_id} to be reported gone");
    poll_until(case, &waiting_for, || async {
        let (status, body) = invoke(
            router,
            "GetTransitGatewayPolicyTableAssociations",
            &table_param(policy_table_id),
        )
        .await;
        status == 200 && elements(&body, "transitGatewayAttachmentId").is_empty()
    })
    .await;
}

/// Look again until the report answers `wanted` for the one association the table holds.
async fn poll_until_reported_state(
    case: &str,
    router: &MultiServiceRouter,
    policy_table_id: &str,
    wanted: &str,
) {
    let waiting_for = format!("the association of {policy_table_id} to reach {wanted}");
    poll_until(case, &waiting_for, || async {
        let (status, body) = invoke(
            router,
            "GetTransitGatewayPolicyTableAssociations",
            &table_param(policy_table_id),
        )
        .await;
        status == 200 && element(&body, "state").as_deref() == Some(wanted)
    })
    .await;
}

/// One kind of attachment, with the resource the association it belongs to describes.
struct Kind {
    /// What this row is called in a failure message.
    case: &'static str,
    /// The attachment, as the store holds it.
    view: fn() -> TransitGatewayAttachmentView,
    /// The `ResourceId` an association of this attachment reports.
    resource_id: &'static str,
    /// The `TransitGatewayAttachmentResourceType` it reports.
    resource_type: &'static str,
}

/// Every kind of attachment the store holds, so the disassociation is asserted for each
/// resource type rather than for the one kind an issue cited.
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
    ]
}

/// Disassociating the pair a request names answers the association being taken down,
/// describes the resource the attachment attaches, and leaves it in the store in the
/// transient state with the clock owing it the removal — for an attachment of ANY kind, and
/// whether the association had reached `associated` or was still `associating`.
#[tokio::test]
async fn disassociating_takes_the_named_association_down() {
    for kind in kinds() {
        for settle_first in [false, true] {
            let case = format!(
                "{} ({})",
                kind.case,
                if settle_first {
                    "the association has reached associated"
                } else {
                    "the association is still associating"
                }
            );
            let case = case.as_str();
            let (router, engine) = super::ec2_query::emulator();
            let (policy_table_id, attachment_id) = seed(&engine, (kind.view)());

            let (status, body) = invoke(
                &router,
                "AssociateTransitGatewayPolicyTable",
                &association_params(&policy_table_id, &attachment_id),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the association must succeed, got {status} with body {body}"
            );
            if settle_first {
                poll_until_reported_state(
                    case,
                    &router,
                    &policy_table_id,
                    TRANSIT_GATEWAY_ASSOCIATION_STATE_ASSOCIATED,
                )
                .await;
            }

            let (status, body) = invoke(
                &router,
                "DisassociateTransitGatewayPolicyTable",
                &association_params(&policy_table_id, &attachment_id),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with body {body}"
            );
            assert_eq!(
                element(&body, "transitGatewayPolicyTableId").as_deref(),
                Some(policy_table_id.as_str()),
                "case {case:?}: expected the policy table's own id, got {body}"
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
            // The association is answered in the TRANSIENT state of a disassociation: the
            // span is never zero, so this is a state the store really is in.
            assert_eq!(
                element(&body, "state").as_deref(),
                Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_DISASSOCIATING),
                "case {case:?}: expected the transient state of a disassociation, got {body}"
            );
            assert_eq!(
                stored_association_state(&engine, &policy_table_id, &attachment_id).as_deref(),
                Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_DISASSOCIATING),
                "case {case:?}: the store must hold the association the response reported"
            );

            // The removal the clock owed falls due on its own, without anybody asking for it,
            // and from then on the table reports no association.
            poll_until_report_is_empty(case, &router, &policy_table_id).await;
            assert_eq!(
                stored_association_count(&engine, &policy_table_id),
                0,
                "case {case:?}: the clock owed this association its removal"
            );

            // The attachment is free again: the association it no longer has is what stopped
            // it being associated.
            let (status, body) = invoke(
                &router,
                "AssociateTransitGatewayPolicyTable",
                &association_params(&policy_table_id, &attachment_id),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: a disassociated attachment must be associable again, got \
                 {status} with body {body}"
            );
            assert_eq!(
                element(&body, "state").as_deref(),
                Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_ASSOCIATING),
                "case {case:?}: the new association starts where any association starts, got \
                 {body}"
            );
        }
    }
}

/// Which ids one refusal row sends, and the code it must be refused with.
struct Refusal {
    /// What this row is called in a failure message.
    case: &'static str,
    /// The `TransitGatewayPolicyTableId` to send; `None` sends the table holding the
    /// association.
    policy_table_id: Option<&'static str>,
    /// The `TransitGatewayAttachmentId` to send, chosen out of the seeded ids.
    attachment: Attachment,
    /// The EC2 error code the request must be refused with.
    code: &'static str,
}

/// Which seeded attachment (or which id that names none) a refusal row sends.
enum Attachment {
    /// The attachment associated with the table under test.
    Associated,
    /// An attachment of the account that is associated with no policy table at all.
    Unassociated,
    /// An attachment of the account associated with ANOTHER policy table.
    Elsewhere,
    /// A literal id, well-formed or not, that names no attachment of the account.
    Literal(&'static str),
}

/// An id naming a resource the account does not hold is refused with THAT resource's own
/// code, a malformed one before an unknown one, and the policy table — the member the
/// operation names first — before the attachment; a pair the account holds no association for
/// is refused for the state it is in. None of them writes anything.
#[tokio::test]
async fn an_unresolvable_id_or_an_unassociated_pair_is_refused_and_writes_nothing() {
    // The literal ids below are well-formed EC2 ids of their kind (`<prefix>-<8 or 17 hex>`)
    // that no seeded resource has, or text that is not an id of that kind at all.
    let rows = [
        Refusal {
            case: "unknown policy table, long id form",
            policy_table_id: Some("tgw-ptb-0123456789abcdef0"),
            attachment: Attachment::Associated,
            code: INVALID_TRANSIT_GATEWAY_POLICY_TABLE_ID_NOT_FOUND,
        },
        Refusal {
            case: "unknown policy table, short id form",
            policy_table_id: Some("tgw-ptb-01234567"),
            attachment: Attachment::Associated,
            code: INVALID_TRANSIT_GATEWAY_POLICY_TABLE_ID_NOT_FOUND,
        },
        Refusal {
            case: "policy table id that is not an id of that kind",
            policy_table_id: Some("tgw-ptb-not-hex"),
            attachment: Attachment::Associated,
            code: INVALID_TRANSIT_GATEWAY_POLICY_TABLE_ID_MALFORMED,
        },
        Refusal {
            case: "policy table id of another kind of resource",
            policy_table_id: Some("tgw-rtb-0123456789abcdef0"),
            attachment: Attachment::Associated,
            code: INVALID_TRANSIT_GATEWAY_POLICY_TABLE_ID_MALFORMED,
        },
        Refusal {
            case: "unknown attachment",
            policy_table_id: None,
            attachment: Attachment::Literal("tgw-attach-0123456789abcdef0"),
            code: INVALID_TRANSIT_GATEWAY_ATTACHMENT_ID_NOT_FOUND,
        },
        Refusal {
            case: "attachment id that is not an id of that kind",
            policy_table_id: None,
            attachment: Attachment::Literal("tgw-attach-not-hex"),
            code: INVALID_TRANSIT_GATEWAY_ATTACHMENT_ID_MALFORMED,
        },
        Refusal {
            case: "neither resource exists: the policy table is reported first",
            policy_table_id: Some("tgw-ptb-0123456789abcdef0"),
            attachment: Attachment::Literal("tgw-attach-0123456789abcdef0"),
            code: INVALID_TRANSIT_GATEWAY_POLICY_TABLE_ID_NOT_FOUND,
        },
        Refusal {
            case: "an attachment this table holds no association for",
            policy_table_id: None,
            attachment: Attachment::Unassociated,
            code: INCORRECT_STATE,
        },
        Refusal {
            case: "an attachment associated with another policy table",
            policy_table_id: None,
            attachment: Attachment::Elsewhere,
            code: INCORRECT_STATE,
        },
    ];

    let (router, engine) = super::ec2_query::emulator();
    let (policy_table_id, associated) = seed(&engine, vpc_attachment("vpc-0123456789abcdef0"));
    let other_table = seed_policy_table(&engine);
    let elsewhere = seed_attachment(&engine, vpc_attachment("vpc-0123456789abcdef1"));
    let unassociated = seed_attachment(&engine, vpc_attachment("vpc-0123456789abcdef2"));
    for (table, attachment) in [(&policy_table_id, &associated), (&other_table, &elsewhere)] {
        let (status, body) = invoke(
            &router,
            "AssociateTransitGatewayPolicyTable",
            &association_params(table, attachment),
        )
        .await;
        assert_eq!(
            status, 200,
            "seeding the association of {attachment}: expected HTTP 200, got {status} with \
             body {body}"
        );
    }

    for row in rows {
        let case = row.case;
        let attachment_id = match row.attachment {
            Attachment::Associated => associated.as_str(),
            Attachment::Unassociated => unassociated.as_str(),
            Attachment::Elsewhere => elsewhere.as_str(),
            Attachment::Literal(id) => id,
        };
        let params = association_params(
            row.policy_table_id.unwrap_or(&policy_table_id),
            attachment_id,
        );

        let (status, body) =
            invoke(&router, "DisassociateTransitGatewayPolicyTable", &params).await;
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
        if row.code == INCORRECT_STATE {
            // The sentence names the pair THE REQUEST named, so a caller can tell which of
            // its two ids it has to change.
            let message = error_message(&body);
            assert!(
                message.contains(attachment_id) && message.contains(policy_table_id.as_str()),
                "case {case:?}: the refusal must name the attachment and the policy table, \
                 got {message:?}"
            );
        }

        // Nothing is written: each association the account holds is still held, and neither
        // has been put into the state of a disassociation.
        for (table, attachment) in [(&policy_table_id, &associated), (&other_table, &elsewhere)] {
            let held = stored_association_state(&engine, table, attachment);
            assert!(
                held.as_deref() == Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_ASSOCIATING)
                    || held.as_deref() == Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_ASSOCIATED),
                "case {case:?}: the association of {attachment} with {table} must be left as \
                 it was, got {held:?}"
            );
        }
        assert_eq!(
            stored_association_count(&engine, &policy_table_id),
            1,
            "case {case:?}: a refused disassociation must write nothing"
        );
    }
}

/// A dry run of a request that WOULD have succeeded performs nothing: the association is left
/// exactly as it was, and the disassociation that follows is the one that takes it down.
#[tokio::test]
async fn a_dry_run_disassociates_nothing() {
    let case = "dry run";
    let (router, engine) = super::ec2_query::emulator();
    let (policy_table_id, attachment_id) = seed(&engine, vpc_attachment("vpc-0123456789abcdef0"));
    let (status, body) = invoke(
        &router,
        "AssociateTransitGatewayPolicyTable",
        &association_params(&policy_table_id, &attachment_id),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the association must succeed, got {status} with body {body}"
    );

    let mut dry_run = association_params(&policy_table_id, &attachment_id);
    dry_run.push(("DryRun".to_string(), "true".to_string()));
    let (status, body) = invoke(
        &router,
        "DisassociateTransitGatewayPolicyTable",
        &dry_run,
    )
    .await;
    assert_eq!(
        status, DRY_RUN_STATUS,
        "case {case:?}: expected HTTP {DRY_RUN_STATUS}, got {status} with body {body}"
    );
    let held = stored_association_state(&engine, &policy_table_id, &attachment_id);
    assert!(
        held.as_deref() == Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_ASSOCIATING)
            || held.as_deref() == Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_ASSOCIATED),
        "case {case:?}: a dry run must leave the association as it was, got {held:?}"
    );

    let (status, body) = invoke(
        &router,
        "DisassociateTransitGatewayPolicyTable",
        &association_params(&policy_table_id, &attachment_id),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a disassociation after a dry run must succeed, got {status} with body \
         {body}"
    );
    assert_eq!(
        element(&body, "state").as_deref(),
        Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_DISASSOCIATING),
        "case {case:?}: expected the transient state of a disassociation, got {body}"
    );
}

/// A repeat of a disassociation already under way is answered AS IT STANDS — nothing is
/// written twice — and the removal the first call owed still happens.
#[tokio::test]
async fn a_repeated_disassociation_is_answered_as_it_stands() {
    let case = "a disassociation asked for twice";
    let (router, engine) = super::ec2_query::emulator();
    let (policy_table_id, attachment_id) = seed(&engine, vpc_attachment("vpc-0123456789abcdef0"));
    let (status, body) = invoke(
        &router,
        "AssociateTransitGatewayPolicyTable",
        &association_params(&policy_table_id, &attachment_id),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the association must succeed, got {status} with body {body}"
    );

    for attempt in 1..=2 {
        let (status, body) = invoke(
            &router,
            "DisassociateTransitGatewayPolicyTable",
            &association_params(&policy_table_id, &attachment_id),
        )
        .await;
        // The second call may land either side of the removal the first one owed: while the
        // record is still there it is answered as it stands, and once the clock has taken it
        // away the pair holds no association any more. Both are the rule; what neither is, is
        // a 501 or a 500.
        assert!(
            (status == 200
                && element(&body, "state").as_deref()
                    == Some(TRANSIT_GATEWAY_ASSOCIATION_STATE_DISASSOCIATING))
                || (attempt == 2 && status == 400 && error_code(&body) == INCORRECT_STATE),
            "case {case:?}: attempt {attempt} must be answered as the store stands, got \
             {status} with body {body}"
        );
    }

    poll_until_report_is_empty(case, &router, &policy_table_id).await;

    // The policy table refused its delete while an association was still in force; with the
    // association gone, the delete is admitted.
    let (status, body) = invoke(
        &router,
        "DeleteTransitGatewayPolicyTable",
        &table_param(&policy_table_id),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a table whose associations are gone must be deletable, got {status} \
         with body {body}"
    );
}
