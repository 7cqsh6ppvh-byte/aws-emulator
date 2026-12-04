// SPDX-License-Identifier: CC0-1.0

//! The task report a run writes when it ENDS.
//!
//! A task report is a file DataSync uploads to the Amazon S3 bucket a run's
//! `TaskReportConfig` names, describing the transfer that run made. Writing it is work the
//! clock owed at the instant the run ended, so it is materialised by the same pass that
//! walks a run's phases ([`super::transfer::advance_transfers`]) and through the same
//! in-process seam: the report an observer of a run is told about is an object this
//! emulator's own object store really holds, under the key the report layout puts it at
//! inside the prefix the configuration asked for.
//!
//! A report object is keyed below a segment naming the report's TYPE, so a client finds
//! each kind of report under its own prefix of the destination: the summary report every
//! configured run publishes goes under [`SUMMARY_REPORTS_SEGMENT`]. The per-file listings a
//! `STANDARD` report adds alongside it are not retained by the transfer component, so this
//! emulator publishes no detailed report object and claims none.
//!
//! A run that was STOPPED made no complete transfer, so there is nothing for a report to
//! describe: no report is written for it, and every observer of it reads that no report was
//! generated at all ([`ReportOutcome::no_reports_generated`]).

use std::time::{Instant, SystemTime};

use ::smithy_server_runtime::EmbeddedEmulator;

use super::{ComAmazonawsDatasyncFmrsserviceState, PhaseStatus, Task, TaskExecution, DEFAULT_REGION};

/// The suffix the object holding a run's report summary is keyed with: the report is named
/// for the run it describes.
const SUMMARY_SUFFIX: &str = ".summary.json";

/// The key segment a SUMMARY report is published under, inside the subdirectory the report
/// destination names.
///
/// A report destination holds reports of more than one type, so each type takes a segment
/// of its own below the subdirectory and a client reaches a run's summary report by
/// listing or getting that segment; the detailed per-file listings take the segment beside
/// it.
pub const SUMMARY_REPORTS_SEGMENT: &str = "Summary-Reports";

/// The `ReportResult.ErrorCode` a run that generated NO task report reports.
///
/// Nothing went wrong while a report was being created for such a run: the run itself
/// ended before there was a transfer to report on, so what an observer reads is that no
/// report was generated rather than a failure of the report.
pub const NO_REPORTS_GENERATED_CODE: &str = "TaskReportNoReportsGenerated";

/// The `ReportResult.ErrorDetail` reported beside [`NO_REPORTS_GENERATED_CODE`].
pub const NO_REPORTS_GENERATED_DETAIL: &str =
    "Execution error occurred prior to generating any task reports";

/// What a run's task report came to, as `ReportResult` reports it.
///
/// One record per run, written once the clock has made the report due, so every observer of
/// the run reads the same outcome: the status, and the error that outcome carries when no
/// report was generated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportOutcome {
    /// `ReportResult.Status`, one of the modelled `PhaseStatus` values.
    pub status: PhaseStatus,
    /// `ReportResult.ErrorCode`, for an outcome that has one.
    pub error_code: Option<&'static str>,
    /// `ReportResult.ErrorDetail`, which describes that error.
    pub error_detail: Option<&'static str>,
}

impl ReportOutcome {
    /// The report was written: the object store holds it, so the report of this run is
    /// complete and nothing is left to describe.
    pub fn written() -> Self {
        Self {
            status: PhaseStatus::Success,
            error_code: None,
            error_detail: None,
        }
    }

    /// No report was generated for this run at all: it ended before there was a complete
    /// transfer to report on, so nothing of a report was ever begun.
    pub fn no_reports_generated() -> Self {
        Self {
            status: PhaseStatus::Error,
            error_code: Some(NO_REPORTS_GENERATED_CODE),
            error_detail: Some(NO_REPORTS_GENERATED_DETAIL),
        }
    }

    /// The report was made but the destination did not take it, so no complete report exists.
    ///
    /// A different outcome from [`Self::no_reports_generated`]: the run DID have a transfer to
    /// report on and a report was built for it, and what failed is the write into the
    /// destination the configuration named. Neither this service's model nor any response
    /// preserved in this repository carries the discriminator DataSync reports for that class,
    /// so the status is the whole of what this outcome states rather than a code borrowed from
    /// another one.
    pub fn undelivered() -> Self {
        Self {
            status: PhaseStatus::Error,
            error_code: None,
            error_detail: None,
        }
    }
}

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
        // Two outcomes a run with no complete report ends in, and they are not the same thing:
        // a run with nothing to report generated no report at all, while a report the
        // destination would not take was generated and could not be delivered.
        let outcome = match &due.target {
            None => ReportOutcome::no_reports_generated(),
            Some(target) => {
                if write_report(callback, &due.region, target).await {
                    ReportOutcome::written()
                } else {
                    ReportOutcome::undelivered()
                }
            }
        };
        state.lock().record_report(&due.execution_arn, outcome);
    }
}

/// Put the report object into the object store, and report whether it is now there.
///
/// A write the object store did not accept — a bucket it does not hold, an emulator with
/// no object store at all — leaves no report behind, so the run reports a report that could
/// not be delivered rather than claiming one that nothing holds.
async fn write_report(callback: &EmbeddedEmulator, region: &str, target: &ReportTarget) -> bool {
    ::service_common::s3_client::s3_client(callback, region)
        .put_object()
        .bucket(&target.bucket)
        .key(&target.key)
        .body(::aws_sdk_s3::primitives::ByteStream::from(
            target.body.clone().into_bytes(),
        ))
        .send()
        .await
        .is_ok()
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
            target: report_target(execution, self.tasks.get(&execution.task_arn)),
        })
    }

    /// Record what a run's report established, so no later pass writes it again.
    fn record_report(&mut self, execution_arn: &str, outcome: ReportOutcome) {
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
fn report_target(execution: &TaskExecution, task: Option<&Task>) -> Option<ReportTarget> {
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
    Some(ReportTarget {
        bucket,
        key: summary_key(prefix, execution),
        body: summary(execution, task),
    })
}

/// The key the summary report of `execution` is published under, below `prefix` — the
/// subdirectory the destination named, which is empty for a destination that named none.
///
/// The report-type segment comes first below the subdirectory, then the task and the run
/// the report describes, so every report of one run sits together under the segment of its
/// own type.
fn summary_key(prefix: &str, execution: &TaskExecution) -> String {
    let id = super::resource_id(&execution.arn);
    let task = super::resource_id(&execution.task_arn);
    let mut key = String::new();
    for segment in [prefix, SUMMARY_REPORTS_SEGMENT, task, id] {
        if segment.is_empty() {
            continue;
        }
        if !key.is_empty() {
            key.push('/');
        }
        key.push_str(segment);
    }
    format!("{key}/{id}{SUMMARY_SUFFIX}")
}

/// The report's own content: what this run did, as the run itself recorded it.
///
/// Every value here is read off the run and the task it belongs to — the account that holds
/// it, the two locations it copied between, the status it ended in, when it ran, what each
/// phase established and the counters its phases filled — so the report describes the
/// transfer rather than restating the request.
fn summary(execution: &TaskExecution, task: Option<&Task>) -> String {
    let counters = execution.counters;
    let location_id = |arn: &str| ::serde_json::json!({ "LocationId": super::resource_id(arn) });
    ::serde_json::json!({
        "AccountId": account_of(&execution.arn),
        "TaskId": super::resource_id(&execution.task_arn),
        "TaskExecutionId": super::resource_id(&execution.arn),
        "TaskMode": execution.task_mode,
        "OverallStatus": execution.status.as_str(),
        "StartTime": epoch_seconds(execution.start_time),
        "EndTime": execution.end_time.map(epoch_seconds),
        "SourceLocation": task.map(|task| location_id(&task.source_location_arn)),
        "DestinationLocation": task.map(|task| location_id(&task.destination_location_arn)),
        "Result": {
            "FilesTransferred": counters.files_transferred,
            "BytesTransferred": counters.bytes_transferred,
            "BytesWritten": counters.bytes_written,
            "FilesVerified": counters.files_verified,
            "FilesSkipped": counters.files_skipped,
            "FilesDeleted": counters.files_deleted,
            "PrepareStatus": execution.progress.phases[0].as_str(),
            "TransferStatus": execution.progress.phases[1].as_str(),
            "VerifyStatus": execution.progress.phases[2].as_str(),
            "ErrorCode": execution.progress.error_code,
            "ErrorDetail": execution.progress.error_detail,
        },
        "Filters": {
            "Includes": filter_rules(&execution.includes),
            "Excludes": filter_rules(&execution.excludes),
        },
    })
    .to_string()
}

/// The filter rules a run applied, as the report states each one.
fn filter_rules(rules: &[crate::ops::types::FilterRule]) -> ::serde_json::Value {
    ::serde_json::Value::Array(
        rules
            .iter()
            .map(|rule| {
                ::serde_json::json!({
                    "FilterType": rule.filter_type,
                    "Value": rule.value,
                })
            })
            .collect(),
    )
}

/// The account that holds the resource `arn` names, which is the account the report is
/// written for.
fn account_of(arn: &str) -> String {
    ::service_common::arn::parse(arn)
        .map(|parsed| parsed.account.to_string())
        .unwrap_or_else(|| ::engine::emulator_account_id().to_string())
}

/// A moment as the whole seconds since the epoch a report states a time in.
fn epoch_seconds(at: SystemTime) -> i64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}
