// SPDX-License-Identifier: CC0-1.0

//! A PROBE of the whole fair-share quota lifecycle, driven by a client that polls on its own
//! coarse cadence rather than as fast as the emulator will answer.
//!
//! RULE under test: every move this lifecycle makes is one the CLOCK owes, so a client that
//! looks again on a cadence of its own — seconds apart, as an SDK waiter does — reaches every
//! milestone of it: the queue and the shares settle `VALID`, the first share's job is dispatched
//! and holds the service environment's sole capacity unit while the other share's job stays
//! queued behind it, terminating the holder dispatches that queued job with no re-submission,
//! and the estate then comes back down — each share, then the queue, then the service
//! environment — leaving nothing of itself behind. Nothing in the walk needs the client to look
//! more often than that: a window a coarse look falls through is a window no client can observe.
//!
//! The harness, the payloads and the estate are the ones
//! `service_job_occupancy_outlasts_a_clients_own_steps` builds, so the two suites cannot drift
//! apart; what this one adds is the CADENCE and the teardown leg.
//!
//! Nothing here asserts on elapsed wall clock and nothing sleeps for a transition: every wait
//! looks again until its CONDITION holds, under a deadline many spans wide.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::service_job_occupancy_outlasts_a_clients_own_steps::{
    described, estate, polled_until_status, status_of, submit, Emulator, BUCKET, HOLDER_WORKS_FOR,
    QUEUED,
};

/// How coarsely the client of this suite looks again: whole seconds, which is the cadence an
/// SDK waiter polls on. Nothing is timed against it — it is the interval every window of this
/// lifecycle has to outlast.
const CADENCE: Duration = Duration::from_secs(3);

/// How long one wait keeps looking before the suite calls the emulator broken. Far longer than
/// the whole walk, so it bounds a lifecycle that never settles rather than the condition a step
/// waits for.
const DEADLINE: Duration = Duration::from_secs(180);

/// The `ServiceJobStatus` members nothing leaves on its own.
const TERMINAL: [&str; 2] = ["SUCCEEDED", "FAILED"];

/// Look again on the coarse cadence until `check` holds of what `uri` answers, and answer that
/// read.
async fn polled(
    emulator: &Emulator,
    case: &str,
    what: &str,
    uri: &str,
    body: serde_json::Value,
    check: fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = emulator.batch(case, uri, body.clone()).await;
        if check(&read) {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what}, last read {read}"
        );
        tokio::time::sleep(CADENCE).await;
    }
}

/// Whether a `DescribeJobQueues` answer reports its one queue `VALID`.
fn queue_is_valid(read: &serde_json::Value) -> bool {
    read["jobQueues"][0]["status"].as_str() == Some("VALID")
}

/// Whether a `DescribeQuotaShare` answer reports the share `VALID`.
fn share_is_valid(read: &serde_json::Value) -> bool {
    read["status"].as_str() == Some("VALID")
}

/// Whether a `ListQuotaShares` answer reports no share at all.
fn no_shares(read: &serde_json::Value) -> bool {
    read["quotaShares"]
        .as_array()
        .is_some_and(|shares| shares.is_empty())
}

/// Whether a `DescribeJobQueues` answer reports no queue at all.
fn no_queues(read: &serde_json::Value) -> bool {
    read["jobQueues"]
        .as_array()
        .is_some_and(|queues| queues.is_empty())
}

/// Whether a `DescribeServiceEnvironments` answer reports no environment at all.
fn no_environments(read: &serde_json::Value) -> bool {
    read["serviceEnvironments"]
        .as_array()
        .is_some_and(|environments| environments.is_empty())
}

/// RULE: a client polling on its own coarse cadence reaches every milestone of the fair-share
/// quota lifecycle — dispatch, the occupancy the holder keeps, the hand-over its end makes, and
/// the teardown of the estate.
#[tokio::test]
async fn a_coarse_polling_client_walks_the_whole_quota_share_lifecycle() {
    let case = "a client polling the quota-share lifecycle on its own cadence";
    let suffix = "coarse";
    let emulator = Emulator::new();
    emulator.given_bucket(BUCKET).await;
    let (queue, holding, waiting) = estate(&emulator, case, suffix).await;
    polled(
        &emulator,
        case,
        "the queue to settle VALID",
        "/v1/describejobqueues",
        json!({"jobQueues": [&queue]}),
        queue_is_valid,
    )
    .await;
    let shares = emulator
        .batch(case, "/v1/listquotashares", json!({"jobQueue": &queue}))
        .await;
    let share_arns: Vec<String> = shares["quotaShares"]
        .as_array()
        .map(|listed| {
            listed
                .iter()
                .filter_map(|entry| entry["quotaShareArn"].as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        share_arns.len(),
        2,
        "case {case:?}: expected the queue to carry both shares, got {shares}"
    );
    for arn in &share_arns {
        polled(
            &emulator,
            case,
            "each share to settle VALID",
            "/v1/describequotashare",
            json!({"quotaShareArn": arn}),
            share_is_valid,
        )
        .await;
    }

    // The holder is dispatched and holds the sole unit while its work is being done.
    let holder = submit(
        &emulator,
        case,
        &queue,
        &holding,
        &format!("sj{suffix}hold"),
        Some(HOLDER_WORKS_FOR),
    )
    .await;
    polled(
        &emulator,
        case,
        "the holder to be dispatched",
        "/v1/describeservicejob",
        json!({"jobId": &holder}),
        |read| read["status"].as_str() == Some("RUNNING"),
    )
    .await;

    // The other share's job asks for the same unit, so nothing dispatches it — and the holder
    // is STILL running when this client, a cadence later, reads them both.
    let waiter = submit(
        &emulator,
        case,
        &queue,
        &waiting,
        &format!("sj{suffix}wait"),
        None,
    )
    .await;
    polled(
        &emulator,
        case,
        "the waiting job to make its own first move",
        "/v1/describeservicejob",
        json!({"jobId": &waiter}),
        |read| read["status"].as_str() == Some("RUNNABLE"),
    )
    .await;
    let waiter_read = described(&emulator, case, &waiter).await;
    assert!(
        QUEUED.contains(&status_of(&waiter_read).as_str()),
        "case {case:?}: the sole unit is allocated to the other share, so this job must stay \
         queued, got {waiter_read}"
    );
    let held = described(&emulator, case, &holder).await;
    assert_eq!(
        status_of(&held),
        "RUNNING",
        "case {case:?}: the holder's work states {HOLDER_WORKS_FOR} seconds, so a client that \
         read the queued job on its own cadence still finds the holder running, got {held}"
    );

    // Ending the holder hands the unit to the job already queued for it.
    emulator
        .batch(
            case,
            "/v1/terminateservicejob",
            json!({"jobId": &holder, "reason": "the caller asked for it"}),
        )
        .await;
    polled(
        &emulator,
        case,
        "the queued job to be dispatched on the freed unit",
        "/v1/describeservicejob",
        json!({"jobId": &waiter}),
        |read| read["status"].as_str() == Some("RUNNING"),
    )
    .await;

    // And the estate comes back down: each share has to be DISABLED before it can go ("you must
    // first disable submissions for the share by updating the state to DISABLED"), then the
    // queue, then the service environment — each removal owed by the clock.
    for arn in &share_arns {
        emulator
            .batch(
                case,
                "/v1/updatequotashare",
                json!({"quotaShareArn": arn, "state": "DISABLED"}),
            )
            .await;
        emulator
            .batch(
                case,
                "/v1/deletequotashare",
                json!({"quotaShareArn": arn}),
            )
            .await;
    }
    polled(
        &emulator,
        case,
        "the queue to hold no share",
        "/v1/listquotashares",
        json!({"jobQueue": &queue}),
        no_shares,
    )
    .await;
    // The job the deleted share carried does not outlive it.
    let ended = polled_until_status(&emulator, case, &waiter, &TERMINAL).await;
    assert!(
        TERMINAL.contains(&status_of(&ended).as_str()),
        "case {case:?}: a service job of a share that has been deleted must end, got {ended}"
    );
    emulator
        .batch(
            case,
            "/v1/updatejobqueue",
            json!({"jobQueue": &queue, "state": "DISABLED"}),
        )
        .await;
    emulator
        .batch(case, "/v1/deletejobqueue", json!({"jobQueue": &queue}))
        .await;
    polled(
        &emulator,
        case,
        "the queue to be gone",
        "/v1/describejobqueues",
        json!({"jobQueues": [&queue]}),
        no_queues,
    )
    .await;
    let environment = format!("se-{suffix}");
    emulator
        .batch(
            case,
            "/v1/updateserviceenvironment",
            json!({"serviceEnvironment": &environment, "state": "DISABLED"}),
        )
        .await;
    emulator
        .batch(
            case,
            "/v1/deleteserviceenvironment",
            json!({"serviceEnvironment": &environment}),
        )
        .await;
    polled(
        &emulator,
        case,
        "the service environment to be gone",
        "/v1/describeserviceenvironments",
        json!({"serviceEnvironments": [&environment]}),
        no_environments,
    )
    .await;
}
