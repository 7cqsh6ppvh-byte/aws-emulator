// SPDX-License-Identifier: CC0-1.0

//! The IMPORT-JOB family of this service's state: the record one job is persisted as, the
//! projections every operation that reports one answers out of, the import FILE a job
//! reads, and the locators the download plane serves that file and the report of what
//! could not be imported under.
//!
//! An import job is started against an uploaded asset — "Before calling this API, use
//! StartContentUpload to upload an asset that contains the resource data … you need to
//! upload a csv file including the quick responses"
//! (`smithy_query(query="doc",shape="StartImportJob")`) — so the job is what turns that
//! file into the resources the knowledge base holds. The file ITSELF is kept on the
//! record, because every read of the job reports "the download link to the resource file
//! that is uploaded to the import job"
//! (`smithy_query(query="shape",shape="ImportJobData")`, member `url`): a URL is a promise
//! it can be FOLLOWED, so the bytes the job imported from are what the download plane in
//! `crate::service` answers with, whatever later becomes of the upload slot they came
//! from.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, SystemTime};

use super::*;
use crate::ops::types::{ExternalSourceConfiguration, ImportJobData};

/// The only `ImportJobType` the model declares
/// (`smithy_query(query="shape",shape="ImportJobType")`), and the one the member's own
/// documentation ties to this file format: "For importing quick response resource, set the
/// value to QUICK_RESPONSES".
pub const IMPORT_JOB_TYPE_QUICK_RESPONSES: &str = "QUICK_RESPONSES";

/// The `ImportJobStatus` a start answers with: the operation starts "an asynchronous job to
/// import Amazon Q in Connect resources from an uploaded source file"
/// (`smithy_query(query="doc",shape="StartImportJob")`), so the job is reported as having
/// started by the very call that started it
/// (`smithy_query(query="shape",shape="ImportJobStatus")` declares `START_IN_PROGRESS`,
/// `FAILED`, `COMPLETE`, `DELETE_IN_PROGRESS`, `DELETE_FAILED` and `DELETED`).
pub const IMPORT_JOB_STATUS_START_IN_PROGRESS: &str = "START_IN_PROGRESS";

/// The terminal `ImportJobStatus` of a job whose work is done, and the one every read
/// reports once [`IMPORT_JOB_COMPLETION_DELAY`] has passed.
pub const IMPORT_JOB_STATUS_COMPLETE: &str = "COMPLETE";

/// How long after the start an import job is due to be finished.
///
/// CHOSEN, not documented: the start answers `START_IN_PROGRESS`, so the move to
/// `COMPLETE` is a transition the CLOCK owes, and this is the span this emulator owes it
/// over. It is never zero — a caller that reads the job straight after starting it sees the
/// transient status the service reported — and nothing sleeps for it: the instant it falls
/// due is stored and every read computes the status from the clock
/// ([`ImportJob::status`]).
pub const IMPORT_JOB_COMPLETION_DELAY: Duration = Duration::from_secs(3);

/// The columns a quick-response import file MUST carry, in the order this endpoint states
/// them when it refuses a file that is missing one.
///
/// The set is the one the service itself states in that refusal — the recorded wire answer
/// of this endpoint for an import file without them names exactly these four — and it is
/// what [`message_missing_import_headers`] lists. A column outside this set is optional:
/// [`IMPORT_HEADER_DESCRIPTION`] is read when the file carries it, and any other column is
/// carried by no member of a quick response, so it is ignored rather than refused.
pub const QUICK_RESPONSE_IMPORT_REQUIRED_HEADERS: [&str; 4] =
    ["Name", "Routing Profile(s)", "Channel", "Content"];

/// The import file's column for the quick response's `name`
/// (`smithy_query(query="shape",shape="QuickResponseData")`, member `name`).
pub const IMPORT_HEADER_NAME: &str = QUICK_RESPONSE_IMPORT_REQUIRED_HEADERS[0];

/// The import file's column for the Amazon Connect routing profiles the imported quick
/// response is grouped by, which is the `groupingConfiguration` the resource carries: the
/// one criteria the model documents is `RoutingProfileArn`, "grouping the users by their
/// Amazon Connect routing profile ARN"
/// (`smithy_query(query="shape",shape="GroupingConfiguration")`).
pub const IMPORT_HEADER_ROUTING_PROFILES: &str = QUICK_RESPONSE_IMPORT_REQUIRED_HEADERS[1];

/// The import file's column for the contact channels the imported quick response applies
/// to, which is its `channels` (`smithy_query(query="shape",shape="QuickResponseData")`).
pub const IMPORT_HEADER_CHANNEL: &str = QUICK_RESPONSE_IMPORT_REQUIRED_HEADERS[2];

/// The import file's column for the quick response's content.
pub const IMPORT_HEADER_CONTENT: &str = QUICK_RESPONSE_IMPORT_REQUIRED_HEADERS[3];

/// The import file's OPTIONAL column for the quick response's `description`: a file that
/// carries it imports the description, and one that does not imports a quick response
/// without one, exactly as a create that names none does.
pub const IMPORT_HEADER_DESCRIPTION: &str = "Description";

/// The `GroupingConfiguration.criteria` an imported quick response is grouped by: the one
/// criteria value the member's own documentation lists
/// (`smithy_query(query="shape",shape="GroupingConfiguration")`), whose values are "a list
/// of ARNs of Connect Customer routing profiles" — which is what the import file's
/// [`IMPORT_HEADER_ROUTING_PROFILES`] column names.
pub const GROUPING_CRITERIA_ROUTING_PROFILE: &str = "RoutingProfileArn";

/// The separator a single import cell lists SEVERAL values with — the routing profiles a
/// quick response is grouped by, or the channels it applies to.
///
/// CHOSEN: the file is comma-separated, and a cell that lists more than one value is a
/// quoted cell whose text the parser hands back whole, so the values inside it are read the
/// same way the file's own columns are. A cell listing one value is unaffected.
const IMPORT_CELL_SEPARATOR: char = ',';

/// The fixed text an import file that does not carry every required column is refused with
/// (HTTP 400 `ValidationException`), as the recorded wire answer of this endpoint words it.
///
/// Both bracketed lists are read rather than chosen: the first is the whole required set
/// ([`QUICK_RESPONSE_IMPORT_REQUIRED_HEADERS`]), which the sentence states even when only
/// some of them are missing, and the second is the columns the FILE carries, in the order
/// the file names them. A file carrying no header row at all states an empty second list,
/// which is what it received.
pub fn message_missing_import_headers(received: &[String]) -> String {
    format!(
        "One or more required headers [{}] are missing from received headers [{}]",
        QUICK_RESPONSE_IMPORT_REQUIRED_HEADERS.join(", "),
        received.join(", ")
    )
}

/// The fixed text a request that names an import job this knowledge base does not hold is
/// refused with (HTTP 404 `ResourceNotFoundException`): the sentence the recorded answer of
/// this endpoint carries for that class, as that answer words it.
///
/// Read rather than derived: each not-found class of this endpoint carries its OWN recorded
/// sentence ([`MESSAGE_KNOWLEDGE_BASE_NOT_FOUND`], [`MESSAGE_CONTENT_NOT_FOUND`]), so this
/// one is taken from the recorded answer for the import job rather than built from another
/// class's sentence by dropping the model's shape name into it — the resource is named in
/// prose ("Import job"), and the recorded sentence ends without a full stop.
///
/// Entirely FIXED text: it carries neither the requested `importJobId` nor the knowledge
/// base's label, which travel in `ResourceNotFoundException`'s own `resourceName` member.
pub const MESSAGE_IMPORT_JOB_NOT_FOUND: &str = "Import job does not exist";

/// The most import jobs one knowledge base holds at a time; a start past it is refused with
/// the modelled `ServiceQuotaExceededException` (HTTP 402), which `StartImportJob`
/// declares.
///
/// CHOSEN: AWS quotas import jobs per knowledge base but does not publish the figure. The
/// bound is also what keeps this store finite — a job is released only by
/// `DeleteImportJob` or by a delete of the knowledge base that holds it.
pub const MAX_IMPORT_JOBS_PER_KNOWLEDGE_BASE: usize = 100;

/// The most import-file bytes this store holds across EVERY import job, so the
/// jobs x bytes-per-file PRODUCT is finite and not just each factor: a job keeps the file
/// it imported from in this process's heap until the job goes. The counterpart of
/// [`MAX_STORED_CONTENT_BYTES`] on the import side, and refused the same way the per-job
/// bound is.
pub const MAX_STORED_IMPORT_FILE_BYTES: usize = 64 * 1024 * 1024;

/// The sentence a start past either import ceiling is refused with. It states what the
/// caller can DO about it and names no figure of the store, which is this emulator's own
/// rather than an AWS-published quota.
pub fn message_import_job_quota() -> String {
    "This knowledge base holds as many import jobs as its store keeps. Delete an import \
     job before starting another."
        .to_string()
}

/// The most records this endpoint reads from one import file.
///
/// CHOSEN: AWS bounds the import file but does not publish the figure. The bound is what
/// keeps the work ONE file can ask for finite — every record is read into this process's
/// heap, measured against the knowledge base's quick responses, and reported in the job's
/// failed-record report if it cannot be imported — so it bounds that report's size as well
/// as the import's. It is far above the quick responses one knowledge base can hold
/// ([`MAX_QUICK_RESPONSES_PER_KNOWLEDGE_BASE`]), so no file inside it is refused for the
/// records it carries.
pub const MAX_IMPORT_FILE_RECORDS: usize = 1_000;

/// The sentence an import file carrying more records than this endpoint reads is refused
/// with (HTTP 400 `ValidationException`): the file is the request's own input, and the
/// sentence states the limit so the caller is told what to split the file against. It names
/// no count of the file, which is not read past the bound.
pub fn message_too_many_import_records() -> String {
    format!(
        "The import file carries more than the {MAX_IMPORT_FILE_RECORDS} records this \
         endpoint imports from one file. Split the file and start one import job per part."
    )
}

/// One import job as this emulator persists it: the members every read reports, the file
/// the job imported from, and the report of the records it could not import.
#[derive(Debug, Clone)]
pub struct ImportJob {
    /// `importJobId`, of the modelled `Uuid` form — minted here, so it names exactly one
    /// job in the download URL's path.
    pub import_job_id: String,
    /// The RESOLVED `knowledgeBaseId` of the parent, never the label form the request
    /// used, so a job resolves the same way under either label form.
    pub knowledge_base_id: String,
    pub knowledge_base_arn: String,
    /// The `uploadId` the start named: the receipt `StartContentUpload` issued for the
    /// asset this job imported from.
    pub upload_id: String,
    /// `ImportJobType` on the wire.
    pub import_job_type: String,
    /// The URL the import file is downloaded from, kept so the record and the locator
    /// cannot drift.
    pub url: String,
    /// When that URL stops being usable — a download at or after it is refused, exactly as
    /// the `urlExpiry` every read reports says.
    pub url_expiry: SystemTime,
    /// The import file itself, as the upload plane received it.
    pub file: Vec<u8>,
    /// The media type the file was uploaded under, which the download plane serves it as.
    pub content_type: String,
    /// The report of the file's records this job could not import, and the URL it is
    /// downloaded from; `None` when every record was imported, which is what reporting no
    /// `failedRecordReport` means.
    pub failed_record_report: Option<FailedRecordReport>,
    pub metadata: HashMap<String, String>,
    pub external_source_configuration: Option<ExternalSourceConfiguration>,
    pub created_at: SystemTime,
    /// When the job's work falls due ([`IMPORT_JOB_COMPLETION_DELAY`] after the start).
    /// Stored rather than slept for: [`Self::status`] reads the status off the clock.
    pub complete_at: SystemTime,
}

/// The report of what an import job could not import, and where it is downloaded from.
#[derive(Debug, Clone)]
pub struct FailedRecordReport {
    /// The report file, as [`failed_record_report_file`] writes it.
    pub file: Vec<u8>,
    pub url: String,
}

impl ImportJob {
    /// This job's `ImportJobStatus` at `now`: the status the start reported until the work
    /// it began falls due, and the terminal one from that instant on.
    ///
    /// Computed from the stored instant rather than written by a later call, so a read
    /// changes nothing for the next caller and two reads in the same instant agree.
    pub fn status(&self, now: SystemTime) -> &'static str {
        if now >= self.complete_at {
            IMPORT_JOB_STATUS_COMPLETE
        } else {
            IMPORT_JOB_STATUS_START_IN_PROGRESS
        }
    }

    /// When this record last changed: the instant it was written, until the clock moved its
    /// status, and that instant from then on. `lastModifiedTime` is therefore never earlier
    /// than `createdTime` and never later than `now`.
    fn last_modified_at(&self, now: SystemTime) -> SystemTime {
        if now >= self.complete_at {
            self.complete_at
        } else {
            self.created_at
        }
    }

    /// Whether this job's download URL is no longer usable at `now`.
    pub fn has_expired_url(&self, now: SystemTime) -> bool {
        now >= self.url_expiry
    }

    /// This job as the modelled `ImportJobData` the start and every read answer with.
    pub fn to_import_job_data(&self, now: SystemTime) -> ImportJobData {
        ImportJobData {
            import_job_id: self.import_job_id.clone(),
            knowledge_base_id: self.knowledge_base_id.clone(),
            knowledge_base_arn: self.knowledge_base_arn.clone(),
            upload_id: self.upload_id.clone(),
            import_job_type: self.import_job_type.clone(),
            status: self.status(now).to_string(),
            url: self.url.clone(),
            failed_record_report: self
                .failed_record_report
                .as_ref()
                .map(|report| report.url.clone()),
            url_expiry: reported_instant(self.url_expiry),
            created_time: reported_instant(self.created_at),
            last_modified_time: reported_instant(self.last_modified_at(now)),
            metadata: tags_out(&self.metadata),
            external_source_configuration: self.external_source_configuration.clone(),
        }
    }

}

/// Which file of an import job a published URL names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportJobAsset {
    /// The file the job imported from, which `ImportJobData.url` locates.
    File,
    /// The report of the records it could not import, which
    /// `ImportJobData.failedRecordReport` locates.
    FailedRecordReport,
}

impl ImportJobAsset {
    /// The path segment this file is served under.
    const fn segment(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::FailedRecordReport => "failedRecords",
        }
    }
}

/// What a request to a published import-job URL names: the knowledge-base label, the import
/// job id and which of the job's files it addresses, as [`import_job_asset_path`] words
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportJobAssetTarget {
    pub knowledge_base_label: String,
    pub import_job_id: String,
    pub asset: ImportJobAsset,
}

/// The path the download plane serves one of an import job's files under.
///
/// It sits one segment DEEPER than the modelled route that addresses the job itself
/// (`GET /knowledgeBases/{knowledgeBaseId}/importJobs/{importJobId}`), so it names no
/// modelled operation: the service's own data plane serves it, behind the emulator's
/// signature verification, the way [`content_asset_path`] and
/// [`message_template_attachment_path`] are served. The URL a caller is handed for it is
/// signed by [`sign_data_plane_url`].
pub fn import_job_asset_path(
    knowledge_base_id: &str,
    import_job_id: &str,
    asset: ImportJobAsset,
) -> String {
    format!(
        "/knowledgeBases/{knowledge_base_id}/importJobs/{import_job_id}/{}",
        asset.segment()
    )
}

/// The import-job file a request path names, or `None` when the path is not one this
/// service publishes.
pub fn parse_import_job_asset_path(path: &str) -> Option<ImportJobAssetTarget> {
    let rest = path.strip_prefix("/knowledgeBases/")?;
    let mut segments = rest.split('/');
    let (
        Some(knowledge_base_label),
        Some("importJobs"),
        Some(import_job_id),
        Some(asset),
        None,
    ) = (
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
    )
    else {
        return None;
    };
    if knowledge_base_label.is_empty() || import_job_id.is_empty() {
        return None;
    }
    let asset = [ImportJobAsset::File, ImportJobAsset::FailedRecordReport]
        .into_iter()
        .find(|candidate| candidate.segment() == asset)?;
    Some(ImportJobAssetTarget {
        knowledge_base_label: knowledge_base_label.to_string(),
        import_job_id: import_job_id.to_string(),
        asset,
    })
}

/// An import file as this service reads it: the columns its header row names, in the order
/// it names them, and the records under them — at most [`MAX_IMPORT_FILE_RECORDS`] of them,
/// plus one, which is what tells a caller its file carries more than this endpoint reads
/// without reading the rest of it into this process's heap.
///
/// Read by [`read_import_file`], which is the one place this service parses one, so the
/// columns a refusal states and the records an import reads cannot disagree.
#[derive(Debug, Clone, Default)]
pub struct ImportFile {
    pub headers: Vec<String>,
    pub records: Vec<Vec<String>>,
}

/// Read `bytes` as the comma-separated import file `StartImportJob` is pointed at.
///
/// The parsing is the `csv` crate's, so a quoted cell — one carrying a comma, a quote or a
/// line break — is read as the single value it is rather than split. Rows are accepted with
/// whatever number of cells they carry (a short row names no value for the columns past its
/// end), every cell is trimmed of surrounding whitespace, a leading byte-order mark is
/// dropped, and a row whose every cell is empty carries no record at all. The cells are
/// read as BYTES and rendered as text, so no row is dropped for the bytes it carries: a
/// cell that is not valid UTF-8 keeps the replacement character in its place and is judged
/// like any other value.
///
/// At most one record past [`MAX_IMPORT_FILE_RECORDS`] is read, so what one file can make
/// this process allocate is bounded by that count as well as by the file's own size.
pub fn read_import_file(bytes: &[u8]) -> ImportFile {
    let bytes = bytes
        .strip_prefix("\u{feff}".as_bytes())
        .unwrap_or(bytes);
    let mut reader = ::csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(bytes);
    let mut rows = reader.byte_records().filter_map(Result::ok).map(|record| {
        record
            .iter()
            .map(|cell| String::from_utf8_lossy(cell).trim().to_string())
            .collect::<Vec<String>>()
    });
    let headers = rows.next().unwrap_or_default();
    let records = rows
        .filter(|row| row.iter().any(|cell| !cell.is_empty()))
        // One past the bound: enough to tell a file over it from one at it.
        .take(MAX_IMPORT_FILE_RECORDS + 1)
        .collect();
    ImportFile { headers, records }
}

impl ImportFile {
    /// The required columns this file does NOT carry, in the order
    /// [`QUICK_RESPONSE_IMPORT_REQUIRED_HEADERS`] states them. Empty means the file carries
    /// every one of them, whatever order it names them in and whatever other columns it
    /// adds.
    pub fn missing_required_headers(&self) -> Vec<&'static str> {
        QUICK_RESPONSE_IMPORT_REQUIRED_HEADERS
            .into_iter()
            .filter(|required| !self.headers.iter().any(|header| header == required))
            .collect()
    }

    /// The cell one record holds under the column `header`, or `None` when this file names
    /// no such column or the record is too short to reach it.
    fn cell<'a>(&self, record: &'a [String], header: &str) -> Option<&'a str> {
        let column = self.headers.iter().position(|name| name == header)?;
        record.get(column).map(String::as_str)
    }

    /// The values one record lists under the column `header`: the cell split on
    /// [`IMPORT_CELL_SEPARATOR`], each trimmed, empties dropped and each value kept once —
    /// the modelled lists they become (`Channels`, `GroupingValues`) declare
    /// `@uniqueItems`.
    fn cell_values(&self, record: &[String], header: &str) -> Vec<String> {
        let mut seen = HashSet::new();
        self.cell(record, header)
            .unwrap_or_default()
            .split(IMPORT_CELL_SEPARATOR)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .filter(|value| seen.insert(value.to_string()))
            .map(str::to_string)
            .collect()
    }

    /// This file's records as the quick responses they name, in file order.
    ///
    /// Each row carries the line it came from, so a record that cannot be imported is
    /// reported against the line of the file a reader can find it on.
    pub fn quick_response_rows(&self) -> Vec<QuickResponseImportRow> {
        self.records
            .iter()
            .enumerate()
            .map(|(index, record)| QuickResponseImportRow {
                // The header row is the file's first line, so the first record is its
                // second.
                line: index + 2,
                name: self.cell(record, IMPORT_HEADER_NAME).unwrap_or_default().to_string(),
                content: self
                    .cell(record, IMPORT_HEADER_CONTENT)
                    .unwrap_or_default()
                    .to_string(),
                channels: self.cell_values(record, IMPORT_HEADER_CHANNEL),
                routing_profiles: self.cell_values(record, IMPORT_HEADER_ROUTING_PROFILES),
                description: self
                    .cell(record, IMPORT_HEADER_DESCRIPTION)
                    .map(str::to_string)
                    .filter(|description| !description.is_empty()),
            })
            .collect()
    }
}

/// One record of an import file, as the quick response it names.
#[derive(Debug, Clone)]
pub struct QuickResponseImportRow {
    /// The line of the file this record was read from, counting the header row as line 1.
    pub line: usize,
    pub name: String,
    pub content: String,
    pub channels: Vec<String>,
    pub routing_profiles: Vec<String>,
    pub description: Option<String>,
}

/// One record an import could not turn into a quick response, and why.
#[derive(Debug, Clone)]
pub struct FailedImportRecord {
    pub line: usize,
    pub name: String,
    pub reason: String,
}

/// The report of the records an import could not create, as the comma-separated file the
/// `failedRecordReport` URL serves.
///
/// CHOSEN shape: AWS publishes no schema for this file, so the report names the line of the
/// import file each failed record came from, the name it carried and the reason it could
/// not be imported — which is what a caller fixing its file needs. Written with the same
/// parser that reads the import file, so a quoted cell is quoted correctly.
pub fn failed_record_report_file(failed: &[FailedImportRecord]) -> Vec<u8> {
    let mut writer = ::csv::Writer::from_writer(Vec::new());
    // The report's own header row, stating the columns below it.
    let _ = writer.write_record(["Line", "Name", "Reason"]);
    for record in failed {
        let _ = writer.write_record([
            record.line.to_string().as_str(),
            record.name.as_str(),
            record.reason.as_str(),
        ]);
    }
    writer.into_inner().unwrap_or_default()
}

/// Why one record could not be imported, worded as the constraint the model states on the
/// member it would have been written to.
///
/// The reasons are the record's own failures: a member the modelled shape requires that the
/// record leaves empty, a value outside the modelled length of the member it becomes, and a
/// name another quick response of the knowledge base already holds — which the create path
/// refuses for the same reason ([`message_value_in_use`]).
fn import_record_failure(row: &QuickResponseImportRow) -> Option<String> {
    // `QuickResponseData.name` is required and `@length 1..100`
    // (`smithy_query(query="shape",shape="QuickResponseName")`).
    if row.name.is_empty() {
        return Some(format!("{IMPORT_HEADER_NAME} is required"));
    }
    if row.name.chars().count() > 100 {
        return Some(format!(
            "{IMPORT_HEADER_NAME} must have length less than or equal to 100"
        ));
    }
    // The content union's member is `@length 1..4000`
    // (`smithy_query(query="shape",shape="QuickResponseContent")`).
    if row.content.is_empty() {
        return Some(format!("{IMPORT_HEADER_CONTENT} is required"));
    }
    if row.content.chars().count() > 4000 {
        return Some(format!(
            "{IMPORT_HEADER_CONTENT} must have length less than or equal to 4000"
        ));
    }
    // Both required list columns must name at least one value: a quick response imported
    // from this file is grouped by the routing profiles it names and applies to the
    // channels it names.
    if row.routing_profiles.is_empty() {
        return Some(format!("{IMPORT_HEADER_ROUTING_PROFILES} is required"));
    }
    if row.channels.is_empty() {
        return Some(format!("{IMPORT_HEADER_CHANNEL} is required"));
    }
    // `Channel` is `@length 1..10` and `GroupingValue` `@length 1..2048`.
    if row.channels.iter().any(|channel| channel.chars().count() > 10) {
        return Some(format!(
            "{IMPORT_HEADER_CHANNEL} must have length less than or equal to 10"
        ));
    }
    if row
        .routing_profiles
        .iter()
        .any(|profile| profile.chars().count() > 2048)
    {
        return Some(format!(
            "{IMPORT_HEADER_ROUTING_PROFILES} must have length less than or equal to 2048"
        ));
    }
    // `QuickResponseData.description` is `@length 1..255`.
    if row
        .description
        .as_ref()
        .is_some_and(|description| description.chars().count() > 255)
    {
        return Some(format!(
            "{IMPORT_HEADER_DESCRIPTION} must have length less than or equal to 255"
        ));
    }
    None
}

impl ComAmazonawsQconnectWisdomserviceState {
    /// An `importJobId` no stored import job holds, or `None` when [`MINT_ATTEMPTS`]
    /// candidates of this sequence number's block were all taken.
    ///
    /// The form is the modelled `Uuid` the member declares, and uniqueness comes from the
    /// store's own sequence, which no two mints share, so the id names exactly one job in
    /// the download URL's path.
    pub fn mint_import_job_id(&mut self) -> Option<String> {
        let seq = self.next_seq();
        (0..MINT_ATTEMPTS as u64)
            .map(|attempt| mint_candidate(seq, attempt))
            .find(|candidate| !self.import_jobs.contains_key(candidate))
    }

    /// Persist a started import job under the knowledge base it names. `false` — nothing
    /// stored — when that knowledge base already holds
    /// [`MAX_IMPORT_JOBS_PER_KNOWLEDGE_BASE`] of them, or when the store already holds
    /// [`MAX_STORED_IMPORT_FILE_BYTES`] of import files, so both bounds hold however the
    /// caller reaches this.
    pub fn insert_import_job(&mut self, import_job: ImportJob) -> bool {
        if self.import_jobs_of(&import_job.knowledge_base_id).len()
            >= MAX_IMPORT_JOBS_PER_KNOWLEDGE_BASE
        {
            return false;
        }
        if self
            .stored_import_file_bytes()
            .saturating_add(import_job.file.len())
            > MAX_STORED_IMPORT_FILE_BYTES
        {
            return false;
        }
        self.import_jobs
            .insert(import_job.import_job_id.clone(), import_job);
        true
    }

    /// The import job a (resolved `knowledgeBaseId`, `importJobId`) pair names, or `None`
    /// when that knowledge base holds none under that id — including a job of ANOTHER
    /// knowledge base, which this one does not hold.
    pub fn import_job(&self, knowledge_base_id: &str, import_job_id: &str) -> Option<&ImportJob> {
        self.import_jobs
            .get(resolve_id(import_job_id))
            .filter(|import_job| import_job.knowledge_base_id == knowledge_base_id)
    }

    /// The same job [`Self::import_job`] resolves, for a caller that WRITES the record —
    /// the one resolution both paths share.
    pub fn import_job_mut(
        &mut self,
        knowledge_base_id: &str,
        import_job_id: &str,
    ) -> Option<&mut ImportJob> {
        self.import_jobs
            .get_mut(resolve_id(import_job_id))
            .filter(|import_job| import_job.knowledge_base_id == knowledge_base_id)
    }

    /// Every import job of one knowledge base, in a stable order (by `importJobId`), so two
    /// reads of an unchanged store answer alike.
    pub fn import_jobs_of(&self, knowledge_base_id: &str) -> Vec<&ImportJob> {
        let mut import_jobs: Vec<&ImportJob> = self
            .import_jobs
            .values()
            .filter(|import_job| import_job.knowledge_base_id == knowledge_base_id)
            .collect();
        import_jobs.sort_by(|left, right| left.import_job_id.cmp(&right.import_job_id));
        import_jobs
    }

    /// The import-file bytes every job of this store holds together — what
    /// [`MAX_STORED_IMPORT_FILE_BYTES`] bounds.
    pub fn stored_import_file_bytes(&self) -> usize {
        self.import_jobs
            .values()
            .map(|import_job| {
                import_job.file.len()
                    + import_job
                        .failed_record_report
                        .as_ref()
                        .map_or(0, |report| report.file.len())
            })
            .sum()
    }

    /// Forget every import job of one knowledge base, as a delete of that knowledge base
    /// does: a job lives INSIDE the knowledge base it was started against, so a knowledge
    /// base that is gone takes its jobs — and the files they held — with it.
    pub fn forget_import_jobs_of(&mut self, knowledge_base_id: &str) -> Vec<String> {
        let gone: Vec<String> = self
            .import_jobs_of(knowledge_base_id)
            .into_iter()
            .map(|import_job| import_job.import_job_id.clone())
            .collect();
        for import_job_id in &gone {
            self.import_jobs.remove(import_job_id);
        }
        gone
    }

    /// Create one quick response per record of a quick-response import file, answering the
    /// records that could NOT be created, in file order.
    ///
    /// THE ONE PLACE an import writes quick responses, so a resource this job reports as
    /// imported is a resource `GetQuickResponse` and `SearchQuickResponses` answer with:
    /// the records go into the same map `CreateQuickResponse` writes, carrying the same
    /// defaults a create that named none of those members would store.
    ///
    /// A record is NOT imported when it fails the modelled constraints of the members it
    /// would be written to ([`import_record_failure`]), when the knowledge base already
    /// holds a quick response under its name — a name identifies a quick response inside
    /// its knowledge base, which is why a create under a held name conflicts — or when the
    /// knowledge base already holds as many quick responses as this store keeps
    /// ([`MAX_QUICK_RESPONSES_PER_KNOWLEDGE_BASE`]). Each such record is reported in the
    /// outcome rather than refusing the whole file, which is what a job having a
    /// `failedRecordReport` beside its imported resources means.
    pub fn import_quick_responses(
        &mut self,
        knowledge_base_id: &str,
        knowledge_base_arn: &str,
        region: &str,
        rows: &[QuickResponseImportRow],
        now: SystemTime,
    ) -> Vec<FailedImportRecord> {
        let mut failed = Vec::new();
        for row in rows {
            if let Some(reason) = import_record_failure(row) {
                failed.push(FailedImportRecord {
                    line: row.line,
                    name: row.name.clone(),
                    reason,
                });
                continue;
            }
            if self
                .quick_response_with_name(knowledge_base_id, &row.name)
                .is_some()
            {
                failed.push(FailedImportRecord {
                    line: row.line,
                    name: row.name.clone(),
                    reason: message_value_in_use(MEMBER_QUICK_RESPONSE_NAME),
                });
                continue;
            }
            if self.quick_responses_of(knowledge_base_id).len()
                >= MAX_QUICK_RESPONSES_PER_KNOWLEDGE_BASE
            {
                failed.push(FailedImportRecord {
                    line: row.line,
                    name: row.name.clone(),
                    reason: message_quick_response_quota(),
                });
                continue;
            }
            let Some(quick_response_id) = self.mint_quick_response_id() else {
                failed.push(FailedImportRecord {
                    line: row.line,
                    name: row.name.clone(),
                    reason: "could not mint a unique quickResponseId".to_string(),
                });
                continue;
            };
            self.insert_quick_response(QuickResponse {
                quick_response_arn: quick_response_arn(region, knowledge_base_id, &quick_response_id),
                quick_response_id,
                knowledge_base_id: knowledge_base_id.to_string(),
                knowledge_base_arn: knowledge_base_arn.to_string(),
                name: row.name.clone(),
                // The import file carries no media type column, so an imported quick
                // response is stored under the same media type a create that names none
                // is ([`QUICK_RESPONSE_TYPE_BY_DEFAULT`]).
                content_type: QUICK_RESPONSE_TYPE_BY_DEFAULT.to_string(),
                status: QUICK_RESPONSE_STATUS_CREATED.to_string(),
                content: row.content.clone(),
                description: row.description.clone(),
                // The routing profiles the record names are what the quick response is
                // GROUPED by, under the one criteria the model documents.
                grouping_configuration: Some(GroupingConfiguration {
                    criteria: Some(GROUPING_CRITERIA_ROUTING_PROFILE.to_string()),
                    values: Some(row.routing_profiles.clone()),
                }),
                // The file carries no shortcut-key column, so an imported quick response
                // holds none — as a create that names none does.
                shortcut_key: None,
                is_active: Some(QUICK_RESPONSE_ACTIVE_BY_DEFAULT),
                channels: Some(row.channels.clone()),
                language: Some(QUICK_RESPONSE_LANGUAGE_BY_DEFAULT.to_string()),
                // The file carries no tags, so an imported quick response holds none.
                tags: HashMap::new(),
                created_at: now,
                last_modified_at: now,
                last_modified_by: caller_principal(),
            });
        }
        failed
    }
}
