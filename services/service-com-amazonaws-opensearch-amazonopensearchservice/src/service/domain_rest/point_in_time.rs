// SPDX-License-Identifier: CC0-1.0

//! The POINT-IN-TIME half of the search surface: `POST /{index}/_search/point_in_time`, which
//! freezes the view a client is about to walk, and the `GET`/`DELETE /_search/point_in_time`
//! that report and close the readers it opened.
//!
//! A search carrying `{"pit": {"id": …}}` is answered from the documents that reader froze
//! rather than from the indexes as they stand ([`crate::state::point_in_time`]) — so a walk
//! paged with `search_after` over a reader sees each document once however much the indexes
//! change under it, which is what a point in time is for.

use std::time::{Duration, SystemTime};

use ::serde_json::{json, Value};
use aws_smithy_runtime_api::http::Response as RtResponse;

use crate::state::{self, point_in_time::PointInTime, Domain};

use super::{error, ok, wrong_method, Request};

/// The member a search names the reader it is taken against, and the members that section
/// carries: the reader's own id, and how much longer to hold it open.
pub(super) const PIT: &str = "pit";
const PIT_ID: &str = "id";
const KEEP_ALIVE: &str = "keep_alive";

/// The member the open answers the reader's id under, and the member a close names the
/// readers it closes under.
const PIT_ID_MEMBER: &str = "pit_id";

/// The engine's error type for a reader no open context answers.
const SEARCH_CONTEXT_MISSING_EXCEPTION: &str = "search_context_missing_exception";

/// `POST /{index}/_search/point_in_time`, and the `GET`/`DELETE` of the readers themselves.
///
/// `named` is the index patterns the path named, where it named any: the open freezes the
/// documents those indexes hold, and the two other methods are about the readers rather than
/// about an index.
pub(super) fn point_in_time_request(
    domain: &mut Domain,
    request: &Request<'_>,
    named: Option<&str>,
    now: SystemTime,
) -> RtResponse {
    match request.method {
        "POST" => opened(domain, request, named, now),
        "GET" => reported(domain, now),
        "DELETE" => closed(domain, request, named),
        _ => wrong_method(request, "POST, GET, DELETE"),
    }
}

/// Freeze the view the request asks for, answering the id a search names it by.
fn opened(
    domain: &mut Domain,
    request: &Request<'_>,
    named: Option<&str>,
    now: SystemTime,
) -> RtResponse {
    let indexes: Vec<String> = match super::resolved_indexes(domain, named) {
        Ok(indexes) => indexes.into_iter().map(str::to_string).collect(),
        Err(refusal) => return *refusal,
    };
    if indexes.is_empty() {
        return error(
            400,
            state::ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            "index is missing",
        );
    }
    domain.settle_readers(now);
    if domain.readers.len() >= state::point_in_time::READER_QUOTA {
        return error(
            400,
            super::PARSING_EXCEPTION,
            &format!(
                "Trying to create too many point in time contexts. Must be less than or equal \
                 to: [{}]. This limit can be set by changing the \
                 [search.max_open_pit_context] setting.",
                state::point_in_time::READER_QUOTA
            ),
        );
    }
    let keep_alive = asked_keep_alive(request.parameter(KEEP_ALIVE).as_deref());
    let named: Vec<&str> = indexes.iter().map(String::as_str).collect();
    let frozen = domain.frozen_documents(&named);
    let pit_id = ::uuid::Uuid::new_v4().simple().to_string();
    domain.readers.insert(
        pit_id.clone(),
        PointInTime {
            pit_id: pit_id.clone(),
            frozen,
            created_at: now,
            keep_alive,
            expires_at: now.checked_add(keep_alive).unwrap_or(now),
        },
    );
    ok(&json!({
        PIT_ID_MEMBER: pit_id,
        "_shards": { "total": 1, "successful": 1, "skipped": 0, "failed": 0 },
        "creation_time": state::epoch_millis(now),
    }))
}

/// The readers this cluster is holding open, as the listing reports them.
fn reported(domain: &mut Domain, now: SystemTime) -> RtResponse {
    domain.settle_readers(now);
    let pits: Vec<Value> = domain
        .readers
        .values()
        .map(|reader| {
            json!({
                PIT_ID_MEMBER: reader.pit_id,
                "creation_time": state::epoch_millis(reader.created_at),
                KEEP_ALIVE: u64::try_from(reader.keep_alive.as_millis()).unwrap_or(u64::MAX),
            })
        })
        .collect();
    ok(&json!({ "pits": pits }))
}

/// Close the readers the request names, reporting what became of each.
fn closed(domain: &mut Domain, request: &Request<'_>, named: Option<&str>) -> RtResponse {
    let body = match request.json() {
        Ok(body) => body.unwrap_or_else(|| json!({})),
        Err(refusal) => return *refusal,
    };
    // `_all` closes every reader this cluster holds open, which is the one reserved value the
    // close API takes.
    if named == Some(state::ALL_INDEXES) {
        let closed: Vec<Value> = domain
            .readers
            .keys()
            .map(|pit_id| json!({ PIT_ID_MEMBER: pit_id, "successful": true }))
            .collect();
        domain.readers.clear();
        return ok(&json!({ "pits": closed }));
    }
    let asked: Vec<String> = match body.get(PIT_ID_MEMBER) {
        Some(Value::Array(listed)) => listed.iter().map(super::scalar_text).collect(),
        Some(one) => vec![super::scalar_text(one)],
        None => Vec::new(),
    };
    if asked.is_empty() {
        return error(
            400,
            super::PARSING_EXCEPTION,
            &format!("Failed to parse request body: no [{PIT_ID_MEMBER}] was named"),
        );
    }
    let pits: Vec<Value> = asked
        .iter()
        .map(|pit_id| {
            json!({
                PIT_ID_MEMBER: pit_id,
                "successful": domain.readers.remove(pit_id).is_some(),
            })
        })
        .collect();
    ok(&json!({ "pits": pits }))
}

/// The keep-alive `asked` names, bounded by what one reader may be held for, and the
/// reader's own default where the request names none.
fn asked_keep_alive(asked: Option<&str>) -> Duration {
    asked
        .map(str::trim)
        .filter(|asked| !asked.is_empty())
        .and_then(state::engine_duration)
        .unwrap_or(state::scrolls::DEFAULT_SCROLL_KEEP_ALIVE)
        .min(state::point_in_time::MAX_READER_KEEP_ALIVE)
}

/// The reader the search body `body` names, where it names one at all — and the engine's
/// refusal of an id no open reader answers, because a search of a view that is gone is
/// answered by nothing rather than by the indexes as they stand now.
pub(super) fn requested<'d>(
    domain: &'d Domain,
    body: &Value,
) -> Result<Option<&'d PointInTime>, Box<RtResponse>> {
    let Some(named) = named_reader(body) else {
        return Ok(None);
    };
    // The id is DECODED before any context is looked up, so an id that is not one a reader
    // can be identified by at all is a malformed ARGUMENT and not a reader that is gone: the
    // two are different failures and a client tells them apart by the status.
    if !well_formed(&named) {
        return Err(Box::new(error(
            400,
            state::ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            &format!("invalid id: [{named}]"),
        )));
    }
    match domain.readers.get(&named) {
        Some(reader) => Ok(Some(reader)),
        None => Err(Box::new(context_missing(&named))),
    }
}

/// Whether `pit_id` is an id a point-in-time reader of this cluster can be identified by —
/// the form the open mints ([`opened`]).
///
/// A reader id is not a name a caller chooses: the open encodes the reader's identity into
/// it and a search DECODES it, so an id outside that form carries no identity to decode and
/// names no reader — on any cluster, not just one this reader set happens not to hold.
fn well_formed(pit_id: &str) -> bool {
    pit_id.len() == READER_ID_LENGTH && ::uuid::Uuid::parse_str(pit_id).is_ok()
}

/// How many characters the id the open mints carries ([`opened`]): the simple form of the
/// identity it encodes.
const READER_ID_LENGTH: usize = 32;

/// Hold the reader a search names open for the keep-alive that search asked for.
///
/// A search through a reader is what keeps it alive, exactly as a page of a scroll keeps its
/// context alive: the walk a client is in the middle of outlives the span its open named.
pub(super) fn touched(domain: &mut Domain, request: &Request<'_>, now: SystemTime) {
    let Ok(Some(body)) = request.json() else {
        return;
    };
    let Some(named) = named_reader(&body) else {
        return;
    };
    let keep_alive = asked_keep_alive(
        body.get(PIT)
            .and_then(|pit| pit.get(KEEP_ALIVE))
            .map(super::scalar_text)
            .as_deref(),
    );
    if let Some(reader) = domain.readers.get_mut(&named) {
        reader.held_for(now, keep_alive);
    }
}

/// The reader id the search body names, or `None` for a search that names none.
fn named_reader(body: &Value) -> Option<String> {
    let pit = body.get(PIT)?;
    let named = pit
        .get(PIT_ID)
        .or_else(|| pit.get(PIT_ID_MEMBER))
        .map_or_else(|| super::scalar_text(pit), super::scalar_text);
    (!named.is_empty()).then_some(named)
}

/// The engine's refusal of a reader id no open context answers: the search could not be
/// executed because the view it names is gone.
fn context_missing(pit_id: &str) -> RtResponse {
    let cause = json!({
        "type": SEARCH_CONTEXT_MISSING_EXCEPTION,
        "reason": format!("No search context found for id [{pit_id}]"),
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
