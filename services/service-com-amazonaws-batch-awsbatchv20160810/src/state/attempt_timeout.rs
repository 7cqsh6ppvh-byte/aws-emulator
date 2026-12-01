// SPDX-License-Identifier: CC0-1.0

//! The ATTEMPT TIMEOUT a submitted job can carry, and what expiring it does.
//!
//! # The rule this module implements
//!
//! `JobTimeout$attemptDurationSeconds` is "the job timeout time (in seconds) that's measured
//! from the job attempt's `startedAt` timestamp. After this time passes, Batch terminates
//! your jobs if they aren't finished" — so the timeout is a DEADLINE on the attempt the
//! scheduler started, armed at the instant that attempt entered `RUNNING`
//! (`AttemptDetail$startedAt`: "when the attempt transitioned from the `STARTING` state to
//! the `RUNNING` state") and falling due `attemptDurationSeconds` later. When it falls due
//! the attempt is ended by the SERVICE rather than by the work: the job reaches the terminal
//! `FAILED`, reports the instant of the deadline as its `stoppedAt` ("when the job
//! transitioned from the `RUNNING` state to a terminal state") and carries the
//! `statusReason` of that failure class, which the attempt it ended reports too
//! ([`ATTEMPT_TIMEOUT_REASON`]).
//!
//! A job the timeout never reaches is left to whatever its work comes to: an attempt that
//! has not started has no instant to measure from, and a job that finishes inside its
//! timeout ends on its own outcome. Nothing here shortens or lengthens the span a job's work
//! takes — it only ends an attempt the caller's own deadline has already run out on.
//!
//! A job this deadline ends is one "Batch TERMINATES ... if they aren't finished", which is
//! what [`ComAmazonawsBatchAwsbatchv20160810State::time_out_attempt`] records as
//! `JobDetail$isTerminated` ("indicates whether the job is terminated"): it was terminated by
//! the service rather than failed by its work, so its `retryStrategy` gives it no further
//! attempt ([`super::job_retries`]) — the same reading a job a caller terminated takes.
//!
//! # When it is noticed
//!
//! On the CLOCK, like every other transition this service owes
//! ([`ComAmazonawsBatchAwsbatchv20160810State::advance_job`] checks it before anything
//! else), and the instant the job reports is the DEADLINE rather than the instant the pass
//! happened to run — so two readers cannot see one timed-out job end at two instants. The
//! deadline also BOUNDS the next instant the clock owes a running job
//! ([`ComAmazonawsBatchAwsbatchv20160810State::set_job_due_bounded_by_attempt_deadline`]),
//! so a job whose next step is further off than its own timeout is still ended when that
//! timeout runs out and not when its step was due.
//!
//! The attempt a job is RUNNING is ended where its RUN ends, and not before: until that
//! instant the attempt is one that has not finished, so the job is reported `RUNNING` with its
//! `startedAt` on the record and a client polling it reads that attempt running
//! ([`ComAmazonawsBatchAwsbatchv20160810State::terminated_attempt_ends_at`]). What its work
//! would have come to does not end it earlier — the service already knows that work does not
//! finish inside the allowance ([`super::attempt_work`]) — and the instant the job REPORTS as
//! its `stoppedAt` is the deadline `attemptDurationSeconds` names, so a terminated attempt
//! reports exactly the duration the request allowed it. The end of the job stops the task it
//! was running as ([`super::ecs_task`]), and the program this service performs itself is
//! stopped where the deadline falls inside it
//! ([`super::container_run::ContainerRun::StoppedForItsDeadline`]), so the lines either one
//! delivered are exactly the ones its container wrote before the attempt ran out of time.
//!
//! That deadline is the instant THIS job reports for its own work, and nothing else is
//! scheduled from it: the duration an attempt was allowed is compared against the work's own
//! account of its duration ([`super::attempt_work`]), so the deadline can still be ahead of
//! the clock, while the capacity this job gives back is free from the instant its terminal
//! status was written and the jobs that were waiting for it are owed their placement from
//! there (`ComAmazonawsBatchAwsbatchv20160810State::settled_at`).

use super::*;

/// The `statusReason` of a job whose attempt ran out of the time its `timeout` allowed it.
///
/// Fixed text with no variable part: it names the failure class — the attempt's duration
/// exceeding the timeout the request asked for — and nothing of the job, the way AWS Batch
/// words the end of an attempt it terminated for its timeout.
pub const ATTEMPT_TIMEOUT_REASON: &str = "Job attempt duration exceeded timeout";

/// How long an attempt this service is going to TERMINATE for its timeout is run for, at most,
/// before the end is written — in milliseconds.
///
/// THIS SPAN IS THE EMULATOR'S, and it is the one place a job's attempt waits on a real clock.
/// The work of an attempt is performed in COMPRESSED time here (the seconds a program's `sleep`
/// names are its own account of how long it took, [`super::attempt_work`]), so the deadline on
/// that work is reached in compressed time too: an emulator that waited out the whole
/// allowance would spend more clock on a job it is about to terminate than on one it runs to
/// completion.
///
/// What it is sized by is OBSERVABILITY: `JobStatus$RUNNING` is a status a client polls for
/// before it attaches to a job's run, so an attempt the service is going to terminate has to be
/// readable in `RUNNING` by a client polling at AWS's own cadence (a handful of seconds) rather
/// than between two of its reads. The INSTANTS the job reports are not shortened by it: a
/// terminated attempt's `stoppedAt` is the deadline its own `attemptDurationSeconds` names
/// ([`Self::attempt_deadline`]), so `stoppedAt - startedAt` is exactly the duration the request
/// asked for.
pub const TERMINATED_ATTEMPT_RUNS_FOR_MILLIS: i64 = 20_000;

impl ComAmazonawsBatchAwsbatchv20160810State {
    /// The instant `id`'s current attempt runs out of the time its `timeout` allows it, or
    /// `None` when nothing bounds it.
    ///
    /// `None` for a job in a terminal status (there is no attempt left to terminate), for one
    /// that stated no `timeout.attemptDurationSeconds`, and for one whose attempt has not
    /// STARTED — the member is "measured from the job attempt's `startedAt` timestamp", so an
    /// attempt with no such instant has nothing to measure from and a job still waiting to be
    /// placed is never timed out.
    ///
    /// Measured from the attempt that is still OPEN where there is one, so a later attempt
    /// gets the whole duration over again rather than inheriting the first one's deadline, and
    /// from the job's own `startedAt` otherwise — the same instant for a job that has had
    /// exactly one attempt, and the fresh one for every attempt a retry strategy re-queued the
    /// job for ([`super::job_retries`]).
    pub(super) fn attempt_deadline(&self, id: &str) -> Option<i64> {
        let job = self.jobs.get(id)?;
        if is_terminal_status(&job.status) {
            return None;
        }
        let seconds = job.timeout.as_ref()?.attempt_duration_seconds?;
        if seconds <= 0 {
            return None;
        }
        let started_at = job
            .attempts
            .last()
            .filter(|attempt| attempt.ended_at.is_none())
            .and_then(|attempt| attempt.started_at)
            .or(job.started_at)?;
        Some(started_at.saturating_add(i64::from(seconds).saturating_mul(1_000)))
    }

    /// The instant the clock ENDS `id`'s attempt for its timeout, for an attempt whose work
    /// does not finish inside the allowance ([`super::attempt_work`]) — and `None` for a job
    /// with no such attempt.
    ///
    /// The attempt's own start plus the lesser of its allowance and
    /// [`TERMINATED_ATTEMPT_RUNS_FOR_MILLIS`]: the end is owed by the clock, so the attempt is
    /// readable in `RUNNING` until it falls, and the span it waits is the compressed one this
    /// emulator performs the attempt's work in. The instant the job then REPORTS is the
    /// deadline `attemptDurationSeconds` names ([`Self::attempt_deadline`]) and not this one,
    /// so what a reader sees of a terminated attempt is the duration the request asked for.
    pub(super) fn terminated_attempt_ends_at(&self, id: &str) -> Option<i64> {
        let job = self.jobs.get(id)?;
        let allowance = Self::attempt_allowance_millis(job)?;
        let started_at = job
            .attempts
            .last()
            .filter(|attempt| attempt.ended_at.is_none())
            .and_then(|attempt| attempt.started_at)
            .or(job.started_at)?;
        Some(started_at.saturating_add(allowance.min(TERMINATED_ATTEMPT_RUNS_FOR_MILLIS)))
    }

    /// Point `id`'s clock-owed transition at `due`, or at its attempt's deadline when that
    /// falls first.
    ///
    /// Used wherever a job that is RUNNING its attempt is given its next instant: the timeout
    /// is a deadline on the attempt, so it has to be able to end the job before whatever step
    /// was owed next — otherwise a job whose next step is further off than its own timeout
    /// would outlive the deadline by the length of that step.
    pub(super) fn set_job_due_bounded_by_attempt_deadline(&mut self, id: &str, due: i64) {
        let bounded = match self.attempt_deadline(id) {
            Some(deadline) => due.min(deadline),
            None => due,
        };
        self.set_job_due(id, Some(bounded));
    }

    /// End `id` at `deadline`, the instant its attempt ran out of the time its `timeout`
    /// allowed it.
    ///
    /// "Batch terminates your jobs if they aren't finished": the job was TERMINATED, which is
    /// what `JobDetail$isTerminated` ("indicates whether the job is terminated") reports, and
    /// it is put in the terminal `FAILED` with [`ATTEMPT_TIMEOUT_REASON`] through the ONE
    /// terminal path ([`Self::finish_job`]) — so the attempt it was running is closed with the
    /// same reason and the same instant, its `stoppedAt` is written, the consumable resources
    /// and the compute capacity it held are released, and the task it was running as is
    /// stopped with it ([`super::ecs_task`], which ends the task of a job that has gone
    /// terminal).
    pub(super) fn time_out_attempt(&mut self, id: &str, deadline: i64) {
        if let Some(job) = self.jobs.get_mut(id) {
            job.is_terminated = true;
        }
        self.finish_job(id, JOB_FAILED, Some(ATTEMPT_TIMEOUT_REASON), deadline);
    }
}
