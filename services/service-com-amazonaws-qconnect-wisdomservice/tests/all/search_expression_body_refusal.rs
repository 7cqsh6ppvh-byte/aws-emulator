// SPDX-License-Identifier: CC0-1.0

//! How this endpoint refuses a SEARCH EXPRESSION carrying a token the enumerated type its
//! member targets binds no value for, driven end-to-end over the same router the production
//! emulator mounts.
//!
//! RULE: a value the request carries in its BODY that binds to no value of the enumerated
//! type its member targets — or that is outside a `@length` bound that member carries — is
//! refused by the layer AHEAD of the handlers, before any of them runs: HTTP 400, the error
//! type `BadRequestException` (a shape no operation of either model of this endpoint
//! declares) and the one fixed sentence `Invalid request body`. That answer carries NOTHING
//! of the request — not the rejected token, not the member path it sat at (so neither the
//! element's position in a list nor the collection step a nested path spells), not the
//! admissible value set, and no constraint clause at all — whatever depth the member sits at
//! and whichever element of a list carries it. Every refusal of a value the request carries
//! OUTSIDE its body stays the service's own modelled `ValidationException` (HTTP 400) with
//! AWS's constraint-violation sentence, and a body the schema admits is handed to the
//! handler, which answers from state.
//!
//! The layer that owns the rule is `src/service/body_door.rs`, which serves each operation
//! where its own recorded answer puts it; this suite asserts the answer a client gets for
//! the two search expressions of this model, over the wire.
//!
//! The rows differ along what the rule generalises over: which enumerated member carries the
//! token (a filter's field, its operator, a query's operator, an ordering's direction), WHERE
//! that member sits (the only element of a list, a later element, inside a structure that is
//! not a list element), how large the admissible set is (one value, two, three), the FORM of
//! the rejected token (an unknown name, a declared value in the wrong case, the empty string,
//! a value of another enumerated type of the same request, a token carrying the error
//! envelope's own metacharacters), how many members of one request are rejected, and the
//! operation (`SearchContent` and `SearchQuickResponses`). The controls are the other half of
//! the rule: the same operation's path label, `maxResults` and `nextToken`, its absent
//! required member, and a body the schema admits.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite is signed for.
const REGION: &str = "us-west-2";

/// The endpoint host those requests address. Both models of this endpoint publish it:
/// `smithy_query(query="service_info")` gives sigv4Name/arnNamespace `wisdom` and the
/// endpoint templates `https://wisdom.{Region}.{dnsSuffix}`.
const ENDPOINT_HOST: &str = "wisdom.us-west-2.amazonaws.com";

/// The signing name those requests carry, which is that same endpoint identity.
const SIGNING_NAME: &str = "wisdom";

/// A path label of the form `UuidOrArn`'s pattern admits, for the rows whose refusal happens
/// before anything resolves the knowledge base it names.
const ID: &str = "11111111-1111-1111-1111-111111111111";

/// A uuid no create in this suite mints, for the control that reaches the handler.
const ABSENT_UUID: &str = "ffffffff-ffff-ffff-ffff-ffffffffffff";

/// The error type the layer ahead of the handlers refuses a body with, and the one sentence
/// it states — it names neither the member, nor the value, nor the bound.
const BAD_REQUEST: &str = "BadRequestException";
const INVALID_REQUEST_BODY: &str = "Invalid request body";

/// The error code this model declares for input the SERVICE itself will not accept
/// (`smithy_query(query="operation",operation="SearchContent")` lists `ValidationException`
/// with `httpError` 400).
const VALIDATION: &str = "ValidationException";

/// The modelled error for a knowledge base this account holds none under (same query, 404).
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The published bounds of the two `SearchContent` members that travel OUTSIDE the body:
/// `maxResults` is `range 1..100` and `nextToken` is `len 1..2048`
/// (`smithy_query(query="operation",operation="SearchContent")`).
const MAX_RESULTS_MIN: i64 = 1;
const MAX_RESULTS_MAX: i64 = 100;
const NEXT_TOKEN_MAX: usize = 2048;

/// The one value `FilterField` declares and the one `FilterOperator` declares
/// (`smithy_query(query="shape",shape="FilterField,FilterOperator")`), which an admissible
/// expression selects under and which the refusals below state nothing of.
const FIELD_NAME: &str = "NAME";
const OPERATOR_EQUALS: &str = "EQUALS";

/// The value sets the enumerated members of the OTHER search expression of this model carry:
/// `QuickResponseFilterOperator` is [EQUALS, PREFIX], `QuickResponseQueryOperator` is
/// [CONTAINS, CONTAINS_AND_PREFIX] and `Order` is [ASC, DESC]
/// (`smithy_query(query="shape",shape="QuickResponseFilterOperator,QuickResponseQueryOperator,Order")`).
const QUICK_RESPONSE_FILTER_OPERATOR: &str = "PREFIX";
const QUICK_RESPONSE_QUERY_OPERATOR: &str = "CONTAINS";
const ORDER: &str = "ASC";

/// One wire answer, reduced to what a client branches on, plus the raw bytes: the rule is
/// partly about what the answer does NOT carry, which is asserted over the whole response.
#[derive(Debug)]
struct Reply {
    status: u16,
    /// The `x-amzn-errortype` header a client resolves the error shape from, falling back to
    /// the body's own `__type` member.
    code: String,
    body: Value,
    text: String,
}

impl Reply {
    fn message(&self) -> String {
        self.body
            .pointer("/message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn string(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// An emulator with this service mounted on a fresh engine, driven in-process through the
/// production router.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signatures are not what this suite is about; the router still routes by the SigV4
        // credential scope each request below carries.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn send(&self, method: &str, uri: &str, body: Option<&Value>) -> Reply {
        let authorization = format!(
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20260101/{REGION}/{SIGNING_NAME}/aws4_request, \
             SignedHeaders=host, Signature=not-verified-in-this-suite"
        );
        let builder = http::Request::builder()
            .method(method)
            .uri(format!("https://{ENDPOINT_HOST}{uri}"))
            .header("host", ENDPOINT_HOST)
            .header("authorization", authorization);
        let request = match body {
            Some(value) => builder
                .header("content-type", "application/json")
                .body(Bytes::from(
                    serde_json::to_vec(value).expect("serialize the request body"),
                ))
                .expect("build a request with a JSON body"),
            None => builder.body(Bytes::new()).expect("build a bodyless request"),
        };
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let header = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let bytes = response.into_body();
        let text = String::from_utf8_lossy(&bytes).to_string();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let code = if header.is_empty() {
            body.pointer("/__type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        } else {
            header
        };
        Reply {
            status,
            code,
            body,
            text,
        }
    }

    /// A knowledge base of type `kind`, as its create persisted it.
    async fn knowledge_base(&self, name: &str, kind: &str) -> String {
        let reply = self
            .send(
                "POST",
                "/knowledgeBases",
                Some(&json!({ "name": name, "knowledgeBaseType": kind })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"CreateKnowledgeBase {name:?}\": expected HTTP 200, got {} ({})",
            reply.status, reply.body
        );
        reply.string("/knowledgeBase/knowledgeBaseId")
    }
}

/// One element of a `SearchContent` search expression.
fn filter(field: &str, operator: &str, value: &str) -> Value {
    json!({ "field": field, "operator": operator, "value": value })
}

/// A `SearchContent` body carrying `filters`.
fn search_content(filters: Vec<Value>) -> Value {
    json!({ "searchExpression": { "filters": filters } })
}

/// The one element every row builds around when the element is not the one under test: a
/// filter the model admits whole.
fn admitted_filter() -> Value {
    filter(FIELD_NAME, OPERATOR_EQUALS, "a stored content")
}

/// `POST /knowledgeBases/{knowledgeBaseId}/search`, with `query` appended verbatim
/// (`smithy_query(query="operation",operation="SearchContent")`).
fn search_content_uri(label: &str, query: &str) -> String {
    format!("/knowledgeBases/{label}/search{query}")
}

/// `POST /knowledgeBases/{knowledgeBaseId}/search/quickResponses`, the other search
/// expression of this model (`smithy_query(query="operation",operation="SearchQuickResponses")`).
fn search_quick_responses_uri(label: &str) -> String {
    format!("/knowledgeBases/{label}/search/quickResponses")
}

/// One row of the refusal table: the case, the request, and the strings the answer must carry
/// NONE of — the token the request submitted, the member path it sat at, and the admissible
/// set.
struct Row {
    case: &'static str,
    uri: String,
    body: Value,
    unstated: Vec<String>,
}

/// The fragments of a constraint clause no refusal of a BODY states, whichever member was
/// rejected: AWS's envelope, its requirement half, and the collection step the framework's
/// own walk spells a member inside a list with.
const NO_CLAUSE: &[&str] = &[
    "validation error detected",
    "failed to satisfy constraint",
    ".member",
];

/// Assert every row: HTTP 400 with the error type the layer ahead of the handlers states, its
/// one fixed sentence, and nothing of the request anywhere in the response.
async fn assert_refused_by_the_body_layer(emulator: &Emulator, rows: Vec<Row>) {
    for row in rows {
        let reply = emulator.send("POST", &row.uri, Some(&row.body)).await;
        assert_eq!(
            (reply.status, reply.code.as_str()),
            (400, BAD_REQUEST),
            "case {:?}: expected HTTP 400 {BAD_REQUEST:?}, got {} {:?} ({})",
            row.case,
            reply.status,
            reply.code,
            reply.text
        );
        let message = reply.message();
        assert_eq!(
            message, INVALID_REQUEST_BODY,
            "case {:?}: expected the one fixed sentence {INVALID_REQUEST_BODY:?}, got {message:?}",
            row.case
        );
        for fragment in row.unstated.iter().map(String::as_str).chain(
            NO_CLAUSE.iter().copied(),
        ) {
            assert!(
                !reply.text.contains(fragment),
                "case {:?}: the body refusal states nothing of the request, got {fragment:?} \
                 in {:?}",
                row.case,
                reply.text
            );
        }
    }
}

#[tokio::test]
async fn an_out_of_set_token_in_a_search_expression_is_refused_by_the_layer_ahead_of_the_handlers()
{
    let emulator = Emulator::new();

    // A token carrying the error envelope's own metacharacters: a refusal that states nothing
    // of the request cannot be made to carry them either.
    let envelope_metacharacters = "\"}, \"__type\": \"Spoofed\", \"x\": \"";
    let rows = vec![
        Row {
            case: "a filter field outside FilterField, as the only element of the list",
            uri: search_content_uri(ID, ""),
            body: search_content(vec![filter("TITLE", OPERATOR_EQUALS, "x")]),
            unstated: vec!["TITLE".to_string(), "field".to_string()],
        },
        Row {
            case: "a filter field outside FilterField in the SECOND element, after one the \
                   model admits",
            uri: search_content_uri(ID, ""),
            body: search_content(vec![
                admitted_filter(),
                filter("TITLE", OPERATOR_EQUALS, "x"),
            ]),
            // Neither the element's position in the list nor the path it sat at is stated,
            // which is what a refusal produced by the layer ahead of the handlers cannot know
            // and the service's own constraint renderer would spell.
            unstated: vec![
                "TITLE".to_string(),
                "filters".to_string(),
                "searchExpression".to_string(),
            ],
        },
        Row {
            case: "a filter operator outside FilterOperator in the THIRD element of three",
            uri: search_content_uri(ID, ""),
            body: search_content(vec![
                admitted_filter(),
                filter(FIELD_NAME, OPERATOR_EQUALS, "another stored content"),
                filter(FIELD_NAME, "CONTAINS", "x"),
            ]),
            unstated: vec!["CONTAINS".to_string(), "operator".to_string()],
        },
        Row {
            case: "a declared FilterField value in the wrong case",
            uri: search_content_uri(ID, ""),
            body: search_content(vec![filter("name", OPERATOR_EQUALS, "x")]),
            unstated: vec!["'name'".to_string()],
        },
        Row {
            case: "an empty filter field, a token no enumerated type declares",
            uri: search_content_uri(ID, ""),
            body: search_content(vec![filter("", OPERATOR_EQUALS, "x")]),
            unstated: vec!["field".to_string()],
        },
        Row {
            case: "both enumerated members of one element outside their sets",
            uri: search_content_uri(ID, ""),
            body: search_content(vec![filter("TITLE", "CONTAINS", "x")]),
            unstated: vec![
                "TITLE".to_string(),
                "CONTAINS".to_string(),
                "2 validation errors".to_string(),
            ],
        },
        Row {
            case: "out-of-set tokens in two DIFFERENT elements of the list",
            uri: search_content_uri(ID, ""),
            body: search_content(vec![
                filter("TITLE", OPERATOR_EQUALS, "x"),
                filter(FIELD_NAME, "PREFIX", "y"),
            ]),
            unstated: vec!["TITLE".to_string(), "PREFIX".to_string()],
        },
        Row {
            case: "a filter field carrying the error envelope's own metacharacters",
            uri: search_content_uri(ID, ""),
            body: search_content(vec![filter(
                envelope_metacharacters,
                OPERATOR_EQUALS,
                "x",
            )]),
            unstated: vec!["Spoofed".to_string()],
        },
        Row {
            case: "a filter value under the NonEmptyString minimum, the sister class the same \
                   layer answers for",
            uri: search_content_uri(ID, ""),
            // `Filter$value` targets `NonEmptyString`, `len 1..4096`
            // (`smithy_query(query="shape",shape="Filter")`), and carries no `@pattern`, so
            // an empty value breaks that bound and nothing else.
            body: search_content(vec![filter(FIELD_NAME, OPERATOR_EQUALS, "")]),
            unstated: vec!["value".to_string(), "4096".to_string()],
        },
        Row {
            // The body is what this layer stands in front of: it is read before anything
            // validates a value the request carried in its URI, so a request breaking a rule
            // on each side is answered as the body rejection.
            case: "a filter field outside FilterField together with a maxResults outside its \
                   range",
            uri: search_content_uri(ID, &format!("?maxResults={}", MAX_RESULTS_MAX + 1)),
            body: search_content(vec![filter("TITLE", OPERATOR_EQUALS, "x")]),
            unstated: vec![
                "TITLE".to_string(),
                "maxResults".to_string(),
                MAX_RESULTS_MAX.to_string(),
            ],
        },
        Row {
            case: "SearchQuickResponses with a filters operator outside its two-value set",
            uri: search_quick_responses_uri(ID),
            body: json!({
                "searchExpression": {
                    "filters": [{
                        "name": "name",
                        "values": ["a quick response"],
                        "operator": "CONTAINS",
                    }],
                }
            }),
            unstated: vec![
                "CONTAINS".to_string(),
                QUICK_RESPONSE_FILTER_OPERATOR.to_string(),
            ],
        },
        Row {
            // The rejected token is a value of ANOTHER enumerated type of the same request
            // (`QuickResponseFilterOperator` declares it), which the type this member targets
            // binds no value for: what admits a token is the type the member targets.
            case: "SearchQuickResponses with a queries operator outside its own set in the \
                   SECOND element",
            uri: search_quick_responses_uri(ID),
            body: json!({
                "searchExpression": {
                    "queries": [
                        {
                            "name": "content",
                            "values": ["a phrase"],
                            "operator": QUICK_RESPONSE_QUERY_OPERATOR,
                        },
                        {
                            "name": "name",
                            "values": ["a quick response"],
                            "operator": "EQUALS",
                        },
                    ],
                }
            }),
            unstated: vec![
                "queries".to_string(),
                QUICK_RESPONSE_QUERY_OPERATOR.to_string(),
            ],
        },
        Row {
            case: "SearchQuickResponses with an orderOnField order outside Order, nested in a \
                   structure rather than in a list",
            uri: search_quick_responses_uri(ID),
            body: json!({
                "searchExpression": {
                    "orderOnField": { "name": "name", "order": "ASCENDING" },
                }
            }),
            unstated: vec!["ASCENDING".to_string(), ORDER.to_string()],
        },
    ];

    assert_refused_by_the_body_layer(&emulator, rows).await;
}

/// The other half of the rule: a value this operation carries OUTSIDE its body, and a member
/// it leaves out, are refused by the SERVICE itself — the modelled `ValidationException` with
/// AWS's constraint-violation sentence, which names the member the value sat at.
///
/// The rows differ along which bound is broken (a `@pattern`, both ends of a `@range`, a
/// `@length` maximum), where the value travelled (a path label and the query string) and the
/// class (a broken bound and an absent `@required` member).
#[tokio::test]
async fn a_value_outside_the_body_keeps_the_modelled_validation_error() {
    let emulator = Emulator::new();
    let over_long_token = "t".repeat(NEXT_TOKEN_MAX + 1);

    // (case, uri, body, the member the clause names)
    let rows: Vec<(&str, String, Value, &str)> = vec![
        (
            "a knowledgeBaseId path label outside the UuidOrArn pattern",
            search_content_uri("not-a-uuid-at-all", ""),
            search_content(vec![admitted_filter()]),
            "knowledgeBaseId",
        ),
        (
            "a maxResults one past the modelled maximum",
            search_content_uri(ID, &format!("?maxResults={}", MAX_RESULTS_MAX + 1)),
            search_content(vec![admitted_filter()]),
            "maxResults",
        ),
        (
            "a maxResults one below the modelled minimum",
            search_content_uri(ID, &format!("?maxResults={}", MAX_RESULTS_MIN - 1)),
            search_content(vec![admitted_filter()]),
            "maxResults",
        ),
        (
            "a nextToken one character past its modelled maximum",
            search_content_uri(ID, &format!("?nextToken={over_long_token}")),
            search_content(vec![admitted_filter()]),
            "nextToken",
        ),
        (
            "the required searchExpression absent",
            search_content_uri(ID, ""),
            json!({}),
            "searchExpression",
        ),
    ];

    for (case, uri, body, member) in rows {
        let reply = emulator.send("POST", &uri, Some(&body)).await;
        assert_eq!(
            (reply.status, reply.code.as_str()),
            (400, VALIDATION),
            "case {case:?}: expected HTTP 400 {VALIDATION:?}, got {} {:?} ({})",
            reply.status,
            reply.code,
            reply.text
        );
        let message = reply.message();
        assert!(
            message.contains("validation error detected")
                && message.contains(&format!("at '{member}'")),
            "case {case:?}: expected the constraint clause for {member:?}, got {message:?}"
        );
        assert_ne!(
            message, INVALID_REQUEST_BODY,
            "case {case:?}: a value outside the body is the service's own refusal, got the \
             body layer's sentence {message:?}"
        );
    }
}

/// The control the two tables above hang off: a search expression the schema admits is NOT
/// refused by that layer at all — it reaches the handler, which answers from this store.
#[tokio::test]
async fn a_search_expression_the_schema_admits_reaches_the_handler() {
    let emulator = Emulator::new();
    let knowledge_base_id = emulator
        .knowledge_base("door-control-knowledge-base", "CUSTOM").await;

    // Every element the model admits, at each list size the rows above reject a token at: the
    // door passes the body through and the search answers a page out of the (empty)
    // collection.
    let admitted: Vec<(&str, Vec<Value>)> = vec![
        ("one filter the model admits", vec![admitted_filter()]),
        (
            "two filters the model admits",
            vec![
                admitted_filter(),
                filter(FIELD_NAME, OPERATOR_EQUALS, "another stored content"),
            ],
        ),
    ];
    for (case, filters) in admitted {
        let reply = emulator
            .send(
                "POST",
                &search_content_uri(&knowledge_base_id, ""),
                Some(&search_content(filters)),
            )
            .await;
        assert_eq!(
            (reply.status, reply.code.as_str()),
            (200, ""),
            "case {case:?}: expected the search to be served, got {} {:?} ({})",
            reply.status,
            reply.code,
            reply.text
        );
        assert!(
            reply.body.pointer("/contentSummaries").is_some(),
            "case {case:?}: expected a contentSummaries envelope, got {}",
            reply.body
        );
    }

    // And the handler — not the layer ahead of it — is what answers for the knowledge base
    // the route names: an admissible expression under a label this account holds none under
    // is the modelled not-found rather than any body refusal.
    let reply = emulator
        .send(
            "POST",
            &search_content_uri(ABSENT_UUID, ""),
            Some(&search_content(vec![admitted_filter()])),
        )
        .await;
    let case = "an admissible expression under a knowledge base this account holds none under";
    assert_eq!(
        (reply.status, reply.code.as_str()),
        (404, NOT_FOUND),
        "case {case:?}: expected HTTP 404 {NOT_FOUND:?}, got {} {:?} ({})",
        reply.status,
        reply.code,
        reply.text
    );
}
