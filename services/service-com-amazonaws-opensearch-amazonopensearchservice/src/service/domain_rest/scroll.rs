// SPDX-License-Identifier: CC0-1.0

//! The SCROLL half of the search surface: the `_scroll_id` a search asking to be paged
//! answers, and `GET`/`POST`/`DELETE /_search/scroll`, which walk that id and close it.
//!
//! A search carrying `scroll=<keep_alive>` is answered with its first page AND the id of the
//! context the cluster opened for the walk ([`crate::state::scrolls`]); each page the client
//! asks for with that id answers the next hits of the same ranked result set, until one comes
//! back with no hit at all. So a client reads a result set larger than the window one search
//! answers, and reads each document exactly once.
//!
//! Every page reports the id it was asked with, the total the search selected and the
//! `max_score` that search computed, because a walk answers ONE result set: what moves
//! between two pages is only how far it has got.
//!
//! The hits of a page are read out of the index as it stands — a page answers the documents
//! the search selected, and one the cluster no longer holds is answered by nothing — while
//! WHICH documents the walk carries was decided when the search ran.

use std::time::{Duration, SystemTime};

use ::serde_json::{json, Map, Value};
use aws_smithy_runtime_api::http::Response as RtResponse;

use crate::state::{
    self,
    scrolls::{ScrollContext, ScrolledDocument},
    Domain,
};

use super::{error, ok, wrong_method, Request};

/// The parameter a search asks to be paged with, and the member a page of the walk may ask
/// for the next keep-alive under: one name, because it is one option.
pub(super) const SCROLL: &str = "scroll";

/// The member a page of the walk names the context it advances, in the body and in the query
/// string alike.
const SCROLL_ID: &str = "scroll_id";

/// The member every answer of the walk reports that context under.
pub(super) const SCROLL_ID_MEMBER: &str = "_scroll_id";

/// The engine's error type for a scroll id no open context answers.
const SEARCH_CONTEXT_MISSING_EXCEPTION: &str = "search_context_missing_exception";

/// The keep-alive `request` asks a scroll context to be held for, or `None` where it asks for
/// no scroll at all.
///
/// A value that states no span — a keep-alive the engine reads no duration from — asks for the
/// context's own default span rather than for no context: the request DID ask to be paged.
pub(super) fn requested(request: &Request<'_>) -> Option<Duration> {
    let asked = request.parameter(SCROLL).or_else(|| {
        request
            .json()
            .ok()
            .flatten()
            .and_then(|body| body.get(SCROLL).map(super::scalar_text))
    })?;
    Some(keep_alive(Some(&asked)))
}

/// The span `asked` names, bounded by what one context may be held for.
fn keep_alive(asked: Option<&str>) -> Duration {
    asked
        .map(str::trim)
        .filter(|asked| !asked.is_empty())
        .and_then(state::engine_duration)
        .unwrap_or(state::scrolls::DEFAULT_SCROLL_KEEP_ALIVE)
        .min(state::scrolls::MAX_SCROLL_KEEP_ALIVE)
}

/// Open a scroll context for the documents `selected` the search did not answer on its first
/// page, answering the `_scroll_id` a client walks it with — or the engine's refusal of a
/// search past the contexts this cluster holds open at once.
///
/// Called by the search that asked to be paged, once it has its page: the context carries the
/// documents still to answer, so the first page is not in it and no document is answered
/// twice.
pub(super) fn opened(
    domain: &mut Domain,
    remaining: Vec<ScrolledDocument>,
    page: Page,
    now: SystemTime,
    keep_alive: Duration,
) -> Result<String, Box<RtResponse>> {
    domain.settle_scrolls(now);
    if domain.scrolls.len() >= state::scrolls::SCROLL_QUOTA {
        return Err(Box::new(error(
            400,
            super::PARSING_EXCEPTION,
            &format!(
                "Trying to create too many scroll contexts. Must be less than or equal to: \
                 [{}]. This limit can be set by changing the [search.max_open_scroll_context] \
                 setting.",
                state::scrolls::SCROLL_QUOTA
            ),
        )));
    }
    let scroll_id = minted_id();
    domain.scrolls.insert(
        scroll_id.clone(),
        ScrollContext {
            scroll_id: scroll_id.clone(),
            selected: remaining,
            answered: 0,
            size: page.size.max(1),
            total: page.total,
            max_score: page.max_score,
            expires_at: now.checked_add(keep_alive).unwrap_or(now),
        },
    );
    Ok(scroll_id)
}

/// What the search that opened a context answered, which every page of the walk reports
/// again: one walk is one result set.
#[derive(Debug, Clone, Copy)]
pub(super) struct Page {
    /// How many hits one page carries.
    pub(super) size: usize,
    /// How many documents the query selected.
    pub(super) total: usize,
    /// The greatest score among them.
    pub(super) max_score: Option<f64>,
}

/// The id the cluster mints for one walk: an opaque token a client hands back, and nothing a
/// client can construct or read the query out of.
fn minted_id() -> String {
    ::uuid::Uuid::new_v4().simple().to_string()
}

/// `GET`/`POST`/`DELETE /_search/scroll`, and the same with the id in the path.
pub(super) fn scroll_request(
    domain: &mut Domain,
    request: &Request<'_>,
    addressed: Option<&str>,
    now: SystemTime,
) -> RtResponse {
    match request.method {
        "GET" | "POST" => advanced(domain, request, addressed, now),
        "DELETE" => cleared(domain, request, addressed),
        _ => wrong_method(request, "GET, POST, DELETE"),
    }
}

/// The next page of the walk the request names.
fn advanced(
    domain: &mut Domain,
    request: &Request<'_>,
    addressed: Option<&str>,
    now: SystemTime,
) -> RtResponse {
    let body = match request.json() {
        Ok(body) => body.unwrap_or_else(|| json!({})),
        Err(refusal) => return *refusal,
    };
    let Some(scroll_id) = named_context(&body, request, addressed) else {
        return error(
            400,
            super::PARSING_EXCEPTION,
            &format!("Failed to parse request body: no [{SCROLL_ID}] was named"),
        );
    };
    let held = keep_alive(
        body.get(SCROLL)
            .map(super::scalar_text)
            .or_else(|| request.parameter(SCROLL))
            .as_deref(),
    );
    // The contexts the clock has closed are closed before this one is looked up, so a walk
    // whose keep-alive ran out is answered as the missing context it is rather than served.
    domain.settle_scrolls(now);
    let Some(context) = domain.scrolls.get_mut(&scroll_id) else {
        return context_missing(&scroll_id);
    };
    let answered = context.next_page(now, held);
    let reported = Reported {
        scroll_id: context.scroll_id.clone(),
        total: context.total,
        max_score: context.max_score,
    };
    let hits: Vec<Value> = answered
        .into_iter()
        .filter_map(|document| hit(domain, &document))
        .collect();
    ok(&answer(&reported, hits))
}

/// What one page of a walk reports beside its hits.
struct Reported {
    scroll_id: String,
    total: usize,
    max_score: Option<f64>,
}

/// One hit of a page: the document as the index holds it now, or nothing at all for one the
/// cluster no longer holds.
fn hit(domain: &Domain, document: &ScrolledDocument) -> Option<Value> {
    let source = domain
        .indexes
        .get(&document.index_name)?
        .searchable()
        .find(|searchable| searchable.id == document.id)?;
    Some(json!({
        "_index": document.index_name,
        "_id": document.id,
        "_score": document.score,
        "_source": source.source.clone(),
    }))
}

/// The answer one page of a walk is: the same envelope a search answers, carrying the id the
/// next page is asked with.
fn answer(reported: &Reported, hits: Vec<Value>) -> Value {
    let mut answer = Map::new();
    answer.insert(SCROLL_ID_MEMBER.to_string(), json!(reported.scroll_id));
    answer.insert("timed_out".to_string(), json!(false));
    answer.insert(
        "_shards".to_string(),
        json!({ "total": 1, "successful": 1, "skipped": 0, "failed": 0 }),
    );
    answer.insert(
        "hits".to_string(),
        json!({
            "total": { "value": reported.total, "relation": "eq" },
            "max_score": reported.max_score,
            "hits": hits,
        }),
    );
    Value::Object(answer)
}

/// Close the contexts the request names, reporting how many were closed — which is what a
/// client does when it is finished with a walk rather than leaving the keep-alive to run out.
fn cleared(domain: &mut Domain, request: &Request<'_>, addressed: Option<&str>) -> RtResponse {
    let body = match request.json() {
        Ok(body) => body.unwrap_or_else(|| json!({})),
        Err(refusal) => return *refusal,
    };
    // `_all` closes every context this cluster holds open, which is the one reserved value
    // the clear API takes.
    if addressed == Some(state::ALL_INDEXES) {
        let closed = domain.scrolls.len();
        domain.scrolls.clear();
        return ok(&json!({ "succeeded": true, "num_freed": closed }));
    }
    let named: Vec<String> = match body.get(SCROLL_ID) {
        Some(Value::Array(listed)) => listed.iter().map(super::scalar_text).collect(),
        Some(one) => vec![super::scalar_text(one)],
        None => named_context(&body, request, addressed)
            .map(|named| vec![named])
            .unwrap_or_default(),
    };
    if named.is_empty() {
        return error(
            400,
            super::PARSING_EXCEPTION,
            &format!("Failed to parse request body: no [{SCROLL_ID}] was named"),
        );
    }
    let closed = named
        .iter()
        .filter(|scroll_id| domain.scrolls.remove(*scroll_id).is_some())
        .count();
    // A client that closes a context nobody holds has nothing to close, which the engine
    // answers as the missing context it is.
    if closed == 0 {
        return context_missing(named.first().map_or("", String::as_str));
    }
    ok(&json!({ "succeeded": true, "num_freed": closed }))
}

/// The context the request names: the body's member, the query string's, or the one the path
/// addressed.
fn named_context(
    body: &Value,
    request: &Request<'_>,
    addressed: Option<&str>,
) -> Option<String> {
    body.get(SCROLL_ID)
        .map(|named| match named {
            Value::Array(listed) => listed.first().map(super::scalar_text).unwrap_or_default(),
            one => super::scalar_text(one),
        })
        .or_else(|| request.parameter(SCROLL_ID))
        .or_else(|| addressed.map(str::to_string))
        .filter(|named| !named.is_empty())
}

/// The engine's refusal of a scroll id no open context answers: the search could not be
/// executed because the context it names is gone, which is a 404.
fn context_missing(scroll_id: &str) -> RtResponse {
    let cause = json!({
        "type": SEARCH_CONTEXT_MISSING_EXCEPTION,
        "reason": format!("No search context found for id [{scroll_id}]"),
    });
    super::rendered(
        404,
        &json!({
            "error": {
                "root_cause": [cause.clone()],
                "type": super::SEARCH_PHASE_EXECUTION_EXCEPTION,
                "reason": "all shards failed",
                "phase": "query",
                "grouped": true,
                "failed_shards": [{ "shard": -1, "index": Value::Null, "reason": cause.clone() }],
                "caused_by": cause,
            },
            "status": 404,
        }),
    )
}
