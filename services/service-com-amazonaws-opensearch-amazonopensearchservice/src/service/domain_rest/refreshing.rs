// SPDX-License-Identifier: CC0-1.0

//! The REFRESH a request asks for: the `refresh` parameter a write carries, and the
//! `_refresh` API a client publishes an index's writes with.
//!
//! A write goes into the index; what a SEARCH of that index sees is the view its last
//! refresh published ([`state::index_refresh`]). Which refresh publishes a given write is
//! what this module reads off the request:
//!
//! * `?refresh=true` — and the parameter sent with no value at all — refreshes the index the
//!   write landed in before the write answers, so the write is searchable the moment the
//!   caller is told it was taken;
//! * `?refresh=wait_for` makes the caller wait for the refresh that publishes it, which is
//!   the same promise to the caller: by the time it is answered, the write is searchable;
//! * `?refresh=false`, and a write that carries no parameter, leave the write for the
//!   refresh the clock owes the index.
//!
//! `POST /{index}/_refresh` publishes the writes the indexes it names are holding, which is
//! what a bulk loader calls once at the end of a load it disabled refreshing for.

use ::aws_smithy_runtime_api::http::Response as RtResponse;
use ::serde_json::json;

use crate::state::{fgac, ingest, Domain};

use super::{
    assigned_replicas, data_nodes, error, guarded, index_not_found, ok, setting_number, Request,
    MAX_SHARDS_PER_INDEX, NUMBER_OF_REPLICAS, NUMBER_OF_SHARDS,
};

/// What a write's `refresh` parameter asks the cluster to do with the write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AskedRefresh {
    /// Nothing: the write is published by the refresh the clock owes its index.
    Owed,
    /// A refresh of the index the write landed in, before the write is answered.
    Now,
}

/// The two values of the parameter that ask for a refresh NOW, beside the parameter sent
/// with no value: `true`, and the `wait_for` that makes the caller wait for the refresh
/// which publishes its write.
const REFRESH_NOW: [&str; 2] = ["true", "wait_for"];

/// The one value that asks for none.
const REFRESH_NOT_NOW: &str = "false";

/// What `request`'s `refresh` parameter asks for, or the engine's refusal of a value that is
/// no value for it.
///
/// The parameter takes `true`, `false`, `wait_for` and the empty value the bare form carries,
/// and the engine refuses every other value by NAME — so the write is refused with what the
/// engine says about such a value, before anything is stored, rather than taken with a
/// parameter nothing read.
pub(super) fn asked(request: &Request<'_>) -> Result<AskedRefresh, Box<RtResponse>> {
    let Some(written) = request.parameter("refresh") else {
        // The parameter named with no value at all asks for the refresh; a request that
        // does not name it leaves the write for the refresh the clock owes.
        return Ok(if request.bare_parameter("refresh") {
            AskedRefresh::Now
        } else {
            AskedRefresh::Owed
        });
    };
    // An empty value is the same form written out, and is read the same way.
    if written.is_empty() || REFRESH_NOW.contains(&written.as_str()) {
        return Ok(AskedRefresh::Now);
    }
    if written == REFRESH_NOT_NOW {
        return Ok(AskedRefresh::Owed);
    }
    Err(Box::new(error(
        400,
        ingest::ILLEGAL_ARGUMENT_EXCEPTION,
        &format!("Unknown value for refresh: [{written}]."),
    )))
}

/// Publish the writes the index `index_name` is holding where the request asked for a
/// refresh, after that request's own write has landed in it.
///
/// A refresh is of the INDEX and not of one document: the engine publishes everything the
/// shard is holding, so a write asking for one publishes the writes beside it too.
pub(super) fn publish(domain: &mut Domain, index_name: &str, asked: AskedRefresh) {
    if asked == AskedRefresh::Owed {
        return;
    }
    if let Some(index) = domain.indexes.get_mut(index_name) {
        index.publish_writes();
    }
}

/// `GET`/`POST /_refresh` and `POST /{index}/_refresh`: publish the writes the indexes the
/// path names are holding, and report the shards the refresh ran on.
///
/// A refresh "makes recent operations performed on one or more indices available for
/// search": what it changes is which documents a search of those indexes sees
/// ([`state::index_refresh`]) — no document's own revision moves — and what it answers is
/// the shard summary, computed from each index's own settings and the nodes the domain has,
/// the same arithmetic the cluster health and a write's `_shards` are computed with.
pub(super) fn refresh_request(
    domain: &mut Domain,
    request: &Request<'_>,
    index_name: Option<&str>,
) -> RtResponse {
    match request.method {
        "GET" | "POST" => guarded(domain, request, fgac::ACTION_REFRESH, |domain| {
            refreshed(domain, index_name)
        }),
        _ => super::wrong_method(request, "GET, POST"),
    }
}

/// The refresh itself, once the cluster has authorized it.
fn refreshed(domain: &mut Domain, index_name: Option<&str>) -> RtResponse {
    let named: Vec<String> = match index_name {
        None => domain.indexes.keys().cloned().collect(),
        Some(name) => {
            let resolved = domain.resolved_indexes(name);
            if resolved.is_empty() {
                return index_not_found(name);
            }
            resolved.into_iter().collect()
        }
    };
    let nodes = data_nodes(domain);
    let mut total = 0_i64;
    let mut successful = 0_i64;
    for name in &named {
        let Some(index) = domain.indexes.get_mut(name) else {
            continue;
        };
        // What the refresh DOES: every write this index is holding enters the view a search
        // of it reads.
        index.publish_writes();
        // Both counts come from the index's own settings, which a caller wrote, so both are
        // clamped before they are multiplied out.
        let shards = setting_number(&index.schema, NUMBER_OF_SHARDS)
            .unwrap_or(1)
            .clamp(1, MAX_SHARDS_PER_INDEX);
        let copies = setting_number(&index.schema, NUMBER_OF_REPLICAS)
            .unwrap_or(1)
            .clamp(0, MAX_SHARDS_PER_INDEX);
        // A replica copy needs a node other than the one holding its primary, so only the
        // copies the cluster's other nodes can carry are refreshed.
        let assigned = assigned_replicas(copies, nodes);
        total = total.saturating_add(shards.saturating_mul(copies.saturating_add(1)));
        successful = successful.saturating_add(shards.saturating_mul(assigned.saturating_add(1)));
    }
    ok(&json!({
        "_shards": { "total": total, "successful": successful, "failed": 0 },
    }))
}
