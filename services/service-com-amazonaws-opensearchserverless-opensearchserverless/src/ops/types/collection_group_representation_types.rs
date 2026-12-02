// SPDX-License-Identifier: CC0-1.0

//! The three structures a collection-group response carries — the create detail, the read
//! detail and the listing row — declared here rather than beside the operations that
//! render them.
//!
//! AWS answers every one of them with a `storageConfiguration` object the published model
//! snapshot declares on none of them and whose shape it does not declare at all (see
//! `smithy-model/LOCAL-ADDITIONS.md`), so the three types are generated from the small
//! overlay model `smithy-model/local-additions.json`, which restates the members the
//! snapshot declares — against their own targets, so every value set, length and pattern
//! is captured exactly as the snapshot spells it — and adds the one it does not. Nothing
//! about the wire is hand-written: the member names, the shape ids and the constraints all
//! come from that file.
//!
//! All three are rendered from one stored record ([`crate::state::CollectionGroupRecord`]),
//! so a create, a read and a listing row of the same group cannot report it differently.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// Where a collection group's data is held.
///
/// The member the snapshot does not declare: `v2Enabled` says whether the group sits on
/// the next-generation storage stack, read off the stored group's `ServerlessGeneration`
/// like every other member ([`crate::state::CollectionGroupRecord::storage_configuration`]).
#[smithy_macros::smithy(shape = "com.amazonaws.opensearchserverless#CollectionGroupStorageConfiguration")]
#[derive(Debug, Clone, Default)]
pub struct CollectionGroupStorageConfiguration {
    pub v2_enabled: Option<bool>,
}

/// The detail a `CreateCollectionGroup` answers with.
#[smithy_macros::smithy(shape = "com.amazonaws.opensearchserverless#CreateCollectionGroupDetail")]
#[derive(Debug, Clone, Default)]
pub struct CreateCollectionGroupDetail {
    pub id: Option<String>,
    pub arn: Option<String>,
    pub name: Option<String>,
    pub standby_replicas: Option<String>,
    pub description: Option<String>,
    pub tags: Option<Vec<Tag>>,
    pub created_date: Option<i64>,
    pub capacity_limits: Option<CollectionGroupCapacityLimits>,
    pub generation: Option<String>,
    pub storage_configuration: Option<CollectionGroupStorageConfiguration>,
}

/// The detail every reader of an existing collection group answers with.
#[smithy_macros::smithy(shape = "com.amazonaws.opensearchserverless#CollectionGroupDetail")]
#[derive(Debug, Clone, Default)]
pub struct CollectionGroupDetail {
    pub id: Option<String>,
    pub arn: Option<String>,
    pub name: Option<String>,
    pub standby_replicas: Option<String>,
    pub description: Option<String>,
    pub tags: Option<Vec<Tag>>,
    pub created_date: Option<i64>,
    pub capacity_limits: Option<CollectionGroupCapacityLimits>,
    pub current_capacity: Option<CurrentCapacity>,
    pub number_of_collections: Option<i32>,
    pub generation: Option<String>,
    pub storage_configuration: Option<CollectionGroupStorageConfiguration>,
}

/// One row of the collection-group listing.
#[smithy_macros::smithy(shape = "com.amazonaws.opensearchserverless#CollectionGroupSummary")]
#[derive(Debug, Clone, Default)]
pub struct CollectionGroupSummary {
    pub id: Option<String>,
    pub arn: Option<String>,
    pub name: Option<String>,
    pub number_of_collections: Option<i32>,
    pub created_date: Option<i64>,
    pub capacity_limits: Option<CollectionGroupCapacityLimits>,
    pub generation: Option<String>,
    pub storage_configuration: Option<CollectionGroupStorageConfiguration>,
}
