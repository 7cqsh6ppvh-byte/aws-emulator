// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `list_associations` operation.
//!
//! The `@generated` marker is absent on purpose, and this file is HAND-WRITTEN at a
//! generated path: the published model snapshot beside it is kept EXACTLY as shipped, and the
//! one shape whose published value set is not the one the service admits —
//! `AssociationFilterKey`, which the snapshot declares with nine filter keys where the
//! service admits the step name a per-node execution reports beside them — is reached through
//! the small overlay model `smithy-model/local-additions.json` instead (see
//! `smithy-model/LOCAL-ADDITIONS.md`). The overlay restates the one structure that carries
//! that member against the snapshot's own target shapes, so every other part of it — the
//! member names, the required markers and the filter value's length floor — is captured
//! exactly as the snapshot spells it, and only that value set is the service's.
//! Nothing about the wire is hand-written: the member names, the shape ids and the
//! constraints all come from a model file.
//!
//! Only `AssociationFilter` is declared from the overlay, and that is enough for both halves
//! of the member's behaviour: a nested structure is validated and read against its OWN schema
//! (the framework's walk writes a list element with the element struct's own `SCHEMA`), so
//! the input below keeps coming from the snapshot and still carries the value set the overlay
//! declares.
//!
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-ssm-amazonssm.json");

#[smithy_macros::smithy(shape = "com.amazonaws.ssm#ListAssociationsRequest")]
#[derive(Debug, Clone, Default)]
pub struct ListAssociationsInput {
    pub association_filter_list: Option<Vec<AssociationFilter>>,
    pub max_results: Option<i32>,
    pub next_token: Option<String>,
}

/// One criterion of an association listing, declared from the overlay model — the shape whose
/// `key` targets the enumerated type the snapshot declares short (see the module docs).
#[smithy_macros::smithy(
    shape = "com.amazonaws.ssm#AssociationFilter",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct AssociationFilter {
    pub key: String,
    pub value: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ssm#ListAssociationsResult")]
#[derive(Debug, Clone, Default)]
pub struct ListAssociationsOutput {
    pub associations: Option<Vec<Association>>,
    pub next_token: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ssm#Association")]
#[derive(Debug, Clone, Default)]
pub struct Association {
    pub name: Option<String>,
    pub instance_id: Option<String>,
    pub association_id: Option<String>,
    pub association_version: Option<String>,
    pub document_version: Option<String>,
    pub targets: Option<Vec<Target>>,
    pub last_execution_date: Option<::aws_smithy_types::DateTime>,
    pub overview: Option<AssociationOverview>,
    pub schedule_expression: Option<String>,
    pub association_name: Option<String>,
    pub schedule_offset: Option<i32>,
    pub duration: Option<i32>,
    pub target_maps: Option<Vec<std::collections::HashMap<String, Vec<String>>>>,
}

/// The values the overlay's `AssociationFilterKey` enum declares, in the form every generated
/// enum value list takes — the catalogue the listing reads a filter key from
/// ([`crate::state::associations::is_association_filter_key`]).
///
/// Written out here because the shape is reached through the overlay rather than through the
/// snapshot, whose own catalogue
/// ([`ASSOCIATION_FILTER_KEY_VALUES`](super::shared_types::ASSOCIATION_FILTER_KEY_VALUES)) is
/// short of the key the service admits beyond it;
/// `tests/all/association_filter_local_addition.rs` checks this list against the overlay file
/// itself.
pub const ADMITTED_ASSOCIATION_FILTER_KEYS: &[&str] = &[
    "AssociationId",
    "AssociationName",
    "AssociationStatusName",
    "CloudConnectorId",
    "InstanceId",
    "LastExecutedAfter",
    "LastExecutedBefore",
    "Name",
    "PluginName",
    "ResourceGroupName",
];
