// SPDX-License-Identifier: CC0-1.0

//! The SNAPSHOTS this service persists — "a copy of an entire cluster at a specific
//! moment in time" (`CreateSnapshot`).
//!
//! A snapshot is a resource of its own, so everything it reports is COPIED out of the
//! source cluster's record (and out of the keyspace that cluster's own clients write)
//! when the snapshot is taken, never read back off the live cluster: a later update to
//! the cluster does not rewrite a snapshot that was taken before it, and deleting the
//! cluster does not take its snapshots away. That is what makes
//! `Snapshot$ClusterConfiguration` — "the configuration of the cluster from which the
//! snapshot was taken" — a record of the source as of one instant rather than a second
//! view of it.
//!
//! The DATA is copied too: a cluster this emulator serves a RESP data plane for holds a
//! keyspace ([`super::cluster_data_plane`]), and the snapshot keeps a copy of it, so each
//! `ShardDetail$Size` is the bytes that shard's own keys really occupied at that instant
//! rather than a number this service made up.

use std::time::{Instant, SystemTime};

use ::service_com_amazonaws_elasticache_amazonelasticachev9::state::slot_routing::key_slot;
use ::service_com_amazonaws_elasticache_amazonelasticachev9::state::{
    copied_keyspace, empty_keyspace,
};

use crate::ops::types::{ClusterConfiguration, ShardConfiguration, ShardDetail, Snapshot};

use super::cluster_data_plane::{lock_keyspace, SharedKeyspace};
use super::{
    ComAmazonawsMemorydbAmazonmemorydbState, StoredCluster, StoredShard, ARN_NAMESPACE,
    MAX_RESOURCES_PER_KIND, SETTLE_AFTER,
};

/// The `Snapshot$Status` values this service reports: "Valid values: creating |
/// available | restoring | copying | deleting."
///
/// Named so the write paths branch on a constant rather than a literal, exactly as the
/// cluster, ACL and user statuses are ([`super::cluster_status`]).
pub mod snapshot_status {
    /// The status a snapshot a create has just accepted carries, until the clock owes it
    /// [`AVAILABLE`].
    pub const CREATING: &str = "creating";
    /// The terminal status of a snapshot that has been taken.
    pub const AVAILABLE: &str = "available";
    /// The status a snapshot carries while a cluster is being created from it:
    /// `CreateCluster$SnapshotName` — "The snapshot status changes to restoring while the
    /// new cluster is being created."
    pub const RESTORING: &str = "restoring";
}

/// The `Snapshot$Source` values: "Indicates whether the snapshot is from an automatic
/// backup (automated) or was created manually (manual)."
pub mod snapshot_source {
    /// A snapshot a caller asked for by name.
    pub const MANUAL: &str = "manual";
    /// A snapshot MemoryDB took on the source cluster's own backup window. Reported by
    /// `DescribeSnapshots$Source` as the `system` selection; no call here takes one,
    /// because nothing in this service runs a backup window.
    pub const AUTOMATED: &str = "automated";
}

/// The `DescribeSnapshots$Source` selections: "If set to system, the output shows
/// snapshots that were automatically created by MemoryDB. If set to user the output
/// shows snapshots that were manually created."
///
/// So the SELECTION tokens are not the values `Snapshot$Source` reports — the member
/// selects by provenance, and [`source_selection`] maps one onto the other.
pub mod source_selection {
    /// Select the snapshots MemoryDB itself took ([`super::snapshot_source::AUTOMATED`]).
    pub const SYSTEM: &str = "system";
    /// Select the snapshots a caller asked for ([`super::snapshot_source::MANUAL`]).
    pub const USER: &str = "user";
}

/// The `Snapshot$Source` the `DescribeSnapshots$Source` selection `selection` picks, or
/// `None` when it names no selection this member offers.
///
/// The caller refuses an unknown token with its modelled invalid-value error
/// ([`INVALID_SNAPSHOT_SOURCE_MESSAGE`]) rather than serving a page selected by nothing.
pub fn source_selection(selection: &str) -> Option<&'static str> {
    match selection {
        source_selection::SYSTEM => Some(snapshot_source::AUTOMATED),
        source_selection::USER => Some(snapshot_source::MANUAL),
        _ => None,
    }
}

/// How this service states that a `DescribeSnapshots$Source` is outside the selections
/// that member offers.
///
/// Fixed text end to end — it interpolates nothing of the request — and the service's own
/// sentence for this refusal, which words the snapshot's provenance in the vocabulary
/// `Snapshot$Source` REPORTS ([`snapshot_source`]) rather than in the selection tokens
/// [`source_selection`] names; the member's documentation defines the tokens a selection
/// is made with, and that is what [`source_selection`] still reads.
pub const INVALID_SNAPSHOT_SOURCE_MESSAGE: &str =
    "Invalid snapshot source specified. If specified, should be either 'automated' or \
     'manual'";

/// How this service states that it holds no snapshot under the `SnapshotName` a request
/// named one by.
///
/// The snapshot's own sentence for the condition, which every name-addressed path that
/// resolves a snapshot answers with ([`super::not_found_message`] routes the kind here):
/// the subject is the NAME — "snapshot with name <name>" — and the sentence carries no
/// full stop. A call that named the snapshot through an ARN states the tagging surface's
/// own sentence instead ([`super::ResourceKind::absent_in_arn_message`]).
pub fn snapshot_not_found_message(name: &str) -> String {
    format!("Snapshot with name {name} not found")
}

/// The most snapshots this emulator keeps.
///
/// A ceiling THIS EMULATOR chooses, like [`MAX_RESOURCES_PER_KIND`] for the other kinds
/// of resource (AWS's own snapshot quota is per-account and adjustable), so that one
/// caller cannot grow the store without bound; AWS answers its own exceeded quota with
/// the modelled `SnapshotQuotaExceededFault`, which is what a create past this is
/// refused with.
pub const MAX_SNAPSHOTS: usize = MAX_RESOURCES_PER_KIND;

/// `arn:aws:memorydb:<region>:<account>:snapshot/<name>`.
pub fn snapshot_arn(region: &str, name: &str) -> String {
    ::engine::emulator_arn(ARN_NAMESPACE, region, &format!("snapshot/{name}"))
}

/// The bytes one mebibyte holds, the unit [`shard_size`] reports a shard's snapshot in.
const BYTES_PER_MEBIBYTE: usize = 1024 * 1024;

/// `ShardDetail$Size` — "The size of the shard's snapshot" — for a shard whose captured
/// keys occupy `bytes`.
///
/// Reported in whole mebibytes, the unit this engine family's snapshot sizes are
/// published in, rounded UP: a shard that captured nothing reports `0 MB`, and one that
/// captured anything at all reports at least `1 MB`, so the value follows the data the
/// snapshot really holds.
fn shard_size(bytes: usize) -> String {
    format!("{} MB", bytes.div_ceil(BYTES_PER_MEBIBYTE))
}

/// The first and last hash slot a stored shard's `Slots` range names
/// (`ShardConfiguration$Slots`: "the string is in the format startkey-endkey"), or
/// `None` for a range that is not one — which no shard this service lays out carries
/// ([`super::build_shards`]).
fn slot_range(slots: &str) -> Option<(u16, u16)> {
    let (first, last) = slots.split_once('-')?;
    Some((first.parse().ok()?, last.parse().ok()?))
}

/// How many bytes each of `shards` holds of the data set `data`, in shard order.
///
/// A key belongs to the shard whose slot range its own hash slot falls in and to no
/// other (the Redis OSS / Valkey cluster protocol's key→slot mapping, `key_slot`), so
/// the data set is DIVIDED over the shards rather than counted once per shard. The key
/// name and the value are both counted, exactly as the keyspace's own accounting does.
fn shard_bytes(data: &SharedKeyspace, shards: &[StoredShard], now: SystemTime) -> Vec<usize> {
    let ranges: Vec<Option<(u16, u16)>> = shards
        .iter()
        .map(|shard| slot_range(&shard.slots))
        .collect();
    let mut bytes = vec![0usize; shards.len()];
    let mut keyspace = lock_keyspace(data);
    for key in keyspace.keys(now) {
        let slot = key_slot(&key);
        let Some(index) = ranges.iter().position(|range| {
            range.is_some_and(|(first, last)| (first..=last).contains(&slot))
        }) else {
            continue;
        };
        let value_bytes = keyspace.peek(&key, now).map(<[u8]>::len).unwrap_or_default();
        bytes[index] = bytes[index].saturating_add(key.len().saturating_add(value_bytes));
    }
    bytes
}

/// One shard of a cluster as a snapshot captured it: the layout that shard ran with and
/// how much of the data set it held.
#[derive(Debug, Clone)]
pub struct StoredShardDetail {
    /// `ShardDetail$Name` — the source shard's name.
    pub name: String,
    /// `ShardConfiguration$Slots` — the hash slots that shard served.
    pub slots: String,
    /// `ShardConfiguration$ReplicaCount` — "The number of read replica nodes in this
    /// shard", as the source shard ran it.
    pub replica_count: i32,
    /// The bytes this shard's own keys occupied in the captured data set
    /// ([`shard_bytes`]), which `ShardDetail$Size` reports.
    pub size_bytes: usize,
    /// `ShardDetail$SnapshotCreationTime` — when this shard's snapshot was taken.
    pub snapshot_creation_time: SystemTime,
}

impl StoredShardDetail {
    /// The modelled `ShardDetail` for this captured shard.
    pub fn to_api(&self) -> ShardDetail {
        ShardDetail {
            name: Some(self.name.clone()),
            configuration: Some(ShardConfiguration {
                slots: Some(self.slots.clone()),
                replica_count: Some(self.replica_count),
            }),
            size: Some(shard_size(self.size_bytes)),
            snapshot_creation_time: Some(::aws_smithy_types::DateTime::from(
                self.snapshot_creation_time,
            )),
        }
    }
}

/// The source cluster's configuration as a snapshot captured it — what
/// `Snapshot$ClusterConfiguration` reports.
///
/// Every member is a COPY of the cluster's own stored value at the instant the snapshot
/// was taken, so the configuration a snapshot reports is the one the cluster ran then.
#[derive(Debug, Clone)]
pub struct StoredClusterConfiguration {
    pub name: String,
    pub description: Option<String>,
    pub node_type: String,
    pub engine: Option<String>,
    pub engine_version: Option<String>,
    pub maintenance_window: Option<String>,
    /// `ClusterConfiguration$TopicArn` — the SNS topic the source cluster notified
    /// through (`Cluster$SnsTopicArn`).
    pub topic_arn: Option<String>,
    pub port: i32,
    pub parameter_group_name: Option<String>,
    pub subnet_group_name: Option<String>,
    /// `ClusterConfiguration$VpcId` — "The ID of the VPC the cluster belongs to": the
    /// VPC the source cluster's SUBNET GROUP reported, which is Amazon EC2's to answer
    /// (see [`super::subnet_placement`]), so a cluster in no subnet group carries none.
    pub vpc_id: Option<String>,
    pub snapshot_retention_limit: Option<i32>,
    pub snapshot_window: Option<String>,
    pub num_shards: i32,
    pub multi_region_cluster_name: Option<String>,
    /// The shards the source cluster ran, in its own shard order.
    pub shards: Vec<StoredShardDetail>,
}

impl StoredClusterConfiguration {
    /// The modelled `ClusterConfiguration` for this captured configuration.
    ///
    /// `DescribeSnapshots$ShowDetail` is "a Boolean value which if true, the shard
    /// configuration is included in the snapshot description", so `Shards` is populated
    /// only when the caller asked for it — the same gate `Cluster$Shards` sits behind.
    pub fn to_api(&self, show_shard_details: bool) -> ClusterConfiguration {
        ClusterConfiguration {
            name: Some(self.name.clone()),
            description: self.description.clone(),
            node_type: Some(self.node_type.clone()),
            engine: self.engine.clone(),
            engine_version: self.engine_version.clone(),
            maintenance_window: self.maintenance_window.clone(),
            topic_arn: self.topic_arn.clone(),
            port: Some(self.port),
            parameter_group_name: self.parameter_group_name.clone(),
            subnet_group_name: self.subnet_group_name.clone(),
            vpc_id: self.vpc_id.clone(),
            snapshot_retention_limit: self.snapshot_retention_limit,
            snapshot_window: self.snapshot_window.clone(),
            num_shards: Some(self.num_shards),
            shards: show_shard_details
                .then(|| self.shards.iter().map(StoredShardDetail::to_api).collect()),
            // The multi-Region parameter group a cluster configuration can name belongs
            // to the multi-Region slice, which keeps no resources yet, so no cluster
            // here was created with one to capture.
            multi_region_parameter_group_name: None,
            multi_region_cluster_name: self.multi_region_cluster_name.clone(),
        }
    }
}

/// A snapshot as this emulator persists it: its own identity and status, the source
/// cluster's configuration as it stood when the snapshot was taken, and the data set it
/// captured.
#[derive(Debug, Clone)]
pub struct StoredSnapshot {
    pub name: String,
    /// The region this snapshot was taken in, carried in its ARN. Stored, so a later
    /// call signed for another region reports the snapshot where it actually lives.
    pub region: String,
    /// One of [`snapshot_status`].
    pub status: String,
    /// When the clock owes this snapshot [`snapshot_status::AVAILABLE`], or `None` once
    /// it is settled.
    pub settles_at: Option<Instant>,
    /// One of [`snapshot_source`].
    pub source: String,
    /// `Snapshot$KmsKeyId` — "The ID of the KMS key used to encrypt the snapshot", as
    /// the request that took it named one.
    pub kms_key_id: Option<String>,
    pub arn: String,
    /// The source cluster's data tiering, as the cluster itself holds it; rendered as
    /// the `DataTieringStatus` token `Snapshot$DataTiering` reports.
    pub data_tiering: Option<bool>,
    /// When this snapshot was taken.
    pub created_at: SystemTime,
    pub cluster_configuration: StoredClusterConfiguration,
    /// The source cluster's DATA SET as it stood when the snapshot was taken — what
    /// makes this a copy of the cluster rather than a note that one was taken.
    ///
    /// Its OWN copy, so a later write to the source cluster does not reach it and
    /// deleting that cluster cannot take it away. A snapshot of a cluster this emulator
    /// serves no data plane for holds an empty one.
    pub data: SharedKeyspace,
}

impl StoredSnapshot {
    /// The modelled `Snapshot` for this stored snapshot.
    pub fn to_api(&self, show_shard_details: bool) -> Snapshot {
        Snapshot {
            name: Some(self.name.clone()),
            status: Some(self.status.clone()),
            source: Some(self.source.clone()),
            kms_key_id: self.kms_key_id.clone(),
            arn: Some(self.arn.clone()),
            cluster_configuration: Some(self.cluster_configuration.to_api(show_shard_details)),
            // `DataTieringStatus` is an enum of the strings "true"/"false", not a
            // boolean, so the captured flag renders as its wire token — the same
            // rendering `Cluster$DataTiering` gets.
            data_tiering: self
                .data_tiering
                .map(|enabled| if enabled { "true" } else { "false" }.to_string()),
        }
    }
}

/// A snapshot of `cluster` as it stands at `taken_at`, named `name` in `region`.
///
/// The ONE place a snapshot is built from a cluster, so every call that takes one
/// captures the same values: the cluster's configuration (down to its shard layout),
/// the VPC its subnet group reported, and a copy of the data set its own clients wrote.
/// `data` is that copy, taken by the caller from the store before the cluster record is
/// borrowed ([`captured_cluster_data`]).
///
/// The snapshot starts [`snapshot_status::CREATING`] and the clock owes it
/// [`snapshot_status::AVAILABLE`] [`SETTLE_AFTER`] later, so a caller polling straight
/// after the call still sees the transient status.
pub fn snapshot_of_cluster(
    cluster: &StoredCluster,
    data: SharedKeyspace,
    new: NewSnapshot,
) -> StoredSnapshot {
    let sizes = shard_bytes(&data, &cluster.shards, new.taken_at);
    let shards = cluster
        .shards
        .iter()
        .zip(sizes)
        .map(|(shard, size_bytes)| StoredShardDetail {
            name: shard.name.clone(),
            slots: shard.slots.clone(),
            // Every shard of a MemoryDB cluster runs the cluster's own replica count,
            // which is what the layout was built from, so the captured count is read off
            // the record rather than counted a second way.
            replica_count: cluster.num_replicas_per_shard,
            size_bytes,
            snapshot_creation_time: new.taken_at,
        })
        .collect();
    StoredSnapshot {
        arn: snapshot_arn(&new.region, &new.name),
        name: new.name,
        region: new.region,
        status: snapshot_status::CREATING.to_string(),
        settles_at: Some(new.now + SETTLE_AFTER),
        source: new.source.to_string(),
        kms_key_id: new.kms_key_id,
        data_tiering: cluster.data_tiering,
        created_at: new.taken_at,
        cluster_configuration: StoredClusterConfiguration {
            name: cluster.name.clone(),
            description: cluster.description.clone(),
            node_type: cluster.node_type.clone(),
            engine: cluster.engine.clone(),
            engine_version: cluster.engine_version.clone(),
            maintenance_window: cluster.maintenance_window.clone(),
            topic_arn: cluster.sns_topic_arn.clone(),
            port: cluster.port,
            parameter_group_name: cluster.parameter_group_name.clone(),
            subnet_group_name: cluster.subnet_group_name.clone(),
            vpc_id: new.vpc_id,
            snapshot_retention_limit: cluster.snapshot_retention_limit,
            snapshot_window: cluster.snapshot_window.clone(),
            num_shards: cluster.number_of_shards,
            multi_region_cluster_name: cluster.multi_region_cluster_name.clone(),
            shards,
        },
        data,
    }
}

/// What the call taking a snapshot contributes to it, beside the source cluster: the
/// snapshot's own identity and provenance, the VPC the source's subnet group reported,
/// and the two instants the record is stamped with.
#[derive(Debug, Clone)]
pub struct NewSnapshot {
    /// The snapshot's name, folded the way the store is keyed.
    pub name: String,
    /// The region the call that took it was signed for, which its ARN carries.
    pub region: String,
    /// One of [`snapshot_source`].
    pub source: &'static str,
    pub kms_key_id: Option<String>,
    /// The VPC the source cluster's subnet group reported, resolved by the caller from
    /// the store ([`vpc_of_cluster`]).
    pub vpc_id: Option<String>,
    /// The monotonic instant the transition the clock owes the snapshot is measured
    /// from.
    pub now: Instant,
    /// The wall-clock instant the snapshot was taken at, which the record and every
    /// captured shard report.
    pub taken_at: SystemTime,
}

/// The VPC the cluster `cluster`'s subnet group reported, or `None` for a cluster in no
/// subnet group (or one whose group resolved no VPC, because the service that owns the
/// subnets answered none).
pub fn vpc_of_cluster(
    store: &ComAmazonawsMemorydbAmazonmemorydbState,
    cluster: &StoredCluster,
) -> Option<String> {
    let subnet_group_name = cluster.subnet_group_name.as_deref()?;
    store
        .subnet_groups
        .get(subnet_group_name)
        .and_then(|group| group.vpc_id.clone())
}

/// A COPY of the data set the cluster `cluster_name` holds at `now`.
///
/// The LIVE keyspace is only READ here — the copy is what the snapshot keeps — so taking
/// a snapshot changes nothing a client of the source cluster sees. A cluster this
/// emulator serves no data plane for has an empty data set to capture.
pub fn captured_cluster_data(
    store: &ComAmazonawsMemorydbAmazonmemorydbState,
    cluster_name: &str,
    now: SystemTime,
) -> SharedKeyspace {
    match store.data_planes.get(cluster_name) {
        Some(plane) => copied_keyspace(plane.keyspace(), now),
        None => empty_keyspace(),
    }
}

/// Load the data set `data` into the keyspace the cluster `cluster_name` serves — what
/// `CreateCluster$SnapshotName` ("the name of a snapshot from which to restore data into
/// the new cluster") does with the snapshot it names.
///
/// The keys are laid OVER whatever the target holds, which for a cluster this call has
/// just created is nothing, and the snapshot's own copy is only read: restoring from a
/// snapshot does not consume it, so the same snapshot restores into as many clusters as
/// a caller asks it to. A cluster this emulator serves no data plane for has no keyspace
/// to load, and nothing is loaded.
pub fn restore_cluster_data(
    store: &ComAmazonawsMemorydbAmazonmemorydbState,
    cluster_name: &str,
    data: &SharedKeyspace,
) {
    let Some(plane) = store.data_planes.get(cluster_name) else {
        return;
    };
    let source = lock_keyspace(data);
    lock_keyspace(plane.keyspace()).overlay(&source);
}
