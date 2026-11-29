// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for an `arn:aws:states:::sns:publish` `Task` whose `Message` is a
//! DOCUMENT, and for the callback (`.waitForTaskToken`) form of that publish, driven
//! over each service's own wire protocol through the production `MultiServiceRouter`
//! with Step Functions, SNS and SQS mounted on ONE engine.
//!
//! The rule under test: a member of an integration's request that the invoked operation
//! types as a STRING carries the JSON TEXT of the document the state built — `Publish`'s
//! `Message` targets the `message` string shape, so a message written as a document is
//! serialized into it and the subscriber receives that text. Nothing about the pattern
//! after the action changes it, so the callback form publishes the same document: the
//! `taskToken` the state read from the context object travels inside the notification,
//! the execution waits at the state, and the `SendTaskSuccess` quoting that token
//! finishes the task with the output it reported.
//!
//! The rows differ along what the rule generalises over: the SHAPE of the value the
//! message is written as (a flat object, a nested one, an array, a number, a boolean, and
//! text, which goes through as it stands), and — for the callback — the shape of the
//! output the answer reports.
//!
//! The router, the two wire protocols and the one-`Task` definition are
//! `tests/all/form_protocol_integration.rs`'s, and the topic-with-a-subscribed-queue
//! chain is `tests/all/sns_publish_task_integration.rs`'s; `tests/all/main.rs` is one
//! crate root, so each is driven rather than copied.

use std::time::Duration;

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::read_task_token;

use crate::form_protocol_integration::{task, Chain};
use crate::sns_publish_task_integration::{drain, topic_with_subscriber};
use crate::state_machine_lifecycle::{string, ROLE_ARN};

/// How long a poll below waits for something the execution owes before giving up —
/// generous, because what each one waits for is the CONDITION and never this span.
const SETTLE_DEADLINE: Duration = Duration::from_secs(90);

/// How long one poll pauses between looks.
const POLL_PAUSE: Duration = Duration::from_millis(25);

/// Create the state machine `name` with `definition` and start one execution of it,
/// answering that execution's ARN.
async fn started(chain: &Chain, name: &str, definition: &Value) -> String {
    let created = chain
        .sfn(
            "CreateStateMachine",
            &json!({
                "name": name,
                "definition": definition.to_string(),
                "roleArn": ROLE_ARN,
            }),
        )
        .await;
    let machine = string(&created, "stateMachineArn");
    let begun = chain
        .sfn(
            "StartExecution",
            &json!({ "stateMachineArn": machine, "name": "only", "input": "{}" }),
        )
        .await;
    string(&begun, "executionArn")
}

/// Describe `execution_arn` until it reports `status`, and answer what it then says.
async fn reported_as(chain: &Chain, case: &str, execution_arn: &str, status: &str) -> Value {
    let deadline = ::tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = chain
            .sfn("DescribeExecution", &json!({ "executionArn": execution_arn }))
            .await;
        if described.get("status").and_then(Value::as_str) == Some(status) {
            return described;
        }
        assert!(
            ::tokio::time::Instant::now() < deadline,
            "case {case:?}: expected {execution_arn} to report {status}, got {described:?}"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The notification the subscribed queue at `url` receives, as the envelope document it
/// carries — waited for rather than slept for.
async fn notified(chain: &Chain, case: &str, url: &str) -> Value {
    let deadline = ::tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        if let Some(body) = drain(chain, url).await.into_iter().next() {
            return serde_json::from_str(&body).unwrap_or_else(|error| {
                panic!("case {case:?}: the notification is JSON ({error}): {body:?}")
            });
        }
        assert!(
            ::tokio::time::Instant::now() < deadline,
            "case {case:?}: expected a notification on {url}"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The text a value written in the `Message` parameter is published as: a document's own
/// JSON text, and a string as it stands — the reading `Publish`'s string-typed member
/// gives whatever the state wrote.
fn published_text(message: &Value) -> String {
    match message.as_str() {
        Some(text) => text.to_string(),
        None => message.to_string(),
    }
}

/// A `Message` parameter written as a DOCUMENT is published as that document's JSON
/// text: the subscriber receives the text, it parses back to what the state wrote, and
/// the execution succeeds with the publish's own answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_object_message_is_published_as_its_json_text() {
    let chain = Chain::new();
    let (topic, url) = topic_with_subscriber(&chain, "documents").await;

    // (case, the value the `Message` parameter is written as)
    let rows: &[(&str, Value)] = &[
        (
            "a flat object",
            json!({ "orderId": "A-1", "total": 17 }),
        ),
        (
            "an object nesting another object and a list",
            json!({ "order": { "id": "A-2", "items": ["x", "y"] }, "paid": true }),
        ),
        ("an empty object", json!({})),
        ("an array of mixed values", json!([1, "two", { "three": 3 }])),
        ("a number", json!(17)),
        ("a boolean", json!(true)),
        (
            // Text is what the operation's member types, so it travels untouched —
            // including text that is itself a JSON document.
            "text, which goes through as it stands",
            json!("a plain notification"),
        ),
        ("text that is itself JSON", json!(r#"{"already":"text"}"#)),
    ];

    for (index, (case, message)) in rows.iter().enumerate() {
        let execution = started(
            &chain,
            &format!("document-{index}"),
            &task(
                "arn:aws:states:::sns:publish",
                json!({ "TopicArn": topic, "Message": message }),
            ),
        )
        .await;
        let described = reported_as(&chain, case, &execution, "SUCCEEDED").await;

        // The task's result is the publish's own answer, so the notification below is
        // the one it reported.
        let produced: Value = serde_json::from_str(&string(&described, "output"))
            .unwrap_or_else(|why| panic!("case {case:?}: expected JSON output ({why}): {described:?}"));
        let message_id = produced
            .get("MessageId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            !message_id.is_empty(),
            "case {case:?}: the result carries the MessageId SNS answered, got {produced}"
        );

        let envelope = notified(&chain, case, &url).await;
        let expected = published_text(message);
        let delivered = envelope
            .get("Message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            delivered, expected,
            "case {case:?}: expected the message {expected:?}, got {delivered:?}"
        );
        assert_eq!(
            envelope.get("MessageId").and_then(Value::as_str),
            Some(message_id.as_str()),
            "case {case:?}: the delivered notification is the publish the task reported, \
             got {envelope}"
        );
        // A document round-trips: what the subscriber parses out of the text is what
        // the state wrote.
        if !message.is_string() {
            let parsed: Value = serde_json::from_str(delivered).unwrap_or_else(|why| {
                panic!("case {case:?}: the published text is JSON ({why}): {delivered:?}")
            });
            assert_eq!(
                &parsed, message,
                "case {case:?}: expected the published text to parse back to {message}, \
                 got {parsed}"
            );
        }
    }
}

/// An `sns:publish.waitForTaskToken` `Task` publishes the notification carrying the task
/// token, waits, and is finished by the `SendTaskSuccess` quoting that token: the
/// execution then succeeds with the output the answer reported.
///
/// The token asserted here is one that really TRAVELLED: it is read back out of the
/// notification the subscribed queue received, and that exact value is what answers.
///
/// The rows differ along the shape of the output the answer reports, which is the state's
/// own result.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wait_for_task_token_publish_resumes_with_the_callback_output() {
    let chain = Chain::new();
    let (topic, url) = topic_with_subscriber(&chain, "callbacks").await;

    // (case, the output the `SendTaskSuccess` reports)
    let rows: &[(&str, Value)] = &[
        (
            "an object output",
            json!({ "approved": true, "by": "the worker outside" }),
        ),
        ("a list output", json!([{ "step": 1 }, { "step": 2 }])),
        ("a scalar output", json!("done")),
    ];

    for (index, (case, output)) in rows.iter().enumerate() {
        let definition = task(
            "arn:aws:states:::sns:publish.waitForTaskToken",
            json!({
                "TopicArn": topic,
                "Message": { "Input.$": "$", "TaskToken.$": "$$.Task.Token" },
            }),
        );
        let execution = started(&chain, &format!("callback-{index}"), &definition).await;

        // The publish happened and the token went with it: the notification's message
        // is the document the state built, as JSON text, and it carries a token this
        // service issued for THIS execution.
        let envelope = notified(&chain, case, &url).await;
        let delivered = envelope
            .get("Message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let message: Value = serde_json::from_str(delivered).unwrap_or_else(|why| {
            panic!("case {case:?}: the published message is JSON ({why}): {delivered:?}")
        });
        let token = message
            .get("TaskToken")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected a TaskToken in {message}"))
            .to_string();
        let named = read_task_token(&token).unwrap_or_else(|| {
            panic!("case {case:?}: expected a token this service issued, got {token:?}")
        });
        assert_eq!(
            named, execution,
            "case {case:?}: expected the token to name {execution}, got {named}"
        );

        // Nothing has answered yet, so the call's own response did not finish the task.
        let waiting = chain
            .sfn("DescribeExecution", &json!({ "executionArn": execution }))
            .await;
        assert_eq!(
            waiting.get("status").and_then(Value::as_str),
            Some("RUNNING"),
            "case {case:?}: an unanswered callback task keeps the execution running, got \
             {waiting:?}"
        );

        // The answer finishes the task, and what it reported is the state's result.
        chain
            .sfn(
                "SendTaskSuccess",
                &json!({ "taskToken": token, "output": output.to_string() }),
            )
            .await;
        let settled = reported_as(&chain, case, &execution, "SUCCEEDED").await;
        let reported: Value = serde_json::from_str(&string(&settled, "output"))
            .unwrap_or_else(|why| panic!("case {case:?}: expected JSON output ({why}): {settled:?}"));
        assert_eq!(
            &reported, output,
            "case {case:?}: expected the callback's output {output}, got {reported}"
        );
    }
}
