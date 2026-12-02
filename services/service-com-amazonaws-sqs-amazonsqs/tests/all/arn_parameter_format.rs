// SPDX-License-Identifier: CC0-1.0

//! How a value supplied where an ARN is expected that is not written as one is refused,
//! driven over the wire (`POST /` with `X-Amz-Target: AmazonSQS.<Operation>`) through the
//! shared harness in [`super::support`].
//!
//! The rule under test: a value that is not ARN-shaped names no resource of any endpoint, so
//! it is a fault in that PARAMETER'S VALUE and not an address fault — HTTP 400
//! `InvalidParameterValue`, reading `You must use this format to specify the <Parameter>:
//! arn:<partition>:<service>:<region>:<account-id>:<resource-id>`, with the legacy query
//! report every error of this `awsQueryCompatible` service carries. The angle-bracketed
//! fields are Amazon SQS's own placeholders for the parts of an ARN, so the only variable
//! part of the sentence is the parameter the value was supplied for; the value itself is not
//! echoed, because what the caller has to act on is the format it did not follow.
//!
//! A well-formed ARN naming a queue this account does not have in the region the call was
//! made in is a different fault — the resource it named does not exist — and stays
//! `ResourceNotFoundException`, which the move-task suites
//! ([`super::message_move_task`], [`super::list_message_move_tasks`]) span.
//!
//! The rows span what the rule generalises over: the FORM of the value (a bare word, an
//! empty one, a value carrying only the ARN prefix, one with a segment too few, one with an
//! empty region segment, one whose resource segment is longer than a queue name may be, and
//! a value of another shape entirely), the PARAMETER it is supplied for (`SourceArn` and
//! `DestinationArn`) and the OPERATION that takes it.

use serde_json::{json, Value};
use service_com_amazonaws_sqs_amazonsqs::state::MAX_QUEUE_NAME_LENGTH;

use super::support::{
    account, call_with_headers, dead_letter_queue, emulator, error_code, error_shape,
    QUERY_ERROR_HEADER,
};

/// The class a parameter-value refusal names in the body — the shape id of the request
/// framework in front of Amazon SQS — the code a client knows it by, and the status it
/// carries.
const SHAPE: &str = "com.amazon.coral.service#InvalidParameterValueException";
const CODE: &str = "InvalidParameterValue";
const STATUS: u16 = 400;

/// The legacy query report it travels under, beside the fault side a refusal the caller
/// caused is reported with.
const QUERY_REPORT: &str = "InvalidParameterValue;Sender";

/// The sentence the refusal carries: the format an ARN has, with the parameter the value was
/// supplied for filled in and the angle-bracketed fields left exactly as Amazon SQS writes
/// them.
fn arn_format_message(parameter: &str) -> String {
    format!(
        "You must use this format to specify the {parameter}: \
         arn:<partition>:<service>:<region>:<account-id>:<resource-id>"
    )
}

/// Every form of value that is not written as an ARN.
///
/// The catalog is the ARN grammar read negatively: the six colon-separated fields the
/// sentence above names, so a value with fewer of them, with one of them empty, or with no
/// colon at all is none — and neither is a resource segment longer than a queue name may be
/// ("A queue name can have up to 80 characters", `CreateQueueRequest$QueueName`).
fn values_that_are_no_arn() -> Vec<(&'static str, String)> {
    vec![
        ("a bare word", "not-an-arn".to_string()),
        ("a value carrying no text", String::new()),
        ("the ARN prefix alone", "arn:".to_string()),
        (
            "a segment too few",
            format!("arn:aws:sqs:{}:queue-name", account()),
        ),
        (
            "an empty region segment",
            format!("arn:aws:sqs::{}:queue-name", account()),
        ),
        (
            "an empty resource segment",
            format!("arn:aws:sqs:us-east-1:{}:", account()),
        ),
        (
            "a resource segment longer than a queue name may be",
            format!(
                "arn:aws:sqs:us-east-1:{}:{}",
                account(),
                "q".repeat(MAX_QUEUE_NAME_LENGTH + 1)
            ),
        ),
        (
            "a value of another shape entirely",
            "https://sqs.us-east-1.amazonaws.com/000000000000/queue-name".to_string(),
        ),
    ]
}

/// Assert one refusal: the class, the code, the status, the sentence naming `parameter`, and
/// the legacy report beside them.
fn assert_refused(case: &str, status: u16, headers: &http::HeaderMap, answer: &Value, parameter: &str) {
    let expected = arn_format_message(parameter);
    assert_eq!(
        (
            status,
            error_code(answer),
            answer
                .get("message")
                .or_else(|| answer.get("Message"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        ),
        (STATUS, CODE.to_string(), expected.clone()),
        "case {case}: expected a {STATUS} {CODE} reading {expected:?}, got {status} with \
         {answer}"
    );
    assert_eq!(
        (
            error_shape(answer),
            headers
                .get(QUERY_ERROR_HEADER)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string(),
        ),
        (SHAPE.to_string(), QUERY_REPORT.to_string()),
        "case {case}: expected the framework's shape and the legacy report, got {answer}"
    );
}

/// Every operation that takes a queue ARN refuses a value that is not written as one with
/// the format that parameter publishes.
#[tokio::test]
async fn a_value_that_is_no_arn_is_refused_with_the_format_the_parameter_publishes() {
    let router = emulator();
    // A dead-letter queue, so the `SourceArn` of the rows that drive `DestinationArn` is one
    // a task could really be started for and the refusal can only be about the destination.
    let (_, dead_letter_arn, _) = dead_letter_queue(&router, "arn-format").await;

    for (case, value) in values_that_are_no_arn() {
        for operation in ["StartMessageMoveTask", "ListMessageMoveTasks"] {
            let (status, headers, answer) = call_with_headers(
                &router,
                operation,
                &json!({"SourceArn": &value}),
            )
            .await;
            assert_refused(
                &format!("{operation} on a SourceArn that is {case}"),
                status,
                &headers,
                &answer,
                "SourceArn",
            );
        }

        // The same rule for the other ARN parameter of the same operation: the refusal names
        // the parameter the bad value was supplied for.
        let (status, headers, answer) = call_with_headers(
            &router,
            "StartMessageMoveTask",
            &json!({"SourceArn": &dead_letter_arn, "DestinationArn": &value}),
        )
        .await;
        if value.is_empty() {
            // "If this field is left blank, the messages will be redriven back to their
            // respective original source queues" — a destination carrying no text names no
            // destination rather than a malformed one, so it is not refused at all.
            assert_eq!(
                status, 200,
                "case a DestinationArn carrying no text: the field may be left blank, got \
                 {status} with {answer}"
            );
            continue;
        }
        assert_refused(
            &format!("StartMessageMoveTask on a DestinationArn that is {case}"),
            status,
            &headers,
            &answer,
            "DestinationArn",
        );
    }
}
