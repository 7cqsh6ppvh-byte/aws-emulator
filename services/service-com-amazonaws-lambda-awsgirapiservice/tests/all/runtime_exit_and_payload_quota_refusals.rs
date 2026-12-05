// SPDX-License-Identifier: CC0-1.0

//! Two things this service states about an invocation it will not carry out: the refusal of a
//! payload past the quota, and the report of a run whose RUNTIME ended instead of answering.
//!
//! The rules under test:
//!
//! * a request whose payload is past the quota published for it is refused `413` with AWS's
//!   payload sentence — `<size> byte payload is too large for the <InvocationType> invocation
//!   type (limit <limit> bytes)`, naming the size the request actually carried, the invocation
//!   type whose cap it passed and that cap, which together are what a caller acts on (send
//!   less, or change invocation type);
//! * a run whose RUNTIME ended instead of answering the invocation — a handler reaching the
//!   language's own exit, which on a managed runtime takes the runtime process with it — is
//!   the PLATFORM's failure and not the handler's: the invocation is answered with the
//!   platform's own two-member document (`errorType` `Runtime.ExitError` and an `errorMessage`
//!   framed as `RequestId: <id> Error: <how the runtime ended>`), under the unhandled
//!   function-error signal, and the execution environment that run was served in is
//!   DISCARDED, so the invocation after it pays an initialization of its own.
//!
//! The rows differ along what each rule generalises over: for the quota, the invocation TYPE
//! the request names (none, each the model's enum admits) and the SIZE class around that
//! type's own quota; for the runtime exit, the STATUS the exit takes (a failing one, another,
//! zero, none at all) and the FORM the exit's argument has (a status, an object that is not
//! one).
//!
//! Every row drives real HTTP requests through the router, and the environment-discarded half
//! is read off the `REPORT` line of a log tail, which states an initialization span only for
//! a run that paid one.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ACTIVATION_DELAY;
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

// The one single-module Python package writer this target has, and the lock that makes the
// suites which RUN handlers one stream of invocations.
use crate::invoke_request_id::{is_host_bound, one_invocation_stream_at_a_time};
use crate::synchronous_invoke_run::package;

/// Where `CreateFunction` and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A SigV4 credential scope naming this service's signing name (`lambda`) in `us-east-1`.
/// Nothing in it is verified: the harness turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The module and entry point every package here is configured with.
const HANDLER: &str = "lambda_function.lambda_handler";

/// The `Runtime` the rows run.
const PYTHON: &str = "python3.12";

/// How long past a due instant this suite waits before calling. The transition is owed by the
/// CLOCK, so nothing here sleeps on the emulator's behalf.
const SLACK: Duration = Duration::from_millis(150);

/// The `Timeout` the functions here carry, in seconds. The handlers return or exit at once, so
/// what it covers is the host's own scheduling under a target that runs its suites in
/// parallel; generous on purpose, since no row tests a timeout.
const FUNCTION_TIMEOUT_SECONDS: i32 = 25;

/// How many times a call waits out one of the emulator's own host bounds before its answer is
/// read as the run's, and how long it pauses between those attempts.
const SLOT_ATTEMPTS: usize = 6;
const SLOT_RETRY_PAUSE: Duration = Duration::from_millis(150);

/// "For synchronous invocations, the maximum payload size is 6 MB" (the model's own `Invoke`
/// documentation).
const SYNCHRONOUS_QUOTA: usize = 6 * 1024 * 1024;

/// "For asynchronous invocations, the maximum payload size is 1 MB" (the same sentence).
const ASYNCHRONOUS_QUOTA: usize = 1024 * 1024;

/// The error code AWS answers a payload past the quota with, and the status the modelled
/// `RequestTooLargeException` declares (`@httpError(413)`).
const TOO_LARGE_CODE: &str = "RequestEntityTooLargeException";
const TOO_LARGE_STATUS: u16 = 413;

/// The class the platform reports a run whose runtime exited under.
const RUNTIME_EXIT_ERROR: &str = "Runtime.ExitError";

/// The signal an invocation whose run failed carries.
const FUNCTION_ERROR_HEADER: &str = "x-amz-function-error";
const FUNCTION_ERROR_UNHANDLED: &str = "Unhandled";

/// The header the answer names the invocation's own request id in.
const REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// The field of a `REPORT` line that states what an initialization took, which only a run that
/// PAID one carries.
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

    /// The error code the refusal names, from the header or the body's own member.
    fn error_code(&self) -> String {
        self.header("x-amzn-errortype")
            .or_else(|| {
                self.json()
                    .get("__type")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| self.text())
    }

    /// The sentence the refusal carries.
    fn message(&self) -> String {
        let document = self.json();
        document
            .get("Message")
            .or_else(|| document.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The members of the answered document, in the order it carries them.
    fn members(&self) -> Vec<String> {
        self.json()
            .as_object()
            .map(|document| document.keys().cloned().collect())
            .unwrap_or_default()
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

/// Create a function whose code is `source` and wait out the provisioning window the create
/// documents.
async fn create_function(router: &MultiServiceRouter, name: &str, source: &str) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": PYTHON,
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT_SECONDS,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(source)),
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
    tokio::time::sleep(ACTIVATION_DELAY + SLACK).await;
}

/// `Invoke` on `name`, re-driven while the answer reports one of the emulator's own host
/// bounds rather than what the run came to.
async fn invoke(
    router: &MultiServiceRouter,
    name: &str,
    payload: &[u8],
    headers: &[(&str, &str)],
) -> Answer {
    let uri = format!("{FUNCTIONS_URI}/{name}/invocations");
    let mut answered = call(router, "POST", &uri, payload, headers).await;
    for _ in 1..SLOT_ATTEMPTS {
        if !is_host_bound(answered.status, &answered.text()) {
            break;
        }
        tokio::time::sleep(SLOT_RETRY_PAUSE).await;
        answered = call(router, "POST", &uri, payload, headers).await;
    }
    answered
}

/// A JSON payload of exactly `bytes` bytes: a quoted string padded to length, so the body the
/// quota is measured over is the size the row names and is still the JSON an invocation
/// carries.
fn payload_of(bytes: usize) -> Vec<u8> {
    format!("\"{}\"", "p".repeat(bytes.saturating_sub(2))).into_bytes()
}

/// The handler every quota row would have run, had its payload been carried at all.
const ECHO: &str = "def lambda_handler(event, context):\n    return {'ok': True}\n";

/// RULE: a payload past the quota of the invocation it was submitted for is refused 413 with
/// AWS's payload sentence — the size submitted, the invocation type whose cap it passed and
/// that cap — whatever the invocation type and however far past the quota it is.
///
/// The rows span both quotas the model publishes and the size classes around each: under it,
/// exactly it, one byte over it, and far over it.
#[tokio::test]
async fn a_payload_past_its_quota_is_refused_with_the_size_the_type_and_the_cap() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_function(&router, "quota-sentence", ECHO).await;

    /// The invocation type an invocation naming none is: "RequestResponse (default) – Invoke
    /// the function synchronously" (the model's own `InvocationType` documentation).
    const DEFAULT_TYPE: &str = "RequestResponse";
    // (case, the invocation type the request names, the payload's size, the quota it is held
    // to when the request is refused)
    let cases: &[(&str, Option<&str>, usize, Option<usize>)] = &[
        ("no type named, far under the synchronous quota", None, 32, None),
        (
            "no type named, exactly the synchronous quota",
            None,
            SYNCHRONOUS_QUOTA,
            None,
        ),
        (
            "no type named, one byte over the synchronous quota",
            None,
            SYNCHRONOUS_QUOTA + 1,
            Some(SYNCHRONOUS_QUOTA),
        ),
        (
            "RequestResponse, far over its quota",
            Some("RequestResponse"),
            SYNCHRONOUS_QUOTA + 4_096,
            Some(SYNCHRONOUS_QUOTA),
        ),
        (
            "DryRun, one byte over the synchronous quota",
            Some("DryRun"),
            SYNCHRONOUS_QUOTA + 1,
            Some(SYNCHRONOUS_QUOTA),
        ),
        (
            "Event, exactly its own quota",
            Some("Event"),
            ASYNCHRONOUS_QUOTA,
            None,
        ),
        (
            "Event, one byte over its own quota",
            Some("Event"),
            ASYNCHRONOUS_QUOTA + 1,
            Some(ASYNCHRONOUS_QUOTA),
        ),
        (
            "Event, far over its own quota",
            Some("Event"),
            ASYNCHRONOUS_QUOTA + 9_000,
            Some(ASYNCHRONOUS_QUOTA),
        ),
    ];

    for (case, invocation_type, bytes, refused_at) in cases {
        let headers: Vec<(&str, &str)> = invocation_type
            .map(|named| vec![("x-amz-invocation-type", named)])
            .unwrap_or_default();
        let payload = payload_of(*bytes);
        assert_eq!(
            payload.len(),
            *bytes,
            "case {case:?}: the row's own payload must be {bytes} bytes, got {}",
            payload.len()
        );
        let answered = invoke(&router, "quota-sentence", &payload, &headers).await;
        match refused_at {
            None => assert!(
                answered.status < 400,
                "case {case:?}: a payload within the quota must be carried, got {} {}",
                answered.status,
                answered.text()
            ),
            Some(quota) => {
                assert_eq!(
                    answered.status,
                    TOO_LARGE_STATUS,
                    "case {case:?}: expected the status the model declares, got {} {}",
                    answered.status,
                    answered.text()
                );
                assert_eq!(
                    answered.error_code(),
                    TOO_LARGE_CODE,
                    "case {case:?}: expected the error code AWS answers, got {}",
                    answered.error_code()
                );
                let expected = format!(
                    "{bytes} byte payload is too large for the {} invocation type (limit \
                     {quota} bytes)",
                    invocation_type.unwrap_or(DEFAULT_TYPE)
                );
                assert_eq!(
                    answered.message(),
                    expected,
                    "case {case:?}: expected {expected:?}, got {:?}",
                    answered.message()
                );
                // The sentence states the size the request actually carried, so a refusal
                // that named only its cap would not carry it.
                assert!(
                    answered.message().contains(&bytes.to_string()),
                    "case {case:?}: the sentence must name the size submitted, got {:?}",
                    answered.message()
                );
            }
        }
    }
}

/// The handler the runtime-exit rows run: it takes the language's own exit the way the event
/// asks for, and otherwise reports how many invocations the environment it is running in has
/// served — which is what says whether that environment survived.
const EXITING: &str = "\
import sys

SERVED = {\"count\": 0}


def lambda_handler(event, context):
    SERVED[\"count\"] += 1
    if \"status\" in event:
        sys.exit(event[\"status\"])
    if event.get(\"bare\"):
        sys.exit()
    return {\"served\": SERVED[\"count\"]}
";

/// RULE: a run whose RUNTIME ended instead of answering is reported as the platform's own
/// failure — exactly `errorType` and `errorMessage`, the class of a runtime that exited, and
/// the platform's frame stating how the runtime ended.
///
/// The rows differ along the exit the handler took: a failing status, another status, zero, no
/// status at all, and an argument that is not a status (which the language exits with a
/// failing status for).
#[tokio::test]
async fn a_runtime_that_exited_is_answered_with_the_platforms_own_document() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_function(&router, "runtime-exit", EXITING).await;

    // (case, the event the row invokes with, the sentence the platform states)
    let cases: &[(&str, Value, &str)] = &[
        (
            "the status a failing exit takes",
            json!({ "status": 1 }),
            "Runtime exited with error: exit status 1",
        ),
        (
            "another status the handler asks for",
            json!({ "status": 3 }),
            "Runtime exited with error: exit status 3",
        ),
        (
            "an exit with a status of zero",
            json!({ "status": 0 }),
            "Runtime exited without providing a reason",
        ),
        (
            "an exit with no status at all",
            json!({ "bare": true }),
            "Runtime exited without providing a reason",
        ),
        (
            "an exit whose argument is not a status",
            json!({ "status": "stopping here" }),
            "Runtime exited with error: exit status 1",
        ),
    ];

    for (case, event, sentence) in cases {
        let payload = serde_json::to_vec(event).expect("the event serializes");
        let answered = invoke(&router, "runtime-exit", &payload, &[]).await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: a run that failed is still a 200 carrying its error document, got \
             {} {}",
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
            answered
                .json()
                .get("errorType")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            RUNTIME_EXIT_ERROR,
            "case {case:?}: expected the class of a runtime that exited, got {}",
            answered.text()
        );
        let expected = format!(
            "RequestId: {} Error: {sentence}",
            answered.header(REQUEST_ID_HEADER).unwrap_or_default()
        );
        let actual = answered
            .json()
            .get("errorMessage")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

/// RULE: the execution environment a run whose runtime exited was served in is DISCARDED — so
/// the invocation after it pays an initialization of its own and finds none of what the
/// exiting run left behind — while an ordinary run leaves its environment standing.
#[tokio::test]
async fn a_runtime_that_exited_takes_its_execution_environment_with_it() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_function(&router, "runtime-exit-environment", EXITING).await;

    let tail = [("x-amz-log-type", "Tail")];
    let serving = serde_json::to_vec(&json!({})).expect("the event serializes");

    // The environment is built for the first invocation and then stands: the second is served
    // in it, which is what the run itself reports and what its report line says.
    let cold = invoke(&router, "runtime-exit-environment", &serving, &tail).await;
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
    let warm = invoke(&router, "runtime-exit-environment", &serving, &tail).await;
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

    // The run whose runtime exited takes that environment with it.
    let exited = invoke(
        &router,
        "runtime-exit-environment",
        &serde_json::to_vec(&json!({ "status": 1 })).expect("the event serializes"),
        &tail,
    )
    .await;
    assert_eq!(
        exited
            .json()
            .get("errorType")
            .and_then(Value::as_str)
            .unwrap_or_default(),
        RUNTIME_EXIT_ERROR,
        "case the exiting invocation: expected the class of a runtime that exited, got {}",
        exited.text()
    );

    // So the next invocation is served in an environment built for it: it pays an
    // initialization again and finds none of the state the exiting run left.
    let rebuilt = invoke(&router, "runtime-exit-environment", &serving, &tail).await;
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
