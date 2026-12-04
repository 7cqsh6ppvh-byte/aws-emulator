// SPDX-License-Identifier: CC0-1.0

//! WHEN a cancel of ONE job execution may proceed, and how one that may not is refused.
//!
//! `CancelJobExecution$statusDetails` is "a collection of name/value pairs that describe
//! the status of the job execution … You can specify at most 10 name/value pairs", whose
//! bounds are the shared store's and whose pair-count refusal this plane words itself
//! ([`status_details_refusal`]).
//!
//! `CancelJobExecution$force` states when one execution may be cancelled: "If true the
//! job execution will be canceled if it has status IN_PROGRESS or QUEUED, otherwise the
//! job execution will be canceled only if it has status QUEUED. If you attempt to cancel
//! a job execution that is IN_PROGRESS, and you do not set force to true, then an
//! InvalidStateTransitionException will be thrown." An execution that has already
//! finished moves no further either (the move the shared store refuses,
//! `service_common::iot_job_executions::transition_refusal`), and both are the same
//! modelled 409 reported in the SAME sentence — this operation's one statement that the
//! addressed execution cannot be cancelled ([`uncancelable_job_execution_message`]) —
//! because they are one error class of one operation, not two.
//! `expectedVersion` is the optimistic-concurrency guard in front of both: "Each time
//! you update the job execution, its version is incremented. If the version of the job
//! execution stored in Jobs does not match, the update is rejected", which this model
//! gives its own `VersionConflictException` (HTTP 409).

use ::std::collections::HashMap;

use ::service_common::iot_job_executions::{
    check_status_details, JobExecutionRecord, MAX_STATUS_DETAIL_PAIRS, STATUS_CANCELED,
    STATUS_IN_PROGRESS,
};

/// The member a `statusDetails` refusal names, as the model spells it on the wire
/// (`CancelJobExecution$statusDetails`).
const STATUS_DETAILS_MEMBER: &str = "statusDetails";

/// How this plane refuses a `statusDetails` map holding more name/value pairs than a job
/// execution may hold.
///
/// The fixed text is this plane's clause for an inadmissible status-details map, stated
/// over the member the model names and the published maximum the map may hold
/// ([`MAX_STATUS_DETAIL_PAIRS`] — `statusDetails` is "a collection of name/value pairs …
/// You can specify at most 10 name/value pairs"), and nothing of the map the request
/// carried is echoed back.
pub fn too_many_status_details_message() -> String {
    format!(
        "Invalid status details cause Value at '{STATUS_DETAILS_MEMBER}' failed to satisfy \
         constraint: Member must have less than {MAX_STATUS_DETAIL_PAIRS} entries"
    )
}

/// Why a request's `statusDetails` is a map no job execution may hold, or `None` while the
/// map is one a record admits — the whole request-level check of the member, decided from
/// the request alone.
///
/// The BOUNDS are the shared store's ([`check_status_details`]: the pair count, each
/// name's own key shape and the published ceiling on a value), so no plane can admit a map
/// another would refuse. What belongs to THIS plane is the wording of the pair-count
/// refusal, which is the one of them its own recorded refusal states
/// ([`too_many_status_details_message`]); the remaining bounds carry the shared store's
/// reason, which states which pair broke which of them.
pub fn status_details_refusal(details: Option<&HashMap<String, String>>) -> Option<String> {
    let details = details?;
    if details.len() > MAX_STATUS_DETAIL_PAIRS {
        return Some(too_many_status_details_message());
    }
    check_status_details(Some(details)).err()
}

/// Why a cancel of ONE job execution is refused, as the modelled error that refusal is
/// reported under — so the handler chooses no error class of its own.
#[derive(Debug)]
pub enum CancelJobExecutionRefusal {
    /// The `expectedVersion` the request named is not the version the record is at:
    /// `VersionConflictException` (HTTP 409).
    VersionConflict(String),
    /// The execution's own status refuses the move to `CANCELED`:
    /// `InvalidStateTransitionException` (HTTP 409).
    InvalidStateTransition(String),
}

/// Why a cancel of `record` is refused, or `None` while it may proceed.
///
/// The guard comes first and is an EXACT match, not a floor: a version from the future is
/// as wrong as a stale one, and it is decided before anything is written so a rejected
/// cancel leaves the execution exactly as it was. Then the record's own lifecycle: a
/// finished execution moves no further (the move the shared store refuses), and an
/// execution a device has taken up is cancelled only when the request forced it. Both are
/// one status refusal of one operation, so both are stated in this operation's own
/// sentence for an execution it cannot cancel.
pub fn cancel_refusal(
    record: &JobExecutionRecord,
    force: bool,
    expected_version: Option<i64>,
) -> Option<CancelJobExecutionRefusal> {
    if let Some(expected) = expected_version {
        if expected != record.version_number {
            return Some(CancelJobExecutionRefusal::VersionConflict(
                version_conflict_message(
                    &record.thing_name,
                    &record.job_id,
                    expected,
                    record.version_number,
                ),
            ));
        }
    }
    let finished = record.transition_refusal(STATUS_CANCELED).is_some();
    let taken_up_unforced = record.status == STATUS_IN_PROGRESS && !force;
    if finished || taken_up_unforced {
        return Some(CancelJobExecutionRefusal::InvalidStateTransition(
            uncancelable_job_execution_message(&record.thing_name, &record.job_id),
        ));
    }
    None
}

/// How this plane refuses a cancel whose `expectedVersion` is not the version the stored
/// execution is at.
///
/// The fixed text is this plane's clause for a stale optimistic-concurrency guard; its
/// variable parts are the pair the request addressed and BOTH versions — the one the
/// service holds and the one the request expected — so a client learns the version to
/// retry with without a separate read.
pub fn version_conflict_message(
    thing_name: &str,
    job_id: &str,
    expected: i64,
    stored: i64,
) -> String {
    format!(
        "Job execution for thing {thing_name} within job {job_id} is at version {stored}, \
         not the expected version {expected}."
    )
}

/// How this operation refuses a cancel the addressed execution's own status does not admit
/// — an execution a device has taken up that the request did not force, or one that has
/// already finished.
///
/// The sentence is FIXED: its only variable parts are the pair the request addressed —
/// the thing and the job, both taken from the request path — and it states neither the
/// status the execution is in nor what a caller might do instead, so every refusal of this
/// class reads the same whichever status produced it and a client keying on the text
/// branches on the error class rather than on a status clause.
pub fn uncancelable_job_execution_message(thing_name: &str, job_id: &str) -> String {
    format!("Job execution for thing {thing_name} within job {job_id} cannot be canceled.")
}
