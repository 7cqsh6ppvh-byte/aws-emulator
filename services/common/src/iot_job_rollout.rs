// SPDX-License-Identifier: CC0-1.0

//! What becomes of an IoT job and of its remaining executions when ONE of them FAILS:
//! the retry criteria that hand a device its work again, and the abort criteria that stop
//! the rollout.
//!
//! A job is created with two pieces of configuration about failure (`iot`: `CreateJob`,
//! `UpdateJob`), and neither of them is a value a reader merely reports back:
//!
//! * `jobExecutionsRetryConfig` is a list of `RetryCriteria`, each a `failureType` and a
//!   `numberOfRetries` — "the number of retries allowed for a failure type for the job".
//!   An execution that reaches a failure the configuration covers is REQUEUED for another
//!   attempt by its device, until that criterion's retries are spent;
//! * `abortConfig` is a list of `AbortCriteria`, each a `failureType`, an `action`, a
//!   `thresholdPercentage` — "the minimum percentage of job execution failures that must
//!   occur to initiate the job abort" — and a `minNumberOfExecutedThings`, "the minimum
//!   number of things which must receive job execution notifications before the job can be
//!   aborted". A criterion both bounds satisfy ABORTS the job: the job itself is cancelled
//!   (not force-cancelled — nothing that is still running is taken away mid-flight) and
//!   every execution still waiting in a device's queue is cancelled with it, so no further
//!   device is handed the work.
//!
//! The two are evaluated in that order on one event — an execution of the job reaching a
//! terminal FAILURE — because an execution that is requeued has NOT failed for the
//! rollout: it is pending again, and only a failure the retries no longer cover counts
//! towards an abort.
//!
//! [`settle_failed_execution`] is the ONE place both rules live, so every caller that moves
//! an execution to a terminal failure settles the rollout the same way. It is reached from
//! the API call a client makes to report an execution (`iot-jobs-data`:
//! `UpdateJobExecution`), whose caller this emulator verifies: the settlement cancels the
//! JOB and the executions queued on OTHER devices, so it is authority over more than the
//! reporting device's own work and is not given to a surface that authenticates nobody (the
//! broker's reserved jobs topics record the reporting device's own status and stop there,
//! as their own module states). Nothing here names a wire shape: the criteria are the
//! records the creating service stored on the job ([`crate::iot_jobs::IotJob`]), and what
//! the settlement writes is the job's own status and its executions'
//! ([`crate::iot_job_executions`]).
//!
//! LOCK ORDER: the JOBS store first, the EXECUTIONS store second — the order every service
//! that writes both already takes. [`settle_failed_execution`] is handed both guards, so a
//! caller that holds one releases it and takes them in that order
//! ([`settle_failed_execution_of`] does exactly that for a caller holding the engine).

use crate::iot_job_executions::{
    JobExecutionStore, STATUS_FAILED, STATUS_QUEUED, STATUS_REJECTED, STATUS_TIMED_OUT,
};
use crate::iot_jobs::IotJobStore;

/// `failureType` for an execution the device reported FAILED — a `JobExecutionFailureType`
/// and a `RetryableFailureType` value (`smithy_query(query="shape",
/// shape="JobExecutionFailureType,RetryableFailureType")`).
pub const FAILURE_TYPE_FAILED: &str = STATUS_FAILED;

/// `failureType` for an execution the device REJECTED. It is a
/// `JobExecutionFailureType` value, so abort criteria may name it; `RetryableFailureType`
/// does NOT declare it, so no retry criterion can — a rejected execution is work the
/// device refused, not work that went wrong, and nothing requeues it.
pub const FAILURE_TYPE_REJECTED: &str = STATUS_REJECTED;

/// `failureType` for an execution whose own timer reached it — a value of both enums.
pub const FAILURE_TYPE_TIMED_OUT: &str = STATUS_TIMED_OUT;

/// `failureType` naming every failure type the enum it is read from declares: for abort
/// criteria that is FAILED, REJECTED and TIMED_OUT (`JobExecutionFailureType`), and for
/// retry criteria FAILED and TIMED_OUT (`RetryableFailureType`, which declares no
/// `REJECTED`).
pub const FAILURE_TYPE_ALL: &str = "ALL";

/// The one `AbortAction` the model declares (`smithy_query(query="shape",
/// shape="AbortAction")`): the job is cancelled.
pub const ABORT_ACTION_CANCEL: &str = "CANCEL";

/// The three terminal statuses that are a FAILURE of a job execution, which are exactly
/// the values `JobExecutionFailureType` names beside `ALL`.
pub const FAILURE_STATUSES: [&str; 3] = [STATUS_FAILED, STATUS_REJECTED, STATUS_TIMED_OUT];

/// Whether `status` is a terminal failure of an execution — the event both kinds of
/// criteria are evaluated on. `SUCCEEDED` and `CANCELED` are terminal too and neither is a
/// failure: a job neither retries work a device finished nor aborts over work it cancelled
/// itself.
#[must_use]
pub fn is_failure_status(status: &str) -> bool {
    FAILURE_STATUSES.contains(&status)
}

/// One `AbortCriteria` of a job, as the store holds it: "the criteria that determine when
/// and how a job abort takes place".
///
/// Every member is `@required` on the shape, so each is a plain value here; the framework's
/// own constraint walk has already held `thresholdPercentage` to its `range max 100` and
/// `minNumberOfExecutedThings` to its `range min 1` by the time a creator stores one.
#[derive(Debug, Clone, PartialEq)]
pub struct AbortCriterion {
    /// `AbortCriteria$failureType`: "the type of job execution failures that can initiate
    /// a job abort" — a `JobExecutionFailureType` value.
    pub failure_type: String,
    /// `AbortCriteria$action`: "the type of job action to take to initiate the job abort"
    /// — an `AbortAction` value ([`ABORT_ACTION_CANCEL`]).
    pub action: String,
    /// `AbortCriteria$thresholdPercentage`: "the minimum percentage of job execution
    /// failures that must occur to initiate the job abort".
    pub threshold_percentage: f64,
    /// `AbortCriteria$minNumberOfExecutedThings`: "the minimum number of things which must
    /// receive job execution notifications before the job can be aborted".
    pub min_number_of_executed_things: i64,
}

impl AbortCriterion {
    /// Whether this criterion is about an execution that finished in `status`: the
    /// `failureType` it names, or every failure type when it names [`FAILURE_TYPE_ALL`].
    #[must_use]
    pub fn covers(&self, status: &str) -> bool {
        if !is_failure_status(status) {
            return false;
        }
        self.failure_type == FAILURE_TYPE_ALL || self.failure_type == status
    }
}

/// One `RetryCriteria` of a job, as the store holds it: "the criteria that determines how
/// many retries are allowed for each failure type for a job".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryCriterion {
    /// `RetryCriteria$failureType`: a `RetryableFailureType` value — `FAILED`, `TIMED_OUT`
    /// or `ALL`.
    pub failure_type: String,
    /// `RetryCriteria$numberOfRetries`: "the number of retries allowed for a failure type
    /// for the job" (`range 0..10`).
    pub number_of_retries: i64,
}

impl RetryCriterion {
    /// Whether this criterion is about an execution that finished in `status`.
    ///
    /// `ALL` is every failure type the criterion's own enum declares, and
    /// `RetryableFailureType` declares no `REJECTED`: a rejected execution is covered by no
    /// retry criterion, however the criterion is written.
    #[must_use]
    pub fn covers(&self, status: &str) -> bool {
        if status == STATUS_REJECTED || !is_failure_status(status) {
            return false;
        }
        self.failure_type == FAILURE_TYPE_ALL || self.failure_type == status
    }
}

/// What a settlement DID, for the caller that reports on the record afterwards.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settlement {
    /// The execution was requeued for another attempt by its device.
    pub requeued: bool,
    /// The job was aborted: it is cancelled and rolls out to nothing further.
    pub aborted: bool,
    /// How many executions the abort cancelled with it — the ones still waiting in a
    /// device's queue.
    pub canceled_executions: usize,
}

/// What ONE pass over a job's executions counts: how many of its things have been EXECUTED,
/// and how many finished in each failure type an abort criterion may name.
///
/// It is taken ONCE per settlement and every criterion is then decided from it
/// ([`FailureTally::fires`]), so the work a device's report costs is one walk of the
/// executions — the same single pass every reader of the job already makes to report its
/// `jobProcessDetails` — however many criteria the job carries.
#[derive(Debug, Clone, Copy, Default)]
struct FailureTally {
    /// "The minimum number of things which must receive job execution notifications before
    /// the job can be aborted" is counted here: an execution no device has taken up and that
    /// no attempt has been made on has received no notification, while one the device took up
    /// — whether it is still running, has finished, or was requeued for another attempt — has,
    /// and stays counted. That is what keeps the denominator from shrinking when a retry
    /// criterion puts an already-executed thing back in the queue.
    executed: i64,
    /// How many finished `FAILED`, in the order [`FAILURE_STATUSES`] names them.
    failed: i64,
    /// How many finished `REJECTED`.
    rejected: i64,
    /// How many finished `TIMED_OUT`.
    timed_out: i64,
}

impl FailureTally {
    /// The one pass over the executions of `job_id`.
    fn of(executions: &JobExecutionStore, job_id: &str) -> Self {
        let mut tally = Self::default();
        for record in executions.executions_of_job(job_id) {
            let notified = record.status != STATUS_QUEUED
                || record.started_at.is_some()
                || record.retry_attempt > 0;
            if !notified {
                continue;
            }
            tally.executed = tally.executed.saturating_add(1);
            let counter = match record.status.as_str() {
                STATUS_FAILED => &mut tally.failed,
                STATUS_REJECTED => &mut tally.rejected,
                STATUS_TIMED_OUT => &mut tally.timed_out,
                // Every other status is no failure: a success, a cancel, and the two
                // statuses an execution is still pending in.
                _ => continue,
            };
            *counter = counter.saturating_add(1);
        }
        tally
    }

    /// How many of the executed things failed in the way `criterion` is about — its own
    /// failure type, or every one of them when it names [`FAILURE_TYPE_ALL`].
    fn covered_by(self, criterion: &AbortCriterion) -> i64 {
        match criterion.failure_type.as_str() {
            FAILURE_TYPE_FAILED => self.failed,
            FAILURE_TYPE_REJECTED => self.rejected,
            FAILURE_TYPE_TIMED_OUT => self.timed_out,
            FAILURE_TYPE_ALL => self
                .failed
                .saturating_add(self.rejected)
                .saturating_add(self.timed_out),
            // A failure type this enum does not declare is about nothing.
            _ => 0,
        }
    }

    /// Whether `criterion` fires over this tally: at least `minNumberOfExecutedThings` of
    /// the job's things have executed it, and the share of those that failed in the
    /// criterion's failure type has reached its `thresholdPercentage`.
    ///
    /// The cheap bound is tested FIRST, so a criterion whose minimum the job has not reached
    /// costs one comparison.
    fn fires(self, criterion: &AbortCriterion) -> bool {
        if self.executed < criterion.min_number_of_executed_things {
            return false;
        }
        let failed = self.covered_by(criterion);
        if failed == 0 {
            return false;
        }
        // The comparison is the percentage the criterion names against the share that
        // failed, multiplied out so the share is never rounded:
        // `failed / executed * 100 >= threshold`.
        #[allow(clippy::cast_precision_loss)]
        let reached = (failed as f64) * 100.0 >= criterion.threshold_percentage * (self.executed as f64);
        reached
    }
}

/// Settle the rollout of `job_id` after the execution of it on `thing_name` reached a
/// terminal status, and report what that settled.
///
/// Nothing is settled unless that execution really finished in a FAILURE
/// ([`is_failure_status`]) and the job is one still rolling out, so this is safe to call
/// after every device update: a success, a cancel and a job that is already terminal each
/// settle nothing.
///
/// The order is retry then abort, for the reason the [module docs](self) state: an
/// execution the job's `jobExecutionsRetryConfig` requeues is pending again and its failure
/// counts towards no abort criterion until its retries are spent — though the thing stays
/// counted among the job's EXECUTED things, because it did receive its notification
/// ([`tallied`]).
///
/// `execution_number` names WHICH execution of the job on that device finished — the
/// ordinal the caller just updated — so a device that has run the same job before settles
/// the attempt that failed.
pub fn settle_failed_execution(
    jobs: &mut IotJobStore,
    executions: &mut JobExecutionStore,
    job_id: &str,
    thing_name: &str,
    execution_number: Option<i64>,
    now: i64,
) -> Settlement {
    let mut settled = Settlement::default();
    let Some(job) = jobs.job(job_id) else {
        return settled;
    };
    // A job that has itself reached a terminal status rolls out to nothing further: it
    // retries nothing and there is no rollout left to abort.
    if job.is_terminal() {
        return settled;
    }
    // Read the criteria off the job and release it: the writes below take the execution
    // store and then the job again, and the two counts are over the executions.
    let retry_criteria = job.retry_criteria.clone();
    let abort_criteria = job.abort_criteria.clone();

    let Some(index) = executions.execution_index(thing_name, job_id, execution_number) else {
        return settled;
    };
    let Some(record) = executions.record(thing_name, index) else {
        return settled;
    };
    let status = record.status.clone();
    if !is_failure_status(&status) {
        return settled;
    }
    let attempts_taken = record.retry_attempt;

    // RETRY: the criterion that decides is the one naming this failure type, and an `ALL`
    // criterion only where none names it — so the outcome is the configuration's meaning
    // rather than the order the list happened to be stored in. It decides only while the
    // execution has retries left against that criterion's `numberOfRetries`.
    let covering = retry_criteria
        .iter()
        .find(|criterion| criterion.failure_type == status)
        .or_else(|| {
            retry_criteria
                .iter()
                .find(|criterion| criterion.covers(&status))
        });
    if let Some(criterion) = covering.filter(|criterion| criterion.covers(&status)) {
        if attempts_taken < criterion.number_of_retries {
            if let Some(record) = executions.record_mut(thing_name, index) {
                record.requeue_for_retry(now);
                settled.requeued = true;
                return settled;
            }
        }
    }

    // ABORT: a criterion both of whose bounds the job's own executions satisfy stops the
    // rollout, whichever execution reported last — the criteria are about what the job's
    // executions have accumulated, so one whose threshold an earlier failure already passed
    // fires on this event too. The tally is taken ONCE and every criterion is decided from
    // it ([`FailureTally`]), so one report costs one walk of the job's executions however
    // many criteria it carries — and the lists themselves are bounded where they are stored
    // ([`crate::iot_jobs::MAX_ABORT_CRITERIA`], and the model's own `length 1..2` on the
    // retry list). `CANCEL` is the only action the model declares, so a criterion naming
    // anything else fires nothing.
    let tally = FailureTally::of(executions, job_id);
    let fired = abort_criteria
        .iter()
        .find(|criterion| criterion.action == ABORT_ACTION_CANCEL && tally.fires(criterion));
    let Some(criterion) = fired else {
        return settled;
    };
    if let Some(job) = jobs.job_mut(job_id) {
        // The abort is the SERVICE cancelling the job, and it is not a force-cancel: a
        // force-cancel takes an execution away from a device that is still running it,
        // while an abort stops the rollout. `CancelJob$force` is "if true job executions
        // with status IN_PROGRESS and QUEUED are canceled, otherwise only job executions
        // with status QUEUED are canceled", so the executions it reaches are the queued
        // ones.
        job.cancel(false, None, None, now);
        settled.aborted = true;
    }
    if settled.aborted {
        settled.canceled_executions = executions.cancel_job_executions(job_id, false, now);
        // What the abort decided, for whoever is reading this emulator's own log: which
        // device's report settled it, which criterion fired and how much work it took out of
        // other devices' queues. Nothing of the job document or of a device's own report is
        // written.
        ::tracing::debug!(
            job_id,
            thing_name,
            reported_status = %status,
            failure_type = %criterion.failure_type,
            threshold_percentage = criterion.threshold_percentage,
            min_number_of_executed_things = criterion.min_number_of_executed_things,
            canceled_executions = settled.canceled_executions,
            "an iot job's abort criteria cancelled the job and the executions still queued"
        );
    }
    settled
}

/// [`settle_failed_execution`] for a caller that holds the shared engine rather than the
/// two stores: it takes them in the documented order (jobs, then executions) and releases
/// both before answering.
///
/// `None`-safe for an engine this emulator did not build, which vends no stores: nothing is
/// settled, exactly as before this configuration was acted on.
pub fn settle_failed_execution_of<Eng: Send + Sync + 'static>(
    engine: &Eng,
    job_id: &str,
    thing_name: &str,
    execution_number: Option<i64>,
    now: i64,
) -> Settlement {
    let Some(shared) = (engine as &dyn ::std::any::Any).downcast_ref::<::engine::InMemoryEngine>()
    else {
        return Settlement::default();
    };
    let jobs = shared.state::<IotJobStore>();
    let executions = shared.state::<JobExecutionStore>();
    let mut jobs = jobs.lock();
    let mut executions = executions.lock();
    settle_failed_execution(
        &mut jobs,
        &mut executions,
        job_id,
        thing_name,
        execution_number,
        now,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iot_job_executions::{JobExecutionRecord, STATUS_IN_PROGRESS, STATUS_SUCCEEDED};
    use crate::iot_jobs::IotJob;

    /// A job rolling out to `things`, with the criteria the case configures.
    fn rolling_out(
        job_id: &str,
        things: &[(&str, &str)],
        abort: Vec<AbortCriterion>,
        retry: Vec<RetryCriterion>,
    ) -> (IotJobStore, JobExecutionStore) {
        let mut jobs = IotJobStore::default();
        let mut job = IotJob::in_progress(job_id.to_string(), format!("arn:job/{job_id}"), 10);
        job.abort_criteria = abort;
        job.retry_criteria = retry;
        jobs.register(job).expect("the job registers");
        let mut executions = JobExecutionStore::default();
        for (thing_name, status) in things {
            let mut record = JobExecutionRecord::queued(
                job_id.to_string(),
                (*thing_name).to_string(),
                None,
                10,
            );
            record.status = (*status).to_string();
            executions
                .try_insert_execution(record)
                .expect("the execution is admitted");
        }
        (jobs, executions)
    }

    /// The criterion the abort rows share, with the failure type and the bounds the row
    /// names.
    fn criterion(failure_type: &str, threshold: f64, minimum: i64) -> AbortCriterion {
        AbortCriterion {
            failure_type: failure_type.to_string(),
            action: ABORT_ACTION_CANCEL.to_string(),
            threshold_percentage: threshold,
            min_number_of_executed_things: minimum,
        }
    }

    /// RULE: an execution that reaches a terminal failure is requeued while the job's retry
    /// criteria still cover it, and otherwise counts towards the job's abort criteria,
    /// which cancel the job and every execution still queued once both of a criterion's
    /// bounds are satisfied.
    ///
    /// The rows span what the rule generalises over: the failure status the device reached
    /// (FAILED, REJECTED, TIMED_OUT) and the two terminal statuses that are no failure, the
    /// failure type a criterion names (its own, another, `ALL`), the threshold and the
    /// minimum number of executed things (met, not met, and the published bounds), and how
    /// many retries the criterion allows against how many the execution has taken.
    #[test]
    fn a_failed_execution_is_retried_while_retries_remain_and_then_counts_towards_the_abort() {
        struct Row {
            case: &'static str,
            /// The status the first thing's execution finished in.
            status: &'static str,
            /// How many retries the first thing's execution has already taken.
            attempts_taken: i64,
            abort: Vec<AbortCriterion>,
            retry: Vec<RetryCriterion>,
            expected: Settlement,
            /// The status the SECOND thing's still-queued execution must hold afterwards.
            sibling_status: &'static str,
        }
        let rows = vec![
            Row {
                case: "a FAILED report with a 50% / 1 thing CANCEL criterion",
                status: STATUS_FAILED,
                attempts_taken: 0,
                abort: vec![criterion(FAILURE_TYPE_FAILED, 50.0, 1)],
                retry: Vec::new(),
                expected: Settlement {
                    requeued: false,
                    aborted: true,
                    canceled_executions: 1,
                },
                sibling_status: "CANCELED",
            },
            Row {
                case: "a REJECTED report, which no retry criterion may cover",
                status: STATUS_REJECTED,
                attempts_taken: 0,
                abort: vec![criterion(FAILURE_TYPE_ALL, 100.0, 1)],
                retry: vec![RetryCriterion {
                    failure_type: FAILURE_TYPE_ALL.to_string(),
                    number_of_retries: 10,
                }],
                expected: Settlement {
                    requeued: false,
                    aborted: true,
                    canceled_executions: 1,
                },
                sibling_status: "CANCELED",
            },
            Row {
                case: "a TIMED_OUT report with one retry left",
                status: STATUS_TIMED_OUT,
                attempts_taken: 0,
                abort: vec![criterion(FAILURE_TYPE_ALL, 1.0, 1)],
                retry: vec![RetryCriterion {
                    failure_type: FAILURE_TYPE_TIMED_OUT.to_string(),
                    number_of_retries: 1,
                }],
                expected: Settlement {
                    requeued: true,
                    aborted: false,
                    canceled_executions: 0,
                },
                sibling_status: STATUS_QUEUED,
            },
            Row {
                case: "a FAILED report whose retries are already spent",
                status: STATUS_FAILED,
                attempts_taken: 1,
                abort: vec![criterion(FAILURE_TYPE_FAILED, 100.0, 1)],
                retry: vec![RetryCriterion {
                    failure_type: FAILURE_TYPE_FAILED.to_string(),
                    number_of_retries: 1,
                }],
                expected: Settlement {
                    requeued: false,
                    aborted: true,
                    canceled_executions: 1,
                },
                sibling_status: "CANCELED",
            },
            Row {
                case: "a FAILED report under a criterion naming another failure type",
                status: STATUS_FAILED,
                attempts_taken: 0,
                abort: vec![criterion(FAILURE_TYPE_REJECTED, 1.0, 1)],
                retry: vec![RetryCriterion {
                    failure_type: FAILURE_TYPE_TIMED_OUT.to_string(),
                    number_of_retries: 10,
                }],
                expected: Settlement::default(),
                sibling_status: STATUS_QUEUED,
            },
            Row {
                case: "a FAILED report under the maximum threshold with one thing executed",
                status: STATUS_FAILED,
                attempts_taken: 0,
                abort: vec![criterion(FAILURE_TYPE_FAILED, 100.0, 1)],
                retry: Vec::new(),
                expected: Settlement {
                    requeued: false,
                    aborted: true,
                    canceled_executions: 1,
                },
                sibling_status: "CANCELED",
            },
            Row {
                case: "a FAILED report short of the minimum number of executed things",
                status: STATUS_FAILED,
                attempts_taken: 0,
                abort: vec![criterion(FAILURE_TYPE_FAILED, 1.0, 2)],
                retry: Vec::new(),
                expected: Settlement::default(),
                sibling_status: STATUS_QUEUED,
            },
            Row {
                case: "an execution the device finished successfully",
                status: STATUS_SUCCEEDED,
                attempts_taken: 0,
                abort: vec![criterion(FAILURE_TYPE_ALL, 1.0, 1)],
                retry: vec![RetryCriterion {
                    failure_type: FAILURE_TYPE_ALL.to_string(),
                    number_of_retries: 10,
                }],
                expected: Settlement::default(),
                sibling_status: STATUS_QUEUED,
            },
            Row {
                case: "an execution still running",
                status: STATUS_IN_PROGRESS,
                attempts_taken: 0,
                abort: vec![criterion(FAILURE_TYPE_ALL, 1.0, 1)],
                retry: Vec::new(),
                expected: Settlement::default(),
                sibling_status: STATUS_QUEUED,
            },
            Row {
                case: "a FAILED report on a job that configured neither",
                status: STATUS_FAILED,
                attempts_taken: 0,
                abort: Vec::new(),
                retry: Vec::new(),
                expected: Settlement::default(),
                sibling_status: STATUS_QUEUED,
            },
        ];
        for row in rows {
            let case = row.case;
            let (mut jobs, mut executions) = rolling_out(
                "rollout",
                &[("first", row.status), ("second", STATUS_QUEUED)],
                row.abort,
                row.retry,
            );
            if row.attempts_taken > 0 {
                let index = executions
                    .execution_index("first", "rollout", None)
                    .expect("the execution is stored");
                executions
                    .record_mut("first", index)
                    .expect("the execution is stored")
                    .retry_attempt = row.attempts_taken;
            }
            let settled = settle_failed_execution(
                &mut jobs,
                &mut executions,
                "rollout",
                "first",
                None,
                100,
            );
            assert_eq!(
                settled, row.expected,
                "case {case:?}: expected {:?}, got {settled:?}",
                row.expected
            );
            let first = executions
                .resolve_record("first", "rollout", None)
                .expect("the execution is stored")
                .clone();
            let expected_first = if row.expected.requeued {
                STATUS_QUEUED
            } else {
                row.status
            };
            assert_eq!(
                first.status, expected_first,
                "case {case:?}: expected the reported execution in {expected_first}, got {:?}",
                first.status
            );
            assert_eq!(
                first.retry_attempt,
                row.attempts_taken + i64::from(row.expected.requeued),
                "case {case:?}: expected the retry attempts counted, got {:?}",
                first.retry_attempt
            );
            let sibling = executions
                .resolve_record("second", "rollout", None)
                .expect("the execution is stored")
                .status
                .clone();
            assert_eq!(
                sibling, row.sibling_status,
                "case {case:?}: expected the sibling execution in {:?}, got {sibling:?}",
                row.sibling_status
            );
            let job_status = jobs.job("rollout").expect("the job is stored").status.clone();
            let expected_job = if row.expected.aborted {
                crate::iot_jobs::JOB_STATUS_CANCELED
            } else {
                crate::iot_jobs::JOB_STATUS_IN_PROGRESS
            };
            assert_eq!(
                job_status, expected_job,
                "case {case:?}: expected the job in {expected_job}, got {job_status:?}"
            );
            if row.expected.aborted {
                assert_eq!(
                    jobs.job("rollout").expect("the job is stored").force_canceled,
                    Some(false),
                    "case {case:?}: an abort cancels the job without forcing it"
                );
            }
        }
    }

    /// RULE: the criteria are weighed over what the job's executions have ACCUMULATED — a
    /// thing that took the work up stays counted among the executed things even once a retry
    /// put it back in the queue, and every criterion whose bounds the tally satisfies fires,
    /// whichever execution reported last.
    #[test]
    fn the_criteria_are_weighed_over_what_the_jobs_executions_accumulated() {
        // A criterion whose threshold an EARLIER failure already passed fires on a later
        // report of another failure type: the FAILED criterion needs two executed things, so
        // the first report alone settles nothing and the second — a REJECTED one — is when
        // its bounds are both satisfied.
        let (mut jobs, mut executions) = rolling_out(
            "accumulated",
            &[("first", STATUS_FAILED), ("second", STATUS_REJECTED)],
            vec![
                criterion(FAILURE_TYPE_FAILED, 50.0, 2),
                criterion(FAILURE_TYPE_REJECTED, 90.0, 2),
            ],
            Vec::new(),
        );
        // The second thing has not reported yet, so only the first is executed.
        let index = executions
            .execution_index("second", "accumulated", None)
            .expect("the execution is stored");
        executions
            .record_mut("second", index)
            .expect("the execution is stored")
            .status = STATUS_QUEUED.to_string();
        let settled =
            settle_failed_execution(&mut jobs, &mut executions, "accumulated", "first", None, 100);
        assert_eq!(
            settled,
            Settlement::default(),
            "case \"one executed thing under a minimum of two\": expected nothing settled, got \
             {settled:?}"
        );
        executions
            .record_mut("second", index)
            .expect("the execution is stored")
            .status = STATUS_REJECTED.to_string();
        let settled =
            settle_failed_execution(&mut jobs, &mut executions, "accumulated", "second", None, 110);
        assert!(
            settled.aborted,
            "case \"a criterion the accumulated failures satisfy\": expected the job aborted on \
             the FAILED criterion though the last report was REJECTED, got {settled:?}"
        );

        // A thing the retries requeued has received its notification, so it stays among the
        // executed things: the other device's failure then satisfies a minimum of two.
        let (mut jobs, mut executions) = rolling_out(
            "requeued",
            &[("first", STATUS_FAILED), ("second", STATUS_QUEUED)],
            vec![criterion(FAILURE_TYPE_REJECTED, 50.0, 2)],
            vec![RetryCriterion {
                failure_type: FAILURE_TYPE_FAILED.to_string(),
                number_of_retries: 1,
            }],
        );
        let settled =
            settle_failed_execution(&mut jobs, &mut executions, "requeued", "first", None, 100);
        assert!(
            settled.requeued && !settled.aborted,
            "case \"the first failure is retried\": expected it requeued and nothing aborted, \
             got {settled:?}"
        );
        let index = executions
            .execution_index("second", "requeued", None)
            .expect("the execution is stored");
        executions
            .record_mut("second", index)
            .expect("the execution is stored")
            .status = STATUS_REJECTED.to_string();
        let settled =
            settle_failed_execution(&mut jobs, &mut executions, "requeued", "second", None, 110);
        assert!(
            settled.aborted,
            "case \"a requeued thing stays executed\": expected the second failure to satisfy \
             the minimum of two executed things, got {settled:?}"
        );
    }

    /// A job that has already reached a terminal status settles nothing further, and a
    /// device the job knows nothing about settles nothing at all.
    #[test]
    fn a_terminal_job_and_an_unknown_execution_settle_nothing() {
        let (mut jobs, mut executions) = rolling_out(
            "done",
            &[("first", STATUS_FAILED)],
            vec![criterion(FAILURE_TYPE_ALL, 1.0, 1)],
            Vec::new(),
        );
        jobs.job_mut("done")
            .expect("the job is stored")
            .cancel(true, None, None, 50);
        let settled = settle_failed_execution(&mut jobs, &mut executions, "done", "first", None, 60);
        assert_eq!(
            settled,
            Settlement::default(),
            "a job that is already terminal settles nothing, got {settled:?}"
        );
        assert_eq!(
            jobs.job("done").expect("the job is stored").force_canceled,
            Some(true),
            "the earlier force-cancel is left exactly as it was"
        );

        let (mut jobs, mut executions) = rolling_out(
            "live",
            &[("first", STATUS_FAILED)],
            vec![criterion(FAILURE_TYPE_ALL, 1.0, 1)],
            Vec::new(),
        );
        let settled =
            settle_failed_execution(&mut jobs, &mut executions, "live", "elsewhere", None, 60);
        assert_eq!(
            settled,
            Settlement::default(),
            "a device holding no execution of the job settles nothing, got {settled:?}"
        );
    }
}
