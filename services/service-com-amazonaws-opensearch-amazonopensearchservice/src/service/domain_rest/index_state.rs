// SPDX-License-Identifier: CC0-1.0

//! The two STATES an index is in, and the APIs that move it between them:
//! `POST /{index}/_close` and `POST /{index}/_open`.
//!
//! "A closed index is blocked for read/write operations and does not allow all operations
//! that opened indexes allow." So the state is one flag on the index record
//! ([`crate::state::Index::closed`]) — the one copy every reader of it reads — and what it
//! decides is:
//!
//! * a WRITE into a closed index meets the block closing it put there, answered as the
//!   engine answers a blocked write ([`crate::state::index_blocks::CLOSED`]);
//! * a READ of a closed index named EXPLICITLY is refused before anything is scanned
//!   ([`closed_refusal`]), while a wildcard or `_all` leaves closed indexes out of what it
//!   resolves ([`searchable`]) — which is why a cluster-wide search still answers while one
//!   of its indexes is closed;
//! * the `status` a listing row reports for the index ([`super::cat`]);
//! * the STATIC settings a client may write, which only a closed index takes
//!   ([`super::index_settings`]).
//!
//! Nothing about the index's documents changes while it is closed: opening it again makes
//! exactly the documents it held searchable again, because closing wrote none of them away.

use aws_smithy_runtime_api::http::Response as RtResponse;
use serde_json::{json, Map, Value};

use crate::state::{fgac, Domain};

use super::{guarded, ok, resolved_indexes, stable_uuid, wrong_method, Request};

/// The engine's error type for an operation that reached a closed index.
pub(super) const INDEX_CLOSED_EXCEPTION: &str = "index_closed_exception";

/// The one word the engine states about such an operation: the index is closed.
const CLOSED_REASON: &str = "closed";

/// `POST /{index}/_close`, and `POST /{index}/_open` — which of the two a request asked for
/// is `closes`.
///
/// `named` is the index patterns the path named, resolved by the ONE resolution every route
/// that names an index goes through ([`resolved_indexes`]): a name no index and no alias of
/// the domain carries is the missing index that resolution refuses, which is what makes a
/// close of a deleted index the engine's own `index_not_found_exception` rather than a
/// success over nothing.
pub(super) fn index_state_request(
    domain: &mut Domain,
    request: &Request<'_>,
    named: &str,
    closes: bool,
) -> RtResponse {
    let action = if closes {
        fgac::ACTION_CLOSE_INDEX
    } else {
        fgac::ACTION_OPEN_INDEX
    };
    match request.method {
        "POST" => guarded(domain, request, action, |domain| {
            moved(domain, request, named, closes)
        }),
        _ => wrong_method(request, "POST"),
    }
}

/// Put every index the path names in the state the request asked for, and answer what the
/// cluster acknowledged.
///
/// Idempotent, as the engine's own close and open are: an index already in that state is
/// acknowledged with the rest, because what the caller asked for is the state and not a
/// transition.
fn moved(
    domain: &mut Domain,
    request: &Request<'_>,
    named: &str,
    closes: bool,
) -> RtResponse {
    let indexes: Vec<String> = match resolved_indexes(domain, Some(named)) {
        Ok(indexes) => indexes.into_iter().map(str::to_string).collect(),
        Err(refusal) => return *refusal,
    };
    let mut touched: Vec<String> = Vec::new();
    for name in &indexes {
        if let Some(index) = domain.indexes.get_mut(name) {
            if index.closed != closes {
                index.closed = closes;
                touched.push(name.clone());
            }
        }
    }
    // Which indexes the cluster holds OPEN is part of the cluster's own state, so a change
    // to it is recorded the way the application log states one — per index really moved.
    if !touched.is_empty() {
        let change = crate::state::log_publishing::IndexChange::StateChanged { closed: closes };
        let served: Vec<crate::state::log_publishing::Served<'_>> = touched
            .iter()
            .map(|index| crate::state::log_publishing::Served::Applied {
                index: index.as_str(),
                change: change.clone(),
            })
            .collect();
        request.record_served(domain, &served);
    }
    if !closes {
        // The open answers the acknowledgement alone: what it says about each index is that
        // the index is open, which is the whole of the answer.
        return ok(&json!({ "acknowledged": true, "shards_acknowledged": true }));
    }
    // The close names each index it closed, which is what tells a client naming a pattern
    // which of the indexes it resolved are now closed.
    let mut reported = Map::new();
    for name in &indexes {
        reported.insert(name.clone(), json!({ "closed": true }));
    }
    ok(&json!({
        "acknowledged": true,
        "shards_acknowledged": true,
        "indices": Value::Object(reported),
    }))
}

/// The refusal a READ addressed to a CLOSED index earns, or `None` where every index the
/// pattern explicitly names is open.
///
/// The rule is the engine's own index resolution: an index named EXPLICITLY — by its own
/// name, or by an alias of it — must be open for a request that reads its documents, and a
/// closed one refuses the request rather than being left out of the answer; a WILDCARD
/// pattern and `_all` expand to the open indexes alone ([`searchable`]), so neither refuses.
pub(super) fn closed_refusal(domain: &Domain, pattern: &str, resolved: &[&str]) -> Option<RtResponse> {
    if expands(pattern) {
        return None;
    }
    let closed = resolved
        .iter()
        .find(|name| domain.indexes.get(**name).is_some_and(|index| index.closed))?;
    Some(closed_response(domain, closed))
}

/// The indexes of `resolved` a request that reads documents may read: every one of them for
/// an explicit name (a closed index among them having refused the request already), and the
/// OPEN ones for a pattern that expands.
pub(super) fn searchable<'a>(
    domain: &Domain,
    pattern: &str,
    resolved: Vec<&'a str>,
) -> Vec<&'a str> {
    if !expands(pattern) {
        return resolved;
    }
    resolved
        .into_iter()
        .filter(|name| domain.indexes.get(*name).is_none_or(|index| !index.closed))
        .collect()
}

/// Whether `pattern` EXPANDS to the indexes it matches — a wildcard, or the reserved name
/// for every index — rather than naming one.
fn expands(pattern: &str) -> bool {
    pattern == crate::state::ALL_INDEXES || pattern.contains('*') || pattern.contains('?')
}

/// The engine's refusal of an operation that reached the closed index `index_name`: the
/// index it met, the id the cluster gave that index, and the one word it says about it.
pub(super) fn closed_response(domain: &Domain, index_name: &str) -> RtResponse {
    let cause = json!({
        "type": INDEX_CLOSED_EXCEPTION,
        "reason": CLOSED_REASON,
        "index_uuid": stable_uuid(&format!("{}/{index_name}", domain.arn)),
        "index": index_name,
    });
    super::rendered(
        400,
        &json!({
            "error": {
                "root_cause": [cause.clone()],
                "type": INDEX_CLOSED_EXCEPTION,
                "reason": CLOSED_REASON,
                "index_uuid": cause["index_uuid"].clone(),
                "index": index_name,
            },
            "status": 400,
        }),
    )
}
