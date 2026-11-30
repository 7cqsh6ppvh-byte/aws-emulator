// SPDX-License-Identifier: CC0-1.0

//! The account's SYSTEM TABLES configuration — one record per Amazon EMR platform.
//!
//! "System tables store Amazon EMR operational data as Apache Iceberg tables in Amazon S3
//! Tables in your account" (`PutSystemTablesConfiguration` doc, Smithy model), and the
//! configuration is per PLATFORM: `PutSystemTablesConfiguration` "replaces that platform's
//! system tables configuration; platforms that you don't specify are unchanged", and
//! `GetSystemTablesConfiguration` reports "which system tables are enabled, how they are
//! encrypted, and the status of each table".
//!
//! A platform nobody has configured is NOT stored: it is reported from
//! [`SystemTablesRecord::never_configured`], which is the documented account default — "a
//! platform that has never been configured has a Mode of NONE, and each of its tables is
//! DISABLED" (`GetSystemTablesConfigurationOutput$Configurations` doc).
//!
//! The per-table STATUS is a PROJECTION of the stored record and the clock, not a stored
//! field ([`SystemTablesRecord::table_status`]): enabling a platform's tables owes the move
//! from `PROVISIONING` to `ACTIVE` one [`SYSTEM_TABLES_PROVISIONING_SPAN`] later — "tables
//! are set up asynchronously: a table that you enable reports PROVISIONING until it is
//! ready" — so a read reports the status the clock has already made due without writing
//! anything, and a later reader sees exactly what this one did.

use std::time::{Duration, SystemTime};

use super::{ComAmazonawsEmrElasticmapreduceState, CLUSTER_PHASE_SPAN};
use crate::ops::types::{
    SystemTable, SystemTablesConfigurationSummary, SystemTablesEncryptionConfiguration,
    SystemTablesSelection, SYSTEM_TABLES_PLATFORM_VALUES, SYSTEM_TABLE_TYPE_VALUES,
};

/// `com.amazonaws.emr#SystemTablesMode`, as the wire carries it
/// (`smithy_query(query="shape", shape="SystemTablesMode")`): "which system tables are
/// enabled for a platform: ALL (every table type) or NONE (no table types)".
pub mod system_tables_mode {
    /// Every table type is enabled.
    pub const ALL: &str = "ALL";
    /// No table type is enabled.
    pub const NONE: &str = "NONE";
}

/// `com.amazonaws.emr#SystemTableStatus`, as the wire carries it
/// (`smithy_query(query="shape", shape="SystemTableStatus")`).
pub mod system_table_status {
    /// The table type is not enabled for the platform.
    pub const DISABLED: &str = "DISABLED";
    /// The table is being set up and is not ready yet.
    pub const PROVISIONING: &str = "PROVISIONING";
    /// The table is set up and receiving operational data.
    pub const ACTIVE: &str = "ACTIVE";
}

/// How long after the `PutSystemTablesConfiguration` that enables them a platform's tables
/// stop reporting `PROVISIONING` and report `ACTIVE`.
///
/// CHOSEN, not documented: the real service sets the tables up in Amazon S3 Tables, which
/// takes minutes. The span is the one every other resource of this service comes up over
/// ([`CLUSTER_PHASE_SPAN`]) rather than a shorter one of its own, because
/// `PutSystemTablesConfiguration` documents the wait as something a client POLLS through —
/// "a table that you enable reports PROVISIONING until it is ready. Use
/// GetSystemTablesConfiguration to check its status" — so it has to be long enough that a
/// client reading straight back observes `PROVISIONING`. Stored as a due instant — nothing
/// sleeps.
pub const SYSTEM_TABLES_PROVISIONING_SPAN: Duration = CLUSTER_PHASE_SPAN;

/// How long after the `PutSystemTablesConfiguration` that disables them the storage of a
/// platform's tables is still transitioning, during which a put naming that platform is
/// refused: "if the storage for your system tables is still transitioning after a recent
/// deletion, the operation returns a ConflictException" (`PutSystemTablesConfiguration`
/// doc).
///
/// CHOSEN for the same reason, and the same span: tearing the storage down is the mirror of
/// setting it up, and the window has to be observable for the documented refusal to be
/// reachable at all. Stored as a due instant — nothing sleeps.
pub const SYSTEM_TABLES_STORAGE_SETTLING_SPAN: Duration = SYSTEM_TABLES_PROVISIONING_SPAN;

/// The platforms a configuration is held for, in the order
/// `GetSystemTablesConfiguration` and `PutSystemTablesConfiguration` report them in.
///
/// The set is the model's own enumerated type, through the value set rendered from it
/// (`SYSTEM_TABLES_PLATFORM_VALUES`), so a platform the model gains is reported without
/// anything being added here.
pub fn system_tables_platforms() -> &'static [&'static str] {
    SYSTEM_TABLES_PLATFORM_VALUES
}

/// The system tables configuration of ONE Amazon EMR platform, as the last
/// `PutSystemTablesConfiguration` naming that platform left it.
///
/// The wire shape `SystemTablesConfigurationSummary` is a PROJECTION of this record and the
/// clock ([`Self::to_summary`]); no handler builds that shape from its own input.
#[derive(Debug, Clone)]
pub struct SystemTablesRecord {
    /// The `SystemTablesSelection$Mode` last put for this platform.
    pub mode: String,
    /// The `SystemTablesEncryptionConfiguration` last put beside it, which says "how they
    /// are encrypted"; absent when the put carried none.
    pub encryption: Option<SystemTablesEncryptionConfiguration>,
    /// When the tables this platform enabled stop reporting `PROVISIONING`, while the clock
    /// still owes that move; `None` once nothing is owed, and for a platform whose tables
    /// are not enabled.
    pub tables_active_due_at: Option<SystemTime>,
    /// Until when the storage of this platform's tables is still transitioning after a
    /// deletion, while that is still true.
    pub storage_settling_until: Option<SystemTime>,
}

impl SystemTablesRecord {
    /// The configuration of a platform nobody has configured: "a Mode of NONE, and each of
    /// its tables is DISABLED" (`GetSystemTablesConfigurationOutput$Configurations` doc).
    pub fn never_configured() -> Self {
        Self {
            mode: system_tables_mode::NONE.to_string(),
            encryption: None,
            tables_active_due_at: None,
            storage_settling_until: None,
        }
    }

    /// The status every table type of this platform reports at `now`.
    ///
    /// Derived, never stored: a platform whose tables are not enabled reports `DISABLED`,
    /// and one whose tables are enabled reports `PROVISIONING` until the set-up the clock
    /// owes comes due and `ACTIVE` from then on.
    pub fn table_status(&self, now: SystemTime) -> &'static str {
        if self.mode != system_tables_mode::ALL {
            return system_table_status::DISABLED;
        }
        match self.tables_active_due_at {
            Some(due) if now < due => system_table_status::PROVISIONING,
            _ => system_table_status::ACTIVE,
        }
    }

    /// Whether the storage of this platform's tables is still transitioning at `now` after a
    /// deletion, which is what `PutSystemTablesConfiguration` refuses a put naming the
    /// platform for.
    pub fn storage_settling(&self, now: SystemTime) -> bool {
        self.storage_settling_until.is_some_and(|until| now < until)
    }

    /// This record projected onto the wire shape for `platform`.
    ///
    /// `Tables` carries EVERY table type the model declares — "the status of each system
    /// table type for the platform, including table types that the platform doesn't enable"
    /// (`SystemTablesConfigurationSummary$Tables` doc) — in the order of the value set
    /// rendered from `com.amazonaws.emr#SystemTableType`, so a table type the model gains is
    /// reported without anything being added here.
    pub fn to_summary(
        &self,
        platform: &str,
        now: SystemTime,
    ) -> SystemTablesConfigurationSummary {
        let status = self.table_status(now);
        SystemTablesConfigurationSummary {
            platform: platform.to_string(),
            system_tables: SystemTablesSelection {
                mode: self.mode.clone(),
            },
            encryption_configuration: self.encryption.clone(),
            tables: SYSTEM_TABLE_TYPE_VALUES
                .iter()
                .map(|table_type| SystemTable {
                    table_type: (*table_type).to_string(),
                    status: status.to_string(),
                    // `SystemTable$StatusReason` says why a table is in its status; nothing
                    // here puts a table in a status that needs explaining, so none is
                    // reported rather than one being invented.
                    status_reason: None,
                })
                .collect(),
        }
    }
}

impl ComAmazonawsEmrElasticmapreduceState {
    /// The configuration of `platform` at `now` — the stored record, or the documented
    /// never-configured default when no put has named it.
    pub fn system_tables_summary(
        &self,
        platform: &str,
        now: SystemTime,
    ) -> SystemTablesConfigurationSummary {
        match self.system_tables.get(platform) {
            Some(record) => record.to_summary(platform, now),
            None => SystemTablesRecord::never_configured().to_summary(platform, now),
        }
    }

    /// The configuration of EVERY platform at `now`, in
    /// [`system_tables_platforms`] order.
    pub fn system_tables_summaries(
        &self,
        now: SystemTime,
    ) -> Vec<SystemTablesConfigurationSummary> {
        system_tables_platforms()
            .iter()
            .map(|platform| self.system_tables_summary(platform, now))
            .collect()
    }

    /// Whether the storage of `platform`'s tables is still transitioning at `now`.
    pub fn system_tables_storage_settling(&self, platform: &str, now: SystemTime) -> bool {
        self.system_tables
            .get(platform)
            .is_some_and(|record| record.storage_settling(now))
    }

    /// Replace `platform`'s system tables configuration with `mode` and `encryption`.
    ///
    /// Only a CHANGE moves the tables: enabling tables that were not enabled starts the
    /// set-up the clock owes, and disabling tables that were enabled starts the teardown
    /// whose window a later put is refused in. Putting the mode a platform already holds
    /// leaves its tables where they are, so re-putting a configuration does not send an
    /// `ACTIVE` table back to `PROVISIONING`.
    pub fn put_system_tables(
        &mut self,
        platform: &str,
        mode: &str,
        encryption: Option<SystemTablesEncryptionConfiguration>,
        now: SystemTime,
    ) {
        let previous = self
            .system_tables
            .get(platform)
            .cloned()
            .unwrap_or_else(SystemTablesRecord::never_configured);
        let enabling = mode == system_tables_mode::ALL;
        let was_enabled = previous.mode == system_tables_mode::ALL;
        let record = SystemTablesRecord {
            mode: mode.to_string(),
            encryption,
            tables_active_due_at: match (enabling, was_enabled) {
                (true, true) => previous.tables_active_due_at,
                (true, false) => now.checked_add(SYSTEM_TABLES_PROVISIONING_SPAN),
                (false, _) => None,
            },
            storage_settling_until: if enabling || !was_enabled {
                previous.storage_settling_until.filter(|until| now < *until)
            } else {
                now.checked_add(SYSTEM_TABLES_STORAGE_SETTLING_SPAN)
            },
        };
        self.system_tables.insert(platform.to_string(), record);
    }
}

/// `ValidationException$Message` for a `PutSystemTablesConfiguration` whose `Platforms`
/// names one platform twice.
///
/// The requirement is the model's own: "specify each platform at most once"
/// (`PutSystemTablesConfigurationInput$Platforms` doc), and the sentence names the member
/// and the platform that breaks it, so the caller can fix the request from the text alone.
pub fn duplicate_system_tables_platform_message(platform: &str) -> String {
    format!(
        "Platforms specifies the platform {platform} more than once. Specify each platform \
         at most once."
    )
}

/// `ConflictException$Message` for a `PutSystemTablesConfiguration` naming a platform whose
/// system tables storage is still transitioning after a deletion.
///
/// The sentence is the one the operation documents for that refusal — "if the storage for
/// your system tables is still transitioning after a recent deletion, the operation returns
/// a ConflictException. Wait a few minutes and retry." — with the platform it holds for
/// named.
pub fn system_tables_storage_transitioning_message(platform: &str) -> String {
    format!(
        "The storage for your system tables on {platform} is still transitioning after a \
         recent deletion. Wait a few minutes and retry."
    )
}
