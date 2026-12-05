// SPDX-License-Identifier: CC0-1.0

//! The ALLOCATION EXPLANATION: `GET`/`POST /_cluster/allocation/explain`, which "provides an
//! explanation for a shard's current allocation" — the call a client diagnoses a YELLOW
//! cluster with.
//!
//! The shard it explains is the one the request names, and — for a request that names none —
//! the first UNASSIGNED copy of the cluster's own allocation
//! ([`crate::state::cluster_health::shard_copies`]), which is the shard a client asking "why
//! is this cluster not green" is asking about. A cluster with nothing unassigned has no such
//! shard, and the engine refuses that request rather than explaining an assigned one.
//!
//! What the explanation says follows from the one rule the allocation arithmetic states: a
//! copy of a shard needs a data node of its OWN, so a copy past the data nodes the domain's
//! topology provisions can be allocated nowhere — every node already holds a copy of that
//! shard — and that is the decision each node's decider reports.

use aws_smithy_runtime_api::http::Response as RtResponse;
use serde_json::{json, Value};

use crate::state::cluster_health::{data_nodes, shard_copies, ShardCopy};
use crate::state::{fgac, ingest, Domain};

use super::{error, guarded, index_not_found, ok, wrong_method, Request};

/// The members a request names the shard to explain with.
const INDEX_MEMBER: &str = "index";

/// See [`INDEX_MEMBER`].
const SHARD_MEMBER: &str = "shard";

/// See [`INDEX_MEMBER`] — whether the copy to explain is the primary.
const PRIMARY_MEMBER: &str = "primary";

/// `GET`/`POST /_cluster/allocation/explain`.
pub(super) fn allocation_explain_request(
    domain: &mut Domain,
    request: &Request<'_>,
) -> RtResponse {
    match request.method {
        "GET" | "POST" => guarded(
            domain,
            request,
            fgac::ACTION_ALLOCATION_EXPLAIN,
            |domain| explained(domain, request),
        ),
        _ => wrong_method(request, "GET, POST"),
    }
}

/// The explanation of the shard the request asks about.
fn explained(domain: &Domain, request: &Request<'_>) -> RtResponse {
    let body = match request.json() {
        Ok(body) => body.unwrap_or_else(|| json!({})),
        Err(refusal) => return *refusal,
    };
    let nodes = data_nodes(domain);
    let named = body.get(INDEX_MEMBER).and_then(Value::as_str);
    if let Some(index_name) = named {
        let Some(index) = domain.indexes.get(index_name) else {
            return index_not_found(index_name);
        };
        let shard = body.get(SHARD_MEMBER).and_then(Value::as_i64).unwrap_or(0);
        // "primary — if true, returns explanation for the primary shard for the given shard
        // id", and the explanation is of the primary where the request names nothing.
        let primary = body
            .get(PRIMARY_MEMBER)
            .and_then(Value::as_bool)
            .unwrap_or(true);
        // Which COPY of the shard is explained: an UNASSIGNED one where the shard has one,
        // since that is the copy a client asking why the cluster is not green is asking
        // about, and otherwise the copy as it sits.
        let copies = shard_copies(index, nodes);
        let Some(copy) = copies
            .iter()
            .find(|copy| copy.shard == shard && copy.primary == primary && copy.node.is_none())
            .or_else(|| {
                copies
                    .iter()
                    .find(|copy| copy.shard == shard && copy.primary == primary)
            })
            .copied()
        else {
            return error(
                400,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                &format!(
                    "unable to find any shards for index [{index_name}] and shard id [{shard}]"
                ),
            );
        };
        return ok(&explanation(domain, index_name, copy, nodes));
    }
    // A request that names no shard is about the cluster's own unassigned copies: the first
    // of them, in the order the allocation reports them, so two such calls explain the same
    // shard while the allocation stands.
    let unassigned = domain.indexes.values().find_map(|index| {
        shard_copies(index, nodes)
            .into_iter()
            .find(|copy| copy.node.is_none())
            .map(|copy| (index.index_name.clone(), copy))
    });
    match unassigned {
        Some((index_name, copy)) => ok(&explanation(domain, &index_name, copy, nodes)),
        // The engine's own refusal of a request it has no unassigned shard to explain: the
        // request named none, and there is none to choose.
        None => error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            "unable to find any unassigned shards to explain [ClusterAllocationExplainRequest[\
             useAnyUnassignedShard=true,includeYesDecisions?=false]]",
        ),
    }
}

/// The explanation of ONE shard copy, as the engine reports it: which copy it is, the state
/// it is in, and — for a copy with nowhere to go — the decision each data node of the
/// cluster took about it.
fn explanation(domain: &Domain, index_name: &str, copy: ShardCopy, nodes: i32) -> Value {
    let census = crate::ops::describe_domain_nodes::domain_nodes(domain);
    let node_ids: Vec<String> = census
        .iter()
        .filter(|node| node.node_type.as_deref() == Some(crate::state::NODE_TYPE_DATA))
        .filter_map(|node| node.node_id.clone())
        .collect();
    let mut explained = json!({
        "index": index_name,
        "shard": copy.shard,
        "primary": copy.primary,
        "current_state": if copy.node.is_some() { STARTED } else { UNASSIGNED },
    });
    let Some(members) = explained.as_object_mut() else {
        return explained;
    };
    if let Some(at) = copy.node {
        // An ASSIGNED copy is explained by where it sits: the node holding it, and that it
        // may stay there — which is what the engine answers for a shard that is started.
        if let Some(node) = node_ids.get(at) {
            members.insert(
                "current_node".to_string(),
                json!({ "id": node, "name": node }),
            );
        }
        members.insert("can_remain_on_current_node".to_string(), json!(YES));
        return Value::Object(members.clone());
    }
    // An UNASSIGNED copy: why it is unassigned, and the decision each node took about taking
    // it. The reason is the engine's own for a copy no allocation has ever placed — the index
    // was created asking for more copies of its shards than the cluster has nodes to hold.
    members.insert(
        "unassigned_info".to_string(),
        json!({
            "reason": INDEX_CREATED,
            "last_allocation_status": NO_ATTEMPT,
        }),
    );
    members.insert("can_allocate".to_string(), json!(NO));
    members.insert(
        "allocate_explanation".to_string(),
        json!(ALLOCATE_EXPLANATION),
    );
    let decisions: Vec<Value> = node_ids
        .iter()
        .take(usize::try_from(nodes.max(0)).unwrap_or(0))
        .map(|node| {
            json!({
                "node_id": node,
                "node_name": node,
                "node_decision": NO,
                "deciders": [{
                    "decider": SAME_SHARD_DECIDER,
                    "decision": NO_DECISION,
                    "explanation": format!(
                        "a copy of this shard is already allocated to this node [[{index_name}]\
                         [{}]]",
                        copy.shard
                    ),
                }],
            })
        })
        .collect();
    members.insert("node_allocation_decisions".to_string(), json!(decisions));
    Value::Object(members.clone())
}

/// The `current_state` of a copy sitting on a node, and of one with nowhere to go.
const STARTED: &str = "started";

/// See [`STARTED`].
const UNASSIGNED: &str = "unassigned";

/// The decider that refuses a copy of a shard a node already holds a copy of — the one rule
/// the cluster's allocation arithmetic states, under the name the engine's own registry gives
/// it.
const SAME_SHARD_DECIDER: &str = "same_shard";

/// The decisions an explanation carries: whether the copy can be allocated at all, and the
/// verdict one decider reached.
const YES: &str = "yes";

/// See [`YES`].
const NO: &str = "no";

/// The spelling a DECIDER's own verdict carries, which the engine upper-cases.
const NO_DECISION: &str = "NO";

/// Why the copy has never been allocated: it was declared when the index was created and no
/// node was ever free to take it.
const INDEX_CREATED: &str = "INDEX_CREATED";

/// What the last allocation attempt came to for such a copy: there has been none.
const NO_ATTEMPT: &str = "no_attempt";

/// The engine's own sentence for a copy no node of the cluster will take.
const ALLOCATE_EXPLANATION: &str =
    "cannot allocate because allocation is not permitted to any of the nodes";
