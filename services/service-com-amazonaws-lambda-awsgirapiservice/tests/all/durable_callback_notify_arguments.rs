// SPDX-License-Identifier: CC0-1.0

//! WHAT the durable context hands the callable a handler gives `wait_for_callback`, and in
//! which order.
//!
//! RULE: when a durable execution reaches a wait-for-callback operation the context mints the
//! callback id and calls the handler-supplied callable exactly once, with that id as its FIRST
//! argument and the durable context as its SECOND; a callable that declares fewer parameters is
//! handed as many of those leading arguments as it takes, and one that collects them (`*args`)
//! takes them all. Everything a client can do with the callback hangs off that one call:
//! `SendDurableExecutionCallbackHeartbeat` keeps the window open and
//! `SendDurableExecutionCallbackSuccess` resolves the wait, and both of them address the
//! callback by the id the callable carried outside.
//!
//! Why it matters: the callable is the ONLY way the minted id leaves the execution — a handler
//! sends it to whatever will eventually resolve the wait, which here is a queue of its own
//! account. A context that hands the id anywhere but first gives the handler something else
//! where the id belongs: the send carries no id (or fails outright), nothing outside ever
//! learns which callback to signal, and the heartbeat and success legs cannot be reached at
//! all, so the execution sits waiting until its window closes.
//!
//! The rows differ along what the rule generalises over: the FORM of the callable the handler
//! supplies — how many arguments it declares, whether it collects them, and whether it is a
//! function or an object that is callable — which is what decides how many of the two
//! arguments it is handed.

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

/// The function `Timeout` every row runs under, in seconds: generous, because no row here is
/// about a span running out.
const FUNCTION_TIMEOUT: u64 = 300;

/// The `DurableConfig$ExecutionTimeout` every row runs under, in seconds: generous for the same
/// reason.
const EXECUTION_TIMEOUT: u64 = 3_600;

/// `CallbackOptions$TimeoutSeconds` and `$HeartbeatTimeoutSeconds` every row configures, in
/// seconds: generous, so no row turns on how fast the host runs — these rows are about what the
/// callable is handed, not about a window closing.
const CALLBACK_WINDOW: u64 = 600;

/// How long a row keeps looking for something the emulator owes before reporting that it never
/// arrived. Generous: it bounds a loop that polls, so a loaded host is waited for rather than
/// failed.
const PATIENCE: Duration = Duration::from_secs(120);

/// How long between two looks of such a loop.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The `ExecutionStatus` values this suite reads
/// (`smithy_query(query="shape",shape="ExecutionStatus")`).
const RUNNING: &str = "RUNNING";
const SUCCEEDED: &str = "SUCCEEDED";

/// The `EventType` of the callback a handler's wait mints
/// (`smithy_query(query="shape",shape="EventType")`).
const CALLBACK_STARTED: &str = "CallbackStarted";

/// The name every row's wait is given.
const WAIT_NAME: &str = "await-the-charge";

/// Stands for the minted callback id in a row's [`Row::handed`]: the id is not known until the
/// run mints it, so each row names the position it must stand in.
const ID: &str = "<the minted callback id>";

/// Stands for the durable context in a row's [`Row::handed`]: what the handler reports for an
/// argument that IS the context it was itself handed.
const CONTEXT: &str = "context";

/// The handler every row runs.
///
/// It builds the callable in the form the event names, records what that callable was handed —
/// each argument as the id's own text, as `context` for the durable context the handler itself
/// was handed, or as its type for anything else — and carries the first text it was handed to a
/// queue of its own, which is how a handler sends the id to whatever will resolve the wait.
const CALLBACK_HANDLER: &str = r#"
import boto3

from aws_durable_execution_sdk_python import Duration, durable_execution
from aws_durable_execution_sdk_python.config import WaitForCallbackConfig


@durable_execution
def lambda_handler(event, context):
    queues = boto3.client("sqs")
    queue = event["callback_queue"]
    handed = []

    def described(value):
        if value is context:
            return "context"
        if isinstance(value, str):
            return value
        return "other:" + type(value).__name__

    def record(*taken):
        handed.append([described(value) for value in taken])
        for value in taken:
            if isinstance(value, str):
                queues.send_message(QueueUrl=queue, MessageBody=value)
                break

    shape = event["shape"]
    if shape == "id_and_context":

        def notify(callback_id, ctx):
            record(callback_id, ctx)

    elif shape == "id_only":

        def notify(callback_id):
            record(callback_id)

    elif shape == "collected":

        def notify(*args):
            record(*args)

    elif shape == "neither":

        def notify():
            record()

    else:

        class Notify:
            def __call__(self, callback_id, ctx):
                record(callback_id, ctx)

        notify = Notify()

    config = WaitForCallbackConfig(
        timeout=Duration.from_seconds(event["timeout_seconds"]),
        heartbeat_timeout=Duration.from_seconds(event["heartbeat_timeout_seconds"]),
        name=event["name"],
    )
    answered = context.wait_for_callback(notify, config=config)
    return {"handed": handed, "answered": answered}
"#;

/// One row: the form of the callable the handler supplies, and what that callable must be
/// handed.
struct Row {
    case: &'static str,
    /// Which callable the handler builds, read off the event.
    shape: &'static str,
    /// The arguments the callable must be handed, in order ([`ID`], [`CONTEXT`]).
    handed: &'static [&'static str],
}

/// The class the rule covers.
const ROWS: &[Row] = &[
    Row {
        case: "a callable that takes the id and the context",
        shape: "id_and_context",
        handed: &[ID, CONTEXT],
    },
    Row {
        case: "a callable that takes the id alone",
        shape: "id_only",
        handed: &[ID],
    },
    Row {
        case: "a callable that collects its arguments",
        shape: "collected",
        handed: &[ID, CONTEXT],
    },
    Row {
        case: "a callable that takes neither",
        shape: "neither",
        handed: &[],
    },
    Row {
        case: "an object that is callable, taking the id and the context",
        shape: "callable_object",
        handed: &[ID, CONTEXT],
    },
];

/// The result a client sends to the callback, which is what the waiting handler receives.
fn sent_result() -> Value {
    json!({ "charged": true, "reference": "ch-42" })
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
    panic!("case {case:?}: expected the handler to send a message to {url}, got none");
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
            "Runtime": "python3.13",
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

/// Start one durable execution OFF the response path — which is what lets this suite signal the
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

/// The id of the callback the handler's wait minted, off the `CallbackStarted` event the history
/// took — looked for again until the event is there or [`PATIENCE`] runs out, because the RUN is
/// what mints it.
async fn callback_id(router: &MultiServiceRouter, case: &str, arn: &str) -> String {
    let deadline = Instant::now() + PATIENCE;
    let mut last = Value::Null;
    while Instant::now() < deadline {
        let read = json_call(
            router,
            "GET",
            &format!(
                "/2025-12-01/durable-executions/{}/history",
                arn.replace('/', "%2F")
            ),
            &Value::Null,
        )
        .await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: GetDurableExecutionHistory must answer 200, got {} {}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        last = read.json();
        let minted = last["Events"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|event| event["EventType"].as_str() == Some(CALLBACK_STARTED))
            .and_then(|event| event["CallbackStartedDetails"]["CallbackId"].as_str())
            .map(str::to_string);
        if let Some(minted) = minted {
            assert!(
                !minted.is_empty(),
                "case {case:?}: the {CALLBACK_STARTED} event carries the callback's own id, got \
                 {last}"
            );
            return minted;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    panic!("case {case:?}: expected the handler's wait to mint a callback, got {last}");
}

/// What a row expects the handler to report for the arguments its callable was handed, with
/// [`ID`] resolved to the id the run really minted.
fn expected_handed(row: &Row, callback: &str) -> Value {
    Value::Array(vec![Value::Array(
        row.handed
            .iter()
            .map(|named| {
                Value::String(if *named == ID {
                    callback.to_string()
                } else {
                    (*named).to_string()
                })
            })
            .collect(),
    )])
}

/// The `Result` a settled execution carries, as the document the handler returned.
fn result_of(settled: &Value) -> Value {
    settled["Result"]
        .as_str()
        .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
        .unwrap_or(Value::Null)
}

/// RULE: the context hands the minted callback id to the handler's callable FIRST and itself
/// SECOND, handing each callable as many of those leading arguments as it takes — so the id
/// reaches whatever the handler sends it to, and the heartbeat and success a client then
/// addresses by that id are accepted and resolve the wait.
#[tokio::test]
async fn the_context_hands_the_minted_id_first_and_itself_second() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let function = format!("durable-callback-notify-{index}");
        let queue = given_queue(&router, case, &format!("durable-callback-ids-{index}")).await;
        given_function(&router, &engine, case, &function).await;
        let arn = start_execution(
            &router,
            case,
            &function,
            &format!("exec-{index}"),
            &json!({
                "shape": row.shape,
                "callback_queue": queue,
                "timeout_seconds": CALLBACK_WINDOW,
                "heartbeat_timeout_seconds": CALLBACK_WINDOW,
                "name": WAIT_NAME,
            }),
        )
        .await;

        // The handler reached its wait: the callback is minted and the history carries the id a
        // client signals it by.
        let callback = callback_id(&router, case, &arn).await;

        // A callable handed the id carried it OUTSIDE, which is what a client holding nothing
        // but that queue needs: the body is the id itself and nothing else.
        if row.handed.contains(&ID) {
            let carried = message_on(&router, case, &queue).await;
            assert_eq!(
                carried, callback,
                "case {case:?}: expected the handler to send the id the context minted \
                 ({callback:?}) to its own queue, got {carried:?}"
            );
        }

        // Everything a client can do with the callback is addressed by that id: a heartbeat
        // says the external work is still running, and the execution is still running with it.
        let beat = send(
            &router,
            "POST",
            &format!("{CALLBACKS_URI}/{callback}/heartbeat"),
            "application/json",
            Vec::new(),
            &[],
        )
        .await;
        assert_eq!(
            beat.status,
            200,
            "case {case:?}: a heartbeat of the open callback must be accepted, got {} {}",
            beat.status,
            String::from_utf8_lossy(&beat.body)
        );
        let status = read_execution(&router, case, &arn).await["Status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            status, RUNNING,
            "case {case:?}: expected the execution to stay {RUNNING} while its callback is \
             open, got {status:?}"
        );

        // ... and the success that follows resolves the wait the handler is suspended on.
        let sent = send(
            &router,
            "POST",
            &format!("{CALLBACKS_URI}/{callback}/succeed"),
            "application/octet-stream",
            serde_json::to_vec(&sent_result()).expect("the result serializes"),
            &[],
        )
        .await;
        assert_eq!(
            sent.status,
            200,
            "case {case:?}: a success on the open callback must be accepted, got {} {}",
            sent.status,
            String::from_utf8_lossy(&sent.body)
        );

        // The execution ends on what the wait came to, and the handler's own report says what
        // its callable was handed: the id first, the context after it, as many as it takes.
        let reported = settled(&router, case, &arn).await;
        assert_eq!(
            reported["Status"].as_str(),
            Some(SUCCEEDED),
            "case {case:?}: expected the resolved wait to end the execution {SUCCEEDED}, got \
             {reported}"
        );
        let result = result_of(&reported);
        assert_eq!(
            result["handed"],
            expected_handed(row, &callback),
            "case {case:?}: expected the callable to be handed {:?} once, got {result}",
            row.handed
        );
        assert_eq!(
            result["answered"],
            sent_result(),
            "case {case:?}: expected the handler to receive what the client sent, got {result}"
        );
    }
}
