// SPDX-License-Identifier: CC0-1.0

//! The MULTI-SEARCH API: `POST /_msearch`, and the index-scoped form, which "lets you
//! bundle multiple search requests in a single request".
//!
//! The body is the newline-delimited stream of a HEADER line and a SEARCH line per slot,
//! and the answer is POSITIONAL: `responses[i]` is what slot `i` came to. Each slot is
//! served by the surface's own search ([`super::search`]) against the indexes its own header
//! names, so a slot answers exactly what the same request sent to `_search` would — and a
//! slot the cluster REFUSES carries its own error and its own status while every sibling
//! still carries its hits, because the multi-search is one request per slot and not one
//! request over all of them. Nothing about a failing slot changes the status of the whole,
//! which is what lets a client batch searches without losing the ones that succeeded.

use std::time::{Instant, SystemTime};

use aws_smithy_runtime_api::http::Response as RtResponse;
use serde_json::{json, Map, Value};

use crate::state::{fgac, ingest, Domain};

use super::{error, guarded, ok, wrong_method, CrossCluster, Request};

/// How many searches ONE multi-search may carry.
///
/// The emulator's OWN bound on the work one request does, like the bulk API's own
/// ([`super::bulk`]), and the one factor this API adds: a slot is a search, and what a
/// search may spend per DOCUMENT and per byte of analyzed text is already the whole client
/// request's rather than each slot's ([`super::Work`]), so what this bounds is the work a
/// slot pays for on its own account — reading and compiling its own search source, and the
/// script engine a slot declaring `script_fields` stands up and drops again. The product is
/// therefore this constant times one search's own parse, which is why it is a small number
/// and not the thousands of actions the bulk stream admits.
const MAX_SEARCHES: usize = 10;

/// The most bytes the whole answer may carry, over every slot.
///
/// The emulator's OWN bound, and the one the slot count leaves open: each slot answers at
/// most its index's own result window, so without this the bytes one request is answered
/// with would be that window times a count the body chose. The cap is the one a request body
/// is read under ([`super::MAX_REQUEST_BODY_BYTES`]), so a multi-search answers at most what
/// this cluster would take in; a request that reaches it is refused rather than answered
/// with part of the batch.
const MAX_ANSWER_BYTES: usize = super::MAX_REQUEST_BODY_BYTES;

/// The member the answer carries the per-slot results in, in the order the body named them.
const RESPONSES: &str = "responses";

/// The member each slot carries its own HTTP status in — what tells a client which slot
/// failed.
const STATUS: &str = "status";

/// The header member naming the indexes one slot searches, as one name, a comma-separated
/// list or an array of them.
const INDEX_MEMBER: &str = "index";

/// The header member naming the ROUTING the slot's search is sent on — which selects the
/// shards it reads ([`super::ROUTING_PARAMETER`]), so it is carried through to the slot's
/// own search rather than dropped.
const ROUTING_MEMBER: &str = "routing";

/// `POST /_msearch`, and the form whose path names the indexes a slot that names none
/// searches.
pub(super) fn msearch_request(
    domain: &mut Domain,
    request: &Request<'_>,
    default_index: Option<&str>,
    files: &crate::state::analysis::PackageFiles,
    now: SystemTime,
) -> RtResponse {
    match request.method {
        "GET" | "POST" => guarded(domain, request, fgac::ACTION_MULTI_SEARCH, |domain| {
            msearch(domain, request, default_index, files, now)
        }),
        _ => wrong_method(request, "GET, POST"),
    }
}

/// One slot of the stream: the indexes it searches, the parameters its header carries and
/// the search body that followed the header.
struct Slot {
    /// The indexes the slot searches, as a search path spells them — the header's own
    /// `index`, or the indexes the path named, or every index of the cluster for a slot that
    /// names neither.
    index_name: String,
    /// The QUERY STRING the slot's own search is read against: the routing its header named,
    /// and the enclosing request's own query string where the header named none — so
    /// `_msearch?routing=k` applies to every slot and a header may narrow its own.
    query: String,
    /// The slot's own search body, rendered as the bytes the search reads it from.
    body: Vec<u8>,
}

/// Serve every slot of the stream, in the order the body carries them.
fn msearch(
    domain: &mut Domain,
    request: &Request<'_>,
    default_index: Option<&str>,
    files: &crate::state::analysis::PackageFiles,
    now: SystemTime,
) -> RtResponse {
    let started = Instant::now();
    let slots = match parse(request, default_index) {
        Ok(slots) => slots,
        Err(refusal) => return *refusal,
    };
    let mut answered: Vec<Value> = Vec::new();
    let mut rendered = 0_usize;
    for slot in &slots {
        let served = served(domain, request, slot, files, now);
        // What the answer has cost so far, charged as each slot is served: past the cap the
        // request is refused rather than answered with the slots that fitted.
        rendered = rendered.saturating_add(super::rendered_bytes(&served));
        if rendered > MAX_ANSWER_BYTES {
            return error(
                400,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                &format!(
                    "a multi-search answers at most {MAX_ANSWER_BYTES} bytes over at most \
                     {MAX_SEARCHES} searches"
                ),
            );
        }
        answered.push(served);
    }
    let took = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    ok(&json!({ "took": took, RESPONSES: answered }))
}

/// What ONE slot came to, as the positional answer carries it: the search's own answer with
/// the status beside it, and — for a slot the cluster refused — that refusal's own document
/// and status, so the slot says which search failed and why.
fn served(
    domain: &mut Domain,
    request: &Request<'_>,
    slot: &Slot,
    files: &crate::state::analysis::PackageFiles,
    now: SystemTime,
) -> Value {
    // The slot is a search of its own: the request it is served as carries the slot's own
    // path segments and body, and everything about who is asking and when stays the
    // enclosing request's ([`Request::slice`]).
    let segments = vec![slot.index_name.clone(), "_search".to_string()];
    let slice = request.slice(segments, &slot.query, &slot.body);
    let answer = super::search(
        domain,
        &slice,
        &slot.index_name,
        &CrossCluster::default(),
        files,
        now,
    );
    request.absorb(slice);
    let status = answer.status().as_u16();
    let body: Value = ::serde_json::from_slice(answer.body().bytes().unwrap_or_default())
        .unwrap_or_else(|_| json!({}));
    let mut reported = match body {
        Value::Object(members) => members,
        other => {
            let mut wrapped = Map::new();
            wrapped.insert(RESPONSES.to_string(), other);
            wrapped
        }
    };
    // The STATUS is the slot's own, which is the one member the multi-search adds to what
    // the search answered: an error document already carries it, and a served search did
    // not.
    reported.insert(STATUS.to_string(), json!(status));
    Value::Object(reported)
}

/// Read the newline-delimited stream of header and search lines the body carries.
///
/// A body that is not that stream is the whole request's own failure, for the reason a
/// malformed bulk stream is ([`super::bulk`]): there is no slot for a line the engine could
/// not read to be reported against.
fn parse(
    request: &Request<'_>,
    default_index: Option<&str>,
) -> Result<Vec<Slot>, Box<RtResponse>> {
    let body = ::std::str::from_utf8(request.body).map_err(|failed| {
        Box::new(error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            &format!("failed to parse the msearch request body: {failed}"),
        ))
    })?;
    let lines: Vec<&str> = body
        .split('\n')
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return Err(Box::new(error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            "request body or source parameter is required",
        )));
    }
    let mut slots: Vec<Slot> = Vec::new();
    let mut at = 0_usize;
    while at < lines.len() {
        if slots.len() >= MAX_SEARCHES {
            return Err(Box::new(error(
                400,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                &format!("a multi-search request may carry at most {MAX_SEARCHES} searches"),
            )));
        }
        let header: Value = ::serde_json::from_str(lines[at]).map_err(|failed| {
            Box::new(error(
                400,
                super::PARSE_EXCEPTION,
                &format!("failed to parse: {failed}"),
            ))
        })?;
        if !header.is_object() {
            return Err(Box::new(error(
                400,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                "Malformed action/metadata line [1], expected START_OBJECT but found [VALUE]",
            )));
        }
        // "the header is followed by the search body": a header with no search line after it
        // is a stream the engine will not read, which is what the terminating newline is
        // about.
        let Some(line) = lines.get(at.saturating_add(1)) else {
            return Err(Box::new(error(
                400,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                "The msearch request must be terminated by a newline [\n]",
            )));
        };
        let searched: Value = ::serde_json::from_str(line).map_err(|failed| {
            Box::new(error(
                400,
                super::PARSE_EXCEPTION,
                &format!("failed to parse: {failed}"),
            ))
        })?;
        slots.push(Slot {
            index_name: named_indexes(&header, default_index),
            query: slot_query(&header, request),
            body: ::serde_json::to_vec(&searched).unwrap_or_default(),
        });
        at = at.saturating_add(2);
    }
    Ok(slots)
}

/// The query string one slot's search is read against: the `routing` its header named, and
/// the enclosing request's own query string where the header named none.
///
/// The routing a search carries decides WHICH SHARDS it reads
/// ([`super::ROUTING_PARAMETER`]), so a slot that names one must be answered from those
/// shards and not from every shard of its indexes. The value is written back as a parameter
/// value, percent-encoded as the wire carries one, so a routing value holding a character
/// that would divide a query string reaches the search as the value the header named.
fn slot_query(header: &Value, request: &Request<'_>) -> String {
    let named = header
        .get(ROUTING_MEMBER)
        .map(super::scalar_text)
        .filter(|named| !named.is_empty());
    match named {
        Some(named) => format!(
            "{ROUTING_MEMBER}={}",
            ::percent_encoding::utf8_percent_encode(&named, ::percent_encoding::NON_ALPHANUMERIC)
        ),
        None => request.query.to_string(),
    }
}

/// The indexes one slot searches: its header's own `index` — one name, a comma-separated
/// list or an array of names — or the indexes the path named, and every index of the cluster
/// for a slot that names neither, exactly as a `_search` with no index in its path reads.
fn named_indexes(header: &Value, default_index: Option<&str>) -> String {
    let named = match header.get(INDEX_MEMBER) {
        Some(Value::String(one)) => Some(one.clone()),
        Some(Value::Array(listed)) => {
            let names: Vec<String> = listed
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            (!names.is_empty()).then(|| names.join(","))
        }
        _ => None,
    };
    named
        .or_else(|| default_index.map(str::to_string))
        .unwrap_or_else(|| crate::state::ALL_INDEXES.to_string())
}
