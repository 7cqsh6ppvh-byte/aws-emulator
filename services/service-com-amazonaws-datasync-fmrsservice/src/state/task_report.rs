// SPDX-License-Identifier: CC0-1.0

//! The task report a run writes when it ENDS.
//!
//! A task report is a file DataSync uploads to the Amazon S3 bucket a run's
//! `TaskReportConfig` names, describing the transfer that run made. Writing it is work the
//! clock owed at the instant the run ended, so it is materialised by the same pass that
//! walks a run's phases ([`super::transfer::advance_transfers`]) and through the same
//! in-process seam: the report an observer of a run is told about is an object this
//! emulator's own object store really holds, under the prefix the configuration asked for.
//!
//! A run that was STOPPED made no complete transfer, so there is nothing for a report to
//! describe: no report is written for it, and every observer of it reads that no complete
//! report could be made (`ReportResult`).

use std::time::{Instant, SystemTime};

use ::smithy_server_runtime::EmbeddedEmulator;

use super::{ComAmazonawsDatasyncFmrsserviceState, PhaseStatus, TaskExecution, DEFAULT_REGION};

/// The suffix the object holding a run's report summary is keyed with: the report is named
/// for the run it describes.
const SUMMARY_SUFFIX: &str = ".summary.json";

/// The `OutputType` whose report carries the whole of what the run did, rather than only
/// the summary: "`STANDARD`: Provides complete details about your task, including a full
/// list of files, objects, and directories that were transferred, skipped, verified, and
/// more" (`TaskReportConfig$OutputType`).
const OUTPUT_TYPE_STANDARD: &str = "STANDARD";

/// One report that is due to be written, with everything the write needs read out of the
/// store under one lock.
#[derive(Debug)]
pub struct DueReport {
    execution_arn: String,
    /// The Region the hop into the object store is addressed to: the one this run's task
    /// ARN carries, like every other hop a run makes.
    region: String,
    /// Where the report goes and what it says — `None` for a run with no complete transfer
    /// to describe, which is a report that cannot be made rather than one to write.
    target: Option<ReportTarget>,
}

/// The object a report is written as.
#[derive(Debug)]
struct ReportTarget {
    bucket: String,
    key: String,
    body: String,
}

/// Write every task report the clock has already made due at `now`, and record what each
/// one established.
///
/// One report per pass of the loop, and a report is written only once: the outcome is
/// recorded against the run, so the next pass no longer finds it due however many callers
/// are advancing the same run.
pub async fn settle_task_reports<Eng: Send + Sync + 'static>(
    engine: &Eng,
    callback: &EmbeddedEmulator,
    now: Instant,
) {
    let Some(state) = super::service_state(engine) else {
        return;
    };
    loop {
        let next = {
            let mut store = state.lock();
            store.advance_clock(now);
            store.next_due_report()
        };
        let Some(due) = next else { return };
        let outcome = match &due.target {
            Some(target) => write_report(callback, &due.region, target).await,
            None => PhaseStatus::Error,
        };
        state.lock().record_report(&due.execution_arn, outcome);
    }
}

/// Put the report object into the object store, and report whether it is now there.
///
/// A write the object store did not accept — a bucket it does not hold, an emulator with
/// no object store at all — leaves no report behind, so the run reports that no complete
/// report could be made rather than claiming one that nothing holds.
async fn write_report(
    callback: &EmbeddedEmulator,
    region: &str,
    target: &ReportTarget,
) -> PhaseStatus {
    let written = ::service_common::s3_client::s3_client(callback, region)
        .put_object()
        .bucket(&target.bucket)
        .key(&target.key)
        .body(::aws_sdk_s3::primitives::ByteStream::from(
            target.body.clone().into_bytes(),
        ))
        .send()
        .await;
    if written.is_ok() {
        PhaseStatus::Success
    } else {
        PhaseStatus::Error
    }
}

impl ComAmazonawsDatasyncFmrsserviceState {
    /// The next report that is due: one a run configured for a report owes because it has
    /// ENDED and its report has not been settled yet.
    fn next_due_report(&self) -> Option<DueReport> {
        let execution = self.task_executions.values().find(|execution| {
            execution.task_report_config.is_some()
                && execution.report_outcome.is_none()
                && execution.status.is_terminal()
        })?;
        let region = ::service_common::arn::region_of(&execution.task_arn, "datasync")
            .unwrap_or(DEFAULT_REGION)
            .to_string();
        Some(DueReport {
            execution_arn: execution.arn.clone(),
            region,
            target: report_target(execution),
        })
    }

    /// Record what a run's report established, so no later pass writes it again.
    fn record_report(&mut self, execution_arn: &str, outcome: PhaseStatus) {
        if let Some(execution) = self.task_executions.get_mut(execution_arn) {
            execution.report_outcome = Some(outcome);
        }
    }
}

/// Where this run's report goes and what it says, for a run that has a report to write.
///
/// `None` where there is no report to make: a run a caller stopped part way through, and a
/// configuration whose destination names no plain Amazon S3 bucket this emulator could
/// write to.
fn report_target(execution: &TaskExecution) -> Option<ReportTarget> {
    if execution.cancellation.is_some() {
        return None;
    }
    let destination = execution
        .task_report_config
        .as_ref()?
        .destination
        .as_ref()?
        .s3
        .as_ref()?;
    let bucket = super::s3_plain_bucket_name(&destination.s3_bucket_arn)?.to_string();
    let prefix = destination
        .subdirectory
        .as_deref()
        .unwrap_or_default()
        .trim_matches('/');
    let id = super::resource_id(&execution.arn);
    let task = super::resource_id(&execution.task_arn);
    let key = if prefix.is_empty() {
        format!("{task}/{id}/{id}{SUMMARY_SUFFIX}")
    } else {
        format!("{prefix}/{task}/{id}/{id}{SUMMARY_SUFFIX}")
    };
    Some(ReportTarget {
        bucket,
        key,
        body: summary(execution),
    })
}

/// The report's own content: what this run did, as the run itself recorded it.
///
/// Every value here is read off the run — the status it ended in, when it ran, what each
/// phase established and the counters its phases filled — so the report describes the
/// transfer rather than restating the request. A `STANDARD` report is asked for the whole
/// of what the run did, which is what the per-phase outcomes carry; a summary report
/// carries the counters alone.
fn summary(execution: &TaskExecution) -> String {
    let counters = execution.counters;
    let standard = execution
        .task_report_config
        .as_ref()
        .and_then(|config| config.output_type.as_deref())
        == Some(OUTPUT_TYPE_STANDARD);
    let mut report = ::serde_json::json!({
        "TaskExecutionArn": execution.arn,
        "TaskArn": execution.task_arn,
        "TaskMode": execution.task_mode,
        "Status": execution.status.as_str(),
        "StartTime": epoch_seconds(execution.start_time),
        "EndTime": execution.end_time.map(epoch_seconds),
        "FilesTransferred": counters.files_transferred,
        "FilesVerified": counters.files_verified,
        "FilesSkipped": counters.files_skipped,
        "FilesDeleted": counters.files_deleted,
        "BytesTransferred": counters.bytes_transferred,
        "BytesWritten": counters.bytes_written,
    });
    if standard {
        report["Phases"] = ::serde_json::json!({
            "Prepare": execution.progress.phases[0].as_str(),
            "Transfer": execution.progress.phases[1].as_str(),
            "Verify": execution.progress.phases[2].as_str(),
        });
        report["ErrorCode"] = ::serde_json::json!(execution.progress.error_code);
        report["ErrorDetail"] = ::serde_json::json!(execution.progress.error_detail);
    }
    report.to_string()
}

/// A moment as the whole seconds since the epoch a report states a time in.
fn epoch_seconds(at: SystemTime) -> i64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}
