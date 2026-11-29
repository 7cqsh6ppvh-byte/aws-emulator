// SPDX-License-Identifier: CC0-1.0

//! The `Glue Job State Change` delivery of a job run that comes to rest, read by a consumer
//! that LONG-POLLS its queue — the read mode a client waiting on an event uses.
//!
//! The rule under test: what EventBridge hands an SQS target is an ordinary message on that
//! queue, so WHICH read mode the consumer uses changes nothing about what it observes. A
//! `ReceiveMessage` carrying a `WaitTimeSeconds` "waits for a message to arrive in the queue
//! before returning … If a message is available, the call returns sooner than
//! `WaitTimeSeconds`" (`ReceiveMessageRequest$WaitTimeSeconds`), so a consumer that is already
//! waiting when the run's terminal transition is delivered is answered that message, and a
//! consumer that polls without waiting at all is answered the same one; a target whose queue
//! policy withholds the send is answered nothing, however long each of its receives waits.
//!
//! The rows are the `WaitTimeSeconds` the consumer asks for, which is what the rule
//! generalises over: no wait at all, and three waits up to the largest one Amazon SQS takes.
//! Their source is the range the queue attribute that carries the same meaning publishes
//! (`ReceiveMessageWaitTimeSeconds`, 0 to 20 seconds), and the recorded case — a consumer
//! reading with `WaitTimeSeconds` 2 — is one of them. Every row reads the SAME run's
//! publication, from its own target of one rule, so a message that reached the wrong queue or
//! that only one read mode can see is visible as such.
//!
//! What this suite pins beside its siblings: [`crate::job_run_event_target_permission`] decides
//! the per-target permission boundary and [`crate::job_run_state_change_events`] the
//! publication itself, both read with receives that wait for nothing. Here the consumers are
//! reading CONCURRENTLY, from the instant the run was started — so the deliveries land while
//! those receives are in flight, which is how a client that waits on an event reads it. The
//! queues, the rule, the role and the drains are the ones that module already owns; only the
//! read mode is this suite's own.
//!
//! Every wait here is a poll for the CONDITION it waits on against a generous deadline, the
//! absence is bounded by a COUNT of long polls rather than by a span of this host's clock, and
//! nothing asserts on how long anything took.

use serde_json::{json, Value};

use crate::job_run_event_target_permission::{
    delivered_envelope_reading_with, drain_reading_with, emulator_with_a_bus_and_iam, given_role,
    given_rule, grant_delivery_from, EVENT_SOURCE, JOB_STATE_CHANGE, PER_RECEIVE,
};
use crate::job_run_state_change_events::given_queue;
use crate::job_script_execution::{create_bucket, stage_script, SCRIPTS};
use crate::wire::ok;

/// The `JobRunState` a run whose script exited cleanly comes to rest in, spelled out here
/// rather than imported so a wrong constant in the implementation cannot make this pass.
const SUCCEEDED: &str = "SUCCEEDED";

/// The script the job runs: it prints and ends with an exit status of zero, which is what a
/// succeeding `pythonshell` job does.
const EXITS_CLEANLY: &str = "print('ok')\n";

/// The `WaitTimeSeconds` each row's consumer reads with.
///
/// The bounds are the ones the queue attribute of the same meaning publishes —
/// `ReceiveMessageWaitTimeSeconds` is "the length of time, in seconds, for which a
/// ReceiveMessage action waits for a message to arrive. Valid values: An integer from 0 to 20
/// seconds" (`QueueAttributeName`) — so the rows are no wait, the shortest wait, the recorded
/// case's wait, and the largest wait a receive may ask for.
const WAITS: [i32; 4] = [0, 1, 2, 20];

/// How the ABSENCE on the withheld target is bounded: that many long polls, each waiting
/// [`ABSENCE_WAIT`] seconds inside the service, all made after every admitted target has its
/// delivery. A count of waits rather than a span of this host's clock, so a loaded host spends
/// the same number of waits and reaches the same verdict.
const ABSENCE_ROUNDS: usize = 3;
const ABSENCE_WAIT: i32 = 1;

/// A run that comes to rest is observed by every consumer of an admitted target whatever read
/// mode it uses, including one already waiting out a long poll when the delivery arrives — and
/// by no consumer of the sibling target whose queue policy withholds the send.
#[tokio::test]
async fn a_long_polling_consumer_reads_the_runs_state_change() {
    let router = emulator_with_a_bus_and_iam();
    create_bucket(&router).await;
    let role = given_role(&router).await;

    let job_name = "job_run_long_poll_consumer";
    let location = stage_script(&router, &format!("{SCRIPTS}{job_name}.py"), EXITS_CLEANLY).await;

    // One admitted target per row, plus the sibling target that has granted EventBridge
    // nothing at all — all of them targets of the ONE rule that matches this run.
    let mut admitted: Vec<(String, String)> = Vec::with_capacity(WAITS.len());
    for wait in WAITS {
        admitted.push(given_queue(&router, &format!("glue-job-events-wait-{wait}")).await);
    }
    let (withheld_url, withheld_arn) = given_queue(&router, "glue-job-events-wait-withheld").await;

    let mut targets: Vec<String> = admitted.iter().map(|(_, arn)| arn.clone()).collect();
    targets.push(withheld_arn);
    let rule_arn = given_rule(
        &router,
        "glue-job-state-change-long-poll",
        json!({
            "source": [EVENT_SOURCE],
            "detail-type": [JOB_STATE_CHANGE],
            "detail": { "jobName": [job_name], "state": [SUCCEEDED] },
        }),
        &targets,
    )
    .await;
    for (url, queue_arn) in &admitted {
        grant_delivery_from(&router, url, queue_arn, &rule_arn).await;
    }

    ok(
        &router,
        "CreateJob",
        &json!({
            "Name": job_name,
            "Role": role,
            "Command": {
                "Name": "pythonshell",
                "PythonVersion": "3.9",
                "ScriptLocation": location,
            },
            "MaxCapacity": 0.0625,
            "Timeout": 5,
        }),
    )
    .await;
    let started = ok(&router, "StartJobRun", &json!({ "JobName": job_name })).await;
    let run_id = started["JobRunId"]
        .as_str()
        .unwrap_or_else(|| panic!("StartJobRun must answer a JobRunId, got {started}"))
        .to_string();

    // The consumers read AT ONCE, each in its own read mode and from the instant the run was
    // started — so the run is still in flight when the receives that wait begin, and the
    // deliveries land while they are waiting.
    let cases: Vec<String> = WAITS
        .iter()
        .map(|wait| format!("a consumer reading with WaitTimeSeconds {wait}"))
        .collect();
    let (first, second, third, fourth) = tokio::join!(
        delivered_envelope_reading_with(
            &router,
            &cases[0],
            &admitted[0].0,
            WAITS[0],
            PER_RECEIVE
        ),
        delivered_envelope_reading_with(
            &router,
            &cases[1],
            &admitted[1].0,
            WAITS[1],
            PER_RECEIVE
        ),
        delivered_envelope_reading_with(
            &router,
            &cases[2],
            &admitted[2].0,
            WAITS[2],
            PER_RECEIVE
        ),
        delivered_envelope_reading_with(
            &router,
            &cases[3],
            &admitted[3].0,
            WAITS[3],
            PER_RECEIVE
        ),
    );

    for (case, envelope) in cases.iter().zip([first, second, third, fourth]) {
        assert_eq!(
            envelope["source"], json!(EVENT_SOURCE),
            "case {case:?}: expected source {EVENT_SOURCE:?}, got {envelope}"
        );
        assert_eq!(
            envelope["detail-type"], json!(JOB_STATE_CHANGE),
            "case {case:?}: expected detail-type {JOB_STATE_CHANGE:?}, got {envelope}"
        );
        let detail = envelope["detail"].clone();
        assert_eq!(
            detail["jobName"], json!(job_name),
            "case {case:?}: the detail must name the job, got {detail}"
        );
        assert_eq!(
            detail["jobRunId"], json!(run_id),
            "case {case:?}: the detail must name the run, got {detail}"
        );
        assert_eq!(
            detail["state"], json!(SUCCEEDED),
            "case {case:?}: expected the run to come to rest in {SUCCEEDED:?}, got {detail}"
        );
    }

    // Every admitted target has its delivery, so the publication has happened: the sibling
    // target is empty because the send to it was WITHHELD, not because nothing has arrived yet.
    for round in 0..ABSENCE_ROUNDS {
        let case = format!("round {round} on the target with no resource policy");
        let withheld =
            drain_reading_with(&router, &withheld_url, ABSENCE_WAIT, PER_RECEIVE).await;
        assert!(
            withheld.is_empty(),
            "case {case:?}: a target queue with no resource policy receives nothing, got \
             {withheld:?}"
        );
    }

    // What the consumers read is what Glue reports about the same run: it came to rest having
    // failed at nothing, so it carries no `JobRun$ErrorMessage` at all — a client that restarts
    // a run while its terminal record reports an error restarts nothing here.
    let reported = ok(
        &router,
        "GetJobRun",
        &json!({ "JobName": job_name, "RunId": run_id }),
    )
    .await;
    let run = reported["JobRun"].clone();
    assert_eq!(
        run["JobRunState"], json!(SUCCEEDED),
        "the run of a script that exits cleanly must report {SUCCEEDED:?}, got {run}"
    );
    assert_eq!(
        run["ErrorMessage"], Value::Null,
        "a run that failed at nothing must report no ErrorMessage, got {run}"
    );
}
