// SPDX-License-Identifier: CC0-1.0

//! What a SESSION READ answers when the request carries no `sessionId`.
//!
//! THE RULE: the session a read reports is named by a `@required` `@httpQuery` member, so a
//! request that does not carry it is a request whose member is absent — the modelled 400
//! `ValidationException` naming that member — and not a request bound to no service. The
//! method and the URI are what name the operation; the query member names the resource
//! inside it. A member the request DOES carry is judged against its own constraints
//! instead.
//!
//! The rows span both reads the model binds this way (`GetBrowserSession` on
//! `/browsers/{browserIdentifier}/sessions/get` and `GetCodeInterpreterSession` on
//! `/code-interpreters/{codeInterpreterIdentifier}/sessions/get`), the forms a request can
//! leave the member in (absent altogether, absent beside another query parameter, and
//! present but empty) and — as the control — the same URI with a session named, which still
//! reads the session back.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves
//! with, so what is asserted is the status, the error code and the body a client sees.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;

/// The browser tool the service itself provides, held by every account.
const SYSTEM_BROWSER: &str = "aws.browser.v1";

/// The code interpreter the service itself provides, held on the same terms.
const SYSTEM_INTERPRETER: &str = "aws.codeinterpreter.v1";

/// The modelled error code a request with an absent required member earns.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The sentence the framework's own walk refuses an absent required member with: fixed
/// text, with the member path substituted into it.
const ABSENT_SESSION_ID: &str = "1 validation error detected: Value at 'sessionId' failed to \
                                 satisfy constraint: Member must not be null";

/// The sentence the walk refuses a `sessionId` that is present but outside its modelled
/// pattern with (`^[0-9a-zA-Z]{1,40}$`, source: smithy_query query="operation"
/// operation="GetBrowserSession"): a member that IS carried breaks a different constraint.
const SESSION_ID_PATTERN: &str = "1 validation error detected: Value at 'sessionId' failed to \
                                  satisfy constraint: Member must satisfy regular expression \
                                  pattern: [0-9a-zA-Z]{1,40}";

/// One HTTP exchange.
struct Call {
    status: u16,
    headers: http::HeaderMap,
    body: bytes::Bytes,
}

impl Call {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// The wire error code: the `x-amzn-errortype` header restJson1 sets, or the body's
    /// `__type`.
    fn error_code(&self) -> String {
        if let Some(value) = self.headers.get("x-amzn-errortype") {
            return value.to_str().unwrap_or_default().to_string();
        }
        self.json()
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// The emulator, with request authentication off so a test signs nothing.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(agentcore::EmulatedService::new(engine));
    router
}

async fn send(router: &MultiServiceRouter, method: &str, path: &str, body: Option<Value>) -> Call {
    let payload = body.map_or_else(bytes::Bytes::new, |value| {
        bytes::Bytes::from(value.to_string())
    });
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://bedrock-agentcore.us-east-1.amazonaws.com{path}"
        ))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/bedrock-agentcore/aws4_request, \
             SignedHeaders=host, Signature=0",
        )
        .header("content-type", "application/json")
        .body(payload)
        .expect("build the request");
    let (parts, body) = router.dispatch(request).await.into_parts();
    Call {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// A read that names no session is refused as the absent member it is, on both planes and
/// whichever form the request left the member in.
#[tokio::test]
async fn a_session_read_that_names_no_session_is_refused_as_the_absent_member_it_is() {
    let router = emulator();

    // (case, the URI read, the sentence the refusal carries)
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "browser-session-read-with-no-query-at-all",
            format!("/browsers/{SYSTEM_BROWSER}/sessions/get"),
            ABSENT_SESSION_ID,
        ),
        (
            "browser-session-read-with-another-query-parameter-only",
            format!("/browsers/{SYSTEM_BROWSER}/sessions/get?maxResults=1"),
            ABSENT_SESSION_ID,
        ),
        (
            "browser-session-read-with-an-empty-session-id",
            format!("/browsers/{SYSTEM_BROWSER}/sessions/get?sessionId="),
            SESSION_ID_PATTERN,
        ),
        (
            "code-interpreter-session-read-with-no-query-at-all",
            format!("/code-interpreters/{SYSTEM_INTERPRETER}/sessions/get"),
            ABSENT_SESSION_ID,
        ),
        (
            "code-interpreter-session-read-with-an-empty-session-id",
            format!("/code-interpreters/{SYSTEM_INTERPRETER}/sessions/get?sessionId="),
            SESSION_ID_PATTERN,
        ),
    ];

    for (case, path, expected_message) in rows {
        let refused = send(&router, "GET", &path, None).await;
        let body = refused.json();
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {body:?}",
            refused.status
        );
        assert_eq!(
            refused.error_code(),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {:?} with {body:?}",
            refused.error_code()
        );
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(expected_message),
            "case {case:?}: expected the sentence naming the member at fault, got {body:?}"
        );
    }
}

/// The control: the same URIs with a session named still reach the read — the member names
/// the resource, so a session this emulator does not hold is the modelled 404 and one it
/// does holds is reported back.
#[tokio::test]
async fn the_same_read_with_a_session_named_still_reports_the_session() {
    let router = emulator();

    // A session that was never started: the read is reached and answers the modelled
    // not-found, which is what tells the refusal above apart from a routing failure.
    let missing = send(
        &router,
        "GET",
        &format!("/browsers/{SYSTEM_BROWSER}/sessions/get?sessionId=0123456789abcdef"),
        None,
    )
    .await;
    assert_eq!(
        missing.status,
        404,
        "expected the modelled 404 for a session nothing started, got {} with {:?}",
        missing.status,
        missing.json()
    );

    // And a session that WAS started reads back.
    let started = send(
        &router,
        "PUT",
        &format!("/browsers/{SYSTEM_BROWSER}/sessions/start"),
        Some(json!({"sessionTimeoutSeconds": 60})),
    )
    .await;
    assert_eq!(
        started.status,
        200,
        "the fixture session must start, got {} with {:?}",
        started.status,
        started.json()
    );
    let session_id = started
        .json()
        .get("sessionId")
        .and_then(Value::as_str)
        .expect("a started session carries a sessionId")
        .to_string();
    let read = send(
        &router,
        "GET",
        &format!("/browsers/{SYSTEM_BROWSER}/sessions/get?sessionId={session_id}"),
        None,
    )
    .await;
    assert_eq!(
        read.status,
        200,
        "expected the started session to read back, got {} with {:?}",
        read.status,
        read.json()
    );
    assert_eq!(
        read.json().get("sessionId").and_then(Value::as_str),
        Some(session_id.as_str()),
        "expected the session the request named, got {:?}",
        read.json()
    );
}
