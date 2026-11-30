// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `list_nodes_summary` operation.
//!
//! The `@generated` marker is absent on purpose, and this file is HAND-WRITTEN at a
//! generated path: the published model snapshot beside it is kept EXACTLY as shipped, and
//! the two shapes whose published value set is not the one the service admits —
//! `NodeAttributeName`, which the snapshot declares with eight node attributes where the
//! service admits three more, the ones a node's extensions are described by, and
//! `NodeTypeName`, which it declares with the node data type alone where the service admits
//! the extension type beside it — are reached
//! through the small overlay model `smithy-model/local-additions.json` instead (see
//! `smithy-model/LOCAL-ADDITIONS.md`). The overlay restates the one structure that carries
//! those members against the snapshot's own target shapes, so every other part of it — the
//! member names, the required markers, the nested aggregator list and its length bound — is
//! captured exactly as the snapshot spells it, and only those two value sets are the
//! service's.
//! Nothing about the wire is hand-written: the member names, the shape ids and the
//! constraints all come from a model file.
//!
//! Only `NodeAggregator` is declared from the overlay, and that is enough for both halves of
//! each member's behaviour: a nested structure is validated and read against its OWN schema
//! (the framework's walk writes a list element with the element struct's own `SCHEMA`), so
//! the input below keeps coming from the snapshot and still carries the value sets the
//! overlay declares, at every nesting depth.
//!
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-ssm-amazonssm.json");

#[smithy_macros::smithy(shape = "com.amazonaws.ssm#ListNodesSummaryRequest")]
#[derive(Debug, Clone, Default)]
pub struct ListNodesSummaryInput {
    pub sync_name: Option<String>,
    pub filters: Option<Vec<NodeFilter>>,
    pub aggregators: Vec<NodeAggregator>,
    pub next_token: Option<String>,
    pub max_results: Option<i32>,
}

/// One aggregator of a node summary, declared from the overlay model — the shape whose
/// attribute and type-name members target the enumerated types the snapshot declares short
/// (see the module docs).
#[smithy_macros::smithy(
    shape = "com.amazonaws.ssm#NodeAggregator",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct NodeAggregator {
    pub aggregator_type: String,
    pub type_name: String,
    pub attribute_name: String,
    pub aggregators: Option<Vec<NodeAggregator>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ssm#ListNodesSummaryResult")]
#[derive(Debug, Clone, Default)]
pub struct ListNodesSummaryOutput {
    pub summary: Option<Vec<std::collections::HashMap<String, String>>>,
    pub next_token: Option<String>,
}

/// The values the overlay's `NodeAttributeName` enum declares, in the form every generated
/// enum value list takes — the catalogue the aggregation path reads an attribute from
/// ([`crate::state::node_summary::aggregator_rejection`]).
///
/// Written out here because the shape is reached through the overlay rather than through the
/// snapshot, whose own catalogue
/// ([`NODE_ATTRIBUTE_NAME_VALUES`](super::shared_types::NODE_ATTRIBUTE_NAME_VALUES)) is short
/// of the three attributes the service admits beyond it;
/// `tests/all/node_attribute_local_addition.rs` checks this list against the overlay file
/// itself.
pub const ADMITTED_NODE_ATTRIBUTE_NAMES: &[&str] = &[
    "AgentVersion",
    "AvailabilityZone",
    "ExtensionId",
    "ExtensionStatus",
    "ExtensionVersion",
    "PlatformName",
    "PlatformType",
    "PlatformVersion",
    "Region",
    "ResourceType",
    "SourceType",
];

/// The values the overlay's `NodeTypeName` enum declares, in the form every generated enum
/// value list takes — the catalogue the aggregation path reads a data type name from
/// ([`crate::state::node_summary::aggregator_rejection`]).
///
/// Written out here for the reason [`ADMITTED_NODE_ATTRIBUTE_NAMES`] is: the shape is reached
/// through the overlay rather than through the snapshot, whose own catalogue
/// ([`NODE_TYPE_NAME_VALUES`](super::shared_types::NODE_TYPE_NAME_VALUES)) is short of the
/// extension type the service admits beyond it;
/// `tests/all/node_attribute_local_addition.rs` checks this list against the overlay file
/// itself.
pub const ADMITTED_NODE_TYPE_NAMES: &[&str] = &["Extension", "Instance"];
