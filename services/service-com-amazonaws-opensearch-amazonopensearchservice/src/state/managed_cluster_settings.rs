// SPDX-License-Identifier: CC0-1.0

//! Which CLUSTER properties a MANAGED domain lets a client write.
//!
//! A domain of this service is not a cluster a client administers: the service owns the
//! cluster's topology, its allocation, its recovery and its discovery, and publishes the
//! short list of cluster properties a client may set through `PUT /_cluster/settings` —
//! the engine-level properties its supported-operations table names, plus the settings
//! the plugins it runs publish ([`MANAGED_CLUSTER_SETTING_FAMILIES`]).
//!
//! A property OUTSIDE that list is refused by the ACCESS layer in front of the cluster,
//! before a node sees the body, so nothing of the request is stored — which is why the
//! decision lives here beside the settings it is about rather than inside the engine's own
//! settings path.

/// The cluster properties a managed domain's access layer admits a `PUT /_cluster/settings`
/// for, each under the FLAT dotted name the property has — the name a client writes it by
/// and the name the cluster holds it under ([`super::ClusterSettings`]).
///
/// The source is Amazon OpenSearch Service's own supported-operations table, which lists
/// `_cluster/settings` as supported for these engine-level properties: what a client may
/// change about how the cluster creates indexes implicitly, how many shards a node takes,
/// what its circuit breakers and field-data cache admit, how fast a shard recovery may run,
/// and how wide a query and an aggregation may be. Everything the service manages ITSELF —
/// shard allocation and routing, discovery, the node and transport layers — is outside it.
pub const MANAGED_CLUSTER_SETTINGS: [&str; 13] = [
    "action.auto_create_index",
    "action.destructive_requires_name",
    "cluster.blocks.read_only",
    "cluster.blocks.read_only_allow_delete",
    "cluster.indices.close.enable",
    "cluster.max_shards_per_node",
    "indices.breaker.fielddata.limit",
    "indices.breaker.request.limit",
    "indices.breaker.total.limit",
    "indices.fielddata.cache.size",
    "indices.query.bool.max_clause_count",
    "indices.recovery.max_bytes_per_sec",
    "search.max_buckets",
];

/// The property FAMILIES that table admits as a whole, each the dotted PREFIX every
/// property of it carries: the settings of the PLUGINS a domain of this service runs — index
/// management, k-NN, alerting, SQL, machine learning — which are configured through this API
/// and are named under their plugin's own section, in the current spelling and in the Open
/// Distro one a domain on an older engine still answers under.
///
/// A family rather than a list of names because what the service exposes is the plugin's own
/// configuration surface: the properties one plugin publishes are its own to name, and the
/// access layer admits the section rather than enumerating a plugin's releases.
pub const MANAGED_CLUSTER_SETTING_FAMILIES: [&str; 3] = ["plugins.", "opendistro.", "knn."];

/// Whether a managed domain admits a write of the cluster property `name`: one of
/// [`MANAGED_CLUSTER_SETTINGS`], or a property of one of the families
/// [`MANAGED_CLUSTER_SETTING_FAMILIES`] names.
///
/// `name` is the property's flat dotted name, whichever scope the body writes it in: the
/// two scopes a cluster setting is written in differ in how long the value survives, not in
/// which properties the service lets a client set.
#[must_use]
pub fn admits_cluster_setting(name: &str) -> bool {
    MANAGED_CLUSTER_SETTINGS.contains(&name)
        || MANAGED_CLUSTER_SETTING_FAMILIES
            .iter()
            .any(|family| name.starts_with(family) && name.len() > family.len())
}
