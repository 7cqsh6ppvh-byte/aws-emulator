// SPDX-License-Identifier: CC0-1.0

//! Toggling a live pipe's run state through `UpdatePipe(DesiredState)` on the emulator a client
//! STARTS — the built binary, on its own port, request authentication on, every service mounted
//! and each call signed over TLS.
//!
//! RULE: a pipe consumes its source only while its own record rests in `RUNNING`, and which call
//! moved it there is nothing to the data plane — so `UpdatePipe(DesiredState="STOPPED")` suspends
//! the consumption (the record settles on `CurrentState` `STOPPED` and HOLDS there, a record sent
//! afterwards reaches no target and stays visible and counted on the source) and
//! `UpdatePipe(DesiredState="RUNNING")` resumes it, delivering what the stop withheld. What the
//! target receives is the payload the producer sent, BYTE FOR BYTE: the pipe's `InputTemplate` is
//! `<$.body>`, which selects the record's own body, so a delivery that re-spelled the document it
//! carried — a number re-rendered, whitespace dropped — is a defect the payloads below show.
//!
//! `services/service-com-amazonaws-pipes-pipes/tests/all/pipe_desired_state.rs` spans the same
//! toggle in process over a table of batching parameters and backlog sizes;
//! `crate::pipes_stopped_pipe_holds_its_state_under_repeated_reads` spans what a client polling the
//! record over the whole withholding span is told. What is asserted HERE is the client's own path:
//! the pipe is created, toggled and described over signed HTTPS against the started binary, each
//! queue is read with the long-polling receive a consumer writes and DRAINED as it is read, so the
//! contents of the target are exact rather than a search over what accumulated.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::query_wire::opt_element;
use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;

/// The `PipeState` a pipe meant to run rests in, and the one a stopped pipe rests in. Source: the
/// `PipeState` enum of
/// `services/service-com-amazonaws-pipes-pipes/smithy-model/com-amazonaws-pipes-pipes.json`.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// The payload delivered while the pipe runs, and the one the stop withholds. Each is spelled so
/// that any re-serialisation of the `<$.body>` render would show: a trailing zero on a fraction
/// that a JSON writer drops (`1.50` -> `1.5`), and a document whose newlines and indentation no
/// re-render keeps.
const CONTROL_PAYLOAD: &str = r#"{"marker": "control", "amount": 1.50}"#;
const WITHHELD_PAYLOAD: &str = "{\n  \"marker\": \"held\",\n  \"amount\": 2.70,\n  \"note\": \"sent while stopped\"\n}";

/// How long work the pipe has to do is given before this suite fails. Well above the span a pipe's
/// own transitions take and the interval its poller runs at, so a wait that runs out means the pipe
/// did not do the work at all rather than that the host was busy.
const BUDGET: Duration = Duration::from_secs(60);

/// How long a state the rule says HOLDS is re-read for, and how long a queue is watched for a
/// delivery the rule says is never made. Both prove a negative, so neither is a budget a server
/// answer can shorten; they are as short as a window that would catch a pipe still polling at its
/// own interval can be.
const HOLD: Duration = Duration::from_secs(3);
const QUIET: Duration = Duration::from_secs(3);

/// How long between two looks when a wait is for a condition.
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// How long a receive of a queue waits for a message to turn up: a consumer waits ON the queue
/// rather than spinning on it, and "if a message is available, the call returns sooner than
/// `WaitTimeSeconds`" (`ReceiveMessageRequest$WaitTimeSeconds`).
const LONG_POLL_SECONDS: i64 = 1;

/// `TargetParameters.InputTemplate`: `<$.body>` selects the record's own body, so a delivered
/// message carries the source body verbatim.
const BODY_TEMPLATE: &str = "<$.body>";

/// The source attribute a withheld record is counted in: "the approximate number of messages
/// available for retrieval from the queue" (`GetQueueAttributes`).
const VISIBLE_ATTRIBUTE: &str = "ApproximateNumberOfMessages";

/// Every Amazon SQS call this pipe's stages make, each allowed on exactly the queue it is made on.
const SOURCE_CALLS: [&str; 3] = [
    "sqs:ReceiveMessage",
    "sqs:DeleteMessage",
    "sqs:GetQueueAttributes",
];

/// RULE: see the module docs.
#[test]
fn update_pipe_desired_state_halts_and_resumes_delivery_on_a_started_emulator() {
    let case = "started-desired-state-toggle";
    let started = Started::start();

    let (source_url, source_arn) = given_queue(&started, case, &format!("{case}-src"));
    let (target_url, target_arn) = given_queue(&started, case, &format!("{case}-tgt"));
    let role_arn = given_role(
        &started,
        case,
        &format!("{case}-role"),
        &source_arn,
        &target_arn,
    );

    let created = pipes(
        &started,
        case,
        "POST",
        &format!("/v1/pipes/{case}"),
        Some(json!({
            "Source": source_arn,
            "Target": target_arn,
            "RoleArn": role_arn,
            "DesiredState": RUNNING,
            "SourceParameters": { "SqsQueueParameters": { "BatchSize": 1 } },
            "TargetParameters": { "InputTemplate": BODY_TEMPLATE },
        })),
    );
    assert!(
        created["CurrentState"].as_str().is_some(),
        "case {case:?}: CreatePipe must report a CurrentState, got {created}"
    );
    let reported = wait_for_state(&started, case, RUNNING);
    assert_eq!(
        reported, RUNNING,
        "case {case:?}: the pipe reports {reported}, so it polls nothing"
    );

    // The control: a pipe whose record rests in RUNNING does move a record, so a payload that is
    // missing later is missing because the pipe was stopped. What the target holds is read whole —
    // the delivery, its rendering, and that there is exactly one of it.
    send(&started, case, &source_url, CONTROL_PAYLOAD);
    let mut delivered = collect_at_least(&started, case, &target_url, 1);
    delivered.extend(collect_during(&started, case, &target_url, QUIET));
    assert_eq!(
        delivered,
        vec![CONTROL_PAYLOAD.to_string()],
        "case {case:?}: expected a RUNNING pipe to deliver the control payload byte for byte and \
         once; the emulator's log:\n{}",
        started.log()
    );

    // Stopped through UpdatePipe's DesiredState, which is what a client declaring the state rather
    // than calling StopPipe sends.
    let stopped = toggle(&started, case, &role_arn, STOPPED);
    assert_eq!(
        stopped["DesiredState"].as_str(),
        Some(STOPPED),
        "case {case:?}: UpdatePipe must echo the DesiredState it was asked for, got {stopped}"
    );
    let reported = wait_for_state(&started, case, STOPPED);
    assert_eq!(
        reported, STOPPED,
        "case {case:?}: the pipe reports CurrentState {reported} after the stop"
    );

    // It HOLDS there: the state is the record's own, so re-reading it does not move it.
    let holding_until = Instant::now() + HOLD;
    while Instant::now() < holding_until {
        let described = pipes(&started, case, "GET", &format!("/v1/pipes/{case}"), None);
        assert_eq!(
            (
                described["CurrentState"].as_str(),
                described["DesiredState"].as_str()
            ),
            (Some(STOPPED), Some(STOPPED)),
            "case {case:?}: a pipe stopped through UpdatePipe must hold STOPPED, got {described}"
        );
        std::thread::sleep(LOOK_AGAIN);
    }

    // The record sent while it is stopped: nothing is delivered — the target was drained as it was
    // read, so anything arriving now is a delivery — and nothing is consumed, so the record is
    // still WAITING on the source and counted there.
    send(&started, case, &source_url, WITHHELD_PAYLOAD);
    let quiet = collect_during(&started, case, &target_url, QUIET);
    assert!(
        quiet.is_empty(),
        "case {case:?}: a pipe stopped through UpdatePipe must deliver nothing, got {quiet:?}; the \
         emulator's log:\n{}",
        started.log()
    );
    let counted = wait_for_visible(&started, case, &source_url, 1);
    assert_eq!(
        counted, 1,
        "case {case:?}: the withheld record must stay visible and counted on the source, \
         {VISIBLE_ATTRIBUTE} reads {counted}"
    );

    // And back: the same member resumes the pipe, which then delivers exactly what it withheld.
    let resumed = toggle(&started, case, &role_arn, RUNNING);
    assert_eq!(
        resumed["DesiredState"].as_str(),
        Some(RUNNING),
        "case {case:?}: UpdatePipe must echo the DesiredState it was asked for, got {resumed}"
    );
    let reported = wait_for_state(&started, case, RUNNING);
    assert_eq!(
        reported, RUNNING,
        "case {case:?}: the pipe reports CurrentState {reported} after the resume"
    );
    let mut drained = collect_at_least(&started, case, &target_url, 1);
    drained.extend(collect_during(&started, case, &target_url, QUIET));
    assert_eq!(
        drained,
        vec![WITHHELD_PAYLOAD.to_string()],
        "case {case:?}: expected the record withheld by the stop, byte for byte and once, after \
         the resume; the emulator's log:\n{}",
        started.log()
    );
    let left = wait_for_visible(&started, case, &source_url, 0);
    assert_eq!(
        left, 0,
        "case {case:?}: a delivered record is deleted from the source, {left} are still waiting"
    );
}

/// `UpdatePipe` carrying the state the caller wants the pipe in — and `RoleArn`, which the request
/// requires — answered as the parsed body of a call this suite asserts succeeded.
fn toggle(started: &Started, case: &str, role_arn: &str, desired_state: &str) -> Value {
    pipes(
        started,
        case,
        "PUT",
        &format!("/v1/pipes/{case}"),
        Some(json!({ "RoleArn": role_arn, "DesiredState": desired_state })),
    )
}

/// One pipes call over signed HTTPS, asserted to have answered 200, with its body parsed.
fn pipes(started: &Started, case: &str, method: &str, path: &str, body: Option<Value>) -> Value {
    let payload = body
        .map(|body| body.to_string().into_bytes())
        .unwrap_or_default();
    let (status, text) = started.call(
        "pipes",
        method,
        path,
        &[("content-type", "application/json")],
        payload,
    );
    assert_eq!(
        status, 200,
        "case {case:?}: {method} {path} answered {status} {text}; the emulator's log:\n{}",
        started.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One Amazon SQS call over signed HTTPS, asserted to have answered 200, with its body parsed.
fn sqs(started: &Started, case: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = started.rpc(
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "application/x-amz-json-1.0",
        body,
    );
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} answered {status} {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// A queue created the way a client creates one, answered as its URL and the ARN the queue itself
/// reports.
fn given_queue(started: &Started, case: &str, name: &str) -> (String, String) {
    let created = sqs(started, case, "CreateQueue", &json!({ "QueueName": name }));
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        started,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    );
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    (url, arn)
}

/// A role trusting EventBridge Pipes and allowing exactly the calls this pipe's stages make:
/// [`SOURCE_CALLS`] on the source queue and the delivery on the target.
fn given_role(
    started: &Started,
    case: &str,
    name: &str,
    source_arn: &str,
    target_arn: &str,
) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "pipes.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, created) = started.form_call(
        "iam",
        "2010-05-08",
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    );
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole answered {status} {created}"
    );
    let arn =
        opt_element(&created, "Arn").unwrap_or_else(|| panic!("case {case:?}: no Arn in {created}"));
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [
            { "Effect": "Allow", "Action": SOURCE_CALLS, "Resource": source_arn },
            { "Effect": "Allow", "Action": "sqs:SendMessage", "Resource": target_arn },
        ],
    })
    .to_string();
    let (status, written) = started.form_call(
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "move-records"),
            ("PolicyDocument", &document),
        ],
    );
    assert_eq!(
        status, 200,
        "case {case:?}: PutRolePolicy answered {status} {written}"
    );
    arn
}

/// Send one body to `url`, as a producer does.
fn send(started: &Started, case: &str, url: &str, body: &str) {
    let answered = sqs(
        started,
        case,
        "SendMessage",
        &json!({ "QueueUrl": url, "MessageBody": body }),
    );
    assert!(
        answered["MessageId"].as_str().is_some(),
        "case {case:?}: SendMessage reported no MessageId: {answered}"
    );
}

/// Every body waiting at `url`, TAKEN OFF it: each message received is deleted, the way a consumer
/// finishes with one, so what this suite collects is the queue's contents once and a later look
/// sees only what arrived after it.
fn drain(started: &Started, case: &str, url: &str) -> Vec<String> {
    let received = sqs(
        started,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": LONG_POLL_SECONDS,
        }),
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut bodies = Vec::new();
    for message in &messages {
        bodies.push(message["Body"].as_str().unwrap_or_default().to_string());
        let handle = message["ReceiptHandle"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no ReceiptHandle in {message}"));
        sqs(
            started,
            case,
            "DeleteMessage",
            &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
        );
    }
    bodies
}

/// Collect from `url` until it has handed over at least `wanted` bodies or the budget runs out,
/// answered as everything collected — so a wait that runs out fails on what the queue did hold.
fn collect_at_least(started: &Started, case: &str, url: &str, wanted: usize) -> Vec<String> {
    let giving_up_at = Instant::now() + BUDGET;
    let mut collected = Vec::new();
    while collected.len() < wanted && Instant::now() < giving_up_at {
        collected.extend(drain(started, case, url));
    }
    collected
}

/// Collect from `url` for `window`: what a delivery that was going to be made would have arrived
/// in, which is what makes its absence an answer rather than a race.
fn collect_during(started: &Started, case: &str, url: &str, window: Duration) -> Vec<String> {
    let watching_until = Instant::now() + window;
    let mut collected = Vec::new();
    while Instant::now() < watching_until {
        collected.extend(drain(started, case, url));
    }
    collected
}

/// Wait until the pipe reports `state`, answered as the `CurrentState` it reported last.
fn wait_for_state(started: &Started, case: &str, state: &str) -> String {
    let giving_up_at = Instant::now() + BUDGET;
    loop {
        let described = pipes(started, case, "GET", &format!("/v1/pipes/{case}"), None);
        let reported = described["CurrentState"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if reported == state {
            return reported;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: expected the pipe to reach {state}, it reports {reported:?}; the \
             emulator's log:\n{}",
            started.log()
        );
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// Wait until `url` reports `wanted` records available for retrieval, answered as the count it
/// reported last.
fn wait_for_visible(started: &Started, case: &str, url: &str, wanted: i64) -> i64 {
    let giving_up_at = Instant::now() + BUDGET;
    loop {
        let answered = sqs(
            started,
            case,
            "GetQueueAttributes",
            &json!({ "QueueUrl": url, "AttributeNames": [VISIBLE_ATTRIBUTE] }),
        );
        let reported = answered["Attributes"][VISIBLE_ATTRIBUTE]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: GetQueueAttributes reported no {VISIBLE_ATTRIBUTE}: {answered}"
                )
            })
            .parse::<i64>()
            .unwrap_or_else(|error| {
                panic!("case {case:?}: {VISIBLE_ATTRIBUTE} is no count: {error}")
            });
        if reported == wanted || Instant::now() >= giving_up_at {
            return reported;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}
