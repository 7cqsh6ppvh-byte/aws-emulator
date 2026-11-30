// SPDX-License-Identifier: CC0-1.0

//! The SERIALIZATION the security token service answers in, over the assembled emulator: the
//! one the request asked for.
//!
//! RULE: `sts` is an `awsQuery` service, so the document it answers is XML — that is what a
//! request which asks for nothing in particular, as every SDK's does, is answered with. A
//! request that ASKS for `application/json` is answered the SAME document serialized as JSON
//! instead, success and failure alike: a success named by its own response element, and a
//! failure by the members of its error envelope. Code that signs this service's requests by
//! hand — without an SDK, and so without an XML parser — reads every answer with a JSON parser,
//! and a body it cannot parse is a parse error where the service stated the caller's identity
//! or refused its credential.
//!
//! The negotiation has to hold wherever the answer was RENDERED, which is why the suite lives
//! here: the handler's own answer and the refusal raised while an operation is served come from
//! the service, the routing failure for an `Action` the model does not declare comes from the
//! entry's own renderer, and the authentication refusal is rendered by the ROUTER before the
//! service is asked anything. A crate-local suite drives the first two; only the assembled
//! emulator drives all four.
//!
//! The rows differ along what the rule generalises over: WHICH layer answered (a handler, the
//! request boundary, the routing failure, the front door's authentication), the status the
//! answer carries, and HOW the request states what it accepts (JSON, JSON with a quality
//! parameter, JSON among other types, nothing at all, anything at all, and XML itself).

use std::sync::Arc;

use bytes::Bytes;
use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is addressed to, and this service's own endpoint host and API
/// version.
const REGION: &str = "us-east-1";
const SIGNING_NAME: &str = "sts";
const API_VERSION: &str = "2011-06-15";

/// The media type a caller asks to be answered in, and the one such an answer announces.
const JSON: &str = "application/json";

/// The media type this protocol's own answer announces.
const XML: &str = "text/xml";

/// The emulator as it is ASSEMBLED, on one engine. `authenticating` is whether request
/// authentication is on — the configuration the emulator serves traffic in — because what the
/// FRONT DOOR answers a request presenting no credential is one of the responses this rule has
/// to hold for.
fn build_router(authenticating: bool) -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(authenticating);
    router
}

/// One awsQuery call of this service, stating what it accepts in `accept` (and nothing at all
/// for `None`) and presenting a credential scope when `credentialed`.
///
/// Answered with the status, the `content-type` the answer announced and the body as it was
/// sent.
async fn call(
    router: &MultiServiceRouter,
    accept: Option<&str>,
    credentialed: bool,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String, String) {
    let mut body = format!("Action={action}&Version={API_VERSION}");
    for (name, value) in members {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(value);
    }
    let mut request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{SIGNING_NAME}.{REGION}.amazonaws.com"))
        .header(
            "content-type",
            "application/x-www-form-urlencoded; charset=utf-8",
        );
    if credentialed {
        request = request.header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/\
                 {SIGNING_NAME}/aws4_request, SignedHeaders=host, Signature=0000"
            ),
        );
    }
    if let Some(accept) = accept {
        request = request.header("accept", accept);
    }
    let response = router
        .dispatch(
            request
                .body(Bytes::from(body))
                .expect("a well-formed awsQuery request"),
        )
        .await;
    let status = response.status().as_u16();
    let media_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
        .unwrap_or_default();
    (
        status,
        media_type,
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One row: which call is made, and what the answer must carry.
struct Row {
    case: &'static str,
    /// Whether request authentication is on for this row, which is what decides whether the
    /// FRONT DOOR answers it.
    authenticating: bool,
    /// Whether the request presents a credential scope at all.
    credentialed: bool,
    action: &'static str,
    members: &'static [(&'static str, &'static str)],
    status: u16,
    /// The member path the JSON answer must carry a value at, and that value when the row
    /// states one.
    path: &'static [&'static str],
    value: Option<&'static str>,
}

/// The rows: one per layer that can answer a request of this service.
const ROWS: &[Row] = &[
    Row {
        case: "the identity a handler answered",
        authenticating: false,
        credentialed: true,
        action: "GetCallerIdentity",
        members: &[],
        status: 200,
        path: &[
            "GetCallerIdentityResponse",
            "GetCallerIdentityResult",
            "Account",
        ],
        value: Some(::engine::EMULATOR_ACCOUNT_ID),
    },
    Row {
        case: "the request boundary's own refusal of a value outside its modelled bounds",
        authenticating: false,
        credentialed: true,
        action: "AssumeRole",
        members: &[
            ("RoleArn", "arn%3Aaws%3Aiam%3A%3A000000000000%3Arole%2Fdemo"),
            ("RoleSessionName", "a"),
        ],
        status: 400,
        path: &["Error", "Type"],
        value: Some("Sender"),
    },
    Row {
        case: "the routing failure for an Action this model does not declare",
        authenticating: false,
        credentialed: true,
        action: "NoSuchOperation",
        members: &[],
        status: 400,
        path: &["Error", "Code"],
        value: Some("InvalidAction"),
    },
    Row {
        case: "the front door's refusal of a request presenting no credential",
        authenticating: true,
        credentialed: false,
        action: "GetCallerIdentity",
        members: &[],
        status: 403,
        path: &["Error", "Code"],
        value: Some("MissingAuthenticationToken"),
    },
];

/// The value at `path` in `document`, or `None` when the document carries none there.
fn at<'a>(document: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut held = document;
    for name in path {
        held = held.get(*name)?;
    }
    Some(held)
}

/// RULE, over the table: a request asking for `application/json` is answered the same document
/// as JSON, whichever layer answered it, announced as JSON and carrying the same status.
#[tokio::test]
async fn every_layer_answers_in_the_serialization_the_request_asked_for() {
    for row in ROWS {
        let case = row.case;
        let router = build_router(row.authenticating);
        let (status, media_type, body) = call(
            &router,
            Some(JSON),
            row.credentialed,
            row.action,
            row.members,
        )
        .await;
        assert_eq!(
            status, row.status,
            "case {case:?}: expected HTTP {}, got {status} with {body}",
            row.status
        );
        assert_eq!(
            media_type, JSON,
            "case {case:?}: expected the answer announced as {JSON}, got {media_type:?} with \
             {body}"
        );
        let document: Value = ::serde_json::from_str(&body)
            .unwrap_or_else(|error| panic!("case {case:?}: expected JSON ({error}): {body}"));
        let read = at(&document, row.path)
            .and_then(Value::as_str)
            .unwrap_or_default();
        match row.value {
            Some(expected) => assert_eq!(
                read, expected,
                "case {case:?}: expected {:?} at {:?}, got {document}",
                expected, row.path
            ),
            None => assert!(
                !read.is_empty(),
                "case {case:?}: expected a value at {:?}, got {document}",
                row.path
            ),
        }
        // A failure names the request it answers in the envelope, as the XML one does.
        if row.status != 200 {
            let request_id = document
                .get("RequestId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(
                !request_id.is_empty(),
                "case {case:?}: expected the envelope's RequestId beside the Error, got \
                 {document}"
            );
        }
    }
}

/// RULE: a request that asks for nothing in particular keeps this protocol's own XML — which
/// is what every SDK and command-line client sends — and so does one that asks for XML itself.
///
/// The rows are the ways a request states that: no `Accept` at all, `*/*`, and `text/xml`;
/// beside them, the three spellings of an ask for JSON that must be honoured.
#[tokio::test]
async fn only_an_explicit_ask_for_json_changes_the_serialization() {
    let router = build_router(false);
    // (case, what the request accepts, whether the answer is JSON)
    let rows: &[(&str, Option<&str>, bool)] = &[
        ("no Accept at all, as an SDK's request", None, false),
        ("anything at all, as a command-line client's", Some("*/*"), false),
        ("XML itself", Some(XML), false),
        ("JSON", Some(JSON), true),
        ("JSON with a quality parameter", Some("application/json; q=0.9"), true),
        ("JSON among other types", Some("text/xml, application/json"), true),
    ];
    for (case, accept, as_json) in rows {
        let (status, media_type, body) =
            call(&router, *accept, true, "GetCallerIdentity", &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {body}"
        );
        if *as_json {
            assert_eq!(
                media_type, JSON,
                "case {case:?}: expected {JSON}, got {media_type:?} with {body}"
            );
            let document: Value = ::serde_json::from_str(&body)
                .unwrap_or_else(|error| panic!("case {case:?}: expected JSON ({error}): {body}"));
            assert!(
                at(
                    &document,
                    &["GetCallerIdentityResponse", "GetCallerIdentityResult", "Arn"]
                )
                .and_then(Value::as_str)
                .is_some_and(|arn| arn.starts_with("arn:aws:")),
                "case {case:?}: expected the identity the call answered, got {document}"
            );
        } else {
            assert_eq!(
                media_type, XML,
                "case {case:?}: expected the answer to stay {XML}, got {media_type:?} with {body}"
            );
            assert!(
                body.starts_with("<GetCallerIdentityResponse"),
                "case {case:?}: expected this protocol's own XML document, got {body}"
            );
        }
    }
}
