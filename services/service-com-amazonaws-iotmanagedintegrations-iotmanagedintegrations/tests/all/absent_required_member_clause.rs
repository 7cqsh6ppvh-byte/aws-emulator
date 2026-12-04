// SPDX-License-Identifier: CC0-1.0

//! What the `ValidationException` for a `@required` member the request did not carry states
//! about the value it did not carry, over the real restJson1 request path
//! (`MultiServiceRouter::dispatch`).
//!
//! RULE: this service's requirement clause carries NO value token between `Value` and `at`,
//! whichever constraint the request broke — so a `@required` member that was absent is
//! stated `Value at '<member path>' failed to satisfy constraint: Member must not be null`,
//! with nothing standing in for the value the request never sent, exactly as a member whose
//! value a constraint rejected is stated without the value it did send.
//!
//! The recorded refusal the rule was derived from is the first row below
//! (`SendManagedThingCommand`'s `endpoints`); the rest span what the rule generalises over:
//! nine absent members on eight operations, with targets that are a list, an enum and a
//! string, a member the model marks `@sensitive`, a member the model already names in
//! lowerCamel, a member nested inside a list element's structure, and operations that are
//! implemented as well as ones still scaffolded. The last test pins the rule across the two
//! classes on ONE member: absent and out-of-set are told apart by the REQUIREMENT they
//! state, never by a value token one of them carries.

use serde_json::{json, Value};
use crate::enum_value_set_rendering::{call, emulator, refusal_message, Reply};

/// The requirement the framework words this constraint class with.
const ABSENT_MEMBER_REQUIREMENT: &str = "Member must not be null";

/// A value no enum of this service declares.
const OUTSIDE_EVERY_VALUE_SET: &str = "NOT_A_REAL_VALUE";

/// A `DeliveryDestinationArn` inside the member's `@length` 20..2048 and its pattern
/// (`smithy_query(query="operation",operation="CreateDestination")`), so the only fault the
/// row carries is the absent member it is about.
const DELIVERY_DESTINATION_ARN: &str = "arn:aws:kinesis:us-east-1:123456789012:stream/events-one";

/// One refused request: what is sent, and the member whose absence the clause must state.
struct Row {
    /// The case label every assertion names.
    case: &'static str,
    method: &'static str,
    path: &'static str,
    /// The request body, carrying every OTHER required member so the refusal holds one
    /// clause.
    body: Option<Value>,
    /// The member path the clause names, in lowerCamel as the wire names it.
    member_path: &'static str,
}

/// The whole sentence a refusal of one absent member must carry.
fn expected_sentence(member_path: &str) -> String {
    format!(
        "1 validation error detected: Value at '{member_path}' failed to satisfy constraint: \
         {ABSENT_MEMBER_REQUIREMENT}"
    )
}

/// Assert `reply` is the modelled 400 `ValidationException` and hand back its prose.
fn refusal(reply: &Reply, case: &str) -> String {
    assert_eq!(
        (reply.status, reply.error_type.as_deref()),
        (400, Some("ValidationException")),
        "case {case:?}: expected 400 ValidationException, got {} {:?}",
        reply.status,
        reply.body
    );
    refusal_message(reply, case)
}

/// RULE (see the module docs): an absent `@required` member is stated with the member path
/// and the requirement and no value token at all.
#[tokio::test]
async fn an_absent_required_member_is_stated_without_a_value_token() {
    let router = emulator();

    let rows = vec![
        // The recorded refusal: a `@required` LIST member, on an operation whose resource is
        // named by a URI label.
        Row {
            case: "SendManagedThingCommand/endpoints (the recorded refusal)",
            method: "POST",
            path: "/managed-things-command/managedthing1",
            body: Some(json!({})),
            member_path: "endpoints",
        },
        // A `@required` ENUM member: the class is about the member being absent, not about
        // what it targets, so no value set is stated either.
        Row {
            case: "SendConnectorEvent/operation (an enum-typed member)",
            method: "POST",
            path: "/connector-event/connector-one",
            body: Some(json!({})),
            member_path: "operation",
        },
        // Another enum-typed member, on an implemented operation, with every other required
        // member present.
        Row {
            case: "CreateManagedThing/authenticationMaterialType",
            method: "POST",
            path: "/managed-things",
            body: Some(json!({
                "Role": "DEVICE",
                "AuthenticationMaterial": "qr:0000000000",
            })),
            member_path: "authenticationMaterialType",
        },
        // A member the model marks `@sensitive`: a clause that interpolated anything for the
        // value would be publishing it.
        Row {
            case: "CreateManagedThing/authenticationMaterial (a @sensitive member)",
            method: "POST",
            path: "/managed-things",
            body: Some(json!({
                "Role": "DEVICE",
                "AuthenticationMaterialType": "ZWAVE_QR_BAR_CODE",
            })),
            member_path: "authenticationMaterial",
        },
        Row {
            case: "CreateNotificationConfiguration/eventType",
            method: "POST",
            path: "/notification-configurations",
            body: Some(json!({"DestinationName": "destination-one"})),
            member_path: "eventType",
        },
        Row {
            case: "CreateEventLogConfiguration/eventLogLevel",
            method: "POST",
            path: "/event-log-configurations",
            body: Some(json!({"ResourceType": "*"})),
            member_path: "eventLogLevel",
        },
        // A member the model already declares in lowerCamel: the path is the wire name
        // whatever casing the model wrote it in.
        Row {
            case: "PutDefaultEncryptionConfiguration/encryptionType",
            method: "POST",
            path: "/configuration/account/encryption",
            body: Some(json!({})),
            member_path: "encryptionType",
        },
        // A `@required` STRING member, on a PUT.
        Row {
            case: "RegisterAccountAssociation/deviceDiscoveryId (a string member)",
            method: "PUT",
            path: "/managed-thing-associations/register",
            body: Some(json!({
                "ManagedThingId": "managedthing1",
                "AccountAssociationId": "accountassociation1",
            })),
            member_path: "deviceDiscoveryId",
        },
        // An operation that is still a scaffold: a constraint is a property of the input
        // shape, so the refusal does not wait for a handler to exist.
        Row {
            case: "CreateDestination/roleArn (a scaffolded operation)",
            method: "POST",
            path: "/destinations",
            body: Some(json!({
                "DeliveryDestinationArn": DELIVERY_DESTINATION_ARN,
                "DeliveryDestinationType": "KINESIS",
                "Name": "destination-one",
            })),
            member_path: "roleArn",
        },
    ];

    for row in &rows {
        let case = row.case;
        let reply = call(&router, row.method, row.path, row.body.clone()).await;
        let message = refusal(&reply, case);
        let expected = expected_sentence(row.member_path);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert!(
            !message.contains("null at '"),
            "case {case:?}: no value token may stand in for the absent value, got {message:?}"
        );
    }
}

/// RULE (the same rule, reached through a member nested inside a list element's structure):
/// the clause names the absent member and the requirement, and still carries no value token.
#[tokio::test]
async fn an_absent_member_nested_in_a_list_element_carries_no_value_token() {
    let router = emulator();

    // `CommandEndpoint` requires `endpointId` and `capabilities`
    // (`smithy_query(query="shape",shape="CommandEndpoint")`); the element below carries the
    // second and not the first.
    let case = "SendManagedThingCommand/endpoints element without endpointId";
    let reply = call(
        &router,
        "POST",
        "/managed-things-command/managedthing1",
        Some(json!({
            "Endpoints": [{
                "capabilities": [{
                    "id": "matter.OnOff@1.0",
                    "name": "OnOff",
                    "version": "1",
                    "actions": [{"name": "On", "ref": "matter.OnOff"}],
                }],
            }],
        })),
    )
    .await;

    let message = refusal(&reply, case);
    assert!(
        message.starts_with("1 validation error detected: Value at '"),
        "case {case:?}: expected one clause opening with no value token, got {message:?}"
    );
    assert!(
        message.contains("endpointId") && message.contains(ABSENT_MEMBER_REQUIREMENT),
        "case {case:?}: the clause must name the absent member and restate \
         {ABSENT_MEMBER_REQUIREMENT:?}, got {message:?}"
    );
    assert!(
        !message.contains("null at '"),
        "case {case:?}: no value token may stand in for the absent value, got {message:?}"
    );
}

/// RULE (across the two classes on ONE member): an absent member and a value outside its
/// enum's value set are both stated for `operation`, told apart by the requirement alone —
/// neither clause carries a value token, whatever the request sent.
#[tokio::test]
async fn absent_and_out_of_set_differ_only_in_the_requirement() {
    let router = emulator();

    // The enum's admitted values in the order this service lists them, pinned by
    // `tests/all/enum_value_set_listing.rs`.
    let listed = "DEVICE_DISCOVERY, DEVICE_EVENT, DEVICE_COMMAND_REQUEST, DEVICE_COMMAND_RESPONSE";

    // A value outside the set, a declared value in the wrong case, and the empty string: the
    // clause is the same sentence for each, because it reads nothing of the value.
    for rejected in [OUTSIDE_EVERY_VALUE_SET, "device_event", ""] {
        let case = format!("SendConnectorEvent/operation = {rejected:?}");
        let reply = call(
            &router,
            "POST",
            "/connector-event/connector-one",
            Some(json!({"Operation": rejected})),
        )
        .await;
        let message = refusal(&reply, &case);
        let expected = format!(
            "1 validation error detected: Value at 'operation' failed to satisfy constraint: \
             Member must satisfy enum value set: [{listed}]"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }

    let case = "SendConnectorEvent/operation absent";
    let reply = call(
        &router,
        "POST",
        "/connector-event/connector-one",
        Some(json!({"UserId": "user1"})),
    )
    .await;
    let message = refusal(&reply, case);
    let expected = expected_sentence("operation");
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
    assert!(
        !message.contains(listed),
        "case {case:?}: an absent member states no value set, got {message:?}"
    );
}
