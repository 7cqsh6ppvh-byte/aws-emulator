// SPDX-License-Identifier: CC0-1.0

//! What `Rerank` requires of the SOURCES it is asked to rank, asserted end-to-end over the
//! `MultiServiceRouter` the production emulator serves with (the harness in
//! [`crate::sessions`]).
//!
//! THE RULES UNDER TEST:
//!
//! * the sources of one request are ranked together, as one body of documents of ONE
//!   modelled type, so a request whose sources are not all of the same
//!   `RerankDocument$type` is refused with the modelled `ValidationException` (HTTP 400);
//! * a source carries the payload member its own `type` names — "Choose the `type` to define
//!   and include the field that corresponds to the type"
//!   (`smithy_query(query="doc",shape="RerankDocument")`) — and one that carries none is
//!   refused in the sentence naming the member that was null and the type it was provided
//!   as;
//! * a `JSON` source is ranked by the keys the request names in the reranker model's own
//!   request fields (`rank_fields`), and by the document's own `text` key when it names
//!   none; a document with neither is refused rather than ranked by something it never
//!   offered;
//! * `numberOfResults` names a count of the sources the request carried, so a value above
//!   that count is refused rather than quietly answered with fewer results.
//!
//! The rows span what those rules generalise over: which types are mixed and in what order,
//! which payload member is null and at which position in the list, which keys a JSON
//! document carries and which the request names, and how far `numberOfResults` is above the
//! source count.

use serde_json::{json, Value};

use crate::reranking::{rerank_body, text_source, MODEL};
use crate::sessions::{call, error_code, router};

/// One `INLINE` source carrying `document` as its inline document.
fn source(document: Value) -> Value {
    json!({ "type": "INLINE", "inlineDocumentSource": document })
}

/// One `JSON` source carrying `document`.
fn json_source(document: Value) -> Value {
    source(json!({ "type": "JSON", "jsonDocument": document }))
}

/// A `Rerank` body naming the keys of a JSON document the ranking reads, as the reranker
/// model's own request fields carry them.
fn rerank_body_ranking_fields(query: &str, sources: &[Value], fields: Value) -> Value {
    json!({
        "queries": [{ "type": "TEXT", "textQuery": { "text": query } }],
        "sources": sources,
        "rerankingConfiguration": {
            "type": "BEDROCK_RERANKING_MODEL",
            "bedrockRerankingConfiguration": {
                "modelConfiguration": {
                    "modelArn": MODEL,
                    "additionalModelRequestFields": { "rank_fields": fields },
                },
            },
        },
    })
}

/// The ranking one served request answers, as `(index, relevanceScore)` pairs in the order
/// they were reported.
fn ranking(case: &str, answer: &Value) -> Vec<(i64, f64)> {
    answer["results"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no results in {answer:?}"))
        .iter()
        .map(|result| {
            (
                result["index"].as_i64().unwrap_or_default(),
                result["relevanceScore"].as_f64().unwrap_or_default(),
            )
        })
        .collect()
}

/// The sentence a request whose sources are not all of one document type earns.
const MIXED_TYPES: &str = "All provided rerank sources must be of type TEXT or type JSON.";

/// The sentence a `JSON` source the ranking can read nothing of earns.
const JSON_TEXT_KEY_REQUIRED: &str =
    "JSON documents must contain the key text if no rank fields are provided.";

/// The sentence a request asking for more results than it sent sources earns.
const MORE_RESULTS_THAN_SOURCES: &str =
    "Cannot provide numberOfResults value that exceeds the number of sources.";

/// RULE: every source of one request declares the same document type; a request mixing the
/// two the model declares is refused, whichever order and however many of each it carries,
/// while a request whose sources are all of one type is served.
#[tokio::test]
async fn the_sources_of_one_request_are_all_of_one_document_type() {
    let router = router();
    let text = text_source("Contrails form when exhaust condenses.");
    let json = json_source(json!({ "text": "Contrail formation needs cold air." }));

    // (case, the sources sent, the status the rule requires)
    let rows: Vec<(&str, Vec<Value>, u16)> = vec![
        ("a text source then a json one", vec![text.clone(), json.clone()], 400),
        ("a json source then a text one", vec![json.clone(), text.clone()], 400),
        (
            "two text sources and a json one last",
            vec![text.clone(), text.clone(), json.clone()],
            400,
        ),
        (
            "a json source between two text ones",
            vec![text.clone(), json.clone(), text.clone()],
            400,
        ),
        ("one text source", vec![text.clone()], 200),
        ("two text sources", vec![text.clone(), text.clone()], 200),
        ("one json source", vec![json.clone()], 200),
        ("three json sources", vec![json.clone(), json.clone(), json.clone()], 200),
    ];

    for (case, sources, status) in rows {
        let (answered, body) = call(
            &router,
            "POST",
            "/rerank",
            rerank_body("how do contrails form", &sources, None),
        )
        .await;
        assert_eq!(
            answered, status,
            "case {case:?}: expected {status}, got {answered} {body:?}"
        );
        if status == 400 {
            assert_eq!(
                (error_code(&body), body["message"].as_str().unwrap_or_default()),
                ("ValidationException", MIXED_TYPES),
                "case {case:?}: expected the service's sentence for mixed types, got {body:?}"
            );
        } else {
            assert_eq!(
                ranking(case, &body).len(),
                sources.len(),
                "case {case:?}: expected every source ranked, got {body:?}"
            );
        }
    }
}

/// RULE: a source carries the payload member its `type` names, and one that carries none is
/// refused in the sentence naming that member and the type the source was provided as.
#[tokio::test]
async fn a_source_carrying_no_payload_for_its_type_is_refused_naming_the_null_member() {
    let router = router();
    let good = text_source("Anything at all.");

    // (case, the sources sent, the whole message the refusal must state)
    let rows: Vec<(&str, Vec<Value>, &str)> = vec![
        (
            "a JSON source with no jsonDocument",
            vec![source(json!({ "type": "JSON" }))],
            "The jsonDocument field is null for a provided JSON source.",
        ),
        (
            "the second of two JSON sources carries no jsonDocument",
            vec![
                json_source(json!({ "text": "here" })),
                source(json!({ "type": "JSON" })),
            ],
            "The jsonDocument field is null for a provided JSON source.",
        ),
        (
            "a TEXT source with no textDocument",
            vec![source(json!({ "type": "TEXT" }))],
            "The textDocument field is null for a provided TEXT source.",
        ),
        (
            "a TEXT source whose textDocument carries no text",
            vec![source(json!({ "type": "TEXT", "textDocument": {} }))],
            "The textDocument field is null for a provided TEXT source.",
        ),
        (
            "the third of three TEXT sources carries no text",
            vec![
                good.clone(),
                good.clone(),
                source(json!({ "type": "TEXT", "textDocument": {} })),
            ],
            "The textDocument field is null for a provided TEXT source.",
        ),
    ];

    for (case, sources, message) in rows {
        let (status, body) = call(
            &router,
            "POST",
            "/rerank",
            rerank_body("query", &sources, None),
        )
        .await;
        assert_eq!(
            (status, error_code(&body)),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {body:?}"
        );
        assert_eq!(
            body["message"].as_str().unwrap_or_default(),
            message,
            "case {case:?}: expected the service's sentence for a null payload, got {body:?}"
        );
    }
}

/// RULE: a `JSON` source is ranked by the keys the request names in the reranker model's own
/// `rank_fields`, and by the document's own `text` key when the request names none; a
/// document carrying neither is refused.
#[tokio::test]
async fn a_json_source_is_ranked_by_the_named_fields_or_by_its_text_key() {
    let router = router();
    const QUERY: &str = "quarterly revenue growth";

    // (case, the sources, the fields the request names, the status the rule requires)
    let rows: Vec<(&str, Vec<Value>, Option<Value>, u16)> = vec![
        (
            "a document carrying the text key",
            vec![json_source(json!({ "text": QUERY }))],
            None,
            200,
        ),
        (
            "a document whose text key carries a nested value",
            vec![json_source(json!({ "text": { "body": QUERY }, "id": 7 }))],
            None,
            200,
        ),
        (
            "a document carrying no text key and no fields named",
            vec![json_source(json!({ "body": QUERY }))],
            None,
            400,
        ),
        (
            "one of two documents carries no text key",
            vec![
                json_source(json!({ "text": QUERY })),
                json_source(json!({ "metric": QUERY })),
            ],
            None,
            400,
        ),
        (
            "the same documents with the field they carry named",
            vec![json_source(json!({ "body": QUERY }))],
            Some(json!(["body"])),
            200,
        ),
        (
            "two fields named, each document carrying one of them",
            vec![
                json_source(json!({ "title": QUERY })),
                json_source(json!({ "body": "unrelated" })),
            ],
            Some(json!(["title", "body"])),
            200,
        ),
    ];

    for (case, sources, fields, status) in rows {
        let body = match &fields {
            Some(fields) => rerank_body_ranking_fields(QUERY, &sources, fields.clone()),
            None => rerank_body(QUERY, &sources, None),
        };
        let (answered, answer) = call(&router, "POST", "/rerank", body).await;
        assert_eq!(
            answered, status,
            "case {case:?}: expected {status}, got {answered} {answer:?}"
        );
        if status == 400 {
            assert_eq!(
                (
                    error_code(&answer),
                    answer["message"].as_str().unwrap_or_default()
                ),
                ("ValidationException", JSON_TEXT_KEY_REQUIRED),
                "case {case:?}: expected the service's sentence for a JSON document with no \
                 readable key, got {answer:?}"
            );
        } else {
            assert_eq!(
                ranking(case, &answer).len(),
                sources.len(),
                "case {case:?}: expected every source ranked, got {answer:?}"
            );
        }
    }

    // The fields the request names decide WHAT the ranking reads: the document whose named
    // field answers the query ranks above the one whose named field does not.
    let sources = vec![
        json_source(json!({ "body": "the office plants were watered", "text": QUERY })),
        json_source(json!({ "body": QUERY, "text": "the office plants were watered" })),
    ];
    let (status, answer) = call(
        &router,
        "POST",
        "/rerank",
        rerank_body_ranking_fields(QUERY, &sources, json!(["body"])),
    )
    .await;
    assert_eq!(
        status, 200,
        "the named field decides the ranking: expected 200, got {status} {answer:?}"
    );
    let ranked = ranking("the named field decides the ranking", &answer);
    assert_eq!(
        ranked.first().map(|(index, _)| *index),
        Some(1),
        "the named field decides the ranking: expected the source whose named field answers \
         the query first, got {ranked:?}"
    );
}

/// RULE: the ranking reads each named key ONCE — a key names one part of a document however
/// many times the request names it — and reads at most the rank fields this service's guard
/// admits, so what one request has the ranking hold is bounded by the documents it sent
/// rather than by a count it chose.
#[tokio::test]
async fn a_repeated_rank_field_is_read_once_and_the_field_count_is_bounded() {
    let router = router();
    const QUERY: &str = "quarterly revenue growth";
    /// The guard on how many rank fields one ranking reads.
    const MOST_FIELDS: usize =
        service_com_amazonaws_bedrockagentruntime_amazonbedrockagentruntimeservice::state::MAX_RANK_FIELDS_PER_RERANKING;

    // A document whose named field carries a long value, so a request that had it read once
    // per mention would hold a multiple of it.
    let long = "quarterly revenue growth ".repeat(400);
    let sources = [
        json_source(json!({ "body": long })),
        json_source(json!({ "body": "the office plants were watered" })),
    ];

    // (case, the rank fields the request names, the status the rule requires)
    let rows: Vec<(&str, Value, u16)> = vec![
        ("one field named once", json!(["body"]), 200),
        (
            "the same field named a thousand times",
            json!(vec!["body"; 1_000]),
            200,
        ),
        (
            "the most distinct fields the guard admits",
            json!((0..MOST_FIELDS)
                .map(|field| format!("f{field}"))
                .collect::<Vec<String>>()),
            200,
        ),
        (
            "one distinct field past the guard",
            json!((0..=MOST_FIELDS)
                .map(|field| format!("f{field}"))
                .collect::<Vec<String>>()),
            400,
        ),
    ];

    // The ranking one field named once produces, which repeating that field must not change.
    let mut once: Option<Vec<(i64, f64)>> = None;
    for (case, fields, status) in rows {
        let (answered, body) = call(
            &router,
            "POST",
            "/rerank",
            rerank_body_ranking_fields(QUERY, &sources, fields),
        )
        .await;
        assert_eq!(
            answered, status,
            "case {case:?}: expected {status}, got {answered} {body:?}"
        );
        if status == 400 {
            assert_eq!(
                error_code(&body),
                "ServiceQuotaExceededException",
                "case {case:?}: expected the modelled quota error, got {body:?}"
            );
            assert!(
                body["message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(&MOST_FIELDS.to_string()),
                "case {case:?}: the refusal must state the guard, got {body:?}"
            );
            continue;
        }
        let ranked = ranking(case, &body);
        match &once {
            // Reading the one field once is what the repeated request must also do, so the
            // ranking it produces is the same answer rather than one computed over a
            // multiplied text.
            Some(first) if case.contains("thousand") => assert_eq!(
                &ranked, first,
                "case {case:?}: a repeated rank field must be read once, so the ranking is \
                 the one a single mention produces, got {ranked:?}"
            ),
            _ => {}
        }
        if case == "one field named once" {
            once = Some(ranked);
        }
    }
}

/// RULE: `numberOfResults` names a count of the sources the request carried, so a value
/// above that count is refused; the count itself, and every value below it, is served.
#[tokio::test]
async fn number_of_results_may_not_exceed_the_number_of_sources() {
    let router = router();
    const QUERY: &str = "monsoon onset date";
    let sources = [
        text_source("The monsoon onset date shifted later this year."),
        text_source("Onset of the dry season is in October."),
        text_source("A date palm needs little water."),
    ];

    // (case, how many sources the request sends, numberOfResults, the status required)
    let rows: [(&str, usize, i64, u16); 6] = [
        ("one more than the sources sent", 3, 4, 400),
        ("far more than the sources sent", 3, 1_000, 400),
        ("two results from one source", 1, 2, 400),
        ("exactly the source count", 3, 3, 200),
        ("one of three", 3, 1, 200),
        ("one of one", 1, 1, 200),
    ];

    for (case, sent, requested, status) in rows {
        let subset = &sources[..sent];
        let (answered, body) = call(
            &router,
            "POST",
            "/rerank",
            rerank_body(QUERY, subset, Some(requested)),
        )
        .await;
        assert_eq!(
            answered, status,
            "case {case:?}: expected {status}, got {answered} {body:?}"
        );
        if status == 400 {
            assert_eq!(
                (error_code(&body), body["message"].as_str().unwrap_or_default()),
                ("ValidationException", MORE_RESULTS_THAN_SOURCES),
                "case {case:?}: expected the service's sentence for that class, got {body:?}"
            );
        } else {
            assert_eq!(
                ranking(case, &body).len(),
                requested as usize,
                "case {case:?}: expected {requested} results, got {body:?}"
            );
        }
    }
}
