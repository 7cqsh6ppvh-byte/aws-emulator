// SPDX-License-Identifier: CC0-1.0

//! What a transit gateway's options report about VPC Encryption Control, driven over the wire
//! the service speaks (`ec2Query`, an `application/x-www-form-urlencoded` POST answered with
//! XML; README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: a member that reports the CURRENT state of a resource's feature is
//! always reported, at the state the resource is in — so `TransitGatewayOptions$EncryptionSupport`
//! carries an `encryptionState` out of the modelled `EncryptionStateValue` catalog on every
//! reader of a gateway record, and a gateway no modification has turned encryption on for
//! reports the catalog's `disabled` rather than no member at all.
//!
//! The rows span what that generalises over: the option shape the gateway was created with
//! (bare, CIDR blocks of both families, the default route-table roles disabled, multicast and
//! the other flags turned around, described and tagged) and which reader is asked
//! (`CreateTransitGateway`'s own answer, `DescribeTransitGateways` scoped to the gateway and
//! unscoped, `DeleteTransitGateway`'s answer). The second suite is the other half of the same
//! rule: once a modification has moved the state, every one of those readers reports the state
//! the gateway has reached rather than the one a fresh gateway is in.

use std::time::Duration;

use ec2::ops::types::ENCRYPTION_STATE_VALUE_VALUES;
use ec2::state::{
    ENCRYPTION_STATE_DISABLED, ENCRYPTION_STATE_ENABLED, ENCRYPTION_STATE_ENABLING, OPTION_ENABLE,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::call;
use super::wire::{Param, child, child_text, document, param};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// Long enough past the span a clock-owed move takes that it is certainly overdue: the deadline
/// the polls below give up at. Generous, because what is under test is the state a resource
/// SETTLES in rather than how fast it gets there.
const MOVE_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll below waits between two looks at a gateway.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One `action` call signed for the Region above, requiring HTTP 200, as the body it answered.
async fn invoke_ok(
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

/// The `encryptionState` and `stateMessage` the gateway reported in `body` carries inside
/// `options/encryptionSupport`, or `None` for the member it does not carry at all.
///
/// Read through the document rather than by substring, so the state is taken from inside the
/// gateway's own `<options>` — a value of the same name elsewhere in the response is never
/// mistaken for it — and a missing `<encryptionSupport>` is told apart from an empty one.
fn reported_encryption(case: &str, body: &str) -> (Option<String>, Option<String>) {
    let parsed = document(case, body);
    let gateway = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "transitGatewayId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no transit gateway (no <transitGatewayId>) in {body}"));
    let options = child(gateway, "options")
        .unwrap_or_else(|| panic!("case {case:?}: the reported gateway must carry <options>: {body}"));
    let Some(support) = child(options, "encryptionSupport") else {
        return (None, None);
    };
    (
        child_text(support, "encryptionState"),
        child_text(support, "stateMessage"),
    )
}

/// The `encryptionState` the gateway reported in `body` carries, requiring the member to be
/// there at all and to be a member of the modelled `EncryptionStateValue` catalog
/// (`smithy_query(query="shape",shape="EncryptionStateValue")`, re-exported as
/// [`ENCRYPTION_STATE_VALUE_VALUES`]).
fn encryption_state(case: &str, body: &str) -> String {
    let (state, message) = reported_encryption(case, body);
    let state = state.unwrap_or_else(|| {
        panic!(
            "case {case:?}: options must carry an encryptionSupport/encryptionState, got {body}"
        )
    });
    assert!(
        ENCRYPTION_STATE_VALUE_VALUES.contains(&state.as_str()),
        "case {case:?}: expected an EncryptionStateValue out of {ENCRYPTION_STATE_VALUE_VALUES:?}, \
         got {state:?} in {body}"
    );
    assert!(
        message.is_none(),
        "case {case:?}: a gateway whose encryption state nothing has gone wrong with reports no \
         stateMessage, got {message:?} in {body}"
    );
    state
}

/// One transit gateway created with `params`, as `(its id, the state its own answer reported)`.
async fn create(case: &str, router: &MultiServiceRouter, params: &[Param]) -> (String, String) {
    let body = invoke_ok(case, router, "CreateTransitGateway", params).await;
    let id = child_text(
        document(case, &body)
            .descendants()
            .find(|node| node.is_element() && child(*node, "transitGatewayId").is_some())
            .unwrap_or_else(|| panic!("case {case:?}: the create must report the gateway: {body}")),
        "transitGatewayId",
    )
    .unwrap_or_else(|| panic!("case {case:?}: the create must report the id it minted: {body}"));
    let state = encryption_state(case, &body);
    (id, state)
}

/// The `encryptionState` `DescribeTransitGateways` reports for `transit_gateway_id`.
async fn described_state(case: &str, router: &MultiServiceRouter, transit_gateway_id: &str) -> String {
    let body = invoke_ok(
        case,
        router,
        "DescribeTransitGateways",
        &[param("TransitGatewayIds.1", transit_gateway_id)],
    )
    .await;
    encryption_state(case, &body)
}

/// One `ModifyTransitGateway` carrying `Options.EncryptionSupport=<asked>`, as the
/// `encryptionState` its own answer reported.
async fn modify_encryption(
    case: &str,
    router: &MultiServiceRouter,
    transit_gateway_id: &str,
    asked: &str,
) -> String {
    let body = invoke_ok(
        case,
        router,
        "ModifyTransitGateway",
        &[
            param("TransitGatewayId", transit_gateway_id),
            param("Options.EncryptionSupport", asked),
        ],
    )
    .await;
    encryption_state(case, &body)
}

/// Look again until `transit_gateway_id` reports `wanted`, or a generous deadline passes.
///
/// The CONDITION is what is waited for, never a span of the clock, so nothing here depends on
/// how fast the host applies a move the clock owes.
async fn poll_until_encryption(
    case: &str,
    router: &MultiServiceRouter,
    transit_gateway_id: &str,
    wanted: &str,
) {
    let deadline = tokio::time::Instant::now() + MOVE_DEADLINE;
    loop {
        let state = described_state(case, router, transit_gateway_id).await;
        if state == wanted {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "case {case:?}: {transit_gateway_id} must reach {wanted:?}, and it reported {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row of the create table: how the gateway was created.
struct Row {
    case: &'static str,
    /// The create's own form fields, so no two rows store the same gateway.
    created_with: &'static [(&'static str, &'static str)],
}

/// Every reader of a gateway no modification has touched reports `encryptionSupport` with the
/// `disabled` state, whatever option shape the create asked for.
#[tokio::test]
async fn every_reader_reports_a_fresh_gateways_encryption_as_disabled() {
    let rows = [
        Row {
            case: "a bare gateway",
            created_with: &[],
        },
        Row {
            case: "a gateway carrying CIDR blocks of both families",
            created_with: &[
                ("Options.TransitGatewayCidrBlocks.1", "10.20.0.0/24"),
                ("Options.TransitGatewayCidrBlocks.2", "2001:db8:1234::/64"),
            ],
        },
        Row {
            case: "a gateway with both default route-table roles disabled",
            created_with: &[
                ("Options.DefaultRouteTableAssociation", "disable"),
                ("Options.DefaultRouteTablePropagation", "disable"),
            ],
        },
        Row {
            case: "a gateway with the other option flags turned around",
            created_with: &[
                ("Options.AutoAcceptSharedAttachments", "enable"),
                ("Options.MulticastSupport", "enable"),
                ("Options.DnsSupport", "disable"),
                ("Options.VpnEcmpSupport", "disable"),
                ("Options.SecurityGroupReferencingSupport", "enable"),
                ("Options.AmazonSideAsn", "64513"),
            ],
        },
        Row {
            case: "a described and tagged gateway",
            created_with: &[
                ("Description", "the gateway a policy check reads"),
                ("TagSpecification.1.ResourceType", "transit-gateway"),
                ("TagSpecification.1.Tag.1.Key", "Tier"),
                ("TagSpecification.1.Tag.1.Value", "encryption"),
            ],
        },
    ];

    let (router, _engine) = super::ec2_query::emulator();
    let mut created: Vec<String> = Vec::new();
    for Row { case, created_with } in &rows {
        let params: Vec<Param> = created_with
            .iter()
            .map(|(name, value)| param(name, value))
            .collect();

        // The create's OWN answer, which is what a client that reads the state off the call it
        // made sees.
        let (gateway, state) = create(case, &router, &params).await;
        assert_eq!(
            state, ENCRYPTION_STATE_DISABLED,
            "case {case:?}: the create must report {ENCRYPTION_STATE_DISABLED:?} for a gateway \
             nothing has enabled encryption on, got {state:?}"
        );

        // The describe that reads the same record back, scoped to the gateway.
        let described = described_state(case, &router, &gateway).await;
        assert_eq!(
            described, ENCRYPTION_STATE_DISABLED,
            "case {case:?}: the describe of {gateway} must report {ENCRYPTION_STATE_DISABLED:?}, \
             got {described:?}"
        );
        created.push(gateway);
    }

    // The UNSCOPED describe: every gateway of the account reports the member, so the report is
    // not a property of naming one id.
    let case = "every gateway of the account, unscoped";
    let body = invoke_ok(case, &router, "DescribeTransitGateways", &[]).await;
    let parsed = document(case, &body);
    let reported: Vec<(String, Option<String>)> = parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "transitGatewayId").is_some())
        .map(|node| {
            let id = child_text(node, "transitGatewayId").unwrap_or_default();
            let state = child(node, "options")
                .and_then(|options| child(options, "encryptionSupport"))
                .and_then(|support| child_text(support, "encryptionState"));
            (id, state)
        })
        .collect();
    for gateway in &created {
        let found = reported
            .iter()
            .find(|(id, _)| id == gateway)
            .unwrap_or_else(|| panic!("case {case:?}: {gateway} must be reported, got {reported:?}"));
        assert_eq!(
            found.1.as_deref(),
            Some(ENCRYPTION_STATE_DISABLED),
            "case {case:?}: {gateway} must report {ENCRYPTION_STATE_DISABLED:?} in the unscoped \
             report, got {:?}",
            found.1
        );
    }

    // The delete's answer is a reader of the same record: "information about the deleted transit
    // gateway" carries the options block too.
    for gateway in &created {
        let case = "the answer of a delete";
        let body = invoke_ok(
            case,
            &router,
            "DeleteTransitGateway",
            &[param("TransitGatewayId", gateway)],
        )
        .await;
        let state = encryption_state(case, &body);
        assert_eq!(
            state, ENCRYPTION_STATE_DISABLED,
            "case {case:?}: the delete of {gateway} must report \
             {ENCRYPTION_STATE_DISABLED:?}, got {state:?}"
        );
    }
}

/// Every one of those readers reports the state the gateway is IN rather than the fresh
/// gateway's state: once a modification has turned encryption on, the scoped describe, the
/// unscoped describe and the delete's own answer all report the state it has reached.
///
/// Which way the modification walks the state through the catalog is the modification's own
/// rule, covered by the `ModifyTransitGateway` suite; what this pins is that no reader answers a
/// state of its own.
#[tokio::test]
async fn every_reader_reports_the_state_a_modification_left_the_gateway_in() {
    let case = "a gateway whose encryption a modification turned on";
    let (router, _engine) = super::ec2_query::emulator();
    let (gateway, created) = create(case, &router, &[]).await;
    assert_eq!(
        created, ENCRYPTION_STATE_DISABLED,
        "case {case:?}: a fresh gateway starts {ENCRYPTION_STATE_DISABLED:?}, got {created:?}"
    );

    // `enable` asks for the END state, so the gateway answers the transient member of the
    // catalog and the clock owes it the terminal one.
    let asked = modify_encryption(case, &router, &gateway, OPTION_ENABLE).await;
    assert_eq!(
        asked, ENCRYPTION_STATE_ENABLING,
        "case {case:?}: an enable must answer {ENCRYPTION_STATE_ENABLING:?}, got {asked:?}"
    );
    poll_until_encryption(case, &router, &gateway, ENCRYPTION_STATE_ENABLED).await;

    // The unscoped describe reads the same record: the state belongs to the gateway, not to the
    // request that named it.
    let body = invoke_ok(case, &router, "DescribeTransitGateways", &[]).await;
    let unscoped = encryption_state(case, &body);
    assert_eq!(
        unscoped, ENCRYPTION_STATE_ENABLED,
        "case {case:?}: the unscoped report of {gateway} must carry \
         {ENCRYPTION_STATE_ENABLED:?}, got {unscoped:?}"
    );

    // And so does the delete's answer, which is why the member can never be the fresh
    // gateway's state written out again.
    let body = invoke_ok(
        case,
        &router,
        "DeleteTransitGateway",
        &[param("TransitGatewayId", &gateway)],
    )
    .await;
    let deleted = encryption_state(case, &body);
    assert_eq!(
        deleted, ENCRYPTION_STATE_ENABLED,
        "case {case:?}: the delete of {gateway} must carry the state it had reached, got \
         {deleted:?}"
    );
}
