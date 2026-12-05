// SPDX-License-Identifier: CC0-1.0

//! The FORM of the payload a schedule hands its target, driven over the real `restJson1`
//! front door.
//!
//! RULE: which of the two things `Target$Input` may be — "the text, or well-formed JSON,
//! passed to the target" — is decided by the TARGET, because an occurrence hands the payload
//! to the one API that target's kind is invoked by, under the member that API carries a
//! payload in. Where that member takes a JSON document (a function's `Invoke` `Payload`, a
//! state machine's `StartExecution` `Input`, an event bus's `PutEvents` `Detail`, a cluster
//! run's `overrides`), a payload that is not a document is refused 400 `ValidationException`
//! stating the JSON syntax error and the position in the submitted text the reading stopped
//! at, and nothing is written; where it takes text or bytes (a queue's `MessageBody`, a
//! topic's `Message`, a stream's record `Data`), any text is accepted and read back verbatim.
//! The rule holds for BOTH operations that write a schedule, because both carry the member.
//!
//! The rows span the class rather than the one recorded pair: they differ along the TARGET
//! KIND (every templated kind this service invokes, plus the kind the rule says nothing about
//! — a pipeline, which is handed no payload at all) and along the PAYLOAD (an object, a nested
//! object, a top-level array, a JSON string, a number, a literal, the empty object — and text
//! that is no document, an unclosed object, a document with trailing text after it, and a
//! multi-line document whose fault is on its second line, which is what puts the reported
//! position under test). The other kind the rule says nothing about — a UNIVERSAL target, whose
//! `Input` is the named operation's own request rather than a payload — has its own suite
//! below, because what it must carry is that request's required members and not a form.

use smithy_server_runtime::MultiServiceRouter;

use crate::wire_harness::{account_id, call, error_code, error_message, scheduler_router, REGION};

/// The SOURCE the location clause names: EventBridge Scheduler does not echo a submitted
/// payload back in its refusal, so the clause reports the source as redacted and names the
/// parser feature that would have put it there.
///
/// Stated here rather than read from the crate's own `service_common::json_parse_fault` ON
/// PURPOSE, as is the sentence in [`expected_refusal`]: a suite that took the wording from the
/// implementation would still pass if that wording moved, so the wire contract is pinned
/// independently of what serves it.
const REDACTED_SOURCE: &str = "REDACTED (`StreamReadFeature.INCLUDE_SOURCE_IN_LOCATION` \
                               disabled)";

/// The payload the schedule every refused update writes against carries, so an update that
/// must not apply is visibly unapplied. A document, so every row's target accepts it.
const SEEDED_INPUT: &str = "{\"seeded\":true}";

/// The sentence a payload that is no JSON document earns: the service's statement about the
/// target's input, then the parser's own location clause for where the reading stopped.
fn expected_refusal(line: usize, column: usize) -> String {
    format!(
        "JSON syntax error in input for the target: [Source: {REDACTED_SOURCE}; line: {line}, \
         column: {column}]"
    )
}

/// One target kind: the ARN a schedule names it by, and whether its invocation hands the
/// payload over as a JSON document.
struct TargetKind {
    case: &'static str,
    /// The ARN, with `{account}` standing for the account every emulated ARN carries.
    arn: &'static str,
    /// Whether a payload for this kind has to be a JSON document.
    document: bool,
}

/// Every templated kind this service invokes, plus the kind that is handed no payload at all.
const TARGET_KINDS: &[TargetKind] = &[
    TargetKind {
        // AWS Lambda's `Invoke` carries the payload as `Payload`, "the JSON that you want to
        // provide to your Lambda function as input".
        case: "a function",
        arn: "arn:aws:lambda:eu-west-2:{account}:function:fn",
        document: true,
    },
    TargetKind {
        // Step Functions' `StartExecution` carries it as `Input`, "the string that contains
        // the JSON input data for the execution".
        case: "a state machine",
        arn: "arn:aws:states:eu-west-2:{account}:stateMachine:sm",
        document: true,
    },
    TargetKind {
        // Amazon EventBridge's `PutEvents` carries it as the entry's `Detail`, "a valid JSON
        // object".
        case: "an event bus",
        arn: "arn:aws:events:eu-west-2:{account}:event-bus/orders",
        document: true,
    },
    TargetKind {
        // Amazon ECS's `RunTask` is overridden by it: the payload is the run's `overrides`
        // document.
        case: "a cluster",
        arn: "arn:aws:ecs:eu-west-2:{account}:cluster/batch",
        document: true,
    },
    TargetKind {
        // Amazon SQS's `SendMessage` carries it as `MessageBody`, which is text.
        case: "a queue",
        arn: "arn:aws:sqs:eu-west-2:{account}:q",
        document: false,
    },
    TargetKind {
        // Amazon SNS's `Publish` carries it as `Message`, which is text.
        case: "a topic",
        arn: "arn:aws:sns:eu-west-2:{account}:topic",
        document: false,
    },
    TargetKind {
        // Amazon Kinesis's `PutRecord` carries it as the record's `Data`, which is bytes.
        case: "a stream",
        arn: "arn:aws:kinesis:eu-west-2:{account}:stream/s",
        document: false,
    },
    TargetKind {
        // A pipeline run carries the schedule's own parameters, so the payload reaches no
        // member at all and nothing about its form is claimed.
        case: "a pipeline",
        arn: "arn:aws:sagemaker:eu-west-2:{account}:pipeline/p",
        document: false,
    },
];

/// One payload: the text a write states, and where the reading of it stops — `None` for a
/// payload that IS a JSON document.
struct Payload {
    case: &'static str,
    input: &'static str,
    /// The one-based line and column the parse stops at, for a payload that is no document.
    stops_at: Option<(usize, usize)>,
}

/// Every payload form, documents and faults alike.
const PAYLOADS: &[Payload] = &[
    Payload {
        case: "a flat object",
        input: r#"{"marker":"flat","tenant":"b"}"#,
        stops_at: None,
    },
    Payload {
        case: "a nested object carrying every JSON type",
        input: r#"{"list":[1,2.5,-3,true,false,null],"empty":{},"unicode":"café ✓ 日本"}"#,
        stops_at: None,
    },
    Payload {
        case: "a top-level array",
        input: r#"[1,"two",{"three":3}]"#,
        stops_at: None,
    },
    Payload {
        case: "a JSON string, which is a document as much as an object is",
        input: r#""a line of plain text, as a document""#,
        stops_at: None,
    },
    Payload {
        case: "a number",
        input: "41",
        stops_at: None,
    },
    Payload {
        case: "a literal",
        input: "true",
        stops_at: None,
    },
    Payload {
        case: "the empty object",
        input: "{}",
        stops_at: None,
    },
    Payload {
        // The recorded case: the parse stops on the very first character.
        case: "text that is no document at all",
        input: "some plain text",
        stops_at: Some((1, 1)),
    },
    Payload {
        // A document that ran out: the position is where the next character would have gone.
        case: "an object that was never closed",
        input: r#"{"marker":"truncated""#,
        stops_at: Some((1, 22)),
    },
    Payload {
        // The document ends and then text follows it, so the parse stops on that text.
        case: "a document with text after it",
        input: r#"{"marker":"flat"} and then some"#,
        stops_at: Some((1, 19)),
    },
    Payload {
        // A fault on the SECOND line, so the reported position is not line 1 by default.
        case: "a multi-line document whose second line states no value",
        input: "{\n  \"marker\": oops\n}",
        stops_at: Some((2, 13)),
    },
];

/// A `CreateSchedule`/`UpdateSchedule` body whose target is `kind` and whose payload is
/// `input`. The role is only SHAPED like one: this router mounts no IAM, so nothing resolves
/// it, and what is under test is the payload.
fn schedule_body(kind: &TargetKind, input: &str) -> serde_json::Value {
    serde_json::json!({
        "ScheduleExpression": "rate(5 minutes)",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "Target": {
            "Arn": kind.arn.replace("{account}", account_id()),
            "RoleArn": format!("arn:aws:iam::{}:role/r", account_id()),
            "Input": input,
        }
    })
}

/// `GET /schedules/{Name}` as the parsed body it answers with.
async fn read_schedule(router: &MultiServiceRouter, name: &str) -> (u16, serde_json::Value) {
    call(router, "GET", &format!("/schedules/{name}"), None).await
}

/// The `Target.Input` a read answers with, or `None` when the stored target carries none.
fn stored_input(read: &serde_json::Value) -> Option<String> {
    read.get("Target")?
        .get("Input")?
        .as_str()
        .map(str::to_string)
}

/// Whether a row is refused, and with which sentence: a payload that is no document is refused
/// for a target handed one, and accepted everywhere else.
fn refusal_of(kind: &TargetKind, payload: &Payload) -> Option<String> {
    let (line, column) = payload.stops_at?;
    kind.document.then(|| expected_refusal(line, column))
}

/// A refusal of a payload: the status, the code and the whole sentence.
fn assert_refusal(
    case: &str,
    operation: &str,
    status: u16,
    answer: &serde_json::Value,
    expected: &str,
) {
    assert_eq!(
        (status, error_code(answer).as_str()),
        (400, "ValidationException"),
        "case {case:?}: {operation} must refuse it 400 ValidationException, got {status} {:?}",
        error_code(answer)
    );
    let message = error_message(answer);
    assert_eq!(
        message, expected,
        "case {case:?}: {operation} must state {expected:?}, got {message:?}"
    );
}

/// `CreateSchedule`: a payload its target accepts is stored and reads back verbatim; one no
/// occurrence of that target could carry is refused and nothing is persisted.
#[tokio::test]
async fn create_schedule_holds_the_payload_to_the_form_its_target_takes() {
    let router = scheduler_router();

    for (kind_index, kind) in TARGET_KINDS.iter().enumerate() {
        for (payload_index, payload) in PAYLOADS.iter().enumerate() {
            let case = format!("{} handed {}", kind.case, payload.case);
            let name = format!("created-{kind_index}-{payload_index}");
            let (status, answer) = call(
                &router,
                "POST",
                &format!("/schedules/{name}"),
                Some(schedule_body(kind, payload.input)),
            )
            .await;
            let (read_status, read) = read_schedule(&router, &name).await;

            match refusal_of(kind, payload) {
                None => {
                    assert_eq!(
                        status, 200,
                        "case {case:?}: CreateSchedule must accept the payload, got {status} {:?}",
                        error_message(&answer)
                    );
                    assert_eq!(
                        read_status, 200,
                        "case {case:?}: the schedule must be persisted, got {read_status} {:?}",
                        error_code(&read)
                    );
                    assert_eq!(
                        stored_input(&read).as_deref(),
                        Some(payload.input),
                        "case {case:?}: expected the payload stored verbatim, got {:?}",
                        stored_input(&read)
                    );
                }
                Some(expected) => {
                    assert_refusal(&case, "CreateSchedule", status, &answer, &expected);
                    assert_eq!(
                        (read_status, error_code(&read).as_str()),
                        (404, "ResourceNotFoundException"),
                        "case {case:?}: a refused create must persist nothing, got {read_status} \
                         {:?}",
                        error_code(&read)
                    );
                }
            }
        }
    }
}

/// `UpdateSchedule`: the same rule, on a schedule that already exists — an accepted payload
/// replaces the stored one, a refused payload leaves it exactly as it was.
#[tokio::test]
async fn update_schedule_holds_the_payload_to_the_form_its_target_takes() {
    let router = scheduler_router();

    for (kind_index, kind) in TARGET_KINDS.iter().enumerate() {
        for (payload_index, payload) in PAYLOADS.iter().enumerate() {
            let case = format!("{} handed {}", kind.case, payload.case);
            let name = format!("updated-{kind_index}-{payload_index}");
            let (status, answer) = call(
                &router,
                "POST",
                &format!("/schedules/{name}"),
                Some(schedule_body(kind, SEEDED_INPUT)),
            )
            .await;
            assert_eq!(
                status, 200,
                "setup for case {case:?}: CreateSchedule must succeed, got {status} {:?}",
                error_message(&answer)
            );

            let (status, answer) = call(
                &router,
                "PUT",
                &format!("/schedules/{name}"),
                Some(schedule_body(kind, payload.input)),
            )
            .await;
            let (read_status, read) = read_schedule(&router, &name).await;
            assert_eq!(
                read_status, 200,
                "case {case:?}: the schedule written in setup must still be readable, got \
                 {read_status} {:?}",
                error_code(&read)
            );

            match refusal_of(kind, payload) {
                None => {
                    assert_eq!(
                        status, 200,
                        "case {case:?}: UpdateSchedule must accept the payload, got {status} {:?}",
                        error_message(&answer)
                    );
                    assert_eq!(
                        stored_input(&read).as_deref(),
                        Some(payload.input),
                        "case {case:?}: expected the update applied verbatim, got {:?}",
                        stored_input(&read)
                    );
                }
                Some(expected) => {
                    assert_refusal(&case, "UpdateSchedule", status, &answer, &expected);
                    assert_eq!(
                        stored_input(&read).as_deref(),
                        Some(SEEDED_INPUT),
                        "case {case:?}: a refused update must leave the stored payload alone, got \
                         {:?}",
                        stored_input(&read)
                    );
                }
            }
        }
    }
}

/// The same payload travels one way for one target kind and the other way for another: the
/// text the recorded Lambda target is refused for is accepted for a queue target, in the SAME
/// store and the same Region, and reads back verbatim there.
///
/// This is the contrast the rule rests on, so it is asserted on its own rather than only as
/// two rows of the tables above.
#[tokio::test]
async fn one_text_is_refused_for_a_function_and_taken_for_a_queue() {
    let router = scheduler_router();
    let text = "some plain text";
    let function = TargetKind {
        case: "a function",
        arn: "arn:aws:lambda:eu-west-2:{account}:function:relay",
        document: true,
    };
    let queue = TargetKind {
        case: "a queue",
        arn: "arn:aws:sqs:eu-west-2:{account}:relay",
        document: false,
    };

    let (status, answer) = call(
        &router,
        "POST",
        "/schedules/function-handed-text",
        Some(schedule_body(&function, text)),
    )
    .await;
    assert_refusal(
        "a function handed plain text",
        "CreateSchedule",
        status,
        &answer,
        &expected_refusal(1, 1),
    );

    let (status, answer) = call(
        &router,
        "POST",
        "/schedules/queue-handed-text",
        Some(schedule_body(&queue, text)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: the same text must be taken for a queue target, got {status} {:?}",
        "a queue handed plain text",
        error_message(&answer)
    );
    let (read_status, read) = read_schedule(&router, "queue-handed-text").await;
    assert_eq!(
        (read_status, stored_input(&read).as_deref()),
        (200, Some(text)),
        "case {:?}: expected the text delivered to the queue target stored verbatim, got \
         {read_status} {read}",
        "a queue handed plain text"
    );

    // Nothing of the refused create is in the store: the group lists only the schedule that
    // WAS written.
    let (status, listed) = call(&router, "GET", "/schedules", None).await;
    let names: Vec<&str> = listed["Schedules"]
        .as_array()
        .unwrap_or_else(|| panic!("ListSchedules answered {status} {listed}"))
        .iter()
        .filter_map(|schedule| schedule["Name"].as_str())
        .collect();
    assert_eq!(
        names,
        vec!["queue-handed-text"],
        "case {:?}: expected only the accepted schedule in {REGION}, got {names:?}",
        "a refused create writes nothing"
    );
}

/// A UNIVERSAL target's `Input` is the REQUEST of the operation its ARN names rather than a
/// payload handed to a member, so this rule claims nothing about its form: text that is no
/// document is taken and stored, and what such a target IS held to — the members that
/// operation's request requires — is its own requirement, stated in its own sentence.
#[tokio::test]
async fn a_universal_targets_input_is_not_read_as_a_payload_document() {
    let router = scheduler_router();
    let universal = TargetKind {
        case: "a universal target",
        arn: "arn:aws:scheduler:::aws-sdk:sqs:sendMessage",
        document: false,
    };

    // Text that is no JSON document at all: it states no request either, which is left to the
    // occurrence to report rather than refused as a malformed payload here.
    let case = "a universal target handed text that is no document";
    let text = "send the message";
    let (status, answer) = call(
        &router,
        "POST",
        "/schedules/universal-handed-text",
        Some(schedule_body(&universal, text)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedule must take it, got {status} {:?}",
        error_message(&answer)
    );
    let (read_status, read) = read_schedule(&router, "universal-handed-text").await;
    assert_eq!(
        (read_status, stored_input(&read).as_deref()),
        (200, Some(text)),
        "case {case:?}: expected the Input stored verbatim, got {read_status} {read}"
    );

    // A document that IS JSON and states the request's members is taken as well, so what the
    // kind is judged on is the request rather than the form.
    let case = "a universal target handed the operation's own request";
    let request = serde_json::json!({ "QueueUrl": "http://127.0.0.1/q", "MessageBody": "m" })
        .to_string();
    let (status, answer) = call(
        &router,
        "POST",
        "/schedules/universal-handed-a-request",
        Some(schedule_body(&universal, &request)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedule must take it, got {status} {:?}",
        error_message(&answer)
    );
}
