// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for an UNSIGNED request a FUNCTION sends to another function's `AWS_IAM`
//! function URL.
//!
//! RULE: a function URL is an HTTP endpoint a stock client follows, and `AuthType=AWS_IAM`
//! "restrict[s] access to authenticated users only" — so a request that presents NO credential
//! is refused by that endpoint's own front door, `403 {"Message":"Forbidden"}`, whoever sent
//! it. A handler's own HTTP client is such a client: the request it makes carries the
//! credential it presented and nothing else, so an unsigned one reaches the endpoint unsigned
//! and reads the refusal a caller can parse, rather than a decision about a credential the
//! request never carried.
//!
//! The rows differ along what the rule generalises over: the HTTP method and path within the
//! URL the handler asks for, and whether the handler presents a credential at all — the signed
//! control is the same client, signing with the session the environment handed it, which the
//! function's own policy admits.
//!
//! Every row drives the request on a router that VERIFIES signatures, as the emulator does when
//! it is started with request authentication on, against functions whose deployment packages
//! RUN.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ACTIVATION_DELAY;
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::invoke_request_id::{is_host_bound, one_invocation_stream_at_a_time};
use crate::node_invoke_run::package;

/// The control-plane endpoint of this service, which every call below addresses.
const SERVICE_HOST: &str = "lambda.us-east-1.amazonaws.com";

/// The Region every call is signed for, which is the one this service's endpoint names.
const REGION: &str = "us-east-1";

/// The signing name the emulator verifies a request to this service under.
const SIGNING_NAME: &str = "lambda";

/// Where `CreateFunction` and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Runtime` both functions are configured with.
const RUNTIME: &str = "python3.12";

/// The `Timeout` both functions carry, in seconds.
const FUNCTION_TIMEOUT_SECONDS: i32 = 25;

/// How long past a due instant this suite waits before calling. The transition is owed by the
/// CLOCK, so nothing here sleeps on the emulator's behalf.
const SLACK: Duration = Duration::from_millis(150);

/// How many times a row re-drives its invocation while the answer reports one of this test
/// binary's own host bounds rather than a run.
const HOST_BOUND_ATTEMPTS: usize = 4;

/// The document Lambda's own front door answers a caller it did not AUTHENTICATE with: it
/// names nothing of the request or of what was wrong with its credential.
fn forbidden_document() -> Value {
    json!({ "Message": "Forbidden" })
}

/// The handler the function BEHIND the URL runs: it answers a described response, so a request
/// the endpoint served is told apart from one it refused.
const BACKEND_SOURCE: &str = r#"
import json


def handler(event, context):
    return {
        "statusCode": 200,
        "headers": {"content-type": "application/json"},
        "body": json.dumps({"served": event["rawPath"]}),
    }
"#;

/// The handler the CALLING function runs: it sends the request the event describes with the
/// runtime's own HTTP client and reports the status and the body it read back, whatever the
/// endpoint answered. A row that asks for it SIGNS the request first, the way code reaching a
/// data plane without an SDK client does: through the SDK's own signer, over the credential
/// the execution environment holds.
const CALLER_SOURCE: &str = r#"
import os
import urllib.error
import urllib.request

import botocore.session
from botocore.auth import SigV4Auth
from botocore.awsrequest import AWSRequest


def _headers(event):
    if not event.get("sign"):
        return {}
    request = AWSRequest(method=event.get("method", "GET"), url=event["url"])
    credentials = botocore.session.Session().get_credentials()
    SigV4Auth(credentials, "lambda", os.environ["AWS_REGION"]).add_auth(request)
    return dict(request.headers)


def handler(event, context):
    sent = urllib.request.Request(
        event["url"],
        method=event.get("method", "GET"),
        data=None,
        headers=_headers(event),
    )
    try:
        with urllib.request.urlopen(sent) as answer:
            return {"status": answer.status, "body": answer.read().decode("utf-8")}
    except urllib.error.HTTPError as refused:
        return {"status": refused.code, "body": refused.read().decode("utf-8")}
    except Exception as failure:
        return {"status": 0, "body": "%s: %s" % (type(failure).__name__, failure)}
"#;

/// One service mounted on its own engine, on a router that VERIFIES every request signature —
/// which is what an `AWS_IAM` function URL's whole contract rests on.
fn authenticating_router(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(true);
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router
}

/// The keys this emulator process publishes, which a caller signs with and the emulator
/// verifies against.
fn published_keys() -> (String, String) {
    let keys = ::emulator_server::request_authentication::SigV4Authenticator::for_this_process();
    (keys.access_key_id.clone(), keys.secret_access_key.clone())
}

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
}

/// One CONTROL-plane call, SigV4-signed with the published keys by the workspace's own signer —
/// the same recipe the emulator's verifier re-signs with.
async fn control(router: &MultiServiceRouter, method: &str, uri: &str, body: &Value) -> Answer {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(body).expect("the test request body must serialize")
    };
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("https://{SERVICE_HOST}{uri}"))
        .header("content-type", "application/json")
        .body(payload)
        .expect("the test request must build");
    let (key_id, secret) = published_keys();
    ::service_common::in_process_sigv4::sign_in_process_request_as(
        &mut request,
        SIGNING_NAME,
        REGION,
        &key_id,
        &secret,
    )
    .await
    .expect("the test request must sign");
    let (parts, body) = request.into_parts();
    let response = router
        .dispatch(http::Request::from_parts(parts, bytes::Bytes::from(body)))
        .await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// Create a function whose package RUNS `source`, and wait out the provisioning window.
async fn given_function(router: &MultiServiceRouter, name: &str, source: &str) {
    let archive = package(&[("index.py", source)]);
    let created = control(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": "index.handler",
            "Timeout": FUNCTION_TIMEOUT_SECONDS,
            "MemorySize": 256,
            "Code": { "ZipFile": base64::engine::general_purpose::STANDARD.encode(archive) },
        }),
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

/// `CreateFunctionUrlConfig(AuthType=auth_type)` on `function`, granting [`INVOKE_ACTIONS`] to
/// `principal` where a row asks for grants, and answering the `FunctionUrl` it published.
async fn given_url(
    router: &MultiServiceRouter,
    function: &str,
    auth_type: &str,
    granted_to: Option<&str>,
) -> String {
    let created = control(
        router,
        "POST",
        &format!("/2021-10-31/functions/{function}/url"),
        &json!({ "AuthType": auth_type }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "CreateFunctionUrlConfig on {function:?} must succeed, got {} {}",
        created.status,
        created.text()
    );
    let url = created
        .json()
        .get("FunctionUrl")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            panic!(
                "the create must answer a FunctionUrl, got {}",
                created.text()
            )
        });
    let Some(principal) = granted_to else {
        return url;
    };
    for statement in [
        json!({
            "StatementId": "invoke-function-url",
            "Action": "lambda:InvokeFunctionUrl",
            "Principal": principal,
            "FunctionUrlAuthType": auth_type,
        }),
        json!({
            "StatementId": "invoke-via-function-url",
            "Action": "lambda:InvokeFunction",
            "Principal": principal,
        }),
    ] {
        let granted = control(
            router,
            "POST",
            &format!("{FUNCTIONS_URI}/{function}/policy"),
            &statement,
        )
        .await;
        assert_eq!(
            granted.status,
            201,
            "AddPermission on {function:?} must succeed, got {} {}",
            granted.status,
            granted.text()
        );
    }
    url
}

/// What the calling handler reported for `event`, or `None` when the run was ended by a bound
/// this whole test binary shares rather than by anything the case asked for.
async fn reported(router: &MultiServiceRouter, caller: &str, event: &Value) -> Option<Value> {
    let uri = format!("{FUNCTIONS_URI}/{caller}/invocations");
    let mut answer = control(router, "POST", &uri, event).await;
    for _ in 1..HOST_BOUND_ATTEMPTS {
        if !is_host_bound(answer.status, &answer.text()) {
            break;
        }
        answer = control(router, "POST", &uri, event).await;
    }
    if is_host_bound(answer.status, &answer.text()) {
        return None;
    }
    assert_eq!(
        answer.status,
        200,
        "the calling invocation must be served, got {} {}",
        answer.status,
        answer.text()
    );
    assert_eq!(
        answer.header("x-amz-function-error"),
        None,
        "the calling handler must return rather than raise, got {}",
        answer.text()
    );
    Some(answer.json())
}

/// RULE: an unsigned request a function sends to an `AWS_IAM` function URL is refused
/// `403 {"Message":"Forbidden"}` — a document the caller can parse — whichever method and path
/// within the URL it asked for and whatever the function's own policy grants, because nothing
/// authenticated the caller.
#[tokio::test]
async fn an_unsigned_request_from_a_function_reads_the_front_doors_forbidden() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = authenticating_router(&engine);
    given_function(&router, "url-backend", BACKEND_SOURCE).await;
    given_function(&router, "url-ungranted", BACKEND_SOURCE).await;
    given_function(&router, "url-caller", CALLER_SOURCE).await;
    // One endpoint whose policy admits this account's own callers, and one that grants
    // nothing: an unsigned request is refused at both, which is what makes the refusal the
    // AUTHENTICATION's rather than the policy's.
    let granted = given_url(
        &router,
        "url-backend",
        "AWS_IAM",
        Some(::engine::emulator_account_id()),
    )
    .await;
    let ungranted = given_url(&router, "url-ungranted", "AWS_IAM", None).await;

    // (case, the endpoint, the method the handler asks for, the path within the URL)
    let rows: &[(&str, &str, &str, &str)] = &[
        ("the URL's own root", &granted, "GET", "/"),
        ("a nested path", &granted, "GET", "/reports/today"),
        ("a path carrying a query", &granted, "GET", "/reports?page=2"),
        ("another method", &granted, "POST", "/"),
        (
            "an endpoint whose policy grants nothing",
            &ungranted,
            "GET",
            "/",
        ),
    ];
    for (case, url, method, path) in rows {
        let Some(answered) = reported(
            &router,
            "url-caller",
            &json!({
                "url": format!("{}{path}", url.trim_end_matches('/')),
                "method": method,
            }),
        )
        .await
        else {
            continue;
        };
        let body = answered
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        assert_eq!(
            (answered.get("status").cloned(), parsed.clone()),
            (Some(json!(403)), forbidden_document()),
            "case {case:?}: expected the front door's parseable refusal, got {answered}"
        );
    }
}

/// RULE: the refusal above is about the CREDENTIAL and not about the sender — a handler that
/// SIGNS its request through the SDK's own signer is judged on that credential, so the same
/// handler reaching the same `AWS_IAM` endpoint is served by the function the URL is attached
/// to.
#[tokio::test]
async fn a_signed_request_from_a_function_is_served_by_the_function() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = authenticating_router(&engine);
    given_function(&router, "signed-backend", BACKEND_SOURCE).await;
    given_function(&router, "signed-caller", CALLER_SOURCE).await;
    // The endpoint admits every AUTHENTICATED caller of this account, which is what makes the
    // row about the signature rather than about which principal signed.
    let url = given_url(&router, "signed-backend", "AWS_IAM", Some("*")).await;

    for (case, method, path) in [
        ("the URL's own root", "GET", "/"),
        ("a nested path", "GET", "/reports/today"),
        ("another method", "POST", "/"),
    ] {
        let Some(answered) = reported(
            &router,
            "signed-caller",
            &json!({
                "url": format!("{}{path}", url.trim_end_matches('/')),
                "method": method,
                "sign": true,
            }),
        )
        .await
        else {
            continue;
        };
        let body = answered
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        assert_eq!(
            (answered.get("status").cloned(), parsed),
            (Some(json!(200)), json!({ "served": path })),
            "case {case:?}: expected the function's own answer, got {answered}"
        );
    }
}

/// RULE: the refusal above is the `AuthType`'s and not a blanket one — `NONE` "bypass[es] IAM
/// authentication to create a public endpoint", so the SAME unsigned request from the same
/// handler is served by the function behind a public URL.
#[tokio::test]
async fn the_same_unsigned_request_is_served_by_a_public_function_url() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = authenticating_router(&engine);
    given_function(&router, "public-backend", BACKEND_SOURCE).await;
    given_function(&router, "public-caller", CALLER_SOURCE).await;
    // A public endpoint is reached unauthenticated, so the function's own policy is what says
    // the public may invoke it: the wildcard principal, scoped to this auth type.
    let url = given_url(&router, "public-backend", "NONE", Some("*")).await;

    for (case, path) in [
        ("the URL's own root", "/"),
        ("a nested path", "/reports/today"),
    ] {
        let Some(answered) = reported(
            &router,
            "public-caller",
            &json!({
                "url": format!("{}{path}", url.trim_end_matches('/')),
                "method": "GET",
            }),
        )
        .await
        else {
            continue;
        };
        let body = answered
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        assert_eq!(
            (answered.get("status").cloned(), parsed),
            (Some(json!(200)), json!({ "served": path })),
            "case {case:?}: expected the function's own answer, got {answered}"
        );
    }
}
