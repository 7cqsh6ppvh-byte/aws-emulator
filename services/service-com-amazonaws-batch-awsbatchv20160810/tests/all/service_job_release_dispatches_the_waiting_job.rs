// SPDX-License-Identifier: CC0-1.0

//! WHEN the service job waiting for a held capacity unit is dispatched on it, end to end over
//! the wire against Batch, SageMaker AI and Amazon S3 on one shared engine.
//!
//! RULE under test: **the release of the capacity a dispatched service job was holding IS the
//! instant the job that was waiting for it is placed.** A job held back by
//! `CapacityLimit$maxCapacity` waits where a service job waits — `RUNNABLE`, reported at the
//! front of its own quota share by `GetJobQueueSnapshot` — for as long as the unit is taken,
//! so by the time the unit comes back that status has been observable for the whole wait and
//! the clock owes the job nothing further: the FIRST read a client takes after the release
//! reports it dispatched, with no re-submission of its own and a `startedAt` no earlier than
//! the instant the unit was given back. A further span there is a span no client's own run
//! can be sure of waiting out, which is what makes the withhold-and-release differential
//! unobservable: a caller that frees a unit and then reads the job it freed is told that job
//! is still queued.
//!
//! The rows differ along WHAT releases the unit — a `TerminateServiceJob` on the holder, and
//! the holder's own work running to its end — because the release is owed by the release and
//! not by whichever of the two caused it.
//!
//! Nothing here sleeps for a transition outside a poll loop and nothing asserts on elapsed
//! wall clock: each wait looks again for the CONDITION under a deadline many spans wide, and
//! the orderings are read off the instants the SERVICE reports.

use serde_json::json;

use crate::service_job_occupancy_outlasts_a_clients_own_steps::{
    described, estate, polled_until_status, status_of, submit, Emulator, BUCKET, HOLDER_WORKS_FOR,
    QUEUED,
};

/// How the unit the holder has is given back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Releases {
    /// A `TerminateServiceJob` ends the holder while its work is still being done.
    TerminateServiceJob,
    /// The holder's own work runs to its end.
    ItsOwnWork,
}

/// One row: what releases the unit, and how many seconds the holder's container states its
/// work takes — wide enough either way that the claimant is queued behind it first.
struct Row {
    case: &'static str,
    suffix: &'static str,
    releases: Releases,
    holder_works_for: u64,
}

/// The rows.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the unit is released by a TerminateServiceJob on the holder",
            suffix: "relterm",
            releases: Releases::TerminateServiceJob,
            holder_works_for: HOLDER_WORKS_FOR,
        },
        Row {
            case: "the unit is released by the holder's own work ending",
            suffix: "relown",
            releases: Releases::ItsOwnWork,
            holder_works_for: 5,
        },
    ]
}

/// RULE: the first read after the unit comes back reports the job that was waiting for it as
/// dispatched, with no re-submission and a `startedAt` no earlier than the release.
#[tokio::test]
async fn the_release_of_a_held_unit_is_when_the_job_waiting_for_it_is_dispatched() {
    for row in &rows() {
        let case = row.case;
        let emulator = Emulator::new();
        emulator.given_bucket(BUCKET).await;
        let (queue, holding, waiting) = estate(&emulator, case, row.suffix).await;

        // The holder takes the sole unit the service environment publishes.
        let holder = submit(
            &emulator,
            case,
            &queue,
            &holding,
            &format!("sjhold{}", row.suffix),
            Some(row.holder_works_for),
        )
        .await;
        polled_until_status(&emulator, case, &holder, &["RUNNING"]).await;

        // The claimant asks for the same unit, so it is queued behind the holder — the state
        // it stays in for as long as the unit is taken, and the one it is released FROM.
        let waiter = submit(
            &emulator,
            case,
            &queue,
            &waiting,
            &format!("sjwait{}", row.suffix),
            None,
        )
        .await;
        let queued = polled_until_status(&emulator, case, &waiter, &["RUNNABLE"]).await;
        assert!(
            QUEUED.contains(&status_of(&queued).as_str()),
            "case {case:?}: the sole unit is allocated to the other share, so this job must \
             stay queued rather than be dispatched, got {queued}"
        );

        // The unit comes back: by the caller's terminate, or by the holder's own work ending
        // — whichever this row is about. Either way the read that OBSERVES the holder
        // terminal is the one the release happened on.
        if row.releases == Releases::TerminateServiceJob {
            emulator
                .batch(
                    case,
                    "/v1/terminateservicejob",
                    json!({"jobId": &holder, "reason": "the caller asked for it"}),
                )
                .await;
        }
        let ended = polled_until_status(&emulator, case, &holder, &["SUCCEEDED", "FAILED"]).await;
        let released_at = ended["stoppedAt"].as_i64().unwrap_or_else(|| {
            panic!("case {case:?}: a job that ended reports when it stopped, got {ended}")
        });

        // ONE further read — not a poll loop: the release itself is when the waiting job is
        // placed, so this read already reports it dispatched.
        let dispatched = described(&emulator, case, &waiter).await;
        assert_eq!(
            status_of(&dispatched),
            "RUNNING",
            "case {case:?}: the unit came back at {released_at}, so the first read after that \
             reports the job that was waiting for it as dispatched, got {dispatched}"
        );
        let started_at = dispatched["startedAt"].as_i64().unwrap_or_else(|| {
            panic!("case {case:?}: a dispatched job reports when its work started, got \
                    {dispatched}")
        });
        assert!(
            started_at >= released_at,
            "case {case:?}: the freed job starts no earlier than the unit was given back, got \
             {started_at} after {released_at} in {dispatched}"
        );
        // It is the job the client already submitted — nothing re-submitted it, and the
        // attempt it records is the one this dispatch started.
        assert_eq!(
            dispatched["jobId"].as_str(),
            Some(waiter.as_str()),
            "case {case:?}: the dispatched job is the one already submitted, got {dispatched}"
        );
        assert_eq!(
            dispatched
                .pointer("/latestAttempt/serviceResourceId/name")
                .and_then(serde_json::Value::as_str),
            Some("TrainingJobArn"),
            "case {case:?}: the dispatch started an attempt of the work, got {dispatched}"
        );
    }
}
