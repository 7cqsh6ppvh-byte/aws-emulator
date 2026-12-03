// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what an operation of this plane that HANDS OUT no pagination token
//! does with one a request carries, over all three such operations — `Rerank`
//! (`POST /rerank`), `Retrieve` (`POST /knowledgebases/{knowledgeBaseId}/retrieve`) and
//! `AgenticRetrieveStream` (`POST /agenticRetrieveStream`).
//!
//! THE RULE UNDER TEST: an operation whose answer is complete in one response hands out no
//! `nextToken`, so no cursor of it exists for a value of one to disagree with: a request
//! carrying a well-formed `nextToken` is answered exactly as the same request without it,
//! with no `nextToken` of its own, and only the member's own modelled constraints are
//! checked (`smithy_query(query="shape",shape="NextToken")` -> length 1..2048, pattern
//! `^\S*$`). A client, an SDK paginator or a retry layer that replays a cached or stale
//! cursor therefore gets the whole answer rather than a hard refusal.
//!
//! The rows span what the rule generalises over: which operation carries the token, the FORM
//! of the token (a base64 cursor, the published minimum length, the published maximum length,
//! punctuation a cursor of another service may carry), and — the contrast the rule turns
//! on — a value outside the member's published class, which is still refused at the
//! boundary.
//!
//! The harnesses beside this suite are reused rather than copied: the streaming-retrieval
//! one (`tests/all/streaming_retrieval.rs`), whose router serves all three routes, and the
//! `Rerank` request builder of `tests/all/reranking.rs`.

use serde_json::{json, Value};

use crate::reranking::{rerank_body, text_source};
use crate::sessions::{call, error_code};
use crate::streaming_retrieval::{agentic_request, frame_payloads, retriever, Knowledge};

/// The modelled `ValidationException` and the status it carries
/// (`smithy_query(query="operation",operation="Rerank")` -> ValidationException, httpError
/// 400).
const VALIDATION: (&str, u16) = ("ValidationException", 400);

/// The `@length` bounds of `NextToken`.
const TOKEN_MIN_LENGTH: usize = 1;
const TOKEN_MAX_LENGTH: usize = 2048;

/// The query every retrieval of this suite asks, which the suite's knowledge base holds
/// passages for.
const QUERY: &str = "hydraulic pump coolant";

/// Well-formed tokens this service never issued: each one satisfies `NextToken`'s published
/// length and `^\S*$` pattern, and none of them is a cursor of any operation here.
fn unissued_tokens() -> Vec<(&'static str, String)> {
    vec![
        (
            "a base64 cursor of the form an SDK caches",
            "cGFnZS1jdXJzb3ItNDI0Mg==".to_string(),
        ),
        (
            "a token of the published minimum length",
            "c".repeat(TOKEN_MIN_LENGTH),
        ),
        (
            "a token of the published maximum length",
            "c".repeat(TOKEN_MAX_LENGTH),
        ),
        (
            "a token carrying the punctuation a cursor may spell",
            "eyJsYXN0Ijoi/c3RhbGUifQ==:17".to_string(),
        ),
    ]
}

/// Values outside `NextToken`'s published class, which the boundary refuses whatever the
/// operation does with a well-formed one: the empty token below the minimum length, one
/// character past the maximum, and one carrying the whitespace the pattern excludes.
fn malformed_tokens() -> Vec<(&'static str, String, String)> {
    vec![
        (
            "a token below the published minimum length",
            String::new(),
            format!("Member must have length greater than or equal to {TOKEN_MIN_LENGTH}"),
        ),
        (
            "a token one character past the published maximum length",
            "c".repeat(TOKEN_MAX_LENGTH + 1),
            format!("Member must have length less than or equal to {TOKEN_MAX_LENGTH}"),
        ),
        (
            "a token carrying the whitespace the published pattern excludes",
            "page cursor".to_string(),
            "Member must satisfy regular expression pattern".to_string(),
        ),
    ]
}

/// RULE: `Rerank` answers a request carrying an unissued token exactly as the untokened one —
/// the complete ranking of the sources it was given, and no `nextToken`.
#[tokio::test]
async fn rerank_answers_an_unissued_token_as_the_untokened_request() {
    let knowledge = Knowledge::new("unissued-token-rerank").await;
    let sources = [
        text_source("Hydraulic pump P-12 in bay 2 is serviced every 90 days."),
        text_source("Canteen service: barley stew on Monday."),
        text_source("Coolant for the hydraulic system is stored in drum 7."),
    ];
    let body = || rerank_body(QUERY, &sources, Some(sources.len() as i64));

    let (status, baseline) = call(knowledge.router(), "POST", "/rerank", body()).await;
    assert_eq!(
        status, 200,
        "case \"no nextToken\": expected the ranking to be served, got {status} {baseline:?}"
    );
    assert_eq!(
        baseline["results"].as_array().map(Vec::len),
        Some(sources.len()),
        "case \"no nextToken\": expected one result per source, got {baseline:?}"
    );

    for (case, token) in unissued_tokens() {
        let mut tokened = body();
        tokened["nextToken"] = json!(token);
        let (status, answer) = call(knowledge.router(), "POST", "/rerank", tokened).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the ranking to be served, got {status} {answer:?}"
        );
        assert_eq!(
            answer["results"], baseline["results"],
            "case {case:?}: expected the ranking the untokened request answers, got {answer:?}"
        );
        assert!(
            answer.get("nextToken").is_none_or(Value::is_null),
            "case {case:?}: a complete answer hands out no nextToken, got {answer:?}"
        );
    }
}

/// RULE (the same one on the other two routes): `Retrieve` and `AgenticRetrieveStream`
/// answer a request carrying an unissued token exactly as the untokened one, with no
/// `nextToken` of their own.
#[tokio::test]
async fn the_retrieval_routes_answer_an_unissued_token_as_the_untokened_request() {
    let knowledge = Knowledge::new("unissued-token-retrieval").await;
    let held = knowledge.knowledge_base_id.clone();
    // `AgenticRetrieveStream` serves the knowledge bases whose vector store the SERVICE
    // manages, so its rows name that one while `Retrieve` reads the self-managed base.
    let agentic_held = knowledge.agentic_knowledge_base_id.clone();
    let retrieve_path = format!("/knowledgebases/{held}/retrieve");
    let retrieve_body = || json!({ "retrievalQuery": { "text": QUERY } });
    let agentic_body = || agentic_request(QUERY, json!([retriever(&agentic_held, None)]), json!({}));

    let (status, baseline) = call(
        knowledge.router(),
        "POST",
        &retrieve_path,
        retrieve_body(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"Retrieve with no nextToken\": expected the retrieval to be served, got {status} \
         {baseline:?}"
    );
    assert!(
        baseline["retrievalResults"]
            .as_array()
            .is_some_and(|results| !results.is_empty()),
        "case \"Retrieve with no nextToken\": expected the chunks the knowledge base holds, got \
         {baseline:?}"
    );
    let agentic_baseline = knowledge.agentic(agentic_body()).await;
    let baseline_frames = frame_payloads("AgenticRetrieveStream with no nextToken", &agentic_baseline);

    for (case, token) in unissued_tokens() {
        let mut tokened = retrieve_body();
        tokened["nextToken"] = json!(token.clone());
        let (status, answer) = call(knowledge.router(), "POST", &retrieve_path, tokened).await;
        assert_eq!(
            status, 200,
            "case {case:?} on Retrieve: expected the retrieval to be served, got {status} \
             {answer:?}"
        );
        assert_eq!(
            answer["retrievalResults"], baseline["retrievalResults"],
            "case {case:?} on Retrieve: expected the results the untokened request answers, got \
             {answer:?}"
        );
        assert!(
            answer.get("nextToken").is_none_or(Value::is_null),
            "case {case:?} on Retrieve: a complete answer hands out no nextToken, got {answer:?}"
        );

        let streamed = knowledge
            .agentic(agentic_request(
                QUERY,
                json!([retriever(&agentic_held, None)]),
                json!({ "nextToken": token }),
            ))
            .await;
        assert_eq!(
            streamed.status,
            200,
            "case {case:?} on AgenticRetrieveStream: expected the retrieval to be served, got {} \
             {:?}",
            streamed.status,
            streamed.message(case)
        );
        assert_eq!(
            frame_payloads(case, &streamed),
            baseline_frames,
            "case {case:?} on AgenticRetrieveStream: expected the stream the untokened request \
             answers"
        );
    }
}

/// RULE (the contrast): a value outside `NextToken`'s published class is still refused with
/// the modelled `ValidationException` naming the member and the requirement, on every one of
/// the three routes — what the operations ignore is an unrecognised CURSOR, not a malformed
/// member.
#[tokio::test]
async fn a_token_outside_its_published_class_is_refused_at_the_boundary() {
    let knowledge = Knowledge::new("unissued-token-bounds").await;
    let held = knowledge.knowledge_base_id.clone();
    let agentic_held = knowledge.agentic_knowledge_base_id.clone();
    let sources = [text_source("Hydraulic pump P-12 in bay 2.")];

    for (case, token, requirement) in malformed_tokens() {
        let mut rerank = rerank_body(QUERY, &sources, None);
        rerank["nextToken"] = json!(token.clone());
        let mut retrieve = json!({ "retrievalQuery": { "text": QUERY } });
        retrieve["nextToken"] = json!(token.clone());

        for (route, path, body) in [
            ("Rerank", "/rerank".to_string(), rerank),
            (
                "Retrieve",
                format!("/knowledgebases/{held}/retrieve"),
                retrieve,
            ),
        ] {
            let label = format!("{case} on {route}");
            let (status, refused) = call(knowledge.router(), "POST", &path, body).await;
            assert_eq!(
                (error_code(&refused), status),
                VALIDATION,
                "case {label:?}: expected {VALIDATION:?}, got {status} {refused:?}"
            );
            let message = refused["message"].as_str().unwrap_or_default();
            assert!(
                message.contains("nextToken") && message.contains(&requirement),
                "case {label:?}: expected a clause naming nextToken and {requirement:?}, got \
                 {message:?}"
            );
        }

        let streamed = knowledge
            .agentic(agentic_request(
                QUERY,
                json!([retriever(&agentic_held, None)]),
                json!({ "nextToken": token }),
            ))
            .await;
        let label = format!("{case} on AgenticRetrieveStream");
        assert_eq!(
            (streamed.error_code(&label).as_str(), streamed.status),
            VALIDATION,
            "case {label:?}: expected {VALIDATION:?}, got {} {:?}",
            streamed.status,
            streamed.message(&label)
        );
        assert!(
            streamed.message(&label).contains("nextToken")
                && streamed.message(&label).contains(&requirement),
            "case {label:?}: expected a clause naming nextToken and {requirement:?}, got {:?}",
            streamed.message(&label)
        );
    }
}
