// SPDX-License-Identifier: CC0-1.0

//! WHERE the standard library modules this runtime supplies ITSELF are mounted, over the wire
//! through `Invoke`.
//!
//! Those modules are the ENVIRONMENT's library — the same texts whichever function is served in
//! it — but the DIRECTORY they are mounted at is the function's own: "a managed runtime keeps
//! the standard library it ships under the library directory of its own language installation,
//! named for the runtime the function is configured with", which the invocation's environment
//! states as `AWS_EXECUTION_ENV` = `AWS_Lambda_<runtime>`. So the mount is stated by the
//! function's own initialization even though the texts belong to the environment.
//!
//! RULE: a module of that library is importable by any handler, is the module this runtime
//! supplies rather than the interpreter's own, and reports its file under the library directory
//! named for the function's own `Runtime`.
//!
//! The rows differ along the one thing the directory is derived from: the release the
//! function's `Runtime` names.
//!
//! The suite RUNS handlers, so it takes this target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::invoke_request_id::one_invocation_stream_at_a_time;
use crate::node_invoke_run::package;

/// A SigV4-shaped credential whose scope names this service: request authentication is off in
/// these tests, so the signature itself is never checked.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTEST/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=0000";

/// The execution role every function of this suite runs as.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/runtime-library";

/// Where a function is created, and where one is invoked.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// How long a row gives the function's provisioning to settle — generous, so a loaded host
/// delays the row instead of failing it.
const BUDGET: Duration = Duration::from_secs(60);

/// How long between two looks while waiting for that.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The handler every row runs: it imports a module this runtime supplies in place of the
/// frozen one and reports where that module came from.
const IMPORTS_A_SUPPLIED_MODULE: &str = "import socket\n\
     \n\
     def lambda_handler(event, context):\n    \
         return {\n        \
             'file': socket.__file__,\n        \
             'has_socket': hasattr(socket, 'socket'),\n        \
         }\n";

/// One row: the `Runtime` the function is created with, and the library directory a module of
/// the runtime's own standard library must therefore report.
struct Row {
    case: &'static str,
    name: &'static str,
    runtime: &'static str,
    directory: &'static str,
}

/// The catalog. The directory is the one the runtime derives from `AWS_EXECUTION_ENV`
/// (`AWS_Lambda_<runtime>`), which is what a managed runtime mounts the standard library it
/// ships at.
const ROWS: &[Row] = &[
    Row {
        case: "python3.12",
        name: "runtime-library-312",
        runtime: "python3.12",
        directory: "/var/lang/lib/python3.12/",
    },
    Row {
        case: "python3.13",
        name: "runtime-library-313",
        runtime: "python3.13",
        directory: "/var/lang/lib/python3.13/",
    },
];

/// Dispatch one request the way the production router reaches this service.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: &[u8]) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("http://lambda.us-east-1.amazonaws.com{uri}"))
        .header("host", "lambda.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(body.to_vec()))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    (
        parts.status.as_u16(),
        String::from_utf8_lossy(&body).to_string(),
    )
}

/// Create the function `row` describes and wait until it reports `Active`.
async fn given_function(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let (status, body) = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&json!({
            "FunctionName": row.name,
            "Role": ROLE,
            "Runtime": row.runtime,
            "Handler": "lambda_function.lambda_handler",
            "Timeout": 30,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(&[("lambda_function.py", IMPORTS_A_SUPPLIED_MODULE)])),
            },
        }))
        .expect("the create body serializes"),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected CreateFunction to answer 201, got {status} {body}"
    );
    let give_up = Instant::now() + BUDGET;
    loop {
        let (_, read) = call(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{}/configuration", row.name),
            &[],
        )
        .await;
        if read.contains("\"Active\"") {
            return;
        }
        assert!(
            Instant::now() < give_up,
            "case {case:?}: the function never became Active: {read}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

#[tokio::test]
async fn the_runtimes_own_standard_library_is_mounted_under_the_functions_release() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));

    for row in ROWS {
        let case = row.case;
        given_function(&router, row).await;
        let (status, body) = call(
            &router,
            "POST",
            &format!("{FUNCTIONS_URI}/{}/invocations", row.name),
            b"{}",
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected Invoke to answer 200, got {status} {body}"
        );
        let answered: Value = serde_json::from_str(&body)
            .unwrap_or_else(|error| panic!("case {case:?}: {error} in {body}"));
        let file = answered["file"].as_str().unwrap_or_default();
        assert!(
            file.starts_with(row.directory),
            "case {case:?}: expected the module this runtime supplies to be mounted under {:?}, \
             got {answered}",
            row.directory
        );
        assert_eq!(
            answered["has_socket"],
            json!(true),
            "case {case:?}: expected the module this runtime supplies, got {answered}"
        );
    }
}
