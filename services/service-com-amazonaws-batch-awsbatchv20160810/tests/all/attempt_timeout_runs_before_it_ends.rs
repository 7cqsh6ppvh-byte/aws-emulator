// SPDX-License-Identifier: CC0-1.0

//! An attempt the TIMEOUT is going to terminate is observable while it RUNS, end to end over
//! the wire.
//!
//! RULE under test: `JobTimeout$attemptDurationSeconds` is "the job timeout time (in seconds)
//! that's measured from the job attempt's `startedAt` timestamp. After this time passes, Batch
//! terminates your jobs if they aren't finished" (`smithy_query(query="shape",
//! shape="JobTimeout")`), and `JobDetail$startedAt` is "when the job transitioned from the
//! `STARTING` state to the `RUNNING` state". So the timeout ends an attempt that IS RUNNING:
//! until it ends, the job is readable in `JobStatus$RUNNING` with that `startedAt` on the
//! record — a client polls for `RUNNING` before it attaches to a job's run, so an attempt the
//! service is going to terminate is one that ran — and the end it then gets reports the
//! duration the request allowed it: `FAILED`, `isTerminated` ("indicates whether the job is
//! terminated"), the attempt-timeout `statusReason` on the job and on the attempt, no
//! `ContainerDetail$exitCode` (the container never exited), exactly ONE attempt, and
//! `stoppedAt - startedAt` ("when the job transitioned from the `RUNNING` state to a terminal
//! state") equal to `attemptDurationSeconds`.
//!
//! The rows differ along what the rule generalises over: what the request ALLOWS the attempt
//! (the documented minimum, two minutes, ten minutes, an hour), how far past that allowance
//! the work goes (half again, five times, more than once over), and WHERE the wait stands in
//! the program (the whole program, after a line it wrote, before a step that would have exited
//! non-zero). Every row's verdict follows from the comparison rather than from one pair of
//! numbers, and every instant asserted is read back off the API.
//!
//! Nothing here waits a fixed time: each job is polled for the CONDITION it is waiting on,
//! under one generous deadline, and the only numbers asserted are the ones the job reports.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_batch_awsbatchv20160810::state;

use crate::array_jobs_and_placement::managed_compute_environment;
use crate::job_lifecycle::{describe_job, job_definition, job_queue, Batch};

/// `JobStatus` members this suite names, spelled out rather than imported so a wrong constant
/// in the implementation cannot make it pass. Source: `smithy_query(query="shape",
/// shape="JobStatus")`.
const RUNNING: &str = "RUNNING";
const SUCCEEDED: &str = "SUCCEEDED";
const FAILED: &str = "FAILED";

/// How long one job of this suite is given to reach each status it is polled for — the
/// CONDITION is what every wait below ends on, and this is only the backstop that fails a row
/// instead of hanging it. Far above the span this service runs a terminated attempt for, so a
/// loaded host delays a row rather than breaking it.
const SETTLES_WITHIN: Duration = Duration::from_secs(300);

/// How long one look waits before the next.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One row: what the container's program states it does, and what the submit allows one
/// attempt of it.
struct Row {
    case: &'static str,
    /// The `sh -c` text the container runs, whose waits are its own account of how long it
    /// took (`state::attempt_work`).
    program: &'static str,
    /// `timeout.attemptDurationSeconds`, which the attempt's end has to report.
    allowance: i64,
}

/// Every row's work states MORE than its allowance, which is what makes the service terminate
/// its attempt.
const ROWS: &[Row] = &[
    Row {
        case: "ten minutes of work under the documented minimum allowance",
        program: "sleep 600",
        allowance: 60,
    },
    Row {
        case: "work half again past a two-minute allowance",
        program: "sleep 180; exit 0",
        allowance: 120,
    },
    Row {
        case: "a line written before a wait past a ten-minute allowance",
        program: "echo started; sleep 3000",
        allowance: 600,
    },
    Row {
        case: "two waits adding up past an hour-long allowance",
        program: "sleep 2000; sleep 2000; exit 7",
        allowance: 3_600,
    },
];

/// `containerProperties` running `program` under `sh -c`.
fn container_running(program: &str) -> Value {
    json!({
        "image": "busybox",
        "command": ["/bin/sh", "-c", program],
        "resourceRequirements": [
            {"type": "VCPU", "value": "1"},
            {"type": "MEMORY", "value": "512"},
        ],
    })
}

/// Look again until `job_id` reports `RUNNING`, and answer the detail that reported it.
async fn until_running(batch: &Batch, case: &str, job_id: &str) -> Value {
    let deadline = Instant::now() + SETTLES_WITHIN;
    loop {
        let detail = describe_job(batch, job_id).await;
        match detail["status"].as_str().unwrap_or_default() {
            RUNNING => return detail,
            terminal @ (SUCCEEDED | FAILED) => panic!(
                "case {case}: the attempt must be observable RUNNING before the timeout ends \
                 it, got {terminal} first: {detail}"
            ),
            _ => {}
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: expected the attempt to be observable RUNNING inside \
             {SETTLES_WITHIN:?}, last {detail}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again until `job_id` reports a terminal `JobStatus`, and answer its detail.
async fn until_terminal(batch: &Batch, case: &str, job_id: &str) -> Value {
    let deadline = Instant::now() + SETTLES_WITHIN;
    loop {
        let detail = describe_job(batch, job_id).await;
        if matches!(
            detail["status"].as_str().unwrap_or_default(),
            SUCCEEDED | FAILED
        ) {
            return detail;
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: expected a terminal status inside {SETTLES_WITHIN:?}, last {detail}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: an attempt whose work outlasts its allowance is RUNNING until the service terminates
/// it — readable there, with a `startedAt`, before any terminal status — and the end it gets
/// reports one attempt, the attempt-timeout reason, `isTerminated`, no exit code, and a
/// `stoppedAt` exactly `attemptDurationSeconds` after that `startedAt`.
#[tokio::test]
async fn an_attempt_the_timeout_terminates_is_observable_running_first() {
    let batch = Batch::new();
    let environment =
        managed_compute_environment(&batch, "ce-timeout-observable", state::STATE_ENABLED).await;
    let queue_arn = job_queue(&batch, "q-timeout-observable", &environment).await;

    // Every job is submitted BEFORE any is waited on, so the spans the clock owes them run
    // together rather than one after another.
    let mut submitted: Vec<(&Row, String)> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let (definition, _) = job_definition(
            &batch,
            &format!("jd-timeout-observable-{index}"),
            container_running(row.program),
        )
        .await;
        let answered = batch
            .ok(
                "/v1/submitjob",
                json!({
                    "jobName": format!("timeout-observable-{index}"),
                    "jobQueue": &queue_arn,
                    "jobDefinition": definition,
                    "timeout": {"attemptDurationSeconds": row.allowance},
                }),
            )
            .await;
        let job_id = answered["jobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {}: expected a jobId in {answered}", row.case))
            .to_string();
        submitted.push((row, job_id));
    }

    // Every job is first observed RUNNING, before any of them is waited out: an attempt the
    // service is going to terminate runs, so this read is what the rule is about.
    let mut running: Vec<i64> = Vec::with_capacity(submitted.len());
    for (row, job_id) in &submitted {
        let detail = until_running(&batch, row.case, job_id).await;
        let started_at = detail["startedAt"].as_i64().unwrap_or_else(|| {
            panic!(
                "case {}: a job that reached RUNNING reports when its attempt started, got \
                 {detail}",
                row.case
            )
        });
        assert_eq!(
            detail["attempts"].as_array().map(Vec::len),
            Some(1),
            "case {}: the job reports the one attempt it is running, got {detail}",
            row.case
        );
        assert_eq!(
            detail["attempts"][0]["startedAt"].as_i64(),
            Some(started_at),
            "case {}: the attempt started when the job did, got {detail}",
            row.case
        );
        assert_eq!(
            detail["stoppedAt"],
            Value::Null,
            "case {}: a running job has not stopped, got {detail}",
            row.case
        );
        assert_eq!(
            detail["statusReason"],
            Value::Null,
            "case {}: nothing has ended a running job, got {detail}",
            row.case
        );
        running.push(started_at);
    }

    for ((row, job_id), started_at) in submitted.iter().zip(running) {
        let case = row.case;
        let detail = until_terminal(&batch, case, job_id).await;
        assert_eq!(
            detail["status"].as_str(),
            Some(FAILED),
            "case {case}: work past its allowance is terminated {FAILED}, got {detail}"
        );
        assert_eq!(
            detail["statusReason"].as_str(),
            Some(state::ATTEMPT_TIMEOUT_REASON),
            "case {case}: expected the attempt-timeout reason, got {detail}"
        );
        assert_eq!(
            detail["isTerminated"].as_bool(),
            Some(true),
            "case {case}: the SERVICE terminated the job, got {detail}"
        );
        assert_eq!(
            detail["isCancelled"].as_bool(),
            Some(false),
            "case {case}: nothing cancelled the job, got {detail}"
        );
        // The attempt kept the instant it started at, and the end reports the duration the
        // request allowed it — measured off the two instants the API answers with.
        assert_eq!(
            detail["startedAt"].as_i64(),
            Some(started_at),
            "case {case}: the terminated job keeps the instant its attempt started, got {detail}"
        );
        let allowed_millis = row.allowance * 1_000;
        assert_eq!(
            detail["stoppedAt"].as_i64(),
            Some(started_at + allowed_millis),
            "case {case}: expected a stoppedAt {allowed_millis} ms after the attempt started, \
             got {detail}"
        );
        assert_eq!(
            detail["attempts"].as_array().map(Vec::len),
            Some(1),
            "case {case}: the job reports the one attempt the timeout ended, got {detail}"
        );
        assert_eq!(
            detail["attempts"][0]["stoppedAt"].as_i64(),
            Some(started_at + allowed_millis),
            "case {case}: the attempt stopped at the same instant, got {detail}"
        );
        assert_eq!(
            detail["attempts"][0]["statusReason"].as_str(),
            Some(state::ATTEMPT_TIMEOUT_REASON),
            "case {case}: the attempt reports why it ended, got {detail}"
        );
        assert!(
            detail["container"]["exitCode"].is_null(),
            "case {case}: no exit code is invented for a container the service stopped, got \
             {detail}"
        );
        // A terminal job is FROZEN: a later read reports the same document, so what the
        // timeout decided does not drift with the clock.
        let again = describe_job(&batch, job_id).await;
        assert_eq!(
            again, detail,
            "case {case}: a second read must report the settled job unchanged, got {again}"
        );
    }
}
