// SPDX-License-Identifier: CC0-1.0

//! The EXPORT concern of this service's state: the export task `StartExport` records, the
//! inventory sheet an export writes out of the account's waves, applications and source
//! servers, and the refusals the operation that starts it words.
//!
//! An export is the mirror of an import ([`super::imports`]): where an import READS one
//! comma-separated object into the account's records, an export WRITES the account's records
//! into one such object, in the same template ([`super::import_sheet`]) — so a sheet this
//! service exported is a sheet it can import again.
//!
//! The sheet is written when the export STARTS, so what the task reports is what the store
//! held at that moment and no read has to make the export happen. What the clock owes is the
//! task's own settlement: the status is not stored but read from [`EXPORT_SETTLES_AFTER`], so
//! two reads at the same instant answer the same status and a caller that reads the task
//! straight after starting it still sees it running.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, SystemTime};

use super::import_sheet::SheetRow;
use super::*;
use crate::ops::types::{ExportErrorData, ExportTask, ExportTaskError, ExportTaskSummary};

/// The most export tasks this store holds at a time — per account AND in total.
///
/// The emulator's own bound on a caller-driven growth site, not a claim about any AWS quota:
/// the same reasoning as [`IMPORT_QUOTA`]. `StartExport` reads
/// [`ComAmazonawsMgnApplicationmigrationserviceState::export_store_is_full`] before it mints
/// anything and refuses past it with the modelled `ServiceQuotaExceededException`.
pub const EXPORT_QUOTA: usize = 1_000;

/// How long an export takes before the clock owes its settlement.
///
/// The emulator's own span for a transition it owes rather than a figure AWS documents: a
/// real export takes as long as the records it writes take. It is never zero, so a caller
/// that reads the task straight after starting it still sees the export running.
pub const EXPORT_SETTLES_AFTER: Duration = Duration::from_secs(3);

/// The most rows one export writes: a row carries one wave, application or source server of
/// the account, and each of those stores is bounded per account, so the sheet an export
/// writes is bounded by the records a caller can hold in the first place.
pub const MAX_EXPORT_SHEET_ROWS: usize = WAVE_QUOTA + APPLICATION_QUOTA + SOURCE_SERVER_QUOTA;

/// The media type an exported inventory sheet is stored under: it is a comma-separated file,
/// which is also what the modelled `S3Key` pattern (`^[^\x00]{1,1020}\.csv$`) requires the
/// destination to be named as.
pub const EXPORT_SHEET_MEDIA_TYPE: &str = "text/csv";

/// The `exportID` prefix the model's `^export-[0-9a-zA-Z]{17}$` pattern requires.
const EXPORT_ID_PREFIX: &str = "export-";

/// How many `[0-9a-zA-Z]` characters follow the prefix of an `ExportID` (model pattern
/// `^export-[0-9a-zA-Z]{17}$`, length 24..24).
const EXPORT_ID_BODY_LEN: usize = 17;

/// The `resourceType` an export refusal names: the modelled resource shape
/// `com.amazonaws.mgn#ExportResource` without the `Resource` suffix, as the API spells the
/// kind.
const EXPORT_RESOURCE_TYPE: &str = "Export";

/// The `ExportStatus` a task carries while its sheet is still being written, taken from the
/// model's own generated value list.
pub const EXPORT_STATUS_STARTED: &str = export_status("STARTED");

/// The `ExportStatus` a task carries once the clock owes its settlement and its sheet was
/// written, likewise.
pub const EXPORT_STATUS_SUCCEEDED: &str = export_status("SUCCEEDED");

/// The `ExportStatus` a task carries once it settled without its sheet having been stored —
/// a destination the object store would not take the object into.
pub const EXPORT_STATUS_FAILED: &str = export_status("FAILED");

/// The `progressPercentage` a task reports while it is still running, and the one it reports
/// once it has settled: an export that has settled has done all of its work, whether or not
/// its sheet was stored.
const EXPORT_PROGRESS_RUNNING: f32 = 0.0;
const EXPORT_PROGRESS_SETTLED: f32 = 100.0;

/// The `ExportStatus` value the model spells `wanted`, resolved at compile time against
/// `ops::types::EXPORT_STATUS_VALUES` (generated from the Smithy model), exactly as
/// [`super::VALIDATION_FIELD_FAILED`] is: a name the model does not declare is a compile
/// error, not a wire value no client would recognise.
const fn export_status(wanted: &str) -> &str {
    let declared = crate::ops::types::EXPORT_STATUS_VALUES;
    let mut index = 0;
    while index < declared.len() {
        if same_ascii(declared[index], wanted) {
            return declared[index];
        }
        index += 1;
    }
    panic!("the model declares no such ExportStatus")
}

/// What an export WROTE, per entity: how many waves, applications and source servers of the
/// account its sheet carries.
///
/// Counted as the rows are built, so the summary a read reports is what the sheet holds
/// rather than a second tally of the store.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExportCounts {
    pub waves_count: i64,
    pub applications_count: i64,
    pub servers_count: i64,
}

impl ExportCounts {
    /// These counts as the model's `ExportTaskSummary` structure.
    pub fn to_shape(self) -> ExportTaskSummary {
        ExportTaskSummary {
            servers_count: self.servers_count,
            applications_count: self.applications_count,
            waves_count: self.waves_count,
        }
    }
}

/// One thing an export ran into, as `ListExportErrors` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportFailure {
    /// What went wrong, as the `rawError` member carries it.
    pub raw_error: String,
}

impl ExportFailure {
    /// A failure of the whole export — its sheet could not be stored at the destination the
    /// request named.
    pub fn of_the_export(raw_error: String) -> Self {
        Self { raw_error }
    }

    /// This failure as the model's `ExportTaskError` structure, where `at` is the instant the
    /// export it belongs to settled.
    pub fn to_shape(&self, at: SystemTime) -> ExportTaskError {
        ExportTaskError {
            error_date_time: Some(iso8601(to_date_time(at))),
            error_data: Some(ExportErrorData {
                raw_error: Some(self.raw_error.clone()),
            }),
        }
    }
}

/// One stored export task: where `StartExport` was pointed, what its sheet carried, and what
/// it ran into.
///
/// The status is NOT stored: it follows from [`Self::settles_at`], so no read has to move it
/// on and two reads at the same instant answer the same task.
#[derive(Debug, Clone)]
pub struct ExportRecord {
    pub export_id: String,
    pub arn: String,
    /// The account the export ran for, so one account's exports are never another's to read.
    pub account_id: String,
    /// The object the sheet was written to, as the request named it — echoed back by every
    /// read of the task.
    pub s3_bucket: String,
    pub s3_key: String,
    /// The account the request expected to own the destination bucket, when it named one.
    pub s3_bucket_owner: Option<String>,
    /// Stored sorted, so the tags a read reports are in one stable order.
    pub tags: BTreeMap<String, String>,
    pub started_at: SystemTime,
    /// The instant this export is due to have settled: until then it is running, from then
    /// on it has succeeded or failed.
    pub settles_at: SystemTime,
    /// What the sheet it wrote carried.
    pub counts: ExportCounts,
    /// What the export ran into, in the order it ran into it.
    pub failures: Vec<ExportFailure>,
    /// Set when the object store did not take the sheet: such an export settles `FAILED`
    /// rather than `SUCCEEDED`, because there is no exported object to find.
    pub unstored: bool,
}

impl ExportRecord {
    /// Whether this export is still running at `now`: the clock has not reached the instant
    /// its settlement is owed at.
    pub fn is_running(&self, now: SystemTime) -> bool {
        now < self.settles_at
    }

    /// This export's `status` at `now`: one of the model's `ExportStatus` values, read from
    /// the stored instants and from whether its sheet was stored at all.
    pub fn status(&self, now: SystemTime) -> &'static str {
        if self.is_running(now) {
            EXPORT_STATUS_STARTED
        } else if self.unstored {
            EXPORT_STATUS_FAILED
        } else {
            EXPORT_STATUS_SUCCEEDED
        }
    }

    /// The instant this export settled, or `None` while it is still running.
    pub fn ended_at(&self, now: SystemTime) -> Option<SystemTime> {
        if self.is_running(now) {
            None
        } else {
            Some(self.settles_at)
        }
    }

    /// This export as the model's `ExportTask` structure — the shape `StartExport` answers
    /// with and `ListExports` lists — as of `now`.
    pub fn to_shape(&self, now: SystemTime) -> ExportTask {
        ExportTask {
            export_id: Some(self.export_id.clone()),
            arn: Some(self.arn.clone()),
            s3_bucket: Some(self.s3_bucket.clone()),
            s3_key: Some(self.s3_key.clone()),
            s3_bucket_owner: self.s3_bucket_owner.clone(),
            creation_date_time: Some(iso8601(to_date_time(self.started_at))),
            end_date_time: self.ended_at(now).map(|at| iso8601(to_date_time(at))),
            status: Some(self.status(now).to_string()),
            progress_percentage: Some(if self.is_running(now) {
                EXPORT_PROGRESS_RUNNING
            } else {
                EXPORT_PROGRESS_SETTLED
            }),
            summary: Some(self.counts.to_shape()),
            tags: map_shape(&self.tags),
        }
    }

    /// What this export ran into, as the model's `ExportTaskError` structures — the items
    /// `ListExportErrors` lists — as of `now`.
    ///
    /// Empty while the export is still running: an error is something the export HAS run
    /// into, and until it settles its sheet is still being written.
    pub fn error_shapes(&self, now: SystemTime) -> Vec<ExportTaskError> {
        match self.ended_at(now) {
            None => Vec::new(),
            Some(at) => self
                .failures
                .iter()
                .map(|failure| failure.to_shape(at))
                .collect(),
        }
    }
}

impl ComAmazonawsMgnApplicationmigrationserviceState {
    /// Every export of `account_id`, in the order they were started.
    pub fn exports_of(&self, account_id: &str) -> Vec<&ExportRecord> {
        self.export_order
            .iter()
            .filter_map(|id| self.exports.get(id))
            .filter(|export| export.account_id == account_id)
            .collect()
    }

    /// The export `export_id` names within `account_id`, or `None` — an export of another
    /// account is not visible to this one.
    pub fn export_of(&self, account_id: &str, export_id: &str) -> Option<&ExportRecord> {
        self.exports
            .get(export_id)
            .filter(|export| export.account_id == account_id)
    }

    /// A fresh `exportID` no stored export holds.
    pub fn mint_export_id(&self) -> String {
        loop {
            let candidate = mint_id(EXPORT_ID_PREFIX, EXPORT_ID_BODY_LEN);
            if !self.exports.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    /// Whether the export store is full: either the account already holds [`EXPORT_QUOTA`]
    /// exports, or the whole store does. Read before a start mints anything, so neither
    /// count can be grown past the bound.
    pub fn export_store_is_full(&self, account_id: &str) -> bool {
        self.exports.len() >= EXPORT_QUOTA || self.exports_of(account_id).len() >= EXPORT_QUOTA
    }

    /// Store a started export, remembering its place in the order exports were started.
    ///
    /// Answers whether it was stored, exactly as [`Self::insert_import`] does: a store
    /// already at [`EXPORT_QUOTA`] refuses rather than growing past the bound, and an insert
    /// under an id another account already holds is refused rather than replacing that
    /// account's record.
    pub fn insert_export(&mut self, export: ExportRecord) -> bool {
        let id = export.export_id.clone();
        let held = self.exports.get(&id);
        if held.is_some_and(|held| held.account_id != export.account_id) {
            return false;
        }
        let known = held.is_some();
        if !known && self.exports.len() >= EXPORT_QUOTA {
            return false;
        }
        if !known {
            self.export_order.push(id.clone());
        }
        self.exports.insert(id, export);
        true
    }

    /// The inventory sheet an export of `account_id` writes, as the rows of the import
    /// template ([`super::import_sheet`]), with what those rows carry.
    ///
    /// Every wave, application and source server the account holds is in exactly one row's
    /// worth of columns: a row carries the wave its application sits in and the application
    /// its source server is associated with, so the membership an import reads back out of
    /// such a sheet is the membership the store holds. A record whose parent the account
    /// does not hold is still exported, in a row that names only what it is: the sheet
    /// reports the store rather than a selection of it.
    ///
    /// The rows are bounded by [`MAX_EXPORT_SHEET_ROWS`], which the per-account stores
    /// already bound: no caller can grow one export's sheet past the records it may hold.
    pub fn export_sheet_rows(&self, account_id: &str) -> (Vec<SheetRow>, ExportCounts) {
        let waves = self.waves_of(account_id);
        let applications = self.applications_of(account_id);
        let servers = self.source_servers_of(account_id);

        let mut rows: Vec<SheetRow> = Vec::new();
        let mut counts = ExportCounts::default();
        // Which records a row has already carried, so a record whose parent the account does
        // not hold is exported exactly once, by the pass that catches it.
        let mut exported_applications: BTreeSet<&str> = BTreeSet::new();
        let mut exported_servers: BTreeSet<&str> = BTreeSet::new();

        for wave in &waves {
            counts.waves_count += 1;
            let in_wave: Vec<&&Application> = applications
                .iter()
                .filter(|application| {
                    application.wave_id.as_deref() == Some(wave.wave_id.as_str())
                })
                .collect();
            if in_wave.is_empty() {
                push_row(&mut rows, sheet_row(Some(wave), None, None));
                continue;
            }
            for application in in_wave {
                counts.applications_count += 1;
                exported_applications.insert(application.application_id.as_str());
                let associated = servers_of(&servers, &application.application_id);
                if associated.is_empty() {
                    push_row(&mut rows, sheet_row(Some(wave), Some(application), None));
                    continue;
                }
                for server in associated {
                    counts.servers_count += 1;
                    exported_servers.insert(server.source_server_id.as_str());
                    push_row(
                        &mut rows,
                        sheet_row(Some(wave), Some(application), Some(server)),
                    );
                }
            }
        }

        // The applications no wave's pass carried: the ones in no wave, and the ones whose
        // `waveID` names a wave this account does not hold.
        for application in &applications {
            if exported_applications.contains(application.application_id.as_str()) {
                continue;
            }
            counts.applications_count += 1;
            let associated = servers_of(&servers, &application.application_id);
            if associated.is_empty() {
                push_row(&mut rows, sheet_row(None, Some(application), None));
                continue;
            }
            for server in associated {
                counts.servers_count += 1;
                exported_servers.insert(server.source_server_id.as_str());
                push_row(&mut rows, sheet_row(None, Some(application), Some(server)));
            }
        }

        // And the source servers no application's pass carried: the ones associated with no
        // application, and the ones whose `applicationID` names one this account does not
        // hold.
        for server in &servers {
            if exported_servers.contains(server.source_server_id.as_str()) {
                continue;
            }
            counts.servers_count += 1;
            push_row(&mut rows, sheet_row(None, None, Some(server)));
        }

        // The header row is the file's first row, so the first row that carries a record is
        // its second — the `rowNumber` a later import of this sheet reports.
        for (offset, row) in rows.iter_mut().enumerate() {
            row.row_number = i64::try_from(offset).unwrap_or(i64::MAX).saturating_add(2);
        }
        (rows, counts)
    }
}

/// Add `row` to the sheet, up to [`MAX_EXPORT_SHEET_ROWS`].
fn push_row(rows: &mut Vec<SheetRow>, row: SheetRow) {
    if rows.len() >= MAX_EXPORT_SHEET_ROWS {
        return;
    }
    rows.push(row);
}

/// The source servers associated with `application_id`, in registration order.
fn servers_of<'a>(servers: &[&'a SourceServer], application_id: &str) -> Vec<&'a SourceServer> {
    servers
        .iter()
        .copied()
        .filter(|server| server.application_id.as_deref() == Some(application_id))
        .collect()
}

/// One row of the sheet, carrying whichever of the three records it is about.
///
/// The row number is filled in afterwards, once the sheet's row ORDER is settled.
fn sheet_row(
    wave: Option<&Wave>,
    application: Option<&Application>,
    server: Option<&SourceServer>,
) -> SheetRow {
    SheetRow {
        row_number: 0,
        wave_name: wave.map(|wave| wave.name.clone()),
        wave_description: wave.and_then(|wave| wave.description.clone()),
        application_name: application.map(|application| application.name.clone()),
        application_description: application.and_then(|application| application.description.clone()),
        source_server_id: server.map(|server| server.source_server_id.clone()),
    }
}

/// The ARN of an export task: `arn:aws:mgn:<region>:<account>:export/<exportID>`.
pub fn export_arn(region: &str, export_id: &str) -> String {
    ::engine::emulator_arn(ARN_NAMESPACE, region, &format!("export/{export_id}"))
}

/// The `rawError` of an export whose destination the object store answered it holds no bucket
/// for.
pub fn absent_destination_raw_error(bucket: &str, key: &str) -> String {
    format!("The object {bucket}/{key} could not be written: there is no such bucket.")
}

/// The `rawError` of an export whose destination the object store answered may not be
/// written — a bucket another account owns among them.
pub fn denied_destination_raw_error(bucket: &str, key: &str) -> String {
    format!("The object {bucket}/{key} may not be written.")
}

/// The `rawError` of an export whose sheet could not be stored through the object store at
/// all: the store answered something else about the destination, or nothing answered the
/// write.
pub fn unwritable_destination_raw_error(bucket: &str, key: &str) -> String {
    format!("The object {bucket}/{key} could not be written.")
}

/// The modelled refusal for an account already holding [`EXPORT_QUOTA`] exports, so no
/// further one can be recorded.
pub fn export_quota_exceeded(account_id: &str) -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: Some(format!(
            "Account {account_id} already holds the maximum of {EXPORT_QUOTA} exports."
        )),
        code: None,
        resource_id: None,
        resource_type: Some(EXPORT_RESOURCE_TYPE.to_string()),
        service_code: Some(ARN_NAMESPACE.to_string()),
        quota_code: None,
        quota_value: i32::try_from(EXPORT_QUOTA).ok(),
    }
}

/// The modelled server fault for an export the store would not take, though the bound was
/// read and the id minted unheld under the same lock.
pub fn export_not_stored() -> InternalServerException {
    InternalServerException {
        message: "the export task could not be stored".to_string(),
        retry_after_seconds: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store with `account` initialized, for the sheets below.
    fn store(account: &str) -> ComAmazonawsMgnApplicationmigrationserviceState {
        let mut store = ComAmazonawsMgnApplicationmigrationserviceState::default();
        assert!(
            store.initialize_account(account),
            "the test account must be recordable as initialized"
        );
        store
    }

    /// Record a wave of `account`, answering its `waveID`.
    fn wave(
        store: &mut ComAmazonawsMgnApplicationmigrationserviceState,
        account: &str,
        name: &str,
    ) -> String {
        let wave_id = store.mint_wave_id();
        let stored = store.insert_wave(Wave {
            wave_id: wave_id.clone(),
            arn: wave_arn("us-east-1", &wave_id),
            name: name.to_string(),
            account_id: account.to_string(),
            ..Wave::default()
        });
        assert!(stored, "the wave {name:?} must be storable");
        wave_id
    }

    /// Record an application of `account`, answering its `applicationID`.
    fn application(
        store: &mut ComAmazonawsMgnApplicationmigrationserviceState,
        account: &str,
        name: &str,
        wave_id: Option<&str>,
    ) -> String {
        let application_id = store.mint_application_id();
        let stored = store.insert_application(Application {
            application_id: application_id.clone(),
            arn: application_arn("us-east-1", &application_id),
            name: name.to_string(),
            account_id: account.to_string(),
            wave_id: wave_id.map(str::to_string),
            ..Application::default()
        });
        assert!(stored, "the application {name:?} must be storable");
        application_id
    }

    /// Register a source server of `account`, answering its `sourceServerID`.
    fn source_server(
        store: &mut ComAmazonawsMgnApplicationmigrationserviceState,
        account: &str,
        application_id: Option<&str>,
    ) -> String {
        let source_server_id = store.mint_source_server_id();
        let stored = store.insert_source_server(SourceServer {
            source_server_id: source_server_id.clone(),
            arn: source_server_arn("us-east-1", &source_server_id),
            account_id: account.to_string(),
            application_id: application_id.map(str::to_string),
            ..SourceServer::default()
        });
        assert!(stored, "the source server {source_server_id:?} must be storable");
        source_server_id
    }

    /// RULE: every wave, application and source server the account holds is carried by the
    /// sheet exactly once, in a row that also names the records it belongs to, and the
    /// summary counts what the sheet carried.
    #[test]
    fn the_sheet_carries_every_record_of_the_account_once() {
        let account = "000000000000";
        let mut store = store(account);
        let wave_one = wave(&mut store, account, "wave-one");
        // A wave with no application in it, so the sheet still names it.
        wave(&mut store, account, "wave-two");
        let billing = application(&mut store, account, "billing", Some(&wave_one));
        // An application in no wave, and one whose only row is its own.
        application(&mut store, account, "reporting", None);
        let server_one = source_server(&mut store, account, Some(&billing));
        let server_two = source_server(&mut store, account, Some(&billing));
        // A source server associated with no application.
        let loose = source_server(&mut store, account, None);

        let (rows, counts) = store.export_sheet_rows(account);
        assert_eq!(
            counts,
            ExportCounts {
                waves_count: 2,
                applications_count: 2,
                servers_count: 3,
            },
            "the summary counts every record of the account once, got {counts:?}"
        );
        let numbers: Vec<i64> = rows.iter().map(|row| row.row_number).collect();
        let expected: Vec<i64> = (2..2 + rows.len() as i64).collect();
        assert_eq!(
            numbers, expected,
            "the rows are numbered from the header as the first row, got {numbers:?}"
        );
        let named: Vec<(Option<&str>, Option<&str>, Option<&str>)> = rows
            .iter()
            .map(|row| {
                (
                    row.wave_name.as_deref(),
                    row.application_name.as_deref(),
                    row.source_server_id.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            named,
            vec![
                (Some("wave-one"), Some("billing"), Some(server_one.as_str())),
                (Some("wave-one"), Some("billing"), Some(server_two.as_str())),
                (Some("wave-two"), None, None),
                (None, Some("reporting"), None),
                (None, None, Some(loose.as_str())),
            ],
            "each row names the records it is about, got {named:?}"
        );
    }

    /// RULE: an export's status follows from the stored instants and from whether its sheet
    /// was stored, so no read moves it on, and its errors are reported only once it settled.
    #[test]
    fn the_status_follows_from_the_clock_and_from_whether_the_sheet_was_stored() {
        let started_at = SystemTime::now();
        let settles_at = started_at + EXPORT_SETTLES_AFTER;
        let export = |unstored: bool| ExportRecord {
            export_id: "export-0123456789abcdefg".to_string(),
            arn: export_arn("us-east-1", "export-0123456789abcdefg"),
            account_id: "000000000000".to_string(),
            s3_bucket: "migration-inventory".to_string(),
            s3_key: "exports/plan.csv".to_string(),
            s3_bucket_owner: None,
            tags: BTreeMap::new(),
            started_at,
            settles_at,
            counts: ExportCounts::default(),
            failures: if unstored {
                vec![ExportFailure::of_the_export(
                    absent_destination_raw_error("migration-inventory", "exports/plan.csv"),
                )]
            } else {
                Vec::new()
            },
            unstored,
        };

        let rows: &[(&str, bool, SystemTime, &str, bool)] = &[
            ("while it runs", false, started_at, EXPORT_STATUS_STARTED, false),
            (
                "once it settled with its sheet stored",
                false,
                settles_at,
                EXPORT_STATUS_SUCCEEDED,
                false,
            ),
            (
                "while an export whose sheet was not stored runs",
                true,
                started_at,
                EXPORT_STATUS_STARTED,
                false,
            ),
            (
                "once an export whose sheet was not stored settled",
                true,
                settles_at,
                EXPORT_STATUS_FAILED,
                true,
            ),
        ];
        for (case, unstored, now, expected, reports_errors) in rows {
            let export = export(*unstored);
            let actual = export.status(*now);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
            let errors = export.error_shapes(*now);
            assert_eq!(
                !errors.is_empty(),
                *reports_errors,
                "case {case:?}: expected errors reported {reports_errors}, got {errors:?}"
            );
            let shape = export.to_shape(*now);
            assert_eq!(
                shape.end_date_time.is_some(),
                !export.is_running(*now),
                "case {case:?}: an end instant is reported exactly once it settled, got {:?}",
                shape.end_date_time
            );
        }
    }
}
