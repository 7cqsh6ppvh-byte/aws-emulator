// SPDX-License-Identifier: CC0-1.0

//! The CloudFormation-declared pipe of
//! [`crate::cfn_declared_pipe_delivers_to_a_long_polling_consumer`], driven against the emulator
//! a client STARTS: the built binary, on its own port, with request authentication on, reached
//! over TLS with SigV4-signed calls.
//!
//! RULE: **a template-provisioned `AWS::Pipes::Pipe` with an Amazon SQS source and a Lambda
//! target delivers its source record to that target — whose own effect is what a client observes
//! — and the delivery is handed to a consumer whose `ReceiveMessage` long poll of the
//! destination was ALREADY IN FLIGHT before the record was sent; and that holds on the emulator
//! as it is STARTED, not only on a router a test assembles in its own process.**
//!
//! The in-process suite spans what the rule generalises over (the reading the consumer does, the
//! count of records moved, and the permission differential beside it in
//! [`crate::cfn_pipes_missing_role_differential`]). The emulator a client runs is a different
//! configuration of the same code: the credentials are verified, each call arrives over its own
//! TLS connection, and the pipe's own poll, its target invocation and the handler's own SDK call
//! are all made on the binary's own multi-thread runtime. This suite is the one that pins the
//! long poll THERE — a client's read standing open across the whole of the deployment's own
//! delivery — because a delivery only a read begun afterwards can see is a failure a client sees
//! and no suite reports. ONE deployment is driven here, because starting the binary costs what
//! starting the emulator costs.
//!
//! Nothing here invokes the function: the only data-plane calls are the one `SendMessage` that
//! puts a record on the source queue and the reads of the result queue. Every body read back off
//! the result queue was sent by the handler's own `boto3` call out of the batch the pipe handed
//! it. Every assertion quotes the emulator's own log, which is where a delivery that could not be
//! made says so — on a started binary that log is the only account of what the pipe's own task
//! did, so this is the leg a non-delivery is DIAGNOSED from.
//!
//! Every wait is on a CONDITION with a generous deadline, and nothing asserts on elapsed time.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_declared_pipe_delivers_to_a_long_polling_consumer::template;
use crate::cfn_deployed_pipeline_on_a_started_emulator::{deployed, output, Started};

/// The `PipeState` a pipe whose `DesiredState` is `RUNNING` comes to rest in.
const RUNNING: &str = "RUNNING";

/// How long the deployment, the pipe's own settling and the delivery are given. Every step is
/// owed by the CLOCK, so each wait is on the CONDITION — looked for again until it holds — and
/// this bound is generous slack whose only job is that the wait TERMINATES.
const SETTLE: Duration = Duration::from_secs(120);

/// How often the pipe is looked at again while waiting for it to settle.
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The `WaitTimeSeconds` the consumer's read waits for a record with: "The duration (in seconds)
/// for which the call waits for a message to arrive in the queue before returning. If a message
/// is available, the call returns sooner than WaitTimeSeconds"
/// (`ReceiveMessageRequest$WaitTimeSeconds`).
const LONG_POLL_SECONDS: i32 = 5;

/// One Amazon SQS call over its `awsJson1.0` wire, as its status and parsed body.
fn sqs(emulator: &Started, operation: &str, body: &Value) -> (u16, Value) {
    let (status, text) = emulator.rpc(
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "application/x-amz-json-1.0",
        body,
    );
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::String(text));
    (status, parsed)
}

/// The `marker` of every body the queue at `url` hands over now, each message DELETED as it is
/// read, which is what a client draining a queue does.
fn drained(emulator: &Started, case: &str, url: &str, wait: Option<i32>) -> Vec<String> {
    let mut request = json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 });
    if let Some(wait) = wait {
        request["WaitTimeSeconds"] = json!(wait);
    }
    let (status, answered) = sqs(emulator, "ReceiveMessage", &request);
    assert_eq!(
        status, 200,
        "case {case:?}: ReceiveMessage({url:?}) answered {status} {answered}"
    );
    let mut markers = Vec::new();
    for message in answered["Messages"].as_array().cloned().unwrap_or_default() {
        if let Some(marker) = message["Body"]
            .as_str()
            .and_then(|body| serde_json::from_str::<Value>(body).ok())
            .and_then(|body| body["marker"].as_str().map(str::to_string))
        {
            markers.push(marker);
        }
        let (status, deleted) = sqs(
            emulator,
            "DeleteMessage",
            &json!({
                "QueueUrl": url,
                "ReceiptHandle": message["ReceiptHandle"].as_str().unwrap_or_default(),
            }),
        );
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteMessage({url:?}) answered {status} {deleted}"
        );
    }
    markers
}

/// The `CurrentState` and `StateReason` the pipe `name` reports now.
fn pipe_state(emulator: &Started, case: &str, name: &str) -> (String, String) {
    let (status, body) = emulator.call("pipes", "GET", &format!("/v1/pipes/{name}"), &[], Vec::new());
    assert_eq!(
        status, 200,
        "case {case:?}: DescribePipe({name:?}) answered {status} {body}"
    );
    let described: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    (
        described["CurrentState"].as_str().unwrap_or_default().to_string(),
        described["StateReason"].as_str().unwrap_or_default().to_string(),
    )
}

/// RULE: on the emulator a client starts, the declared pipe takes the record from its Amazon SQS
/// source and invokes its Lambda target with it, and the marker the handler forwards is handed to
/// the consumer whose long poll of the result queue was already in flight when the record was
/// sent.
#[test]
fn a_started_emulators_declared_pipe_delivers_into_a_waiting_long_poll() {
    let case = "the declared pipe read by a waiting long poll on a started emulator";
    let emulator = Arc::new(Started::start());
    let prefix = "pipes-declared-waiting-poll";
    let stack = format!("{prefix}-stack");

    // The deploy-and-settle walk is the shared harness's, which states the `CAPABILITY_IAM` this
    // template's roles need and waits for a terminal `StackStatus`.
    let outputs = deployed(&emulator, case, &stack, &template(prefix));
    let source = output(&outputs, case, "SourceQueueGoodUrl");
    let result = output(&outputs, case, "ResultQueueGoodUrl");
    let pipe = output(&outputs, case, "PipeGoodName");

    // The declaration's pipe is the one EventBridge Pipes reports, under the name the stack
    // published for it, resting in the state a pipe polls in.
    let giving_up_at = Instant::now() + SETTLE;
    let mut reported = pipe_state(&emulator, case, &pipe);
    while reported.0 != RUNNING && Instant::now() < giving_up_at {
        std::thread::sleep(LOOK_AGAIN);
        reported = pipe_state(&emulator, case, &pipe);
    }
    assert_eq!(
        reported.0, RUNNING,
        "case {case:?}: expected the declared pipe {pipe:?} {RUNNING}, it reports {:?} ({:?}); \
         the log:\n{}",
        reported.0,
        reported.1,
        emulator.log()
    );

    // The consumer the scenario runs: a long poll of the result queue, deleting what it reads,
    // begun BEFORE the record is sent — so the delivery lands while a read of it is in flight.
    let marker = format!("{prefix}-marker");
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let watching = Arc::clone(&seen);
    let watcher_emulator = Arc::clone(&emulator);
    let watcher_result = result.clone();
    let watched_for = format!("{prefix}-marker");
    let watcher = std::thread::spawn(move || {
        let giving_up_at = Instant::now() + SETTLE;
        while Instant::now() < giving_up_at {
            let read = drained(
                &watcher_emulator,
                "the waiting consumer",
                &watcher_result,
                Some(LONG_POLL_SECONDS),
            );
            let mut collected = watching.lock().expect("the record of what was read");
            collected.extend(read);
            if collected.contains(&watched_for) {
                return;
            }
        }
    });

    let (status, sent) = sqs(
        &emulator,
        "SendMessage",
        &json!({
            "QueueUrl": source,
            "MessageBody": json!({ "marker": marker }).to_string(),
        }),
    );
    assert_eq!(
        status, 200,
        "case {case:?}: SendMessage({source:?}) answered {status} {sent}"
    );
    watcher.join().expect("the consumer thread runs to completion");

    let collected = seen.lock().expect("the record of what was read").clone();
    assert!(
        collected.contains(&marker),
        "case {case:?}: expected the pipe to invoke its target with the record, whose handler \
         forwards {marker:?}; the waiting consumer read {collected:?}; the log:\n{}",
        emulator.log()
    );
}
