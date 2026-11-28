// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the RUNTIME API this emulator serves a running handler at the
//! address `AWS_LAMBDA_RUNTIME_API` names.
//!
//! RULE: a request a running handler makes to that address reaches the runtime API, so a
//! runtime, an extension or a handler that probes one of the paths this emulator answers
//! reads that answer — and the probing invocation itself succeeds, rather than failing
//! inside the sandbox on an address it could not resolve.
//!
//! `GET /2018-06-01/runtime/restore/next` is the RESTORE phase of the execution environment.
//! An environment restored from a snapshot — one of a SnapStart-enabled published version —
//! has one restore turn, taken by its runtime while it was being restored, so a request made
//! from inside a running invocation comes after that turn and is refused `403`. An environment
//! initialized from its deployment package has no restore phase at all, so that path is no
//! route of its interface and answers `404`.
//!
//! The rows differ along what the rule generalises over: how the handler addresses the
//! interface (the address the environment names, and the same address written out), the path
//! and method it probes, whether the function applies SnapStart, and which qualifier the
//! invocation resolved.

use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ACTIVATION_DELAY;
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A SigV4 credential scope naming this service's signing name. Nothing in it is verified:
/// the harness turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// How long past a due instant this suite waits before calling. The transition is owed by
/// the CLOCK, so nothing here sleeps on the emulator's behalf.
const SLACK: Duration = Duration::from_millis(200);

/// The path a SnapStart-aware runtime waits for its restore on.
const RESTORE_NEXT_PATH: &str = "/2018-06-01/runtime/restore/next";

/// The handler every row runs: it probes the path the event names, on the address the event
/// names, and reports the status it read — so what is asserted is what the runtime API
/// answered the guest.
const HANDLER_SOURCE: &str = r#"
import os
import urllib.error
import urllib.request


def lambda_handler(event, context):
    address = event.get("address") or os.environ["AWS_LAMBDA_RUNTIME_API"]
    url = "http://" + address + event["path"]
    sent = urllib.request.Request(url, method=event.get("method", "GET"))
    try:
        with urllib.request.urlopen(sent) as answer:
            return {"status": answer.status}
    except urllib.error.HTTPError as error:
        return {"status": error.code}
"#;

/// One dispatched request's answer.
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
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "expected a JSON body, got {error}: {}",
                String::from_utf8_lossy(&self.body)
            )
        })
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
}

/// One service mounted on its own engine, reached the way the production router reaches it.
fn router_on(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router
}

/// Dispatch one control-plane request.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: &[u8]) -> Answer {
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
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// A .zip deployment package holding the handler above.
fn package() -> Vec<u8> {
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    archive
        .start_file::<_, ()>("lambda_function.py", zip::write::SimpleFileOptions::default())
        .expect("the entry must open");
    archive
        .write_all(HANDLER_SOURCE.as_bytes())
        .expect("the entry must be written");
    archive
        .finish()
        .expect("the archive must finish")
        .into_inner()
}

/// Create the probing function and wait out the provisioning window.
async fn given_function(router: &MultiServiceRouter, name: &str) {
    given_function_with(router, name, &Value::Null).await;
}

/// The same create, with the `SnapStart` setting `snap_start` names — absent for
/// `Value::Null`, which is a function no snapshot is ever taken of.
async fn given_function_with(router: &MultiServiceRouter, name: &str, snap_start: &Value) {
    let mut body = json!({
        "FunctionName": name,
        "Role": ROLE,
        "Runtime": "python3.12",
        "Handler": "lambda_function.lambda_handler",
        "Timeout": 20,
        "MemorySize": 512,
        "Code": {
            "ZipFile": base64::engine::general_purpose::STANDARD.encode(package()),
        },
    });
    if !snap_start.is_null() {
        body["SnapStart"] = snap_start.clone();
    }
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&body).expect("the request body must serialize"),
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

/// `PublishVersion` on `function`, answering the version it published, and wait out the
/// provisioning window of that version.
async fn given_published_version(router: &MultiServiceRouter, function: &str) -> String {
    let published = call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/versions"),
        b"{}",
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "PublishVersion on {function:?} must succeed, got {} {}",
        published.status,
        published.text()
    );
    let version = published
        .json()
        .get("Version")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            panic!(
                "the publish must answer a Version, got {}",
                published.text()
            )
        });
    tokio::time::sleep(ACTIVATION_DELAY + SLACK).await;
    version
}

/// RULE: the restore endpoint of an environment with no restore phase answers `404` — the path
/// is no route of its interface — and the probing invocation itself succeeds.
#[tokio::test]
async fn a_handler_probing_the_restore_endpoint_reads_its_answer() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    given_function(&router, "runtime-api-probe").await;

    // (case, the address the handler probes, the status it must read)
    let rows: &[(&str, Value, u16)] = &[
        (
            "the address the environment names",
            json!({ "path": RESTORE_NEXT_PATH }),
            404,
        ),
        (
            "the same address written out",
            json!({ "path": RESTORE_NEXT_PATH, "address": "127.0.0.1:9001" }),
            404,
        ),
        (
            "the same path carrying a query",
            json!({ "path": format!("{RESTORE_NEXT_PATH}?probe=1") }),
            404,
        ),
        // Every other path of the interface is one it does not route: the invocation half of
        // it is served by nothing here, so nothing is answered for it.
        (
            "another path of the interface",
            json!({ "path": "/2018-06-01/runtime/invocation/next" }),
            404,
        ),
        (
            "another method on the restore endpoint",
            json!({ "path": RESTORE_NEXT_PATH, "method": "POST" }),
            404,
        ),
    ];
    for (case, event, status) in rows {
        let answered = call(
            &router,
            "POST",
            &format!("{FUNCTIONS_URI}/runtime-api-probe/invocations"),
            &serde_json::to_vec(event).expect("the event must serialize"),
        )
        .await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected the probing invocation to succeed, got {} {}",
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.header("x-amz-function-error"),
            None,
            "case {case:?}: the probe itself must not fail, got {}",
            answered.text()
        );
        assert_eq!(
            answered.json(),
            json!({ "status": status }),
            "case {case:?}: expected the interface's own answer, got {}",
            answered.text()
        );
    }
}

/// RULE: the restore phase belongs to the EXECUTION ENVIRONMENT. An environment of a
/// SnapStart-enabled PUBLISHED version is restored from a snapshot, and its one restore turn is
/// taken by its runtime while it is being restored — before any handler runs in it — so a
/// handler probing the endpoint is refused `403`. Every other environment has no restore phase,
/// so the path is no route of its interface: the unpublished version of that same function and
/// a function that applies no SnapStart at all both answer `404`.
///
/// The rows span what the rule generalises over: whether the function applies SnapStart, which
/// qualifier the invocation resolved, and the method the path is probed with.
#[tokio::test]
async fn the_restore_endpoint_of_a_restored_environment_refuses_a_turn_already_taken() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    given_function_with(
        &router,
        "snap-start-probe",
        &json!({ "ApplyOn": "PublishedVersions" }),
    )
    .await;
    let version = given_published_version(&router, "snap-start-probe").await;
    given_function(&router, "no-snap-start-probe").await;

    // (case, the function, the qualifier the invocation names, the probe, the status read)
    let rows: &[(&str, &str, Option<&str>, Value, u16)] = &[
        (
            "a SnapStart version, restored from a snapshot",
            "snap-start-probe",
            Some(&version),
            json!({ "path": RESTORE_NEXT_PATH }),
            403,
        ),
        (
            "the same version, addressed with a query",
            "snap-start-probe",
            Some(&version),
            json!({ "path": format!("{RESTORE_NEXT_PATH}?probe=1") }),
            403,
        ),
        (
            // The snapshot is taken when a version is published, so the unpublished version
            // of the very same function is initialized rather than restored.
            "the unpublished version of a SnapStart function",
            "snap-start-probe",
            None,
            json!({ "path": RESTORE_NEXT_PATH }),
            404,
        ),
        (
            "a published version of a function with no SnapStart",
            "no-snap-start-probe",
            None,
            json!({ "path": RESTORE_NEXT_PATH }),
            404,
        ),
        (
            // Only the GET is a route of the restore phase; any other method on that path is
            // one the interface does not route.
            "another method on a restored environment's restore endpoint",
            "snap-start-probe",
            Some(&version),
            json!({ "path": RESTORE_NEXT_PATH, "method": "POST" }),
            404,
        ),
    ];
    for (case, function, qualifier, event, status) in rows {
        let query = qualifier.map_or_else(String::new, |value| format!("?Qualifier={value}"));
        let answered = call(
            &router,
            "POST",
            &format!("{FUNCTIONS_URI}/{function}/invocations{query}"),
            &serde_json::to_vec(event).expect("the event must serialize"),
        )
        .await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected the probing invocation to succeed, got {} {}",
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.header("x-amz-function-error"),
            None,
            "case {case:?}: the probe itself must not fail, got {}",
            answered.text()
        );
        assert_eq!(
            answered.json(),
            json!({ "status": status }),
            "case {case:?}: expected the interface's own answer, got {}",
            answered.text()
        );
    }
}
