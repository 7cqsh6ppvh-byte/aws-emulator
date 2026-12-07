// SPDX-License-Identifier: CC0-1.0

//! The run batch slice of this service's state.
//!
//! A run batch is the resource `StartRunBatch` mints: one record holding the configuration
//! every run of the batch shares (`defaultRunSetting`) and the per-run settings the request
//! carried, which `GetBatch` reports and `CancelRunBatch` / `DeleteBatch` act on. It is
//! stored exactly once, keyed by the numeric id the modelled `^[0-9]+$` `BatchId` describes,
//! so the start and every later call answer from the one record.
//!
//! A batch is also what STARTS runs: `StartRunBatch` "validates common fields synchronously
//! and returns immediately with a batch ID and status CREATING. The batch transitions to
//! PENDING once initial setup completes. Runs are then submitted gradually and
//! asynchronously". So the runs a batch will start are PLANNED when the start answers
//! ([`RunBatch::plan`]) and SUBMITTED — inserted into the one run store every run operation
//! reads — when the clock makes that submission due, after which `GetRun`, `ListRuns` and
//! `CancelRun` serve them exactly as they serve a run `StartRun` started. Nothing is
//! reported as submitted that the run store does not hold.

use super::*;
use crate::ops::types::{DefaultRunSetting, RunSummary, SubmissionSummary};

/// The resource portion a run batch ARN carries before its id.
pub const BATCH_ARN_RESOURCE_PREFIX: &str = "runBatch/";

/// How far above [`FIRST_RESOURCE_ID`] the run batch counter starts, for the same reason
/// [`RUN_ID_OFFSET`] exists: a batch id handed to `GetRun` (or a run id handed to
/// `GetBatch`) resolves to nothing and is answered "not found" instead of reaching an
/// unrelated record. The offsets are far enough apart that no store can reach another's
/// range under this slice's caps.
pub const BATCH_ID_OFFSET: u64 = 100_000;

/// The `BatchStatus` a batch carries from the moment `StartRunBatch` answers: "Returns
/// CREATING while the batch is being initialized."
pub const BATCH_STATUS_CREATING: &str = "CREATING";

/// The `BatchStatus` the clock owes a `CREATING` batch: "The batch transitions to PENDING
/// once initial setup completes."
pub const BATCH_STATUS_PENDING: &str = "PENDING";

/// The `BatchStatus` a batch carries while its runs are being submitted, from the modelled
/// `BatchStatus` enum.
pub const BATCH_STATUS_SUBMITTING: &str = "SUBMITTING";

/// The `BatchStatus` a batch carries once every run it planned has been submitted and the
/// runs are in flight, from the same enum.
pub const BATCH_STATUS_INPROGRESS: &str = "INPROGRESS";

/// The `BatchStatus` a batch carries from the moment a cancel is accepted until the clock
/// has stopped it, from the same enum: the batch is winding down, so it submits nothing
/// further.
pub const BATCH_STATUS_STOPPING: &str = "STOPPING";

/// The `BatchStatus` the clock owes a `STOPPING` batch, from the same enum.
pub const BATCH_STATUS_CANCELLED: &str = "CANCELLED";

/// The `BatchStatus` of a batch whose own setup did not succeed, from the same enum.
pub const BATCH_STATUS_FAILED: &str = "FAILED";

/// The `BatchStatus` a batch rests in once every run it submitted has stopped, from the
/// same enum.
pub const BATCH_STATUS_PROCESSED: &str = "PROCESSED";

/// The IN-FLIGHT `BatchStatus` sequence a batch walks after a start, in the order the clock
/// advances it through them. The step after the last of these is owed by the batch's RUNS
/// rather than by a span: a batch rests in [`BATCH_STATUS_PROCESSED`] once every run it
/// submitted has stopped.
pub const BATCH_STATUS_SEQUENCE: &[&str] = &[
    BATCH_STATUS_CREATING,
    BATCH_STATUS_PENDING,
    BATCH_STATUS_SUBMITTING,
    BATCH_STATUS_INPROGRESS,
];

/// `BatchStatus` values a batch can hold once nothing further is owed to it.
///
/// Exactly the states `DeleteBatch` documents as terminal: "DeleteBatch requires the batch
/// to be in a terminal state: PROCESSED, FAILED, CANCELLED, RUNS_DELETE_FAILED, or
/// RUNS_DELETED." The two `RUNS_DELETE*` values belong to the runs-delete path
/// (`DeleteRunBatch`), which is still a 501 in this crate, so no batch here reaches them
/// yet.
pub const TERMINAL_BATCH_STATUSES: &[&str] = &[
    BATCH_STATUS_CANCELLED,
    BATCH_STATUS_FAILED,
    BATCH_STATUS_PROCESSED,
    "RUNS_DELETED",
    "RUNS_DELETE_FAILED",
];

/// The `BatchStatus` values `CancelRunBatch` admits.
///
/// From that operation's own documentation: "Cancel is only allowed on batches in PENDING,
/// SUBMITTING, or INPROGRESS state." A batch still being set up has nothing submitted to
/// stop yet, one already winding down has a cancel in flight ("Only one cancel or delete
/// operation per batch is allowed at a time") and a settled one has stopped, so each of
/// those is refused with [`batch_not_cancellable_message`].
pub const CANCELLABLE_BATCH_STATUSES: &[&str] = &[
    BATCH_STATUS_PENDING,
    BATCH_STATUS_SUBMITTING,
    BATCH_STATUS_INPROGRESS,
];

/// The `BatchStatus` values `DeleteRunBatch` admits.
///
/// From that operation's own documentation: "Delete is only allowed on batches in PROCESSED
/// or CANCELLED state." Stated here beside the other two state rules of this resource; the
/// runs-delete path itself is still a 501 in this crate.
pub const RUNS_DELETABLE_BATCH_STATUSES: &[&str] =
    &[BATCH_STATUS_PROCESSED, BATCH_STATUS_CANCELLED];

/// The `SubmissionStatus` of a run the batch started, from the modelled `SubmissionStatus`
/// enum (SUCCESS | FAILED | CANCEL_SUCCESS | CANCEL_FAILED | DELETE_SUCCESS |
/// DELETE_FAILED).
pub const SUBMISSION_STATUS_SUCCESS: &str = "SUCCESS";

/// The `SubmissionStatus` of a run the batch could not start, from the same enum.
pub const SUBMISSION_STATUS_FAILED: &str = "FAILED";

/// The `SubmissionStatus` of a run whose cancel the batch's cancel carried out, from the
/// same enum.
pub const SUBMISSION_STATUS_CANCEL_SUCCESS: &str = "CANCEL_SUCCESS";

/// The `SubmissionStatus` of a run the batch's cancel could not stop — one that had already
/// stopped, or whose record a delete has taken away — from the same enum.
pub const SUBMISSION_STATUS_CANCEL_FAILED: &str = "CANCEL_FAILED";

/// The `submissionFailureReason` category of a run the batch could not start because this
/// emulator already holds [`MAX_RUNS`] runs: the submission met a quota, which is the
/// category the start was refused under.
pub const SUBMISSION_FAILURE_RUN_QUOTA: &str = "ServiceQuotaExceeded";

/// The most run batches this emulator will hold.
///
/// Emulator resource guard, not an AWS quota — HealthOmics publishes no batch ceiling. A
/// start past it is refused with the modelled `ServiceQuotaExceededException`, the same way
/// every other growth site in this slice is capped.
pub const MAX_RUN_BATCHES: usize = 100;

/// The whole wall-clock budget the performances of ONE batch's runs share.
///
/// [`MAX_RUN_TIME`] bounds the work of one run; a batch multiplies that by the runs it lists
/// — up to the 100 the modelled `inlineSettings` admits — so the PRODUCT is bounded here as
/// well as each factor. Once the budget is spent, the runs still to be performed are
/// submitted carrying the outcome a run nothing was carried out for carries
/// ([`RunExecution::default`]), so a batch can never hold a worker for the sum of its runs'
/// deadlines. Emulator resource guard, not an AWS quota.
pub const MAX_BATCH_PERFORMANCE_TIME: Duration = Duration::from_secs(10);

/// What every operation that resolves a modelled `BatchId` answers when no run batch this
/// emulator holds carries it.
///
/// The same fixed form as [`workflow_not_found_message`] and [`run_not_found_message`]: the
/// variable part is the id the REQUEST carried and the sentence names the kind of resource
/// and nothing else of the request, so one wording serves `GetBatch`, `ListRunsInBatch`,
/// `CancelRunBatch`, `DeleteBatch` and the `ListRuns` batch filter.
///
/// The resource this API's `BatchId` names is a `Batch` — the noun the modelled shapes
/// (`BatchId`, `BatchArn`, `BatchStatus`) and the operations that resolve it (`GetBatch`,
/// `DeleteBatch`) are named after — so that is the subject noun of the sentence, whatever
/// the operation that resolved the id happens to be called.
pub fn batch_not_found_message(batch_id: &str) -> String {
    format!("Batch {batch_id} not found")
}

/// What `CancelRunBatch` answers when the batch it names is in no state that admits a
/// cancel: it is still being set up, it already has a cancel in flight, or it has already
/// settled — so what the cancel asks for is either not yet possible, in flight, or already
/// true of it.
///
/// The variable parts are the id the REQUEST carried and the status the batch holds; the
/// fixed part states the rule that was not satisfied, which `CancelRunBatch` documents as
/// "Cancel is only allowed on batches in PENDING, SUBMITTING, or INPROGRESS state".
pub fn batch_not_cancellable_message(batch_id: &str, status: &str) -> String {
    format!(
        "Run batch {batch_id} is in status {status}; cancel is only allowed on batches in \
         PENDING, SUBMITTING, or INPROGRESS state"
    )
}

/// What `DeleteBatch` answers when the batch it names is still live: it is still being set
/// up, still submitting runs, still running them or still winding down, so its record is not
/// reclaimable yet.
///
/// The variable parts are the same two, and the fixed part states the rule `DeleteBatch`
/// documents: "DeleteBatch requires the batch to be in a terminal state: PROCESSED, FAILED,
/// CANCELLED, RUNS_DELETE_FAILED, or RUNS_DELETED."
pub fn batch_not_deletable_message(batch_id: &str, status: &str) -> String {
    format!(
        "Run batch {batch_id} is in status {status}; delete requires the batch to be in a \
         terminal state: PROCESSED, FAILED, CANCELLED, RUNS_DELETE_FAILED, or RUNS_DELETED"
    )
}

/// Whether `status` is one a batch rests in once nothing further is owed to it, from
/// [`TERMINAL_BATCH_STATUSES`].
pub fn is_terminal_batch_status(status: &str) -> bool {
    TERMINAL_BATCH_STATUSES.contains(&status)
}

/// One run the batch is going to submit: the record that is inserted into the run store when
/// the submission falls due, and the `runSettingId` the request correlated it with.
#[derive(Debug, Clone)]
pub struct PlannedBatchRun {
    /// "The customer-provided identifier for the run configuration. Use this to correlate
    /// results back to the input configuration."
    pub run_setting_id: String,
    /// The run itself, built and performed by the start that planned it, so submitting it is
    /// an insert and nothing about it is decided later.
    pub run: Run,
}

/// What became of ONE run of the batch: every member `ListRunsInBatch` reports for it, and
/// what the batch's submission summary counts.
#[derive(Debug, Clone)]
pub struct BatchRunEntry {
    pub run_setting_id: String,
    /// The run this entry started, `None` for one whose start submission failed ("Empty if
    /// submission failed").
    pub run_id: Option<String>,
    pub run_uuid: Option<String>,
    pub run_arn: Option<String>,
    /// How the START submission went: [`SUBMISSION_STATUS_SUCCESS`] or
    /// [`SUBMISSION_STATUS_FAILED`].
    pub start_status: String,
    /// How the CANCEL submission went, once a cancel reached this entry. Kept beside the
    /// start outcome rather than replacing it, so a cancelled batch still reports how many
    /// of its runs it had managed to start.
    pub cancel_status: Option<String>,
    pub submission_failure_reason: Option<String>,
    pub submission_failure_message: Option<String>,
}

impl BatchRunEntry {
    /// The entry of a run the batch started.
    pub fn started(run_setting_id: String, run: &Run) -> Self {
        Self {
            run_setting_id,
            run_id: Some(run.id.clone()),
            run_uuid: Some(run.uuid.clone()),
            run_arn: Some(run.arn.clone()),
            start_status: SUBMISSION_STATUS_SUCCESS.to_string(),
            cancel_status: None,
            submission_failure_reason: None,
            submission_failure_message: None,
        }
    }

    /// The entry of a run whose start submission did not succeed: it names no run, because
    /// none was started, and carries the category and the sentence saying why.
    pub fn start_failed(run_setting_id: String, reason: &str, message: String) -> Self {
        Self {
            run_setting_id,
            run_id: None,
            run_uuid: None,
            run_arn: None,
            start_status: SUBMISSION_STATUS_FAILED.to_string(),
            cancel_status: None,
            submission_failure_reason: Some(reason.to_string()),
            submission_failure_message: Some(single_line(&message)),
        }
    }

    /// The `SubmissionStatus` this entry reports: the cancel outcome once a cancel reached
    /// it, else the start outcome.
    pub fn submission_status(&self) -> &str {
        self.cancel_status.as_deref().unwrap_or(&self.start_status)
    }

    /// Whether this entry's run was started.
    pub fn started_ok(&self) -> bool {
        self.start_status == SUBMISSION_STATUS_SUCCESS
    }
}

/// One stored run batch: every member `GetBatch` reports, plus the runs it has planned and
/// the ones it has submitted.
#[derive(Debug, Clone, Default)]
pub struct RunBatch {
    /// The decimal numeric id: this record's store key, rendered.
    pub id: String,
    pub arn: String,
    pub uuid: String,
    pub name: Option<String>,
    pub status: String,
    /// The batch's own tags. "These tags are not inherited by individual runs", so a run of
    /// the batch carries only the `runTags` its settings named.
    pub tags: BTreeMap<String, String>,
    /// The configuration every run of the batch shares, as the start resolved it, reported
    /// back by `GetBatch`.
    pub default_run_setting: DefaultRunSetting,
    /// The workflow every run of the batch runs, canonically: the resolved record's own id.
    pub workflow_id: String,
    /// The run group every run of the batch joins, canonically, when the batch named one.
    /// `ListBatch` filters batches by it.
    pub run_group_id: Option<String>,
    /// How many runs the batch is to start: "The total number of runs in the batch."
    pub total_runs: i32,
    /// The runs not yet submitted, in the order the request listed them.
    pub plan: Vec<PlannedBatchRun>,
    /// What became of each run the batch has already acted on.
    pub entries: Vec<BatchRunEntry>,
    pub creation_time_ms: i64,
    pub submitted_time_ms: Option<i64>,
    pub processed_time_ms: Option<i64>,
    pub failed_time_ms: Option<i64>,
    pub failure_reason: Option<String>,
    /// When the status this batch owes the clock becomes due, in epoch millis; `None` once
    /// nothing is owed — including between the start that planned the batch and the instant
    /// that start finished performing its runs, so no reader can observe a submission made
    /// from an unfinished performance.
    pub status_due_at_ms: Option<i64>,
}

impl RunBatch {
    /// `tags` as the wire shapes want it: omitted when none were ever set.
    pub fn tags_output(&self) -> Option<HashMap<String, String>> {
        tags_output(&self.tags)
    }

    /// Whether this batch is still winding down after an accepted cancel.
    pub fn is_stopping(&self) -> bool {
        self.status == BATCH_STATUS_STOPPING
    }

    /// Whether this batch has settled, from [`TERMINAL_BATCH_STATUSES`].
    pub fn is_terminal(&self) -> bool {
        is_terminal_batch_status(&self.status)
    }

    /// Whether a cancel can be taken for this batch, from [`CANCELLABLE_BATCH_STATUSES`].
    pub fn cancellable(&self) -> bool {
        CANCELLABLE_BATCH_STATUSES.contains(&self.status.as_str())
    }

    /// Whether this batch's record can be reclaimed: "DeleteBatch requires the batch to be
    /// in a terminal state", so a live one — still being set up, still submitting, still
    /// running its runs or still winding down — is not reclaimable.
    pub fn deletable(&self) -> bool {
        self.is_terminal()
    }

    /// Arm the clock for the next step of [`BATCH_STATUS_SEQUENCE`], one
    /// [`TRANSITION_DELAY`] after `from_ms`.
    pub fn arm(&mut self, from_ms: i64) {
        self.status_due_at_ms = Some(from_ms + TRANSITION_DELAY.as_millis() as i64);
    }

    /// The submissions this batch has made, as `GetBatch` reports them.
    ///
    /// Every count is read off the entries and the plan, so the summary is what the batch
    /// really did: the runs it started, the ones it could not start, the ones it has not
    /// submitted yet, and the cancels its own cancel carried out. The DELETE counts belong to
    /// the runs-delete path (`DeleteRunBatch`), which this crate does not serve yet, so
    /// nothing has submitted a delete and neither count is reported.
    pub fn submission_summary(&self) -> SubmissionSummary {
        let mut summary = SubmissionSummary {
            successful_start_submission_count: Some(0),
            failed_start_submission_count: Some(0),
            pending_start_submission_count: Some(count_of(self.plan.len())),
            successful_cancel_submission_count: Some(0),
            failed_cancel_submission_count: Some(0),
            successful_delete_submission_count: None,
            failed_delete_submission_count: None,
        };
        for entry in &self.entries {
            let started = if entry.started_ok() {
                &mut summary.successful_start_submission_count
            } else {
                &mut summary.failed_start_submission_count
            };
            *started = Some(started.unwrap_or(0).saturating_add(1));
            let cancelled = match entry.cancel_status.as_deref() {
                Some(SUBMISSION_STATUS_CANCEL_SUCCESS) => {
                    Some(&mut summary.successful_cancel_submission_count)
                }
                Some(SUBMISSION_STATUS_CANCEL_FAILED) => {
                    Some(&mut summary.failed_cancel_submission_count)
                }
                _ => None,
            };
            if let Some(cancelled) = cancelled {
                *cancelled = Some(cancelled.unwrap_or(0).saturating_add(1));
            }
        }
        summary
    }
}

/// A collection's size as the modelled `Integer` count members carry it.
fn count_of(size: usize) -> i32 {
    i32::try_from(size).unwrap_or(i32::MAX)
}

/// The ARN of the run batch `id` in `region`.
///
/// Well inside the modelled `BatchArn` length (1..128): the account and region are fixed and
/// the id is at most 18 characters.
pub fn batch_arn(region: &str, id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        region,
        &format!("{BATCH_ARN_RESOURCE_PREFIX}{id}"),
    )
}

impl ComAmazonawsOmicsOmicsState {
    /// The run batch the modelled `BatchId` `id` names, or `None`.
    pub fn run_batch(&self, id: &str) -> Option<&RunBatch> {
        self.run_batches.get(&numeric_id(id)?)
    }

    /// The same record, for an operation that CHANGES the batch. One lookup rule for both, so
    /// a read and a write cannot disagree about which batch an id names.
    pub fn run_batch_mut(&mut self, id: &str) -> Option<&mut RunBatch> {
        self.run_batches.get_mut(&numeric_id(id)?)
    }

    /// Remove the run batch `id`, and answer the record that was removed (`None` when no
    /// batch carries that id).
    ///
    /// A deleted batch is GONE, not a record in a terminal status: nothing resolves its id
    /// afterwards. The runs it started are NOT taken with it — a run is a resource of its own,
    /// with its own delete — so they stay readable under their own ids.
    pub fn remove_run_batch(&mut self, id: &str) -> Option<RunBatch> {
        self.run_batches.remove(&numeric_id(id)?)
    }

    /// Mint the next run batch id, as the decimal string the modelled `BatchId` pattern
    /// (`^[0-9]+$`, length 1..18) wants and the numeric key the store is ordered by, from a
    /// counter offset by [`BATCH_ID_OFFSET`] so no batch shares an id with another resource.
    pub fn next_run_batch_id(&mut self) -> (u64, String) {
        let key = FIRST_RESOURCE_ID + BATCH_ID_OFFSET + self.next_run_batch_id;
        self.next_run_batch_id += 1;
        (key, key.to_string())
    }

    /// Take a cancel for the batch `id`, and answer whether it changed the record.
    ///
    /// An accepted cancel does three things at once, which is why it lives here rather than on
    /// the record: the batch moves to the transient [`BATCH_STATUS_STOPPING`] and the clock
    /// owes it [`BATCH_STATUS_CANCELLED`] one [`TRANSITION_DELAY`] later, every run it has
    /// already submitted is asked to go no further (the same cancel `CancelRun` applies), and
    /// every run it had not submitted yet is never started.
    pub fn cancel_run_batch(&mut self, id: &str, now_ms: i64) -> bool {
        let Some(key) = numeric_id(id) else {
            return false;
        };
        let Some(mut batch) = self.run_batches.remove(&key) else {
            return false;
        };
        let cancelled = batch.cancellable();
        if cancelled {
            for entry in &mut batch.entries {
                let accepted = entry
                    .run_id
                    .as_deref()
                    .and_then(|run_id| self.run_mut(run_id))
                    .is_some_and(|run| run.cancel(now_ms));
                entry.cancel_status = Some(
                    if accepted {
                        SUBMISSION_STATUS_CANCEL_SUCCESS
                    } else {
                        SUBMISSION_STATUS_CANCEL_FAILED
                    }
                    .to_string(),
                );
            }
            // A run the batch had not submitted yet is never started: its submission is what
            // the cancel stopped, so the entry names no run and reports the cancel it took.
            for planned in std::mem::take(&mut batch.plan) {
                batch.entries.push(BatchRunEntry {
                    run_setting_id: planned.run_setting_id,
                    run_id: None,
                    run_uuid: None,
                    run_arn: None,
                    start_status: SUBMISSION_STATUS_FAILED.to_string(),
                    cancel_status: Some(SUBMISSION_STATUS_CANCEL_SUCCESS.to_string()),
                    submission_failure_reason: None,
                    submission_failure_message: None,
                });
            }
            batch.status = BATCH_STATUS_STOPPING.to_string();
            batch.arm(now_ms);
        }
        self.run_batches.insert(key, batch);
        cancelled
    }

    /// The runs of `batch`, as `GetBatch` summarises them.
    ///
    /// Every count comes from the RUN STORE: a batch reports a run under the status that run's
    /// own reader reports, and a run whose record a delete has taken away is counted as
    /// deleted. An entry whose start submission failed started no run, so it is counted in no
    /// run status.
    pub fn batch_run_summary(&self, batch: &RunBatch) -> RunSummary {
        let mut summary = RunSummary::default();
        let bump = |member: &mut Option<i32>| {
            *member = Some(member.unwrap_or(0).saturating_add(1));
        };
        for entry in &batch.entries {
            let Some(run_id) = entry.run_id.as_deref() else {
                continue;
            };
            // The in-flight statuses are the entries of [`RUN_STATUS_SEQUENCE`]; the rest
            // come from the modelled `RunStatus` enum through this slice's own constants.
            match self.run(run_id).map(|run| run.status.as_str()) {
                Some("PENDING") => bump(&mut summary.pending_run_count),
                Some("STARTING") => bump(&mut summary.starting_run_count),
                Some(RUN_STATUS_RUNNING) => bump(&mut summary.running_run_count),
                Some(RUN_STATUS_STOPPING) => bump(&mut summary.stopping_run_count),
                Some(RUN_STATUS_COMPLETED) => bump(&mut summary.completed_run_count),
                Some(RUN_STATUS_CANCELLED) => bump(&mut summary.cancelled_run_count),
                Some(RUN_STATUS_FAILED) => bump(&mut summary.failed_run_count),
                // The run's own record is gone, or it reports the modelled `DELETED`: either
                // way the run the batch started is no longer there to run.
                _ => bump(&mut summary.deleted_run_count),
            }
        }
        summary
    }

    /// Apply every batch change the clock already owed by `now_ms` — the status steps of
    /// [`BATCH_STATUS_SEQUENCE`], the submission of the runs each batch planned, and the
    /// settled end state of a batch whose runs have all stopped.
    ///
    /// Called from [`ComAmazonawsOmicsOmicsState::settle`] AFTER the runs themselves have
    /// settled, so a batch is graded on the statuses every other reader would report.
    pub fn settle_run_batches(&mut self, now_ms: i64) {
        let keys: Vec<u64> = self.run_batches.keys().copied().collect();
        for key in keys {
            // Taken out of the store for the walk: submitting a run writes into the run store,
            // so the batch is held on its own while both are reachable, and put back exactly
            // where it was.
            let Some(mut batch) = self.run_batches.remove(&key) else {
                continue;
            };
            self.advance_run_batch(&mut batch, now_ms);
            self.run_batches.insert(key, batch);
        }
    }

    /// Walk one batch to the state it owes at `now_ms`.
    ///
    /// Each step's timestamp is the instant it was DUE, not the instant it was noticed, so
    /// `submittedTime` and `processedTime` are the same values whenever the batch is next read
    /// and a caller that waits longer sees no later clock.
    fn advance_run_batch(&mut self, batch: &mut RunBatch, now_ms: i64) {
        while let Some(due) = batch.status_due_at_ms.filter(|due| *due <= now_ms) {
            match batch.status.as_str() {
                BATCH_STATUS_CREATING => {
                    // A batch whose setup did not succeed was holding that reason until the
                    // step it was owed fell due; every other batch finishes being set up.
                    if batch.failure_reason.is_some() {
                        batch.status = BATCH_STATUS_FAILED.to_string();
                        batch.failed_time_ms = Some(due);
                        batch.status_due_at_ms = None;
                    } else {
                        batch.status = BATCH_STATUS_PENDING.to_string();
                        batch.arm(due);
                    }
                }
                BATCH_STATUS_PENDING => {
                    batch.status = BATCH_STATUS_SUBMITTING.to_string();
                    batch.arm(due);
                }
                BATCH_STATUS_SUBMITTING => {
                    self.submit_batch_runs(batch, due, now_ms);
                    batch.status = BATCH_STATUS_INPROGRESS.to_string();
                    batch.submitted_time_ms = Some(due);
                    batch.status_due_at_ms = None;
                }
                BATCH_STATUS_STOPPING => {
                    batch.status = BATCH_STATUS_CANCELLED.to_string();
                    batch.status_due_at_ms = None;
                }
                // A batch in any other status owes the clock nothing.
                _ => batch.status_due_at_ms = None,
            }
        }
        // The last step is owed by the batch's RUNS rather than by a span: a batch rests in
        // `PROCESSED` once every run it submitted has stopped, at the instant the last of them
        // did.
        if batch.status == BATCH_STATUS_INPROGRESS {
            if let Some(stopped_at_ms) = self.batch_runs_stopped_at(batch) {
                batch.status = BATCH_STATUS_PROCESSED.to_string();
                batch.processed_time_ms = Some(stopped_at_ms);
            }
        }
    }

    /// When the last run of `batch` stopped, or `None` while any of them is still in flight.
    fn batch_runs_stopped_at(&self, batch: &RunBatch) -> Option<i64> {
        let mut stopped_at_ms = batch.submitted_time_ms.unwrap_or(batch.creation_time_ms);
        for entry in &batch.entries {
            let Some(run_id) = entry.run_id.as_deref() else {
                continue;
            };
            // A run whose record is gone has stopped running, so it holds nothing up.
            let Some(run) = self.run(run_id) else {
                continue;
            };
            if !is_terminal_run_status(&run.status) {
                return None;
            }
            stopped_at_ms = stopped_at_ms.max(run.stop_time_ms.unwrap_or(stopped_at_ms));
        }
        Some(stopped_at_ms)
    }

    /// Submit the runs `batch` planned: insert each one into the one run store every run
    /// operation reads, so what the batch reports as started is a run that exists.
    ///
    /// A run is submitted as of the instant the submission fell DUE, which is its creation
    /// time and the start of the progression it then walks on its own clock. A submission the
    /// store has no room for FAILS and is reported as a failed start submission rather than
    /// silently dropped.
    fn submit_batch_runs(&mut self, batch: &mut RunBatch, due_ms: i64, now_ms: i64) {
        for planned in std::mem::take(&mut batch.plan) {
            if self.runs.len() >= MAX_RUNS {
                batch.entries.push(BatchRunEntry::start_failed(
                    planned.run_setting_id,
                    SUBMISSION_FAILURE_RUN_QUOTA,
                    format!(
                        "This account already holds the maximum of {MAX_RUNS} runs, so the run \
                         was not started."
                    ),
                ));
                continue;
            }
            let mut run = planned.run;
            let Some(key) = numeric_id(&run.id) else {
                continue;
            };
            run.creation_time_ms = due_ms;
            run.status_due_at_ms = Some(due_ms + TRANSITION_DELAY.as_millis() as i64);
            // Settled here too: the submission may have fallen due long before this read, and
            // a run the clock has already advanced must not be reported at the status it
            // started in.
            run.settle(now_ms);
            batch
                .entries
                .push(BatchRunEntry::started(planned.run_setting_id, &run));
            self.runs.insert(key, run);
        }
    }
}
