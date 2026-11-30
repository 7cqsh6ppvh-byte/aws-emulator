// SPDX-License-Identifier: CC0-1.0

//! What the ATTEMPT TIMEOUT leaves in a job's LOG STREAM, end to end over the wire.
//!
//! RULE under test: `JobTimeout$attemptDurationSeconds` is "the job timeout time (in seconds)
//! that's measured from the job attempt's `startedAt` timestamp. After this time passes, Batch
//! terminates your jobs if they aren't finished" — so the container of an attempt whose work
//! does not finish inside that allowance is STOPPED AT THAT DEADLINE. It therefore produces
//! exactly what it had produced by then: the lines its program wrote before the deadline are
//! delivered to the stream `ContainerDetail$logStreamName` names for it, and the lines it would
//! only have reached afterwards are delivered nowhere — while the job itself reports the
//! terminal `FAILED` with no `ContainerDetail$exitCode`, because the container never exited.
//! A program left inside its allowance, and one no timeout bounds at all, runs to its own end
//! and every line of it is delivered.
//!
//! The rows differ along what the rule generalises over: WHERE in the program the deadline falls
//! (before the first wait of a program with one wait, and between the two waits of a program
//! with two, so a different number of lines survives it), HOW LONG the work states it takes, and
//! WHAT the request allows the attempt (the documented minimum, a couple of hundred seconds, an
//! hour, and no timeout at all). The rows nobody times out are the control the others' absent
//! lines are read against: the same shape of program, left to reach its last line, does deliver
//! it.
//!
//! Sources: `smithy_query(query="shape", shape="JobTimeout")` for the member,
//! `smithy_query(query="shape", shape="JobStatus")` for the terminal pair, and
//! `smithy_query(query="shape", shape="ContainerDetail")` for `exitCode` and `logStreamName`.
//!
//! This is the program a job placed on capacity that can take no Amazon ECS task runs — the one
//! this service performs itself (`state::container_run`). The same rule on the TASK path, where
//! a Fargate job's container really runs, is pinned by
//! `core/router/tests/all/batch_attempt_timeout_stops_the_container.rs`, and the comparison
//! itself — which attempts are terminated at all — by `attempt_timeout_on_declared_work.rs`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_batch_awsbatchv20160810::state;

use crate::array_jobs_and_placement::managed_compute_environment;
use crate::job_lifecycle::{describe_job, job_definition, job_queue, Batch};

/// `JobStatus` members this suite names, spelled out rather than imported so a wrong constant
/// in the implementation cannot make it pass. Source:
/// `smithy_query(query="shape", shape="JobStatus")`.
const SUCCEEDED: &str = "SUCCEEDED";
const FAILED: &str = "FAILED";

/// The log group every row's `awslogs` configuration delivers to, created through CloudWatch
/// Logs' own API before anything is submitted, and the stream prefix it names.
const LOG_GROUP: &str = "/emulator/batch/attempt-timeout-output";
const STREAM_PREFIX: &str = "attempt";

/// How long one row is given to settle, polled for the CONDITION rather than waited out: far
/// above the spans this service gives a job's moves (`state::JOB_PHASE_MILLIS`).
const SETTLES_WITHIN: Duration = Duration::from_secs(60);

/// How long one look waits before the next.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One row of the table: the program its container declares, what the submit allows its attempt,
/// and the lines the stream must hold when everything has settled.
struct Row {
    case: &'static str,
    /// The `sh -c` text the container runs.
    program: &'static str,
    /// `timeout.attemptDurationSeconds`, or `None` for a submit that states none.
    allowance: Option<i64>,
    /// Whether the SERVICE ends the attempt at its deadline, rather than the program reaching
    /// its own end.
    timed_out: bool,
    /// The lines the container's stream holds afterwards, in order.
    delivered: &'static [&'static str],
}

const ROWS: &[Row] = &[
    Row {
        case: "a wait far past the documented minimum allowance, before the last line",
        program: "echo START; sleep 600; echo DONE",
        allowance: Some(60),
        timed_out: true,
        delivered: &["START"],
    },
    Row {
        case: "two waits, the allowance running out on the second",
        program: "echo START; sleep 150; echo HALF; sleep 150; echo DONE",
        allowance: Some(200),
        timed_out: true,
        delivered: &["START", "HALF"],
    },
    Row {
        // An allowance of an hour against work that states four: the comparison is the same
        // whatever scale either side is written at.
        case: "four hours of work under an hour-long allowance",
        program: "echo START; sleep 4h; echo DONE",
        allowance: Some(3_600),
        timed_out: true,
        delivered: &["START"],
    },
    Row {
        case: "the same two waits inside an hour-long allowance",
        program: "echo START; sleep 150; echo HALF; sleep 150; echo DONE",
        allowance: Some(3_600),
        timed_out: false,
        delivered: &["START", "HALF", "DONE"],
    },
    Row {
        case: "ten minutes of work and no timeout at all",
        program: "echo START; sleep 600; echo DONE",
        allowance: None,
        timed_out: false,
        delivered: &["START", "DONE"],
    },
];

/// `containerProperties` running `program` under `sh -c`, delivering its output to [`LOG_GROUP`]
/// through the `awslogs` driver.
fn container_running(program: &str) -> Value {
    json!({
        "image": "busybox",
        "command": ["/bin/sh", "-c", program],
        "resourceRequirements": [
            {"type": "VCPU", "value": "1"},
            {"type": "MEMORY", "value": "512"},
        ],
        "logConfiguration": {
            "logDriver": "awslogs",
            "options": {
                "awslogs-group": LOG_GROUP,
                "awslogs-stream-prefix": STREAM_PREFIX,
            },
        },
    })
}

/// The messages CloudWatch Logs holds in `stream`, oldest first — and none at all for a stream
/// it does not hold yet.
async fn delivered(batch: &Batch, stream: &str) -> Vec<String> {
    let (status, body) = batch
        .logs(
            "GetLogEvents",
            json!({
                "logGroupName": LOG_GROUP,
                "logStreamName": stream,
                "startFromHead": true,
            }),
        )
        .await;
    if status != 200 {
        return Vec::new();
    }
    body["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event["message"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Look again until `job_id` reports a terminal `JobStatus`, and answer its detail.
async fn until_terminal(batch: &Batch, case: &str, job_id: &str) -> Value {
    let deadline = Instant::now() + SETTLES_WITHIN;
    loop {
        let detail = describe_job(batch, job_id).await;
        let status = detail["status"].as_str().unwrap_or_default();
        if status == SUCCEEDED || status == FAILED {
            return detail;
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: expected a terminal status inside {SETTLES_WITHIN:?}, last {detail}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again until `stream` holds `wanted`, and answer what it holds then. A terminal job's
/// container can write nothing more, so the lines it never wrote are never delivered either —
/// what this waits for is the delivery of the ones it DID write.
async fn until_stream_holds(
    batch: &Batch,
    case: &str,
    stream: &str,
    wanted: &[&str],
) -> Vec<String> {
    let deadline = Instant::now() + SETTLES_WITHIN;
    loop {
        let held = delivered(batch, stream).await;
        if held.len() >= wanted.len() {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: expected the stream {stream} to hold {wanted:?}, got {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: the container of an attempt whose work outlasts its `attemptDurationSeconds` is stopped
/// at that deadline, so its log stream holds exactly the lines its program wrote before the
/// deadline and none it would only have written after — while a program inside its allowance, or
/// bounded by no timeout, delivers every line it wrote.
#[tokio::test]
async fn a_timed_out_attempt_delivers_only_what_its_container_wrote_before_the_deadline() {
    let batch = Batch::new();
    let (status, body) = batch
        .logs("CreateLogGroup", json!({"logGroupName": LOG_GROUP}))
        .await;
    assert_eq!(
        status, 200,
        "setup: CreateLogGroup {LOG_GROUP:?} answered {status} {body}"
    );
    let environment =
        managed_compute_environment(&batch, "ce-timeout-output", state::STATE_ENABLED).await;
    let queue_arn = job_queue(&batch, "q-timeout-output", &environment).await;

    // Every job is submitted BEFORE any is waited on, so the spans the clock owes them run
    // together rather than one after another.
    let mut submitted: Vec<(&Row, String)> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let (definition, _) = job_definition(
            &batch,
            &format!("jd-timeout-output-{index}"),
            container_running(row.program),
        )
        .await;
        let mut request = json!({
            "jobName": format!("timeout-output-{index}"),
            "jobQueue": &queue_arn,
            "jobDefinition": definition,
        });
        if let Some(seconds) = row.allowance {
            request["timeout"] = json!({"attemptDurationSeconds": seconds});
        }
        let answered = batch.ok("/v1/submitjob", request).await;
        let job_id = answered["jobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {}: expected a jobId in {answered}", row.case))
            .to_string();
        submitted.push((row, job_id));
    }

    for (row, job_id) in &submitted {
        let case = row.case;
        let detail = until_terminal(&batch, case, job_id).await;
        let expected_status = if row.timed_out { FAILED } else { SUCCEEDED };
        assert_eq!(
            detail["status"].as_str(),
            Some(expected_status),
            "case {case}: expected the job to end {expected_status}, got {detail}"
        );
        if row.timed_out {
            assert_eq!(
                detail["statusReason"].as_str(),
                Some(state::ATTEMPT_TIMEOUT_REASON),
                "case {case}: expected the attempt-timeout reason, got {detail}"
            );
            assert!(
                detail["container"]["exitCode"].is_null(),
                "case {case}: no exit code is invented for a container the service stopped, got \
                 {detail}"
            );
        } else {
            assert_eq!(
                detail["container"]["exitCode"].as_i64(),
                Some(0),
                "case {case}: expected the status its program exited with, got {detail}"
            );
        }
        // The attempt that RAN names the stream its container's output went to.
        let stream = detail["container"]["logStreamName"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case}: expected the container to name its log stream, got {detail}")
            })
            .to_string();
        let held = until_stream_holds(&batch, case, &stream, row.delivered).await;
        assert_eq!(
            held,
            row.delivered
                .iter()
                .map(|line| (*line).to_string())
                .collect::<Vec<String>>(),
            "case {case}: expected the stream to hold exactly the lines the container wrote \
             before it was stopped, got {held:?}"
        );
    }
}
