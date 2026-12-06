// SPDX-License-Identifier: CC0-1.0

//! The DMS Serverless replication CONFIGURATION: the record `CreateReplicationConfig`
//! persists, the compute parameters it resolves a caller's `ComputeConfig` into, and the
//! one projection every operation that answers with a `ReplicationConfig` goes through.
//!
//! A serverless replication configuration is a migration between two endpoints that DMS
//! provisions the compute for itself, so the record holds the same two endpoint ARNs a
//! replication task does ([`super::ReplicationTaskRecord`]) and, in place of a replication
//! instance, the compute the replication will run on. That is also why an endpoint either
//! end of a configuration names is as held as one a task names: the migration resource
//! that names it has to go first.

use std::time::SystemTime;

use crate::ops::types::{ComputeConfig, ReplicationConfig, Tag};

use super::{
    availability_zone_for, default_kms_key_arn, tstamp, DEFAULT_IS_READ_ONLY,
    DEFAULT_MAINTENANCE_WINDOW,
};

/// The DMS capacity units (DCUs) a serverless replication can be provisioned with.
///
/// `ComputeConfig$MaxCapacityUnits` publishes the catalog: "A single DCU is 2GB of RAM,
/// with 1 DCU as the minimum value allowed. The list of valid DCU values includes 1, 2, 4,
/// 8, 16, 32, 64, 128, 192, 256, and 384"; `MinCapacityUnits` is drawn from the same list.
/// The model targets both members at a plain `IntegerOptional`, so the catalog is a rule
/// the handler enforces rather than a modelled constraint.
pub const CAPACITY_UNITS: &[i32] = &[1, 2, 4, 8, 16, 32, 64, 128, 192, 256, 384];

/// The capacity a serverless replication scales down to when the request named no
/// `MinCapacityUnits`: "If you don't set this value, DMS sets this parameter to the minimum
/// DCU value allowed, 1" (`ComputeConfig$MinCapacityUnits`).
pub const DEFAULT_MIN_CAPACITY_UNITS: i32 = 1;

/// The most replication configurations this emulator's store holds.
///
/// A generated emulator keeps its resources in memory for the life of the process and
/// `CreateReplicationConfig` is the only thing that adds one, so the store needs a maximum
/// entry count: this is the emulator's OWN ceiling, not a modelled or published DMS quota.
pub const MAX_REPLICATION_CONFIGS: usize = 1000;

/// The model's name for the member that carries a replication configuration's ARN, shared
/// by every operation addressed by one (`DeleteReplicationConfig`,
/// `ModifyReplicationConfig`, `StartReplication`, …). A refusal names the member as the
/// model spells it, not as the wire lowerCamels it.
pub const REPLICATION_CONFIG_ARN_MEMBER: &str = "ReplicationConfigArn";

/// What DMS answers a replication-configuration ARN that is written as one but names no
/// configuration of the account.
///
/// DMS words this verdict per RESOURCE, so the configuration's sentence is its own rather
/// than the replication task's ([`super::replication_task_not_found_message`]): the fixed
/// text is the prefix "Replication Config with ARN '" and the suffix "' does not exist",
/// and the only variable part is the ARN the request carried, single-quoted and reproduced
/// exactly as carried.
pub fn replication_config_not_found_message(arn: &str) -> String {
    format!("Replication Config with ARN '{arn}' does not exist")
}

/// One DMS Serverless replication configuration.
#[derive(Debug, Clone)]
pub struct ReplicationConfigRecord {
    /// The configuration's ARN,
    /// `arn:aws:dms:<region>:<account>:replication-config:<resource id>`.
    pub arn: String,
    /// The caller's `ReplicationConfigIdentifier`.
    pub identifier: String,
    /// The ARN of the `source` endpoint the replication reads.
    pub source_endpoint_arn: String,
    /// The ARN of the `target` endpoint the replication writes.
    pub target_endpoint_arn: String,
    /// `full-load`, `cdc` or `full-load-and-cdc`, as `MigrationTypeValue` models them.
    pub replication_type: String,
    /// The compute the replication is provisioned with: what the request carried, with
    /// every parameter it left unsaid resolved against the member docs' own defaults
    /// ([`resolve_compute_config`]).
    pub compute_config: ComputeConfig,
    /// The replication settings the caller supplied, if any.
    pub replication_settings: Option<String>,
    /// The supplemental settings the caller supplied, if any.
    pub supplemental_settings: Option<String>,
    /// The table mappings the caller supplied.
    pub table_mappings: String,
    /// When `CreateReplicationConfig` minted it.
    pub create_time: SystemTime,
    /// When a modify last changed it, which an unmodified configuration has never had:
    /// "The time the serverless replication config was updated."
    pub update_time: Option<SystemTime>,
    /// The configuration's tags.
    pub tags: Vec<Tag>,
    /// Creation order, so a describe scans configurations oldest first.
    pub sequence: u64,
}

impl ReplicationConfigRecord {
    /// This record as the modelled `ReplicationConfig` shape — the ONE projection every
    /// operation that answers with a replication configuration goes through, so the create
    /// path, the describe path and the delete path report the same member set for the same
    /// configuration.
    pub fn to_shape(&self) -> ReplicationConfig {
        ReplicationConfig {
            replication_config_identifier: Some(self.identifier.clone()),
            replication_config_arn: Some(self.arn.clone()),
            source_endpoint_arn: Some(self.source_endpoint_arn.clone()),
            target_endpoint_arn: Some(self.target_endpoint_arn.clone()),
            replication_type: Some(self.replication_type.clone()),
            compute_config: Some(self.compute_config.clone()),
            replication_settings: self.replication_settings.clone(),
            supplemental_settings: self.supplemental_settings.clone(),
            table_mappings: Some(self.table_mappings.clone()),
            replication_config_create_time: Some(tstamp(self.create_time)),
            replication_config_update_time: self.update_time.map(tstamp),
            // "When set to true, this replication configuration is managed by DMS as part
            // of a zero-ETL integration and cannot be modified or deleted directly" —
            // which a caller-created configuration is not.
            is_read_only: Some(DEFAULT_IS_READ_ONLY),
        }
    }
}

/// Why a `ComputeConfig` was refused: the sentence, and which of the two refusal channels
/// DMS answers it on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComputeConfigRefusal {
    /// A member's VALUE is not one DMS offers — a capacity outside the DCU catalog — which
    /// DMS answers as a parameter-value fault, the way a replication instance class
    /// outside its own catalog is answered.
    ParameterValue(String),
    /// The request's members cannot hold together, or one the service needs to provision
    /// the replication is absent: a verdict on the SHAPE of the request, which the model
    /// cannot express.
    Shape(String),
}

impl ComputeConfigRefusal {
    /// The refusal as a handler's error, on the channel this refusal belongs to.
    ///
    /// Generic over the operation's modelled error enum, so every operation that takes a
    /// `ComputeConfig` refuses one identically.
    pub fn into_error<E>(self) -> crate::scaffolded::Scaffolded<E> {
        match self {
            Self::ParameterValue(message) => {
                crate::scaffolded::Scaffolded::invalid_parameter_value(message)
            }
            Self::Shape(message) => crate::scaffolded::Scaffolded::validation(message),
        }
    }
}

/// Why a `ComputeConfig` was refused, or `None` when it is one DMS accepts.
///
/// The rules are the ones the member docs publish: the DCU catalog ([`CAPACITY_UNITS`])
/// both capacity members are drawn from, "The `MaxCapacityUnits` parameter is the only DCU
/// parameter you are required to specify", and "You can't set the `AvailabilityZone`
/// parameter if the `MultiAZ` parameter is set to `true`".
pub fn compute_config_refusal(compute: &ComputeConfig) -> Option<ComputeConfigRefusal> {
    let Some(max_capacity_units) = compute.max_capacity_units else {
        return Some(ComputeConfigRefusal::Shape(
            "ComputeConfig.MaxCapacityUnits is required to provision a serverless replication"
                .to_string(),
        ));
    };
    if let Some(refusal) = capacity_refusal("MaxCapacityUnits", max_capacity_units) {
        return Some(refusal);
    }
    if let Some(min_capacity_units) = compute.min_capacity_units {
        if let Some(refusal) = capacity_refusal("MinCapacityUnits", min_capacity_units) {
            return Some(refusal);
        }
        // A replication scales between the two, so the floor cannot sit above the ceiling.
        if min_capacity_units > max_capacity_units {
            return Some(ComputeConfigRefusal::Shape(format!(
                "ComputeConfig.MinCapacityUnits {min_capacity_units} must not exceed \
                 MaxCapacityUnits {max_capacity_units}"
            )));
        }
    }
    if compute.multi_az.unwrap_or_default() && compute.availability_zone.is_some() {
        return Some(ComputeConfigRefusal::Shape(
            "ComputeConfig.AvailabilityZone must not be set when MultiAZ is true".to_string(),
        ));
    }
    None
}

/// Why one capacity member's value is not a DCU value DMS offers.
fn capacity_refusal(member: &str, value: i32) -> Option<ComputeConfigRefusal> {
    (!CAPACITY_UNITS.contains(&value)).then(|| {
        let catalog: Vec<String> = CAPACITY_UNITS.iter().map(i32::to_string).collect();
        ComputeConfigRefusal::ParameterValue(format!(
            "ComputeConfig.{member} {value} is not a DMS capacity unit value: valid values are {}",
            catalog.join(", ")
        ))
    })
}

/// The compute a serverless replication is provisioned with: what the request carried, with
/// every parameter whose own member doc publishes a default resolved against it, so the
/// configuration reports the compute it will actually run on rather than the holes the
/// request left.
///
/// The defaults are the member docs' own: `MinCapacityUnits` "the minimum DCU value
/// allowed, 1"; `KmsKeyId` "If you don't specify a value for the KmsKeyId parameter, DMS
/// uses your default encryption key"; `PreferredMaintenanceWindow` "a 30-minute window
/// selected at random from an 8-hour block of time per Amazon Web Services Region"; and
/// `AvailabilityZone` "a random, system-chosen Availability Zone in the configuration's
/// Amazon Web Services Region", which a Multi-AZ replication has none of because it spans
/// more than one zone.
pub fn resolve_compute_config(compute: ComputeConfig, region: &str) -> ComputeConfig {
    let multi_az = compute.multi_az.unwrap_or_default();
    ComputeConfig {
        availability_zone: match compute.availability_zone {
            Some(zone) => Some(zone),
            None if multi_az => None,
            None => Some(availability_zone_for(region, 0)),
        },
        min_capacity_units: Some(
            compute
                .min_capacity_units
                .unwrap_or(DEFAULT_MIN_CAPACITY_UNITS),
        ),
        kms_key_id: Some(
            compute
                .kms_key_id
                .unwrap_or_else(|| default_kms_key_arn(region)),
        ),
        preferred_maintenance_window: Some(
            compute
                .preferred_maintenance_window
                .unwrap_or_else(|| DEFAULT_MAINTENANCE_WINDOW.to_string()),
        ),
        ..compute
    }
}
