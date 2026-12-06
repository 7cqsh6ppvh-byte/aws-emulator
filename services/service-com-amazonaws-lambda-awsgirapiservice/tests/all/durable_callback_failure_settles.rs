// SPDX-License-Identifier: CC0-1.0

//! The FAILURE leg of a durable execution's wait for a callback, driven the way a client drives
//! it: the handler publishes the minted id to a queue of its own account, a client that holds
//! nothing but that queue picks the id up and answers
//! `SendDurableExecutionCallbackFailure`, and the execution resumes and settles.
//!
//! RULE: a durable handler's wait for a callback mints the id and hands it to the handler's own
//! callable BEFORE the handler suspends, so the id reaches whatever will resolve the wait
//! whatever the handler did before asking for it and however the wait ends; a client's failure
//! on that id then RAISES that client's own error inside the waiting handler and the execution
//! RESUMES and SETTLES on what the handler does with it — `FAILED`, carrying that error, when
//! the handler lets it propagate, and on the handler's own return when the handler catches it.
//! What the raised error says is the error document the client sent: its message, or its type
//! when it sent no message.
//!
//! Sources: `smithy_query(query="operation",operation="SendDurableExecutionCallbackFailure")`
//! for the operation (`POST /2025-12-01/durable-execution-callbacks/{CallbackId}/fail`, the
//! `CallbackId` label with pattern `^[A-Za-z0-9+/]+={0,2}$`, an `ErrorObject` as the payload,
//! HTTP 200) and for `GetDurableExecution`'s `Status`, `Result` and `Error`;
//! `smithy_query(query="shape",shape="ErrorObject,ExecutionStatus")` for the error document's
//! members — every one of them optional — and for the statuses an execution settles in.
//!
//! Why it matters: the callable is the ONLY way the minted id leaves the execution, and a
//! failure is one of the two ways a client ends the wait. A handler whose id never reaches the
//! outside world on this leg leaves a client with nothing to fail, so the execution sits in
//! `RUNNING` until its window closes and the failure flow cannot be driven at all — while the
//! success flow of the very same shape settles.
//!
//! The rows differ along what the rule generalises over: what the handler does BEFORE it asks
//! for the callback (nothing, or a durable STEP whose result it carries into its answer),
//! whether the handler CATCHES the failure the wait raises or lets it propagate, and WHICH
//! members the client's error document carries (a type and a message, a message alone, a type
//! alone).

use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, send, zip_file, Answer, REGION, ROLE,
};

/// Where `Invoke` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where the callback operations are bound.
const CALLBACKS_URI: &str = "/2025-12-01/durable-execution-callbacks";

/// The request headers `Invoke$DurableExecutionName` and `Invoke$InvocationType` are bound to,
/// and the response header `Invoke$DurableExecutionArn` is bound to.
const NAME_HEADER: &str = "x-amz-durable-execution-name";
const INVOCATION_TYPE_HEADER: &str = "x-amz-invocation-type";
const ARN_HEADER: &str = "x-amz-durable-execution-arn";

/// The module the handler lives in, and the handler itself.
const HANDLER_MODULE: &str = "lambda_function.py";
/// See [`HANDLER_MODULE`].
const HANDLER: &str = "lambda_function.lambda_handler";

/// The runtime the handler runs on: a managed Python runtime, which is what supplies the
/// durable-execution programming model on a handler's import path.
const DURABLE_RUNTIME: &str = "python3.13";

/// The function `Timeout` every row runs under, in seconds: generous, because no row here is
/// about a span running out.
const FUNCTION_TIMEOUT: u64 = 300;

/// The `DurableConfig$ExecutionTimeout` every row runs under, in seconds: generous for the same
/// reason.
const EXECUTION_TIMEOUT: u64 = 3_600;

/// `CallbackOptions$TimeoutSeconds` and `$HeartbeatTimeoutSeconds` every row configures, in
/// seconds: generous, so no row turns on how fast the host runs — these rows are about the
/// failure a client sends, not about a window closing.
const CALLBACK_WINDOW: u64 = 600;

/// How long a row keeps looking for something the emulator owes before reporting that it never
/// arrived. Generous: it bounds a loop that polls, so a loaded host is waited for rather than
/// failed.
const PATIENCE: Duration = Duration::from_secs(120);

/// How long between two looks of such a loop.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The `ExecutionStatus` values a row's execution settles in
/// (`smithy_query(query="shape",shape="ExecutionStatus")`).
const RUNNING: &str = "RUNNING";
const SUCCEEDED: &str = "SUCCEEDED";
const FAILED: &str = "FAILED";

/// What the waiting handler raises when a client fails its callback, which is the error type an
/// execution that let it propagate carries.
const CALLBACK_FAILURE: &str = "CallbackFailureError";

/// The name every row's wait is given.
const WAIT_NAME: &str = "await-the-charge";

/// The handler every row runs.
///
/// It optionally runs one durable STEP first, then asks for a callback and hands the minted id to
/// its own callable, which carries it to a queue of this account — the only way the id leaves the
/// execution. A row's event decides whether the handler catches the failure the wait raises or
/// lets it propagate.
const CALLBACK_HANDLER: &str = r#"
import boto3

from aws_durable_execution_sdk_python import (
    CallbackFailureError,
    Duration,
    durable_execution,
    durable_step,
)
from aws_durable_execution_sdk_python.config import WaitForCallbackConfig


@durable_step
def prepare(context, value):
    return value


@durable_execution
def lambda_handler(event, context):
    queues = boto3.client("sqs")
    queue = event["callback_queue"]
    prepared = None
    if event["prepare"] is not None:
        prepared = context.step(prepare(event["prepare"]))

    def notify(callback_id, ctx):
        queues.send_message(QueueUrl=queue, MessageBody=callback_id)

    config = WaitForCallbackConfig(
        timeout=Duration.from_seconds(event["timeout_seconds"]),
        heartbeat_timeout=Duration.from_seconds(event["timeout_seconds"]),
        name=event["name"],
    )
    if not event["catches"]:
        # The failure the wait raises is this handler's own failure, so the execution ends on it.
        answered = context.wait_for_callback(notify, config=config)
        return {"ended": "succeeded", "prepared": prepared, "answered": answered}
    try:
        answered = context.wait_for_callback(notify, config=config)
    except CallbackFailureError as error:
        return {"ended": "failed", "prepared": prepared, "told": str(error)}
    return {"ended": "succeeded", "prepared": prepared, "answered": answered}
"#;

/// One row: what the handler does before it asks for the callback, what it does with the failure,
/// and the error document the client sends.
struct Row {
    case: &'static str,
    /// What the handler runs as a durable step before the wait, or `Value::Null` for a handler
    /// that runs none.
    prepare: Value,
    /// Whether the handler catches the failure the wait raises.
    catches: bool,
    /// The `ErrorObject` the client sends, whose members are every one optional.
    sent: Value,
    /// What the raised error must say: the message the client sent, or its type when it sent no
    /// message.
    told: &'static str,
}

/// The class the rule covers: the two things the handler can do with the failure, crossed with
/// the work it did before the wait and the members the client's error document carries.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "nothing before the wait, and the failure propagates",
            prepare: Value::Null,
            catches: false,
            sent: json!({
                "ErrorType": "PaymentDeclined",
                "ErrorMessage": "the card issuer declined the charge",
            }),
            told: "the card issuer declined the charge",
        },
        Row {
            case: "a durable step before the wait, and the failure propagates",
            prepare: json!({ "charge": 1_250 }),
            catches: false,
            sent: json!({
                "ErrorType": "PaymentDeclined",
                "ErrorMessage": "the card issuer declined the charge",
            }),
            told: "the card issuer declined the charge",
        },
        Row {
            case: "a durable step before the wait, and the handler catches the failure",
            prepare: json!(["first", "second"]),
            catches: true,
            sent: json!({
                "ErrorType": "ReviewRejected",
                "ErrorMessage": "the reviewer rejected the request",
            }),
            told: "the reviewer rejected the request",
        },
        Row {
            case: "an error document carrying a message alone, and the failure propagates",
            prepare: Value::Null,
            catches: false,
            sent: json!({ "ErrorMessage": "the warehouse has none of it left" }),
            told: "the warehouse has none of it left",
        },
        Row {
            case: "an error document carrying a type alone, and the handler catches the failure",
            prepare: json!(7),
            catches: true,
            sent: json!({ "ErrorType": "OutOfStock" }),
            told: "OutOfStock",
        },
    ]
}

/// Lambda beside the queue service the handler carries the id to, on ONE engine.
fn router_on(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(engine),
    ));
    router
}

/// One Amazon SQS call (`POST /` with `X-Amz-Target: AmazonSQS.<Operation>`).
async fn sqs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sqs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonSQS.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{REGION}/sqs/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// A queue of this account the handler sends the minted id to.
async fn given_queue(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, created) = sqs(router, "CreateQueue", &json!({ "QueueName": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateQueue {name:?} answered {status} {created}"
    );
    created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string()
}

/// The text of the first message waiting on the queue `url` addresses, looked for again until it
/// is there or [`PATIENCE`] runs out — the handler's own send is what owes it, so this waits for
/// the CONDITION rather than for a span.
async fn message_on(router: &MultiServiceRouter, case: &str, url: &str) -> String {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        let (status, received) = sqs(
            router,
            "ReceiveMessage",
            &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ReceiveMessage answered {status} {received}"
        );
        if let Some(body) = received["Messages"]
            .as_array()
            .and_then(|messages| messages.first())
            .and_then(|message| message["Body"].as_str())
        {
            return body.to_string();
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    panic!("case {case:?}: expected the handler to send the minted id to {url}, got no message");
}

/// A .zip deployment package holding [`CALLBACK_HANDLER`] as the handler's module.
fn package() -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file(HANDLER_MODULE, options)
            .expect("the entry starts");
        writer
            .write_all(CALLBACK_HANDLER.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// A durable function running [`CALLBACK_HANDLER`], brought to the state an invocation needs.
async fn given_function(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    name: &str,
) {
    let created = create_function(
        router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": DURABLE_RUNTIME,
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT,
            "DurableConfig": { "ExecutionTimeout": EXECUTION_TIMEOUT },
            "Code": { "ZipFile": zip_file(&package()) },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: CreateFunction {name:?} must answer 201, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    make_activation_due(engine);
}

/// Start one durable execution OFF the response path — which is what lets this suite fail the
/// callback while the handler is still waiting on it — and answer the ARN it was registered
/// under.
async fn start_execution(
    router: &MultiServiceRouter,
    case: &str,
    function: &str,
    execution: &str,
    event: &Value,
) -> String {
    let invoked = send(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/invocations"),
        "application/json",
        serde_json::to_vec(event).expect("the event serializes"),
        &[
            (NAME_HEADER, execution.to_string()),
            (INVOCATION_TYPE_HEADER, "Event".to_string()),
        ],
    )
    .await;
    assert_eq!(
        invoked.status,
        202,
        "case {case:?}: an asynchronous invocation must be accepted, got {} {}",
        invoked.status,
        String::from_utf8_lossy(&invoked.body)
    );
    invoked
        .header(ARN_HEADER)
        .unwrap_or_else(|| panic!("case {case:?}: the invocation must answer an execution ARN"))
}

/// `GetDurableExecution` on `arn`. The label is not greedy, so the ARN's slashes are
/// percent-encoded exactly as an SDK encodes them.
async fn get_execution(router: &MultiServiceRouter, arn: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!("/2025-12-01/durable-executions/{}", arn.replace('/', "%2F")),
        &Value::Null,
    )
    .await
}

/// The execution `arn` as it reads right now.
async fn read_execution(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let read = get_execution(router, arn).await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: GetDurableExecution must answer 200, got {} {}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    read.json()
}

/// The execution `arn` once it has SETTLED, looked for again until it has or [`PATIENCE`] runs
/// out.
async fn settled(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let deadline = Instant::now() + PATIENCE;
    let mut last = Value::Null;
    while Instant::now() < deadline {
        last = read_execution(router, case, arn).await;
        if last["Status"].as_str() != Some(RUNNING) {
            return last;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    panic!("case {case:?}: expected the execution to settle, got {last}");
}

/// The document a settled execution reports under `Result`.
fn result_of(settled: &Value) -> Value {
    settled["Result"]
        .as_str()
        .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
        .unwrap_or(Value::Null)
}

/// Whether `id` is spelled the way `CallbackId` is
/// (`smithy_query(query="operation",operation="SendDurableExecutionCallbackFailure")`: length
/// 1..1024, pattern `^[A-Za-z0-9+/]+={0,2}$`).
fn is_callback_id(id: &str) -> bool {
    let body = id.trim_end_matches('=');
    let padding = id.len() - body.len();
    !body.is_empty()
        && id.len() <= 1024
        && padding <= 2
        && body.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '+' || character == '/'
        })
}

/// Drive ONE row end to end: start the execution, pick the minted id off the handler's own queue,
/// fail the callback by that id, and report what the execution settled as.
async fn failure_flow(index: usize, row: &Row) -> Value {
    let case = row.case;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = format!("durable-callback-failure-{index}");
    let queue = given_queue(&router, case, &format!("durable-callback-failure-ids-{index}")).await;
    given_function(&router, &engine, case, &function).await;
    let arn = start_execution(
        &router,
        case,
        &function,
        &format!("exec-{index}"),
        &json!({
            "callback_queue": queue,
            "prepare": row.prepare,
            "catches": row.catches,
            "timeout_seconds": CALLBACK_WINDOW,
            "name": WAIT_NAME,
        }),
    )
    .await;

    // The id the handler's wait minted reached the OUTSIDE, which is all a client has to go on.
    let carried = message_on(&router, case, &queue).await;
    assert!(
        is_callback_id(&carried),
        "case {case:?}: expected the handler to carry a callback id out, got {carried:?}"
    );

    // A client holding nothing but that queue fails the callback by the id it read off it.
    let sent = send(
        &router,
        "POST",
        &format!("{CALLBACKS_URI}/{carried}/fail"),
        "application/json",
        serde_json::to_vec(&row.sent).expect("the error serializes"),
        &[],
    )
    .await;
    assert_eq!(
        sent.status,
        200,
        "case {case:?}: a failure of the open callback must be accepted, got {} {}",
        sent.status,
        String::from_utf8_lossy(&sent.body)
    );

    // ... and the execution RESUMES and settles, rather than waiting out its window.
    let reported = settled(&router, case, &arn).await;
    assert!(
        reported["EndTimestamp"].is_number(),
        "case {case:?}: expected the settled execution to report when it ended, got {reported}"
    );
    reported
}

/// RULE (the leg the handler does not catch): the failure a client sends raises inside the
/// waiting handler, and an uncaught raise is the handler's own failure — so the execution ends
/// `FAILED` carrying that error and reports no result.
#[tokio::test]
async fn an_uncaught_callback_failure_ends_the_execution_failed() {
    for (index, row) in rows().iter().enumerate().filter(|(_, row)| !row.catches) {
        let case = row.case;
        let reported = failure_flow(index, row).await;
        assert_eq!(
            reported["Status"].as_str(),
            Some(FAILED),
            "case {case:?}: expected the failed callback to end the execution {FAILED}, got \
             {reported}"
        );
        assert_eq!(
            reported["Error"]["ErrorMessage"].as_str(),
            Some(row.told),
            "case {case:?}: expected the execution to carry what the client failed it with, got \
             {reported}"
        );
        let error_type = reported["Error"]["ErrorType"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            error_type, CALLBACK_FAILURE,
            "case {case:?}: expected the error type of a wait a client failed, got \
             {error_type:?}"
        );
        assert_eq!(
            result_of(&reported),
            Value::Null,
            "case {case:?}: expected no result from a handler that never returned, got {reported}"
        );
    }
}

/// RULE (the leg the handler catches): the failure a client sends raises inside the waiting
/// handler, and a handler that catches it RESUMES — so the execution ends on the handler's own
/// return, which carries what the client failed it with and the result of the work the handler
/// had done before it ever asked for the callback.
#[tokio::test]
async fn a_caught_callback_failure_resumes_the_handler() {
    for (index, row) in rows().iter().enumerate().filter(|(_, row)| row.catches) {
        let case = row.case;
        let reported = failure_flow(index, row).await;
        assert_eq!(
            reported["Status"].as_str(),
            Some(SUCCEEDED),
            "case {case:?}: expected the resumed handler's own return to end the execution \
             {SUCCEEDED}, got {reported}"
        );
        assert_eq!(
            result_of(&reported),
            json!({
                "ended": "failed",
                "prepared": row.prepare,
                "told": row.told,
            }),
            "case {case:?}: expected the handler to be told what the client failed it with, got \
             {reported}"
        );
    }
}
