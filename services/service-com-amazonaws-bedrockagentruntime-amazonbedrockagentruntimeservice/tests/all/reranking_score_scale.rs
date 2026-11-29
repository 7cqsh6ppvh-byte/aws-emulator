// SPDX-License-Identifier: CC0-1.0

//! The SCALE `Rerank` reports `relevanceScore` on, asserted end to end over the wire
//! (`POST /rerank`).
//!
//! Every test drives real HTTP requests through the framework router over the shared
//! engine, reusing the request harness of `tests/all/sessions.rs` and the body builders of
//! `tests/all/reranking.rs` rather than a second copy of either, so the wire protocol
//! (restJson1), the boundary validator and the handler are all exercised and every
//! assertion reads a response BODY.
//!
//! THE RULE UNDER TEST: the reported `relevanceScore` is a strength of match on a
//! CONTINUOUS scale with no plateau and no positive minimum of the emulator's own making.
//! It rises strictly with how much of the query a document carries, measured down to the
//! character, so
//!
//! * a set of documents that share no whole term with the query is not mapped onto ONE
//!   constant: each is scored by what it does share, and all of them stay within one order
//!   of magnitude of each other, because what ranks a document is the query's terms rather
//!   than its spelling;
//! * carrying one of the query's content terms lifts a document by at least an order of
//!   magnitude above every document that carries none of them;
//! * the bottom of the scale is reached only by a document with nothing at all in common
//!   with the query, and it is SMALLER than the smallest score a reranking model is
//!   observed to report ([`SMALLEST_REPORTED_SCORE`]) — so no real score sits under the
//!   smallest score this operation can report, and a caller that gates on an absolute
//!   score sees the same side of its threshold here as it does against the service;
//! * only a document that IS the query reaches the top of the scale, `1.0`.
//!
//! Which documents OUTRANK which, and which `modelArn` names a reranker at all, are
//! asserted in `tests/all/reranking.rs` and `tests/all/reranking_relevance.rs`.

use smithy_server_runtime::MultiServiceRouter;

use crate::reranking::{ranking, text_source};
use crate::sessions::router;

/// The order of magnitude the smallest `relevanceScore` the reranking models are observed
/// to report sits in: scores of real rerank responses reach the millionths, so a scale
/// whose own minimum were at or above this would put a band of reachable real scores below
/// anything this operation can answer with.
const SMALLEST_REPORTED_SCORE: f64 = 1e-6;

/// How much a score has to grow to count as an ORDER OF MAGNITUDE above another: what one
/// of the query's content terms is worth, and what no difference in spelling alone may be
/// worth.
const ORDER_OF_MAGNITUDE: f64 = 10.0;

/// How far apart two scores must be, relative to the larger, to count as DIFFERENT
/// numbers rather than one constant reported twice: far enough to be visible in the
/// modelled `Float` (single precision carries about seven significant decimal digits), and
/// far below the separations the rows below actually produce.
const DISTINCT: f64 = 1e-3;

/// The `relevanceScore` of one document against `query`, read off a single-source rerank
/// through the shared request path of `tests/all/reranking.rs`.
async fn score(router: &MultiServiceRouter, case: &str, query: &str, document: &str) -> f64 {
    let ranked = ranking(router, case, query, &[text_source(document)], None).await;
    assert_eq!(
        ranked.len(),
        1,
        "case {case:?}: expected the one source ranked once, got {ranked:?}"
    );
    let (_, score) = ranked[0];
    assert!(
        score > 0.0 && score <= 1.0,
        "case {case:?}: expected a relevanceScore in (0, 1], got {score}"
    );
    score
}

/// RULE: documents that share no whole term with the query are each scored by what they do
/// share, so they are DIFFERENT numbers rather than one constant — and none of them is
/// lifted an order of magnitude by its spelling alone, because the terms are what rank a
/// document.
///
/// The rows differ along what the rule generalises over: the document's length, how many
/// of the query's letters and letter runs it happens to spell, whether it is one word or a
/// sentence, and whether it carries digits.
#[tokio::test]
async fn documents_sharing_no_query_term_are_scored_apart_rather_than_pinned_to_one_value() {
    let router = router();
    const QUERY: &str = "quarterly revenue forecast";
    let cases: [(&str, &str); 5] = [
        ("one short unrelated word", "xylophone"),
        ("one long unrelated word", "transubstantiation"),
        (
            "an unrelated sentence",
            "The kettle whistled while the dog slept by the door.",
        ),
        (
            "a longer unrelated passage",
            "Basalt columns rise above the shoreline, and gulls nest in the cracks between \
             them every spring.",
        ),
        ("digits and symbols only", "12345 -- 67890 (#!)"),
    ];

    let mut scored: Vec<(&str, f64)> = Vec::new();
    for (case, document) in cases {
        scored.push((case, score(&router, case, QUERY, document).await));
    }

    for (index, (case, value)) in scored.iter().enumerate() {
        for (other_case, other) in &scored[index + 1..] {
            let separation = (value - other).abs() / value.max(*other);
            assert!(
                separation > DISTINCT,
                "case {case:?}: expected a score of its own, not the {other:?} of case \
                 {other_case:?}, got {value} (relative separation {separation})"
            );
            let ratio = value.max(*other) / value.min(*other);
            assert!(
                ratio < ORDER_OF_MAGNITUDE,
                "case {case:?}: expected spelling alone to be worth less than \
                 {ORDER_OF_MAGNITUDE}x, got {value} against {other} of case {other_case:?} \
                 (ratio {ratio})"
            );
        }
    }

    // One of the query's content terms, by contrast, is worth an order of magnitude over
    // every one of those documents.
    let sharing_a_term = score(
        &router,
        "one content term and nothing else in common",
        QUERY,
        "The kettle whistled while revenue slept by the door.",
    )
    .await;
    for (case, value) in &scored {
        assert!(
            sharing_a_term > value * ORDER_OF_MAGNITUDE,
            "case {case:?}: expected a document carrying a query term to score at least \
             {ORDER_OF_MAGNITUDE}x above {value}, got {sharing_a_term}"
        );
    }
}

/// RULE: the bottom of the scale — a document with nothing in common with the query at any
/// granularity, not even a character — is positive and SMALLER than the smallest score a
/// reranking model is observed to report, so the scale leaves no real score beneath it.
///
/// The rows differ along the script the document is written in (nothing of a Latin query is
/// shared by a document in another script) and its length.
#[tokio::test]
async fn the_bottom_of_the_scale_is_under_the_smallest_score_a_reranker_reports() {
    let router = router();
    const QUERY: &str = "quarterly revenue forecast";
    let cases: [(&str, &str); 4] = [
        ("Greek", "κόσμος"),
        ("Japanese", "日本語の文章です"),
        ("Cyrillic", "словарь и книга"),
        (
            "a longer passage in another script",
            "Ψηφιακή βιβλιοθήκη με πολλά βιβλία και περιοδικά",
        ),
    ];

    for (case, document) in cases {
        let score = score(&router, case, QUERY, document).await;
        assert!(
            score < SMALLEST_REPORTED_SCORE,
            "case {case:?}: expected the bottom of the scale below \
             {SMALLEST_REPORTED_SCORE}, got {score}"
        );
    }
}

/// RULE: the score rises STRICTLY with how much of the query a document carries, by a
/// multiplicative step each time — the scale is logarithmic in relevance, so no two
/// relevance levels share a number — and the document that IS the query reaches the top of
/// the scale exactly.
///
/// The family is generated rather than written out: for a query of six content terms, the
/// document carrying its first `k` terms, for every `k` from one to six. The rows differ
/// along how much of the query is carried, which is what the rule generalises over.
#[tokio::test]
async fn the_score_rises_strictly_with_how_much_of_the_query_a_document_carries() {
    let router = router();
    const TERMS: [&str; 6] = [
        "turbine",
        "gearbox",
        "vibration",
        "threshold",
        "maintenance",
        "schedule",
    ];
    let query = TERMS.join(" ");

    let mut rising: Vec<(String, f64)> = Vec::new();
    for carried in 1..=TERMS.len() {
        let document = TERMS[..carried].join(" ");
        let case = format!("{carried} of {} query terms", TERMS.len());
        let value = score(&router, &case, &query, &document).await;
        rising.push((case, value));
    }

    for pair in rising.windows(2) {
        let ((below_case, below), (above_case, above)) = (&pair[0], &pair[1]);
        assert!(
            above > &(below * 2.0),
            "case {above_case:?}: expected at least twice the score of case {below_case:?} \
             ({below}), got {above}"
        );
    }

    let (whole_case, whole_query) = rising
        .last()
        .expect("the generated family carries the whole query");
    assert!(
        (whole_query - 1.0).abs() < 1e-6,
        "case {whole_case:?}: expected the document that is the query to score 1.0, got \
         {whole_query}"
    );
}

/// RULE at the longest document the model admits: a source the length of
/// `RerankTextDocument$text`'s maximum (`length 1..32000`, from
/// `smithy_query(query="shape",shape="RerankTextDocument")`) is still scored by what it
/// carries of the query — the bound on how much of a document is read never turns a long
/// answer into an unrelated one.
///
/// The rows differ along length (one line against the modelled maximum) and along whether
/// the long document answers the query at all.
#[tokio::test]
async fn a_document_at_the_longest_length_the_model_admits_is_still_scored_by_the_query() {
    let router = router();
    const QUERY: &str = "ballast water exchange log";
    /// The longest text a source document may carry, from the modelled member above.
    const LONGEST: usize = 32_000;

    // (case, the document, whether the rule requires it scored above the unrelated rows)
    let answering = pad("Ballast water exchange logs are filed on arrival.", LONGEST);
    let unrelated = pad("Kites were flown from the embankment all afternoon.", LONGEST);
    let cases: [(&str, &str, bool); 3] = [
        ("one line answering the query", "Ballast water exchange logs are filed on arrival.", true),
        ("the modelled maximum, answering the query", &answering, true),
        ("the modelled maximum, unrelated", &unrelated, false),
    ];

    let mut answering_scores: Vec<(&str, f64)> = Vec::new();
    let mut unrelated_scores: Vec<(&str, f64)> = Vec::new();
    for (case, document, answers) in cases {
        assert!(
            document.chars().count() <= LONGEST,
            "case {case:?}: the row must stay inside the modelled maximum, got {} \
             characters",
            document.chars().count()
        );
        let value = score(&router, case, QUERY, document).await;
        if answers {
            answering_scores.push((case, value));
        } else {
            unrelated_scores.push((case, value));
        }
    }

    for (case, value) in &answering_scores {
        for (other_case, other) in &unrelated_scores {
            assert!(
                value > &(other * ORDER_OF_MAGNITUDE),
                "case {case:?}: expected at least {ORDER_OF_MAGNITUDE}x the score of case \
                 {other_case:?} ({other}), got {value}"
            );
        }
    }
}

/// `text`, with unrelated filler added until it is `characters` characters long.
fn pad(text: &str, characters: usize) -> String {
    let filler = " basalt gull shoreline crack nest spring column";
    let mut padded = String::from(text);
    while padded.chars().count() + filler.chars().count() <= characters {
        padded.push_str(filler);
    }
    padded
}

/// RULE, read the way a client reads it: a client that keeps results above an absolute
/// threshold must see the same side of that threshold here as against the service. A
/// document sharing nothing with the query is BELOW a threshold in the millionths, while
/// one answering the query is above a threshold in the hundredths — neither verdict is
/// decided by a clamp of the emulator's own.
///
/// The rows differ along the threshold a client gates on and which end of the scale the
/// document sits at.
#[tokio::test]
async fn an_absolute_threshold_separates_the_answers_from_the_unrelated() {
    let router = router();
    const QUERY: &str = "battery thermal runaway mitigation";
    let answering = "Battery thermal runaway mitigation starts with cell-level fusing.";
    let unrelated = "Οι ελιές ωριμάζουν τον Νοέμβριο";

    // (case, threshold, whether the answering document must be kept, whether the
    // unrelated one must be)
    let cases: [(&str, f64, bool, bool); 4] = [
        ("a hundredth", 0.01, true, false),
        ("a thousandth", 1e-3, true, false),
        ("a millionth", SMALLEST_REPORTED_SCORE, true, false),
        ("every positive score", 0.0, true, true),
    ];

    let answering: f64 = score(&router, "the answering document", QUERY, answering).await;
    let unrelated: f64 = score(&router, "the unrelated document", QUERY, unrelated).await;
    for (case, threshold, keeps_answering, keeps_unrelated) in cases {
        assert_eq!(
            (answering > threshold, unrelated > threshold),
            (keeps_answering, keeps_unrelated),
            "case {case:?}: threshold {threshold} over the answering document \
             ({answering}) and the unrelated one ({unrelated})"
        );
    }
}
