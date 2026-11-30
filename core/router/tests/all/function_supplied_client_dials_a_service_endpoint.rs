// SPDX-License-Identifier: CC0-1.0

//! The API ENDPOINT this emulator serves inside an execution environment: what answers a
//! connection a function's own client library opens to a service's endpoint host.
//!
//! RULE: a connection opened to that address is answered by this emulator's OWN router — the
//! request read off it reaches the same surface it reaches at the emulator's own front door, as
//! the client addressed it, and what comes back is that service's own answer. That is what lets
//! a deployment package bring its own SDK: such a library has its own HTTP stack and reaches a
//! service by name and socket rather than through the runtime's own client, so the address it
//! dials has to carry a real HTTP conversation.
//!
//! Two crates have to agree for that to hold — Lambda owns the address and serves the
//! connection, and the service the request names answers it — so the suite lives here: it dials
//! the plane the way the running function's socket does ([`DialablePlane::dial`], the pipe the
//! register opens) and speaks HTTP/1.1 on the stream, over the WHOLE assembled emulator. What
//! the Lambda crate's own `function_supplied_client_dials_a_service_endpoint` adds is the other
//! half: that a handler's socket, its name resolution and its TLS reach this same plane.
//!
//! The rows differ along what the rule generalises over: which serialization the request asks
//! to be answered in, and which layer answers it (a handler's own answer and the routing
//! failure for an `Action` the model does not declare).

use std::sync::Arc;

use serde_json::Value;
use service_com_amazonaws_lambda_awsgirapiservice::state::execution::guest_service_endpoint::ApiEndpoint;
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// The endpoint host the request names, and the API version it carries.
const ENDPOINT_HOST: &str = "sts.us-east-1.amazonaws.com";
const API_VERSION: &str = "2011-06-15";

/// The media type a request asks to be answered JSON in.
const JSON: &str = "application/json";

/// The emulator as it is ASSEMBLED, on one engine, with request authentication off as in every
/// other suite of this crate: what is under test is which surface the connection reaches.
fn assembled() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// Open ONE connection to the emulator's API endpoint, write `request` on it and read the
/// whole answer back off it.
///
/// The connection is the pipe the register opens for an in-process client, which is exactly
/// what a running function's socket is handed, and the answer is read to the end of the
/// stream: the request asks the connection to be closed, so nothing here waits for a span.
async fn spoken(router: &MultiServiceRouter, request: &str) -> String {
    let endpoint = ApiEndpoint::new(EmbeddedEmulator::from_router(router.clone()));
    let mut connection = endpoint
        .dialed()
        .await
        .expect("a connection to this emulator's own API endpoint");
    connection
        .write_all(request.as_bytes())
        .await
        .expect("the request is written");
    connection.flush().await.expect("the request is flushed");
    let mut read = Vec::new();
    connection
        .read_to_end(&mut read)
        .await
        .expect("the answer is read");
    String::from_utf8_lossy(&read).to_string()
}

/// The awsQuery request a client of this service writes for `action`, asking to be answered in
/// `accept`.
fn request(action: &str, accept: &str) -> String {
    let body = format!("Action={action}&Version={API_VERSION}");
    format!(
        "POST / HTTP/1.1\r\n\
         Host: {ENDPOINT_HOST}\r\n\
         Content-Type: application/x-www-form-urlencoded; charset=utf-8\r\n\
         Accept: {accept}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n\
         {body}",
        body.len()
    )
}

/// The status line and the body of one answer read off the connection.
fn head_and_body(case: &str, answer: &str) -> (String, String) {
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("case {case:?}: expected an HTTP answer, got {answer:?}"));
    let status_line = head.lines().next().unwrap_or_default().to_string();
    (status_line, body.to_string())
}

/// RULE: a request written to the API endpoint's connection is answered by this emulator's own
/// router, in the serialization it asked for.
#[tokio::test]
async fn a_connection_to_the_api_endpoint_is_answered_by_this_emulators_router() {
    let router = assembled();

    // (case, the action, what the request accepts, the status, and how the answer reads)
    let case = "the identity the service answered, asked for as JSON";
    let answer = spoken(&router, &request("GetCallerIdentity", JSON)).await;
    let (status_line, body) = head_and_body(case, &answer);
    assert!(
        status_line.starts_with("HTTP/1.1 200"),
        "case {case:?}: expected the status line of an answered request, got {status_line:?} in \
         {answer:?}"
    );
    let document: Value = ::serde_json::from_str(&body)
        .unwrap_or_else(|error| panic!("case {case:?}: expected JSON ({error}): {body:?}"));
    let result = &document["GetCallerIdentityResponse"]["GetCallerIdentityResult"];
    assert_eq!(
        result["Account"],
        ::serde_json::json!(::engine::EMULATOR_ACCOUNT_ID),
        "case {case:?}: expected the identity the call answered, got {document}"
    );
    assert!(
        result["Arn"]
            .as_str()
            .is_some_and(|arn| arn.starts_with("arn:aws:")),
        "case {case:?}: expected the caller's own ARN, got {document}"
    );

    let case = "the same call asked for as this protocol's own XML";
    let answer = spoken(&router, &request("GetCallerIdentity", "text/xml")).await;
    let (status_line, body) = head_and_body(case, &answer);
    assert!(
        status_line.starts_with("HTTP/1.1 200"),
        "case {case:?}: expected HTTP 200, got {status_line:?} in {answer:?}"
    );
    assert!(
        body.starts_with("<GetCallerIdentityResponse"),
        "case {case:?}: expected this protocol's own XML document, got {body:?}"
    );

    let case = "an Action the model does not declare, which the entry's own renderer answers";
    let answer = spoken(&router, &request("NoSuchOperation", JSON)).await;
    let (status_line, body) = head_and_body(case, &answer);
    assert!(
        status_line.starts_with("HTTP/1.1 400"),
        "case {case:?}: expected HTTP 400, got {status_line:?} in {answer:?}"
    );
    let document: Value = ::serde_json::from_str(&body)
        .unwrap_or_else(|error| panic!("case {case:?}: expected JSON ({error}): {body:?}"));
    assert_eq!(
        document["Error"]["Code"],
        ::serde_json::json!("InvalidAction"),
        "case {case:?}: expected the routing failure this protocol answers, got {document}"
    );
}
