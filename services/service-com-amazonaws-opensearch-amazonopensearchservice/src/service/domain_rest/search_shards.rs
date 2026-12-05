// SPDX-License-Identifier: CC0-1.0

//! The SHARD PLAN of a search: `GET /{index}/_search_shards`, which "returns the indices and
//! shards that a search request would be run against" — and so which shard a ROUTING value
//! selects, the one way a client can see where a document with custom routing is pinned.
//!
//! Every value is the allocation the cluster's own reading computes from the index's shard
//! settings and the data nodes its topology provisions
//! ([`crate::state::cluster_health::shard_copies`]) — the same reading the cluster health,
//! the shard listing and a write's `_shards` summary are computed from — so the plan a client
//! reads and the rows a shard listing reports describe one cluster.
//!
//! A request naming a `routing` value is planned over the shards those values HASH to
//! ([`crate::state::cluster_health::routed_shard`], the engine's own routing function), which
//! is what pins a routed read to one shard; a request naming none is planned over every shard
//! of the named indexes.

use aws_smithy_runtime_api::http::Response as RtResponse;
use serde_json::{json, Map, Value};

use crate::state::cluster_health::{data_nodes, routed_shard, shard_copies};
use crate::state::{fgac, Domain};

use super::{guarded, ok, resolved_indexes, wrong_method, Request};

/// The parameter a request pins the plan to the shards one or more routing values select
/// with.
const ROUTING: &str = "routing";

/// What a shard copy's `state` reports once it sits on a node, and what a copy the topology
/// has no node for reports — the two states this cluster's allocation leaves a copy in, named
/// as the engine names them.
const STARTED: &str = "STARTED";

/// See [`STARTED`].
const UNASSIGNED: &str = "UNASSIGNED";

/// `GET /{index}/_search_shards`, and the cluster-wide form that plans over every index.
pub(super) fn search_shards_request(
    domain: &mut Domain,
    request: &Request<'_>,
    named: Option<&str>,
) -> RtResponse {
    match request.method {
        "GET" | "POST" => guarded(domain, request, fgac::ACTION_SEARCH_SHARDS, |domain| {
            planned(domain, request, named)
        }),
        _ => wrong_method(request, "GET, POST"),
    }
}

/// The plan itself: the nodes the shards sit on, the indexes the request resolved to, and one
/// group of copies per shard the search would be sent to.
fn planned(domain: &Domain, request: &Request<'_>, named: Option<&str>) -> RtResponse {
    let indexes: Vec<String> = match resolved_indexes(domain, named) {
        Ok(indexes) => indexes.into_iter().map(str::to_string).collect(),
        Err(refusal) => return *refusal,
    };
    // A CLOSED index is searched by nothing, so it is no part of a plan either: the same
    // reading every read of this surface takes of it ([`super::index_state`]).
    if let Some(pattern) = named {
        let resolved: Vec<&str> = indexes.iter().map(String::as_str).collect();
        if let Some(refusal) = super::index_state::closed_refusal(domain, pattern, &resolved) {
            return refusal;
        }
    }
    let census = crate::ops::describe_domain_nodes::domain_nodes(domain);
    let node_ids: Vec<String> = census
        .iter()
        .filter(|node| node.node_type.as_deref() == Some(crate::state::NODE_TYPE_DATA))
        .filter_map(|node| node.node_id.clone())
        .collect();
    let nodes = data_nodes(domain);
    // The routing values the request names, each of which selects ONE shard of every index
    // the plan covers.
    let routing: Vec<String> = request
        .parameter(ROUTING)
        .map(|named| {
            named
                .split(',')
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut reported_indexes = Map::new();
    let mut groups: Vec<Value> = Vec::new();
    let mut reported_nodes = Map::new();
    for name in &indexes {
        let Some(index) = domain.indexes.get(name) else {
            continue;
        };
        reported_indexes.insert(name.clone(), json!({}));
        let shards = crate::state::cluster_health::setting_number(
            &index.schema,
            crate::state::cluster_health::NUMBER_OF_SHARDS,
        )
        .unwrap_or(1)
        .max(1);
        // Which of the index's shards the search would reach: the ones the routing values
        // hash to, and every shard for a request that named no routing.
        let selected: Option<Vec<i64>> = (!routing.is_empty()).then(|| {
            routing
                .iter()
                .map(|value| routed_shard(value, shards))
                .collect()
        });
        let mut per_shard: ::std::collections::BTreeMap<i64, Vec<Value>> =
            ::std::collections::BTreeMap::new();
        for copy in shard_copies(index, nodes) {
            if selected
                .as_ref()
                .is_some_and(|selected| !selected.contains(&copy.shard))
            {
                continue;
            }
            let node = copy.node.and_then(|at| node_ids.get(at).cloned());
            if let Some(node) = &node {
                reported_nodes.insert(node.clone(), json!({ "name": node }));
            }
            let reported = json!({
                "state": if node.is_some() { STARTED } else { UNASSIGNED },
                "primary": copy.primary,
                "node": node.clone().map_or(Value::Null, Value::String),
                // Nothing here relocates a shard: a copy sits where the allocation put it.
                "relocating_node": Value::Null,
                "shard": copy.shard,
                "index": name,
            });
            per_shard.entry(copy.shard).or_default().push(reported);
        }
        // One group per shard, in shard order and the primary of each before its replicas —
        // the order the allocation itself reports them in.
        groups.extend(per_shard.into_values().map(Value::Array));
    }
    ok(&json!({
        "nodes": Value::Object(reported_nodes),
        "indices": Value::Object(reported_indexes),
        "shards": groups,
    }))
}
