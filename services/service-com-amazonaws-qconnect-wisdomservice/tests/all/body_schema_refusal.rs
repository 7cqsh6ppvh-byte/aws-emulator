// SPDX-License-Identifier: CC0-1.0

//! WHICH LAYER of this endpoint refuses a request the model does not admit, and in whose
//! words — driven over HTTP through the same router the production emulator mounts.
//!
//! The rule under test: a value the request carries in its BODY that is outside a bound the
//! operation's input schema carries — a `@length` bound, or an enumerated type's value set —
//! is refused by the layer AHEAD of the handlers, with HTTP 400, the error code
//! [`BAD_REQUEST`] (a shape no operation of either model of this endpoint declares) and the
//! one fixed sentence [`INVALID_REQUEST_BODY`], which names neither the member, the value
//! nor the bound: what that layer validated is the body against the operation's schema, so
//! the caller is told the body is the thing it will not read. Every OTHER refusal is the
//! service's own, in the modelled `ValidationException` with AWS's constraint-violation
//! sentence — the violation count, the value submitted, the member path it sat at and the
//! requirement it broke — and that covers
//!
//! * a value outside a declared `@pattern`, at any depth;
//! * an absent `@required` member;
//! * a value outside a declared `@range`;
//! * every value the request carries OUTSIDE its body — a path label, a query parameter —
//!   whatever bound it broke, because the binding is the model's and the body is what the
//!   layer ahead of the handlers validated;
//! * a body whose faults span one class from each side, which is left WHOLE to the service
//!   rather than stated half in one voice and half in the other.
//!
//! Nothing a refused request carried is stored: the name a refused create used is still
//! free, and the create that satisfies every bound mints an assistant that reads back.
//!
//! The rows differ along what the rule generalises over: the operation (implemented and
//! still scaffolded), the class broken (a `@length` maximum, a `@length` minimum, an
//! enumerated set, a `@pattern`, a `@range`, an absent member), the member's depth (the
//! body's top level, inside a structure, inside a map, inside a list element), where the
//! value travelled (the body, a path label, the query string), and the FORM of the rejected
//! value (an unknown token, a declared value in the wrong case, a long run, an empty
//! string).
//!
//! Every assertion goes over the wire, signed for `wisdom`: this model is the view of that
//! endpoint the router dispatches its traffic to (see `src/service.rs`), so these are the
//! answers a `wisdom` SDK client gets.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request here is signed for.
const REGION: &str = "us-west-2";

/// The endpoint identity this model serves (`smithy_query(query="service_info")`:
/// sigv4Name/arnNamespace `wisdom`).
const SIGNING_NAME: &str = "wisdom";

/// An example `UuidOrArn` path label: the form every id label of this model takes. The rows
/// are refused before any lookup, so it need name no stored resource. Shared with the suites
/// that state another half of this endpoint's refusal layering.
pub const ID: &str = "11111111-1111-1111-1111-111111111111";

/// The code and the sentence the layer ahead of the handlers refuses a request BODY with.
pub const BAD_REQUEST: &str = "BadRequestException";
pub const INVALID_REQUEST_BODY: &str = "Invalid request body";

/// The code the SERVICE itself refuses input with — the one every operation of this model
/// declares for input it will not accept
/// (`smithy_query(query="operation",operation="CreateAssistant,CreateKnowledgeBase,ListAssistants")`).
pub const VALIDATION: &str = "ValidationException";

/// The published bounds the rows sit on, each read off the model
/// (`smithy_query(query="shape",shape="Name,ClientToken,QuickResponseName,Tags,MaxResults,NextToken")`):
/// `Name` is `len 1..255` with pattern `^[a-zA-Z0-9\s_.,-]+`, `ClientToken` `len 1..4096`
/// with no pattern, `QuickResponseName` `len 1..100` with no pattern, a `Tags` value
/// `len 1..256` with no pattern, `MaxResults` is `range 1..100` and `NextToken`
/// `len 1..4096`.
const NAME_MAX: usize = 255;
const QUICK_RESPONSE_NAME_MAX: usize = 100;
const TAG_VALUE_MAX: usize = 256;
const MAX_RESULTS_MAX: i64 = 100;
const NEXT_TOKEN_MAX: usize = 4096;

/// One row: the case, the request, and the layer the refusal must come from.
struct Row {
    case: &'static str,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    /// The error code the answer carries.
    code: &'static str,
}

/// A fresh emulator: one engine, this service mounted, no state.
pub fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// One request, signed the way an SDK client of this endpoint signs it. The signature is
/// never checked here: the router runs with request authentication off.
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

/// The status, the error code (from `x-amzn-errortype`, which is what a restJson1 client
/// resolves the error shape from, falling back to the body's `__type`), the `message` member
/// and the whole parsed body of one call.
pub async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, String, String, Value) {
    let response = router.dispatch(request(method, uri, body)).await;
    let status = response.status().as_u16();
    let header = response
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
    let code = if header.is_empty() {
        parsed
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    } else {
        header
    };
    let message = parsed
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    (status, code, message, parsed)
}

/// Every row whose value the request carries in its BODY and whose only fault is a
/// `@length` bound or an enumerated type's value set.
fn body_rows() -> Vec<Row> {
    let over_long_name = "x".repeat(NAME_MAX + 1);
    vec![
        Row {
            case: "CreateAssistant with a name one past the Name maximum",
            method: "POST",
            uri: "/assistants".to_string(),
            body: Some(json!({"name": over_long_name, "type": "AGENT"})),
            code: BAD_REQUEST,
        },
        Row {
            case: "CreateAssistant with a type outside AssistantType",
            method: "POST",
            uri: "/assistants".to_string(),
            body: Some(json!({"name": "door-row-2", "type": "SUPERVISOR"})),
            code: BAD_REQUEST,
        },
        Row {
            case: "CreateKnowledgeBase with a knowledgeBaseType in the wrong case",
            method: "POST",
            uri: "/knowledgeBases".to_string(),
            body: Some(json!({"name": "door-row-3", "knowledgeBaseType": "custom"})),
            code: BAD_REQUEST,
        },
        Row {
            case: "CreateAssistant with a tag value one past the Tags value maximum \
                   (inside a map)",
            method: "POST",
            uri: "/assistants".to_string(),
            body: Some(json!({
                "name": "door-row-4",
                "type": "AGENT",
                "tags": {"stage": "v".repeat(TAG_VALUE_MAX + 1)}
            })),
            code: BAD_REQUEST,
        },
        Row {
            case: "CreateSession with a clientToken under the ClientToken minimum",
            method: "POST",
            uri: format!("/assistants/{ID}/sessions"),
            body: Some(json!({"name": "door-row-5", "clientToken": ""})),
            code: BAD_REQUEST,
        },
        Row {
            case: "SearchContent with a filter field outside FilterField (inside a list \
                   element)",
            method: "POST",
            uri: format!("/knowledgeBases/{ID}/search"),
            body: Some(json!({
                "searchExpression": {
                    "filters": [{"field": "TITLE", "operator": "EQUALS", "value": "x"}]
                }
            })),
            code: BAD_REQUEST,
        },
        Row {
            case: "SearchContent with a filter operator outside FilterOperator",
            method: "POST",
            uri: format!("/knowledgeBases/{ID}/search"),
            body: Some(json!({
                "searchExpression": {
                    "filters": [{"field": "NAME", "operator": "CONTAINS", "value": "x"}]
                }
            })),
            code: BAD_REQUEST,
        },
        Row {
            case: "CreateQuickResponse (scaffolded) with a name one past its own maximum",
            method: "POST",
            uri: format!("/knowledgeBases/{ID}/quickResponses"),
            body: Some(json!({
                "name": "q".repeat(QUICK_RESPONSE_NAME_MAX + 1),
                "content": {"content": "hello"}
            })),
            code: BAD_REQUEST,
        },
    ]
}

/// Every row the SERVICE itself refuses: another constraint class, a value carried outside
/// the body, or a body whose faults span both sides.
fn service_rows() -> Vec<Row> {
    vec![
        Row {
            // The one operation whose out-of-set enum value the SERVICE refuses rather than
            // the layer ahead of it: which layer answers is recorded per operation, and
            // `StartImportJob`'s own recorded refusal names the member, the value and the
            // admissible set (see `src/service/body_door.rs`).
            case: "StartImportJob (scaffolded) with an importJobType outside ImportJobType",
            method: "POST",
            uri: format!("/knowledgeBases/{ID}/importJobs"),
            body: Some(json!({"importJobType": "ARTICLES", "uploadId": "an-upload-id"})),
            code: VALIDATION,
        },
        Row {
            // `Name`'s pattern is `^[a-zA-Z0-9\s_.,-]+`, anchored at the start, so a name
            // whose first character is outside the class matches nowhere.
            case: "CreateAssistant with a name outside the Name pattern",
            method: "POST",
            uri: "/assistants".to_string(),
            body: Some(json!({"name": "@@@", "type": "AGENT"})),
            code: VALIDATION,
        },
        Row {
            case: "CreateKnowledgeBase with a nested appIntegrationArn outside the \
                   GenericArn pattern",
            method: "POST",
            uri: "/knowledgeBases".to_string(),
            body: Some(json!({
                "name": "service-row-2",
                "knowledgeBaseType": "EXTERNAL",
                "sourceConfiguration": {
                    "appIntegrations": {"appIntegrationArn": "not-an-arn"}
                }
            })),
            code: VALIDATION,
        },
        Row {
            case: "CreateAssistant with the required type absent",
            method: "POST",
            uri: "/assistants".to_string(),
            body: Some(json!({"name": "service-row-3"})),
            code: VALIDATION,
        },
        Row {
            case: "GetAssistant with a path label outside the UuidOrArn pattern",
            method: "GET",
            uri: "/assistants/not-an-identifier".to_string(),
            body: None,
            code: VALIDATION,
        },
        Row {
            case: "ListAssistants with a maxResults one past the MaxResults range",
            method: "GET",
            uri: format!("/assistants?maxResults={}", MAX_RESULTS_MAX + 1),
            body: None,
            code: VALIDATION,
        },
        Row {
            case: "ListKnowledgeBases with a nextToken past its maximum in the query string",
            method: "GET",
            uri: format!("/knowledgeBases?nextToken={}", "t".repeat(NEXT_TOKEN_MAX + 1)),
            body: None,
            code: VALIDATION,
        },
        Row {
            // An empty name is under `Name`'s `@length` minimum AND outside its `@pattern`,
            // which admits no empty value: one class from each side.
            case: "CreateAssistant with an empty name, breaking its length and its pattern",
            method: "POST",
            uri: "/assistants".to_string(),
            body: Some(json!({"name": "", "type": "AGENT"})),
            code: VALIDATION,
        },
        Row {
            case: "CreateAssistant with an enumerated type broken AND the Name pattern",
            method: "POST",
            uri: "/assistants".to_string(),
            body: Some(json!({"name": "@@@", "type": "SUPERVISOR"})),
            code: VALIDATION,
        },
    ]
}

/// RULE: a body outside a `@length` bound or an enumerated set is refused by the layer ahead
/// of the handlers, which states one fixed sentence and nothing of the request.
#[tokio::test]
async fn a_body_outside_a_modelled_bound_is_refused_by_the_layer_ahead_of_the_handlers() {
    let router = router();

    for Row {
        case,
        method,
        uri,
        body,
        code: expected,
    } in body_rows()
    {
        let (status, code, message, parsed) = call(&router, method, &uri, body.as_ref()).await;
        assert_eq!(
            (status, code.as_str()),
            (400, expected),
            "case {case:?}: expected HTTP 400 {expected:?}, got {status} {code:?} ({parsed})"
        );
        assert_eq!(
            message, INVALID_REQUEST_BODY,
            "case {case:?}: expected the sentence {INVALID_REQUEST_BODY:?}, got {message:?}"
        );
        // The sentence names nothing the request chose, so no member path and no clause of
        // the refused constraint reaches the caller.
        for unstated in ["failed to satisfy constraint", "validation error"] {
            assert!(
                !message.contains(unstated),
                "case {case:?}: the body refusal states no constraint clause, got \
                 {unstated:?} in {message:?}"
            );
        }
    }
}

/// RULE: every other refusal is the service's own — the modelled code with AWS's
/// constraint-violation sentence, which names the member and the requirement.
#[tokio::test]
async fn every_other_refusal_is_the_services_own_modelled_validation_error() {
    let router = router();

    for Row {
        case,
        method,
        uri,
        body,
        code: expected,
    } in service_rows()
    {
        let (status, code, message, parsed) = call(&router, method, &uri, body.as_ref()).await;
        assert_eq!(
            (status, code.as_str()),
            (400, expected),
            "case {case:?}: expected HTTP 400 {expected:?}, got {status} {code:?} ({parsed})"
        );
        assert!(
            message.contains("validation error")
                && message.contains("failed to satisfy constraint: "),
            "case {case:?}: the service's own refusal states the count and the requirement, \
             got {message:?}"
        );
        assert_ne!(
            message, INVALID_REQUEST_BODY,
            "case {case:?}: this refusal is not the body layer's, so it may not state that \
             layer's sentence"
        );
    }
}

/// RULE: a request either layer refuses stores NOTHING — the name a refused create used is
/// still free afterwards, and the create every bound admits mints an assistant that reads
/// back through `GetAssistant`.
#[tokio::test]
async fn a_refused_request_stores_nothing_and_the_admitted_one_reads_back() {
    let router = router();
    let name = "door-refused-then-created";

    // One refusal from each layer, both naming the SAME assistant name.
    let (status, code, _, parsed) = call(
        &router,
        "POST",
        "/assistants",
        Some(&json!({"name": name, "type": "SUPERVISOR"})),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, BAD_REQUEST),
        "case \"a create the body layer refuses\": expected HTTP 400 {BAD_REQUEST:?}, got \
         {status} {code:?} ({parsed})"
    );
    let (status, code, _, parsed) = call(
        &router,
        "POST",
        "/assistants",
        Some(&json!({"name": name})),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, VALIDATION),
        "case \"a create the service refuses\": expected HTTP 400 {VALIDATION:?}, got \
         {status} {code:?} ({parsed})"
    );

    let (status, _, _, listed) = call(&router, "GET", "/assistants", None).await;
    let names: Vec<String> = listed
        .pointer("/assistantSummaries")
        .and_then(Value::as_array)
        .map(|summaries| {
            summaries
                .iter()
                .filter_map(|summary| summary.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        (status, names.as_slice()),
        (200, [].as_slice()),
        "case \"after two refused creates\": the listing must report no assistant, got \
         {status} {listed}"
    );

    let (status, code, _, created) = call(
        &router,
        "POST",
        "/assistants",
        Some(&json!({"name": name, "type": "AGENT"})),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "case \"the create every bound admits\": expected HTTP 200, got {status} {code:?} \
         ({created})"
    );
    let assistant_id = created
        .pointer("/assistant/assistantId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        !assistant_id.is_empty(),
        "case \"the create every bound admits\": expected a minted assistantId, got {created}"
    );

    let (status, code, _, fetched) =
        call(&router, "GET", &format!("/assistants/{assistant_id}"), None).await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "case \"GetAssistant after the admitted create\": expected HTTP 200, got {status} \
         {code:?} ({fetched})"
    );
    assert_eq!(
        fetched.pointer("/assistant"),
        created.pointer("/assistant"),
        "case \"GetAssistant after the admitted create\": the assistant read back must be \
         the one created, got {fetched} for {created}"
    );
}
