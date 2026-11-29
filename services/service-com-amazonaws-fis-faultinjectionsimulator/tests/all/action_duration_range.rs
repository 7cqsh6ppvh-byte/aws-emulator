// SPDX-License-Identifier: CC0-1.0

//! The documented range of an action's `duration`, over every published action that declares
//! such a parameter.
//!
//! RULE: a `duration` parameter a published FIS action's own contract declares is "the
//! duration of the action, in ISO 8601 format", and the FIS actions reference publishes one
//! window for it — 1 to 720 minutes inclusive. So a template whose action names a span
//! outside that window, or a value that is no fixed ISO 8601 span at all, is REFUSED with a
//! 400 `ValidationException` and stores nothing, whichever published action carries it;
//! `UpdateExperimentTemplate` judges the stored result by the same rule, and leaves the
//! template as it was. A `duration` an action's contract declares no parameter for is not
//! that parameter, so it is stored as sent.
//!
//! The recorded cases this was derived from are two creates of ONE action
//! (`aws:kinesis:stream-expired-iterator-exception` with `PT59S` and with `PT12H1M`). The
//! rows differ along what the rule generalises over: WHICH published action carries the
//! parameter (five of them, spanning the wait, both Kinesis data-stream actions, the EBS
//! pause and the API-fault family, each with the other parameters its contract requires),
//! the MAGNITUDE of the span (each published bound, one step inside and one step outside
//! each of them), the UNITS it is spelled in (minutes, seconds, hours, a combined span, a
//! day designator), and the FORM of the value (a fixed span, a span whose length depends on
//! the calendar, and text that is no duration).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::experiment_lifecycle::{create_template, emulator, send, token, Answer, FALLBACK_REGION};

/// The published floor of an action's `duration`, in minutes (the FIS actions reference:
/// "'duration' must be within a range of 1 to 720 minutes"). Spelled out here so a wrong
/// bound in `src/state.rs` fails this suite.
const FLOOR_MINUTES: u64 = 1;

/// The published ceiling of an action's `duration`, in minutes. See [`FLOOR_MINUTES`].
const CEILING_MINUTES: u64 = 720;

/// The sentence FIS refuses a `duration` outside that window with: whole fixed text, with
/// only the offending parameter's own name quoted in it.
const OUT_OF_RANGE_MESSAGE: &str =
    "'duration' must be within a range of 1 to 720 minutes.";

/// A role ARN the emulator's IAM store holds no role for, which is all a create needs.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/fis-duration-range";

/// The ARN of the Kinesis data stream the Kinesis rows target.
const STREAM_ARN: &str = "arn:aws:kinesis:us-east-1:000000000000:stream/duration-range";

/// The ARN of the EBS volume the pause row targets.
const VOLUME_ARN: &str = "arn:aws:ec2:us-east-1:000000000000:volume/vol-0123456789abcdef0";

/// The ARN of the IAM role the API-fault row targets.
const TARGET_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/duration-range-target";

/// One published action that declares a `duration`: its id, the target map the action needs
/// (and the template target it refers to), and the other parameters its contract requires.
struct Action {
    case: &'static str,
    id: &'static str,
    /// The template's `targets`, as the action's catalogued target key expects them.
    targets: fn() -> Value,
    /// The action's own `targets` map, keyed by the target names the action supports.
    action_targets: fn() -> Value,
    /// The parameters the action requires beside `duration`.
    other_parameters: fn() -> Value,
}

/// The published actions the rule is asserted over. Each one's required parameters and
/// target keys are the ones `GetAction` reports for it.
fn actions() -> Vec<Action> {
    vec![
        Action {
            case: "the built-in wait",
            id: "aws:fis:wait",
            targets: || json!({}),
            action_targets: || json!({}),
            other_parameters: || json!({}),
        },
        Action {
            // The recorded action.
            case: "the Kinesis expired-iterator action",
            id: "aws:kinesis:stream-expired-iterator-exception",
            targets: || {
                json!({
                    "Streams": {
                        "resourceType": "aws:kinesis:stream",
                        "resourceArns": [STREAM_ARN],
                        "selectionMode": "ALL"
                    }
                })
            },
            action_targets: || json!({ "KinesisStreams": "Streams" }),
            other_parameters: || json!({ "percentage": "100" }),
        },
        Action {
            case: "the Kinesis provisioned-throughput action",
            id: "aws:kinesis:stream-provisioned-throughput-exception",
            targets: || {
                json!({
                    "Streams": {
                        "resourceType": "aws:kinesis:stream",
                        "resourceArns": [STREAM_ARN],
                        "selectionMode": "ALL"
                    }
                })
            },
            action_targets: || json!({ "KinesisStreams": "Streams" }),
            other_parameters: || json!({}),
        },
        Action {
            case: "the EBS pause action",
            id: "aws:ebs:pause-volume-io",
            targets: || {
                json!({
                    "Volumes": {
                        "resourceType": "aws:ec2:ebs-volume",
                        "resourceArns": [VOLUME_ARN],
                        "selectionMode": "ALL"
                    }
                })
            },
            action_targets: || json!({ "Volumes": "Volumes" }),
            other_parameters: || json!({}),
        },
        Action {
            case: "an API-fault action",
            id: "aws:fis:inject-api-internal-error",
            targets: || {
                json!({
                    "Roles": {
                        "resourceType": "aws:iam:role",
                        "resourceArns": [TARGET_ROLE_ARN],
                        "selectionMode": "ALL"
                    }
                })
            },
            action_targets: || json!({ "Roles": "Roles" }),
            other_parameters: || {
                json!({ "service": "ec2", "operations": "DescribeAvailabilityZones" })
            },
        },
    ]
}

/// What a `duration` value is: inside the published window, outside it, or no fixed ISO 8601
/// span at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Stored as sent.
    Admitted,
    /// Refused with [`OUT_OF_RANGE_MESSAGE`].
    OutOfRange,
    /// Refused as a value that is no duration, which carries its own sentence.
    NotADuration,
}

/// The `duration` values every action above is put to, and what each one is.
fn durations() -> Vec<(&'static str, String, Verdict)> {
    vec![
        ("at the floor", format!("PT{FLOOR_MINUTES}M"), Verdict::Admitted),
        ("the floor in seconds", "PT60S".to_string(), Verdict::Admitted),
        ("a combined span", "PT1M30S".to_string(), Verdict::Admitted),
        ("mid-range", "PT6H".to_string(), Verdict::Admitted),
        (
            "at the ceiling",
            format!("PT{CEILING_MINUTES}M"),
            Verdict::Admitted,
        ),
        ("the ceiling in hours", "PT12H".to_string(), Verdict::Admitted),
        ("one second below the floor", "PT59S".to_string(), Verdict::OutOfRange),
        ("no span at all", "PT0S".to_string(), Verdict::OutOfRange),
        (
            "one minute past the ceiling",
            "PT12H1M".to_string(),
            Verdict::OutOfRange,
        ),
        (
            "one minute past the ceiling in minutes",
            format!("PT{}M", CEILING_MINUTES + 1),
            Verdict::OutOfRange,
        ),
        ("a whole day", "P1D".to_string(), Verdict::OutOfRange),
        // A span whose length depends on the calendar names no fixed span, so it is no
        // duration this service can place in the window at all.
        ("a calendar span", "P1Y".to_string(), Verdict::NotADuration),
        ("text that is no duration", "13 hours".to_string(), Verdict::NotADuration),
    ]
}

/// A create body for `action` carrying `duration`, labelled by `case`.
fn template_body(action: &Action, case: &str, duration: &str) -> Value {
    let mut parameters = (action.other_parameters)();
    parameters["duration"] = json!(duration);
    let action_targets = (action.action_targets)();
    let mut declared = json!({ "actionId": action.id, "parameters": parameters });
    if action_targets.as_object().is_some_and(|map| !map.is_empty()) {
        declared["targets"] = action_targets;
    }
    json!({
        "clientToken": token(&case.replace(' ', "-")),
        "description": format!("duration range: {case}"),
        "roleArn": ROLE_ARN,
        "stopConditions": [{ "source": "none" }],
        "targets": (action.targets)(),
        "actions": { "act": declared }
    })
}

/// The `message` an answer's error body carries.
fn message(answer: &Answer) -> String {
    answer.body["message"]
        .as_str()
        .or_else(|| answer.body["Message"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// How many templates the store holds, which a refused create may not have grown.
async fn template_count(router: &MultiServiceRouter) -> usize {
    let listed = send(
        router,
        "GET",
        "/experimentTemplates?maxResults=100",
        None,
        FALLBACK_REGION,
    )
    .await;
    listed
        .member("experimentTemplates")
        .as_array()
        .map(Vec::len)
        .unwrap_or_default()
}

/// The `duration` the template `id` holds for its one action, read back through
/// `GetExperimentTemplate`.
async fn stored_duration(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let answer = send(
        router,
        "GET",
        &format!("/experimentTemplates/{id}"),
        None,
        FALLBACK_REGION,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected HTTP 200 from GetExperimentTemplate, got {} with {:?}",
        answer.status, answer.body
    );
    answer.member("experimentTemplate")["actions"]["act"]["parameters"]["duration"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn every_published_actions_duration_is_bounded_when_the_template_is_created() {
    let router = emulator();
    let mut stored = 0usize;

    for action in actions() {
        for (label, duration, verdict) in durations() {
            let case = format!("{} / {label} ({duration})", action.case);
            let answer =
                create_template(&router, template_body(&action, &case, &duration)).await;
            match verdict {
                Verdict::Admitted => {
                    assert_eq!(
                        answer.status, 200,
                        "case {case:?}: expected HTTP 200, got {} with {:?}",
                        answer.status, answer.body
                    );
                    stored += 1;
                    let id = answer.member("experimentTemplate")["id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    let read = stored_duration(&router, &case, &id).await;
                    assert_eq!(
                        read, duration,
                        "case {case:?}: expected the stored duration to be the one created, \
                         got {read:?}"
                    );
                }
                Verdict::OutOfRange | Verdict::NotADuration => {
                    assert_eq!(
                        answer.status, 400,
                        "case {case:?}: expected HTTP 400, got {} with {:?}",
                        answer.status, answer.body
                    );
                    assert_eq!(
                        answer.error_code(),
                        "ValidationException",
                        "case {case:?}: expected ValidationException, got {:?}",
                        answer.body
                    );
                    let stated = message(&answer);
                    if verdict == Verdict::OutOfRange {
                        assert_eq!(
                            stated, OUT_OF_RANGE_MESSAGE,
                            "case {case:?}: expected the published range sentence, got \
                             {stated:?}"
                        );
                    } else {
                        assert!(
                            !stated.is_empty() && stated != OUT_OF_RANGE_MESSAGE,
                            "case {case:?}: expected a sentence about the value not being a \
                             duration, got {stated:?}"
                        );
                    }
                }
            }
            let held = template_count(&router).await;
            assert_eq!(
                held, stored,
                "case {case:?}: expected the store to hold {stored} templates, got {held}"
            );
        }
    }
}

#[tokio::test]
async fn an_update_is_judged_by_the_same_range_and_leaves_the_template_as_it_was() {
    let router = emulator();

    for action in actions() {
        let case = format!("{} / updated", action.case);
        let admitted = "PT5M";
        let answer = create_template(&router, template_body(&action, &case, admitted)).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the baseline create to be served, got {} with {:?}",
            answer.status, answer.body
        );
        let id = answer.member("experimentTemplate")["id"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        // One step outside each published bound, and a value that is no duration: an update
        // carrying any of them is refused and the stored action keeps the span it had.
        for (label, duration) in [
            ("below the floor", "PT59S"),
            ("past the ceiling", "PT12H1M"),
            ("no duration at all", "13 hours"),
        ] {
            let row = format!("{case} {label}");
            let mut parameters = (action.other_parameters)();
            parameters["duration"] = json!(duration);
            let update = send(
                &router,
                "PATCH",
                &format!("/experimentTemplates/{id}"),
                Some(json!({ "actions": { "act": { "parameters": parameters } } })),
                FALLBACK_REGION,
            )
            .await;
            assert_eq!(
                update.status, 400,
                "case {row:?}: expected HTTP 400, got {} with {:?}",
                update.status, update.body
            );
            assert_eq!(
                update.error_code(),
                "ValidationException",
                "case {row:?}: expected ValidationException, got {:?}",
                update.body
            );
            let read = stored_duration(&router, &row, &id).await;
            assert_eq!(
                read, admitted,
                "case {row:?}: expected the refused update to leave the stored duration \
                 {admitted:?}, got {read:?}"
            );
        }

        // The same update carrying a span inside the window is served, and the read reports
        // it.
        let mut parameters = (action.other_parameters)();
        parameters["duration"] = json!("PT7M");
        let update = send(
            &router,
            "PATCH",
            &format!("/experimentTemplates/{id}"),
            Some(json!({ "actions": { "act": { "parameters": parameters } } })),
            FALLBACK_REGION,
        )
        .await;
        assert_eq!(
            update.status, 200,
            "case {case:?}: expected an in-range update to be served, got {} with {:?}",
            update.status, update.body
        );
        let read = stored_duration(&router, &case, &id).await;
        assert_eq!(
            read, "PT7M",
            "case {case:?}: expected the updated duration to be read back, got {read:?}"
        );
    }
}

#[tokio::test]
async fn a_duration_an_actions_contract_does_not_declare_is_stored_as_sent() {
    let router = emulator();

    // Published actions whose contract records no `duration` parameter at all: a member of
    // that name is some other value to them, so the window above says nothing about it. The
    // rows differ along whether the action takes any parameter and along the form of the
    // value.
    let rows = [
        ("reboot-instances", "aws:ec2:reboot-instances", "Instances", "aws:ec2:instance", "PT13H"),
        (
            "send-spot-instance-interruptions",
            "aws:ec2:send-spot-instance-interruptions",
            "SpotInstances",
            "aws:ec2:spot-instance",
            "P2Y",
        ),
    ];

    for (case, action_id, target_key, resource_type, duration) in rows {
        let answer = create_template(
            &router,
            json!({
                "clientToken": token(&format!("undeclared-{case}")),
                "description": format!("duration range: {case}"),
                "roleArn": ROLE_ARN,
                "stopConditions": [{ "source": "none" }],
                "targets": {
                    "those": {
                        "resourceType": resource_type,
                        "resourceArns": ["arn:aws:ec2:us-east-1:000000000000:instance/i-0123456789abcdef0"],
                        "selectionMode": "ALL"
                    }
                },
                "actions": {
                    "act": {
                        "actionId": action_id,
                        "parameters": { "duration": duration },
                        "targets": { target_key: "those" }
                    }
                }
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let id = answer.member("experimentTemplate")["id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let read = stored_duration(&router, case, &id).await;
        assert_eq!(
            read, duration,
            "case {case:?}: expected the parameter to be stored as sent, got {read:?}"
        );
    }
}
