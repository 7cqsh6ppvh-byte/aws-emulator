// SPDX-License-Identifier: CC0-1.0

//! The metrics export TASK: what `StartMetricsExport` starts, what it leaves in an
//! Amazon S3 bucket, and what `DescribeMetricsExport` reports about it.
//!
//! "Initiates the export task of metrics" (`StartMetricsExport`), and what the task
//! produces is an OBJECT: the export is reported by a location in the object store
//! ("Specifies the name of the Amazon S3 bucket where the exported metrics is
//! stored", `DescribeMetricsExportResponse$exportLocation`). So the metrics are
//! written where objects live — Amazon S3 is the service that owns buckets and
//! objects, so this module asks it rather than recording here a location the object
//! store would not answer for.
//!
//! Amazon S3 is reached the way the rest of this crate reaches another emulated
//! service ([`super::mapped_resources`]): the AWS SDK driven over the operation
//! callback's in-process transport
//! ([`smithy_server_runtime::OperationContext::callback`]), through the ONE
//! construction of that client this tree keeps (`service_common::s3_client`), so no
//! socket is opened, no host name is resolved and nothing leaves this process. The
//! only caller-supplied value that reaches the client is the bucket NAME; the
//! signing Region is narrowed to a Region LABEL
//! ([`::service_common::arn::region_label`]) before it can reach the endpoint URL's
//! authority, and the credentials are the callback's, which sign that in-process hop
//! and never appear in a response.
//!
//! The task's STATUS is the clock's: the export is written by the call that starts
//! it — the metrics as they stand at that instant are what it exports — while the
//! task reaches its terminal status one [`METRICS_EXPORT_SPAN`] later, so a caller
//! reading the task straight after starting it still sees the non-terminal status.
//! A destination the object store would not take the export into is not reported as
//! an export: the task settles as `Failed`, carrying what went wrong in
//! `DescribeMetricsExportResponse$errorMessage`, which is the channel the model
//! offers for a task that ran and did not produce an export.

use std::time::{Duration, SystemTime};

use crate::ops::types::S3Location;

/// How long a metrics export task started by `StartMetricsExport` takes to finish.
///
/// CHOSEN, not a documented AWS duration: a real export's duration depends on how
/// much of the account's metrics it writes. It is never zero, so a caller that reads
/// the task straight after starting it still sees the non-terminal status, exactly
/// as for [`super::ASSESSMENT_SPAN`].
pub const METRICS_EXPORT_SPAN: Duration = Duration::from_secs(3);

/// The `MetricsExportStatusType` value a task that has not finished yet reports —
/// the non-terminal status `StartMetricsExport` answers with (one of
/// [`crate::ops::types::METRICS_EXPORT_STATUS_TYPE_VALUES`], the enum the model
/// gives `StartMetricsExportResponse$status`).
pub const METRICS_EXPORT_STATUS_PENDING: &str = "Pending";

/// The `MetricsExportStatusType` value a finished task whose metrics ARE in the
/// bucket reports — the terminal status a read finds once [`METRICS_EXPORT_SPAN`]
/// has elapsed.
pub const METRICS_EXPORT_STATUS_SUCCESS: &str = "Success";

/// The `MetricsExportStatusType` value a finished task that produced no export
/// reports, with [`MetricsExportRecord::error_message_at`] saying why.
pub const METRICS_EXPORT_STATUS_FAILED: &str = "Failed";

/// The most metrics export tasks this emulator remembers.
///
/// A MEMORY BOUND, not an AWS quota: `StartMetricsExport` is reachable by any caller
/// and records one task per call, so without a ceiling an export loop grows the
/// process until the host is out of memory. Past it `StartMetricsExport` answers its
/// own modelled `ServiceQuotaExceededException` (HTTP 402) — the channel AWS uses
/// when a request cannot be carried out because a limit is reached.
pub const MAX_METRICS_EXPORTS: usize = 100;

/// The media type of the exported document; see [`exported_metrics_document`].
const EXPORTED_METRICS_MEDIA_TYPE: &str = "text/csv";

/// One metrics export task.
///
/// The STATUS is not stored: it is derived from the clock in
/// [`Self::status_at`], so a read never has to write to move a task on and two
/// readers at the same instant cannot disagree about it.
#[derive(Debug, Clone)]
pub struct MetricsExportRecord {
    /// The server-generated `metricsExportId` this task is addressed by — minted by
    /// [`mint_metrics_export_id`], never derived from the request.
    pub metrics_export_id: String,
    /// The bucket the export was written into: the one the request named, or the
    /// service's own ([`service_managed_bucket`]) for a request that named none.
    pub bucket: String,
    /// The key prefix under which this task's exported metrics live in that bucket —
    /// what `exportLocation` reports beside the bucket.
    pub prefix: String,
    /// When this task finishes: the instant the clock owes its move from the
    /// non-terminal status to the terminal one, whether or not anybody asks.
    pub completes_at: SystemTime,
    /// Why the object store took no export, for a task that produced none — `None`
    /// for a task whose metrics really are in the bucket.
    pub failure: Option<String>,
}

impl MetricsExportRecord {
    /// A task started at `now`, finishing one [`METRICS_EXPORT_SPAN`] later, that
    /// wrote its metrics under `prefix` of `bucket` — or did not, which `failure`
    /// states.
    #[must_use]
    pub fn started_at(
        metrics_export_id: String,
        bucket: String,
        prefix: String,
        now: SystemTime,
        failure: Option<String>,
    ) -> Self {
        Self {
            metrics_export_id,
            bucket,
            prefix,
            completes_at: now + METRICS_EXPORT_SPAN,
            failure,
        }
    }

    /// This task's `MetricsExportStatusType` at `now`:
    /// [`METRICS_EXPORT_STATUS_PENDING`] until the clock reaches
    /// [`Self::completes_at`], and then the terminal status the task earned —
    /// [`METRICS_EXPORT_STATUS_SUCCESS`] for an export the object store took,
    /// [`METRICS_EXPORT_STATUS_FAILED`] for one it did not.
    #[must_use]
    pub fn status_at(&self, now: SystemTime) -> &'static str {
        if now < self.completes_at {
            METRICS_EXPORT_STATUS_PENDING
        } else if self.failure.is_some() {
            METRICS_EXPORT_STATUS_FAILED
        } else {
            METRICS_EXPORT_STATUS_SUCCESS
        }
    }

    /// Where this task's metrics are, for a task that has an export to point at.
    ///
    /// A task that produced none points nowhere: reporting a location holding no
    /// object would tell a caller its metrics are somewhere they are not.
    #[must_use]
    pub fn export_location(&self) -> Option<S3Location> {
        self.failure.is_none().then(|| S3Location {
            bucket: Some(self.bucket.clone()),
            prefix: Some(self.prefix.clone()),
        })
    }

    /// What went wrong, once the task has reached its terminal status — the task is
    /// still running until then, so there is nothing to report about how it ended.
    #[must_use]
    pub fn error_message_at(&self, now: SystemTime) -> Option<String> {
        if self.status_at(now) == METRICS_EXPORT_STATUS_FAILED {
            self.failure.clone()
        } else {
            None
        }
    }

    /// Whether this task is the one `bucket_name` asks for — the idempotency check:
    /// a replayed token with the same destination answers the first task, a replayed
    /// token with a different one is a conflict.
    #[must_use]
    pub fn exports_into(&self, bucket_name: Option<&str>, region: &str) -> bool {
        self.bucket == destination_bucket(bucket_name, region)
    }
}

impl super::ComAmazonawsResiliencehubAwsresiliencehubState {
    /// Remember `record` as a started metrics export task. The caller has already
    /// established that the store is under [`MAX_METRICS_EXPORTS`].
    pub fn record_metrics_export(&mut self, record: MetricsExportRecord) {
        self.metrics_exports
            .insert(record.metrics_export_id.clone(), record);
    }

    /// The metrics export task `metrics_export_id` addresses, while it is
    /// remembered.
    #[must_use]
    pub fn metrics_export(&self, metrics_export_id: &str) -> Option<&MetricsExportRecord> {
        self.metrics_exports.get(metrics_export_id)
    }

    /// The same task, for writing.
    pub fn metrics_export_mut(
        &mut self,
        metrics_export_id: &str,
    ) -> Option<&mut MetricsExportRecord> {
        self.metrics_exports.get_mut(metrics_export_id)
    }

    /// How many metrics export tasks are remembered — what [`MAX_METRICS_EXPORTS`]
    /// bounds.
    #[must_use]
    pub fn metrics_export_count(&self) -> usize {
        self.metrics_exports.len()
    }
}

/// The handle one metrics export task is addressed by, minted when that task is
/// STARTED.
///
/// A task is not a resource: it carries no ARN, and the model constrains the members
/// that carry it (`StartMetricsExportResponse$metricsExportId` and
/// `DescribeMetricsExportRequest$metricsExportId` both target `String255`) by LENGTH
/// alone. So this is a HANDLE, and what it has to be is opaque: a fresh version-4
/// UUID from the operating system's random source, carrying nothing the request
/// supplied, no minting instant and no ordering a client could read another task's
/// handle out of, and unique — 122 random bits — within a run and across a restart.
#[must_use]
pub fn mint_metrics_export_id() -> String {
    ::uuid::Uuid::new_v4().hyphenated().to_string()
}

/// The bucket a request's export goes into: the one it named, and the service's own
/// for a request that named none ("(Optional) Specifies the name of the Amazon
/// Simple Storage Service bucket where the exported metrics will be stored",
/// `StartMetricsExportRequest$bucketName`).
#[must_use]
pub fn destination_bucket(bucket_name: Option<&str>, region: &str) -> String {
    bucket_name.map_or_else(
        || service_managed_bucket(region),
        |bucket| bucket.to_string(),
    )
}

/// The bucket this service exports into when the request names none: one of its own,
/// per account and Region.
///
/// The NAME is chosen here — the model documents none — and it is built from values
/// no request supplies, so every caller of an account's exports lands in the same
/// bucket and no caller can steer the destination by omitting the member. It
/// satisfies Amazon S3's bucket naming rules (lower case, digits and hyphens, well
/// under 63 characters), because the object store this service writes through holds
/// it to them.
#[must_use]
pub fn service_managed_bucket(region: &str) -> String {
    format!(
        "aws-resilience-hub-metrics-{}-{region}",
        ::engine::emulator_account_id()
    )
}

/// The key PREFIX one task's exported metrics live under, inside the destination
/// bucket: derived from the task's own handle, so two exports into one bucket cannot
/// overwrite each other and the location a task reports addresses that task's
/// metrics alone.
#[must_use]
pub fn exported_metrics_prefix(metrics_export_id: &str) -> String {
    format!("metrics/{metrics_export_id}")
}

/// The key of the one object a task writes under its prefix.
#[must_use]
pub fn exported_metrics_key(prefix: &str) -> String {
    format!("{prefix}/metrics.csv")
}

/// The columns of the exported metrics document, each named after the model member
/// whose value it carries (`AppAssessment` and `App`, `smithy_query query="shape"
/// shape="AppAssessment,App"`).
pub const EXPORTED_METRICS_COLUMNS: &[&str] = &[
    "appArn",
    "appName",
    "appVersion",
    "assessmentArn",
    "assessmentName",
    "assessmentStatus",
    "complianceStatus",
    "resiliencyScore",
    "driftStatus",
];

/// The metrics of this account as the export writes them: a TABLE, which is the
/// shape this service's metrics surface has (`ListMetrics` answers `rows`, a list of
/// string rows, over the fields of a data source), rendered as a comma-separated
/// document by the maintained `csv` crate rather than by a hand-rolled quoter.
///
/// What it holds is read from this service's own state: one row per application
/// assessment the store holds, as that assessment stands at `now`, under a header
/// row naming the columns ([`EXPORTED_METRICS_COLUMNS`]). An application that has
/// not been assessed contributes no row — there is nothing measured about it yet —
/// and the rows are ordered by application name and then by assessment ARN, so one
/// state always exports one document.
#[must_use]
pub fn exported_metrics_document(
    store: &super::ComAmazonawsResiliencehubAwsresiliencehubState,
    now: SystemTime,
) -> String {
    let mut rows: Vec<(String, String, Vec<String>)> = store
        .assessments_at(None, now)
        .into_iter()
        .map(|assessment| {
            let app_arn = assessment.app_arn.clone().unwrap_or_default();
            let app_name = store
                .apps
                .get(&app_arn)
                .map(|app| app.name.clone())
                .unwrap_or_default();
            let record = vec![
                app_arn,
                app_name.clone(),
                assessment.app_version.clone().unwrap_or_default(),
                assessment.assessment_arn.clone(),
                assessment.assessment_name.clone().unwrap_or_default(),
                assessment.assessment_status.clone(),
                assessment.compliance_status.clone().unwrap_or_default(),
                assessment
                    .resiliency_score
                    .as_ref()
                    .map(|score| score.score.to_string())
                    .unwrap_or_default(),
                assessment.drift_status.clone().unwrap_or_default(),
            ];
            // The ordering keys travel BESIDE the record rather than being read back
            // out of it by position, so the order cannot drift with the columns.
            (app_name, assessment.assessment_arn, record)
        })
        .collect();
    rows.sort_by(|left, right| (&left.0, &left.1).cmp(&(&right.0, &right.1)));

    let mut writer = ::csv::Writer::from_writer(Vec::new());
    // Every record below is a row of owned strings, so the only way these writes can
    // fail is the in-memory sink failing to grow, and the document is then empty
    // rather than half a table.
    let written = writer
        .write_record(EXPORTED_METRICS_COLUMNS)
        .and_then(|()| {
            rows.iter()
                .try_for_each(|(_, _, record)| writer.write_record(record.iter()))
        })
        .and_then(|()| writer.flush().map_err(::csv::Error::from));
    if written.is_err() {
        return String::new();
    }
    writer
        .into_inner()
        .map(|document| String::from_utf8_lossy(&document).into_owned())
        .unwrap_or_default()
}

/// Write `document` as the exported metrics of the task whose prefix is `prefix`,
/// into `bucket` of the account's object store.
///
/// `region` is the request's own signing Region, which is where the export is
/// written. Answers `Ok` only when the object store TOOK the object, so a task
/// reports an export exactly when there is one to find; the `Err` is the sentence
/// `DescribeMetricsExport` then reports as that task's `errorMessage`.
///
/// `service_managed` says whether `bucket` is this service's own
/// ([`service_managed_bucket`]) rather than one the caller named: the service's own
/// bucket is created by the service when it is not there yet, while a bucket the
/// caller named is the caller's to create — an export into a bucket that does not
/// exist fails, rather than conjuring a bucket in the caller's account.
///
/// Call it with NO state guard held — it awaits.
pub async fn write_exported_metrics(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    bucket: &str,
    service_managed: bool,
    prefix: &str,
    document: String,
) -> Result<(), String> {
    // A Region that is not a Region LABEL would re-point the authority of the
    // endpoint URL the client below addresses, so nothing is written for it.
    let Some(region) = ::service_common::arn::region_label(region) else {
        return Err(not_written_message(bucket));
    };
    let client = ::service_common::s3_client::s3_client(ctx.callback(), region);

    if service_managed && ::service_common::s3_client::bucket_is_absent(ctx, region, bucket).await {
        // The service's own bucket, which the service makes: outside us-east-1 a
        // create states the Region as its location constraint, and in us-east-1 it
        // states none, because that Region IS the unconstrained location and Amazon
        // S3 refuses a create that names it.
        let mut created = client.create_bucket().bucket(bucket);
        if region != super::DEFAULT_REGION {
            created = created.create_bucket_configuration(
                ::aws_sdk_s3::types::CreateBucketConfiguration::builder()
                    .location_constraint(::aws_sdk_s3::types::BucketLocationConstraint::from(
                        region,
                    ))
                    .build(),
            );
        }
        if let Err(error) = created.send().await {
            ::tracing::debug!(
                bucket = ?bucket,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "Amazon S3 did not create this service's own metrics export bucket"
            );
        }
    }

    client
        .put_object()
        .bucket(bucket)
        .key(exported_metrics_key(prefix))
        .content_type(EXPORTED_METRICS_MEDIA_TYPE)
        .body(::aws_sdk_s3::primitives::ByteStream::from(
            document.into_bytes(),
        ))
        .send()
        .await
        .map_err(|error| {
            // The caller's own value is rendered in its escaped `Debug` form, so a
            // bucket name carrying a newline cannot forge a log line.
            ::tracing::debug!(
                bucket = ?bucket,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "Amazon S3 did not take the exported metrics"
            );
            not_written_message(bucket)
        })?;
    Ok(())
}

/// What a failed task reports as its `errorMessage`: the export was not written,
/// naming the bucket it was to go into and what has to hold for a write there to
/// succeed.
#[must_use]
pub fn not_written_message(bucket: &str) -> String {
    format!(
        "Failed to export the metrics to Amazon S3 bucket {bucket}. Check that the bucket exists \
         and that AWS Resilience Hub is allowed to write to it."
    )
}

/// The 404 message for a `metricsExportId` this service never minted, or has
/// forgotten: Resilience Hub states that the handle is not one of its own and names
/// it.
#[must_use]
pub fn metrics_export_not_found_message(metrics_export_id: &str) -> String {
    format!("Invalid metricsExportId {metrics_export_id}")
}

/// The `resourceType` a metrics export refusal names: the task, as the model's own
/// operation names it.
pub const METRICS_EXPORT_RESOURCE_TYPE: &str = "MetricsExport";
