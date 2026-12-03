// SPDX-License-Identifier: CC0-1.0

//! WHAT A CLIENT IS TOLD when the copy of a library a function ships is not the copy serving
//! it, over the wire through `Invoke` with `LogType=Tail`.
//!
//! The runtime falls back to its own copy of a module a mount ships under a path its own
//! library also holds, where that copy cannot be imported in this interpreter
//! (`crate::python_shipped_library_copy` pins which copy ends up imported). A fallback nothing
//! reports is a function whose behaviour cannot be explained by anybody reading it, so the
//! runtime writes it where the function's own output goes.
//!
//! RULE: a run whose shipped copy of such a module was not the copy serving it says so in its
//! own log — naming the module and why its own copy was not imported — and answers the
//! handler's result all the same.
//!
//! The suite RUNS a handler, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;

use base64::Engine as _;
use serde_json::json;
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{await_function_active, call};
use crate::invoke_request_id::one_invocation_stream_at_a_time;
use crate::node_invoke_run::package;

/// A SigV4-shaped credential whose scope names this service: request authentication is off in
/// these tests, so the signature itself is never checked.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTEST/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=0000";

/// The execution role the function of this suite runs as.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/shipped-copy-report";

/// Where a function is created, and where one is invoked.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The header `Invoke$LogType` is bound to, and the value that asks for the tail.
const LOG_TYPE_HEADER: &str = "x-amz-log-type";
/// See [`LOG_TYPE_HEADER`].
const TAIL: &str = "Tail";

/// The header `Invoke$LogResult` is bound to — "the last 4 KB of the execution log".
const LOG_RESULT_HEADER: &str = "x-amz-log-result";

/// The handler the suite runs: it reports the file its SDK was imported from, so the answer
/// says which copy served it beside the log that says why.
const HANDLER_SOURCE: &str = "import boto3\n\
     \n\
     def handler(event, context):\n    \
         return {'file': boto3.__file__, 'client': bool(boto3.client('sqs'))}\n";

/// The copy of the SDK's upper half the package ships, whose own import raises in this
/// runtime the way a published distribution's does when a module it needs is not there.
const RAISING_BOTO3: &str = "import boto3.native_support\n\nMARKER = 'the package'\n";

/// The function this suite creates.
const FUNCTION: &str = "shipped-copy-reported";

/// Dispatch one `Invoke`, asking for the log tail.
async fn invoke_with_tail(router: &MultiServiceRouter) -> (u16, String, String) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "http://lambda.us-east-1.amazonaws.com{FUNCTIONS_URI}/{FUNCTION}/invocations"
        ))
        .header("host", "lambda.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .header(LOG_TYPE_HEADER, TAIL)
        .body(bytes::Bytes::from_static(b"{}"))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    let tail = parts
        .headers
        .get(LOG_RESULT_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|encoded| {
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .ok()
        })
        .map(|bytes| String::from_utf8_lossy(&bytes).to_string())
        .unwrap_or_default();
    (
        parts.status.as_u16(),
        String::from_utf8_lossy(&body).to_string(),
        tail,
    )
}

#[tokio::test]
async fn a_run_served_by_the_runtimes_own_copy_reports_why_in_its_log() {
    let _stream = one_invocation_stream_at_a_time().await;
    let case = "a package whose own copy of the SDK could not be imported";
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));

    let created = call(
        &router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": "python3.13",
            "Handler": "index.handler",
            "Timeout": 30,
            "MemorySize": 512,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(&[
                    ("index.py", HANDLER_SOURCE),
                    ("boto3/__init__.py", RAISING_BOTO3),
                ])),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected CreateFunction to answer 201, got {} {}",
        created.status,
        created.text()
    );
    await_function_active(&router, case, FUNCTION).await;

    let (status, body, tail) = invoke_with_tail(&router).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Invoke, got {status} {body}"
    );
    // The run was served: the SDK the handler ended up with built a client.
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap_or(serde_json::Value::Null)
            ["client"],
        json!(true),
        "case {case:?}: expected the handler to be served an SDK that works, got {body}"
    );
    // And the log says what happened, naming the module and the reason.
    for expected in [
        "[WARNING]",
        "boto3",
        "is not serving it",
        "it raised in this runtime",
        // The class the interpreter raises for a module that is not there, which is what the
        // package's own copy asked for.
        "ModuleNotFoundError",
        "this runtime's own copy is serving it instead",
    ] {
        assert!(
            tail.contains(expected),
            "case {case:?}: expected the log to carry {expected:?}, got {tail:?}"
        );
    }
}
