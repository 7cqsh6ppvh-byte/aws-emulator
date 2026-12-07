// SPDX-License-Identifier: CC0-1.0

//! What a continuation token this endpoint issued names, and what it refuses.
//!
//! Every assertion goes over the wire, through the same [`MultiServiceRouter`] the
//! production emulator mounts, against the harness the sibling suite
//! `content_constraint_refusals` owns.
//!
//! The rule under test: a `nextToken` names a position in ONE sequence — the operation that
//! issued it, the parent resource it was taken under, and the filters and ordering in force
//! — so a read resumes only a token issued for ITS OWN sequence and refuses every other
//! value with HTTP 400, the error code those operations declare for input they will not
//! accept (`ValidationException`) and the fixed sentence this endpoint words that class with
//! ([`MESSAGE_INVALID_PARAMETER`], which names neither the member nor the token).
//!
//! The refused rows span what the rule generalises over: a token another OPERATION of this
//! endpoint issued for the same collection, a token this operation issued for another
//! PARENT, and a value the caller assembled itself (of each form a caller might assemble:
//! text, hexadecimal, base64). Answering such a token with a page is the failure this pins:
//! a resumed read that reports nothing is indistinguishable from a collection that holds
//! nothing.
//!
//! The accepted rows are the other half of the same rule: a read resumes its OWN token
//! exactly where its page ended, and every record of the collection is reported once across
//! the pages. The content SEARCH has no accepted row: it is evaluated for one `NAME`
//! filter and a content's name is unique in its knowledge base, so a search reports at most
//! one record and hands back no token at all — which is asserted here too.

use serde_json::{json, Value};

use super::content_constraint_refusals::{Emulator, VALIDATION};

/// The sentence this endpoint refuses a `nextToken` it cannot resume with, written out here
/// rather than imported from the implementation so the assertion pins what a client reads.
const MESSAGE_INVALID_PARAMETER: &str = "Invalid parameter";

/// Values a caller can assemble that no read of this endpoint ever issued, in the forms a
/// caller assembles one in: plain text, text that happens to be hexadecimal (the form an
/// issued token is rendered in), and base64 of a sentence.
const UNISSUED_TOKENS: [(&str, &str); 4] = [
    ("a one-character token", "x"),
    ("a sentence", "search-page-that-was-never-served"),
    ("hexadecimal a caller wrote", "6162636465666768"),
    (
        "base64 a caller wrote",
        "c2VhcmNoLXBhZ2UtdGhhdC13YXMtbmV2ZXItc2VydmVk",
    ),
];

/// A search expression selecting the one content named `name`, read off the model's own
/// catalogs (`smithy_query(query="shape",shape="FilterField,FilterOperator")`: the one
/// field `NAME` and the one operator `EQUALS`). The one `filters` list this endpoint
/// evaluates, so every search below carries one.
fn content_named(name: &str) -> Value {
    json!({ "filters": [{ "field": "NAME", "operator": "EQUALS", "value": name }] })
}

/// A token issued by one read, and the reads that must refuse it: a token is only a position
/// in the sequence it was issued for.
#[tokio::test]
async fn a_token_issued_for_one_sequence_is_refused_by_every_other() {
    let emulator = Emulator::new();
    let first = emulator.knowledge_base("kb-tokens-one", "CUSTOM").await;
    let second = emulator.knowledge_base("kb-tokens-two", "CUSTOM").await;
    for index in 0..3 {
        emulator
            .content(&first, &format!("first-{index}"), b"a passage")
            .await;
        emulator
            .content(&second, &format!("second-{index}"), b"a passage")
            .await;
    }

    // Each issuing read, with the token its first page handed back.
    let listed_first = token_of(
        &emulator,
        "GET",
        &format!("/knowledgeBases/{first}/contents?maxResults=1"),
        None,
    )
    .await;
    let listed_second = token_of(
        &emulator,
        "GET",
        &format!("/knowledgeBases/{second}/contents?maxResults=1"),
        None,
    )
    .await;
    let listed_knowledge_bases =
        token_of(&emulator, "GET", "/knowledgeBases?maxResults=1", None).await;

    // The search issues no token of its own: it is evaluated for one `NAME` filter, which
    // selects at most one record, so its first page is also its last.
    let searched = emulator
        .send(
            "POST",
            &format!("/knowledgeBases/{first}/search?maxResults=1"),
            Some(json!({ "searchExpression": content_named("first-0") })),
        )
        .await;
    assert_eq!(
        (searched.status, searched.string("/nextToken")),
        (200, String::new()),
        "case \"the search of one name, one record a page\": expected a single page naming \
         no continuation, got {} with {}",
        searched.status,
        searched.body
    );

    // Rows: which read is replayed with which token, and why that token names no position
    // in it. Every one of them is answered with the refusal rather than with a page.
    let mut rows: Vec<(String, &str, String, Option<Value>)> = vec![
        (
            "the plain listing's token, replayed on the search of the same knowledge base"
                .to_string(),
            "POST",
            format!("/knowledgeBases/{first}/search?maxResults=1&nextToken={listed_first}"),
            Some(json!({ "searchExpression": content_named("first-0") })),
        ),
        (
            "another knowledge base's listing token, replayed on the search".to_string(),
            "POST",
            format!("/knowledgeBases/{first}/search?maxResults=1&nextToken={listed_second}"),
            Some(json!({ "searchExpression": content_named("first-0") })),
        ),
        (
            "the knowledge-base listing's token, replayed on the search".to_string(),
            "POST",
            format!(
                "/knowledgeBases/{first}/search?maxResults=1&nextToken={listed_knowledge_bases}"
            ),
            Some(json!({ "searchExpression": content_named("first-0") })),
        ),
        (
            "another knowledge base's listing token".to_string(),
            "GET",
            format!("/knowledgeBases/{first}/contents?maxResults=1&nextToken={listed_second}"),
            None,
        ),
        (
            "the knowledge-base listing's token, replayed on a content listing".to_string(),
            "GET",
            format!(
                "/knowledgeBases/{first}/contents?maxResults=1&nextToken={listed_knowledge_bases}"
            ),
            None,
        ),
        (
            "a content listing's token, replayed on the knowledge-base listing".to_string(),
            "GET",
            format!("/knowledgeBases?maxResults=1&nextToken={listed_first}"),
            None,
        ),
    ];
    for (case, token) in UNISSUED_TOKENS {
        rows.push((
            format!("{case}, on the search"),
            "POST",
            format!("/knowledgeBases/{first}/search?maxResults=1&nextToken={token}"),
            Some(json!({ "searchExpression": content_named("first-0") })),
        ));
        rows.push((
            format!("{case}, on the plain listing"),
            "GET",
            format!("/knowledgeBases/{first}/contents?maxResults=1&nextToken={token}"),
            None,
        ));
    }

    for (case, method, uri, body) in rows {
        let reply = emulator.send(method, &uri, body).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400 rather than a page, got {} with {}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.code(),
            VALIDATION,
            "case {case:?}: expected the modelled {VALIDATION}, got {:?} with {}",
            reply.code(),
            reply.body
        );
        assert_eq!(
            reply.message(),
            MESSAGE_INVALID_PARAMETER,
            "case {case:?}: expected {MESSAGE_INVALID_PARAMETER:?}, got {:?}",
            reply.message()
        );
    }
}

/// The other half of the rule: a read RESUMES its own token, so the pages of one sequence
/// report every record of it exactly once.
#[tokio::test]
async fn a_read_resumes_the_token_it_issued_itself() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("kb-resume", "CUSTOM").await;
    let mut created: Vec<String> = Vec::new();
    for index in 0..4 {
        created.push(format!("resume-{index}"));
        emulator
            .content(&knowledge_base, &format!("resume-{index}"), b"a passage")
            .await;
    }
    created.sort();

    // Rows: the read, the page size it walks the sequence in, and where the names of the
    // records it reports sit in the page body.
    let rows: Vec<(&str, &str, String, Option<Value>, usize)> = vec![
        (
            "the plain listing, one record a page",
            "GET",
            format!("/knowledgeBases/{knowledge_base}/contents"),
            None,
            1,
        ),
        (
            "the plain listing, three records a page",
            "GET",
            format!("/knowledgeBases/{knowledge_base}/contents"),
            None,
            3,
        ),
    ];

    for (case, method, uri, body, page_size) in rows {
        let mut reported: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        // One page more than the records can fill, so a sequence that never ends is caught
        // rather than walked forever.
        for _ in 0..created.len() + 2 {
            let paged = match &token {
                Some(token) => format!("{uri}?maxResults={page_size}&nextToken={token}"),
                None => format!("{uri}?maxResults={page_size}"),
            };
            let reply = emulator.send(method, &paged, body.clone()).await;
            assert_eq!(
                reply.status, 200,
                "case {case:?}: expected HTTP 200, got {} with {}",
                reply.status, reply.body
            );
            let page = reply
                .body
                .pointer("/contentSummaries")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            assert!(
                page.len() <= page_size,
                "case {case:?}: expected at most {page_size} per page, got {}",
                reply.body
            );
            reported.extend(
                page.iter()
                    .map(|summary| summary.pointer("/name").and_then(Value::as_str))
                    .map(|name| name.unwrap_or_default().to_string()),
            );
            token = reply
                .body
                .pointer("/nextToken")
                .and_then(Value::as_str)
                .map(str::to_string);
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            token, None,
            "case {case:?}: expected the walk to end, got a token after every page"
        );
        reported.sort();
        assert_eq!(
            reported, created,
            "case {case:?}: expected every record once across the pages, got {reported:?}"
        );
    }
}

/// The `nextToken` the first page of one read hands back, asserted to exist: a sequence
/// longer than the page has a position to continue from.
async fn token_of(
    emulator: &Emulator,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> String {
    let reply = emulator.send(method, uri, body).await;
    assert_eq!(
        reply.status, 200,
        "case \"the first page of {uri}\": expected HTTP 200, got {} with {}",
        reply.status, reply.body
    );
    let token = reply.string("/nextToken");
    assert!(
        !token.is_empty(),
        "case \"the first page of {uri}\": expected a nextToken, got {}",
        reply.body
    );
    token
}
