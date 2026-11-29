// SPDX-License-Identifier: CC0-1.0

//! How Agent Registry words the refusal of a `maxResults` the bound in force for the
//! request does not admit, on the ASSEMBLED emulator.
//!
//! RULE: a request member refused for the constraint in force on it is answered with
//! the constraint-violation sentence — `<n> validation error detected: Value at
//! '<member>' failed to satisfy constraint: <the constraint it failed>` — with the
//! member named as the model spells it and the bound that was in force for THAT
//! request substituted, and with no echo of the rejected value.
//!
//! `SearchDiscoverableRegistryRecords.maxResults` is modelled `@range{min:1,max:50}`
//! and its member doc narrows the admissible range by ranking method ("Valid values
//! are 1 through 50 when searchType is KEYWORD, and 1 through 20 when it is HYBRID or
//! SEMANTIC"), so the bound the sentence must state is the one the request's own
//! `searchType` puts in force — which is what the rows below vary.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use bytes::Bytes;
use serde_json::{json, Value};

/// A SigV4 `Authorization` header whose credential scope names this service's signing
/// name. The signature is never checked: the router here runs with request
/// authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTAGENTREGISTRY/20260101/us-west-2/agent-registry/aws4_request, \
     SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000";

/// A registry id of `RegistryId`'s shape (`^[a-zA-Z0-9]{12,16}$`). No registry is
/// created here: a page size the bound admits is refused for the registry instead,
/// which is what tells a refused page size apart from an accepted one.
const REGISTRY_ID: &str = "aaaaaaaaaaaa";

/// One search answer: status, restJson1 error code and message.
async fn search(search_type: Option<&str>, max_results: i64) -> (u16, String, String) {
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let mut router = build_router(engine);
    router.set_request_authentication(false);
    let mut body = json!({
        "searchQuery": "anything",
        "registryIds": [REGISTRY_ID],
        "maxResults": max_results,
    });
    if let Some(search_type) = search_type {
        body["searchType"] = json!(search_type);
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/discoverable-records-search")
        .header("host", "localhost:9297")
        .header("content-type", "application/json")
        .header("authorization", AUTHORIZATION)
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    let code = if error_type.is_empty() {
        parsed
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    } else {
        error_type
    };
    let code = code.rsplit(['#', '/']).next().unwrap_or_default().to_string();
    let message = parsed
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    (status, code, message)
}

#[tokio::test]
async fn a_page_size_past_the_bound_in_force_is_refused_in_the_constraint_violation_form() {
    // (case, searchType, maxResults, the bound in force for that request). The rows
    // differ in WHICH bound is in force — the one a request naming no ranking method
    // defaults to, and each of the two the member doc publishes — and in how far past
    // it the value sits.
    let rows: [(&str, Option<&str>, i64, i64); 4] = [
        ("no searchType, one past the default bound", None, 21, 20),
        ("HYBRID, one past its bound", Some("HYBRID"), 21, 20),
        (
            "SEMANTIC, well past its bound",
            Some("SEMANTIC"),
            50,
            20,
        ),
        // The modelled `@range` maximum is 50, so this one is refused for the bound
        // the ranking method puts in force rather than for the modelled one.
        ("HYBRID, at the modelled maximum", Some("HYBRID"), 50, 20),
    ];

    for (case, search_type, max_results, bound) in rows {
        let (status, code, message) = search(search_type, max_results).await;
        let expected = format!(
            "1 validation error detected: Value at 'maxResults' failed to satisfy \
             constraint: Member must have value less than or equal to {bound}"
        );
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (400, "ValidationException", expected.as_str()),
            "case {case:?}: expected 400 ValidationException {expected:?}, got {status} \
             {code:?} {message:?}"
        );
        assert!(
            !message.contains(&max_results.to_string()),
            "case {case:?}: the refusal for this class names the member and the bound, \
             never the rejected value, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_page_size_the_bound_in_force_admits_is_not_refused_for_its_size() {
    // (case, searchType, maxResults): values the request's own bound admits, including
    // ones a NARROWER bound would refuse, so the rule is read off the request rather
    // than off one hard-coded ceiling.
    let rows: [(&str, Option<&str>, i64); 4] = [
        ("KEYWORD, past the HYBRID bound", Some("KEYWORD"), 21),
        ("KEYWORD, at its own bound", Some("KEYWORD"), 50),
        ("HYBRID, at its own bound", Some("HYBRID"), 20),
        ("no searchType, the published minimum", None, 1),
    ];

    for (case, search_type, max_results) in rows {
        let (status, code, message) = search(search_type, max_results).await;
        assert_eq!(
            (status, code.as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a page size the bound in force admits is served, so the read \
             is refused for the registry no store holds, got {status} {code:?} {message:?}"
        );
    }
}
