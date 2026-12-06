// SPDX-License-Identifier: CC0-1.0

//! Asset bundle export jobs: what `StartAssetBundleExportJob` records, and the address the
//! bundle it assembled is served from.
//!
//! A job is identified by `(AwsAccountId, AssetBundleExportJobId)` — the account it exports
//! from and the id the caller chose for it. The model documents that id as "unique while
//! the job is running. After the job is completed, you can reuse this ID for another job",
//! so a running job of that id is what a second start conflicts with, and a completed one
//! is replaced rather than refused.
//!
//! The job's work is done where it is recorded: the bundle is assembled out of the very
//! records this store holds for the ARNs the request names (see
//! [`super::asset_bundle_document`]), so what a download hands out is the definition a read
//! of those resources reports, and an ARN that names no resource of the account is the job's
//! own error rather than a refusal of the call that started it. Assembling at the start is
//! what makes the bundle a SNAPSHOT: a later change to an exported asset does not reach a
//! job already recorded, exactly as a later change does not reach a bundle AWS has already
//! written.
//!
//! ## The address the bundle is served from
//!
//! `DescribeAssetBundleExportJob` reports `DownloadUrl`, and the location this emulator
//! keeps a bundle at is this emulator itself: the read signs a URL addressing
//! [`asset_bundle_path`], a path space no modelled operation binds, so the URL leads back
//! here and verifies. `crate::service`'s download route reads that path back through
//! [`asset_bundle_address`] and answers a `GET` on it with the bytes the job assembled \u2014
//! only for a request carrying the pre-signed material the framework verified, which is
//! also what makes the fetch resolve to this service's front door at all.

use std::collections::VecDeque;

use super::*;
use crate::ops::types::{
    AssetBundleCloudFormationOverridePropertyConfiguration, AssetBundleExportJobError,
    AssetBundleExportJobValidationStrategy, AssetBundleExportJobWarning,
};

/// `AssetBundleExportJobStatus` of a job that has been accepted and not started yet
/// (model enum `com.amazonaws.quicksight#AssetBundleExportJobStatus`).
pub const ASSET_BUNDLE_EXPORT_JOB_STATUS_QUEUED: &str = "QUEUED_FOR_IMMEDIATE_EXECUTION";

/// `AssetBundleExportJobStatus` of a job that is running (same model enum).
pub const ASSET_BUNDLE_EXPORT_JOB_STATUS_IN_PROGRESS: &str = "IN_PROGRESS";

/// `AssetBundleExportJobStatus` of a job that finished and has a bundle to download
/// (same model enum).
pub const ASSET_BUNDLE_EXPORT_JOB_STATUS_SUCCESSFUL: &str = "SUCCESSFUL";

/// `AssetBundleExportJobStatus` of a job that finished without one (same model enum).
pub const ASSET_BUNDLE_EXPORT_JOB_STATUS_FAILED: &str = "FAILED";

/// `AssetBundleExportFormat` naming the CloudFormation template an export may be written
/// as (model enum `com.amazonaws.quicksight#AssetBundleExportFormat`).
pub const ASSET_BUNDLE_EXPORT_FORMAT_CLOUDFORMATION_JSON: &str = "CLOUDFORMATION_JSON";

/// `AssetBundleExportFormat` naming the QuickSight asset bundle (same model enum).
pub const ASSET_BUNDLE_EXPORT_FORMAT_QUICKSIGHT_JSON: &str = "QUICKSIGHT_JSON";

/// `IncludeFolderMembers` naming an export that carries no folder member
/// (model enum `com.amazonaws.quicksight#IncludeFolderMembers`). The setting is optional,
/// and a job that does not state it carries none — the position this member names.
pub const INCLUDE_FOLDER_MEMBERS_NONE: &str = "NONE";

/// `IncludeFolderMembers` naming an export that carries each exported folder's own
/// members (same model enum).
pub const INCLUDE_FOLDER_MEMBERS_ONE_LEVEL: &str = "ONE_LEVEL";

/// `IncludeFolderMembers` naming an export that carries an exported folder's members and
/// the members of every folder beneath it (same model enum).
pub const INCLUDE_FOLDER_MEMBERS_RECURSE: &str = "RECURSE";

/// How long an export job stays queued before the clock owes it the run. Chosen
/// (QuickSight publishes no duration), and a third of the whole span, so a caller polling
/// straight after the start still observes the status the start reported.
pub const ASSET_BUNDLE_EXPORT_JOB_QUEUE_SPAN: Duration = Duration::from_secs(1);

/// How long an export job runs before the clock owes it its terminal status. Chosen
/// (QuickSight publishes no duration): long enough that a caller polling straight after the
/// start observes the job before it finishes, short enough to be over by the time anything
/// polls twice.
pub const ASSET_BUNDLE_EXPORT_JOB_SPAN: Duration = Duration::from_secs(3);

/// How long the address `DescribeAssetBundleExportJob` reports for a finished job's bundle
/// may be followed. The model documents it: the URL "is valid for 5 minutes and can be
/// refreshed with a DescribeAssetBundleExportJob API call" — so the read mints a fresh one
/// on every call rather than storing the address it last reported.
pub const ASSET_BUNDLE_DOWNLOAD_URL_EXPIRY: Duration = Duration::from_secs(5 * 60);

/// How many export jobs one account may have in flight. The model documents the
/// allowance: "Each Amazon Quick Sight account can run up to 5 export jobs concurrently."
pub const MAX_CONCURRENT_ASSET_BUNDLE_EXPORT_JOBS: usize = 5;

/// The TOTAL number of export jobs this emulator holds, across every account — the process
/// bound, for the same reason as [`MAX_DATA_SOURCES`]: both halves of the store key come
/// from the request, so a per-account ceiling alone would be reset by varying the account.
pub const MAX_ASSET_BUNDLE_EXPORT_JOBS: usize = 10_000;

/// How many resources one bundle may carry: the ARNs the request names, their dependencies
/// and the members of the folders among them, all together. The request's own list is
/// capped at 100 by the model (`AssetBundleResourceArns`, length 1..100) but what the
/// expansion reaches is not, so this is what bounds the work one job does.
pub const MAX_ASSET_BUNDLE_RESOURCES: usize = 1_000;

/// The `Type` of an export job error about an ARN that names no resource of the account —
/// `AssetBundleExportJobError$Type` is "the specific error type of the error that
/// occurred", and for this one that is a resource the job could not find.
pub const ASSET_BUNDLE_EXPORT_ERROR_RESOURCE_NOT_FOUND: &str = "ResourceNotFound";

/// The `Type` of an export job error about a bundle that would carry more resources than
/// one may ([`MAX_ASSET_BUNDLE_RESOURCES`]).
pub const ASSET_BUNDLE_EXPORT_ERROR_LIMIT_EXCEEDED: &str = "LimitExceeded";

/// The resource kind an error about an ARN this service cannot resolve at all names: the
/// ARN is well-formed enough to travel in a definition but addresses no kind of QuickSight
/// asset an export bundles.
const RESOURCE: &str = "Resource";

/// A stored asset bundle export job: what `StartAssetBundleExportJob` recorded, which is
/// what every later read of that job reports.
///
/// The assembled bundle travels on the record rather than beside it, so a read of the job
/// and a download of its bundle cannot disagree about what was exported.
#[derive(Debug, Clone)]
pub struct AssetBundleExportJobRecord {
    pub arn: String,
    pub job_id: String,
    pub aws_account_id: String,
    pub created_time: DateTime,
    /// The ARNs the request asked for, as it carried them — what a read reports back.
    pub resource_arns: Vec<String>,
    pub include_all_dependencies: bool,
    pub include_permissions: bool,
    pub include_tags: bool,
    pub include_folder_memberships: bool,
    /// The `IncludeFolderMembers` the request stated, and `None` when it stated none.
    pub include_folder_members: Option<String>,
    pub export_format: String,
    pub cloud_formation_override_property_configuration:
        Option<AssetBundleCloudFormationOverridePropertyConfiguration>,
    pub validation_strategy: Option<AssetBundleExportJobValidationStrategy>,
    /// What the job could not export: one entry per ARN it could not resolve inside the
    /// account. A job that collected any of them finishes [`ASSET_BUNDLE_EXPORT_JOB_STATUS_FAILED`].
    pub errors: Vec<AssetBundleExportJobError>,
    /// The warnings the job collected. Nothing in this emulator renders an exported asset,
    /// so no UI error of the kind a lenient validation strategy downgrades to a warning
    /// arises, and this stays empty.
    pub warnings: Vec<AssetBundleExportJobWarning>,
    /// The bundle the job assembled, empty for a job that failed. Refcounted, so reporting
    /// or serving it costs no copy.
    pub bundle: ::bytes::Bytes,
    /// When the clock owes this job its move out of
    /// [`ASSET_BUNDLE_EXPORT_JOB_STATUS_QUEUED`]. Stored rather than waited on.
    pub starts_at: SystemTime,
    /// When the clock owes this job its terminal status, the same way.
    pub completes_at: SystemTime,
}

impl AssetBundleExportJobRecord {
    /// This job's `AssetBundleExportJobStatus` as of `now`: queued until the run falls due,
    /// running until the job's completion does, and from then on the outcome the job
    /// assembled — successful when it resolved every ARN it was given, failed when it
    /// could not.
    pub fn job_status_at(&self, now: SystemTime) -> &'static str {
        if now < self.starts_at {
            ASSET_BUNDLE_EXPORT_JOB_STATUS_QUEUED
        } else if now < self.completes_at {
            ASSET_BUNDLE_EXPORT_JOB_STATUS_IN_PROGRESS
        } else if self.errors.is_empty() {
            ASSET_BUNDLE_EXPORT_JOB_STATUS_SUCCESSFUL
        } else {
            ASSET_BUNDLE_EXPORT_JOB_STATUS_FAILED
        }
    }

    /// Whether this job has reached a terminal status as of `now` — what makes its id
    /// reusable by another job, and what a read reports its outcome from.
    pub fn is_terminal_at(&self, now: SystemTime) -> bool {
        now >= self.completes_at
    }

    /// Whether this job has a bundle to download as of `now`: one that finished and
    /// resolved everything it was asked to export.
    pub fn downloadable_at(&self, now: SystemTime) -> bool {
        self.job_status_at(now) == ASSET_BUNDLE_EXPORT_JOB_STATUS_SUCCESSFUL
    }

    /// The errors a read reports as of `now`: the ones the job collected, from the instant
    /// its terminal status falls due.
    ///
    /// A job still in flight has no outcome yet — nothing has reported what it could not
    /// export — so a read before then reports none, however the job will settle.
    pub fn errors_at(&self, now: SystemTime) -> Option<Vec<AssetBundleExportJobError>> {
        if self.is_terminal_at(now) && !self.errors.is_empty() {
            Some(self.errors.clone())
        } else {
            None
        }
    }

    /// The media type this job's bundle is served under, which the export format decides:
    /// a CloudFormation template is one JSON document, and a QuickSight asset bundle is the
    /// archive of asset definitions [`super::asset_bundle_document`] assembles.
    pub fn bundle_media_type(&self) -> &'static str {
        if self.export_format == ASSET_BUNDLE_EXPORT_FORMAT_CLOUDFORMATION_JSON {
            ASSET_BUNDLE_TEMPLATE_MEDIA_TYPE
        } else {
            ASSET_BUNDLE_ARCHIVE_MEDIA_TYPE
        }
    }

    /// The suffix the bundle's own address ends in, decided by the same rule as
    /// [`Self::bundle_media_type`].
    pub fn bundle_suffix(&self) -> &'static str {
        if self.export_format == ASSET_BUNDLE_EXPORT_FORMAT_CLOUDFORMATION_JSON {
            ASSET_BUNDLE_TEMPLATE_SUFFIX
        } else {
            ASSET_BUNDLE_ARCHIVE_SUFFIX
        }
    }

    /// The `IncludeFolderMembers` setting in force for this job: the one it was started
    /// with, and [`INCLUDE_FOLDER_MEMBERS_NONE`] for a job that stated none.
    pub fn folder_members_setting(&self) -> &str {
        self.include_folder_members
            .as_deref()
            .unwrap_or(INCLUDE_FOLDER_MEMBERS_NONE)
    }
}

/// The media type a CloudFormation-format bundle is served under: the one JSON template it
/// is.
pub const ASSET_BUNDLE_TEMPLATE_MEDIA_TYPE: &str = "application/json";

/// The media type a QuickSight-format bundle is served under: the archive of asset
/// definitions it is.
pub const ASSET_BUNDLE_ARCHIVE_MEDIA_TYPE: &str = "application/zip";

/// The suffix the address of a CloudFormation-format bundle ends in.
const ASSET_BUNDLE_TEMPLATE_SUFFIX: &str = ".json";

/// The suffix the address of a QuickSight-format bundle ends in — the extension AWS gives
/// an asset bundle file.
///
/// Public because the address an IMPORT job's submitted file is served at ends in it too
/// (see [`super::asset_bundle_import`]): the model documents that file as "a `.qs` zip
/// file", which is the same kind of file an export hands out.
pub const ASSET_BUNDLE_ARCHIVE_SUFFIX: &str = ".qs";

/// The first path segment a bundle's own address lives under: a path space no modelled
/// operation of this service binds (every one of them is addressed under `/accounts/...`),
/// so a URL this service handed out is not read as a request naming an operation.
const ASSET_BUNDLE_PATH_SEGMENT: &str = "quicksight-asset-bundles";

/// The ARN of an asset bundle export job: `.../asset-bundle-export-job/<JobId>`.
pub fn asset_bundle_export_job_arn(region: &str, aws_account_id: &str, job_id: &str) -> String {
    quicksight_arn(
        region,
        aws_account_id,
        &format!("asset-bundle-export-job/{job_id}"),
    )
}

/// The path the bundle of one export job is served at: the published segment, the account
/// that owns the job, the job's own id and the suffix its format gives it.
///
/// ONE place states the form, so the address [`asset_bundle_download_url`] signs and the
/// request `crate::service` claims back cannot disagree about it (see
/// [`asset_bundle_address`]).
pub fn asset_bundle_path(aws_account_id: &str, job_id: &str, suffix: &str) -> String {
    format!("/{ASSET_BUNDLE_PATH_SEGMENT}/{aws_account_id}/{job_id}{suffix}")
}

/// The job whose bundle `path` addresses — the account and the job id — or `None` when it
/// addresses none.
///
/// Read from the SAME parts [`asset_bundle_path`] lays out: the published segment, an
/// account id of the modelled `AwsAccountId` shape and a job id of the modelled
/// `ShortRestrictiveResourceId` shape, under either suffix a bundle is served with.
/// Whether a job is HELD at that address is not decided here but where the jobs are, so an
/// address for a job this store has dropped is answered as the bundle it no longer holds.
pub fn asset_bundle_address(path: &str) -> Option<(String, String)> {
    let rest = path.strip_prefix(&format!("/{ASSET_BUNDLE_PATH_SEGMENT}/"))?;
    let (aws_account_id, object) = rest.split_once('/')?;
    if aws_account_id.len() != AWS_ACCOUNT_ID_LENGTH
        || !aws_account_id.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let job_id = [ASSET_BUNDLE_ARCHIVE_SUFFIX, ASSET_BUNDLE_TEMPLATE_SUFFIX]
        .into_iter()
        .find_map(|suffix| object.strip_suffix(suffix))?;
    is_asset_resource_id(job_id).then(|| (aws_account_id.to_string(), job_id.to_string()))
}

/// How many characters an `AwsAccountId` has: the model's own length for the shape
/// (12..12, pattern `^[0-9]{12}$`).
///
/// Public for the same reason as [`ASSET_BUNDLE_ARCHIVE_SUFFIX`]: the address of an import
/// job's submitted file is read back by the same rule.
pub const AWS_ACCOUNT_ID_LENGTH: usize = 12;

/// Whether `value` is an id of the form this service's asset ids take: the modelled
/// `ShortRestrictiveResourceId` grammar (`^[\w\-]+$`), which is also the grammar
/// `ResourceId` takes.
/// Source: smithy_query(query="shape", shape="ShortRestrictiveResourceId").
pub fn is_asset_resource_id(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
}

/// The address `DescribeAssetBundleExportJob` reports for a finished job's bundle,
/// pre-signed against the base URL this emulator is reached on, or `None` for a request
/// that cannot be signed.
///
/// Signed through the framework's own URL signer, which is what makes the address both a
/// pre-signed URL and one this emulator ANSWERS: it signs for this service's signing name
/// and for the emulator's current base URL, so the announced host is the host the caller
/// reached this service on rather than a host only AWS serves. It is minted per read, for
/// the window the model documents ([`ASSET_BUNDLE_DOWNLOAD_URL_EXPIRY`]).
pub fn asset_bundle_download_url(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    record: &AssetBundleExportJobRecord,
) -> Option<String> {
    let path = asset_bundle_path(
        &record.aws_account_id,
        &record.job_id,
        record.bundle_suffix(),
    );
    let request = smithy_server_runtime::SignedUrlRequest::new(
        smithy_server_runtime::http::Method::GET,
        ctx.identity().signing_name(),
        &path,
    );
    match ctx
        .url_signer()
        .sign(request, ASSET_BUNDLE_DOWNLOAD_URL_EXPIRY)
    {
        Ok(signed) => Some(signed.as_str().to_string()),
        Err(error) => {
            ::tracing::warn!(%error, "an asset bundle download URL could not be signed");
            None
        }
    }
}

/// One asset an export job carries: the kind of QuickSight resource an exported ARN
/// addresses, and the id that names it inside the account.
///
/// The kind is part of the asset's identity because an id names an asset only together with
/// it: a dashboard and a data set of the same id are two assets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetBundleAsset {
    Analysis(String),
    Dashboard(String),
    DataSet(String),
    DataSource(String),
    Folder(String),
    /// A refresh schedule is a child of the data set it refreshes, so it is addressed by
    /// both ids.
    RefreshSchedule {
        data_set_id: String,
        schedule_id: String,
    },
    Theme(String),
    VpcConnection(String),
}

impl AssetBundleAsset {
    /// The kind of asset this is, spelled as the service's own shape for it is — which is
    /// also the name of the CloudFormation resource type an exported asset of this kind is
    /// written as (`AWS::QuickSight::<kind>`).
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Analysis(_) => "Analysis",
            Self::Dashboard(_) => "Dashboard",
            Self::DataSet(_) => "DataSet",
            Self::DataSource(_) => "DataSource",
            Self::Folder(_) => "Folder",
            Self::RefreshSchedule { .. } => "RefreshSchedule",
            Self::Theme(_) => "Theme",
            Self::VpcConnection(_) => "VPCConnection",
        }
    }

    /// The directory an asset bundle archive holds this asset's definition under: the
    /// segment its own ARN names its kind by, so an archive is laid out the way the
    /// addresses of the assets in it are.
    pub fn bundle_segment(&self) -> &'static str {
        match self {
            Self::Analysis(_) => ANALYSIS_ARN_SEGMENT,
            Self::Dashboard(_) => DASHBOARD_ARN_SEGMENT,
            Self::DataSet(_) => DATA_SET_ARN_SEGMENT,
            Self::DataSource(_) => DATA_SOURCE_ARN_SEGMENT,
            Self::Folder(_) => FOLDER_ARN_SEGMENT,
            Self::RefreshSchedule { .. } => REFRESH_SCHEDULE_ARN_SEGMENT,
            Self::Theme(_) => THEME_ARN_SEGMENT,
            Self::VpcConnection(_) => VPC_CONNECTION_ARN_SEGMENT,
        }
    }

    /// The member an asset of this kind carries its own id in, as this service's shapes
    /// and the CloudFormation resource for it name that member.
    pub fn id_member(&self) -> &'static str {
        match self {
            Self::Analysis(_) => "AnalysisId",
            Self::Dashboard(_) => "DashboardId",
            Self::DataSet(_) => DATA_SET_ID_MEMBER,
            Self::DataSource(_) => "DataSourceId",
            Self::Folder(_) => "FolderId",
            Self::RefreshSchedule { .. } => "ScheduleId",
            Self::Theme(_) => "ThemeId",
            Self::VpcConnection(_) => "VPCConnectionId",
        }
    }

    /// The id this asset is held under inside its account: the one id most kinds have, and
    /// the data set and the schedule under it for a refresh schedule.
    pub fn resource_id(&self) -> String {
        match self {
            Self::Analysis(id)
            | Self::Dashboard(id)
            | Self::DataSet(id)
            | Self::DataSource(id)
            | Self::Folder(id)
            | Self::Theme(id)
            | Self::VpcConnection(id) => id.clone(),
            Self::RefreshSchedule {
                data_set_id,
                schedule_id,
            } => format!("{data_set_id}-{schedule_id}"),
        }
    }
}

/// The ARN segment of an analysis.
const ANALYSIS_ARN_SEGMENT: &str = "analysis";
/// The ARN segment of a dashboard.
const DASHBOARD_ARN_SEGMENT: &str = "dashboard";
/// The ARN segment of a data set, which a refresh schedule is addressed through too.
const DATA_SET_ARN_SEGMENT: &str = "dataset";
/// The ARN segment of a data source.
const DATA_SOURCE_ARN_SEGMENT: &str = "datasource";
/// The ARN segment of a folder.
const FOLDER_ARN_SEGMENT: &str = "folder";
/// The ARN segment of a theme.
const THEME_ARN_SEGMENT: &str = "theme";
/// The ARN segment of a VPC connection.
const VPC_CONNECTION_ARN_SEGMENT: &str = "vpcConnection";
/// The ARN segment a refresh schedule is addressed under, inside its data set's.
const REFRESH_SCHEDULE_ARN_SEGMENT: &str = "refresh-schedule";

/// The member a data set carries its own id in, which an exported refresh schedule states
/// as well: it is a child of the data set it refreshes, and nothing in the modelled
/// `RefreshSchedule` shape names that data set.
pub const DATA_SET_ID_MEMBER: &str = "DataSetId";

/// The asset `arn` addresses inside `(region, aws_account_id)`, or `None` when it addresses
/// no asset of that account at all.
///
/// An asset belongs to the account and the region its ARN carries, so an ARN that differs
/// anywhere before the resource part — another partition, another service, another region,
/// another account — addresses nothing here, and neither does one whose resource part names
/// no kind of asset an export bundles or carries an id outside the grammar the model gives
/// an asset id ([`is_asset_resource_id`]).
pub fn asset_bundle_asset(
    region: &str,
    aws_account_id: &str,
    arn: &str,
) -> Option<AssetBundleAsset> {
    let resource = arn.strip_prefix(&quicksight_arn(region, aws_account_id, ""))?;
    let (segment, rest) = resource.split_once('/')?;
    if segment == DATA_SET_ARN_SEGMENT {
        if let Some((data_set_id, schedule_id)) =
            rest.split_once(&format!("/{REFRESH_SCHEDULE_ARN_SEGMENT}/"))
        {
            return (is_asset_resource_id(data_set_id) && is_asset_resource_id(schedule_id)).then(
                || AssetBundleAsset::RefreshSchedule {
                    data_set_id: data_set_id.to_string(),
                    schedule_id: schedule_id.to_string(),
                },
            );
        }
    }
    if !is_asset_resource_id(rest) {
        return None;
    }
    let id = rest.to_string();
    match segment {
        ANALYSIS_ARN_SEGMENT => Some(AssetBundleAsset::Analysis(id)),
        DASHBOARD_ARN_SEGMENT => Some(AssetBundleAsset::Dashboard(id)),
        DATA_SET_ARN_SEGMENT => Some(AssetBundleAsset::DataSet(id)),
        DATA_SOURCE_ARN_SEGMENT => Some(AssetBundleAsset::DataSource(id)),
        FOLDER_ARN_SEGMENT => Some(AssetBundleAsset::Folder(id)),
        THEME_ARN_SEGMENT => Some(AssetBundleAsset::Theme(id)),
        VPC_CONNECTION_ARN_SEGMENT => Some(AssetBundleAsset::VpcConnection(id)),
        _ => None,
    }
}

/// The error an export job reports for an ARN it could not resolve inside the account: the
/// resource named by the ARN the job was given, worded the way every miss in this service is
/// ([`arn_not_found_message`]), and named by the kind of asset that ARN addresses — or by
/// the bare resource kind for an ARN that addresses no kind of asset at all.
pub fn asset_bundle_not_found_error(
    arn: &str,
    asset: Option<&AssetBundleAsset>,
) -> AssetBundleExportJobError {
    let kind = asset.map_or(RESOURCE, AssetBundleAsset::kind);
    AssetBundleExportJobError {
        arn: Some(arn.to_string()),
        r#type: Some(ASSET_BUNDLE_EXPORT_ERROR_RESOURCE_NOT_FOUND.to_string()),
        message: Some(arn_not_found_message(kind, arn)),
    }
}

/// What one export job was asked to export: the request's own choices, which are what the
/// assembly reads the store through.
///
/// Borrowed rather than owned: it is read once, by the call that records the job, and the
/// record keeps the same values afterwards.
#[derive(Debug, Clone, Copy)]
pub struct AssetBundleExportPlan<'a> {
    pub region: &'a str,
    pub aws_account_id: &'a str,
    /// The ARNs the request named, in the order it named them.
    pub resource_arns: &'a [String],
    pub include_all_dependencies: bool,
    pub include_permissions: bool,
    pub include_tags: bool,
    pub include_folder_memberships: bool,
    /// The `IncludeFolderMembers` in force, which is [`INCLUDE_FOLDER_MEMBERS_NONE`] for a
    /// request that stated none.
    pub include_folder_members: &'a str,
    pub export_format: &'a str,
    pub overrides: Option<&'a AssetBundleCloudFormationOverridePropertyConfiguration>,
    /// The instant the job was recorded at, which is the instant the exported assets are
    /// read as of: a bundle is a snapshot of the store as the job was started.
    pub now: SystemTime,
}

impl ComAmazonawsQuicksightQuicksight20180401State {
    /// The export job a call addressing `(aws_account_id, job_id)` reaches, if the account
    /// holds one under that id.
    pub fn asset_bundle_export_job(
        &self,
        aws_account_id: &str,
        job_id: &str,
    ) -> Option<&AssetBundleExportJobRecord> {
        self.asset_bundle_export_jobs
            .get(&(aws_account_id.to_string(), job_id.to_string()))
    }

    /// How many of `aws_account_id`'s export jobs are in flight as of `now` — what
    /// [`MAX_CONCURRENT_ASSET_BUNDLE_EXPORT_JOBS`] is checked against.
    pub fn running_asset_bundle_export_jobs(&self, aws_account_id: &str, now: SystemTime) -> usize {
        self.asset_bundle_export_jobs
            .iter()
            .filter(|((account, _), record)| {
                account == aws_account_id && !record.is_terminal_at(now)
            })
            .count()
    }

    /// Whether this account holds the asset `asset` names.
    ///
    /// An analysis and a VPC connection answer `false` whatever their id: this emulator
    /// holds neither kind — the operations that would create one are not implemented — so
    /// no ARN naming one resolves to a resource an export could read.
    pub fn holds_asset_bundle_asset(&self, aws_account_id: &str, asset: &AssetBundleAsset) -> bool {
        match asset {
            AssetBundleAsset::Analysis(_) | AssetBundleAsset::VpcConnection(_) => false,
            AssetBundleAsset::Dashboard(id) => self.dashboard(aws_account_id, id).is_some(),
            AssetBundleAsset::DataSet(id) => self
                .data_sets
                .contains_key(&(aws_account_id.to_string(), id.clone())),
            AssetBundleAsset::DataSource(id) => self
                .data_sources
                .contains_key(&(aws_account_id.to_string(), id.clone())),
            AssetBundleAsset::Folder(id) => self.folder(aws_account_id, id).is_some(),
            AssetBundleAsset::RefreshSchedule {
                data_set_id,
                schedule_id,
            } => self
                .refresh_schedule(aws_account_id, data_set_id, schedule_id)
                .is_some(),
            AssetBundleAsset::Theme(id) => self
                .themes
                .contains_key(&(aws_account_id.to_string(), id.clone())),
        }
    }

    /// The ARNs the asset `asset` depends on: the resources an export that was asked for
    /// its dependencies has to carry beside it, so an import of the bundle has what the
    /// asset reads.
    ///
    /// Each dependency is read off the stored asset rather than from a list kept beside it:
    /// a dashboard reads the data sets its definition declares and the theme it was given,
    /// a data set reads the data sources its physical tables name, and a refresh schedule
    /// belongs to the data set it refreshes. A theme, a folder and a data source depend on
    /// nothing this store holds.
    pub fn asset_bundle_dependencies(
        &self,
        region: &str,
        aws_account_id: &str,
        asset: &AssetBundleAsset,
    ) -> Vec<String> {
        match asset {
            AssetBundleAsset::Dashboard(id) => {
                let Some(record) = self.dashboard(aws_account_id, id) else {
                    return Vec::new();
                };
                let Some(version) = record.published_version() else {
                    return Vec::new();
                };
                let mut dependencies = version.data_set_arns();
                dependencies.extend(version.theme_arn.clone());
                dependencies
            }
            AssetBundleAsset::DataSet(id) => {
                let Some(record) = self
                    .data_sets
                    .get(&(aws_account_id.to_string(), id.clone()))
                else {
                    return Vec::new();
                };
                let mut table_keys: Vec<&String> = record.physical_table_map.keys().collect();
                table_keys.sort();
                table_keys
                    .into_iter()
                    .filter_map(|key| record.physical_table_map.get(key))
                    .map(|table| physical_table_data_source_arn(table).to_string())
                    .collect()
            }
            AssetBundleAsset::RefreshSchedule { data_set_id, .. } => {
                vec![data_set_arn(region, aws_account_id, data_set_id)]
            }
            AssetBundleAsset::Analysis(_)
            | AssetBundleAsset::DataSource(_)
            | AssetBundleAsset::Folder(_)
            | AssetBundleAsset::Theme(_)
            | AssetBundleAsset::VpcConnection(_) => Vec::new(),
        }
    }

    /// The ARNs of the assets the folder `folder_id` holds, and — when `recurse` — of the
    /// folders beneath it, so their own members are reached in turn.
    ///
    /// This is what `IncludeFolderMembers` asks for: `ONE_LEVEL` carries the exported
    /// folder's own members, `RECURSE` carries the subfolders as well.
    pub fn asset_bundle_folder_members(
        &self,
        aws_account_id: &str,
        folder_id: &str,
        recurse: bool,
    ) -> Vec<String> {
        let mut members: Vec<String> = self
            .folder_members_in(aws_account_id, folder_id)
            .into_iter()
            .map(|member| member.arn.clone())
            .collect();
        if !recurse {
            return members;
        }
        let Some(folder) = self.folder(aws_account_id, folder_id) else {
            return members;
        };
        let mut subfolders: Vec<&FolderRecord> = self
            .folders
            .iter()
            .filter(|((account, _), record)| {
                account == aws_account_id && record.ancestor_arns.contains(&folder.arn)
            })
            .map(|(_, record)| record)
            .collect();
        subfolders.sort_by(|left, right| left.folder_id.cmp(&right.folder_id));
        members.extend(subfolders.into_iter().map(|record| record.arn.clone()));
        members
    }

    /// The ARNs of the folders `asset_arn` is a member of, ordered by folder id — what
    /// `IncludeFolderMemberships` asks an exported asset to carry.
    ///
    /// A membership is held under the folder that holds it and names the member by its own
    /// ARN, so the folders an asset belongs to are the memberships whose member ARN is that
    /// asset's.
    pub fn asset_bundle_folder_memberships(
        &self,
        aws_account_id: &str,
        asset_arn: &str,
    ) -> Vec<String> {
        let mut folder_ids: Vec<&String> = self
            .folder_members
            .iter()
            .filter(|((account, _, _, _), record)| {
                account == aws_account_id && record.arn == asset_arn
            })
            .map(|((_, folder_id, _, _), _)| folder_id)
            .collect();
        folder_ids.sort();
        folder_ids.dedup();
        folder_ids
            .into_iter()
            .filter_map(|folder_id| self.folder(aws_account_id, folder_id))
            .map(|record| record.arn.clone())
            .collect()
    }

    /// Every asset one job exports, in the order the bundle carries them, and the ARNs it
    /// could not resolve.
    ///
    /// The request's own ARNs come first, each followed by what it pulled in: its
    /// dependencies when the job asked for them, and the members of a folder when it asked
    /// for those. An ARN already reached is not reached twice, so a diamond of dependencies
    /// is exported once; an ARN that resolves to no asset of the account is an error of the
    /// job rather than a refusal of the call that started it, which is why a job can finish
    /// FAILED. The expansion stops at [`MAX_ASSET_BUNDLE_RESOURCES`], reporting that as an
    /// error of its own, so one job's work is bounded however deep the graph is.
    pub fn asset_bundle_selection(
        &self,
        plan: &AssetBundleExportPlan<'_>,
    ) -> (
        Vec<(String, AssetBundleAsset)>,
        Vec<AssetBundleExportJobError>,
    ) {
        let recurse = plan.include_folder_members == INCLUDE_FOLDER_MEMBERS_RECURSE;
        let include_members = recurse
            || plan.include_folder_members == INCLUDE_FOLDER_MEMBERS_ONE_LEVEL;

        let mut selected: Vec<(String, AssetBundleAsset)> = Vec::new();
        let mut errors: Vec<AssetBundleExportJobError> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut pending: VecDeque<String> = plan.resource_arns.iter().cloned().collect();

        while let Some(arn) = pending.pop_front() {
            if !seen.insert(arn.clone()) {
                continue;
            }
            // An ARN that addresses no kind of asset, and one that addresses an asset this
            // account does not hold, are the same thing to a job: nothing it can export.
            let asset = match asset_bundle_asset(plan.region, plan.aws_account_id, &arn) {
                Some(asset) if self.holds_asset_bundle_asset(plan.aws_account_id, &asset) => asset,
                unresolved => {
                    errors.push(asset_bundle_not_found_error(&arn, unresolved.as_ref()));
                    continue;
                }
            };
            if selected.len() >= MAX_ASSET_BUNDLE_RESOURCES {
                errors.push(AssetBundleExportJobError {
                    arn: Some(arn),
                    r#type: Some(ASSET_BUNDLE_EXPORT_ERROR_LIMIT_EXCEEDED.to_string()),
                    message: Some(format!(
                        "An Asset Bundle export job exports at most \
                         {MAX_ASSET_BUNDLE_RESOURCES} resources"
                    )),
                });
                break;
            }
            if plan.include_all_dependencies {
                pending.extend(self.asset_bundle_dependencies(
                    plan.region,
                    plan.aws_account_id,
                    &asset,
                ));
            }
            if include_members {
                if let AssetBundleAsset::Folder(folder_id) = &asset {
                    pending.extend(self.asset_bundle_folder_members(
                        plan.aws_account_id,
                        folder_id,
                        recurse,
                    ));
                }
            }
            selected.push((arn, asset));
        }

        (selected, errors)
    }
}
