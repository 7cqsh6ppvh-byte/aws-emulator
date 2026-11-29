// SPDX-License-Identifier: CC0-1.0

//! How this endpoint refuses a request that breaks a constraint its model declares, over
//! the wire, for requests signed for the `wisdom` endpoint identity this model serves.
//!
//! The rules under test:
//!
//! * a value a modelled enumeration does not declare is refused by the validating walk,
//!   before any handler runs, with HTTP 400, the modelled error code `ValidationException`
//!   and AWS's constraint-violation sentence — the violation count, the value the request
//!   submitted, the member path it sat at and the admissible value set — for every
//!   operation and every enum member, with the set listed in sorted order;
//! * a value outside a modelled `@length` bound is refused there too, with the same code
//!   and the same envelope, stating the bound it broke;
//! * every other refusal class is the same code with the sentence AWS words it with: a
//!   value outside a `@pattern`, an absent `@required` member, a value outside a `@range`,
//!   and a `@length` refusal of a value that travelled in the query string rather than in
//!   the body.
//!
//! `ValidationException` is the one code: it is what every operation of this model declares
//! for input it will not accept (`smithy_query(query="operation",
//! operation="CreateAssistant")` gives `AccessDeniedException`, `ConflictException`,
//! `ServiceQuotaExceededException`, `ValidationException`), and no operation of this model —
//! nor of the legacy Amazon Connect Wisdom view of the same endpoint — declares any other
//! error for a constraint violation.
//!
//! The tables' rows differ along what each rule generalises over: which enumeration or
//! bound is violated (one-value, multi-value, and one only this model declares; a maximum
//! and a minimum), where the member sits (the request's top level or nested inside a
//! structure or a union), whether the operation is implemented or still scaffolded, the
//! FORM of the rejected value (unknown token, a declared value in the wrong case, a value
//! carrying the error envelope's own metacharacters), how many constraints one request
//! breaks, and — as controls — a body the schema admits and every other constraint class.
//!
//! Every assertion goes over the wire through the same [`MultiServiceRouter`] the
//! production emulator mounts, signed for `wisdom`: this model is the view of that endpoint
//! the router dispatches its traffic to (see `src/service.rs`'s `claims_endpoint_traffic`),
//! so these are the answers a `wisdom` SDK client gets.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request here is signed for.
const REGION: &str = "us-west-2";

/// The endpoint identity both models of this endpoint publish, and which this model
/// serves: `smithy_query(query="service_info")` gives sigv4Name/arnNamespace `wisdom` and
/// the endpoint templates `https://wisdom.{Region}.{dnsSuffix}`.
const SIGNING_NAME: &str = "wisdom";

/// An example `UuidOrArn` path label: the form every id label in this model takes.
const ID: &str = "11111111-1111-1111-1111-111111111111";

/// The published bounds this suite's rows sit on: `Name` is `len 1..255`, `maxResults` is
/// `range 1..100` and `ListKnowledgeBases`' `nextToken` is `len 1..4096`
/// (`smithy_query(query="operation",operation="CreateAssistant,ListAssistants,ListKnowledgeBases")`).
const NAME_MAX: usize = 255;
/// `CreateQuickResponse`'s own `name` bound, which is NOT `Name`'s:
/// `QuickResponseName` is `len 1..100`
/// (`smithy_query(query="operation",operation="CreateQuickResponse")`).
const QUICK_RESPONSE_NAME_MAX: usize = 100;
const MAX_RESULTS_MIN: i64 = 1;
const MAX_RESULTS_MAX: i64 = 100;
const NEXT_TOKEN_MAX: usize = 4096;

/// The error code every constraint class of this model is refused with — the one its
/// operations declare for input they will not accept.
const VALIDATION: &str = "ValidationException";

/// One expectation row: case, method, URI, JSON body, and every fragment the refusal's
/// message has to carry.
type RefusalRow = (
    &'static str,
    &'static str,
    String,
    Option<Value>,
    Vec<String>,
);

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

/// The status, the restJson1 `__type` error code (empty on a success) and the parsed body
/// of one call through the router.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, String, Value) {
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
    (status, code, parsed)
}

/// Assert every row of a table: HTTP 400 with the modelled code, and a message carrying
/// each fragment the row names.
async fn assert_refused(router: &MultiServiceRouter, rows: Vec<RefusalRow>) {
    for (case, method, uri, body, fragments) in rows {
        let (status, code, parsed) = call(router, method, &uri, body.as_ref()).await;
        assert_eq!(
            (status, code.as_str()),
            (400, VALIDATION),
            "case {case:?}: expected HTTP 400 {VALIDATION:?}, got {status} {code:?} ({parsed})"
        );
        let message = parsed
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        for fragment in &fragments {
            assert!(
                message.contains(fragment.as_str()),
                "case {case:?}: expected the refusal to state {fragment:?}, got {message:?}"
            );
        }
    }
}

/// The clause a refusal of a value outside an enumeration states: the value the request
/// submitted, the member path it sat at, and the admissible set in sorted order.
fn enum_clause(value: &str, member: &str, permitted: &str) -> String {
    format!(
        "Value '{value}' at '{member}' failed to satisfy constraint: Member must satisfy \
         enum value set: [{permitted}]"
    )
}

/// The clause a refusal of a value past a `@length` maximum states.
fn max_length_clause(value: &str, member: &str, max: usize) -> String {
    format!(
        "Value '{value}' at '{member}' failed to satisfy constraint: Member must have \
         length less than or equal to {max}"
    )
}

/// The clause a refusal of a value under a `@length` minimum states.
fn min_length_clause(value: &str, member: &str, min: usize) -> String {
    format!(
        "Value '{value}' at '{member}' failed to satisfy constraint: Member must have \
         length greater than or equal to {min}"
    )
}

#[tokio::test]
async fn a_value_outside_a_modelled_enum_is_refused_with_the_enum_value_set_clause() {
    let router = router();

    // The value sets are the model's own, from `smithy_query(query="shape", shape=…)`:
    // `AssistantType` [AGENT]; `KnowledgeBaseType` [EXTERNAL, CUSTOM, QUICK_RESPONSES,
    // MESSAGE_TEMPLATES, MANAGED]; `AssociationType` [KNOWLEDGE_BASE,
    // EXTERNAL_BEDROCK_KNOWLEDGE_BASE]; `AIAgentType` [MANUAL_SEARCH,
    // ANSWER_RECOMMENDATION, SELF_SERVICE, EMAIL_RESPONSE, EMAIL_OVERVIEW,
    // EMAIL_GENERATIVE_ANSWER, ORCHESTRATION, NOTE_TAKING, CASE_SUMMARIZATION];
    // `VisibilityStatus` [SAVED, PUBLISHED]; `FilterField` [NAME]; `FilterOperator`
    // [EQUALS]. Each is stated below in the sorted order this endpoint lists a value set
    // in, whatever order the model declares it in.
    let rows: Vec<RefusalRow> = vec![
        (
            "CreateAssistant with a type outside AssistantType (one-value enum)",
            "POST",
            "/assistants".to_string(),
            Some(json!({"name": "enum-row-1", "type": "NOT_A_REAL_ASSISTANT_TYPE"})),
            vec![enum_clause("NOT_A_REAL_ASSISTANT_TYPE", "type", "AGENT")],
        ),
        (
            "CreateAssistant with a declared AssistantType value in the wrong case",
            "POST",
            "/assistants".to_string(),
            Some(json!({"name": "enum-row-2", "type": "agent"})),
            vec![enum_clause("agent", "type", "AGENT")],
        ),
        (
            "CreateKnowledgeBase with a knowledgeBaseType outside KnowledgeBaseType \
             (multi-value enum)",
            "POST",
            "/knowledgeBases".to_string(),
            Some(json!({
                "name": "enum-row-3",
                "knowledgeBaseType": "NOT_A_KNOWLEDGE_BASE_TYPE"
            })),
            vec![enum_clause(
                "NOT_A_KNOWLEDGE_BASE_TYPE",
                "knowledgeBaseType",
                "CUSTOM, EXTERNAL, MANAGED, MESSAGE_TEMPLATES, QUICK_RESPONSES",
            )],
        ),
        (
            "CreateAssistantAssociation (scaffolded) with an associationType outside \
             AssociationType",
            "POST",
            format!("/assistants/{ID}/associations"),
            Some(json!({
                "associationType": "NOT_AN_ASSOCIATION_TYPE",
                "association": {"knowledgeBaseId": ID}
            })),
            vec![enum_clause(
                "NOT_AN_ASSOCIATION_TYPE",
                "associationType",
                "EXTERNAL_BEDROCK_KNOWLEDGE_BASE, KNOWLEDGE_BASE",
            )],
        ),
        (
            "CreateAIAgent (scaffolded) with a type outside AIAgentType — an enum only \
             this model declares",
            "POST",
            format!("/assistants/{ID}/aiagents"),
            Some(json!({
                "name": "enum-row-5",
                "type": "NOT_AN_AI_AGENT_TYPE",
                "visibilityStatus": "SAVED",
                "configuration": {"manualSearchAIAgentConfiguration": {}}
            })),
            vec![enum_clause(
                "NOT_AN_AI_AGENT_TYPE",
                "type",
                "ANSWER_RECOMMENDATION, CASE_SUMMARIZATION, EMAIL_GENERATIVE_ANSWER, \
                 EMAIL_OVERVIEW, EMAIL_RESPONSE, MANUAL_SEARCH, NOTE_TAKING, ORCHESTRATION, \
                 SELF_SERVICE",
            )],
        ),
        (
            "CreateAIAgent (scaffolded) with a visibilityStatus outside VisibilityStatus",
            "POST",
            format!("/assistants/{ID}/aiagents"),
            Some(json!({
                "name": "enum-row-6",
                "type": "MANUAL_SEARCH",
                "visibilityStatus": "NOT_A_VISIBILITY_STATUS",
                "configuration": {"manualSearchAIAgentConfiguration": {}}
            })),
            vec![enum_clause(
                "NOT_A_VISIBILITY_STATUS",
                "visibilityStatus",
                "PUBLISHED, SAVED",
            )],
        ),
        (
            "SearchContent with a nested filter field outside FilterField",
            "POST",
            format!("/knowledgeBases/{ID}/search"),
            Some(json!({
                "searchExpression": {
                    "filters": [
                        {"field": "NOT_A_FILTER_FIELD", "operator": "EQUALS", "value": "x"}
                    ]
                }
            })),
            vec![enum_clause(
                "NOT_A_FILTER_FIELD",
                "searchExpression.filters.1.member.field",
                "NAME",
            )],
        ),
        (
            "SearchContent with a nested filter operator outside FilterOperator",
            "POST",
            format!("/knowledgeBases/{ID}/search"),
            Some(json!({
                "searchExpression": {
                    "filters": [
                        {"field": "NAME", "operator": "NOT_AN_OPERATOR", "value": "x"}
                    ]
                }
            })),
            vec![enum_clause(
                "NOT_AN_OPERATOR",
                "searchExpression.filters.1.member.operator",
                "EQUALS",
            )],
        ),
    ];

    assert_refused(&router, rows).await;
}

/// The other class the validating walk refuses: a BODY value outside a modelled `@length`
/// bound, answered with the same code and the clause stating the bound it broke.
///
/// The rows differ along what the rule generalises over: which bound is broken (a maximum
/// and a minimum), the member's position (the request's top level, and nested inside a
/// union and a structure), and the operation (implemented and still scaffolded).
#[tokio::test]
async fn a_body_value_outside_a_modelled_length_bound_is_refused_with_the_length_clause() {
    let router = router();

    // The bounds are the model's own
    // (`smithy_query(query="operation",operation="CreateAssistant,CreateKnowledgeBase,CreateSession")`:
    // `Name` and `Description` are `len 1..255`, `ClientToken` is `len 1..4096`;
    // `smithy_query(query="shape",shape="AppIntegrationsConfiguration")`:
    // `appIntegrationArn` is `len 1..2048`).
    let over_long_name = "x".repeat(NAME_MAX + 1);
    let over_long_quick_response_name = "x".repeat(QUICK_RESPONSE_NAME_MAX + 1);
    let rows: Vec<RefusalRow> = vec![
        (
            "CreateAssistant with a name one character past the Name maximum",
            "POST",
            "/assistants".to_string(),
            Some(json!({"name": over_long_name.clone(), "type": "AGENT"})),
            vec![max_length_clause(&over_long_name, "name", NAME_MAX)],
        ),
        (
            "CreateAssistant with a name under the Name minimum",
            "POST",
            "/assistants".to_string(),
            Some(json!({"name": "", "type": "AGENT"})),
            vec![min_length_clause("", "name", 1)],
        ),
        (
            "CreateKnowledgeBase with a description under the Description minimum",
            "POST",
            "/knowledgeBases".to_string(),
            Some(json!({
                "name": "length-row-3",
                "knowledgeBaseType": "CUSTOM",
                "description": ""
            })),
            vec![min_length_clause("", "description", 1)],
        ),
        (
            "CreateKnowledgeBase with a nested appIntegrationArn under its minimum",
            "POST",
            "/knowledgeBases".to_string(),
            Some(json!({
                "name": "length-row-4",
                "knowledgeBaseType": "EXTERNAL",
                "sourceConfiguration": {"appIntegrations": {"appIntegrationArn": ""}}
            })),
            vec![min_length_clause(
                "",
                "sourceConfiguration.appIntegrations.appIntegrationArn",
                1,
            )],
        ),
        (
            "CreateSession (implemented) with a clientToken under the ClientToken minimum",
            "POST",
            format!("/assistants/{ID}/sessions"),
            Some(json!({"name": "length-row-5", "clientToken": ""})),
            vec![min_length_clause("", "clientToken", 1)],
        ),
        (
            "CreateQuickResponse (scaffolded) with a name past its own Name maximum",
            "POST",
            format!("/knowledgeBases/{ID}/quickResponses"),
            Some(json!({
                "name": over_long_quick_response_name.clone(),
                "content": {"content": "hello"}
            })),
            vec![max_length_clause(
                &over_long_quick_response_name,
                "name",
                QUICK_RESPONSE_NAME_MAX,
            )],
        ),
    ];

    assert_refused(&router, rows).await;
}

/// RULE: the refused value travels back only as the clause's quoted value half — it cannot
/// forge the error envelope around it — and a request breaking SEVERAL constraints is
/// stated as that many validation errors, one clause each.
#[tokio::test]
async fn a_refused_value_cannot_forge_the_error_envelope() {
    let router = router();

    // A value carrying the error envelope's own metacharacters comes back as a well-formed
    // JSON body whose code is still the modelled one.
    let spoof = "\"}, \"__type\": \"Spoofed\", \"x\": \"";
    let (status, code, parsed) = call(
        &router,
        "POST",
        "/assistants",
        Some(&json!({"name": "spoof-row-1", "type": spoof})),
    )
    .await;
    let case = "CreateAssistant with a type that carries JSON envelope metacharacters";
    assert_eq!(
        (status, code.as_str()),
        (400, VALIDATION),
        "case {case:?}: expected HTTP 400 {VALIDATION:?}, got {status} {code:?} ({parsed})"
    );
    assert_eq!(
        parsed.get("message").and_then(Value::as_str),
        Some(
            format!(
                "1 validation error detected: {}",
                enum_clause(spoof, "type", "AGENT")
            )
            .as_str()
        ),
        "case {case:?}: the refused value must travel only as the clause's value half, got \
         {parsed}"
    );

    // An over-long value carrying the same metacharacters is quoted back under the
    // framework's own ceiling on how much of one value a message states, so the request
    // cannot choose the response's length either.
    let long_spoof = spoof.repeat(NAME_MAX);
    let (status, code, parsed) = call(
        &router,
        "POST",
        "/assistants",
        Some(&json!({"name": long_spoof.clone(), "type": "AGENT"})),
    )
    .await;
    let case = "CreateAssistant with an over-long name carrying JSON envelope metacharacters";
    assert_eq!(
        (status, code.as_str()),
        (400, VALIDATION),
        "case {case:?}: expected HTTP 400 {VALIDATION:?}, got {status} {code:?} ({parsed})"
    );
    let message = parsed
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        message.contains(&format!(
            "at 'name' failed to satisfy constraint: Member must have length less than or \
             equal to {NAME_MAX}"
        )) && !message.contains(long_spoof.as_str()),
        "case {case:?}: expected the bounded length clause for 'name', got {message:?}"
    );

    // Two constraints broken by one request: two clauses, under the envelope's own plural
    // count, and both of them stated.
    let (status, code, parsed) = call(
        &router,
        "POST",
        "/assistants",
        // `Name`'s pattern is `^[a-zA-Z0-9\s_.,-]+` (anchored at the start only), so `!!!`
        // matches nowhere and the type is outside `AssistantType` as well.
        Some(&json!({"name": "!!!", "type": "NOT_A_REAL_ASSISTANT_TYPE"})),
    )
    .await;
    let case = "CreateAssistant breaking BOTH the enum and the Name pattern";
    assert_eq!(
        (status, code.as_str()),
        (400, VALIDATION),
        "case {case:?}: expected HTTP 400 {VALIDATION:?}, got {status} {code:?} ({parsed})"
    );
    let message = parsed
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    for fragment in [
        "2 validation errors detected: ",
        enum_clause("NOT_A_REAL_ASSISTANT_TYPE", "type", "AGENT").as_str(),
        "at 'name' failed to satisfy constraint: Member must satisfy regular expression \
         pattern: ",
    ] {
        assert!(
            message.contains(fragment),
            "case {case:?}: expected the refusal to state {fragment:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn every_other_constraint_class_keeps_the_modelled_error() {
    let router = router();

    // (case, method, uri, body, expected error code) — the controls for the rules above: a
    // body the schema admits is not refused at all, and every other refusal class — a
    // `@pattern`, an absent `@required` member, a `@range`, and a `@length` refusal of a
    // value that travelled in the query string — carries the same modelled code.
    let rows: Vec<(&str, &str, String, Option<Value>, &str)> = vec![
        (
            "CreateAssistant with the AssistantType value the model declares",
            "POST",
            "/assistants".to_string(),
            Some(json!({"name": "control-row-1", "type": "AGENT"})),
            "",
        ),
        (
            "CreateKnowledgeBase with a KnowledgeBaseType value the model declares",
            "POST",
            "/knowledgeBases".to_string(),
            Some(json!({"name": "control-row-2", "knowledgeBaseType": "CUSTOM"})),
            "",
        ),
        (
            "CreateAssistant with a name outside the modelled Name pattern",
            "POST",
            "/assistants".to_string(),
            // `Name`'s pattern is `^[a-zA-Z0-9\s_.,-]+` (anchored at the start only), so a
            // name is refused on its FIRST character: `!!!` matches nowhere.
            Some(json!({"name": "!!!", "type": "AGENT"})),
            VALIDATION,
        ),
        (
            "CreateAssistant with the required name absent",
            "POST",
            "/assistants".to_string(),
            Some(json!({"type": "AGENT"})),
            VALIDATION,
        ),
        (
            "CreateKnowledgeBase with the required knowledgeBaseType absent",
            "POST",
            "/knowledgeBases".to_string(),
            Some(json!({"name": "control-row-5"})),
            VALIDATION,
        ),
        (
            "GetAssistant with a path label outside the modelled UuidOrArn pattern",
            "GET",
            "/assistants/not-a-uuid-at-all".to_string(),
            None,
            VALIDATION,
        ),
        (
            "GetKnowledgeBase with a path label outside the modelled UuidOrArn pattern",
            "GET",
            "/knowledgeBases/not-a-uuid-at-all".to_string(),
            None,
            VALIDATION,
        ),
        (
            "ListAssistants with a maxResults one past the modelled range",
            "GET",
            format!("/assistants?maxResults={}", MAX_RESULTS_MAX + 1),
            None,
            VALIDATION,
        ),
        (
            "ListKnowledgeBases with a maxResults one below the modelled range",
            "GET",
            format!("/knowledgeBases?maxResults={}", MAX_RESULTS_MIN - 1),
            None,
            VALIDATION,
        ),
        (
            // A `@length` refusal of a value that travelled in the query string
            // (`nextToken` is `@httpQuery` on this operation, `len 1..4096`) rather than in
            // the body: the member path and the requirement are the model's either way.
            "ListKnowledgeBases with a nextToken past its modelled maximum",
            "GET",
            format!("/knowledgeBases?nextToken={}", "t".repeat(NEXT_TOKEN_MAX + 1)),
            None,
            VALIDATION,
        ),
    ];

    for (case, method, uri, body, expected_code) in rows {
        let (status, code, parsed) = call(&router, method, &uri, body.as_ref()).await;
        assert_eq!(
            code, expected_code,
            "case {case:?}: expected the error code {expected_code:?}, got HTTP {status} \
             {code:?} ({parsed})"
        );
    }
}

#[tokio::test]
async fn a_wisdom_signed_request_is_served_by_this_view_and_reads_back() {
    let router = router();

    // The same signing name both models of this endpoint declare reaches an operation here
    // rather than one of the router's own refusals, and what it creates is persisted.
    let (status, code, created) = call(
        &router,
        "POST",
        "/assistants",
        Some(&json!({"name": "round-trip", "type": "AGENT"})),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "case \"CreateAssistant signed for the shared endpoint name\": expected HTTP 200, \
         got {status} {code:?} ({created})"
    );

    let assistant_id = created["assistant"]["assistantId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !assistant_id.is_empty(),
        "case \"CreateAssistant signed for the shared endpoint name\": expected a minted \
         assistantId, got {created}"
    );

    let (status, code, fetched) =
        call(&router, "GET", &format!("/assistants/{assistant_id}"), None).await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "case \"GetAssistant after CreateAssistant\": expected HTTP 200, got {status} \
         {code:?} ({fetched})"
    );
    assert_eq!(
        fetched["assistant"], created["assistant"],
        "case \"GetAssistant after CreateAssistant\": the assistant read back must be the \
         one created, got {} for {}",
        fetched["assistant"], created["assistant"]
    );
}
