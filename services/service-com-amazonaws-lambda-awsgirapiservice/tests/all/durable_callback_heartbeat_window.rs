// SPDX-License-Identifier: CC0-1.0

//! What a HEARTBEAT does to the callback a durable handler is waiting on.
//!
//! RULE: a callback is open for the windows its `CallbackOptions` named — "the timeout for the
//! callback operation in seconds. If not specified or set to 0, the callback has no timeout"
//! and "the heartbeat timeout for the callback operation, in seconds. If not specified or set
//! to 0, heartbeat timeout is disabled" — and a HEARTBEAT, which says "the external system is
//! still processing", EXTENDS that callback's deadline: both windows are measured from the last
//! heartbeat rather than from the instant the callback was minted. So a callback a client keeps
//! heartbeating stays open past the spans it was configured with, and the success that follows
//! is accepted and reaches the handler waiting on it; a callback nobody heartbeats closes at
//! the first of its windows to fall due, whoever reads it next.
//!
//! Why it matters: a heartbeat is the only thing a client holding a callback can say about work
//! that is taking longer than planned. A heartbeat that moves no deadline makes the whole
//! mechanism inert — the callback closes under the external system that is still reporting
//! progress, the waiting handler is told the window closed, and the client's own success is
//! refused for a callback it had kept alive.
//!
//! The rows differ along what the rule generalises over: whether heartbeats arrive at all,
//! WHICH of the two configured windows would otherwise close the callback first, and a callback
//! configured with neither window, where a heartbeat moves nothing because nothing is due.

use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, router_on, send, zip_file, Answer, ROLE,
};

/// Where `Invoke` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where the three callback operations are bound.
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

/// The function `Timeout` every row runs under, in seconds: far longer than any row's own
/// signalling, so no run is cut off by it. The wait for a callback is the EXECUTION's and is
/// charged to neither this nor the host's ceiling on one run.
const FUNCTION_TIMEOUT: u64 = 300;

/// The `DurableConfig$ExecutionTimeout` every row runs under, in seconds: far longer than any
/// row takes, so no execution times out as a whole.
const EXECUTION_TIMEOUT: u64 = 3_600;

/// How long this suite keeps looking for a condition the emulator owes before reporting that it
/// never held. Generous: it bounds a loop that polls, so a loaded host is waited for rather
/// than failed.
const PATIENCE: Duration = Duration::from_secs(120);

/// How long between two looks of such a loop.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The `ExecutionStatus` values this suite reads
/// (`smithy_query(query="shape",shape="ExecutionStatus")`).
const RUNNING: &str = "RUNNING";
const SUCCEEDED: &str = "SUCCEEDED";

/// The `EventType` values a callback's own history events carry
/// (`smithy_query(query="shape",shape="EventType")`).
const CALLBACK_STARTED: &str = "CallbackStarted";
const CALLBACK_TIMED_OUT: &str = "CallbackTimedOut";

/// The name every row's wait is given, which its `CallbackStarted` event reports.
const WAIT_NAME: &str = "await-the-charge";

/// The handler every row runs: it waits for a callback, keeps every id the durable context
/// handed its own callable, and reports what the wait came to — so what the handler received is
/// read back off the execution's own `Result`.
const CALLBACK_HANDLER: &str = r#"
from aws_durable_execution_sdk_python import (
    CallbackFailureError,
    CallbackTimeoutError,
    Duration,
    durable_execution,
)
from aws_durable_execution_sdk_python.config import WaitForCallbackConfig

_HANDED = []


@durable_execution
def lambda_handler(event, context):
    def hand(callback_id):
        _HANDED.append(callback_id)

    config = WaitForCallbackConfig(
        timeout=Duration.from_seconds(event["timeout_seconds"]),
        heartbeat_timeout=Duration.from_seconds(event["heartbeat_timeout_seconds"]),
        name=event["name"],
    )
    try:
        answered = context.wait_for_callback(hand, config=config)
    except CallbackTimeoutError as error:
        return {"ended": "timed_out", "message": str(error), "handed": len(_HANDED)}
    except CallbackFailureError as error:
        return {"ended": "failed", "message": str(error), "handed": len(_HANDED)}
    return {"ended": "succeeded", "answered": answered, "handed": len(_HANDED)}
"#;

/// One row: the windows the callback is configured with, whether a client heartbeats it, and
/// what the wait must then come to.
struct Row {
    case: &'static str,
    /// `CallbackOptions$TimeoutSeconds`, and 0 for a callback with no timeout.
    timeout_seconds: u64,
    /// `CallbackOptions$HeartbeatTimeoutSeconds`, and 0 for one with heartbeats disabled.
    heartbeat_timeout_seconds: u64,
    /// Whether a client keeps heartbeating the callback while it waits.
    heartbeated: bool,
    /// What the handler's wait must answer: `succeeded` or `timed_out`.
    ending: &'static str,
}

/// The shortest window a row configures, in seconds: this is the one limit the rows are about,
/// so it is the one span here that is short. A heartbeated row is kept open for a multiple of
/// it ([`KEPT_OPEN_FOR`]), which is the span the rule is about.
const SHORT_WINDOW: u64 = 2;

/// A window no row reaches: the one that must NOT be what closes a callback, so a row that
/// closes closes on the short window beside it.
const LONG_WINDOW: u64 = 600;

/// How long a heartbeated row keeps the callback open before it succeeds it: well past both of
/// the windows that row configured, so a deadline that was never extended has already closed
/// the callback by the time the success is sent.
const KEPT_OPEN_FOR: Duration = Duration::from_secs(2 * SHORT_WINDOW + 1);

/// How long between two heartbeats of such a row: comfortably inside [`SHORT_WINDOW`], so the
/// row turns on the deadline being extended rather than on how fast the host runs.
const HEARTBEAT_EVERY: Duration = Duration::from_millis(250);

/// The class the rule covers.
const ROWS: &[Row] = &[
    Row {
        case: "heartbeats carry it past both windows it was configured with",
        timeout_seconds: SHORT_WINDOW,
        heartbeat_timeout_seconds: SHORT_WINDOW,
        heartbeated: true,
        ending: "succeeded",
    },
    Row {
        case: "nothing heartbeats it, so the heartbeat window closes it inside its timeout",
        timeout_seconds: LONG_WINDOW,
        heartbeat_timeout_seconds: SHORT_WINDOW,
        heartbeated: false,
        ending: "timed_out",
    },
    Row {
        case: "nothing heartbeats it, so its own timeout closes it with heartbeats disabled",
        timeout_seconds: SHORT_WINDOW,
        heartbeat_timeout_seconds: 0,
        heartbeated: false,
        ending: "timed_out",
    },
    Row {
        case: "neither window is configured, so a heartbeat moves nothing and it stays open",
        timeout_seconds: 0,
        heartbeat_timeout_seconds: 0,
        heartbeated: true,
        ending: "succeeded",
    },
];

/// The result a heartbeated row sends to the callback, which is what the waiting handler
/// returns.
fn sent_result() -> Value {
    json!({ "charged": true, "reference": "ch-42" })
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

/// The history of `arn`, read as the document `GetDurableExecutionHistory` answers.
async fn history_of(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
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
    read.json()
}

/// Every `EventType` the history of `arn` carries right now.
async fn event_types(router: &MultiServiceRouter, case: &str, arn: &str) -> Vec<String> {
    history_of(router, case, arn).await["Events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|event| event["EventType"].as_str().map(str::to_string))
        .collect()
}

/// The id of the callback the handler's wait minted, off the `CallbackStarted` event the history
/// took — looked for again until the event is there or [`PATIENCE`] runs out, because the RUN is
/// what mints it.
async fn callback_id(router: &MultiServiceRouter, case: &str, arn: &str) -> String {
    let deadline = Instant::now() + PATIENCE;
    let mut last = Value::Null;
    while Instant::now() < deadline {
        last = history_of(router, case, arn).await;
        let started = last["Events"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|event| event["EventType"].as_str() == Some(CALLBACK_STARTED))
            .cloned();
        if let Some(started) = started {
            assert_eq!(
                started["Name"].as_str(),
                Some(WAIT_NAME),
                "case {case:?}: the event reports the name the wait was given, got {started}"
            );
            let minted = started["CallbackStartedDetails"]["CallbackId"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            assert!(
                !minted.is_empty(),
                "case {case:?}: the CallbackStarted event carries the callback's own id, got \
                 {started}"
            );
            return minted;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    panic!("case {case:?}: expected the handler's wait to mint a callback, got {last}");
}

/// `SendDurableExecutionCallbackHeartbeat` on one callback.
async fn send_heartbeat(router: &MultiServiceRouter, callback_id: &str) -> Answer {
    send(
        router,
        "POST",
        &format!("{CALLBACKS_URI}/{callback_id}/heartbeat"),
        "application/json",
        Vec::new(),
        &[],
    )
    .await
}

/// `SendDurableExecutionCallbackSuccess` on one callback, carrying `result` as the payload.
async fn send_success(router: &MultiServiceRouter, callback_id: &str, result: &Value) -> Answer {
    send(
        router,
        "POST",
        &format!("{CALLBACKS_URI}/{callback_id}/succeed"),
        "application/octet-stream",
        serde_json::to_vec(result).expect("the result serializes"),
        &[],
    )
    .await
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

/// The `Result` a settled execution carries, as the document the handler returned.
fn result_of(settled: &Value) -> Value {
    settled["Result"]
        .as_str()
        .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
        .unwrap_or(Value::Null)
}

/// RULE: a heartbeat extends the callback's deadline — both of its windows are measured from
/// the last heartbeat — so a callback a client keeps heartbeating stays open past the spans it
/// was configured with and the success that follows reaches the waiting handler, while a
/// callback nobody heartbeats closes at the first of its own windows to fall due.
#[tokio::test]
async fn a_heartbeat_extends_the_window_a_callback_is_open_for() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let function = format!("durable-callback-heartbeat-{index}");
        given_function(&router, &engine, case, &function).await;
        let arn = start_execution(
            &router,
            case,
            &function,
            &format!("exec-{index}"),
            &json!({
                "timeout_seconds": row.timeout_seconds,
                "heartbeat_timeout_seconds": row.heartbeat_timeout_seconds,
                "name": WAIT_NAME,
            }),
        )
        .await;

        // The handler reached its wait: the callback is minted and the history carries the id a
        // client signals it by.
        let callback = callback_id(&router, case, &arn).await;

        if row.heartbeated {
            // The client says the external work is still running, again and again, across a
            // span LONGER than the windows the callback was configured with — which is the span
            // a deadline that was never extended would have closed it inside. Every heartbeat
            // is accepted, and the execution is still running at each of them.
            let keeping_open_until = Instant::now() + KEPT_OPEN_FOR;
            while Instant::now() < keeping_open_until {
                let beat = send_heartbeat(&router, &callback).await;
                assert_eq!(
                    beat.status,
                    200,
                    "case {case:?}: a heartbeat of an open callback must be accepted, got {} {}",
                    beat.status,
                    String::from_utf8_lossy(&beat.body)
                );
                let status = read_execution(&router, case, &arn).await["Status"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                assert_eq!(
                    status, RUNNING,
                    "case {case:?}: expected the execution to stay {RUNNING} while its callback \
                     is heartbeated, got {status:?}"
                );
                tokio::time::sleep(HEARTBEAT_EVERY).await;
            }
            // ... and the success that follows is accepted on a callback that is still open.
            let sent = send_success(&router, &callback, &sent_result()).await;
            assert_eq!(
                sent.status,
                200,
                "case {case:?}: a success on a heartbeated callback must be accepted, got {} {}",
                sent.status,
                String::from_utf8_lossy(&sent.body)
            );
        }

        // The execution settles on what the wait came to, and the handler reports it: the
        // handler was handed the id the context minted, and received what the wait answered.
        let reported = settled(&router, case, &arn).await;
        assert_eq!(
            reported["Status"].as_str(),
            Some(SUCCEEDED),
            "case {case:?}: the handler catches what its wait came to, so the execution \
             succeeds, got {reported}"
        );
        let result = result_of(&reported);
        assert_eq!(
            result["ended"].as_str(),
            Some(row.ending),
            "case {case:?}: expected the wait to end {:?}, got {result}",
            row.ending
        );
        assert_eq!(
            result["handed"].as_u64(),
            Some(1),
            "case {case:?}: expected the context to hand the callback id to the handler's own \
             callable exactly once, got {result}"
        );
        if row.ending == "succeeded" {
            assert_eq!(
                result["answered"],
                sent_result(),
                "case {case:?}: expected the handler to receive what the client sent, got \
                 {result}"
            );
        }

        // The history says the same thing: a callback carried past its windows by heartbeats
        // takes no `CallbackTimedOut` event, and one nothing heartbeated takes one.
        let types = event_types(&router, case, &arn).await;
        assert_eq!(
            types.contains(&CALLBACK_TIMED_OUT.to_string()),
            !row.heartbeated,
            "case {case:?}: expected the history to carry a {CALLBACK_TIMED_OUT} event only \
             where no heartbeat kept the callback open, got {types:?}"
        );
    }
}
