// SPDX-License-Identifier: CC0-1.0

//! The shapes ElastiCache answers with members for that the published model does not
//! declare.
//!
//! Two response shapes carry a member the model snapshot in `smithy-model/` declares
//! nowhere, and that snapshot is kept exactly as shipped (see
//! `smithy-model/LOCAL-ADDITIONS.md`), so those two are declared here instead of beside the
//! shapes rendered from it:
//!
//! * `CacheCluster$DeleteProtection` — whether the cluster is protected from deletion
//!   ([`crate::state::CacheClusterRecord::delete_protection`]).
//! * `ReplicationGroup$DeleteProtection` — the same flag on a replication group
//!   ([`crate::state::ReplicationGroupRecord::delete_protection`]).
//!
//! Each is generated, like every other modelled shape, from a model file — the small
//! overlay `smithy-model/local-additions.json`, which restates the members the snapshot
//! declares, with their own targets so every length, enum and list element name is captured
//! exactly as the snapshot spells it, and adds the one ElastiCache carries. Nothing about
//! the wire is hand-written: the member names, the shape ids and the constraints all come
//! from that file.
//!
//! The VALUES are not decided here: they are computed from the record being reported, in
//! `crate::state` and the handlers that read it.
//!
//! `tests/all/delete_protection.rs` pins both halves — the member on the wire, and the
//! overlay against the snapshot it restates, shape by shape.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// All of the attributes of a specific cache cluster.
#[smithy_macros::smithy(shape = "com.amazonaws.elasticache#CacheCluster")]
#[derive(Debug, Clone, Default)]
pub struct CacheCluster {
    pub cache_cluster_id: Option<String>,
    pub configuration_endpoint: Option<Endpoint>,
    pub client_download_landing_page: Option<String>,
    pub cache_node_type: Option<String>,
    pub engine: Option<String>,
    pub engine_version: Option<String>,
    pub cache_cluster_status: Option<String>,
    pub num_cache_nodes: Option<i32>,
    pub preferred_availability_zone: Option<String>,
    pub preferred_outpost_arn: Option<String>,
    pub cache_cluster_create_time: Option<::aws_smithy_types::DateTime>,
    pub preferred_maintenance_window: Option<String>,
    pub pending_modified_values: Option<PendingModifiedValues>,
    pub notification_configuration: Option<NotificationConfiguration>,
    pub cache_security_groups: Option<Vec<CacheSecurityGroupMembership>>,
    pub cache_parameter_group: Option<CacheParameterGroupStatus>,
    pub cache_subnet_group_name: Option<String>,
    pub cache_nodes: Option<Vec<CacheNode>>,
    pub auto_minor_version_upgrade: Option<bool>,
    pub security_groups: Option<Vec<SecurityGroupMembership>>,
    pub replication_group_id: Option<String>,
    pub snapshot_retention_limit: Option<i32>,
    pub snapshot_window: Option<String>,
    pub auth_token_enabled: Option<bool>,
    pub auth_token_last_modified_date: Option<::aws_smithy_types::DateTime>,
    pub transit_encryption_enabled: Option<bool>,
    pub at_rest_encryption_enabled: Option<bool>,
    pub arn: Option<String>,
    pub replication_group_log_delivery_enabled: Option<bool>,
    pub log_delivery_configurations: Option<Vec<LogDeliveryConfiguration>>,
    pub network_type: Option<String>,
    pub ip_discovery: Option<String>,
    pub transit_encryption_mode: Option<String>,
    /// The member the snapshot does not declare: whether this cluster is protected from
    /// deletion, read off the cluster's own record.
    pub delete_protection: Option<bool>,
}

/// All of the attributes of a specific replication group.
#[smithy_macros::smithy(shape = "com.amazonaws.elasticache#ReplicationGroup")]
#[derive(Debug, Clone, Default)]
pub struct ReplicationGroup {
    pub replication_group_id: Option<String>,
    pub description: Option<String>,
    pub global_replication_group_info: Option<GlobalReplicationGroupInfo>,
    pub status: Option<String>,
    pub pending_modified_values: Option<ReplicationGroupPendingModifiedValues>,
    pub member_clusters: Option<Vec<String>>,
    pub node_groups: Option<Vec<NodeGroup>>,
    pub snapshotting_cluster_id: Option<String>,
    pub automatic_failover: Option<String>,
    pub multi_az: Option<String>,
    pub configuration_endpoint: Option<Endpoint>,
    pub snapshot_retention_limit: Option<i32>,
    pub snapshot_window: Option<String>,
    pub cluster_enabled: Option<bool>,
    pub cache_node_type: Option<String>,
    pub auth_token_enabled: Option<bool>,
    pub auth_token_last_modified_date: Option<::aws_smithy_types::DateTime>,
    pub transit_encryption_enabled: Option<bool>,
    pub at_rest_encryption_enabled: Option<bool>,
    pub member_clusters_outpost_arns: Option<Vec<String>>,
    pub kms_key_id: Option<String>,
    pub storage_encryption_type: Option<String>,
    pub arn: Option<String>,
    pub user_group_ids: Option<Vec<String>>,
    pub log_delivery_configurations: Option<Vec<LogDeliveryConfiguration>>,
    pub replication_group_create_time: Option<::aws_smithy_types::DateTime>,
    pub data_tiering: Option<String>,
    pub auto_minor_version_upgrade: Option<bool>,
    pub network_type: Option<String>,
    pub ip_discovery: Option<String>,
    pub transit_encryption_mode: Option<String>,
    pub cluster_mode: Option<String>,
    pub engine: Option<String>,
    pub durability: Option<String>,
    pub effective_durability: Option<String>,
    /// The member the snapshot does not declare: whether this replication group is
    /// protected from deletion, read off the group's own record.
    pub delete_protection: Option<bool>,
}
