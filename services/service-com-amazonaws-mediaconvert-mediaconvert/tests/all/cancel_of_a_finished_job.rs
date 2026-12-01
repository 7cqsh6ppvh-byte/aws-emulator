// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of `CancelJob` on a job that has already FINISHED.
//!
//! The rule under test: `CancelJob` is "Permanently cancel a job", so it applies to a job
//! that has not finished — one waiting in its queue or running. A job that has already
//! reached a status it never leaves has no run left to stop, so the call has nothing to do:
//! it answers the operation's own success (HTTP 202 with an empty body,
//! `smithy_query(query="operation",operation="CancelJob")`) and changes NOTHING about the
//! job — not its status, not its finish time, not the failure a failed job recorded, and
//! not which status filter lists it. That is what makes cancel the idempotent cleanup a
//! client can run over a job it no longer wants without first reading that job's status.
//!
//! The rows span the statuses a job can FINISH in — `JobStatus` is "SUBMITTED,
//! PROGRESSING, COMPLETE, CANCELED, or ERROR"
//! (`smithy_query(query="shape",shape="JobStatus")`) and the last three are where a job
//! ends — reached the way a job really reaches each one: cancelled out of a paused queue,
//! run with an input nothing holds, and run to completion over an input this service
//! generates.
//!
//! Each case drives the real restJson1 wire path through the router (the harness is the one
//! `job_lifecycle` builds), so what is asserted is the bytes a client would see.

use serde_json::{json, Value};

use service_com_amazonaws_mediaconvert_mediaconvert::ops::types::JOB_STATUS_VALUES;

use super::job_lifecycle::{settings as job_settings, Emulator, Reply, ROLE, SHORT_SETTLE};
use super::media_probe::{create_bucket, BUCKET};

/// The queue each row submits to, so the status filters can be asserted on the job's own
/// queue as well as across the account.
const QUEUE: &str = "cancel-of-a-finished-job";

/// How a row's job comes to be finished before the cancel under test is sent.
#[derive(Clone, Copy, Debug)]
enum Finish {
    /// Cancelled while its paused queue held it, so it never began: `CANCELED`.
    Cancelled,
    /// Run with an input nothing holds, so its run failed: `ERROR`.
    Failed,
    /// Run over an input this service generates, so its run wrote every output the graph
    /// describes: `COMPLETE`.
    Completed,
}

/// `GET /2017-08-29/jobs?<query>` — the ids that filter reports.
async fn listed_ids(emulator: &Emulator, query: &str) -> Vec<String> {
    let listed = emulator
        .send("GET", &format!("/2017-08-29/jobs?{query}"), None)
        .await;
    assert_eq!(
        listed.status, 200,
        "ListJobs {query} must answer HTTP 200, got {} with body {}",
        listed.status, listed.body
    );
    listed
        .at("/jobs")
        .as_array()
        .map(|jobs| {
            jobs.iter()
                .map(|job| job["id"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The job the row submits, and the emulator it is submitted to.
async fn submit(finish: Finish) -> (Emulator, String) {
    // A settle span short enough that a row which runs its job finishes inside the case.
    let emulator = Emulator::with_settle_span(SHORT_SETTLE)
        .mount(service_com_amazonaws_s3_amazons3::EmulatedService::new);
    create_bucket(&emulator).await;

    let request = match finish {
        Finish::Cancelled => {
            // Held `PAUSED` so the job never begins: `QueueStatus`'s own documentation says
            // a paused queue's jobs won't begin, so the cancel is what ends this job.
            let queue = emulator
                .create_queue(json!({ "name": QUEUE, "status": "PAUSED" }))
                .await;
            assert_eq!(
                queue.status, 201,
                "the fixture queue must be created, got {} with body {}",
                queue.status, queue.body
            );
            json!({
                "role": ROLE,
                "queue": QUEUE,
                "settings": job_settings("s3://example-bucket/in/a.mp4", "_a")
            })
        }
        // No object is stored under that URL, so the input cannot be read and the run
        // fails.
        Finish::Failed => json!({
            "role": ROLE,
            "queue": QUEUE,
            "settings": job_settings("s3://example-bucket/in/a.mp4", "_a")
        }),
        // An input this service generates, written into a bucket that exists, so the run
        // produces the output the graph describes.
        Finish::Completed => json!({
            "role": ROLE,
            "queue": QUEUE,
            "settings": {
                "inputs": [{ "videoGenerator": { "duration": 200 } }],
                "outputGroups": [{
                    "name": "File Group",
                    "outputs": [{
                        "nameModifier": "_done",
                        "containerSettings": { "container": "MP4" }
                    }],
                    "outputGroupSettings": {
                        "type": "FILE_GROUP_SETTINGS",
                        "fileGroupSettings": {
                            "destination": format!("s3://{BUCKET}/cancel-of-a-finished-job/movie")
                        }
                    }
                }]
            }
        }),
    };

    // Every row but the first runs its job, so its queue has to let the job begin.
    if !matches!(finish, Finish::Cancelled) {
        let queue = emulator.create_queue(json!({ "name": QUEUE })).await;
        assert_eq!(
            queue.status, 201,
            "the fixture queue must be created, got {} with body {}",
            queue.status, queue.body
        );
    }

    let created = emulator.create_job(request).await;
    assert_eq!(
        created.status, 201,
        "the fixture job must be created, got {} with body {}",
        created.status, created.body
    );
    let id = created.string("/job/id");
    (emulator, id)
}

/// Assert `reply` is `CancelJob`'s own success: HTTP 202 with no output members and no
/// error.
fn assert_accepted(case: &str, attempt: usize, reply: &Reply) {
    assert_eq!(
        reply.status, 202,
        "case {case:?} cancel #{attempt}: expected HTTP 202, got {} with body {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type, None,
        "case {case:?} cancel #{attempt}: expected no error, got {:?} with body {}",
        reply.error_type, reply.body
    );
    assert!(
        reply.body.is_null() || reply.body == json!({}),
        "case {case:?} cancel #{attempt}: CancelJob models an empty output, got body {}",
        reply.body
    );
}

/// Cancelling a job that has already finished is accepted and changes nothing — whichever
/// status the job finished in, and however many times the cancel is sent.
#[tokio::test]
async fn cancelling_a_job_that_has_already_finished_is_accepted_and_changes_nothing() {
    for (case, finish, status) in [
        (
            "a job cancelled while its paused queue held it",
            Finish::Cancelled,
            "CANCELED",
        ),
        (
            "a job whose run failed because its input does not exist",
            Finish::Failed,
            "ERROR",
        ),
        (
            "a job whose run wrote every output it describes",
            Finish::Completed,
            "COMPLETE",
        ),
    ] {
        let (emulator, id) = submit(finish).await;

        if matches!(finish, Finish::Cancelled) {
            let cancelled = emulator.cancel_job(&id).await;
            assert_accepted(case, 0, &cancelled);
        }
        // The CONDITION, not a duration: the row's job is finished when the store the
        // handlers write to says so, so no case depends on how fast the machine is.
        emulator.await_run(case, &id).await;

        let finished = emulator.get_job(&id).await;
        assert_eq!(
            finished.status, 200,
            "case {case:?}: GetJob must answer HTTP 200, got {} with body {}",
            finished.status, finished.body
        );
        assert_eq!(
            finished.string("/job/status"),
            status,
            "case {case:?}: the job must finish in {status}, got {}",
            finished.body
        );
        if matches!(finish, Finish::Failed) {
            // A failed job carries the failure it recorded, which the cancel must leave
            // exactly where it is: `Job$ErrorCode` is an integer and `Job$ErrorMessage` the
            // reason.
            assert!(
                finished.at("/job/errorCode").as_i64().is_some(),
                "case {case:?}: a failed job must carry a numeric ErrorCode, got {}",
                finished.body
            );
            assert!(
                !finished.string("/job/errorMessage").is_empty(),
                "case {case:?}: a failed job must carry an ErrorMessage, got {}",
                finished.body
            );
        }
        let as_it_finished: Value = finished.at("/job").clone();

        for attempt in 1..=3 {
            let accepted = emulator.cancel_job(&id).await;
            assert_accepted(case, attempt, &accepted);

            // Nothing moved: the job a later caller reads is byte for byte the one that
            // finished — its status, its timing and the failure it recorded included.
            let after = emulator.get_job(&id).await;
            assert_eq!(
                after.at("/job"),
                &as_it_finished,
                "case {case:?} cancel #{attempt}: the job must be untouched, got {}",
                after.body
            );

            // And the status filters agree with it: the job is listed under the status it
            // finished in and under no other — a cancel that answered 202 did not make it
            // CANCELED — whether the listing is filtered by status alone or by the job's
            // own queue as well.
            for filter in JOB_STATUS_VALUES {
                for query in [
                    format!("status={filter}"),
                    format!("queue={QUEUE}&status={filter}"),
                ] {
                    let ids = listed_ids(&emulator, &query).await;
                    assert_eq!(
                        ids.contains(&id),
                        *filter == status,
                        "case {case:?} cancel #{attempt}: ListJobs {query} must {} the job, \
                         got {ids:?}",
                        if *filter == status { "list" } else { "not list" }
                    );
                }
            }
        }
    }
}
