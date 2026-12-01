// SPDX-License-Identifier: CC0-1.0

//! The ORDER in which this plane reads a request: what the request has to satisfy on its own
//! shape is decided BEFORE any resource it names is resolved.
//!
//! THE RULES UNDER TEST:
//!
//! * a member combination the service refuses whatever the stores hold earns the modelled
//!   `ValidationException` (HTTP 400) — the status class that tells a client to fix the
//!   REQUEST — even when the resources the request names exist nowhere, so such a request is
//!   never answered with the `ResourceNotFoundException` (404) a client retries elsewhere.
//!   A request breaking none of those rules still resolves its resources, so the same ids
//!   earn the 404;
//! * a value outside a modelled enum's value set is refused with the constraint clause
//!   stating that enum's values in the order this service lists them.
//!
//! The tables span what those rules generalise over: which member combination is wrong
//! (`AgenticRetrieveStream`'s guardrail-beside-a-planner-model, its
//! iteration-against-generation pair, the length of a message's text, a knowledge base named
//! twice; `GetDocumentContent`'s media-beside-a-rendering pair), the operation that carries
//! it, whether the member was sent explicitly or left to the model's own default, and — for
//! the enum clause — which value outside the set was submitted.

use serde_json::{json, Value};

use crate::agent_memory::{Emulator, ACCOUNT_KEY};

/// A knowledge-base identifier of the form the model admits (`^[0-9a-zA-Z]{10}$`) that this
/// emulator holds no knowledge base for: every request below names it, so a refusal that
/// reached resolution would be the 404 for this id.
const ABSENT_KNOWLEDGE_BASE: &str = "KBABSENT01";

/// A second absent identifier, for the row that names two knowledge bases.
const OTHER_ABSENT_KNOWLEDGE_BASE: &str = "KBABSENT02";

/// A data source identifier of the form the model admits (`^[0-9a-zA-Z]+$`, at most ten).
const ABSENT_DATA_SOURCE: &str = "DSABSENT1";

/// A document identifier no data source here holds.
const ABSENT_DOCUMENT: &str = "doc-absent";

/// A media identifier of the form the model admits
/// (`^[a-zA-Z0-9][a-zA-Z0-9-]{35}$`, exactly 36 characters).
const MEDIA_ID: &str = "11111111-2222-4333-8444-555555555555";

/// The sentence this plane states for a knowledge base the build-time plane does not hold,
/// which every row that reaches resolution earns.
fn knowledge_base_not_found(identifier: &str) -> String {
    format!("Knowledge Base with id {identifier} does not exist")
}

/// One `AgenticRetrieveStream` retriever over `knowledge_base_id`.
fn retriever(knowledge_base_id: &str) -> Value {
    json!({ "configuration": { "knowledgeBase": { "knowledgeBaseId": knowledge_base_id } } })
}

/// An `AgenticRetrieveStream` body: one user message carrying `query`, the retrievers
/// `retrievers`, and `extra` merged over the top level.
fn agentic_request(query: &str, retrievers: Value, extra: Value) -> Value {
    let mut body = json!({
        "messages": [{ "role": "user", "content": { "text": query } }],
        "retrievers": retrievers,
        "agenticRetrieveConfiguration": {},
    });
    for (member, value) in extra.as_object().expect("a JSON object") {
        body[member] = value.clone();
    }
    body
}

/// RULE: `AgenticRetrieveStream` decides every request-level rule before it resolves a
/// retriever's knowledge base, so a request that breaks one earns the 400 even against a
/// knowledge base the plane does not hold — and a request that breaks none still earns that
/// knowledge base's 404.
#[tokio::test]
async fn an_agentic_retrieval_request_rule_is_decided_before_the_knowledge_base() {
    /// The guardrail configuration a policy names, in the form the model requires.
    fn guardrail() -> Value {
        json!({
            "bedrockGuardrailConfiguration": { "guardrailId": "abc123", "guardrailVersion": "1" },
        })
    }

    // (case, the body, the status and the whole message the rule requires)
    let rows: Vec<(&str, Value, u16, String)> = vec![
        (
            "a guardrail beside the model the service selects, named explicitly",
            agentic_request(
                "launch code",
                json!([retriever(ABSENT_KNOWLEDGE_BASE)]),
                json!({
                    "agenticRetrieveConfiguration": { "foundationModelType": "MANAGED" },
                    "policyConfiguration": guardrail(),
                }),
            ),
            400,
            "Guardrail is only supported when foundationModelType is CUSTOM.".to_string(),
        ),
        (
            "a guardrail beside the foundationModelType the model defaults to",
            agentic_request(
                "launch code",
                json!([retriever(ABSENT_KNOWLEDGE_BASE)]),
                json!({ "policyConfiguration": guardrail() }),
            ),
            400,
            "Guardrail is only supported when foundationModelType is CUSTOM.".to_string(),
        ),
        (
            "no iteration allowed while a response is asked for explicitly",
            agentic_request(
                "launch code",
                json!([retriever(ABSENT_KNOWLEDGE_BASE)]),
                json!({
                    "agenticRetrieveConfiguration": { "maxAgentIteration": 0 },
                    "generateResponse": true,
                }),
            ),
            400,
            "generateResponse must be false when maxAgentIteration is 0, because generating \
             a response requires at least one LLM call."
                .to_string(),
        ),
        (
            "no iteration allowed while generateResponse is left to its default",
            agentic_request(
                "launch code",
                json!([retriever(ABSENT_KNOWLEDGE_BASE)]),
                json!({ "agenticRetrieveConfiguration": { "maxAgentIteration": 0 } }),
            ),
            400,
            "generateResponse must be false when maxAgentIteration is 0, because generating \
             a response requires at least one LLM call."
                .to_string(),
        ),
        (
            "a message carrying one character more text than the service admits",
            agentic_request(
                &"q".repeat(10_001),
                json!([retriever(ABSENT_KNOWLEDGE_BASE)]),
                json!({}),
            ),
            400,
            "Message content text must not exceed 10000 characters.".to_string(),
        ),
        (
            "a message far past that bound",
            agentic_request(
                &"word ".repeat(4_000),
                json!([retriever(ABSENT_KNOWLEDGE_BASE)]),
                json!({}),
            ),
            400,
            "Message content text must not exceed 10000 characters.".to_string(),
        ),
        (
            "an earlier message past the bound, with a short query after it",
            json!({
                "messages": [
                    { "role": "user", "content": { "text": "x".repeat(10_400) } },
                    { "role": "assistant", "content": { "text": "noted" } },
                    { "role": "user", "content": { "text": "launch code" } },
                ],
                "retrievers": [retriever(ABSENT_KNOWLEDGE_BASE)],
                "agenticRetrieveConfiguration": {},
            }),
            400,
            "Message content text must not exceed 10000 characters.".to_string(),
        ),
        (
            "one knowledge base named by two retrievers",
            agentic_request(
                "launch code",
                json!([
                    retriever(ABSENT_KNOWLEDGE_BASE),
                    retriever(ABSENT_KNOWLEDGE_BASE),
                ]),
                json!({}),
            ),
            400,
            "Duplicate knowledge base ID found.".to_string(),
        ),
        (
            "one knowledge base named three times among four retrievers",
            agentic_request(
                "launch code",
                json!([
                    retriever(ABSENT_KNOWLEDGE_BASE),
                    retriever(OTHER_ABSENT_KNOWLEDGE_BASE),
                    retriever(ABSENT_KNOWLEDGE_BASE),
                    retriever(ABSENT_KNOWLEDGE_BASE),
                ]),
                json!({}),
            ),
            400,
            "Duplicate knowledge base ID found.".to_string(),
        ),
        (
            // The contrast row: nothing about this request is wrong, so the knowledge base
            // IS resolved and answers for itself.
            "a request that breaks none of those rules",
            agentic_request(
                "launch code",
                json!([retriever(ABSENT_KNOWLEDGE_BASE)]),
                json!({}),
            ),
            404,
            knowledge_base_not_found(ABSENT_KNOWLEDGE_BASE),
        ),
        (
            "two distinct knowledge bases, neither of them held",
            agentic_request(
                "launch code",
                json!([
                    retriever(ABSENT_KNOWLEDGE_BASE),
                    retriever(OTHER_ABSENT_KNOWLEDGE_BASE),
                ]),
                json!({}),
            ),
            404,
            knowledge_base_not_found(ABSENT_KNOWLEDGE_BASE),
        ),
    ];

    let emulator = Emulator::new();
    for (case, body, status, message) in rows {
        let reply = emulator
            .bedrock(ACCOUNT_KEY, "POST", "/agenticRetrieveStream", Some(body))
            .await;
        assert_eq!(
            reply.status, status,
            "case {case:?}: expected {status}, got {} {:?}",
            reply.status,
            reply.json(case)
        );
        let expected_code = if status == 400 {
            "ValidationException"
        } else {
            "ResourceNotFoundException"
        };
        assert_eq!(
            reply.error_code(case),
            expected_code,
            "case {case:?}: expected {expected_code}, got {:?}",
            reply.json(case)
        );
        assert_eq!(
            reply.message(case),
            message,
            "case {case:?}: expected the service's sentence for this class, got {:?}",
            reply.message(case)
        );
    }
}

/// RULE: `GetDocumentContent` decides the pair `mediaId` and `outputFormat` — a request
/// naming an image may ask for no rendering of it but the one it was ingested in — before it
/// resolves the knowledge base, the data source or the document, and states that refusal in
/// the service's own sentence for the pair. A request whose pair is admissible resolves those
/// resources and earns their 404.
#[tokio::test]
async fn a_document_read_decides_the_media_pair_before_resolving_the_document() {
    // (case, the request body, the status and the whole message the rule requires)
    let rows: Vec<(&str, Value, u16, String)> = vec![
        (
            "a media id beside the other rendering the model declares",
            json!({ "mediaId": MEDIA_ID, "outputFormat": "EXTRACTED" }),
            400,
            "OutputFormat EXTRACTED cannot be used when mediaId is supplied".to_string(),
        ),
        (
            // The pair's rule is about the PRESENCE of a media id beside a rendering other
            // than the ingested one, so it holds for every media id of the modelled form.
            "another media id beside that rendering",
            json!({
                "mediaId": "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
                "outputFormat": "EXTRACTED",
            }),
            400,
            "OutputFormat EXTRACTED cannot be used when mediaId is supplied".to_string(),
        ),
        (
            "a media id beside the rendering the pair admits",
            json!({ "mediaId": MEDIA_ID, "outputFormat": "RAW" }),
            404,
            knowledge_base_not_found(ABSENT_KNOWLEDGE_BASE),
        ),
        (
            "a media id with no rendering asked for",
            json!({ "mediaId": MEDIA_ID }),
            404,
            knowledge_base_not_found(ABSENT_KNOWLEDGE_BASE),
        ),
        (
            "that rendering alone, with no media id",
            json!({ "outputFormat": "EXTRACTED" }),
            404,
            knowledge_base_not_found(ABSENT_KNOWLEDGE_BASE),
        ),
    ];

    let emulator = Emulator::new();
    for (case, body, status, message) in rows {
        let reply = emulator
            .bedrock(
                ACCOUNT_KEY,
                "POST",
                &format!(
                    "/knowledgebases/{ABSENT_KNOWLEDGE_BASE}/datasources/{ABSENT_DATA_SOURCE}\
                     /documents/{ABSENT_DOCUMENT}/content"
                ),
                Some(body),
            )
            .await;
        assert_eq!(
            reply.status, status,
            "case {case:?}: expected {status}, got {} {:?}",
            reply.status,
            reply.json(case)
        );
        assert_eq!(
            reply.message(case),
            message,
            "case {case:?}: expected the service's sentence for this class, got {:?}",
            reply.message(case)
        );
    }
}

/// RULE: a value outside a modelled enum's value set is refused with the constraint clause,
/// which lists that enum's values in the order this service states them —
/// `DocumentOutputFormat` as `[EXTRACTED, RAW]`, whichever value was submitted.
#[tokio::test]
async fn the_output_format_value_set_is_stated_in_the_order_this_service_lists_it() {
    /// The whole message a single enum violation earns, in the framework's own envelope.
    fn one_enum_error(value: &str, member: &str, values: &str) -> String {
        format!(
            "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
             constraint: Member must satisfy enum value set: [{values}]"
        )
    }

    // The value set is `DocumentOutputFormat`'s own
    // (`smithy_query(query="shape",shape="DocumentOutputFormat")` -> RAW, EXTRACTED), listed
    // in the order this service's refusals state it.
    const STATED_VALUE_SET: &str = "EXTRACTED, RAW";

    // Each row is a value outside the set: a format of another service, a modelled value in
    // the wrong case, a value of the sibling enum, and an empty one.
    let rows = ["MARKDOWN", "raw", "TEXT", "", "extracted"];

    let emulator = Emulator::new();
    for value in rows {
        let reply = emulator
            .bedrock(
                ACCOUNT_KEY,
                "POST",
                &format!(
                    "/knowledgebases/{ABSENT_KNOWLEDGE_BASE}/datasources/{ABSENT_DATA_SOURCE}\
                     /documents/{ABSENT_DOCUMENT}/content"
                ),
                Some(json!({ "outputFormat": value })),
            )
            .await;
        assert_eq!(
            reply.status,
            400,
            "case {value:?}: expected 400, got {} {:?}",
            reply.status,
            reply.json(value)
        );
        assert_eq!(
            reply.error_code(value),
            "ValidationException",
            "case {value:?}: expected ValidationException, got {:?}",
            reply.json(value)
        );
        assert_eq!(
            reply.message(value),
            one_enum_error(value, "outputFormat", STATED_VALUE_SET),
            "case {value:?}: expected the constraint clause stating the set in this \
             service's order, got {:?}",
            reply.message(value)
        );
    }
}
