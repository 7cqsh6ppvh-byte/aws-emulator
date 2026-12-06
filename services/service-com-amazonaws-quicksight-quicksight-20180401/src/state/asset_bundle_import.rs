// SPDX-License-Identifier: CC0-1.0

//! Asset bundle import jobs: what `StartAssetBundleImportJob` records, and the address the
//! file it was given is served from.
//!
//! A job is identified by `(AwsAccountId, AssetBundleImportJobId)` — the account it imports
//! into and the id the caller chose for it. The model documents that id as "unique while the
//! job is running. After the job is completed, you can reuse this ID for another job", so a
//! running job of that id is what a second start conflicts with, and a completed one is
//! replaced rather than refused: the same identity an export job has
//! ([`super::asset_bundle_export`]).
//!
//! The job's work is done where it is recorded: the bundle is read and the assets it carries
//! are written into this very store by the call that starts the job (see
//! [`super::asset_bundle_import_apply`]), so an asset a job reports as imported is the asset
//! every later read of that account reports. What the job could not import is an error of the
//! JOB rather than a refusal of the call that started it — which is why a job can finish
//! `FAILED` — and `FailureAction` decides whether the assets it did import stay.
//!
//! ## The address the submitted file is served from
//!
//! `DescribeAssetBundleImportJob` reports its source as `Body` or `S3Uri` "depending on how
//! the `StartAssetBundleImportJobRequest` is configured", and documents that `Body` as "an
//! HTTPS download URL for the provided asset bundle". A job started from an `S3Uri` reports
//! that URI, which is where its file really is; a job started from a `Body` is reported by
//! the only location this emulator holds that file at, which is this emulator itself: the
//! read signs a URL addressing [`asset_bundle_import_source_path`], a path space no modelled
//! operation binds, and `crate::service`'s download route answers a `GET` on it with the
//! bytes the start was given.

use super::*;
use crate::ops::types::{
    AssetBundleImportJobError, AssetBundleImportJobOverrideParameters,
    AssetBundleImportJobOverridePermissions, AssetBundleImportJobOverrideTags,
    AssetBundleImportJobOverrideValidationStrategy, AssetBundleImportJobWarning,
    AssetBundleImportSourceDescription,
};

/// `AssetBundleImportJobStatus` of a job that has been accepted and not started yet
/// (model enum `com.amazonaws.quicksight#AssetBundleImportJobStatus`).
pub const ASSET_BUNDLE_IMPORT_JOB_STATUS_QUEUED: &str = "QUEUED_FOR_IMMEDIATE_EXECUTION";

/// `AssetBundleImportJobStatus` of a job that is running (same model enum).
pub const ASSET_BUNDLE_IMPORT_JOB_STATUS_IN_PROGRESS: &str = "IN_PROGRESS";

/// `AssetBundleImportJobStatus` of a job that imported everything its bundle carried (same
/// model enum).
pub const ASSET_BUNDLE_IMPORT_JOB_STATUS_SUCCESSFUL: &str = "SUCCESSFUL";

/// `AssetBundleImportJobStatus` of a job that collected an error and left what it had
/// already imported in place (same model enum) — the outcome
/// [`ASSET_BUNDLE_IMPORT_FAILURE_ACTION_DO_NOTHING`] asks for.
pub const ASSET_BUNDLE_IMPORT_JOB_STATUS_FAILED: &str = "FAILED";

/// `AssetBundleImportJobStatus` of a job that collected an error and undid every asset
/// change it had made (same model enum) — the outcome
/// [`ASSET_BUNDLE_IMPORT_FAILURE_ACTION_ROLLBACK`] asks for.
///
/// A rollback here removes or restores records of this store, which cannot fail, so neither
/// `FAILED_ROLLBACK_IN_PROGRESS` nor `FAILED_ROLLBACK_ERROR` is an outcome any job reaches:
/// the undo is done by the time the job's terminal status falls due, and it leaves nothing
/// behind to report as a rollback error.
pub const ASSET_BUNDLE_IMPORT_JOB_STATUS_FAILED_ROLLBACK_COMPLETED: &str =
    "FAILED_ROLLBACK_COMPLETED";

/// `AssetBundleImportFailureAction` naming a job that leaves the asset changes a failed
/// import made (model enum `com.amazonaws.quicksight#AssetBundleImportFailureAction`).
pub const ASSET_BUNDLE_IMPORT_FAILURE_ACTION_DO_NOTHING: &str = "DO_NOTHING";

/// `AssetBundleImportFailureAction` naming a job that undoes them (same model enum).
pub const ASSET_BUNDLE_IMPORT_FAILURE_ACTION_ROLLBACK: &str = "ROLLBACK";

/// The `AssetBundleImportFailureAction` in force for a request that states none. Chosen —
/// the member is optional and the model declares no default for it — and chosen as the
/// action whose own documentation does not warn about its outcome: `DO_NOTHING` is
/// documented as "possibly keeping the Amazon Quick Sight account in an inconsistent
/// state", so a caller who did not ask for that is not given it.
pub const DEFAULT_ASSET_BUNDLE_IMPORT_FAILURE_ACTION: &str =
    ASSET_BUNDLE_IMPORT_FAILURE_ACTION_ROLLBACK;

/// How long an import job stays queued before the clock owes it the run. Chosen
/// (QuickSight publishes no duration), and a third of the whole span, so a caller polling
/// straight after the start still observes the status the start reported.
pub const ASSET_BUNDLE_IMPORT_JOB_QUEUE_SPAN: Duration = Duration::from_secs(1);

/// How long an import job runs before the clock owes it its terminal status. Chosen
/// (QuickSight publishes no duration): long enough that a caller polling straight after the
/// start observes the job before it finishes, short enough to be over by the time anything
/// polls twice.
pub const ASSET_BUNDLE_IMPORT_JOB_SPAN: Duration = Duration::from_secs(3);

/// How long the address `DescribeAssetBundleImportJob` reports for a `Body`-sourced job's
/// file may be followed. The model documents it: the URL "is valid for five minutes after
/// issuance", so the read mints a fresh one on every call rather than storing the address it
/// last reported.
pub const ASSET_BUNDLE_IMPORT_SOURCE_URL_EXPIRY: Duration = Duration::from_secs(5 * 60);

/// How many import jobs one account may have in flight. The model documents the allowance:
/// "Each Amazon Quick Sight account can run up to 5 import jobs concurrently."
pub const MAX_CONCURRENT_ASSET_BUNDLE_IMPORT_JOBS: usize = 5;

/// The TOTAL number of import jobs this emulator holds, across every account — the process
/// bound, for the same reason as [`MAX_ASSET_BUNDLE_EXPORT_JOBS`]: both halves of the store
/// key come from the request, so a per-account ceiling alone would be reset by varying the
/// account.
pub const MAX_ASSET_BUNDLE_IMPORT_JOBS: usize = 10_000;

/// How many bytes of submitted import files this emulator retains, across every account.
///
/// A `Body`-sourced job keeps the file it was given, because the read of that job reports an
/// address this emulator serves it at, and the model caps ONE such body at 20 MB — so the
/// process bound is on the total rather than on any one job.
pub const MAX_ASSET_BUNDLE_IMPORT_SOURCE_BYTES: usize = 256 * 1024 * 1024;

/// How many bytes of an `S3Uri`-sourced file one job reads.
///
/// The file AWS admits is larger — the member documents it as a zip that "can't exceed 1 GB"
/// — but this emulator holds the file it reads in memory for as long as it reads it, so what
/// one job may buffer is held to the ceiling the API itself puts on a file a request carries
/// (`AssetBundleImportSource$Body`, length 0..20971520): a request cannot buffer more through
/// the object store than it can by submitting the file. A larger object is reported as a
/// file the job could not read.
pub const MAX_ASSET_BUNDLE_IMPORT_S3_BYTES: usize = 20 * 1024 * 1024;

/// The `Type` of an import job error about a file, or an asset definition in it, that could
/// not be read — `AssetBundleImportJobError$Type` is "the specific error type or the error
/// that occurred", and this service's name for a value that is not valid is the one its
/// `InvalidParameterValueException` carries.
pub const ASSET_BUNDLE_IMPORT_ERROR_INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The `Type` of an import job error about a resource the imported asset needs and the
/// account does not hold.
pub const ASSET_BUNDLE_IMPORT_ERROR_RESOURCE_NOT_FOUND: &str = "ResourceNotFound";

/// The `Type` of an import job error about a file the account's object storage answered that
/// it would not serve — this service's name for a read that is not permitted is the one its
/// `AccessDeniedException` carries.
pub const ASSET_BUNDLE_IMPORT_ERROR_ACCESS_DENIED: &str = "AccessDenied";

/// The `Type` of an import job error about a bundle carrying more assets than one job
/// imports ([`MAX_ASSET_BUNDLE_RESOURCES`]), or an account that would hold more of a kind of
/// asset than it may.
pub const ASSET_BUNDLE_IMPORT_ERROR_LIMIT_EXCEEDED: &str = "LimitExceeded";

/// How many characters an id of an imported asset may carry: the model's own length for
/// `ShortRestrictiveResourceId` (1..512), the shape every asset id of this service takes.
/// Source: `smithy_query(query="shape", shape="ShortRestrictiveResourceId")`.
pub const MAX_ASSET_RESOURCE_ID_LENGTH: usize = 512;

/// How many versions of one asset an import may leave in that asset's history.
///
/// An import of an asset the account already holds appends the imported definition as a
/// version beside the ones that asset has, and both halves of what that grows — the account
/// and the asset's id — come from the request, so a history is a store that grows per request
/// and needs a ceiling of its own. Same standing as [`MAX_THEME_ALIASES_PER_THEME`]: a
/// fidelity limit on a collection the caller grows, not a published quota.
pub const MAX_IMPORTED_ASSET_VERSIONS: usize = 1_000;

/// The first path segment the submitted file of an import job is served under: a path space
/// no modelled operation of this service binds, as the export's own download address is
/// ([`asset_bundle_path`]), so a URL this service handed out is not read as a request naming
/// an operation.
const ASSET_BUNDLE_IMPORT_PATH_SEGMENT: &str = "quicksight-asset-bundle-imports";

/// Where the file one import job was started from lives.
///
/// A `Body` travels in the request, so this store holds it; an `S3Uri` names an object of the
/// account's own object storage, so the job holds that address and the object stays where it
/// is.
#[derive(Debug, Clone)]
pub enum AssetBundleImportSourceRecord {
    /// The bytes the request carried, refcounted so reporting or serving them costs no copy.
    Body(::bytes::Bytes),
    /// The `S3Uri` the request named, exactly as it carried it.
    S3Uri(String),
}

impl AssetBundleImportSourceRecord {
    /// How many bytes of this process this source retains — what
    /// [`MAX_ASSET_BUNDLE_IMPORT_SOURCE_BYTES`] is checked against. An `S3Uri` retains the
    /// address alone, because the file itself stays in the object store.
    pub fn retained_bytes(&self) -> usize {
        match self {
            Self::Body(bytes) => bytes.len(),
            Self::S3Uri(_) => 0,
        }
    }
}

/// A stored asset bundle import job: what `StartAssetBundleImportJob` recorded, which is
/// what every later read of that job reports.
#[derive(Debug, Clone)]
pub struct AssetBundleImportJobRecord {
    pub arn: String,
    pub job_id: String,
    pub aws_account_id: String,
    pub created_time: DateTime,
    /// Where the file this job imported came from — what a read reports as its source.
    pub source: AssetBundleImportSourceRecord,
    pub override_parameters: Option<AssetBundleImportJobOverrideParameters>,
    pub override_permissions: Option<AssetBundleImportJobOverridePermissions>,
    pub override_tags: Option<AssetBundleImportJobOverrideTags>,
    pub override_validation_strategy: Option<AssetBundleImportJobOverrideValidationStrategy>,
    /// The `AssetBundleImportFailureAction` in force for this job: the one the request
    /// stated, or [`DEFAULT_ASSET_BUNDLE_IMPORT_FAILURE_ACTION`] for a request that stated
    /// none — the action a read reports, because it is the one the job ran under.
    pub failure_action: String,
    /// What the job could not import: one entry per asset it could not read or could not
    /// write. A job that collected any of them finishes in a failed status.
    pub errors: Vec<AssetBundleImportJobError>,
    /// What the job's rollback could not undo. Undoing an asset change here is removing or
    /// restoring a record of this store, which cannot fail, so this stays empty — see
    /// [`ASSET_BUNDLE_IMPORT_JOB_STATUS_FAILED_ROLLBACK_COMPLETED`].
    pub rollback_errors: Vec<AssetBundleImportJobError>,
    /// The warnings the job collected. Nothing in this emulator renders an imported analysis
    /// or dashboard, so no UI error of the kind a lenient validation strategy downgrades to a
    /// warning arises, and this stays empty.
    pub warnings: Vec<AssetBundleImportJobWarning>,
    /// The status the clock owes this job once its run is over: the outcome of the import
    /// the start performed.
    pub settled_status: String,
    /// When the clock owes this job its move out of
    /// [`ASSET_BUNDLE_IMPORT_JOB_STATUS_QUEUED`]. Stored rather than waited on.
    pub starts_at: SystemTime,
    /// When the clock owes this job its terminal status, the same way.
    pub completes_at: SystemTime,
}

impl AssetBundleImportJobRecord {
    /// This job's `AssetBundleImportJobStatus` as of `now`: queued until the run falls due,
    /// running until the job's completion does, and from then on the outcome the import
    /// settled on.
    pub fn job_status_at(&self, now: SystemTime) -> &str {
        if now < self.starts_at {
            ASSET_BUNDLE_IMPORT_JOB_STATUS_QUEUED
        } else if now < self.completes_at {
            ASSET_BUNDLE_IMPORT_JOB_STATUS_IN_PROGRESS
        } else {
            &self.settled_status
        }
    }

    /// Whether this job has reached a terminal status as of `now` — what makes its id
    /// reusable by another job, and what a read reports its outcome from.
    pub fn is_terminal_at(&self, now: SystemTime) -> bool {
        now >= self.completes_at
    }

    /// The errors a read reports as of `now`: the ones the job collected, from the instant
    /// its terminal status falls due.
    ///
    /// A job still in flight has no outcome yet — nothing has reported what it could not
    /// import — so a read before then reports none, however the job will settle.
    pub fn errors_at(&self, now: SystemTime) -> Option<Vec<AssetBundleImportJobError>> {
        self.reported_at(now, &self.errors)
    }

    /// The rollback errors a read reports as of `now`, on the same rule as
    /// [`Self::errors_at`].
    pub fn rollback_errors_at(&self, now: SystemTime) -> Option<Vec<AssetBundleImportJobError>> {
        self.reported_at(now, &self.rollback_errors)
    }

    /// One of this job's error lists as of `now`: the list once the terminal status is due
    /// and it holds anything, and nothing before then or when it is empty — an absent
    /// member rather than an empty list, the way the export reports its own.
    fn reported_at(
        &self,
        now: SystemTime,
        errors: &[AssetBundleImportJobError],
    ) -> Option<Vec<AssetBundleImportJobError>> {
        (self.is_terminal_at(now) && !errors.is_empty()).then(|| errors.to_vec())
    }
}

/// The ARN of an asset bundle import job: `.../asset-bundle-import-job/<JobId>`.
pub fn asset_bundle_import_job_arn(region: &str, aws_account_id: &str, job_id: &str) -> String {
    quicksight_arn(
        region,
        aws_account_id,
        &format!("asset-bundle-import-job/{job_id}"),
    )
}

/// The path the submitted file of one import job is served at: the published segment, the
/// account that owns the job, the job's own id and the suffix AWS gives an asset bundle
/// file.
///
/// ONE place states the form, so the address [`asset_bundle_import_source_url`] signs and the
/// request `crate::service` claims back cannot disagree about it (see
/// [`asset_bundle_import_source_address`]).
pub fn asset_bundle_import_source_path(aws_account_id: &str, job_id: &str) -> String {
    format!(
        "/{ASSET_BUNDLE_IMPORT_PATH_SEGMENT}/{aws_account_id}/{job_id}\
         {ASSET_BUNDLE_ARCHIVE_SUFFIX}"
    )
}

/// The job whose submitted file `path` addresses — the account and the job id — or `None`
/// when it addresses none.
///
/// Read from the SAME parts [`asset_bundle_import_source_path`] lays out, and by the same
/// rule as the export's own address ([`asset_bundle_address`]): whether a job is HELD at that
/// address is not decided here but where the jobs are.
pub fn asset_bundle_import_source_address(path: &str) -> Option<(String, String)> {
    let rest = path.strip_prefix(&format!("/{ASSET_BUNDLE_IMPORT_PATH_SEGMENT}/"))?;
    let (aws_account_id, object) = rest.split_once('/')?;
    if aws_account_id.len() != AWS_ACCOUNT_ID_LENGTH
        || !aws_account_id.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let job_id = object.strip_suffix(ASSET_BUNDLE_ARCHIVE_SUFFIX)?;
    is_asset_resource_id(job_id).then(|| (aws_account_id.to_string(), job_id.to_string()))
}

/// The address `DescribeAssetBundleImportJob` reports for a `Body`-sourced job's file,
/// pre-signed against the base URL this emulator is reached on, or `None` for a request that
/// cannot be signed.
///
/// Signed through the framework's own URL signer, exactly as the export's download address is
/// ([`asset_bundle_download_url`]), so the announced host is the host the caller reached this
/// service on. It is minted per read, for the window the model documents
/// ([`ASSET_BUNDLE_IMPORT_SOURCE_URL_EXPIRY`]).
pub fn asset_bundle_import_source_url(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    record: &AssetBundleImportJobRecord,
) -> Option<String> {
    let path = asset_bundle_import_source_path(&record.aws_account_id, &record.job_id);
    let request = smithy_server_runtime::SignedUrlRequest::new(
        smithy_server_runtime::http::Method::GET,
        ctx.identity().signing_name(),
        &path,
    );
    match ctx
        .url_signer()
        .sign(request, ASSET_BUNDLE_IMPORT_SOURCE_URL_EXPIRY)
    {
        Ok(signed) => Some(signed.as_str().to_string()),
        Err(error) => {
            ::tracing::warn!(%error, "an asset bundle import source URL could not be signed");
            None
        }
    }
}

/// The `AssetBundleImportSourceDescription` a read reports for `record`: the `S3Uri` the job
/// was started from, or — for a job started from a body — the address this emulator serves
/// that body at.
///
/// The model documents the member as "set to either `Body` or `S3Uri`, depending on how the
/// `StartAssetBundleImportJobRequest` is configured", so exactly one of the two is reported.
pub fn asset_bundle_import_source_description(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    record: &AssetBundleImportJobRecord,
) -> AssetBundleImportSourceDescription {
    match &record.source {
        AssetBundleImportSourceRecord::Body(_) => AssetBundleImportSourceDescription {
            body: asset_bundle_import_source_url(ctx, record),
            s3_uri: None,
        },
        AssetBundleImportSourceRecord::S3Uri(s3_uri) => AssetBundleImportSourceDescription {
            body: None,
            s3_uri: Some(s3_uri.clone()),
        },
    }
}

impl ComAmazonawsQuicksightQuicksight20180401State {
    /// The import job a call addressing `(aws_account_id, job_id)` reaches, if the account
    /// holds one under that id.
    pub fn asset_bundle_import_job(
        &self,
        aws_account_id: &str,
        job_id: &str,
    ) -> Option<&AssetBundleImportJobRecord> {
        self.asset_bundle_import_jobs
            .get(&(aws_account_id.to_string(), job_id.to_string()))
    }

    /// How many of `aws_account_id`'s import jobs are in flight as of `now` — what
    /// [`MAX_CONCURRENT_ASSET_BUNDLE_IMPORT_JOBS`] is checked against.
    pub fn running_asset_bundle_import_jobs(&self, aws_account_id: &str, now: SystemTime) -> usize {
        self.asset_bundle_import_jobs
            .iter()
            .filter(|((account, _), record)| {
                account == aws_account_id && !record.is_terminal_at(now)
            })
            .count()
    }

    /// How many bytes of submitted import files this store retains, across every account —
    /// what [`MAX_ASSET_BUNDLE_IMPORT_SOURCE_BYTES`] is checked against.
    pub fn retained_asset_bundle_import_bytes(&self) -> usize {
        self.asset_bundle_import_jobs
            .values()
            .map(|record| record.source.retained_bytes())
            .sum()
    }

    /// The file one import job was started from, when this store holds those bytes — a job
    /// started from a `Body`, which is the one whose read reports an address here.
    pub fn asset_bundle_import_source_bytes(
        &self,
        aws_account_id: &str,
        job_id: &str,
    ) -> Option<::bytes::Bytes> {
        match &self.asset_bundle_import_job(aws_account_id, job_id)?.source {
            AssetBundleImportSourceRecord::Body(bytes) => Some(bytes.clone()),
            AssetBundleImportSourceRecord::S3Uri(_) => None,
        }
    }
}
