// SPDX-License-Identifier: CC0-1.0

//! WHERE a handler's imports come from, over the wire through `Invoke`.
//!
//! An execution environment carries a LIBRARY of its own — the AWS SDK a managed `python3.x`
//! runtime ships and the standard library modules this runtime supplies itself — which reads no
//! function's configuration and is therefore taken into the environment while it is stood up.
//! What a function's own initialization then states is WHERE each mount is mounted and in which
//! order a name resolves against them, and that order is the one a managed runtime resolves in:
//! the deployment package's own entries precede the runtime's directories on `sys.path`.
//!
//! RULE: a module the RUNTIME supplies is importable by any handler and reports its file under
//! the runtime's own directory, and a module the DEPLOYMENT PACKAGE ships under the same name
//! wins over it and reports its file under the task root.
//!
//! The rows differ along which side of that order the module comes from — the runtime's own
//! library, and a package that ships its own copy of one of its modules.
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
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/library-order";

/// Where a function is created, and where one is invoked.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// How long a row gives the function's provisioning to settle — generous, so a loaded host
/// delays the row instead of failing it.
const BUDGET: Duration = Duration::from_secs(60);

/// How long between two looks while waiting for that.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The directory a managed runtime keeps its own modules under, which is what a module of the
/// runtime's library reports as its file.
const RUNTIME_ROOT: &str = "/var/runtime/";

/// The directory the deployment package is mounted at, which is what a module the package
/// ships reports.
const TASK_ROOT: &str = "/var/task/";

/// The handler of the row that imports the runtime's own SDK: it reports where the module came
/// from and that a client can be built from it.
const IMPORTS_THE_RUNTIME_SDK: &str = "import boto3\n\
     \n\
     def lambda_handler(event, context):\n    \
         return {\n        \
             'file': boto3.__file__,\n        \
             'client': bool(boto3.client('sqs')),\n        \
         }\n";

/// The handler of the row whose package ships its OWN module under a name the runtime's
/// library also carries.
const IMPORTS_ITS_OWN_COPY: &str = "import jmespath\n\
     \n\
     def lambda_handler(event, context):\n    \
         return {'file': jmespath.__file__, 'marker': jmespath.MARKER}\n";

/// The module that package ships under that name.
const ITS_OWN_COPY: &str = "MARKER = \"the package's own\"\n";

/// One row: the case, the function's name, the modules its package ships, where the module the
/// handler imports must come from, and the marker the run must report for it.
struct Row {
    case: &'static str,
    name: &'static str,
    modules: &'static [(&'static str, &'static str)],
    root: &'static str,
    marker: Option<&'static str>,
}

/// The catalog.
const ROWS: &[Row] = &[
    Row {
        case: "a module of the runtime's own library",
        name: "library-order-runtime",
        modules: &[("lambda_function.py", IMPORTS_THE_RUNTIME_SDK)],
        root: RUNTIME_ROOT,
        marker: None,
    },
    Row {
        case: "a module the deployment package ships itself",
        name: "library-order-package",
        modules: &[
            ("lambda_function.py", IMPORTS_ITS_OWN_COPY),
            ("jmespath.py", ITS_OWN_COPY),
        ],
        root: TASK_ROOT,
        marker: Some("the package's own"),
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
            "Runtime": "python3.12",
            "Handler": "lambda_function.lambda_handler",
            "Timeout": 30,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(row.modules)),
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
async fn a_handler_imports_the_runtimes_own_library_and_its_packages_copy_wins() {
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
            file.starts_with(row.root),
            "case {case:?}: expected the imported module to come from {:?}, got {answered}",
            row.root
        );
        match row.marker {
            Some(marker) => assert_eq!(
                answered["marker"].as_str(),
                Some(marker),
                "case {case:?}: expected the package's own module to be the one imported, got \
                 {answered}"
            ),
            None => assert_eq!(
                answered["client"],
                json!(true),
                "case {case:?}: expected a client to be built from the runtime's own SDK, got \
                 {answered}"
            ),
        }
    }
}
