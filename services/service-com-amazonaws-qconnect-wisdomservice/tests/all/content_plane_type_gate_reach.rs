// SPDX-License-Identifier: CC0-1.0

//! How far the knowledge-base-type gate of the CONTENT plane reaches, over the wire through
//! the same router the production emulator mounts.
//!
//! The rule under test, asserted over a TABLE of inputs rather than the one request a
//! recording carried: whether a knowledge base serves the content plane follows from its
//! STORED `knowledgeBaseType` alone — the one type whose knowledge bases hold quick
//! responses instead of content serves none of those APIs and is refused HTTP 400
//! `ValidationException` naming that type, every other modelled type serves them — and that
//! decision is taken BEFORE the request's own members are resolved, so neither the content a
//! path names, the page size a listing asks for nor the position a `nextToken` names can
//! change the answer.
//!
//! The rows differ along what the rule generalises over: the knowledge-base type (every
//! modelled value), the reporting operation of the plane that addresses a content by id and
//! the one that enumerates them, the content id the path carries (one nothing was created
//! under and one another knowledge base holds), and the page parameters a listing carries
//! (none, either bound of the modelled page size, and a token minted for another sequence).
//!
//! Everything goes over the wire, so an answer that is not computed from the stored
//! knowledge base cannot pass.

use serde_json::{json, Value};

use super::content_constraint_refusals::{Emulator, Reply, REGION, VALIDATION};

/// Every value of the modelled `KnowledgeBaseType` enum
/// (`smithy_query(query="shape",shape="KnowledgeBaseType")`), so the table spans the whole
/// catalog of types rather than the pair a recording used.
const KNOWLEDGE_BASE_TYPES: [&str; 5] = [
    "CUSTOM",
    "QUICK_RESPONSES",
    "EXTERNAL",
    "MESSAGE_TEMPLATES",
    "MANAGED",
];

/// The one of those types whose knowledge bases hold quick responses rather than content.
const TYPE_QUICK_RESPONSES: &str = "QUICK_RESPONSES";

/// A uuid of the modelled identifier form no create ever mints: a well-formed id that names
/// no resource, so a request carrying it is authorized and answered by the handler.
const ABSENT_UUID: &str = "00000000-0000-0000-0000-000000000000";

/// The code this endpoint reports a missing resource with, and the sentence it words a
/// missing content with — written out here rather than imported from the implementation so
/// the assertions pin the wire text.
const NOT_FOUND: &str = "ResourceNotFoundException";
const MESSAGE_CONTENT_NOT_FOUND: &str = "Content does not exist.";

/// The sentence this endpoint refuses a `nextToken` that names no position in the sequence
/// being read with.
const MESSAGE_NEXT_TOKEN_INVALID: &str = "Invalid parameter";

/// The bounds of the modelled page size of a content listing
/// (`smithy_query(query="operation",operation="ListContents")`: `maxResults` targets
/// `MaxResults`, `range 1..100`).
const MAX_RESULTS_MIN: u32 = 1;
const MAX_RESULTS_MAX: u32 = 100;

/// The sentence this endpoint refuses the content plane of a knowledge base of `kind` with:
/// fixed text apart from the stored type it names.
fn message_content_plane_unsupported(kind: &str) -> String {
    format!("Content APIs are not supported for {kind} knowledge bases")
}

/// The `sourceConfiguration` a knowledge base of `kind` cannot be created without, or `None`
/// for a type whose content lives in the service itself. One union member per source
/// (`smithy_query(query="shape",shape="SourceConfiguration")`: `appIntegrations`,
/// `managedSourceConfiguration`), each carrying the member its own shape marks `@required`.
fn source_configuration(kind: &str) -> Option<Value> {
    match kind {
        "EXTERNAL" => Some(json!({
            "appIntegrations": {
                "appIntegrationArn": format!(
                    "arn:aws:app-integrations:{REGION}:{account}:data-integration/kb-source",
                    account = engine::EMULATOR_ACCOUNT_ID
                )
            }
        })),
        "MANAGED" => Some(json!({
            "managedSourceConfiguration": {
                "webCrawlerConfiguration": {
                    "urlConfiguration": { "seedUrls": [{ "url": "https://example.test/docs" }] }
                }
            }
        })),
        _ => None,
    }
}

/// A knowledge base of `kind` this account holds, by id — the shared helper plus the source
/// configuration the two sourced types need.
async fn knowledge_base_of_type(emulator: &Emulator, name: &str, kind: &str) -> String {
    let mut body = json!({ "name": name, "knowledgeBaseType": kind });
    if let Some(source) = source_configuration(kind) {
        body["sourceConfiguration"] = source;
    }
    let reply = emulator.send("POST", "/knowledgeBases", Some(body)).await;
    assert_eq!(
        reply.status, 200,
        "case \"a {kind} knowledge base {name}\": expected HTTP 200, got {} with {}",
        reply.status, reply.body
    );
    reply.string("/knowledgeBase/knowledgeBaseId")
}

/// Assert one answer is the plane's refusal: the modelled 400, its code, and the one
/// sentence naming the stored type.
fn assert_plane_refusal(case: &str, reply: &Reply, kind: &str) {
    assert_eq!(
        (reply.status, reply.code().as_str()),
        (400, VALIDATION),
        "case {case:?}: expected HTTP 400 {VALIDATION}, got {} {:?} with {}",
        reply.status,
        reply.code(),
        reply.body
    );
    assert_eq!(
        reply.message(),
        message_content_plane_unsupported(kind),
        "case {case:?}: expected the sentence this endpoint words that class with, got {}",
        reply.body
    );
}

/// RULE: whether the content plane is served follows from the knowledge base's STORED type —
/// the type that holds quick responses serves none of its APIs (the modelled 400 naming that
/// type), and every other modelled type serves them, so the reporting operations answer
/// about the content itself.
#[tokio::test]
async fn whether_the_content_plane_is_served_follows_from_the_stored_knowledge_base_type() {
    let emulator = Emulator::new();

    for kind in KNOWLEDGE_BASE_TYPES {
        let knowledge_base = knowledge_base_of_type(
            &emulator,
            &format!("gate-reach-{}", kind.to_lowercase()),
            kind,
        )
        .await;

        let summary = emulator
            .send(
                "GET",
                &format!("/knowledgeBases/{knowledge_base}/contents/{ABSENT_UUID}/summary"),
                None,
            )
            .await;
        let listed = emulator
            .send("GET", &format!("/knowledgeBases/{knowledge_base}/contents"), None)
            .await;

        if kind == TYPE_QUICK_RESPONSES {
            assert_plane_refusal(
                &format!("GetContentSummary on a {kind} knowledge base"),
                &summary,
                kind,
            );
            assert_plane_refusal(
                &format!("ListContents on a {kind} knowledge base"),
                &listed,
                kind,
            );
            continue;
        }

        // A type that DOES hold content: each call is answered about the content the
        // request addressed, so the summary reports the content as missing and the listing
        // reports the page this knowledge base holds — an empty one, it holding none yet.
        let case = format!("GetContentSummary on a {kind} knowledge base");
        assert_eq!(
            (summary.status, summary.code().as_str()),
            (404, NOT_FOUND),
            "case {case:?}: expected HTTP 404 {NOT_FOUND}, got {} {:?} with {}",
            summary.status,
            summary.code(),
            summary.body
        );
        assert_eq!(
            summary.message(),
            MESSAGE_CONTENT_NOT_FOUND,
            "case {case:?}: expected the missing-content sentence, got {}",
            summary.body
        );
        let case = format!("ListContents on a {kind} knowledge base");
        assert_eq!(
            listed.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {}",
            listed.status, listed.body
        );
        assert_eq!(
            listed.body.pointer("/contentSummaries"),
            Some(&json!([])),
            "case {case:?}: expected the page this knowledge base holds, got {}",
            listed.body
        );
    }
}

/// RULE, one level in: the type decides before the request's own members are resolved, so no
/// content id a path carries, page size a listing asks for or `nextToken` it resumes from
/// changes the refusal — and the refusal, being a refusal, leaves every record as it was.
#[tokio::test]
async fn the_content_plane_refusal_precedes_the_content_the_page_and_the_token() {
    let emulator = Emulator::new();
    let custom = emulator
        .knowledge_base("gate-reach-serving", "CUSTOM")
        .await;
    let quick_responses =
        knowledge_base_of_type(&emulator, "gate-reach-gated", TYPE_QUICK_RESPONSES).await;

    // Two contents in the serving knowledge base: one id to address the gated plane with,
    // and enough records for a first page to hand back a token.
    let first_content = emulator.content(&custom, "gate-reach-a", b"a passage").await;
    let second_content = emulator.content(&custom, "gate-reach-b", b"b passage").await;
    let paged = emulator
        .send(
            "GET",
            &format!("/knowledgeBases/{custom}/contents?maxResults={MAX_RESULTS_MIN}"),
            None,
        )
        .await;
    let token = paged.string("/nextToken");
    assert!(
        !token.is_empty(),
        "case \"the first page of the serving knowledge base\": expected a nextToken, got {}",
        paged.body
    );

    // The rows differ along the content the path addresses: a well-formed id nothing was
    // created under, and the id of a content ANOTHER knowledge base holds — which the
    // handler would otherwise have to look up to answer at all.
    for (case, content) in [
        ("a well-formed id nothing was created under", ABSENT_UUID),
        (
            "the id of a content another knowledge base holds",
            first_content.as_str(),
        ),
    ] {
        let reply = emulator
            .send(
                "GET",
                &format!("/knowledgeBases/{quick_responses}/contents/{content}/summary"),
                None,
            )
            .await;
        assert_plane_refusal(
            &format!("GetContentSummary with {case}"),
            &reply,
            TYPE_QUICK_RESPONSES,
        );
    }

    // The rows differ along the page the listing asks for: none, either bound of the
    // modelled page size, and a token minted for ANOTHER sequence — which this listing
    // would otherwise refuse with its own sentence.
    for (case, query) in [
        ("no page parameters", String::new()),
        (
            "the smallest modelled page",
            format!("?maxResults={MAX_RESULTS_MIN}"),
        ),
        (
            "the largest modelled page",
            format!("?maxResults={MAX_RESULTS_MAX}"),
        ),
        (
            "a token minted for another knowledge base's listing",
            format!("?maxResults={MAX_RESULTS_MIN}&nextToken={token}"),
        ),
        (
            "a token this service never minted",
            "?nextToken=not-a-token-this-service-minted".to_string(),
        ),
    ] {
        let reply = emulator
            .send(
                "GET",
                &format!("/knowledgeBases/{quick_responses}/contents{query}"),
                None,
            )
            .await;
        assert_plane_refusal(
            &format!("ListContents with {case}"),
            &reply,
            TYPE_QUICK_RESPONSES,
        );
    }

    // The control, from the other side: on a knowledge base that serves the plane, that
    // same token resumes its own sequence and a token this service never minted is refused
    // with the token's own sentence — which is the refusal the plane's gate preempts above.
    let resumed = emulator
        .send(
            "GET",
            &format!("/knowledgeBases/{custom}/contents?maxResults={MAX_RESULTS_MIN}&nextToken={token}"),
            None,
        )
        .await;
    assert_eq!(
        resumed.status, 200,
        "case \"the second page of the serving knowledge base\": expected HTTP 200, got {} \
         with {}",
        resumed.status, resumed.body
    );
    let refused_token = emulator
        .send(
            "GET",
            &format!("/knowledgeBases/{custom}/contents?nextToken=not-a-token-this-service-minted"),
            None,
        )
        .await;
    assert_eq!(
        (refused_token.status, refused_token.message()),
        (400, MESSAGE_NEXT_TOKEN_INVALID.to_string()),
        "case \"a token this service never minted, on a serving knowledge base\": expected \
         HTTP 400 and the token's own sentence, got {} with {}",
        refused_token.status,
        refused_token.body
    );

    // And the refused calls wrote nothing: the gated knowledge base still reports the type
    // the refusals named, and the serving one still holds both contents in order.
    let described = emulator
        .send("GET", &format!("/knowledgeBases/{quick_responses}"), None)
        .await;
    assert_eq!(
        (
            described.status,
            described.string("/knowledgeBase/knowledgeBaseType")
        ),
        (200, TYPE_QUICK_RESPONSES.to_string()),
        "case \"the gated knowledge base after the refusals\": expected it unchanged, got {} \
         with {}",
        described.status,
        described.body
    );
    let listed = emulator
        .send("GET", &format!("/knowledgeBases/{custom}/contents"), None)
        .await;
    let mut listed_ids: Vec<String> = listed
        .body
        .pointer("/contentSummaries")
        .and_then(Value::as_array)
        .map(|summaries| {
            summaries
                .iter()
                .filter_map(|summary| summary.pointer("/contentId"))
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    listed_ids.sort();
    let mut expected_ids = vec![first_content, second_content];
    expected_ids.sort();
    assert_eq!(
        listed_ids, expected_ids,
        "case \"the serving knowledge base after the refusals\": expected both contents \
         still listed, got {}",
        listed.body
    );
}
