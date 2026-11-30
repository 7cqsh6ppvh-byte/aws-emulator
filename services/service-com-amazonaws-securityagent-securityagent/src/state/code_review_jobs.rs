// SPDX-License-Identifier: CC0-1.0

//! The code review JOBS started from a stored code review: each "an execution instance
//! of a code review" that "progresses through preflight, static analysis, and finalizing
//! steps" (source: the `CodeReviewJob` shape doc).
//!
//! One concern, one module: the record a start writes, the projection every code review
//! job response is answered from, the form the job's id takes, how many one code review
//! may hold, and the one clock-owed transition a job's status follows. Every operation of
//! a code review job — the start, the batch read, and the stop and listing paths
//! implemented after them — reads and writes THIS record, so none of them keeps a second
//! copy of a job.
//!
//! Unlike the code review it runs ([`super::CodeReviewRecord`]), a job is not a
//! configuration: it is reported in a non-terminal status while it runs and is owed a
//! terminal one by the clock ([`super::JOB_SETTLE_AFTER`]), so the instant that outcome
//! falls due is stored on the record and materialised by the next call that reads it,
//! never slept on.
//!
//! The members this emulator leaves absent on every projection are the RESULTS of the
//! analysis: the overview, the steps, the execution context and the error information.
//! Nothing analyses the configured source here, so reporting any of them would be
//! reporting an outcome no work produced.

use std::time::SystemTime;

use crate::ops::types::{
    CloudWatchLog, CodeReviewJob, DiffSource, DocumentInfo, IntegratedRepository,
    ReportDestination, SourceCodeRepository,
};

use super::{timestamp, JOB_SETTLE_AFTER, JOB_STATUS_COMPLETED, JOB_STATUS_IN_PROGRESS};

/// The prefix every `codeReviewJobId` this service hands out carries; see
/// [`super::CODE_REVIEW_ID_PREFIX`] for why the form is this one. Distinct from the code
/// review's own prefix, so a client can tell a job's id from the id of the code review it
/// runs.
pub const CODE_REVIEW_JOB_ID_PREFIX: &str = "crj-";

/// The most code review jobs ONE code review holds before `StartCodeReviewJob` answers
/// the service's `ServiceQuotaExceededException`.
///
/// CHOSEN, not cited, for the same reason as
/// [`super::MAX_PENTEST_JOBS_PER_PENTEST`]: every job is a stored record carrying the
/// configuration snapshot it runs under, and a job is never removed by the start path, so
/// this bounds what repeated starts can accumulate.
pub const MAX_CODE_REVIEW_JOBS_PER_CODE_REVIEW: usize = 100;

/// One stored code review job: an execution instance of a code review, carrying the
/// configuration SNAPSHOT it runs under.
///
/// The snapshot is taken from the code review when the job starts, member for member (the
/// job's own members are the review's, with the `Assets` lists flattened — compare
/// `smithy_query(query="shape",shape="CodeReviewJob,Assets")`), so a later change to the
/// code review does not rewrite the configuration a job already started under.
///
/// A job belongs to exactly ONE agent space — every operation that names a job names the
/// space beside it — so the owning id is part of the record and a read resolves the PAIR
/// rather than the job id alone.
#[derive(Debug, Clone)]
pub struct CodeReviewJobRecord {
    pub code_review_job_id: String,
    /// The agent space the job's code review lives in.
    pub agent_space_id: String,
    /// The code review this job is an execution of.
    pub code_review_id: String,
    pub title: String,
    /// The job's `JobStatus`.
    pub status: String,
    /// What the job analyses when the start narrowed it to a diff: "the job analyzes only
    /// the changed lines instead of performing a full scan" (source: the `diffSource`
    /// member's documentation on `StartCodeReviewJobInput`). Kept on the record because it
    /// is part of the configuration this job ran under; `CodeReviewJob` carries no member
    /// for it, so no read projects it.
    pub diff_source: Option<DiffSource>,
    pub documents: Option<Vec<DocumentInfo>>,
    pub source_code: Option<Vec<SourceCodeRepository>>,
    pub integrated_repositories: Option<Vec<IntegratedRepository>>,
    pub service_role: Option<String>,
    pub log_config: Option<CloudWatchLog>,
    pub code_remediation_strategy: Option<String>,
    pub max_task_hours: Option<f64>,
    pub report_destination: Option<ReportDestination>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// When the status change the clock owes this job is due, and the `JobStatus` it
    /// settles to, or `None` when nothing is in flight. Stored rather than slept on: the
    /// next call that reads this record materialises the outcome the clock has made due.
    pub settles_at: Option<SystemTime>,
    /// See [`Self::settles_at`].
    pub settled_status: Option<String>,
}

impl CodeReviewJobRecord {
    /// A job just started from `code_review`: `IN_PROGRESS`, carrying the review's own
    /// title and a snapshot of its configuration, and owed its terminal status once the
    /// analysis span has passed.
    pub fn started(
        code_review_job_id: String,
        code_review: &super::CodeReviewRecord,
        diff_source: Option<DiffSource>,
        at: SystemTime,
    ) -> Self {
        let assets = code_review.assets.clone();
        Self {
            code_review_job_id,
            agent_space_id: code_review.agent_space_id.clone(),
            code_review_id: code_review.code_review_id.clone(),
            // A job is an execution of the code review, so it runs under the review's
            // title rather than one of its own: the model gives a start no title to
            // supply.
            title: code_review.title.clone(),
            status: JOB_STATUS_IN_PROGRESS.to_string(),
            diff_source,
            documents: assets.documents,
            source_code: assets.source_code,
            integrated_repositories: assets.integrated_repositories,
            service_role: code_review.service_role.clone(),
            log_config: code_review.log_config.clone(),
            code_remediation_strategy: code_review.code_remediation_strategy.clone(),
            max_task_hours: code_review.max_task_hours,
            report_destination: code_review.report_destination.clone(),
            created_at: at,
            // Nothing has changed the job since it was started.
            updated_at: at,
            // A job the caller started runs and then ends: the status it ends in is owed
            // by the clock from the start call, so a caller that polls the job sees it
            // reach a terminal status without anything else being asked for.
            settles_at: Some(at + JOB_SETTLE_AFTER),
            settled_status: Some(JOB_STATUS_COMPLETED.to_string()),
        }
    }

    /// Materialise the status change this record is waiting on once the clock has made it
    /// due by `now`; a record with nothing in flight, or one whose outcome is not due yet,
    /// is left exactly as it was.
    ///
    /// The record changed at the instant the outcome was DUE, not at the instant some
    /// later call happened to materialise it, so that is what `updated_at` carries.
    pub fn settle(&mut self, now: SystemTime) {
        let Some(due) = self.settles_at else {
            return;
        };
        if now < due {
            return;
        }
        if let Some(status) = self.settled_status.take() {
            self.status = status;
        }
        self.settles_at = None;
        self.updated_at = due;
    }

    /// This code review job projected onto the [`CodeReviewJob`] shape every code review
    /// job response carries: the stored record's own fields, never request input.
    ///
    /// The batch read is answered through THIS projection, so what the start left on the
    /// record — and what the clock has since made due on it — is what a later read of the
    /// store reports.
    pub fn modelled(&self) -> CodeReviewJob {
        CodeReviewJob {
            code_review_job_id: Some(self.code_review_job_id.clone()),
            code_review_id: Some(self.code_review_id.clone()),
            title: Some(self.title.clone()),
            // The results of the analysis, which nothing ran: see the module's own note.
            overview: None,
            status: Some(self.status.clone()),
            documents: self.documents.clone(),
            source_code: self.source_code.clone(),
            steps: None,
            execution_context: None,
            service_role: self.service_role.clone(),
            log_config: self.log_config.clone(),
            error_information: None,
            integrated_repositories: self.integrated_repositories.clone(),
            code_remediation_strategy: self.code_remediation_strategy.clone(),
            max_task_hours: self.max_task_hours,
            report_destination: self.report_destination.clone(),
            created_at: Some(timestamp(self.created_at)),
            updated_at: Some(timestamp(self.updated_at)),
        }
    }
}
