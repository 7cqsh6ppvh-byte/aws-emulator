// SPDX-License-Identifier: CC0-1.0

//! The RESULT a device shares for a command execution, and what a report on an execution
//! that has already completed is answered with.
//!
//! The rule under test: a device's report on
//! `$aws/commands/things/{thingName}/executions/{executionId}/response/{format}` carries a
//! `result` whose every value is a TYPED attribute — a string, a boolean or a blob — and the
//! service persists each attribute the device sent, so `GetCommandExecution(includeResult)`
//! reports it back under the member `CommandExecutionResult` declares for that type (`S`,
//! `B`, `BIN`). The attribute name is read as the device spelled it: the reserved topic's
//! own payload and the API shape name the same three attributes, so the spelling a device
//! uses decides nothing about whether the value arrives. A value the service can read NO
//! attribute out of is refused on the execution's own `rejected` topic rather than stored —
//! and reported — as a well-formed value carrying nothing.
//!
//! And the second half: once the device's report has made the execution terminal, a later
//! report is refused with `TerminalStateReached` and the sentence naming the status it asked
//! for and the one the execution completed with, and nothing of the execution changes.
//!
//! It needs the WHOLE router: the command is created by the IoT control-plane crate, the
//! execution is started by the IoT Jobs data plane, and the broker that carries the reserved
//! topics is in neither. The session is spoken over a real TCP socket to the published
//! address with the maintained MQTT codec a device library uses, and every wait is on a
//! CONDITION (a packet the broker writes) under a generous deadline.

use serde_json::{json, Value};

// The router, the runtime, the published-address discovery and the device session this
// suite drives are the ones the sibling commands suite already has: nothing new writes a
// second of either.
use crate::iot_command_execution_over_reserved_mqtt_topics::{
    create_command, create_thing, execution_prefix, read_execution, start_execution, Device,
    ACCOUNT_ID, REGION,
};
use crate::iot_shadow_reserved_topic_push::{discover, on_the_emulator};

/// One device-reported result, and what the command surface must report it back as.
struct Row {
    case: &'static str,
    command_id: &'static str,
    thing_name: &'static str,
    client_id: &'static str,
    /// The `result` the device publishes, verbatim.
    reported: &'static str,
    /// The `result` `GetCommandExecution` must answer with, under the member names
    /// `CommandExecutionResult` declares.
    read_back: &'static str,
}

/// The rows differ along what the rule generalises over: the SPELLING the device writes each
/// attribute name in (the lower case the reserved topic's payload uses, the upper case the
/// API shape declares, and a mixed one), which of the three attribute types the value
/// carries (`S` a string, `B` a boolean, `BIN` a blob the payload base64-encodes), how many
/// values the result holds, and the form of the value itself (text, digits, both booleans).
const ROWS: &[Row] = &[
    Row {
        case: "one string attribute, spelled as the reserved payload spells it",
        command_id: "cmd-result-lower",
        thing_name: "cmd-result-laser-1",
        client_id: "cmd-result-device-1",
        reported: r#"{"position":{"s":"40"}}"#,
        read_back: r#"{"position":{"S":"40"}}"#,
    },
    Row {
        case: "one string attribute, spelled as the API shape declares it",
        command_id: "cmd-result-upper",
        thing_name: "cmd-result-laser-2",
        client_id: "cmd-result-device-2",
        reported: r#"{"message":{"S":"all done"}}"#,
        read_back: r#"{"message":{"S":"all done"}}"#,
    },
    Row {
        case: "every attribute type at once, in the lower-case spelling",
        command_id: "cmd-result-every-type",
        thing_name: "cmd-result-laser-3",
        client_id: "cmd-result-device-3",
        reported: r#"{"text":{"s":"ok"},"flag":{"b":false},"blob":{"bin":"AAEC"}}"#,
        read_back: r#"{"text":{"S":"ok"},"flag":{"B":false},"blob":{"BIN":"AAEC"}}"#,
    },
    Row {
        case: "attributes spelled in mixed case, one value per name",
        command_id: "cmd-result-mixed",
        thing_name: "cmd-result-laser-4",
        client_id: "cmd-result-device-4",
        reported: r#"{"onetrue":{"B":true},"bytes":{"Bin":"/w=="}}"#,
        read_back: r#"{"onetrue":{"B":true},"bytes":{"BIN":"/w=="}}"#,
    },
];

/// The report body a device publishes with `status` and the row's result.
fn report_body(status: &str, result: Option<&str>, case: &str) -> Value {
    let mut body = json!({ "status": status });
    if let Some(result) = result {
        body["result"] = serde_json::from_str(result)
            .unwrap_or_else(|error| panic!("case {case:?}: the row's result is JSON: {error}"));
    }
    body
}

/// Subscribe the device to its own reserved commands topics, asserting every filter was
/// granted.
async fn subscribe_to_the_reserved_topics(device: &mut Device, thing_name: &str, case: &str) {
    let filters = vec![
        format!("$aws/commands/things/{thing_name}/executions/+/request/json"),
        format!("$aws/commands/things/{thing_name}/executions/+/response/accepted/json"),
        format!("$aws/commands/things/{thing_name}/executions/+/response/rejected/json"),
    ];
    let granted = device.subscribe(&filters).await;
    assert_eq!(
        granted.len(),
        filters.len(),
        "case {case:?}: expected every reserved filter answered, got {granted:?}"
    );
}

/// Every attribute a device reports in its result is persisted and reported back under the
/// member the result shape declares for that type, whatever case the device spelled the
/// attribute name in.
#[test]
fn a_device_reported_result_is_read_back_with_the_typed_attribute_it_carried() {
    on_the_emulator("iot-command-result-attributes", |router, runtime| {
        runtime.block_on(async {
            let address = discover(&router).await;
            for row in ROWS {
                let case = row.case;
                let target = format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:thing/{}", row.thing_name);
                let command = format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:command/{}", row.command_id);
                create_thing(&router, case, row.thing_name).await;
                create_command(
                    &router,
                    case,
                    row.command_id,
                    br#"{"action":"measure"}"#,
                    Some("application/json"),
                )
                .await;

                let mut device = Device::connect(case, &address, row.client_id).await;
                subscribe_to_the_reserved_topics(&mut device, row.thing_name, case).await;
                let execution_id = start_execution(&router, case, &target, &command).await;
                let prefix = execution_prefix(row.thing_name, &execution_id);
                let (topic, _) = device.read_publication().await;
                assert_eq!(
                    topic,
                    format!("{prefix}/request/json"),
                    "case {case:?}: the started execution's request must reach the device, got \
                     {topic:?}"
                );

                // The device finishes the work, sharing the row's result with its terminal
                // status.
                device
                    .publish(
                        &format!("{prefix}/response/json"),
                        serde_json::to_vec(&report_body("SUCCEEDED", Some(row.reported), case))
                            .expect("the report serializes"),
                    )
                    .await;
                let (topic, body) = device.read_json_publication().await;
                assert_eq!(
                    (topic.as_str(), body["status"].as_str()),
                    (
                        format!("{prefix}/response/accepted/json").as_str(),
                        Some("SUCCEEDED")
                    ),
                    "case {case:?}: expected the report accepted, got {topic} with {body}"
                );

                let expected: Value = serde_json::from_str(row.read_back)
                    .unwrap_or_else(|error| panic!("case {case:?}: the row's result is JSON: {error}"));
                let (status, _, rendered, reported) =
                    read_execution(&router, &execution_id, &target, true).await;
                assert_eq!(
                    (status, reported.get("result").cloned()),
                    (200, Some(expected.clone())),
                    "case {case:?}: expected the result the device shared, got {status} with \
                     {rendered}"
                );

                // A later report on the COMPLETED execution is refused with the
                // terminal-state code and the sentence naming both statuses, and the result
                // the device shared is left exactly as it was.
                device
                    .publish(
                        &format!("{prefix}/response/json"),
                        serde_json::to_vec(&report_body("FAILED", None, case))
                            .expect("the report serializes"),
                    )
                    .await;
                let (topic, body) = device.read_json_publication().await;
                assert_eq!(
                    (
                        topic.as_str(),
                        body["executionId"].as_str(),
                        body["error"].as_str(),
                        body["errorMessage"].as_str(),
                    ),
                    (
                        format!("{prefix}/response/rejected/json").as_str(),
                        Some(execution_id.as_str()),
                        Some("TerminalStateReached"),
                        Some(
                            "Command Execution status cannot be updated to FAILED since \
                             execution has already completed with status SUCCEEDED."
                        ),
                    ),
                    "case {case:?}: expected the late report refused as terminal, got {topic} \
                     with {body}"
                );
                let (status, _, rendered, reported) =
                    read_execution(&router, &execution_id, &target, true).await;
                assert_eq!(
                    (
                        status,
                        reported["status"].as_str(),
                        reported.get("result").cloned()
                    ),
                    (200, Some("SUCCEEDED"), Some(expected)),
                    "case {case:?}: a refused report leaves the execution as it was, got \
                     {status} with {rendered}"
                );
            }
        });
    });
}

/// A result VALUE the service can read no attribute out of is refused on the execution's own
/// rejected topic, rather than stored and reported as a value carrying nothing.
#[test]
fn a_result_value_carrying_no_attribute_the_shape_declares_is_refused() {
    const THING_NAME: &str = "cmd-result-unreadable";
    const COMMAND_ID: &str = "cmd-result-refusals";
    const CLIENT_ID: &str = "cmd-result-refusal-device";

    // The rows span the forms a value the shape declares no attribute for arrives in: an
    // object with no members at all, one naming an attribute the shape does not declare, and
    // one whose only named attribute is JSON null.
    const UNREADABLE: &[(&str, &str)] = &[
        ("a value with no attribute at all", r#"{"position":{}}"#),
        (
            "a value naming an attribute the shape does not declare",
            r#"{"position":{"N":"40"}}"#,
        ),
        (
            "a value whose only attribute is null",
            r#"{"position":{"S":null}}"#,
        ),
    ];

    on_the_emulator("iot-command-result-refusals", |router, runtime| {
        runtime.block_on(async {
            let address = discover(&router).await;
            let target = format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:thing/{THING_NAME}");
            let command = format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:command/{COMMAND_ID}");
            create_thing(&router, "the unreadable table", THING_NAME).await;
            create_command(
                &router,
                "the unreadable table",
                COMMAND_ID,
                br#"{"action":"measure"}"#,
                Some("application/json"),
            )
            .await;
            let mut device = Device::connect("the unreadable table", &address, CLIENT_ID).await;
            subscribe_to_the_reserved_topics(&mut device, THING_NAME, "the unreadable table").await;
            let execution_id =
                start_execution(&router, "the unreadable table", &target, &command).await;
            let prefix = execution_prefix(THING_NAME, &execution_id);
            let (topic, _) = device.read_publication().await;
            assert_eq!(
                topic,
                format!("{prefix}/request/json"),
                "the started execution's request must reach the device, got {topic:?}"
            );

            for (case, reported) in UNREADABLE {
                device
                    .publish(
                        &format!("{prefix}/response/json"),
                        serde_json::to_vec(&report_body("SUCCEEDED", Some(reported), case))
                            .expect("the report serializes"),
                    )
                    .await;
                let (topic, body) = device.read_json_publication().await;
                assert_eq!(
                    (topic.as_str(), body["error"].as_str()),
                    (
                        format!("{prefix}/response/rejected/json").as_str(),
                        Some("InvalidRequest")
                    ),
                    "case {case:?}: expected the report refused, got {topic} with {body}"
                );
                // Nothing was applied: the execution is still the one the start created, and
                // it reports no result at all.
                let (status, _, rendered, read) =
                    read_execution(&router, &execution_id, &target, true).await;
                assert_eq!(
                    (
                        status,
                        read["status"].as_str(),
                        read.get("result").cloned().unwrap_or(Value::Null)
                    ),
                    (200, Some("CREATED"), Value::Null),
                    "case {case:?}: a refused report leaves the execution as it was, got \
                     {status} with {rendered}"
                );
            }
        });
    });
}
