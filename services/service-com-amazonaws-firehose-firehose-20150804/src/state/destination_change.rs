// SPDX-License-Identifier: CC0-1.0

//! The differences between the destination configuration a stream HOLDS and the one an
//! update would leave in force that Firehose refuses to apply.
//!
//! `UpdateDestination` merges what it carries over what the destination already holds, but a
//! few of the parameters it may carry are not settings the service lets a running stream
//! move in every direction. The model states each of those as prose on the update member
//! that carries it, so they are rules of the SERVICE rather than constraints the request
//! boundary can apply:
//!
//! * whether dynamic partitioning is in force — "the dynamic partitioning mechanism that
//!   creates smaller data sets from the streaming data by partitioning it based on partition
//!   keys" (`DynamicPartitioningConfiguration`) — decides how every delivered object is
//!   keyed, and an update may not turn it on or off either way
//!   ([`toggled_dynamic_partitioning`]);
//! * the Amazon S3 backup a destination performs may only be WIDENED: "You can update a
//!   Firehose stream to enable Amazon S3 backup if it is disabled. If backup is enabled, you
//!   can't update the Firehose stream to disable it" (`ExtendedS3DestinationUpdate$S3BackupMode`,
//!   `RedshiftDestinationUpdate$S3BackupMode`), "You can update this backup mode from
//!   `FailedEventsOnly` to `AllEvents`. You can't update it from `AllEvents` to
//!   `FailedEventsOnly`" (`SplunkDestinationUpdate$S3BackupMode`) and "Once you set the mode
//!   as `AllData`, you can not change it to `FailedDataOnly`"
//!   (`SnowflakeDestinationUpdate$S3BackupMode`) are one rule over the destination kinds
//!   whose update member documents it ([`narrowed_s3_backup`]).
//!
//! Asked as ONE question ([`unsupported_destination_change`]) about the configuration in
//! force and the one the update would leave behind, and answered — like every other argument
//! fault of that operation — with the modelled `InvalidArgumentException`, BEFORE the
//! destination or the stream's version counter is touched: a refused update neither
//! reconfigures the stream nor consumes the version id a client holds.

use crate::state::DestinationConfigKind;

/// Why Firehose does not apply the difference between the destination configuration
/// `in_force` and the configuration `resulting` an update would leave behind, worded as the
/// refusal states it; `None` when every difference between the two is one an update may
/// make.
pub fn unsupported_destination_change(
    in_force: &DestinationConfigKind,
    resulting: &DestinationConfigKind,
) -> Option<String> {
    toggled_dynamic_partitioning(in_force, resulting)
        .or_else(|| narrowed_s3_backup(in_force, resulting))
}

/// The refusal for an update that would turn dynamic partitioning on, or off, for the Amazon
/// S3 destination a stream delivers through; `None` when it leaves that setting as it stands.
///
/// The question is asked over the Amazon S3 destination type — the deprecated plain
/// configuration and the extended one that replaced it, which carry one destination between
/// them — because that is the only destination kind the mechanism exists for ("Currently,
/// dynamic partitioning is only supported for Amazon S3 destinations" —
/// `DynamicPartitioningConfiguration`), and a destination that carries no configuration for
/// it has it off, whichever of the two spellings holds the destination.
fn toggled_dynamic_partitioning(
    in_force: &DestinationConfigKind,
    resulting: &DestinationConfigKind,
) -> Option<String> {
    let before = dynamic_partitioning(in_force)?;
    let after = dynamic_partitioning(resulting)?;
    (before != after).then(|| crate::service::UNSUPPORTED_DYNAMIC_PARTITIONING_CHANGE.to_string())
}

/// Whether dynamic partitioning is in force for an Amazon S3 destination; `None` for a
/// destination of any other kind, whose delivery the mechanism takes no part in.
fn dynamic_partitioning(config: &DestinationConfigKind) -> Option<bool> {
    match config {
        // A plain `S3DestinationConfiguration` has no member for it at all, so a destination
        // held in that spelling partitions nothing dynamically.
        DestinationConfigKind::S3(_) => Some(false),
        DestinationConfigKind::ExtendedS3(config) => Some(
            config
                .dynamic_partitioning_configuration
                .as_ref()
                .and_then(|configured| configured.enabled)
                .unwrap_or(false),
        ),
        _ => None,
    }
}

/// The refusal for an update that would narrow the Amazon S3 backup a destination already
/// performs; `None` when the backup it leaves in force covers at least as much as the one in
/// force now, and for a destination kind whose model documents no such rule.
///
/// Only within ONE destination kind: a type change merges nothing ("If the destination type
/// is not the same ... Firehose does not merge any parameters"), and the backup modes of two
/// kinds are two enums whose values cover different things, so there is no coverage to
/// compare across that boundary.
fn narrowed_s3_backup(
    in_force: &DestinationConfigKind,
    resulting: &DestinationConfigKind,
) -> Option<String> {
    let (before_kind, before) = one_way_s3_backup(in_force)?;
    let (after_kind, after) = one_way_s3_backup(resulting)?;
    if before_kind != after_kind {
        return None;
    }
    (after_kind.coverage(after) < before_kind.coverage(before))
        .then(|| after_kind.refusal(before, after))
}

/// The ordered Amazon S3 backup modes of a destination kind whose update member documents
/// that the mode may only be widened, and the mode that destination holds; `None` for a kind
/// whose model documents no such rule (an HTTP endpoint destination) or that performs one
/// backup only (`crate::state::ICEBERG_BACKUP_MODE`), and for one whose update carries no
/// backup mode at all (the Amazon OpenSearch Service kinds).
fn one_way_s3_backup(config: &DestinationConfigKind) -> Option<(OneWayS3Backup, Option<&str>)> {
    match config {
        // The deprecated plain spelling of the Amazon S3 destination carries no backup mode,
        // so a destination held in it backs up under the documented default of the extended
        // one it is a subset of — which is the narrowest mode of that pair.
        DestinationConfigKind::S3(_) => Some((OneWayS3Backup::AmazonS3, None)),
        DestinationConfigKind::ExtendedS3(config) => {
            Some((OneWayS3Backup::AmazonS3, config.s3_backup_mode.as_deref()))
        }
        DestinationConfigKind::Redshift(config) => {
            Some((OneWayS3Backup::Redshift, config.s3_backup_mode.as_deref()))
        }
        DestinationConfigKind::Splunk(config) => {
            Some((OneWayS3Backup::Splunk, config.s3_backup_mode.as_deref()))
        }
        DestinationConfigKind::Snowflake(config) => {
            Some((OneWayS3Backup::Snowflake, config.s3_backup_mode.as_deref()))
        }
        _ => None,
    }
}

/// A destination kind whose `S3BackupMode` an update may only widen, and whose values
/// therefore form a ladder.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum OneWayS3Backup {
    /// The Amazon S3 destination, in either of its two spellings (`S3BackupMode`).
    AmazonS3,
    /// The Amazon Redshift destination (`RedshiftS3BackupMode`).
    Redshift,
    /// The Splunk destination (`SplunkS3BackupMode`).
    Splunk,
    /// The Snowflake destination (`SnowflakeS3BackupMode`).
    Snowflake,
}

impl OneWayS3Backup {
    /// This kind's backup modes, the NARROWEST coverage first, spelled as the enum declares
    /// them (`smithy_query(query="shape",
    /// shape="S3BackupMode,RedshiftS3BackupMode,SplunkS3BackupMode,SnowflakeS3BackupMode")`).
    fn modes(self) -> &'static [&'static str] {
        match self {
            // "Disabled" backs nothing up; "Enabled" backs every record up.
            Self::AmazonS3 | Self::Redshift => &["Disabled", "Enabled"],
            // "FailedEventsOnly" backs up what could not be delivered; "AllEvents" backs up
            // every record as well as those.
            Self::Splunk => &["FailedEventsOnly", "AllEvents"],
            // The same pair under the Snowflake destination's own spelling.
            Self::Snowflake => &["FailedDataOnly", "AllData"],
        }
    }

    /// How much `mode` backs up, counted from the narrowest mode of this kind.
    ///
    /// A destination carrying NO mode backs up as little as one can: where the model
    /// documents a default it is the first value of that kind's enum
    /// ("you can update it to enable Amazon S3 backup if it is disabled" —
    /// `ExtendedS3DestinationConfiguration$S3BackupMode` and
    /// `RedshiftDestinationConfiguration$S3BackupMode`; "The default value is
    /// FailedEventsOnly" — `SplunkDestinationConfiguration$S3BackupMode`), and where it
    /// documents none there is nothing narrower for an update to move to anyway.
    fn coverage(self, mode: Option<&str>) -> usize {
        mode.and_then(|mode| self.modes().iter().position(|declared| *declared == mode))
            .unwrap_or_default()
    }

    /// The sentence a narrowing of this kind's backup is refused with.
    ///
    /// A kind whose narrowest mode backs NOTHING up ([`Self::narrowest_mode_is_no_backup`])
    /// is asked to switch the backup off, which is how Firehose states that refusal
    /// ([`crate::service::UNSUPPORTED_S3_BACKUP_DISABLE`]); for a kind whose modes select
    /// WHICH records are backed up the backup stays on, so the refusal names the two modes
    /// instead ([`crate::service::unsupported_s3_backup_mode_change_message`]).
    fn refusal(self, in_force: Option<&str>, requested: Option<&str>) -> String {
        if self.narrowest_mode_is_no_backup() {
            return crate::service::UNSUPPORTED_S3_BACKUP_DISABLE.to_string();
        }
        crate::service::unsupported_s3_backup_mode_change_message(
            in_force.unwrap_or(self.modes()[0]),
            requested.unwrap_or(self.modes()[0]),
        )
    }

    /// Whether this kind's narrowest mode performs no backup at all (`Disabled`), rather
    /// than backing up a narrower selection of records.
    fn narrowest_mode_is_no_backup(self) -> bool {
        matches!(self, Self::AmazonS3 | Self::Redshift)
    }
}
