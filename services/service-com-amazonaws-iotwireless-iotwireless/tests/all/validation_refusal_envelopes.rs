// SPDX-License-Identifier: CC0-1.0

//! How this service answers a request its front door refused before any handler ran, end to
//! end over HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch` with a
//! signed `http::Request` — so what is asserted is what an SDK client sees, not a handler
//! return value.
//!
//! The rules under test, each asserted over a SET of inputs rather than one recorded request:
//!
//! * a refused value is reported in AWS's constraint envelope, `1 validation error detected:
//!   Value['<value>'] at '<member path>' failed to satisfy constraint: <requirement>`, whose
//!   only request-derived parts are the member path and — on the stack that quotes it — the
//!   value; the requirement (the accepted value set and its order, the numeric limit, the
//!   expression) is the service's own fixed text;
//! * two stacks front this service, and a refusal is answered in the envelope of the one that
//!   fronts the resource tree it addressed: an operation on the LoRaWAN data-transfer plane
//!   (the multicast-group and FUOTA-task trees) in the generic envelope (the value quoted, the
//!   text in `message`), every other operation in the modelled `ValidationException` (the
//!   submitted value withheld, the text in the `Message` member the model declares);
//! * an enumerated type's admissible values are listed in the order the service's own front
//!   door lists them, which is neither the model's declaration order nor sorted;
//! * only a refusal the framework rendered is restated: a success and an error a handler
//!   returned reach the caller as their renderer wrote them.
//!
//! The wire harness is the one the destination/device suite already has: `tests/all/*.rs` are
//! modules of ONE test target, so `router`, `call` and `error_code` are shared from there
//! rather than copied.

use http::{Method, StatusCode};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::destination_and_wireless_device_lifecycle::{call, error_code, router};

/// The member a refusal the framework rendered reaches the caller in on the generic stack.
const RENDERED_MEMBER: &str = "message";

/// The member the modelled error shape declares, which the other stack reports its text in.
/// Source: `smithy_query(query="shape", shape="ValidationException")` — one member,
/// `Message`, with no `@jsonName`.
const MODELLED_MEMBER: &str = "Message";

/// The error code both stacks answer a constraint refusal with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// `ExpressionType`'s admissible values as the service states them, in the order it states
/// them — recorded behaviour, and a wider set than the shipped model's enum declares.
const STATED_EXPRESSION_TYPES: &str = "[RuleName, MqttTopic, SnsTopic]";

/// `LogLevel`'s admissible values as the service states them, in the order it states them.
const STATED_LOG_LEVELS: &str = "[ERROR, INFO, DISABLED]";

/// `SupportedRfRegion`'s admissible values as the service states them, in the order it states
/// them.
const STATED_RF_REGIONS: &str = "[CN470, EU433, AU915, EU868, AS923-1, AS923-2, CN779, AS923-3, \
                                 AS923-4, KR920, IN865, RU864, US915]";

/// `DlClass`'s admissible values as the service states them, in the order it states them.
const STATED_DL_CLASSES: &str = "[ClassB, ClassC]";

/// `LoRaWANGateway$GatewayEui`'s expression, as the model writes it.
/// Source: `smithy_query(query="shape", shape="LoRaWANGateway")`.
const GATEWAY_EUI_PATTERN: &str =
    r"^(([0-9A-Fa-f]{2}-){7}|([0-9A-Fa-f]{2}:){7}|([0-9A-Fa-f]{2}\s){7}|([0-9A-Fa-f]{2}){7})([0-9A-Fa-f]{2})$";

/// The same expression as the service ADVERTISES it: the model's text without the
/// whole-value `^`…`$` pair Smithy wraps an expression in.
const ADVERTISED_GATEWAY_EUI_PATTERN: &str =
    r"(([0-9A-Fa-f]{2}-){7}|([0-9A-Fa-f]{2}:){7}|([0-9A-Fa-f]{2}\s){7}|([0-9A-Fa-f]{2}){7})([0-9A-Fa-f]{2})";

/// `LoRaWANDeviceProfile$MaxEirp`'s ceiling as the SERVICE enforces it, which is below the
/// `@range` 0..36 the model declares (`smithy_query(query="shape",
/// shape="LoRaWANDeviceProfile")`): a recorded refusal of a value above the limit quotes 15.
const DEVICE_PROFILE_MAX_EIRP: i64 = 15;

/// The model's own declared maximum for that member, which a value above reaches the
/// boundary validator with.
const DEVICE_PROFILE_MODELLED_MAX_EIRP: i64 = 36;
const DEVICE_PROFILE_MIN_EIRP: i64 = 0;

/// `LoRaWANGateway$MaxEirp`'s published ceiling, a FLOAT member.
/// Source: `smithy_query(query="shape", shape="LoRaWANGateway")` — `@range` 0..30.
const GATEWAY_MAX_EIRP: i64 = 30;

/// `MaxResults`' published ceiling on `ListMulticastGroups`.
/// Source: `smithy_query(query="operation", operation="ListMulticastGroups")` — `@range`
/// 0..250.
const LIST_MAX_RESULTS: i64 = 250;

/// `CreateFuotaTask`'s two `@required` firmware members and their published length floors.
/// Source: `smithy_query(query="operation", operation="CreateFuotaTask")` —
/// `FirmwareUpdateRole` `@length` 1..2048 and `FirmwareUpdateImage` `@length` 1..4096.
const FIRMWARE_MEMBER_MIN_LENGTH: i64 = 1;

/// `RedundancyPercent`'s published ceiling on a FUOTA task.
/// Source: `smithy_query(query="operation", operation="CreateFuotaTask")` — `@range` 0..100.
const REDUNDANCY_PERCENT_MAX: i64 = 100;
const REDUNDANCY_PERCENT_MIN: i64 = 0;

/// `FileDescriptor`'s expression, as the model writes it.
/// Source: `smithy_query(query="operation", operation="CreateFuotaTask")` — the `Descriptor`
/// member's `@pattern`.
const FILE_DESCRIPTOR_PATTERN: &str =
    "^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$";

/// `DestinationName`'s expression as the service advertises it, without the whole-value
/// anchors. Source: `smithy_query(query="shape", shape="DestinationName")` — `@pattern`
/// `^[a-zA-Z0-9-_]+$`.
const ADVERTISED_DESTINATION_NAME_PATTERN: &str = "[a-zA-Z0-9-_]+";

/// `DestinationName`'s expression as the MODEL writes it.
const DESTINATION_NAME_PATTERN: &str = "^[a-zA-Z0-9-_]+$";

/// `ClientRequestToken`'s expression as the model writes it — the one expression BOTH stacks
/// of this service carry, since every create declares the member.
/// Source: `smithy_query(query="shape", shape="ClientRequestToken")`.
const CLIENT_REQUEST_TOKEN_PATTERN: &str = "^[a-zA-Z0-9-_]+$";

/// The same expression as the service advertises it, without the whole-value anchors.
const ADVERTISED_CLIENT_REQUEST_TOKEN_PATTERN: &str = "[a-zA-Z0-9-_]+";

/// A firmware image URI the model's `FirmwareUpdateImage` accepts.
const FIRMWARE_IMAGE: &str = "s3://iotwireless-firmware/image.bin";

/// A firmware update role the model's `FirmwareUpdateRole` accepts.
const FIRMWARE_ROLE: &str = "arn:aws:iam::000000000000:role/iotwireless-fuota";

/// AWS's envelope over the one clause of a refusal that broke one constraint.
fn envelope(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The clause the stack that WITHHOLDS the submitted value states.
fn withheld(member_path: &str, requirement: &str) -> String {
    envelope(&format!(
        "Value at '{member_path}' failed to satisfy constraint: {requirement}"
    ))
}

/// The clause the stack that QUOTES the submitted value states.
fn quoted(value: &str, member_path: &str, requirement: &str) -> String {
    envelope(&format!(
        "Value '{value}' at '{member_path}' failed to satisfy constraint: {requirement}"
    ))
}

/// The requirement a value outside an enumerated set broke.
fn enum_value_set(stated: &str) -> String {
    format!("Member must satisfy enum value set: {stated}")
}

/// The requirement a value above a numeric ceiling broke.
fn at_most(bound: i64) -> String {
    format!("Member must have value less than or equal to {bound}")
}

/// The requirement a value below a numeric floor broke.
fn at_least(bound: i64) -> String {
    format!("Member must have value greater than or equal to {bound}")
}

/// The requirement a value shorter than a `@length` floor broke.
fn at_least_length(bound: i64) -> String {
    format!("Member must have length greater than or equal to {bound}")
}

/// The requirement a value outside an expression broke.
fn matching(pattern: &str) -> String {
    format!("Member must satisfy regular expression pattern: {pattern}")
}

/// The text of a refusal body under `member`, or `None` when the body carries no such member.
fn text_under(body: &Value, member: &str) -> Option<String> {
    body.get(member).and_then(Value::as_str).map(str::to_string)
}

/// A body the model's shapes accept but for the one member under test.
fn destination_body(expression_type: Value) -> Value {
    json!({
        "Name": "RefusalDestination",
        "ExpressionType": expression_type,
        "Expression": "iot-rule",
        "RoleArn": "arn:aws:iam::000000000000:role/iotwireless-destination",
    })
}

/// A FUOTA task create body the model's shapes accept but for the member under test.
fn fuota_task_body(member: &str, value: Value) -> Value {
    let mut body = json!({
        "FirmwareUpdateImage": FIRMWARE_IMAGE,
        "FirmwareUpdateRole": FIRMWARE_ROLE,
    });
    body[member] = value;
    body
}

/// RULE: a `@pattern` requirement is quoted in the dialect of the stack answering it — the
/// expression the service ADVERTISES (the model's text without the whole-value anchors Smithy
/// wraps an expression in to turn a find into a whole-value match) where the submitted value
/// is withheld, and the model's own text where the value is quoted. Asserted over ONE
/// expression carried by both stacks, so the two renderings are compared on the same pattern
/// and not on two.
#[tokio::test]
async fn one_expression_is_quoted_in_each_stacks_own_dialect() {
    let router = router();
    let rejected = "bad token!";

    // The withholding stack: the device-profile create, whose `ClientRequestToken` carries
    // the expression.
    let (status, answered) = call(
        &router,
        Method::POST,
        "/device-profiles",
        Some(json!({ "Name": "DialectProfile", "ClientRequestToken": rejected })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "expected 400 from the device-profile create, got {status} {answered}"
    );
    assert_eq!(
        text_under(&answered, MODELLED_MEMBER).as_deref(),
        Some(
            withheld(
                "clientRequestToken",
                &matching(ADVERTISED_CLIENT_REQUEST_TOKEN_PATTERN)
            )
            .as_str()
        ),
        "expected the advertised expression with the value withheld, got {answered}"
    );

    // The quoting stack: the FUOTA-task create, whose `ClientRequestToken` carries the SAME
    // expression.
    let mut body = fuota_task_body("Name", json!("DialectTask"));
    body["ClientRequestToken"] = json!(rejected);
    let (status, answered) = call(&router, Method::POST, "/fuota-tasks", Some(body)).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "expected 400 from the FUOTA-task create, got {status} {answered}"
    );
    assert_eq!(
        text_under(&answered, RENDERED_MEMBER).as_deref(),
        Some(
            quoted(
                rejected,
                "clientRequestToken",
                &matching(CLIENT_REQUEST_TOKEN_PATTERN)
            )
            .as_str()
        ),
        "expected the model's own expression with the value quoted, got {answered}"
    );
}

/// RULE: a `@pattern` requirement quotes the expression the service ADVERTISES — the model's
/// text without the whole-value anchors Smithy wraps an expression in to turn a find into a
/// whole-string match — so a client that lifts the expression out of the message and compiles
/// it gets the one the service publishes. The rows are every expression this suite asserts a
/// withheld refusal of.
#[test]
fn an_advertised_expression_is_the_model_text_without_its_anchors() {
    // (case, the pattern the model declares, the expression the refusals above quote)
    let rows: &[(&str, &str, &str)] = &[
        (
            "the destination name",
            DESTINATION_NAME_PATTERN,
            ADVERTISED_DESTINATION_NAME_PATTERN,
        ),
        (
            "the client request token",
            CLIENT_REQUEST_TOKEN_PATTERN,
            ADVERTISED_CLIENT_REQUEST_TOKEN_PATTERN,
        ),
        (
            "the gateway EUI",
            GATEWAY_EUI_PATTERN,
            ADVERTISED_GATEWAY_EUI_PATTERN,
        ),
    ];

    for (case, modelled, advertised) in rows {
        assert_eq!(
            *modelled,
            format!("^{advertised}$"),
            "case {case:?}: expected the advertised expression to be the model's text without \
             its anchors, got {advertised:?}"
        );
    }
}

/// One refused create per operation on the stack that answers the MODELLED shape: the text
/// lands in the member the model declares, and no clause echoes the value the request
/// submitted.
#[tokio::test]
async fn a_refusal_outside_the_multicast_stack_states_the_modelled_shape() {
    // (case, method, target, body, the expected message)
    let rows: Vec<(&str, Method, &str, Option<Value>, String)> = vec![
        (
            "an expression type outside the published set",
            Method::POST,
            "/destinations",
            Some(destination_body(json!("NotARealExpressionType"))),
            withheld("expressionType", &enum_value_set(STATED_EXPRESSION_TYPES)),
        ),
        (
            "an expression type in the wrong case",
            Method::POST,
            "/destinations",
            Some(destination_body(json!("rulename"))),
            withheld("expressionType", &enum_value_set(STATED_EXPRESSION_TYPES)),
        ),
        (
            "a device profile EIRP above the model's own maximum",
            Method::POST,
            "/device-profiles",
            Some(json!({ "Name": "RefusalProfile", "LoRaWAN": { "MaxEirp": DEVICE_PROFILE_MODELLED_MAX_EIRP + 1 } })),
            withheld("loRaWAN.maxEirp", &at_most(DEVICE_PROFILE_MAX_EIRP)),
        ),
        (
            "a device profile EIRP between the enforced ceiling and the model's maximum",
            Method::POST,
            "/device-profiles",
            Some(json!({ "Name": "RefusalProfile", "LoRaWAN": { "MaxEirp": DEVICE_PROFILE_MAX_EIRP + 1 } })),
            withheld("loRaWAN.maxEirp", &at_most(DEVICE_PROFILE_MAX_EIRP)),
        ),
        (
            "a device profile EIRP at the model's maximum, which the service does not admit",
            Method::POST,
            "/device-profiles",
            Some(json!({ "Name": "RefusalProfile", "LoRaWAN": { "MaxEirp": DEVICE_PROFILE_MODELLED_MAX_EIRP } })),
            withheld("loRaWAN.maxEirp", &at_most(DEVICE_PROFILE_MAX_EIRP)),
        ),
        (
            "a device profile EIRP below its floor",
            Method::POST,
            "/device-profiles",
            Some(json!({ "Name": "RefusalProfile", "LoRaWAN": { "MaxEirp": DEVICE_PROFILE_MIN_EIRP - 1 } })),
            withheld("loRaWAN.maxEirp", &at_least(DEVICE_PROFILE_MIN_EIRP)),
        ),
        (
            "a trace log level outside its set",
            Method::POST,
            "/network-analyzer-configurations",
            Some(json!({ "Name": "RefusalConfig", "TraceContent": { "LogLevel": "NOT_A_LEVEL" } })),
            withheld("traceContent.logLevel", &enum_value_set(STATED_LOG_LEVELS)),
        ),
        (
            "a trace log level in the wrong case",
            Method::POST,
            "/network-analyzer-configurations",
            Some(json!({ "Name": "RefusalConfig", "TraceContent": { "LogLevel": "info" } })),
            withheld("traceContent.logLevel", &enum_value_set(STATED_LOG_LEVELS)),
        ),
        (
            "an import task destination name outside its expression, the recorded case",
            Method::POST,
            "/wireless_device_import_task",
            Some(json!({
                "DestinationName": "bad name!",
                "Sidewalk": { "DeviceCreationFile": "s3://iotwireless-import/devices.csv" },
            })),
            withheld(
                "destinationName",
                &matching(ADVERTISED_DESTINATION_NAME_PATTERN),
            ),
        ),
        (
            "an import task destination name that is empty, the same expression",
            Method::POST,
            "/wireless_device_import_task",
            Some(json!({
                "DestinationName": "",
                "Sidewalk": { "DeviceCreationFile": "s3://iotwireless-import/devices.csv" },
            })),
            withheld(
                "destinationName",
                &matching(ADVERTISED_DESTINATION_NAME_PATTERN),
            ),
        ),
        (
            "a gateway EUI outside its expression",
            Method::POST,
            "/wireless-gateways",
            Some(json!({ "Name": "RefusalGateway", "LoRaWAN": { "GatewayEui": "not-an-eui" } })),
            withheld("loRaWAN.gatewayEui", &matching(ADVERTISED_GATEWAY_EUI_PATTERN)),
        ),
        (
            "an empty gateway EUI",
            Method::POST,
            "/wireless-gateways",
            Some(json!({ "Name": "RefusalGateway", "LoRaWAN": { "GatewayEui": "" } })),
            withheld("loRaWAN.gatewayEui", &matching(ADVERTISED_GATEWAY_EUI_PATTERN)),
        ),
        (
            "a gateway EIRP above its ceiling, a float member",
            Method::POST,
            "/wireless-gateways",
            Some(json!({ "Name": "RefusalGateway", "LoRaWAN": { "MaxEirp": GATEWAY_MAX_EIRP + 1 } })),
            withheld("loRaWAN.maxEirp", &at_most(GATEWAY_MAX_EIRP)),
        ),
    ];

    for (case, method, target, body, expected) in rows {
        let router = router();
        let (status, answered) = call(&router, method, target, body).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "case {case:?}: expected 400, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected the refusal code, got {answered}"
        );
        assert_eq!(
            text_under(&answered, MODELLED_MEMBER).as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected the text under {MODELLED_MEMBER:?}, got {answered}"
        );
        assert!(
            answered.get(RENDERED_MEMBER).is_none(),
            "case {case:?}: the text must be carried under ONE member, got {answered}"
        );
    }
}

/// One refused call per member on the data-transfer plane: the generic envelope, the text
/// in its own member, and the value the request submitted quoted back.
#[tokio::test]
async fn a_refusal_on_the_transfer_plane_states_the_generic_envelope() {
    // (case, method, target, body, the expected message)
    let rows: Vec<(&str, Method, &str, Option<Value>, String)> = vec![
        (
            "an RF region outside its set",
            Method::POST,
            "/multicast-groups",
            Some(json!({ "Name": "RefusalGroup", "LoRaWAN": { "RfRegion": "NOT_A_REGION" } })),
            quoted(
                "NOT_A_REGION",
                "loRaWAN.rfRegion",
                &enum_value_set(STATED_RF_REGIONS),
            ),
        ),
        (
            "an RF region in the wrong case",
            Method::POST,
            "/multicast-groups",
            Some(json!({ "Name": "RefusalGroup", "LoRaWAN": { "RfRegion": "eu868" } })),
            quoted(
                "eu868",
                "loRaWAN.rfRegion",
                &enum_value_set(STATED_RF_REGIONS),
            ),
        ),
        (
            "a downlink class outside its set",
            Method::POST,
            "/multicast-groups",
            Some(json!({ "Name": "RefusalGroup", "LoRaWAN": { "DlClass": "ClassA" } })),
            quoted(
                "ClassA",
                "loRaWAN.dlClass",
                &enum_value_set(STATED_DL_CLASSES),
            ),
        ),
        (
            "a page size above its ceiling",
            Method::GET,
            "/multicast-groups?maxResults=251",
            None,
            quoted(
                &(LIST_MAX_RESULTS + 1).to_string(),
                "maxResults",
                &at_most(LIST_MAX_RESULTS),
            ),
        ),
        (
            "an empty firmware update role, the recorded case",
            Method::POST,
            "/fuota-tasks",
            Some(fuota_task_body("FirmwareUpdateRole", json!(""))),
            quoted(
                "",
                "firmwareUpdateRole",
                &at_least_length(FIRMWARE_MEMBER_MIN_LENGTH),
            ),
        ),
        (
            "an empty firmware update image, the sibling member under the same rule",
            Method::POST,
            "/fuota-tasks",
            Some(fuota_task_body("FirmwareUpdateImage", json!(""))),
            quoted(
                "",
                "firmwareUpdateImage",
                &at_least_length(FIRMWARE_MEMBER_MIN_LENGTH),
            ),
        ),
        (
            "a redundancy percentage above its ceiling",
            Method::POST,
            "/fuota-tasks",
            Some(fuota_task_body(
                "RedundancyPercent",
                json!(REDUNDANCY_PERCENT_MAX + 1),
            )),
            quoted(
                &(REDUNDANCY_PERCENT_MAX + 1).to_string(),
                "redundancyPercent",
                &at_most(REDUNDANCY_PERCENT_MAX),
            ),
        ),
        (
            "a redundancy percentage below its floor",
            Method::POST,
            "/fuota-tasks",
            Some(fuota_task_body(
                "RedundancyPercent",
                json!(REDUNDANCY_PERCENT_MIN - 1),
            )),
            quoted(
                &(REDUNDANCY_PERCENT_MIN - 1).to_string(),
                "redundancyPercent",
                &at_least(REDUNDANCY_PERCENT_MIN),
            ),
        ),
        (
            "a file descriptor outside its expression",
            Method::POST,
            "/fuota-tasks",
            Some(fuota_task_body("Descriptor", json!("not base64!"))),
            quoted(
                "not base64!",
                "descriptor",
                &matching(FILE_DESCRIPTOR_PATTERN),
            ),
        ),
        (
            "a task page size above its ceiling",
            Method::GET,
            "/fuota-tasks?maxResults=251",
            None,
            quoted(
                &(LIST_MAX_RESULTS + 1).to_string(),
                "maxResults",
                &at_most(LIST_MAX_RESULTS),
            ),
        ),
        (
            "a page size above its ceiling on a sub-resource of the task tree",
            Method::GET,
            "/fuota-tasks/id-1/multicast-groups?maxResults=251",
            None,
            quoted(
                &(LIST_MAX_RESULTS + 1).to_string(),
                "maxResults",
                &at_most(LIST_MAX_RESULTS),
            ),
        ),
    ];

    for (case, method, target, body, expected) in rows {
        let router = router();
        let (status, answered) = call(&router, method, target, body).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "case {case:?}: expected 400, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected the refusal code, got {answered}"
        );
        assert_eq!(
            text_under(&answered, RENDERED_MEMBER).as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected the text under {RENDERED_MEMBER:?}, got {answered}"
        );
        assert!(
            answered.get(MODELLED_MEMBER).is_none(),
            "case {case:?}: the text must be carried under ONE member, got {answered}"
        );
    }
}

/// A member the request did not carry at all keeps the value half the walk reports it with —
/// the same clause on both stacks, because there is no submitted value to withhold.
#[tokio::test]
async fn an_absent_required_member_states_the_null_the_walk_reports() {
    let router = router();

    // (case, target, body, the member the request left out, the member the text lands in)
    let rows: Vec<(&str, &str, Value, &str, &str)> = vec![
        (
            "a destination with no name",
            "/destinations",
            json!({
                "ExpressionType": "RuleName",
                "Expression": "iot-rule",
                "RoleArn": "arn:aws:iam::000000000000:role/iotwireless-destination",
            }),
            "name",
            MODELLED_MEMBER,
        ),
        (
            "a wireless gateway with no LoRaWAN block",
            "/wireless-gateways",
            json!({ "Name": "RefusalGateway" }),
            "loRaWAN",
            MODELLED_MEMBER,
        ),
        (
            "a FUOTA task with no firmware update role",
            "/fuota-tasks",
            json!({ "FirmwareUpdateImage": FIRMWARE_IMAGE }),
            "firmwareUpdateRole",
            RENDERED_MEMBER,
        ),
        (
            "a multicast group with no LoRaWAN block",
            "/multicast-groups",
            json!({ "Name": "RefusalGroup" }),
            "loRaWAN",
            RENDERED_MEMBER,
        ),
    ];

    for (case, target, body, member, carried_in) in rows {
        let (status, answered) = call(&router, Method::POST, target, Some(body)).await;
        let expected = envelope(&format!(
            "Value null at '{member}' failed to satisfy constraint: Member must not be null"
        ));
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "case {case:?}: expected 400, got {status} {answered}"
        );
        assert_eq!(
            text_under(&answered, carried_in).as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected the absent member stated with its null under \
             {carried_in:?}, got {answered}"
        );
    }
}

/// RULE: a request naming NONE of an operation's alternative members is refused with one
/// clause naming the whole set, rather than with the null clause of the one member the
/// shipped model marks `@required` — asserted for every operation that carries such a set.
#[tokio::test]
async fn a_request_naming_none_of_a_member_set_states_the_set() {
    let router = router();

    // (case, the target, a body naming every other required member)
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "the device import task",
            "/wireless_device_import_task",
            json!({ "DestinationName": "ImportDestination" }),
        ),
        (
            "the single-device import task, the same member set",
            "/wireless_single_device_import_task",
            json!({ "DestinationName": "ImportDestination", "DeviceName": "device-1" }),
        ),
    ];

    let expected = envelope(
        "Value 'Sidewalk/LoRaWAN' failed to satisfy constraint: Member must have atleast one \
         non null value of Sidewalk or LoRaWAN",
    );

    for (case, target, body) in rows {
        let (status, answered) = call(&router, Method::POST, target, Some(body)).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "case {case:?}: expected 400, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected the refusal code, got {answered}"
        );
        assert_eq!(
            text_under(&answered, MODELLED_MEMBER).as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected the member set stated under {MODELLED_MEMBER:?}, got \
             {answered}"
        );
    }
}

/// A response no refusal renderer wrote reaches the caller as its renderer wrote it: a create
/// still succeeds and reads back on both stacks, and an error a HANDLER returned keeps the
/// modelled member it was serialized with.
#[tokio::test]
async fn a_response_the_refusal_layer_does_not_own_is_answered_unchanged() {
    let router = router();

    // A create on the stack that answers the modelled shape, read back through its reader.
    let (status, created) = call(
        &router,
        Method::POST,
        "/destinations",
        Some(destination_body(json!("RuleName"))),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "expected 201 from CreateDestination, got {status} {created}"
    );
    let name = created["Name"]
        .as_str()
        .unwrap_or_else(|| panic!("the created destination must carry a Name: {created}"))
        .to_string();
    let (status, fetched) = call(&router, Method::GET, &format!("/destinations/{name}"), None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "expected the destination to read back, got {status} {fetched}"
    );
    assert_eq!(
        fetched["ExpressionType"],
        json!("RuleName"),
        "expected the stored expression type, got {fetched}"
    );

    // A create on the multicast stack, which the same wrapper serves, read back too.
    let (status, group) = call(
        &router,
        Method::POST,
        "/multicast-groups",
        Some(json!({ "Name": "KeptGroup", "LoRaWAN": { "RfRegion": "US915" } })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "expected 201 from CreateMulticastGroup, got {status} {group}"
    );
    let id = group["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("the created group must carry an Id: {group}"))
        .to_string();
    let (status, fetched) = call(
        &router,
        Method::GET,
        &format!("/multicast-groups/{id}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "expected the group to read back, got {status} {fetched}"
    );

    // A create on the FUOTA-task tree, the other resource tree the transfer plane owns.
    let (status, task) = call(
        &router,
        Method::POST,
        "/fuota-tasks",
        Some(fuota_task_body("Name", json!("KeptTask"))),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "expected 201 from CreateFuotaTask, got {status} {task}"
    );
    let id = task["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("the created task must carry an Id: {task}"))
        .to_string();
    let (status, fetched) = call(&router, Method::GET, &format!("/fuota-tasks/{id}"), None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "expected the task to read back, got {status} {fetched}"
    );
    assert_eq!(
        fetched["FirmwareUpdateRole"],
        json!(FIRMWARE_ROLE),
        "expected the stored firmware update role, got {fetched}"
    );

    // An error a HANDLER returned on the transfer plane keeps the modelled member it was
    // serialized with: only a refusal the framework rendered is answered in the generic
    // envelope.
    let (status, missing) = call(&router, Method::GET, "/fuota-tasks/NoSuchTask", None).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "expected 404 for an unknown FUOTA task, got {status} {missing}"
    );
    assert!(
        text_under(&missing, MODELLED_MEMBER).is_some(),
        "expected the handler's own sentence under {MODELLED_MEMBER:?}, got {missing}"
    );
    assert!(
        missing.get(RENDERED_MEMBER).is_none(),
        "expected the handler's error to carry its text under ONE member, got {missing}"
    );

    // An error a handler returned: the modelled 404, serialized from the model's own shape.
    let (status, missing) = call(&router, Method::GET, "/destinations/NoSuchDestination", None).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "expected 404 for an unknown destination, got {status} {missing}"
    );
    assert_eq!(
        error_code(&missing),
        "ResourceNotFoundException",
        "expected the modelled not-found code, got {missing}"
    );
    assert_eq!(
        text_under(&missing, MODELLED_MEMBER).as_deref(),
        Some(service_com_amazonaws_iotwireless_iotwireless::state::DESTINATION_NOT_FOUND_MESSAGE),
        "expected the handler's own sentence under {MODELLED_MEMBER:?}, got {missing}"
    );
}

/// The sets the refusals state hold exactly the values the model declares — plus the one
/// value this service publishes beyond its shipped enum — so a stated set is a reordering of
/// the model's and not a list that drifted from it.
#[tokio::test]
async fn a_stated_value_set_holds_the_values_the_model_declares() {
    // (case, the stated set, the values the model declares, the values the service adds)
    let rows: Vec<(&str, &str, &[&str], &[&str])> = vec![
        (
            "the destination expression types",
            STATED_EXPRESSION_TYPES,
            service_com_amazonaws_iotwireless_iotwireless::ops::types::EXPRESSION_TYPE_VALUES,
            &["SnsTopic"],
        ),
        (
            "the trace log levels",
            STATED_LOG_LEVELS,
            service_com_amazonaws_iotwireless_iotwireless::ops::types::LOG_LEVEL_VALUES,
            &[],
        ),
        (
            "the supported RF regions",
            STATED_RF_REGIONS,
            service_com_amazonaws_iotwireless_iotwireless::ops::types::SUPPORTED_RF_REGION_VALUES,
            &[],
        ),
        (
            "the downlink classes",
            STATED_DL_CLASSES,
            service_com_amazonaws_iotwireless_iotwireless::ops::types::DL_CLASS_VALUES,
            &[],
        ),
    ];

    for (case, stated, declared, published) in rows {
        let listed: Vec<&str> = stated
            .trim_start_matches('[')
            .trim_end_matches(']')
            .split(',')
            .map(str::trim)
            .collect();
        let mut sorted = listed.clone();
        sorted.sort_unstable();
        let mut expected: Vec<&str> = declared.iter().chain(published.iter()).copied().collect();
        expected.sort_unstable();
        assert_eq!(
            sorted, expected,
            "case {case:?}: expected the stated set to hold the declared values, got {listed:?}"
        );
    }
}

/// The refusals are stated through the router this suite drives, so the wrapper that chooses
/// the envelope must be reachable for every operation the model binds.
#[tokio::test]
async fn an_unroutable_request_is_still_answered_by_the_framework() {
    let router: MultiServiceRouter = router();
    let (status, answered) = call(&router, Method::GET, "/not-a-modelled-resource", None).await;
    assert!(
        status.is_client_error() || status.is_server_error(),
        "expected a failure for a request naming no modelled operation, got {status} {answered}"
    );
    assert!(
        text_under(&answered, MODELLED_MEMBER).is_none(),
        "expected the framework's own answer for an unroutable request, got {answered}"
    );
}
