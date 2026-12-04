// SPDX-License-Identifier: CC0-1.0

//! The `_explain` API: `GET`/`POST /{index}/_explain/{id}`, which answers WHY one document
//! scores what it scores against a query — or why it does not match it at all.
//!
//! The same question a search answers for every document it selects, asked of ONE document
//! and answered with the arithmetic rather than with the score: the clause tree is read the
//! way a search reads it ([`selection`]), the document is read through the index's own
//! chains, and the weight of each term is computed from the index's own corpus
//! ([`scoring`]) — so what this reports is the arithmetic that really produced the `_score`
//! that document carries in a search, factor by factor.
//!
//! A document the query does not match is reported as not matched, with no weight to
//! explain; a document the index does not hold — or holds but has not published to search
//! yet — is explained by nothing at all, because `_explain` is answered from the same view a
//! search reads ([`crate::state::index_refresh`]).

use ::serde_json::json;
use aws_smithy_runtime_api::http::Response as RtResponse;

use crate::state::{self, Domain};

use super::{
    ok, query_string, scoring, search, selector, wrong_method, Answering, Reading, Request,
};

/// `GET`/`POST /{index}/_explain/{id}`.
pub(super) fn explain_request(
    domain: &Domain,
    request: &Request<'_>,
    index_name: &str,
    document_id: &str,
    files: &state::analysis::PackageFiles,
) -> RtResponse {
    match request.method {
        "GET" | "POST" => match explained(domain, request, index_name, document_id, files) {
            Ok(answer) => answer,
            Err(refusal) => *refusal,
        },
        _ => wrong_method(request, "GET, POST"),
    }
}

/// What the explain comes to for the document the path names.
fn explained(
    domain: &Domain,
    request: &Request<'_>,
    index_name: &str,
    document_id: &str,
    files: &state::analysis::PackageFiles,
) -> Result<RtResponse, Box<RtResponse>> {
    // `_explain` is about ONE document of ONE index, so the path names an index rather than a
    // pattern: an index the cluster does not hold is the missing index it is.
    let Some(index) = domain.indexes.get(index_name) else {
        return Err(Box::new(super::index_not_found(index_name)));
    };
    let body = request.json()?.unwrap_or_else(|| json!({}));
    let source = ::std::str::from_utf8(request.body).ok();
    // The query a request states in its body, or the one its query string states — the two
    // forms a search is written in, read here exactly as a search reads them.
    let select = match body.get("query") {
        Some(query) => selector(Some(query), 0, source)?,
        None => match query_string::requested(request)? {
            Some(select) => select,
            None => selector(None, 0, source)?,
        },
    };
    let sorting = search::Sorting::default();
    let highlighting = search::Highlighting::default();
    let asked = Answering {
        from: 0,
        size: 0,
        sorting: &sorting,
        highlighting: &highlighting,
        // The arithmetic IS the answer here, so the document is scored and the factors are
        // reported.
        scored: true,
        explain: true,
        reader: None,
        after: None,
    };
    let budget = ::std::cell::Cell::new(0_usize);
    let analysis = state::analysis::IndexAnalysis::of(&index.schema);
    let mut analyzed = ::std::collections::BTreeSet::new();
    select.analyzed_clauses(&mut analyzed);
    let reading = Reading::of(analysis, files, &analyzed, &select, &asked, &budget, None)?;
    // The corpus the weights are read from is the one a SEARCH of this index would read:
    // the documents its last refresh published.
    let scoring = scoring::Scoring::of(&select, &reading.terms, index.searchable(), true);
    // The document as a search of the index sees it, which is the document an explain is
    // about: one the index is still holding has nothing to explain yet.
    let Some(searchable) = index
        .searchable()
        .find(|searchable| searchable.id == document_id)
    else {
        return Ok(super::rendered(
            404,
            &json!({
                "_index": index.index_name,
                "_id": document_id,
                "matched": false,
            }),
        ));
    };
    if !select.matches(document_id, searchable.source, &reading.terms) {
        return Ok(ok(&json!({
            "_index": index.index_name,
            "_id": document_id,
            "matched": false,
            "explanation": {
                "value": 0.0,
                "description": NO_MATCHING_TERM,
                "details": [],
            },
        })));
    }
    // An `explain` always asks for the arithmetic, so the reading is always performed.
    let scored = scoring.map(|scoring| {
        scoring.scored(&select, document_id, searchable.source, &reading.terms, 0)
    });
    let (value, explanation) = match scored {
        Some(scored) => (scored.value, scored.explanation),
        None => (search::MATCH_SCORE, None),
    };
    Ok(ok(&json!({
        "_index": index.index_name,
        "_id": document_id,
        "matched": true,
        "explanation": explanation.unwrap_or_else(|| json!({
            "value": value,
            "description": NO_MATCHING_TERM,
            "details": [],
        })),
    })))
}

/// What the engine says about a document the query selects nothing of: there is no term of
/// it to weigh, so there is no arithmetic to report.
const NO_MATCHING_TERM: &str = "no matching term";
