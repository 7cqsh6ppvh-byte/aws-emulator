// SPDX-License-Identifier: CC0-1.0

//! What `Invoke` answers for a NODE handler whose runtime ENDED instead of answering the
//! invocation — a handler that reached the language's own exit, which on a managed runtime
//! takes the runtime process with it.
//!
//! The rules pinned here:
//!
//! * the invocation is still HTTP 200 under the unhandled function-error signal, carrying the
//!   platform's own two-member document — `errorType` `Runtime.ExitError` and an
//!   `errorMessage` framed as `RequestId: <the id of THIS invocation> Error: <how the runtime
//!   ended>`, where how it ended is `Runtime exited with error: exit status <status>` for a
//!   runtime that ended with an error status and `Runtime exited without providing a reason`
//!   for one that ended with none. The status is the one a process ends with, which is the
//!   low byte of what the exit asked for;
//! * the execution environment such a run was served in is DISCARDED, so the invocation
//!   after it is served in one built for it — it pays an initialization of its own and finds
//!   none of the module-level state the exiting run left behind — while an ordinary run
//!   leaves its environment standing.
//!
//! The rows differ along what the first rule generalises over: the status the exit takes (one
//! error status, another, the largest a process ends with, zero), the FORM the exit's argument
//! has (a status, none at all), and a figure past the byte a process's status is carried in
//! (both one whose low byte is an error status and one whose low byte is zero). Every row
//! drives real HTTP requests through the router, and the environment-discarded half is read
//! off both the run's own answer and the `REPORT` line of a log tail, which states an
//! initialization span only for a run that paid one.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

// The lock that makes the suites which RUN handlers one stream of invocations, the reading of
// an answer that reports one of the emulator's OWN host bounds rather than what the run came
// to, and the form every AWS request id has.
use crate::invoke_request_id::{is_host_bound, is_request_id, one_invocation_stream_at_a_time};
// The one node archive writer this target has: a package is written by it rather than by a
// second copy of the same writer.
use crate::node_invoke_run::package;

/// Where `CreateFunction` and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A SigV4 credential scope naming this service's signing name (`lambda`) in `us-east-1`.
/// Nothing in it is verified: the harness turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The module and entry point the package here is configured with.
const HANDLER_NAME: &str = "index.handler";

/// The `Runtime` the rows run: an entry of the model's own `Runtime` enum
/// (`smithy_query(query="shape",shape="Runtime")`) naming a managed Node.js release line.
const RUNTIME: &str = "nodejs20.x";

/// The `Timeout` the functions here carry, in seconds. Every handler exits or returns at once,
/// so what this covers is the host's own scheduling under a target that runs its suites in
/// parallel; generous on purpose, since no row tests a timeout.
const FUNCTION_TIMEOUT_SECONDS: i64 = 25;

/// The `MemorySize` the functions here carry. No row tests the memory ceiling.
const FUNCTION_MEMORY_MB: i64 = 256;

/// How long a wait for a condition this suite depends on may take, and how often it looks
/// again. The transition is owed by the CLOCK, so the wait is for the CONDITION and the
/// deadline is generous — a loaded host may take far longer than an idle one.
const CONDITION_BUDGET: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The class the platform reports a run whose runtime exited under.
const RUNTIME_EXIT_ERROR: &str = "Runtime.ExitError";

/// The signal an invocation whose run failed carries.
const FUNCTION_ERROR_HEADER: &str = "x-amz-function-error";
const FUNCTION_ERROR_UNHANDLED: &str = "Unhandled";

/// The header the answer names the invocation's own request id in.
const REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// The field of a `REPORT` line that states what an initialization took, which only a run
/// that PAID one carries.
const INIT_DURATION_FIELD: &str = "Init Duration:";

/// What a dispatched request answered.
struct Answer {
    status: u16,
    headers: http::HeaderMap,
    body: bytes::Bytes,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }

    /// The members of the answered document, in the order it carries them.
    fn members(&self) -> Vec<String> {
        self.json()
            .as_object()
            .map(|document| document.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// One member of the answered document as text.
    fn member(&self, name: &str) -> String {
        self.json()
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The execution log of the run, decoded from the `X-Amz-Log-Result` tail.
    fn log_tail(&self) -> String {
        let encoded = self.header("x-amz-log-result").unwrap_or_default();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap_or_default();
        String::from_utf8_lossy(&decoded).to_string()
    }

    /// The `REPORT` line of that log, or the empty string when it carries none.
    fn report_line(&self) -> String {
        self.log_tail()
            .lines()
            .find(|line| line.starts_with("REPORT RequestId: "))
            .unwrap_or_default()
            .to_string()
    }
}

/// One service mounted on its own engine, reached the way the production router reaches it.
fn router_on(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router
}

/// Dispatch one request, with the headers `headers` names.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: &[u8],
    headers: &[(&str, &str)],
) -> Answer {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("http://lambda.us-east-1.amazonaws.com{uri}"))
        .header("host", "lambda.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(bytes::Bytes::from(body.to_vec()))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// Create the node function `name` running `source`, and wait until it reports `State`
/// `Active`, which is when an invocation reaches it.
async fn create_function(router: &MultiServiceRouter, name: &str, source: &str) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": HANDLER_NAME,
            "Timeout": FUNCTION_TIMEOUT_SECONDS,
            "MemorySize": FUNCTION_MEMORY_MB,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(&[("index.js", source)])),
            },
        }))
        .expect("the create body serializes"),
        &[],
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "CreateFunction {name:?} must succeed, got {} {}",
        created.status,
        created.text()
    );
    let deadline = std::time::Instant::now() + CONDITION_BUDGET;
    loop {
        let read = call(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            &[],
            &[],
        )
        .await;
        if read.member("State") == "Active" {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the function {name:?} never became Active within {CONDITION_BUDGET:?}, got {}",
            read.text()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// `Invoke` on `name` with `event`, re-driven while the answer reports one of the emulator's
/// own host bounds rather than what the run came to.
async fn invoke(
    router: &MultiServiceRouter,
    name: &str,
    event: &Value,
    headers: &[(&str, &str)],
) -> Answer {
    let uri = format!("{FUNCTIONS_URI}/{name}/invocations");
    let payload = serde_json::to_vec(event).expect("the event serializes");
    let deadline = std::time::Instant::now() + CONDITION_BUDGET;
    let mut answered = call(router, "POST", &uri, &payload, headers).await;
    while is_host_bound(answered.status, &answered.text()) {
        assert!(
            std::time::Instant::now() < deadline,
            "Invoke on {name:?} never got a run of its own within {CONDITION_BUDGET:?}, got {} {}",
            answered.status,
            answered.text()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
        answered = call(router, "POST", &uri, &payload, headers).await;
    }
    answered
}

/// The handler the rows run: it takes the language's own exit the way the event asks for —
/// with the status the event names, or with no argument at all — and otherwise reports how
/// many invocations the environment it is running in has served, which is what says whether
/// that environment survived.
const EXITING: &str = r#"
let served = 0;

exports.handler = async (event) => {
    served += 1;
    if (event.bare === true) {
        process.exit();
    }
    if (event.exit !== undefined) {
        process.exit(event.exit);
    }
    return { served: served };
};
"#;

/// RULE: a run whose RUNTIME ended instead of answering is reported as the PLATFORM's own
/// failure — a 200 under the unhandled function-error signal, carrying exactly `errorType`
/// and `errorMessage`, the class of a runtime that exited, and the platform's frame naming
/// THIS invocation's request id and how the runtime ended.
///
/// The rows differ along the exit the handler took: an error status, another, the largest a
/// process ends with, zero, no argument at all, and a figure past the byte a process's status
/// is carried in — one whose low byte is an error status and one whose low byte is zero.
#[tokio::test]
async fn a_node_runtime_that_exited_is_reported_with_its_request_id_and_exit_status() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_function(&router, "node-runtime-exit", EXITING).await;

    // (case, the event the row invokes with, the sentence the platform states)
    let cases: &[(&str, Value, &str)] = &[
        (
            "an exit with an error status",
            json!({ "exit": 3 }),
            "Runtime exited with error: exit status 3",
        ),
        (
            "an exit with the status a failing exit takes",
            json!({ "exit": 1 }),
            "Runtime exited with error: exit status 1",
        ),
        (
            "an exit with the largest status a process ends with",
            json!({ "exit": 255 }),
            "Runtime exited with error: exit status 255",
        ),
        (
            "an exit with a status of zero",
            json!({ "exit": 0 }),
            "Runtime exited without providing a reason",
        ),
        (
            "an exit with no argument at all",
            json!({ "bare": true }),
            "Runtime exited without providing a reason",
        ),
        (
            "an exit past the byte a process's status is carried in",
            json!({ "exit": 300 }),
            "Runtime exited with error: exit status 44",
        ),
        (
            "an exit whose own low byte is zero",
            json!({ "exit": 256 }),
            "Runtime exited without providing a reason",
        ),
    ];

    // Every row's frame must name its OWN invocation, so the ids are collected and must all
    // differ: a frame carrying a constant id would pass row by row and fail this.
    let mut framed: BTreeSet<String> = BTreeSet::new();

    for (case, event, sentence) in cases {
        let answered = invoke(&router, "node-runtime-exit", event, &[]).await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: a run whose runtime exited is still a 200 carrying its error \
             document, got {} {}",
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.header(FUNCTION_ERROR_HEADER).as_deref(),
            Some(FUNCTION_ERROR_UNHANDLED),
            "case {case:?}: expected the unhandled function-error signal, got {:?}",
            answered.header(FUNCTION_ERROR_HEADER)
        );
        assert_eq!(
            answered.members(),
            vec!["errorType".to_string(), "errorMessage".to_string()],
            "case {case:?}: expected the platform's own two members, got {}",
            answered.text()
        );
        assert_eq!(
            answered.member("errorType"),
            RUNTIME_EXIT_ERROR,
            "case {case:?}: expected the class of a runtime that exited, got {}",
            answered.text()
        );
        let request_id = answered.header(REQUEST_ID_HEADER).unwrap_or_default();
        assert!(
            is_request_id(&request_id),
            "case {case:?}: expected the answer to name a request id, got {request_id:?}"
        );
        let expected = format!("RequestId: {request_id} Error: {sentence}");
        let actual = answered.member("errorMessage");
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
        assert!(
            framed.insert(request_id.clone()),
            "case {case:?}: the frame must name this invocation's own id, and {request_id:?} \
             already framed another run"
        );
    }
}

/// RULE: a run whose runtime exited takes its execution environment with it — the invocation
/// after it is served in one built for it, which pays an initialization of its own and finds
/// none of the module-level state the exiting run left — while an ordinary run leaves its
/// environment standing.
#[tokio::test]
async fn a_node_runtime_that_exited_takes_its_execution_environment_with_it() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_function(&router, "node-runtime-exit-environment", EXITING).await;

    let tail = [("x-amz-log-type", "Tail")];
    let serving = json!({});

    // The environment is built for the first invocation and then stands: the second is served
    // in it, which is what the run itself reports and what its report line says.
    let cold = invoke(&router, "node-runtime-exit-environment", &serving, &tail).await;
    assert_eq!(
        cold.json().get("served").and_then(Value::as_i64),
        Some(1),
        "case the first invocation: expected the first run of a fresh environment, got {}",
        cold.text()
    );
    assert!(
        cold.report_line().contains(INIT_DURATION_FIELD),
        "case the first invocation: expected the report of a run that paid an initialization, \
         got {:?}",
        cold.report_line()
    );
    let warm = invoke(&router, "node-runtime-exit-environment", &serving, &tail).await;
    assert_eq!(
        warm.json().get("served").and_then(Value::as_i64),
        Some(2),
        "case the second invocation: expected the standing environment to serve it, got {}",
        warm.text()
    );
    assert!(
        !warm.report_line().contains(INIT_DURATION_FIELD),
        "case the second invocation: expected the report of a run that paid no initialization, \
         got {:?}",
        warm.report_line()
    );

    // The run whose runtime exited is reported as the platform's own failure, in the frame
    // that names its own invocation.
    let exited = invoke(
        &router,
        "node-runtime-exit-environment",
        &json!({ "exit": 7 }),
        &tail,
    )
    .await;
    assert_eq!(
        exited.member("errorType"),
        RUNTIME_EXIT_ERROR,
        "case the exiting invocation: expected the class of a runtime that exited, got {}",
        exited.text()
    );
    let expected = format!(
        "RequestId: {} Error: Runtime exited with error: exit status 7",
        exited.header(REQUEST_ID_HEADER).unwrap_or_default()
    );
    assert_eq!(
        exited.member("errorMessage"),
        expected,
        "case the exiting invocation: expected {expected:?}, got {:?}",
        exited.member("errorMessage")
    );

    // So the next invocation is served in an environment built for it: it pays an
    // initialization again and finds none of the state the exiting run left.
    let rebuilt = invoke(&router, "node-runtime-exit-environment", &serving, &tail).await;
    assert_eq!(
        rebuilt.json().get("served").and_then(Value::as_i64),
        Some(1),
        "case the invocation after the exit: expected a fresh environment, got {}",
        rebuilt.text()
    );
    assert!(
        rebuilt.report_line().contains(INIT_DURATION_FIELD),
        "case the invocation after the exit: expected the report of a run that paid an \
         initialization, got {:?}",
        rebuilt.report_line()
    );
}
