// SPDX-License-Identifier: CC0-1.0

//! The IMPORT concern of this service's state: the import task `StartImport` records, what
//! running an inventory sheet into the account's waves, applications and source servers
//! PLACED, the errors the rows it could not place left behind, and the refusals those
//! operations word.
//!
//! An import is a bulk WRITE of the migration plan: the sheet it is pointed at
//! ([`super::import_sheet`]) names waves and applications by NAME, so a row whose name the
//! account already holds changes that record in place and a row whose name it does not holds
//! mints one. That is why the task's summary reports two counts per entity — how many of
//! them the import created and how many it modified — and why an import is idempotent in
//! the only sense a bulk write can be: running the same sheet twice creates nothing the
//! first run already created.
//!
//! The rows are placed when the import STARTS, so every record it creates is in the store
//! from that moment and no read has to make the import happen. What the clock owes is the
//! task's own settlement: the status is not stored but read from
//! [`IMPORT_SETTLES_AFTER`], so two reads at the same instant answer the same status and a
//! caller that reads the task straight after starting it still sees it running.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use super::import_sheet::{SheetFault, SheetRow};
use super::*;
use crate::ops::types::{
    ImportErrorData, ImportTask, ImportTaskError, ImportTaskSummary,
    ImportTaskSummaryApplications, ImportTaskSummaryServers, ImportTaskSummaryWaves,
    S3BucketSource,
};

/// The most import tasks this store holds at a time — per account AND in total.
///
/// The emulator's own bound on a caller-driven growth site, not a claim about any AWS quota:
/// the same reasoning as [`APPLICATION_QUOTA`]. `StartImport` reads
/// [`ComAmazonawsMgnApplicationmigrationserviceState::import_store_is_full`] before it mints
/// anything and refuses past it with the modelled `ServiceQuotaExceededException`.
pub const IMPORT_QUOTA: usize = 1_000;

/// How long an import takes before the clock owes its settlement.
///
/// The emulator's own span for a transition it owes rather than a figure AWS documents: a
/// real import takes as long as the sheet it reads takes. It is never zero, so a caller that
/// reads the task straight after starting it still sees the import running.
pub const IMPORT_SETTLES_AFTER: Duration = Duration::from_secs(3);

/// The most bytes of the inventory object one import reads.
///
/// The emulator's own bound: the object is read into memory to be placed, so an import
/// cannot be pointed at an object that would grow this process without end. An object past
/// it is not read, and the task reports why.
pub const MAX_IMPORT_SHEET_BYTES: usize = 4 * 1024 * 1024;

/// The most rows one import places, bounding the records a single call can mint for the same
/// reason [`MAX_IMPORT_SHEET_BYTES`] bounds the bytes it reads.
pub const MAX_IMPORT_SHEET_ROWS: usize = 10_000;

/// The `importID` prefix the model's `^import-[0-9a-zA-Z]{17}$` pattern requires.
const IMPORT_ID_PREFIX: &str = "import-";

/// How many `[0-9a-zA-Z]` characters follow the prefix of an `ImportID` (model pattern
/// `^import-[0-9a-zA-Z]{17}$`, length 24..24).
const IMPORT_ID_BODY_LEN: usize = 17;

/// The `resourceType` an import refusal names: the modelled resource shape
/// `com.amazonaws.mgn#ImportResource` without the `Resource` suffix, as the API spells the
/// kind.
const IMPORT_RESOURCE_TYPE: &str = "Import";

/// The `ImportStatus` a task carries while its sheet is still being placed, taken from the
/// model's own generated value list.
pub const IMPORT_STATUS_STARTED: &str = import_status("STARTED");

/// The `ImportStatus` a task carries once the clock owes its settlement and every row was
/// placed, likewise.
pub const IMPORT_STATUS_SUCCEEDED: &str = import_status("SUCCEEDED");

/// The `ImportStatus` a task carries once it settled without having placed its sheet at all
/// — an object it could not read, or a file that is no inventory sheet.
pub const IMPORT_STATUS_FAILED: &str = import_status("FAILED");

/// The `ImportErrorType` of an error in what the sheet SAID: a row naming a resource the
/// account does not hold.
pub const IMPORT_ERROR_VALIDATION: &str = import_error_type("VALIDATION_ERROR");

/// The `ImportErrorType` of an error in RUNNING the import: the object could not be read, or
/// the store would not take what a row placed.
pub const IMPORT_ERROR_PROCESSING: &str = import_error_type("PROCESSING_ERROR");

/// The `progressPercentage` a task reports while it is still running, and the one it reports
/// once it has settled: an import that has settled has done all of its work, whether or not
/// every row could be placed.
const PROGRESS_RUNNING: f32 = 0.0;
const PROGRESS_SETTLED: f32 = 100.0;

/// The `ImportStatus` value the model spells `wanted`, resolved at compile time against
/// `ops::types::IMPORT_STATUS_VALUES` (generated from the Smithy model), exactly as
/// [`super::VALIDATION_FIELD_FAILED`] is: a name the model does not declare is a compile
/// error, not a wire value no client would recognise.
const fn import_status(wanted: &str) -> &str {
    let declared = crate::ops::types::IMPORT_STATUS_VALUES;
    let mut index = 0;
    while index < declared.len() {
        if same_ascii(declared[index], wanted) {
            return declared[index];
        }
        index += 1;
    }
    panic!("the model declares no such ImportStatus")
}

/// The `ImportErrorType` value the model spells `wanted`, resolved the same way
/// [`import_status`] resolves a status.
const fn import_error_type(wanted: &str) -> &str {
    let declared = crate::ops::types::IMPORT_ERROR_TYPE_VALUES;
    let mut index = 0;
    while index < declared.len() {
        if same_ascii(declared[index], wanted) {
            return declared[index];
        }
        index += 1;
    }
    panic!("the model declares no such ImportErrorType")
}

/// What an import PLACED, per entity: the records it created and the records it changed.
///
/// Counted as the rows are placed, so the summary a read reports is what the store holds
/// rather than a second tally of the sheet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportCounts {
    pub waves_created: i64,
    pub waves_modified: i64,
    pub applications_created: i64,
    pub applications_modified: i64,
    pub servers_created: i64,
    pub servers_modified: i64,
}

impl ImportCounts {
    /// These counts as the model's `ImportTaskSummary` structure.
    pub fn to_shape(self) -> ImportTaskSummary {
        ImportTaskSummary {
            waves: Some(ImportTaskSummaryWaves {
                created_count: self.waves_created,
                modified_count: self.waves_modified,
            }),
            applications: Some(ImportTaskSummaryApplications {
                created_count: self.applications_created,
                modified_count: self.applications_modified,
            }),
            servers: Some(ImportTaskSummaryServers {
                created_count: self.servers_created,
                modified_count: self.servers_modified,
            }),
        }
    }
}

/// One row an import could not place, as `ListImportErrors` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportFailure {
    /// Which of the model's `ImportErrorType` values this is.
    pub error_type: &'static str,
    /// The row of the file it is about, or 0 for a failure of the whole import (an object
    /// that could not be read at all), the model's own default for the member.
    pub row_number: i64,
    /// What went wrong, as the `rawError` member carries it.
    pub raw_error: String,
    /// The `sourceServerID` the row named, when it named one in the modelled form.
    pub source_server_id: Option<String>,
}

impl ImportFailure {
    /// A failure of the whole import — the object could not be read, or it is no inventory
    /// sheet — which is about no row of the file.
    pub fn of_the_import(error_type: &'static str, raw_error: String) -> Self {
        Self {
            error_type,
            row_number: 0,
            raw_error,
            source_server_id: None,
        }
    }

    /// A failure of ONE row, naming the row it is about.
    pub fn of_row(error_type: &'static str, row_number: i64, raw_error: String) -> Self {
        Self {
            error_type,
            row_number,
            raw_error,
            source_server_id: None,
        }
    }

    /// This failure as the model's `ImportTaskError` structure, where `at` is the instant the
    /// import it belongs to settled and `account_id` the account it ran for.
    pub fn to_shape(&self, at: SystemTime, account_id: &str) -> ImportTaskError {
        ImportTaskError {
            error_date_time: Some(iso8601(to_date_time(at))),
            error_type: Some(self.error_type.to_string()),
            error_data: Some(ImportErrorData {
                source_server_id: self.source_server_id.clone(),
                application_id: None,
                wave_id: None,
                ec2_launch_template_id: None,
                row_number: self.row_number,
                raw_error: Some(self.raw_error.clone()),
                account_id: Some(account_id.to_string()),
            }),
        }
    }
}

/// One stored import task: what `StartImport` was pointed at, what running its sheet placed,
/// and the rows it could not place.
///
/// The status is NOT stored: it follows from [`Self::settles_at`], so no read has to move it
/// on and two reads at the same instant answer the same task.
#[derive(Debug, Clone)]
pub struct ImportRecord {
    pub import_id: String,
    pub arn: String,
    /// The account the import ran for, so one account's imports are never another's to read.
    pub account_id: String,
    /// The object the import was pointed at, as the request named it — echoed back by every
    /// read of the task.
    pub s3_bucket_source: S3BucketSource,
    /// The request's `clientToken`, which an `@idempotencyToken` replay is recognised by, or
    /// absent when the start named none.
    pub client_token: Option<String>,
    /// Stored sorted, so the tags a read reports are in one stable order.
    pub tags: BTreeMap<String, String>,
    pub started_at: SystemTime,
    /// The instant this import is due to have settled: until then it is running, from then
    /// on it has succeeded or failed.
    pub settles_at: SystemTime,
    /// What placing the sheet created and changed.
    pub counts: ImportCounts,
    /// The rows the import could not place, in file order.
    pub failures: Vec<ImportFailure>,
    /// Set when the import placed NOTHING because its sheet could not be read at all: such
    /// an import settles `FAILED` rather than `SUCCEEDED`.
    pub unplaceable: bool,
}

impl ImportRecord {
    /// Whether this import is still running at `now`: the clock has not reached the instant
    /// its settlement is owed at.
    pub fn is_running(&self, now: SystemTime) -> bool {
        now < self.settles_at
    }

    /// This import's `status` at `now`: one of the model's `ImportStatus` values, read from
    /// the stored instants and from whether its sheet could be read at all.
    pub fn status(&self, now: SystemTime) -> &'static str {
        if self.is_running(now) {
            IMPORT_STATUS_STARTED
        } else if self.unplaceable {
            IMPORT_STATUS_FAILED
        } else {
            IMPORT_STATUS_SUCCEEDED
        }
    }

    /// The instant this import settled, or `None` while it is still running.
    pub fn ended_at(&self, now: SystemTime) -> Option<SystemTime> {
        if self.is_running(now) {
            None
        } else {
            Some(self.settles_at)
        }
    }

    /// Whether this import was started by the same request as the one that named
    /// `s3_bucket_source` and `tags`: what an `@idempotencyToken` replay must carry for the
    /// repeat to BE a replay of this import rather than a different request reusing its
    /// token.
    pub fn was_started_by(
        &self,
        s3_bucket_source: &S3BucketSource,
        tags: &BTreeMap<String, String>,
    ) -> bool {
        self.s3_bucket_source.s3_bucket == s3_bucket_source.s3_bucket
            && self.s3_bucket_source.s3_key == s3_bucket_source.s3_key
            && self.s3_bucket_source.s3_bucket_owner == s3_bucket_source.s3_bucket_owner
            && self.tags == *tags
    }

    /// This import as the model's `ImportTask` structure — the shape `StartImport` answers
    /// with and `ListImports` lists — as of `now`.
    pub fn to_shape(&self, now: SystemTime) -> ImportTask {
        ImportTask {
            import_id: Some(self.import_id.clone()),
            arn: Some(self.arn.clone()),
            s3_bucket_source: Some(self.s3_bucket_source.clone()),
            creation_date_time: Some(iso8601(to_date_time(self.started_at))),
            end_date_time: self.ended_at(now).map(|at| iso8601(to_date_time(at))),
            status: Some(self.status(now).to_string()),
            progress_percentage: Some(if self.is_running(now) {
                PROGRESS_RUNNING
            } else {
                PROGRESS_SETTLED
            }),
            summary: Some(self.counts.to_shape()),
            tags: map_shape(&self.tags),
        }
    }

    /// The rows this import could not place, as the model's `ImportTaskError` structures —
    /// the items `ListImportErrors` lists — as of `now`.
    ///
    /// Empty while the import is still running: an error is something the import HAS run
    /// into, and until it settles its rows are still being placed.
    pub fn error_shapes(&self, now: SystemTime) -> Vec<ImportTaskError> {
        match self.ended_at(now) {
            None => Vec::new(),
            Some(at) => self
                .failures
                .iter()
                .map(|failure| failure.to_shape(at, &self.account_id))
                .collect(),
        }
    }
}

/// What placing one entity of a row did.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Placement {
    /// The account held no such record, so the import created it.
    Created(String),
    /// The account held the record and the row changed it.
    Modified(String),
    /// The account held the record and the row changed nothing about it.
    Unchanged(String),
    /// The store is full, so the record the row names could not be created.
    StoreFull,
    /// The row names a record only something else can create, and the account holds none
    /// under that id.
    Unknown,
}

impl Placement {
    /// The id of the record this placed, or `None` when it placed nothing.
    fn placed_id(&self) -> Option<&str> {
        match self {
            Self::Created(id) | Self::Modified(id) | Self::Unchanged(id) => Some(id),
            Self::StoreFull | Self::Unknown => None,
        }
    }
}

impl ComAmazonawsMgnApplicationmigrationserviceState {
    /// Every import of `account_id`, in the order they were started.
    pub fn imports_of(&self, account_id: &str) -> Vec<&ImportRecord> {
        self.import_order
            .iter()
            .filter_map(|id| self.imports.get(id))
            .filter(|import| import.account_id == account_id)
            .collect()
    }

    /// The import `import_id` names within `account_id`, or `None` — an import of another
    /// account is not visible to this one.
    pub fn import_of(&self, account_id: &str, import_id: &str) -> Option<&ImportRecord> {
        self.imports
            .get(import_id)
            .filter(|import| import.account_id == account_id)
    }

    /// The import of `account_id` recorded under the idempotency token `client_token`, or
    /// `None`: `StartImport` carries an `@idempotencyToken`, so a repeat under a token an
    /// import was already started with is about that import rather than a second one.
    pub fn import_with_token(
        &self,
        account_id: &str,
        client_token: &str,
    ) -> Option<&ImportRecord> {
        self.imports_of(account_id)
            .into_iter()
            .find(|import| import.client_token.as_deref() == Some(client_token))
    }

    /// A fresh `importID` no stored import holds.
    pub fn mint_import_id(&self) -> String {
        loop {
            let candidate = mint_id(IMPORT_ID_PREFIX, IMPORT_ID_BODY_LEN);
            if !self.imports.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    /// Whether the import store is full: either the account already holds [`IMPORT_QUOTA`]
    /// imports, or the whole store does. Read before a start mints anything, so neither
    /// count can be grown past the bound.
    pub fn import_store_is_full(&self, account_id: &str) -> bool {
        self.imports.len() >= IMPORT_QUOTA || self.imports_of(account_id).len() >= IMPORT_QUOTA
    }

    /// Store a started import, remembering its place in the order imports were started.
    ///
    /// Answers whether it was stored, exactly as [`Self::insert_application`] does: a store
    /// already at [`IMPORT_QUOTA`] refuses rather than growing past the bound, and an insert
    /// under an id another account already holds is refused rather than replacing that
    /// account's record.
    pub fn insert_import(&mut self, import: ImportRecord) -> bool {
        let id = import.import_id.clone();
        let held = self.imports.get(&id);
        if held.is_some_and(|held| held.account_id != import.account_id) {
            return false;
        }
        let known = held.is_some();
        if !known && self.imports.len() >= IMPORT_QUOTA {
            return false;
        }
        if !known {
            self.import_order.push(id.clone());
        }
        self.imports.insert(id, import);
        true
    }

    /// Place every row of `rows` into `account_id`'s waves, applications and source servers,
    /// answering what was created and changed and which rows could not be placed.
    ///
    /// A row names its records by NAME, so a name the account already holds is changed in
    /// place and a name it does not hold mints a record. A row that places nothing — a blank
    /// line, or a line whose placing columns are all empty — is no error: there is nothing
    /// in it to place.
    pub fn apply_import_sheet(
        &mut self,
        account_id: &str,
        region: &str,
        rows: &[SheetRow],
        now: SystemTime,
    ) -> (ImportCounts, Vec<ImportFailure>) {
        let at = iso8601(to_date_time(now));
        let mut counts = ImportCounts::default();
        let mut failures: Vec<ImportFailure> = Vec::new();

        for row in rows {
            if row.places_nothing() {
                continue;
            }

            let mut wave_id: Option<String> = None;
            if let Some(name) = row.wave_name.as_deref() {
                let placed = self.place_wave(
                    account_id,
                    region,
                    name,
                    row.wave_description.as_deref(),
                    &at,
                );
                match &placed {
                    Placement::Created(_) => counts.waves_created += 1,
                    Placement::Modified(_) => counts.waves_modified += 1,
                    Placement::Unchanged(_) => {}
                    Placement::StoreFull => failures.push(ImportFailure::of_row(
                        IMPORT_ERROR_PROCESSING,
                        row.row_number,
                        wave_store_full_raw_error(),
                    )),
                    Placement::Unknown => {}
                }
                wave_id = placed.placed_id().map(str::to_string);
            }

            let mut application_id: Option<String> = None;
            if let Some(name) = row.application_name.as_deref() {
                let placed = self.place_application(
                    account_id,
                    region,
                    name,
                    row.application_description.as_deref(),
                    wave_id.as_deref(),
                    &at,
                );
                match &placed {
                    Placement::Created(_) => counts.applications_created += 1,
                    Placement::Modified(_) => counts.applications_modified += 1,
                    Placement::Unchanged(_) => {}
                    Placement::StoreFull => failures.push(ImportFailure::of_row(
                        IMPORT_ERROR_PROCESSING,
                        row.row_number,
                        application_store_full_raw_error(),
                    )),
                    Placement::Unknown => {}
                }
                application_id = placed.placed_id().map(str::to_string);
            }

            if let Some(source_server_id) = row.source_server_id.as_deref() {
                let placed = self.place_source_server(
                    account_id,
                    source_server_id,
                    application_id.as_deref(),
                    &at,
                );
                match placed {
                    // A source server is registered by the agent that discovered it, never
                    // by an import, so an import never creates one.
                    Placement::Created(_) | Placement::Modified(_) => {
                        counts.servers_modified += 1;
                    }
                    Placement::Unchanged(_) | Placement::StoreFull => {}
                    Placement::Unknown => {
                        let mut failure = ImportFailure::of_row(
                            IMPORT_ERROR_VALIDATION,
                            row.row_number,
                            unknown_source_server_raw_error(source_server_id),
                        );
                        // The member is modelled `^s-[0-9a-zA-Z]{17}$`, so only a value of
                        // that form travels in it; any other is named by the sentence alone.
                        if is_source_server_id(source_server_id) {
                            failure.source_server_id = Some(source_server_id.to_string());
                        }
                        failures.push(failure);
                    }
                }
            }
        }

        (counts, failures)
    }

    /// Place the wave a row names: change the one the account holds under that name, or mint
    /// one.
    fn place_wave(
        &mut self,
        account_id: &str,
        region: &str,
        name: &str,
        description: Option<&str>,
        at: &str,
    ) -> Placement {
        let held = self
            .waves_of(account_id)
            .into_iter()
            .find(|wave| wave.name == name)
            .map(|wave| wave.wave_id.clone());
        if let Some(wave_id) = held {
            let Some(wave) = self.waves.get_mut(&wave_id) else {
                return Placement::Unknown;
            };
            // A row that carries no description column says nothing about the description,
            // so it leaves the stored one alone.
            let changed = description.is_some_and(|description| {
                wave.description.as_deref() != Some(description)
            });
            if changed {
                wave.description = description.map(str::to_string);
                wave.last_modified_date_time = at.to_string();
                return Placement::Modified(wave_id);
            }
            return Placement::Unchanged(wave_id);
        }
        if self.wave_store_is_full(account_id) {
            return Placement::StoreFull;
        }
        let wave_id = self.mint_wave_id();
        let wave = Wave {
            arn: wave_arn(region, &wave_id),
            wave_id: wave_id.clone(),
            name: name.to_string(),
            description: description.map(str::to_string),
            is_archived: false,
            aggregated_status: AggregatedStatus {
                last_update_date_time: at.to_string(),
                // Nothing is migrating yet, and with no application in the wave there is no
                // health to report — exactly what `CreateWave` records.
                health_status: None,
                progress_status: Some(PROGRESS_NOT_STARTED.to_string()),
            },
            replication_started_date_time: None,
            creation_date_time: at.to_string(),
            last_modified_date_time: at.to_string(),
            tags: BTreeMap::new(),
            account_id: account_id.to_string(),
        };
        if !self.insert_wave(wave) {
            return Placement::StoreFull;
        }
        Placement::Created(wave_id)
    }

    /// Place the application a row names, in the wave that row placed: change the one the
    /// account holds under that name, or mint one.
    fn place_application(
        &mut self,
        account_id: &str,
        region: &str,
        name: &str,
        description: Option<&str>,
        wave_id: Option<&str>,
        at: &str,
    ) -> Placement {
        let held = self
            .applications_of(account_id)
            .into_iter()
            .find(|application| application.name == name)
            .map(|application| application.application_id.clone());
        if let Some(application_id) = held {
            let Some(application) = self.applications.get_mut(&application_id) else {
                return Placement::Unknown;
            };
            let described = description.is_some_and(|description| {
                application.description.as_deref() != Some(description)
            });
            // A row that names no wave says nothing about where the application sits, so it
            // leaves it where it is.
            let moved = wave_id
                .is_some_and(|wave_id| application.wave_id.as_deref() != Some(wave_id));
            if described {
                application.description = description.map(str::to_string);
            }
            if moved {
                application.wave_id = wave_id.map(str::to_string);
            }
            if described || moved {
                application.last_modified_date_time = at.to_string();
                return Placement::Modified(application_id);
            }
            return Placement::Unchanged(application_id);
        }
        if self.application_store_is_full(account_id) {
            return Placement::StoreFull;
        }
        let application_id = self.mint_application_id();
        let application = Application {
            arn: application_arn(region, &application_id),
            application_id: application_id.clone(),
            name: name.to_string(),
            description: description.map(str::to_string),
            is_archived: false,
            aggregated_status: AggregatedStatus {
                last_update_date_time: at.to_string(),
                health_status: None,
                progress_status: Some(PROGRESS_NOT_STARTED.to_string()),
            },
            creation_date_time: at.to_string(),
            last_modified_date_time: at.to_string(),
            tags: BTreeMap::new(),
            wave_id: wave_id.map(str::to_string),
            account_id: account_id.to_string(),
            source_server_ids: BTreeSet::new(),
        };
        if !self.insert_application(application) {
            return Placement::StoreFull;
        }
        Placement::Created(application_id)
    }

    /// Place the source server a row names into the application that row placed.
    ///
    /// A source server exists only once something REGISTERED it — an agent installation, a
    /// vCenter discovery — so an import never creates one: a row naming an id the account
    /// holds no source server under is [`Placement::Unknown`], which the import reports as
    /// an error of that row.
    fn place_source_server(
        &mut self,
        account_id: &str,
        source_server_id: &str,
        application_id: Option<&str>,
        at: &str,
    ) -> Placement {
        if self
            .source_server_of(account_id, source_server_id)
            .is_none()
        {
            return Placement::Unknown;
        }
        let Some(application_id) = application_id else {
            // The row names no application, so there is nothing to place the server into.
            return Placement::Unchanged(source_server_id.to_string());
        };
        let previous = self
            .source_server_of(account_id, source_server_id)
            .and_then(|server| server.application_id.clone());
        if previous.as_deref() == Some(application_id) {
            return Placement::Unchanged(source_server_id.to_string());
        }
        if let Some(server) = self.source_server_of_mut(account_id, source_server_id) {
            server.application_id = Some(application_id.to_string());
        }
        // The assignment is recorded on BOTH records, so the application's own membership
        // and the server's `applicationID` cannot disagree.
        if let Some(previous) = previous {
            if let Some(application) = self.application_of_mut(account_id, &previous) {
                application.source_server_ids.remove(source_server_id);
                application.last_modified_date_time = at.to_string();
            }
        }
        if let Some(application) = self.application_of_mut(account_id, application_id) {
            application
                .source_server_ids
                .insert(source_server_id.to_string());
            application.last_modified_date_time = at.to_string();
        }
        Placement::Modified(source_server_id.to_string())
    }
}

/// The ARN of an import task: `arn:aws:mgn:<region>:<account>:import/<importID>`.
pub fn import_arn(region: &str, import_id: &str) -> String {
    ::engine::emulator_arn(ARN_NAMESPACE, region, &format!("import/{import_id}"))
}

/// Whether `value` has the form the model's `SourceServerID` declares
/// (`^s-[0-9a-zA-Z]{17}$`, length 19..19), so it can travel in a member constrained to it.
fn is_source_server_id(value: &str) -> bool {
    value.len() == 19
        && value.starts_with("s-")
        && value[2..].chars().all(|c| c.is_ascii_alphanumeric())
}

/// The `rawError` of a row whose source server the account holds no record of.
fn unknown_source_server_raw_error(source_server_id: &str) -> String {
    format!("No source server is registered under {source_server_id}.")
}

/// The `rawError` of a row whose wave could not be created because the store is full.
fn wave_store_full_raw_error() -> String {
    format!("The account already holds the maximum of {WAVE_QUOTA} waves.")
}

/// The `rawError` of a row whose application could not be created, likewise.
fn application_store_full_raw_error() -> String {
    format!("The account already holds the maximum of {APPLICATION_QUOTA} applications.")
}

/// The `rawError` a failure of the WHOLE import carries when its sheet could not be read.
pub fn sheet_fault_raw_error(fault: &SheetFault) -> String {
    fault.raw_error()
}

/// The `rawError` of an import whose object the object store answered it holds nothing at.
pub fn absent_object_raw_error(source: &S3BucketSource) -> String {
    format!(
        "The object {}/{} does not exist.",
        source.s3_bucket, source.s3_key
    )
}

/// The `rawError` of an import whose object the object store answered may not be read.
pub fn denied_object_raw_error(source: &S3BucketSource) -> String {
    format!(
        "The object {}/{} may not be read.",
        source.s3_bucket, source.s3_key
    )
}

/// The `rawError` of an import whose object could not be read through the object store at
/// all: it is larger than one import reads, or nothing answered the read.
pub fn unreadable_object_raw_error(source: &S3BucketSource) -> String {
    format!(
        "The object {}/{} could not be read.",
        source.s3_bucket, source.s3_key
    )
}

/// The modelled refusal for a repeat of an idempotent request under a token an import was
/// already started with, where the repeat carries DIFFERENT arguments.
///
/// The sentence is AWS's fixed text for that condition — the whole message, with no variable
/// part: the refusal is about the request's arguments disagreeing with the ones the token was
/// first used with, and neither set is quoted into it.
pub fn idempotent_arguments_inconsistent() -> ConflictException {
    ConflictException {
        message: Some(IDEMPOTENT_ARGUMENTS_INCONSISTENT_MESSAGE.to_string()),
        code: None,
        resource_id: None,
        resource_type: Some(IMPORT_RESOURCE_TYPE.to_string()),
        errors: None,
    }
}

/// The sentence [`idempotent_arguments_inconsistent`] carries.
const IDEMPOTENT_ARGUMENTS_INCONSISTENT_MESSAGE: &str =
    "Arguments on this idempotent request are inconsistent with arguments used in previous \
     request(s).";

/// The refusal for an `importID` the account holds no import under: the resource the request
/// addressed does not exist, which is the `ResourceNotFoundException` (HTTP 404) this service
/// words a missing resource an operation named by its TYPED ID with.
///
/// Worded through [`resource_not_found`], the one place this service composes that sentence,
/// so the id the request asked for is reported in `resourceId` and the kind in
/// `resourceType` ([`IMPORT_RESOURCE_TYPE`]) exactly as it is for every other kind.
pub fn import_not_found(import_id: &str) -> ResourceNotFoundException {
    resource_not_found(IMPORT_RESOURCE_TYPE, import_id)
}

/// The modelled refusal for an account already holding [`IMPORT_QUOTA`] imports, so no
/// further one can be recorded.
pub fn import_quota_exceeded(account_id: &str) -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: Some(format!(
            "Account {account_id} already holds the maximum of {IMPORT_QUOTA} imports."
        )),
        code: None,
        resource_id: None,
        resource_type: Some(IMPORT_RESOURCE_TYPE.to_string()),
        service_code: Some(ARN_NAMESPACE.to_string()),
        quota_code: None,
        quota_value: i32::try_from(IMPORT_QUOTA).ok(),
    }
}

/// The modelled server fault for an import the store would not take, though the bound was
/// read and the id minted unheld under the same lock.
pub fn import_not_stored() -> InternalServerException {
    InternalServerException {
        message: "the import task could not be stored".to_string(),
        retry_after_seconds: 0,
    }
}

/// The modelled refusal this service words a request it will not act on with: one fixed
/// sentence, carrying no part of the request.
///
/// `reason` is [`VALIDATION_OTHER`]: the refusal is about neither an unknown operation nor a
/// body that could not be parsed, and the member it is about is not reported — AWS words
/// this refusal with the sentence alone.
pub fn validation_failed() -> ValidationException {
    ValidationException {
        message: Some(VALIDATION_FAILED_MESSAGE.to_string()),
        code: None,
        reason: Some(VALIDATION_OTHER.to_string()),
        field_list: None,
    }
}

/// The sentence [`validation_failed`] carries, as Application Migration Service words a
/// refusal of a request it will not act on.
pub const VALIDATION_FAILED_MESSAGE: &str = "Validation failed";

#[cfg(test)]
mod tests {
    use super::*;

    /// A store with `account` initialized, for the placements below.
    fn store(account: &str) -> ComAmazonawsMgnApplicationmigrationserviceState {
        let mut store = ComAmazonawsMgnApplicationmigrationserviceState::default();
        assert!(
            store.initialize_account(account),
            "the test account must be recordable as initialized"
        );
        store
    }

    /// One row naming a wave and an application.
    fn row(
        row_number: i64,
        wave: Option<&str>,
        application: Option<&str>,
        description: Option<&str>,
    ) -> SheetRow {
        SheetRow {
            row_number,
            wave_name: wave.map(str::to_string),
            wave_description: None,
            application_name: application.map(str::to_string),
            application_description: description.map(str::to_string),
            source_server_id: None,
        }
    }

    /// RULE: a row's records are placed BY NAME — a name the account does not hold mints the
    /// record and counts as created, a name it holds changes that record in place and counts
    /// as modified only where the row changed something — and the application the row names
    /// sits in the wave the same row names.
    #[test]
    fn a_row_places_its_records_by_name() {
        let account = "000000000000";
        let region = "us-west-2";
        let now = SystemTime::now();
        let mut store = store(account);

        let (counts, failures) = store.apply_import_sheet(
            account,
            region,
            &[row(2, Some("wave-one"), Some("billing"), Some("first"))],
            now,
        );
        assert_eq!(
            (counts.waves_created, counts.waves_modified),
            (1, 0),
            "case \"a fresh sheet\": the wave is created, got {counts:?}"
        );
        assert_eq!(
            (counts.applications_created, counts.applications_modified),
            (1, 0),
            "case \"a fresh sheet\": the application is created, got {counts:?}"
        );
        assert!(
            failures.is_empty(),
            "case \"a fresh sheet\": nothing fails, got {failures:?}"
        );
        let placed = store
            .applications_of(account)
            .into_iter()
            .find(|application| application.name == "billing")
            .cloned()
            .expect("the application the row named is placed");
        let wave_id = store
            .waves_of(account)
            .into_iter()
            .find(|wave| wave.name == "wave-one")
            .map(|wave| wave.wave_id.clone())
            .expect("the wave the row named is placed");
        assert_eq!(
            placed.wave_id.as_deref(),
            Some(wave_id.as_str()),
            "case \"a fresh sheet\": the application sits in the row's wave, got {:?}",
            placed.wave_id
        );

        // The same sheet again changes nothing, so it creates nothing and modifies nothing.
        let (counts, failures) = store.apply_import_sheet(
            account,
            region,
            &[row(2, Some("wave-one"), Some("billing"), Some("first"))],
            now,
        );
        assert_eq!(
            counts,
            ImportCounts::default(),
            "case \"the same sheet again\": nothing is created or modified, got {counts:?}"
        );
        assert!(
            failures.is_empty(),
            "case \"the same sheet again\": nothing fails, got {failures:?}"
        );

        // A new description for the same application modifies that record in place.
        let (counts, _) = store.apply_import_sheet(
            account,
            region,
            &[row(2, Some("wave-one"), Some("billing"), Some("second"))],
            now,
        );
        assert_eq!(
            (counts.applications_created, counts.applications_modified),
            (0, 1),
            "case \"a changed description\": the application is modified, got {counts:?}"
        );
        let after = store
            .applications_of(account)
            .into_iter()
            .find(|application| application.name == "billing")
            .cloned()
            .expect("the application is still placed");
        assert_eq!(
            (after.application_id.as_str(), after.description.as_deref()),
            (placed.application_id.as_str(), Some("second")),
            "case \"a changed description\": the SAME application carries it, got {after:?}"
        );
    }

    /// RULE: a row naming a source server the account holds no record of is an error of that
    /// row — an import never registers a source server — and the rest of the sheet is still
    /// placed.
    #[test]
    fn a_row_naming_an_unregistered_source_server_fails_that_row() {
        let account = "000000000000";
        let now = SystemTime::now();
        let mut store = store(account);
        let rows = vec![
            SheetRow {
                row_number: 2,
                application_name: Some("billing".to_string()),
                source_server_id: Some("s-0123456789abcdefg".to_string()),
                ..SheetRow::default()
            },
            row(3, Some("wave-two"), None, None),
        ];
        let (counts, failures) = store.apply_import_sheet(account, "us-east-1", &rows, now);
        assert_eq!(
            counts.waves_created, 1,
            "the row after the failing one is still placed, got {counts:?}"
        );
        assert_eq!(
            failures.len(),
            1,
            "exactly the unregistered server's row fails, got {failures:?}"
        );
        let failure = &failures[0];
        assert_eq!(
            (failure.error_type, failure.row_number),
            (IMPORT_ERROR_VALIDATION, 2),
            "the failure names its row and kind, got {failure:?}"
        );
        assert_eq!(
            failure.source_server_id.as_deref(),
            Some("s-0123456789abcdefg"),
            "the failure names the source server the row named, got {failure:?}"
        );
    }
}
