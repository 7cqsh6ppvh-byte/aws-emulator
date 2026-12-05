// SPDX-License-Identifier: CC0-1.0

//! How this endpoint refuses a request that breaks a constraint its model declares, over
//! the wire, for requests signed for the `wisdom` endpoint identity this model serves.
//!
//! Two layers refuse, and which one answers depends on WHICH OPERATION the request
//! addressed, on where the offending value travelled and on which constraint it broke:
//!
//! * for the operations this endpoint validates ahead of its handlers, a value the request
//!   carries in its BODY that is outside a `@length` bound or an enumerated type's value set
//!   is refused by that layer, with HTTP 400, `BadRequestException` — a shape no operation of
//!   this model declares;
//!   `smithy_query(query="operation",operation="Retrieve,SendMessage,ListMessages")` lists
//!   none — and one fixed sentence that names neither the member nor the value (see
//!   `src/service/body_door.rs`). WHICH operations those are is recorded per operation:
//!   `Retrieve` and `SendMessage` are not among them, and their bodies are refused by the
//!   service itself;
//! * every other refusal is the service's own, HTTP 400 with the error code its operations
//!   declare for input they will not accept (`ValidationException`), carrying AWS's
//!   constraint-violation sentence: the violation count, the member path the request carried
//!   the offending value at, and the requirement that value broke. That is what a value
//!   outside a `@range` gets, what a `@length` or enumerated-set refusal of a value carried
//!   OUTSIDE the body (the query string) gets, whichever operation it was bound for and
//!   whether that operation is implemented or still scaffolded — the walk refuses the request
//!   before any handler runs — and what EVERY constraint refusal of `Retrieve` and
//!   `SendMessage` gets, whose own recorded answers are that sentence (the suite
//!   `tests/all/retrieval_and_message_input_constraints.rs` states that half).
//!
//! Neither layer discloses a value the model marks `@sensitive`: the body layer states no
//! value at all, and the service's own clause reports the requirement and the member path
//! and withholds the bytes the caller sent — so a refused retrieval query or message never
//! travels back in an error body.
//!
//! The rows differ along what the rules generalise over: the operation, the constraint kind,
//! the bound's direction, where the member sits (top level, nested inside a structure and a
//! union, the query string), the FORM of the rejected value (an unknown token, a declared
//! value in the wrong case, a long run) and whether the member's value is withheld.
//!
//! Every assertion goes over the wire through the same [`MultiServiceRouter`] the production
//! emulator mounts, signed for `wisdom`: this model is the view of that endpoint the router
//! dispatches its traffic to (see `src/service.rs`'s `claims_endpoint_traffic`), so these
//! are the answers a `wisdom` SDK client gets.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request here is signed for.
const REGION: &str = "us-west-2";

/// The endpoint identity both models of this endpoint publish, and which this model serves:
/// `smithy_query(query="service_info")` gives sigv4Name/arnNamespace `wisdom`.
const SIGNING_NAME: &str = "wisdom";

/// An example `UuidOrArn` label: the form every id label of this model takes.
const ID: &str = "11111111-1111-1111-1111-111111111111";

/// The error code every operation of this model declares for input it will not accept, and
/// the only constraint-refusal code any of them declares.
const VALIDATION: &str = "ValidationException";

/// The error code the layer ahead of the handlers refuses a request BODY with, and the one
/// sentence it states — which names neither the member, the value nor the bound. No row of
/// this suite is answered by that layer: it is named here as what these refusals are NOT.
const BAD_REQUEST: &str = "BadRequestException";
const INVALID_REQUEST_BODY: &str = "Invalid request body";

/// The published bounds this suite's rows sit on, each read off the model:
/// `Retrieve.retrievalQuery` targets `NonEmptySensitiveString` (`len 1..4096`, `@sensitive`),
/// `TextMessage.value` targets `SensitiveString` (`len 0..25000`, `@sensitive`),
/// `SendMessage.clientToken` targets `ClientToken` (`len 1..4096`),
/// `ListMessages.nextToken` targets `NextToken` (`len 1..2048`) and `ListMessages.maxResults`
/// targets `MaxResults` (`range 1..100`)
/// (`smithy_query(query="operation",operation="Retrieve,SendMessage,ListMessages")`).
const RETRIEVAL_QUERY_MAX: usize = 4096;
const RETRIEVAL_QUERY_MIN: usize = 1;
const TEXT_MESSAGE_MAX: usize = 25_000;
const NEXT_TOKEN_MAX: usize = 2048;
const MAX_RESULTS_MAX: i64 = 100;

/// A fresh emulator: one engine, this service mounted, no state.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// One request, signed the way an SDK client of this endpoint signs it. The signature is
/// never checked here: the routers in this suite run with request authentication off.
fn request(method: &str, uri: &str, body: Option<&Value>) -> http::Request<Bytes> {
    let builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("wisdom.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/{REGION}/{SIGNING_NAME}/aws4_request, \
                 SignedHeaders=host, Signature=not-verified-in-this-suite"
            ),
        );
    match body {
        Some(json) => builder
            .header("content-type", "application/json")
            .body(Bytes::from(json.to_string()))
            .expect("build a request with a JSON body"),
        None => builder.body(Bytes::new()).expect("build a bodyless request"),
    }
}

/// The status, the restJson1 `__type` error code (empty on a success), the `message` member
/// and the whole parsed body of one call through the router.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, String, String, Value) {
    let response = router.dispatch(request(method, uri, body)).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    let code = parsed
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let message = parsed
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    (status, code, message, parsed)
}

/// The retrieval configuration every `Retrieve` row here carries, which breaks nothing: one
/// assistant-association id, the only member `KnowledgeSource` declares
/// (`smithy_query(query="shape",shape="RetrievalConfiguration,KnowledgeSource")`).
fn retrieval_configuration() -> Value {
    json!({"knowledgeSource": {"assistantAssociationIds": [ID]}})
}

/// The message every `SendMessage` row here carries, which breaks nothing
/// (`smithy_query(query="shape",shape="MessageInput,MessageData,TextMessage")`).
fn text_message(value: &str) -> Value {
    json!({"value": {"text": {"value": value}}})
}

/// One expectation row: the case, the request, and the WHOLE message the refusal states.
type RefusalRow = (&'static str, &'static str, String, Option<Value>, String);

/// One withholding row: the case, the request, the code the refusal carries, and whether the
/// submitted value may be quoted back in the message at all.
type WithholdingRow = (
    &'static str,
    &'static str,
    String,
    Option<Value>,
    &'static str,
    bool,
);

/// RULE: a value outside a constraint this model declares that the SERVICE itself refuses —
/// a `@range`, a `@length` or enumerated-set violation of a value carried outside the body,
/// and every constraint violation of the two operations served in front of the layer ahead of
/// the handlers — is refused 400 `ValidationException` with AWS's constraint-violation
/// sentence: the violation count, the member path from the request and the requirement the
/// value broke.
#[tokio::test]
async fn a_constraint_violation_is_refused_with_the_aws_constraint_sentence() {
    let router = router();

    // The admissible sets are the model's own
    // (`smithy_query(query="shape",shape="MessageType,MessageFilterType")`: `MessageType`
    // declares TEXT, TOOL_USE_RESULT, DATA and `MessageFilterType` declares ALL, TEXT_ONLY),
    // listed in the sorted order this endpoint states a value set in.
    let filter_types = "[ALL, TEXT_ONLY]";
    let message_types = "[DATA, TEXT, TOOL_USE_RESULT]";

    let rows: Vec<RefusalRow> = vec![
        (
            // The offending value arrives in the QUERY STRING, not in a body this GET does
            // not have, so the service states it: the clause names the member the model
            // binds there.
            "ListMessages with a filter outside MessageFilterType",
            "GET",
            format!("/assistants/{ID}/sessions/{ID}/messages?filter=VOICE_ONLY"),
            None,
            format!(
                "1 validation error detected: Value 'VOICE_ONLY' at 'filter' failed to \
                 satisfy constraint: Member must satisfy enum value set: {filter_types}"
            ),
        ),
        (
            "ListMessages with a declared MessageFilterType value in the wrong case",
            "GET",
            format!("/assistants/{ID}/sessions/{ID}/messages?filter=all"),
            None,
            format!(
                "1 validation error detected: Value 'all' at 'filter' failed to satisfy \
                 constraint: Member must satisfy enum value set: {filter_types}"
            ),
        ),
        (
            // The other end of the same bound: `Retrieve` is served in FRONT of the body
            // layer, so a body value under a modelled minimum is the service's own refusal
            // too, with the `@sensitive` member's bytes withheld.
            "Retrieve with a retrievalQuery under its minimum",
            "POST",
            format!("/assistants/{ID}/retrieve"),
            Some(json!({
                "retrievalQuery": "",
                "retrievalConfiguration": retrieval_configuration(),
            })),
            format!(
                "1 validation error detected: Value at 'retrievalQuery' failed to satisfy \
                 constraint: Member must have length greater than or equal to \
                 {RETRIEVAL_QUERY_MIN}"
            ),
        ),
        (
            "ListMessages with a maxResults one past its range",
            "GET",
            format!(
                "/assistants/{ID}/sessions/{ID}/messages?maxResults={}",
                MAX_RESULTS_MAX + 1
            ),
            None,
            format!(
                "1 validation error detected: Value '{}' at 'maxResults' failed to satisfy \
                 constraint: Member must have value less than or equal to {MAX_RESULTS_MAX}",
                MAX_RESULTS_MAX + 1
            ),
        ),
        (
            // `Retrieve` is served in FRONT of the body layer, so a value in its BODY is
            // refused by the service as well, in the same sentence: the member the model
            // binds there, and no value for a member it marks `@sensitive`.
            "Retrieve with a retrievalQuery past its maximum, carried in the body",
            "POST",
            format!("/assistants/{ID}/retrieve"),
            Some(json!({
                "retrievalQuery": "q".repeat(RETRIEVAL_QUERY_MAX + 1),
                "retrievalConfiguration": retrieval_configuration(),
            })),
            format!(
                "1 validation error detected: Value at 'retrievalQuery' failed to satisfy \
                 constraint: Member must have length less than or equal to \
                 {RETRIEVAL_QUERY_MAX}"
            ),
        ),
        (
            "SendMessage with a type outside MessageType, carried in the body",
            "POST",
            format!("/assistants/{ID}/sessions/{ID}/message"),
            Some(json!({"type": "VOICE", "message": text_message("hello")})),
            format!(
                "1 validation error detected: Value 'VOICE' at 'type' failed to satisfy \
                 constraint: Member must satisfy enum value set: {message_types}"
            ),
        ),
    ];

    for (case, method, uri, body, expected_message) in rows {
        let (status, code, message, parsed) = call(&router, method, &uri, body.as_ref()).await;
        assert_eq!(
            (status, code.as_str()),
            (400, VALIDATION),
            "case {case:?}: expected HTTP 400 {VALIDATION:?}, got {status} {code:?} ({parsed})"
        );
        assert_eq!(
            message, expected_message,
            "case {case:?}: expected {expected_message:?}, got {message:?}"
        );
    }
}

/// One body-refusal row: the case, the request, and the request's own strings — the member
/// path, the bound, the rejected value — the refusal states.
type BodyRefusalRow = (
    &'static str,
    &'static str,
    String,
    Option<Value>,
    Vec<String>,
);

/// RULE: a value `Retrieve` or `SendMessage` carries in its BODY outside a `@length` bound or
/// an enumerated type's value set is refused by the SERVICE, in the modelled
/// `ValidationException` whose sentence names the member it sat at and the requirement it
/// broke — never by the layer ahead of the handlers, whose fixed sentence names none of them
/// and whose code neither operation declares.
///
/// The rows differ along what the rule generalises over: the operation, the class broken (a
/// `@length` maximum, a `@length` minimum, an enumerated set), the FORM of the rejected
/// value (an unknown token, a declared value in the wrong case, a long run), and where the
/// member sits (the body's top level, and nested inside a structure and a union).
#[tokio::test]
async fn a_body_value_of_these_operations_is_refused_by_the_service_itself() {
    let router = router();

    let long_text = "t".repeat(TEXT_MESSAGE_MAX + 1);

    // (case, method, uri, body, the request's own strings the refusal states)
    let rows: Vec<BodyRefusalRow> = vec![
        (
            "SendMessage with a type outside MessageType",
            "POST",
            format!("/assistants/{ID}/sessions/{ID}/message"),
            Some(json!({"type": "VOICE", "message": text_message("hello")})),
            vec!["VOICE".to_string(), "TOOL_USE_RESULT".to_string()],
        ),
        (
            "SendMessage with a declared MessageType value in the wrong case",
            "POST",
            format!("/assistants/{ID}/sessions/{ID}/message"),
            Some(json!({"type": "text", "message": text_message("hello")})),
            vec!["TEXT".to_string()],
        ),
        (
            "SendMessage with a clientToken under its minimum",
            "POST",
            format!("/assistants/{ID}/sessions/{ID}/message"),
            Some(json!({
                "type": "TEXT",
                "message": text_message("hello"),
                "clientToken": "",
            })),
            vec!["clientToken".to_string()],
        ),
        (
            "SendMessage with a text value past its maximum, nested inside a structure and \
             a union",
            "POST",
            format!("/assistants/{ID}/sessions/{ID}/message"),
            Some(json!({"type": "TEXT", "message": text_message(&long_text)})),
            vec![
                "message.value.text.value".to_string(),
                TEXT_MESSAGE_MAX.to_string(),
            ],
        ),
    ];

    for (case, method, uri, body, stated) in rows {
        let (status, code, message, parsed) = call(&router, method, &uri, body.as_ref()).await;
        assert_eq!(
            (status, code.as_str()),
            (400, VALIDATION),
            "case {case:?}: expected HTTP 400 {VALIDATION:?}, got {status} {code:?} ({parsed})"
        );
        assert_ne!(
            (code.as_str(), message.as_str()),
            (BAD_REQUEST, INVALID_REQUEST_BODY),
            "case {case:?}: these operations are not refused by the layer ahead of the \
             handlers, got {parsed}"
        );
        for fragment in &stated {
            assert!(
                message.contains(fragment.as_str()),
                "case {case:?}: expected the refusal to state {fragment:?}, got {message:?}"
            );
        }
    }
}

/// RULE: no refusal discloses a value the model marks `@sensitive` — not at the top level
/// and not nested inside a structure or a union — whichever layer answers it: the layer
/// ahead of the handlers states no value at all, and the service's own clause reports the
/// member and the requirement and withholds the bytes. A member the model does NOT mark is
/// echoed back by that clause, under the framework's own bound on how much of one value a
/// message carries.
#[tokio::test]
async fn a_sensitive_member_is_refused_without_its_value() {
    let router = router();

    let long_query = "q".repeat(RETRIEVAL_QUERY_MAX + 1);
    let long_text = "t".repeat(TEXT_MESSAGE_MAX + 1);
    let long_token = "n".repeat(NEXT_TOKEN_MAX + 1);

    // (case, method, uri, body, the code the refusal carries, whether the submitted value
    // may appear in the message at all)
    let rows: Vec<WithholdingRow> = vec![
        (
            "Retrieve's @sensitive retrievalQuery",
            "POST",
            format!("/assistants/{ID}/retrieve"),
            Some(json!({
                "retrievalQuery": long_query.clone(),
                "retrievalConfiguration": retrieval_configuration(),
            })),
            VALIDATION,
            false,
        ),
        (
            "SendMessage's @sensitive text value, nested inside a structure and a union",
            "POST",
            format!("/assistants/{ID}/sessions/{ID}/message"),
            Some(json!({"type": "TEXT", "message": text_message(&long_text)})),
            VALIDATION,
            false,
        ),
        (
            "ListMessages' nextToken, which the model does not mark @sensitive and which\
             travels in the query string",
            "GET",
            format!(
                "/assistants/{ID}/sessions/{ID}/messages?nextToken={}",
                long_token.clone()
            ),
            None,
            VALIDATION,
            true,
        ),
    ];

    for (case, method, uri, body, expected_code, echoes_value) in rows {
        let (status, code, message, parsed) = call(&router, method, &uri, body.as_ref()).await;
        assert_eq!(
            (status, code.as_str()),
            (400, expected_code),
            "case {case:?}: expected HTTP 400 {expected_code:?}, got {status} {code:?} \
             ({parsed})"
        );
        // Whether the submitted value may be quoted at all: a withheld member states none of
        // it, and an echoed one is bounded by the framework rather than by the request, so
        // neither carries the whole run the caller sent.
        let submitted = match case {
            "Retrieve's @sensitive retrievalQuery" => &long_query,
            "SendMessage's @sensitive text value, nested inside a structure and a union" => {
                &long_text
            }
            _ => &long_token,
        };
        let head = &submitted[..64];
        assert_eq!(
            message.contains(head),
            echoes_value,
            "case {case:?}: expected the message to carry the submitted value: \
             {echoes_value}, got {message:?}"
        );
        assert!(
            !message.contains(submitted.as_str()),
            "case {case:?}: the refusal must not carry the whole submitted value, got a \
             message of {} characters",
            message.chars().count()
        );
    }
}

/// RULE: a value every constraint the model declares admits is NOT refused as a constraint
/// violation — the controls for the rows above, at each published bound and at a declared
/// enum value, in the body and in the query string.
#[tokio::test]
async fn a_value_the_model_admits_is_not_refused_as_a_constraint_violation() {
    let router = router();

    // (case, method, uri, body)
    let rows: Vec<(&str, &str, String, Option<Value>)> = vec![
        (
            "Retrieve with a retrievalQuery exactly at its maximum",
            "POST",
            format!("/assistants/{ID}/retrieve"),
            Some(json!({
                "retrievalQuery": "q".repeat(RETRIEVAL_QUERY_MAX),
                "retrievalConfiguration": retrieval_configuration(),
            })),
        ),
        (
            "Retrieve with a retrievalQuery exactly at its minimum",
            "POST",
            format!("/assistants/{ID}/retrieve"),
            Some(json!({
                "retrievalQuery": "q".repeat(RETRIEVAL_QUERY_MIN),
                "retrievalConfiguration": retrieval_configuration(),
            })),
        ),
        (
            "SendMessage with each MessageType value the model declares — TEXT",
            "POST",
            format!("/assistants/{ID}/sessions/{ID}/message"),
            Some(json!({"type": "TEXT", "message": text_message("hello")})),
        ),
        (
            "SendMessage with each MessageType value the model declares — DATA",
            "POST",
            format!("/assistants/{ID}/sessions/{ID}/message"),
            Some(json!({"type": "DATA", "message": {"value": {"data": {"a": 1}}}})),
        ),
        (
            "ListMessages with each MessageFilterType value the model declares — ALL",
            "GET",
            format!("/assistants/{ID}/sessions/{ID}/messages?filter=ALL"),
            None,
        ),
        (
            "ListMessages with each MessageFilterType value the model declares — TEXT_ONLY",
            "GET",
            format!("/assistants/{ID}/sessions/{ID}/messages?filter=TEXT_ONLY"),
            None,
        ),
        (
            "ListMessages with a maxResults exactly at the top of its range",
            "GET",
            format!(
                "/assistants/{ID}/sessions/{ID}/messages?maxResults={MAX_RESULTS_MAX}"
            ),
            None,
        ),
        (
            "ListMessages with a maxResults exactly at the bottom of its range",
            "GET",
            format!("/assistants/{ID}/sessions/{ID}/messages?maxResults=1"),
            None,
        ),
    ];

    for (case, method, uri, body) in rows {
        let (status, code, message, parsed) = call(&router, method, &uri, body.as_ref()).await;
        assert_ne!(
            code, VALIDATION,
            "case {case:?}: a value the model admits must not be refused as a constraint \
             violation, got HTTP {status} {code:?} {message:?} ({parsed})"
        );
        assert_ne!(
            status, 400,
            "case {case:?}: a value the model admits must not be refused 400, got {code:?} \
             {message:?} ({parsed})"
        );
    }
}
