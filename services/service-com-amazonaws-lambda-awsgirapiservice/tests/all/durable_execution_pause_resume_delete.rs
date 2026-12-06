// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the three operations that move a durable execution's own lifecycle —
//! `PauseDurableExecution`, `ResumeDurableExecution` and `DeleteDurableExecution` — over real
//! HTTP requests through the router, so a transition that was never persisted fails here.
//!
//! The RULE under test: each of the three is ACCEPTED rather than performed. The call records
//! what it was asked for and answers 202 with the execution still in the status it was called
//! on — "this operation returns a successful response while the execution status is still
//! `RUNNING`, and the status changes when Lambda processes the request"
//! (`PauseDurableExecution`), the same for a resume "while the execution status is still
//! `PAUSED` or `PAUSING`", and "the execution has `DELETING` status until the deletion
//! finishes" (`DeleteDurableExecution`) — and the move itself is owed by the CLOCK. Each move
//! is admitted only from the statuses its own documentation names: a pause from a running
//! execution, a resume from a paused one, and a deletion only from a terminal state
//! (`SUCCEEDED`, `FAILED`, `STOPPED` or `TIMED_OUT`), "otherwise, this operation returns a
//! `ResourceConflictException`". A request repeated under the `ClientToken` of the one already
//! accepted "doesn't pause the execution again and returns a successful response instead of an
//! error", and a handle naming no execution this emulator holds is the modelled
//! `ResourceNotFoundException`.
//!
//! What a pause does to the `ExecutionTimeout` is part of the rule: "if true, Lambda extends
//! the execution timeout by the time the execution spends paused […] An execution with a
//! paused timeout still times out 366 days after it started", which is what
//! `GetDurableExecution$ExpectedExecutionTimeoutTimestamp` reports — and that member "isn't
//! present for completed executions".
//!
//! The rows differ along what the rule generalises over: whether the pause states a reason at
//! all and whether it pauses the execution timeout (left out, so the model's own default
//! stands, and stated either way), the qualifier the execution runs under (`$LATEST`, a
//! published version, an alias), the `ExecutionTimeout` the function runs under (including the
//! model's own maximum), the length of the reason (including the maximum its member admits),
//! whether a `ClientToken` identifies the request, and which terminal status a deleted
//! execution reached.
//!
//! Nothing here sleeps: every instant the clock owes is moved into the past in the store (the
//! same thing `durable_execution_stop.rs` does for an `ExecutionTimeout`), so the transitions
//! are observed without waiting for them, and the asynchronous run that started the execution
//! is held off the same way — by moving the instant its delivery attempt falls due out — so no
//! row depends on how fast the host runs.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ComAmazonawsLambdaAwsgirapiserviceState;
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, package_bytes, router_on, send, zip_file,
    Answer, ACCOUNT, REGION, ROLE,
};

/// Where `Invoke` and `CreateAlias` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where the durable-execution operations are bound
/// (`/2025-12-01/durable-executions/{DurableExecutionArn}`).
const DURABLE_EXECUTIONS_URI: &str = "/2025-12-01/durable-executions";

/// Where `ListDurableExecutionsByFunction` is bound
/// (`GET /2025-12-01/functions/{FunctionName}/durable-executions`).
const DURABLE_EXECUTIONS_BY_FUNCTION_URI: &str = "/2025-12-01/functions";

/// The response header `Invoke$DurableExecutionArn` is bound to.
const DURABLE_EXECUTION_ARN_HEADER: &str = "x-amz-durable-execution-arn";

/// The request header `Invoke$DurableExecutionName` is bound to.
const DURABLE_EXECUTION_NAME_HEADER: &str = "x-amz-durable-execution-name";

/// A customer managed key ARN satisfying the model's `KMSKeyArn` pattern, which the durable
/// functions here name in their `DurableConfig`.
const KMS_KEY: &str = "arn:aws:kms:us-east-1:000000000000:key/durable-executions";

/// The `ExecutionStatus` values this suite asserts on, from
/// `smithy_query(query="shape", shape="ExecutionStatus")` (`RUNNING | SUCCEEDED | FAILED |
/// TIMED_OUT | STOPPED | DELETING | PAUSING | PAUSED`).
const STATUS_RUNNING: &str = "RUNNING";
const STATUS_PAUSED: &str = "PAUSED";
const STATUS_STOPPED: &str = "STOPPED";
const STATUS_TIMED_OUT: &str = "TIMED_OUT";
const STATUS_DELETING: &str = "DELETING";

/// The model's `EventType` values this suite asserts on, from
/// `smithy_query(query="shape", shape="EventType")`.
const EVENT_EXECUTION_STARTED: &str = "ExecutionStarted";
const EVENT_EXECUTION_PAUSED: &str = "ExecutionPaused";
const EVENT_EXECUTION_RESUMED: &str = "ExecutionResumed";

/// The unpublished version label, as the model's `Version` pattern spells it.
const VERSION_LATEST: &str = "$LATEST";

/// The longest a durable execution can live from the instant it started, in seconds: "an
/// execution with a paused timeout still times out 366 days after it started"
/// (`PauseDurableExecution$ExecutionTimeoutPaused`), which is also the ceiling the model puts
/// on `DurableConfig$ExecutionTimeout` (`@range(min: 1, max: 31622400)`).
const MAX_LIFETIME_SECONDS: f64 = 366.0 * 24.0 * 60.0 * 60.0;

/// How far into the past a pause's due instant is moved, so the move the clock owes is
/// observed without waiting for it.
const PAUSE_BACKDATE: Duration = Duration::from_secs(600);

/// How long the executions here spend paused: the resume's due instant is placed exactly this
/// far after the instant the pause took effect, so the extension the resume owes the execution
/// timeout is an exact span rather than one that depends on how fast the host runs.
const PAUSED_FOR: Duration = Duration::from_secs(120);

/// The refusal sentence a `DurableExecutionArn` naming no execution OF A FUNCTION THIS
/// EMULATOR HOLDS gets, as this service words every resource-shaped refusal.
fn not_found_sentence(arn: &str) -> String {
    format!("Durable execution not found: {arn}")
}

/// The WHOLE sentence the durable-execution API date answers when the FUNCTION the
/// identifier names is not one this account holds at the version it names: the identifier is
/// read function-first, so the missing resource is the function and the sentence names
/// nothing of the request (`crate::state::DURABLE_FUNCTION_NOT_FOUND_MESSAGE`).
const FUNCTION_NOT_FOUND: &str = "Function not found";

/// The refusal sentence a move asked of an execution whose status does not admit it gets.
fn status_conflict_sentence(arn: &str, status: &str, admitted: &str) -> String {
    format!(
        "The durable execution {arn} is {status}: this operation is only valid for a durable \
         execution that is {admitted}"
    )
}

/// The refusal sentence a second pause or resume of an execution one is already being applied
/// to gets.
fn in_progress_sentence(arn: &str, operation: &str) -> String {
    format!(
        "A {operation} of the durable execution {arn} is already in progress: another \
         operation is in progress"
    )
}

/// The unqualified ARN a function of `name` carries.
fn function_arn(name: &str) -> String {
    format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{name}")
}

/// The path form of a `DurableExecutionArn`: the label is not greedy, so the slashes the ARN
/// carries are percent-encoded, exactly as an SDK encodes them.
fn in_path(arn: &str) -> String {
    arn.replace('/', "%2F")
}

/// Create the durable function `name`, publishing a version and an alias so every qualifier
/// form resolves, with `timeout` as its `DurableConfig$ExecutionTimeout`, and bring it to
/// `Active`.
async fn create_durable_function(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
    timeout: i64,
) {
    let created = create_function(
        router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Publish": true,
            "DurableConfig": { "KMSKeyArn": KMS_KEY, "ExecutionTimeout": timeout },
            "Code": { "ZipFile": zip_file(&package_bytes(64)) },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {name}: CreateFunction must answer 201, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    let alias = json_call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/aliases"),
        &json!({ "Name": "live", "FunctionVersion": "1" }),
    )
    .await;
    assert_eq!(
        alias.status,
        201,
        "case {name}: CreateAlias must answer 201, got {} {}",
        alias.status,
        String::from_utf8_lossy(&alias.body)
    );
    make_activation_due(engine);
}

/// Start a durable execution of `function` named `execution` (with `query` appended to the
/// invocation) and answer the handle the invocation reported.
///
/// The invocation is asynchronous, so the run of the handler happens on a task of its own:
/// [`hold_async_delivery`] then moves the instant that run falls due out of the way, which is
/// what keeps the execution `RUNNING` for the rest of the row without anything here waiting on
/// a span.
async fn start_execution(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    function: &str,
    query: &str,
    execution: &str,
) -> String {
    let started = send(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/invocations{query}"),
        "application/octet-stream",
        b"{}".to_vec(),
        &[
            ("x-amz-invocation-type", "Event".to_string()),
            (DURABLE_EXECUTION_NAME_HEADER, execution.to_string()),
        ],
    )
    .await;
    assert_eq!(
        started.status,
        202,
        "case {execution:?}: the invocation must be accepted, got {} {}",
        started.status,
        String::from_utf8_lossy(&started.body)
    );
    hold_async_delivery(engine);
    let arn = started
        .header(DURABLE_EXECUTION_ARN_HEADER)
        .unwrap_or_default();
    assert!(
        !arn.is_empty(),
        "case {execution:?}: the invocation must answer the execution's own ARN, got {}",
        String::from_utf8_lossy(&started.body)
    );
    arn
}

/// `PauseDurableExecution` on the execution `arn` addresses.
async fn pause(router: &MultiServiceRouter, arn: &str, body: &Value) -> Answer {
    json_call(
        router,
        "POST",
        &format!("{DURABLE_EXECUTIONS_URI}/{}/pause", in_path(arn)),
        body,
    )
    .await
}

/// `ResumeDurableExecution` on the same handle.
async fn resume(router: &MultiServiceRouter, arn: &str, body: &Value) -> Answer {
    json_call(
        router,
        "POST",
        &format!("{DURABLE_EXECUTIONS_URI}/{}/resume", in_path(arn)),
        body,
    )
    .await
}

/// `DeleteDurableExecution` on the same handle.
async fn delete(router: &MultiServiceRouter, arn: &str) -> Answer {
    json_call(
        router,
        "DELETE",
        &format!("{DURABLE_EXECUTIONS_URI}/{}", in_path(arn)),
        &Value::Null,
    )
    .await
}

/// `StopDurableExecution` on the same handle, which is how a row reaches the `STOPPED`
/// terminal status.
async fn stop(router: &MultiServiceRouter, arn: &str) -> Answer {
    json_call(
        router,
        "POST",
        &format!("{DURABLE_EXECUTIONS_URI}/{}/stop", in_path(arn)),
        &json!({ "ErrorType": "OperatorStop" }),
    )
    .await
}

/// `GetDurableExecution` on the same handle, with `query` appended.
async fn get_execution(router: &MultiServiceRouter, arn: &str, query: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!("{DURABLE_EXECUTIONS_URI}/{}{query}", in_path(arn)),
        &Value::Null,
    )
    .await
}

/// `GetDurableExecutionHistory` on the same handle.
async fn get_history(router: &MultiServiceRouter, arn: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!("{DURABLE_EXECUTIONS_URI}/{}/history", in_path(arn)),
        &Value::Null,
    )
    .await
}

/// `ListDurableExecutionsByFunction` on `function`.
async fn list(router: &MultiServiceRouter, function: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!("{DURABLE_EXECUTIONS_BY_FUNCTION_URI}/{function}/durable-executions"),
        &Value::Null,
    )
    .await
}

/// The event types a history answer reported, in the order it reported them.
fn event_types(answer: &Answer) -> Vec<String> {
    answer
        .json()
        .get("Events")
        .and_then(Value::as_array)
        .map(|events| {
            events
                .iter()
                .map(|event| event["EventType"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The one event of `event_type` a history answer reported, or `Value::Null`.
fn event_of(answer: &Answer, event_type: &str) -> Value {
    answer
        .json()
        .get("Events")
        .and_then(Value::as_array)
        .and_then(|events| {
            events
                .iter()
                .find(|event| event["EventType"] == json!(event_type))
                .cloned()
        })
        .unwrap_or(Value::Null)
}

/// Move every pause that is still falling due into the past, so the next read materialises the
/// `RUNNING` -> `PAUSED` transition the clock owes. This is what waiting the pause out would
/// do, without waiting.
fn make_pause_due(engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsLambdaAwsgirapiserviceState>();
    let mut store = state.lock();
    let past = SystemTime::now() - PAUSE_BACKDATE;
    for function in store.functions.values_mut() {
        for execution in function.durable_executions.values_mut() {
            if execution.lifecycle.paused_due.is_some() {
                execution.lifecycle.paused_due = Some(past);
            }
        }
    }
}

/// Move every resume that is still falling due to exactly [`PAUSED_FOR`] after the instant its
/// pause took effect, so the span the execution spent paused — and so the extension the resume
/// owes its `ExecutionTimeout` — is an exact one.
fn make_resume_due(engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsLambdaAwsgirapiserviceState>();
    let mut store = state.lock();
    for function in store.functions.values_mut() {
        for execution in function.durable_executions.values_mut() {
            let Some(paused_at) = execution.lifecycle.paused_at else {
                continue;
            };
            if execution.lifecycle.running_due.is_some() {
                execution.lifecycle.running_due = Some(paused_at + PAUSED_FOR);
            }
        }
    }
}

/// Move every accepted deletion's removal into the past, so the next read materialises the
/// removal the clock owes.
fn make_delete_due(engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsLambdaAwsgirapiserviceState>();
    let mut store = state.lock();
    let past = SystemTime::now() - Duration::from_secs(1);
    for function in store.functions.values_mut() {
        for execution in function.durable_executions.values_mut() {
            if execution.lifecycle.deleted_due.is_some() {
                execution.lifecycle.deleted_due = Some(past);
            }
        }
    }
}

/// Move every stored durable execution's `ExecutionTimeout` into the past, so the next read
/// materialises the `RUNNING` -> `TIMED_OUT` transition the clock owes.
fn make_timeout_due(engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsLambdaAwsgirapiserviceState>();
    let mut store = state.lock();
    let past = SystemTime::now() - Duration::from_secs(1);
    for function in store.functions.values_mut() {
        for execution in function.durable_executions.values_mut() {
            execution.timeout_due = Some(past);
        }
    }
}

/// Move the instant every queued asynchronous invocation's delivery attempt falls due far out,
/// so the RUN of the handler does not settle the execution while the row drives its lifecycle.
///
/// The entry is the one place that instant lives and the delivery task LOOKS at it rather than
/// sleeping a span fixed when it started, so moving it is what holds the run off.
fn hold_async_delivery(engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsLambdaAwsgirapiserviceState>();
    let mut store = state.lock();
    let far_out = SystemTime::now() + Duration::from_secs(3_600);
    for function in store.functions.values_mut() {
        for invocation in &mut function.async_invocations {
            invocation.attempt_due = far_out;
        }
    }
}

/// One row of the pause-and-resume table: how the function and the execution are configured
/// and addressed, and what the pause states.
struct PauseCase {
    case: &'static str,
    /// The `DurableConfig$ExecutionTimeout` the function runs under, in seconds.
    timeout_seconds: i64,
    /// The query the invocation that starts the execution carries.
    query: &'static str,
    /// The version the execution runs under, which its ARN carries.
    version: &'static str,
    execution: &'static str,
    /// The `Reason` the pause states, and `None` for a pause that states none.
    reason: Option<String>,
    /// The `ClientToken` the pause carries, and `None` for one that carries none.
    client_token: Option<&'static str>,
    /// What the request says about `ExecutionTimeoutPaused`: `None` leaves the member out, so
    /// the model's own `default: true` stands.
    states_timeout_paused: Option<bool>,
    /// The value a read must report for it.
    timeout_paused: bool,
}

/// The rows: a pause that states nothing but the ARN (so the model's default for
/// `ExecutionTimeoutPaused` stands), one that states a reason and a client token at a published
/// version, one that explicitly does NOT pause the execution timeout through an alias, and one
/// whose reason is as long as its member admits on a function with the model's maximum
/// `ExecutionTimeout`.
fn pause_cases() -> Vec<PauseCase> {
    vec![
        PauseCase {
            case: "a pause stating nothing but the ARN, at the unpublished version",
            timeout_seconds: 3_600,
            query: "",
            version: VERSION_LATEST,
            execution: "paused-by-default",
            reason: None,
            client_token: None,
            states_timeout_paused: None,
            timeout_paused: true,
        },
        PauseCase {
            case: "a reason and a client token, at a published version, pausing the timeout",
            timeout_seconds: 7_200,
            query: "?Qualifier=1",
            version: "1",
            execution: "paused_by-an-operator9",
            reason: Some("the operator is draining the fleet".to_string()),
            client_token: Some("pause-token-1"),
            states_timeout_paused: Some(true),
            timeout_paused: true,
        },
        PauseCase {
            case: "a pause that does not pause the execution timeout, through an alias",
            timeout_seconds: 86_400,
            query: "?Qualifier=live",
            version: "1",
            execution: "paused-with-a-live-timeout",
            reason: Some("waiting on an upstream fix".to_string()),
            client_token: Some("pause-token-2"),
            states_timeout_paused: Some(false),
            timeout_paused: false,
        },
        PauseCase {
            case: "the longest reason the member admits, under the model's maximum timeout",
            // `DurableConfig$ExecutionTimeout` is `@range(min: 1, max: 31622400)`.
            timeout_seconds: 31_622_400,
            query: "",
            version: VERSION_LATEST,
            execution: "paused-with-the-longest-reason",
            // `PauseReason` is `@length(min: 0, max: 1024)`.
            reason: Some("r".repeat(1024)),
            client_token: Some("pause-token-3"),
            states_timeout_paused: Some(true),
            timeout_paused: true,
        },
    ]
}

/// The body a row's pause sends.
fn pause_body(case: &PauseCase) -> Value {
    let mut body = json!({});
    if let Some(reason) = case.reason.as_ref() {
        body["Reason"] = json!(reason);
    }
    if let Some(token) = case.client_token {
        body["ClientToken"] = json!(token);
    }
    if let Some(states) = case.states_timeout_paused {
        body["ExecutionTimeoutPaused"] = json!(states);
    }
    body
}

#[tokio::test]
async fn a_pause_and_a_resume_move_the_execution_the_clock_owes() {
    for case in pause_cases() {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let function = "durable-pause";
        create_durable_function(&router, &engine, function, case.timeout_seconds).await;
        let arn = start_execution(&router, &engine, function, case.query, case.execution).await;
        assert!(
            arn.starts_with(&format!(
                "{}:{}/durable-execution/{}/",
                function_arn(function),
                case.version,
                case.execution
            )),
            "case {:?}: the handle must name the execution at its version, got {arn:?}",
            case.case
        );

        // Before anything is paused: the execution is running, nothing reports a pause, and
        // the timeout it expects is the one its function's `DurableConfig` set.
        let running = get_execution(&router, &arn, "").await;
        let started = running.json()["StartTimestamp"].as_f64().unwrap_or_default();
        #[allow(clippy::cast_precision_loss)]
        let configured_timeout = started + case.timeout_seconds as f64;
        assert_eq!(
            (
                running.status,
                running.string("Status"),
                running.json()["PauseDetails"].clone(),
                running.json()["ExpectedExecutionTimeoutTimestamp"].as_f64(),
            ),
            (
                200,
                Some(STATUS_RUNNING.to_string()),
                Value::Null,
                Some(configured_timeout),
            ),
            "case {:?}: a running execution reports no pause and the timeout it was \
             configured with, got {}",
            case.case,
            String::from_utf8_lossy(&running.body)
        );

        // The pause is ACCEPTED: 202, and the execution is still RUNNING, because "the status
        // changes when Lambda processes the request".
        let accepted = pause(&router, &arn, &pause_body(&case)).await;
        assert_eq!(
            accepted.status,
            202,
            "case {:?}: the pause must answer 202, got {} {}",
            case.case,
            accepted.status,
            String::from_utf8_lossy(&accepted.body)
        );
        let still_running = get_execution(&router, &arn, "").await;
        assert_eq!(
            (
                still_running.string("Status"),
                still_running.json()["PauseDetails"].clone(),
            ),
            (Some(STATUS_RUNNING.to_string()), Value::Null),
            "case {:?}: the pause answers while the execution is still {STATUS_RUNNING}, got {}",
            case.case,
            String::from_utf8_lossy(&still_running.body)
        );

        // A repeat under the SAME client token "doesn't pause the execution again and returns
        // a successful response instead of an error"; one under another token finds a pause
        // already in progress, which is the other reading of the modelled conflict.
        if let Some(token) = case.client_token {
            let repeat = pause(&router, &arn, &pause_body(&case)).await;
            assert_eq!(
                (
                    repeat.status,
                    event_types(&get_history(&router, &arn).await).len(),
                ),
                (202, 1),
                "case {:?}: a repeat under {token:?} must answer success and apply nothing, \
                 got {} {}",
                case.case,
                repeat.status,
                String::from_utf8_lossy(&repeat.body)
            );
        }
        let second = pause(&router, &arn, &json!({ "ClientToken": "another-token" })).await;
        assert_eq!(
            (
                second.status,
                second.error_code().contains("ResourceConflictException"),
                second.string("message").or_else(|| second.string("Message")),
            ),
            (409, true, Some(in_progress_sentence(&arn, "pause"))),
            "case {:?}: a second pause must be refused as a conflict, got {} {}",
            case.case,
            second.status,
            String::from_utf8_lossy(&second.body)
        );

        // And when the move falls due, the execution is paused: the status, the details of the
        // pause the call stated, and the timeout the pause suspended.
        make_pause_due(&engine);
        let paused = get_execution(&router, &arn, "").await;
        let requested = paused.json()["PauseDetails"]["PauseRequestTimestamp"].clone();
        assert_eq!(
            (
                paused.string("Status"),
                paused.json()["PauseDetails"]["Reason"].clone(),
                paused.json()["PauseDetails"]["ExecutionTimeoutPaused"].clone(),
                requested.is_number(),
            ),
            (
                Some(STATUS_PAUSED.to_string()),
                case.reason.clone().map_or(Value::Null, Value::from),
                json!(case.timeout_paused),
                true,
            ),
            "case {:?}: the paused execution must report the pause this call stated, got {}",
            case.case,
            String::from_utf8_lossy(&paused.body)
        );
        let expected_while_paused = match case.timeout_paused {
            // "While the execution is paused with its execution timeout paused, this value is
            // 366 days after the start time."
            true => started + MAX_LIFETIME_SECONDS,
            // A pause that did not pause the timeout leaves it exactly where it was.
            false => configured_timeout,
        };
        assert_eq!(
            paused.json()["ExpectedExecutionTimeoutTimestamp"].as_f64(),
            Some(expected_while_paused),
            "case {:?}: expected the timeout a paused execution reports, got {}",
            case.case,
            String::from_utf8_lossy(&paused.body)
        );

        // "This field is only present if you set IncludeExecutionData to true in the request":
        // the reason is execution data, so a compact read withholds it and still reports the
        // rest of the pause.
        let compact = get_execution(&router, &arn, "?IncludeExecutionData=false").await;
        assert_eq!(
            (
                compact.json()["PauseDetails"]["Reason"].clone(),
                compact.json()["PauseDetails"]["PauseRequestTimestamp"].clone(),
                compact.json()["PauseDetails"]["ExecutionTimeoutPaused"].clone(),
            ),
            (Value::Null, requested.clone(), json!(case.timeout_paused)),
            "case {:?}: a compact read must withhold the reason alone, got {}",
            case.case,
            String::from_utf8_lossy(&compact.body)
        );

        // The history records what happened: the start, then the pause, carrying the request
        // it came from inside the envelope the model declares.
        let history = get_history(&router, &arn).await;
        assert_eq!(
            event_types(&history),
            vec![
                EVENT_EXECUTION_STARTED.to_string(),
                EVENT_EXECUTION_PAUSED.to_string()
            ],
            "case {:?}: expected the start and the pause, got {}",
            case.case,
            String::from_utf8_lossy(&history.body)
        );
        let pause_event = event_of(&history, EVENT_EXECUTION_PAUSED);
        assert_eq!(
            (
                pause_event["EventId"].clone(),
                pause_event["ExecutionPausedDetails"]["PauseRequestTimestamp"].clone(),
                pause_event["ExecutionPausedDetails"]["Reason"]["Payload"].clone(),
                pause_event["ExecutionPausedDetails"]["ExecutionTimeoutPaused"].clone(),
            ),
            (
                json!(2),
                requested.clone(),
                case.reason.clone().map_or(Value::Null, Value::from),
                json!(case.timeout_paused),
            ),
            "case {:?}: the pause event must record the pause this call made, got {pause_event}",
            case.case
        );

        // The resume is accepted the same way: 202 while the execution is still PAUSED, and
        // the move back to RUNNING when the clock makes it due.
        let resumed = resume(
            &router,
            &arn,
            &json!({ "Reason": "the upstream fix shipped", "ClientToken": "resume-token" }),
        )
        .await;
        assert_eq!(
            resumed.status,
            202,
            "case {:?}: the resume must answer 202, got {} {}",
            case.case,
            resumed.status,
            String::from_utf8_lossy(&resumed.body)
        );
        let still_paused = get_execution(&router, &arn, "").await;
        assert_eq!(
            still_paused.string("Status"),
            Some(STATUS_PAUSED.to_string()),
            "case {:?}: the resume answers while the execution is still {STATUS_PAUSED}, got {}",
            case.case,
            String::from_utf8_lossy(&still_paused.body)
        );
        make_resume_due(&engine);
        let running_again = get_execution(&router, &arn, "").await;
        // "If true, Lambda extends the execution timeout by the time the execution spends
        // paused": the extension is exactly the span the execution was paused for, and a pause
        // that did not pause the timeout extends it by nothing.
        let expected_after_resume = match case.timeout_paused {
            true => configured_timeout + PAUSED_FOR.as_secs_f64(),
            false => configured_timeout,
        };
        assert_eq!(
            (
                running_again.string("Status"),
                running_again.json()["PauseDetails"].clone(),
                running_again.json()["ExpectedExecutionTimeoutTimestamp"].as_f64(),
            ),
            (
                Some(STATUS_RUNNING.to_string()),
                Value::Null,
                Some(expected_after_resume),
            ),
            "case {:?}: the resumed execution must be running again with the timeout the \
             pause cost it, got {}",
            case.case,
            String::from_utf8_lossy(&running_again.body)
        );
        let history = get_history(&router, &arn).await;
        assert_eq!(
            event_types(&history),
            vec![
                EVENT_EXECUTION_STARTED.to_string(),
                EVENT_EXECUTION_PAUSED.to_string(),
                EVENT_EXECUTION_RESUMED.to_string(),
            ],
            "case {:?}: expected the start, the pause and the resume, got {}",
            case.case,
            String::from_utf8_lossy(&history.body)
        );
        let resume_event = event_of(&history, EVENT_EXECUTION_RESUMED);
        assert_eq!(
            (
                resume_event["EventId"].clone(),
                resume_event["ExecutionResumedDetails"]["ResumeRequestTimestamp"].is_number(),
                resume_event["ExecutionResumedDetails"]["Reason"]["Payload"].clone(),
            ),
            (json!(3), true, json!("the upstream fix shipped")),
            "case {:?}: the resume event must record the resume this call made, got \
             {resume_event}",
            case.case
        );
    }
}

#[tokio::test]
async fn a_resume_cancels_a_pause_that_has_not_taken_effect() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "durable-pause-cancelled";
    create_durable_function(&router, &engine, function, 3_600).await;
    let arn = start_execution(&router, &engine, function, "", "cancelled-pause").await;

    let accepted = pause(&router, &arn, &json!({ "Reason": "a mistake" })).await;
    // "If the execution status is PAUSING, this operation cancels the pause": the pause has
    // not taken effect, so the resume leaves the execution running as it never stopped being.
    let cancelled = resume(&router, &arn, &json!({ "Reason": "never mind" })).await;
    assert_eq!(
        (accepted.status, cancelled.status),
        (202, 202),
        "both calls must be accepted, got {} and {} ({})",
        accepted.status,
        cancelled.status,
        String::from_utf8_lossy(&cancelled.body)
    );

    make_pause_due(&engine);
    let read = get_execution(&router, &arn, "").await;
    assert_eq!(
        (
            read.string("Status"),
            read.json()["PauseDetails"].clone(),
            event_types(&get_history(&router, &arn).await),
        ),
        (
            Some(STATUS_RUNNING.to_string()),
            Value::Null,
            vec![EVENT_EXECUTION_STARTED.to_string()],
        ),
        "a cancelled pause must leave the execution running and append no event, got {}",
        String::from_utf8_lossy(&read.body)
    );
}

/// One row of the deletion table: how the execution reached the terminal status a deletion is
/// admitted from.
struct DeleteCase {
    case: &'static str,
    execution: &'static str,
    /// The status the execution must be in when the deletion arrives.
    terminal: &'static str,
    /// What brings the execution to that status.
    end: End,
}

/// How a row's execution reaches its terminal status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// A caller stopped it (`StopDurableExecution`).
    Stopped,
    /// Its own `ExecutionTimeout` fell due.
    TimedOut,
}

/// The rows: an execution a caller stopped, and one its own `ExecutionTimeout` ended — two
/// different terminal statuses, which is what the rule generalises over.
fn delete_cases() -> Vec<DeleteCase> {
    vec![
        DeleteCase {
            case: "an execution a caller stopped",
            execution: "deleted-after-a-stop",
            terminal: STATUS_STOPPED,
            end: End::Stopped,
        },
        DeleteCase {
            case: "an execution its own ExecutionTimeout ended",
            execution: "deleted-after-a-timeout",
            terminal: STATUS_TIMED_OUT,
            end: End::TimedOut,
        },
    ]
}

#[tokio::test]
async fn a_delete_removes_the_execution_once_its_removal_is_due() {
    for case in delete_cases() {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let function = "durable-delete";
        create_durable_function(&router, &engine, function, 3_600).await;
        let arn = start_execution(&router, &engine, function, "", case.execution).await;

        // A deletion is admitted only from a terminal state, so one asked of the live
        // execution is refused and leaves it exactly where it is.
        let refused = delete(&router, &arn).await;
        assert_eq!(
            (
                refused.status,
                refused.error_code().contains("ResourceConflictException"),
                refused.string("message").or_else(|| refused.string("Message")),
            ),
            (
                409,
                true,
                Some(status_conflict_sentence(
                    &arn,
                    STATUS_RUNNING,
                    "in a terminal state (SUCCEEDED, FAILED, STOPPED, or TIMED_OUT)"
                )),
            ),
            "case {:?}: a delete of a running execution must be a conflict, got {} {}",
            case.case,
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );

        match case.end {
            End::Stopped => {
                let stopped = stop(&router, &arn).await;
                assert_eq!(
                    stopped.status,
                    200,
                    "case {:?}: the stop must answer 200, got {} {}",
                    case.case,
                    stopped.status,
                    String::from_utf8_lossy(&stopped.body)
                );
            }
            End::TimedOut => make_timeout_due(&engine),
        }        let terminal = get_execution(&router, &arn, "").await;
        assert_eq!(
            (
                terminal.string("Status"),
                terminal.json()["ExpectedExecutionTimeoutTimestamp"].clone(),
            ),
            (Some(case.terminal.to_string()), Value::Null),
            "case {:?}: the execution must be {} and report no expected timeout, got {}",
            case.case,
            case.terminal,
            String::from_utf8_lossy(&terminal.body)
        );

        // The deletion is ACCEPTED: 202 carrying the instant it was accepted at, and the
        // execution is `DELETING` "until the deletion finishes".
        let accepted = delete(&router, &arn).await;
        let requested = accepted.json()["DeletionRequestTimestamp"].clone();
        assert_eq!(
            (accepted.status, requested.is_number()),
            (202, true),
            "case {:?}: the delete must answer 202 with the instant it was accepted, got {} {}",
            case.case,
            accepted.status,
            String::from_utf8_lossy(&accepted.body)
        );
        let deleting = get_execution(&router, &arn, "").await;
        assert_eq!(
            deleting.string("Status"),
            Some(STATUS_DELETING.to_string()),
            "case {:?}: the execution must be {STATUS_DELETING} until the removal is due, got {}",
            case.case,
            String::from_utf8_lossy(&deleting.body)
        );

        // The operation is `@idempotent`: a deletion already under way is not accepted a
        // second time and answers what the first request was answered.
        let repeat = delete(&router, &arn).await;
        assert_eq!(
            (
                repeat.status,
                repeat.json()["DeletionRequestTimestamp"].clone(),
            ),
            (202, requested.clone()),
            "case {:?}: a repeat must answer the instant the deletion was accepted, got {} {}",
            case.case,
            repeat.status,
            String::from_utf8_lossy(&repeat.body)
        );

        // And once the removal falls due the execution and its data are gone: every read of
        // the handle is the refusal an execution this emulator does not hold gets, and the
        // listing no longer reports it.
        make_delete_due(&engine);
        let gone = get_execution(&router, &arn, "").await;
        assert_eq!(
            (
                gone.status,
                gone.error_code().contains("ResourceNotFoundException"),
                gone.string("message").or_else(|| gone.string("Message")),
            ),
            (404, true, Some(not_found_sentence(&arn))),
            "case {:?}: a deleted execution must be not found, got {} {}",
            case.case,
            gone.status,
            String::from_utf8_lossy(&gone.body)
        );
        let listed = list(&router, function).await;
        assert_eq!(
            (
                listed.status,
                listed.json()["DurableExecutions"]
                    .as_array()
                    .map(Vec::len)
                    .unwrap_or_default(),
            ),
            (200, 0),
            "case {:?}: the listing must no longer report the deleted execution, got {}",
            case.case,
            String::from_utf8_lossy(&listed.body)
        );
    }
}

/// One row of the status-refusal table: which move is asked of an execution whose status does
/// not admit it.
struct RefusalCase {
    case: &'static str,
    /// Whether the execution is paused before the move is asked.
    paused: bool,
    /// The move, as the operation's own path segment names it.
    operation: &'static str,
    /// The statuses the refusal says the move is admitted from.
    admitted: &'static str,
    /// The status the refusal must name the execution as being in.
    status: &'static str,
}

/// The rows: a resume of an execution nobody paused, a pause of an execution already paused,
/// and a deletion of a paused one — each admitted from a status the execution is not in.
fn refusal_cases() -> Vec<RefusalCase> {
    vec![
        RefusalCase {
            case: "a resume of an execution nobody paused",
            paused: false,
            operation: "resume",
            admitted: "PAUSED or PAUSING",
            status: STATUS_RUNNING,
        },
        RefusalCase {
            case: "a pause of an execution already paused",
            paused: true,
            operation: "pause",
            admitted: "RUNNING",
            status: STATUS_PAUSED,
        },
        RefusalCase {
            case: "a delete of a paused execution",
            paused: true,
            operation: "delete",
            admitted: "in a terminal state (SUCCEEDED, FAILED, STOPPED, or TIMED_OUT)",
            status: STATUS_PAUSED,
        },
    ]
}

#[tokio::test]
async fn a_move_a_status_does_not_admit_is_refused_as_a_conflict() {
    for case in refusal_cases() {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let function = "durable-lifecycle-conflict";
        create_durable_function(&router, &engine, function, 3_600).await;
        let arn = start_execution(&router, &engine, function, "", "conflicting-move").await;
        if case.paused {
            let accepted = pause(&router, &arn, &json!({})).await;
            assert_eq!(
                accepted.status,
                202,
                "case {:?}: the pause must be accepted, got {} {}",
                case.case,
                accepted.status,
                String::from_utf8_lossy(&accepted.body)
            );
            make_pause_due(&engine);
        }

        let answer = match case.operation {
            "pause" => pause(&router, &arn, &json!({})).await,
            "resume" => resume(&router, &arn, &json!({})).await,
            _ => delete(&router, &arn).await,
        };
        assert_eq!(
            (
                answer.status,
                answer.error_code().contains("ResourceConflictException"),
                answer.string("message").or_else(|| answer.string("Message")),
            ),
            (
                409,
                true,
                Some(status_conflict_sentence(&arn, case.status, case.admitted)),
            ),
            "case {:?}: expected the modelled conflict naming the status, got {} {}",
            case.case,
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );

        // And the execution the refusal was asked about is untouched.
        let read = get_execution(&router, &arn, "").await;
        assert_eq!(
            read.string("Status"),
            Some(case.status.to_string()),
            "case {:?}: a refused move must leave the execution where it was, got {}",
            case.case,
            String::from_utf8_lossy(&read.body)
        );
    }
}

#[tokio::test]
async fn a_move_of_an_execution_nothing_started_is_refused() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "durable-lifecycle-missing";
    create_durable_function(&router, &engine, function, 3_600).await;
    let handle = start_execution(&router, &engine, function, "", "live-execution").await;

    // Each component of the handle swapped for one that names nothing this emulator holds.
    // The identifier is read FUNCTION FIRST, so a swap of the function or of the version it
    // names reports the missing FUNCTION, and only a handle whose function resolves reports
    // the missing execution.
    let arns: Vec<(&str, String, String)> = vec![
        (
            "a function this emulator does not hold",
            handle.replace(function, "no-such-function"),
            FUNCTION_NOT_FOUND.to_string(),
        ),
        (
            "a version the execution does not run under",
            handle.replace(":$LATEST/", ":7/"),
            FUNCTION_NOT_FOUND.to_string(),
        ),
        (
            "an execution name nothing started",
            handle.replace("/live-execution/", "/no-such-execution/"),
            not_found_sentence(&handle.replace("/live-execution/", "/no-such-execution/")),
        ),
        (
            "the right execution under another id",
            format!(
                "{}/0123456789abcdef0123456789abcdef",
                handle.rsplit_once('/').map_or("", |(head, _)| head)
            ),
            not_found_sentence(&format!(
                "{}/0123456789abcdef0123456789abcdef",
                handle.rsplit_once('/').map_or("", |(head, _)| head)
            )),
        ),
    ];

    for (case, arn, expected) in arns {
        assert_ne!(
            arn, handle,
            "case {case:?}: the row must name something other than the live execution"
        );
        for operation in ["pause", "resume", "delete"] {
            let answer = match operation {
                "pause" => pause(&router, &arn, &json!({})).await,
                "resume" => resume(&router, &arn, &json!({})).await,
                _ => delete(&router, &arn).await,
            };
            assert_eq!(
                (
                    answer.status,
                    answer.error_code().contains("ResourceNotFoundException"),
                    answer.string("message").or_else(|| answer.string("Message")),
                ),
                (404, true, Some(expected.clone())),
                "case {case:?}: expected the modelled 404 {expected:?} from {operation} for \
                 {arn}, got {} {}",
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
        }
    }

    // And the live execution the rows were derived from is untouched by every refusal.
    let read = get_execution(&router, &handle, "").await;
    assert_eq!(
        (read.status, read.string("Status")),
        (200, Some(STATUS_RUNNING.to_string())),
        "a refused move must leave the live execution running, got {} {}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
}
