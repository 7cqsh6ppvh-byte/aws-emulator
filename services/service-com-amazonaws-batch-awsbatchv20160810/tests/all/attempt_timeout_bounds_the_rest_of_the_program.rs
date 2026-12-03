// SPDX-License-Identifier: CC0-1.0

//! What an attempt the TIMEOUT ended leaves of the REST of its container's program, end to end
//! over the wire.
//!
//! RULE under test: `JobTimeout$attemptDurationSeconds` is "the job timeout time (in seconds)
//! that's measured from the job attempt's `startedAt` timestamp. After this time passes, Batch
//! terminates your jobs if they aren't finished" — so the attempt is ENDED at that deadline and
//! NOTHING of its program past the deadline is performed, whatever form the program reaches it
//! by. The job therefore reports the terminal `FAILED` with the `statusReason` of that failure
//! class and no `ContainerDetail$exitCode` ("the exit code returned upon completion", which a
//! container the service stopped never produced), its `stoppedAt` is the deadline the allowance
//! named — so `stoppedAt - startedAt` is bounded by the timeout and not by what the program
//! would have taken — and the stream `ContainerDetail$logStreamName` names holds exactly the
//! lines the container wrote BEFORE the deadline.
//!
//! The rows differ along the FORM the program reaches its remaining work by, which is what the
//! rule generalises over and what the sibling suites do not vary: a command SEQUENCED after the
//! wait (`;`), one CONDITIONAL on the wait returning (`&&`), one conditional on the wait FAILING
//! (`||`), a pair of waits whose second one the allowance runs out inside, and a loop whose body
//! waits — beside the control rows, where the SAME program under an allowance it fits inside, or
//! under none at all, does reach that remaining work and does deliver it. So an absent line is
//! the deadline's doing rather than a form this emulator never performs: the `&&` control proves
//! the conditional branch is taken when its wait returns, and the `||` control that it is taken
//! when the command before it fails.
//!
//! Sources: `smithy_query(query="shape", shape="JobTimeout")` for the member,
//! `smithy_query(query="shape", shape="JobStatus")` for the terminal pair,
//! `smithy_query(query="shape", shape="JobDetail")` for `statusReason`, `isTerminated`,
//! `startedAt` and `stoppedAt`, and `smithy_query(query="shape", shape="ContainerDetail")` for
//! `exitCode` and `logStreamName`.
//!
//! The job-lifecycle harness this suite drives through is the crate's shared one
//! (`crate::job_lifecycle`, `crate::array_jobs_and_placement`); the two stream helpers below are
//! this suite's own, because each reads the log group its own rows deliver to.
//!
//! The program here is the one this service performs itself for a job placed on capacity that
//! can take no Amazon ECS task (`state::container_run`); the same rule on the TASK path is pinned
//! by `core/router/tests/all/batch_attempt_timeout_stops_the_container.rs`, the comparison that
//! decides which attempts are ended at all by `attempt_timeout_on_declared_work.rs`, and where
//! the deadline falls inside a sequenced program by
//! `attempt_timeout_truncates_the_container_output.rs`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_batch_awsbatchv20160810::state;

use crate::array_jobs_and_placement::managed_compute_environment;
use crate::job_lifecycle::{describe_job, job_definition, job_queue, Batch};

/// `JobStatus` members this suite names, spelled out rather than imported so a wrong constant in
/// the implementation cannot make it pass. Source:
/// `smithy_query(query="shape", shape="JobStatus")`.
const SUCCEEDED: &str = "SUCCEEDED";
const FAILED: &str = "FAILED";

/// The `statusReason` AWS Batch words the end of an attempt it terminated for its timeout with:
/// one fixed sentence naming that failure class — the attempt's duration exceeding the timeout the
/// request asked for — with nothing of the job in it. Spelled out here rather than imported, so a
/// wrong constant in the implementation cannot make this suite pass. Source: the member's own
/// documentation ("Batch terminates your jobs if they aren't finished") and the job-timeout class
/// of the AWS Batch User Guide.
const ATTEMPT_TIMEOUT_REASON: &str = "Job attempt duration exceeded timeout";

/// The log group every row's `awslogs` configuration delivers to, created through CloudWatch
/// Logs' own API before anything is submitted, and the stream prefix its options name.
const LOG_GROUP: &str = "/emulator/batch/attempt-timeout-rest-of-program";
const STREAM_PREFIX: &str = "rest";

/// How long one row is given to settle, polled for the CONDITION rather than waited out: far
/// above the spans this service gives a job's moves (`state::JOB_PHASE_MILLIS`), so a loaded host
/// delays a row instead of breaking it.
const SETTLES_WITHIN: Duration = Duration::from_secs(60);

/// How long one look waits before the next.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// What one row's attempt must come to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// The work states more than the allowance, so the SERVICE ends the attempt at its deadline
    /// and the program never reaches what follows that deadline.
    TimedOut,
    /// The work fits inside the allowance, or nothing bounds it, so the program runs on to its
    /// own end and exits with the status named here.
    OnItsOwn(i64),
}

/// One row of the table: the program its container runs, what the submit allows the attempt, and
/// the lines the stream holds once everything has settled.
struct Row {
    case: &'static str,
    /// The `sh -c` text the container runs.
    program: &'static str,
    /// `timeout.attemptDurationSeconds`, or `None` for a submit that states none.
    allowance: Option<i64>,
    ends: Ends,
    /// The lines the container's stream holds afterwards, in order.
    delivered: &'static [&'static str],
}

/// The rows differ along the FORM the program reaches its remaining work by — see the module
/// header.
const ROWS: &[Row] = &[
    Row {
        case: "a marker SEQUENCED after the wait",
        program: "echo START; sleep 300; echo DONE",
        allowance: Some(60),
        ends: Ends::TimedOut,
        delivered: &["START"],
    },
    Row {
        case: "a marker CONDITIONAL on the wait returning",
        program: "echo START; sleep 300 && echo DONE",
        allowance: Some(60),
        ends: Ends::TimedOut,
        delivered: &["START"],
    },
    Row {
        case: "a marker conditional on the wait FAILING",
        program: "echo START; sleep 300 || echo DONE",
        allowance: Some(60),
        ends: Ends::TimedOut,
        delivered: &["START"],
    },
    Row {
        // Two conditional markers, the allowance running out inside the SECOND wait: the first
        // one's wait returned, so its marker was written, and the second one's never did.
        case: "two conditional markers, the allowance running out on the second wait",
        program: "echo START; sleep 100 && echo HALF; sleep 100 && echo DONE",
        allowance: Some(150),
        ends: Ends::TimedOut,
        delivered: &["START", "HALF"],
    },
    Row {
        // A loop whose body waits: the iterations inside the allowance write their line, the one
        // the deadline falls inside writes its line and never returns from its wait, and the
        // command after the loop is never reached.
        case: "a loop whose body waits, past the allowance",
        program: "for step in 1 2 3; do echo TICK; sleep 60; done; echo DONE",
        allowance: Some(90),
        ends: Ends::TimedOut,
        delivered: &["TICK", "TICK"],
    },
    Row {
        // The control for the conditional form: the SAME program under an allowance its work fits
        // inside reaches the marker, so its absence above is the deadline's doing.
        case: "a marker conditional on the wait returning, inside an hour-long allowance",
        program: "echo START; sleep 300 && echo DONE",
        allowance: Some(3_600),
        ends: Ends::OnItsOwn(0),
        delivered: &["START", "DONE"],
    },
    Row {
        // And with nothing bounding the attempt at all.
        case: "a marker conditional on the wait returning, with no timeout at all",
        program: "echo START; sleep 300 && echo DONE",
        allowance: None,
        ends: Ends::OnItsOwn(0),
        delivered: &["START", "DONE"],
    },
    Row {
        // The control for the `||` form: a command that FAILS inside its allowance does reach the
        // branch conditional on that failure, so the absence of that branch above is the attempt
        // ending and not a form this emulator passes over.
        case: "a marker conditional on a failure, inside the allowance",
        program: "echo START; false || echo DONE",
        allowance: Some(60),
        ends: Ends::OnItsOwn(0),
        delivered: &["START", "DONE"],
    },
    Row {
        // The control for the loop form: every iteration inside the allowance, and the command
        // after the loop, are reached.
        case: "a loop whose body waits, inside an hour-long allowance",
        program: "for step in 1 2 3; do echo TICK; sleep 60; done; echo DONE",
        allowance: Some(3_600),
        ends: Ends::OnItsOwn(0),
        delivered: &["TICK", "TICK", "TICK", "DONE"],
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

/// The messages CloudWatch Logs holds in `stream`, oldest first — and none at all for a stream it
/// does not hold yet.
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

/// Look again until `stream` holds at least as many messages as `wanted` AND two consecutive reads
/// of it agree, and answer what it holds then.
///
/// The job is already terminal, so its container can write nothing more: what this waits for is the
/// DELIVERY of the lines it did write. The second, agreeing read is what makes the ABSENCE of a line
/// an answer rather than a race — a line still on its way would make the two reads differ, so the
/// wait goes round again instead of reporting a stream that is still filling.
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
            let again = delivered(batch, stream).await;
            if again == held {
                return held;
            }
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: expected the stream {stream} to come to rest holding {wanted:?}, got \
             {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: an attempt whose work outlasts its `attemptDurationSeconds` is ended at that deadline and
/// nothing of its program past the deadline is performed — whatever form the program reaches that
/// work by — so the job ends `FAILED` with the attempt-timeout reason, no exit code, a `stoppedAt`
/// that is the deadline the allowance named, and a stream holding exactly the lines its container
/// wrote before it; a program inside its allowance, or bounded by no timeout, reaches the rest of
/// itself and delivers every line of it.
#[tokio::test]
async fn an_ended_attempt_performs_nothing_of_its_program_past_the_deadline() {
    let batch = Batch::new();
    let (status, body) = batch
        .logs("CreateLogGroup", json!({"logGroupName": LOG_GROUP}))
        .await;
    assert_eq!(
        status, 200,
        "setup: CreateLogGroup {LOG_GROUP:?} answered {status} {body}"
    );
    let environment =
        managed_compute_environment(&batch, "ce-timeout-rest", state::STATE_ENABLED).await;
    let queue_arn = job_queue(&batch, "q-timeout-rest", &environment).await;

    // Every job is submitted BEFORE any is waited on, so the spans the clock owes them run
    // together rather than one after another.
    let mut submitted: Vec<(&Row, String)> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let (definition, _) = job_definition(
            &batch,
            &format!("jd-timeout-rest-{index}"),
            container_running(row.program),
        )
        .await;
        let mut request = json!({
            "jobName": format!("timeout-rest-{index}"),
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
        match row.ends {
            Ends::TimedOut => {
                assert_eq!(
                    detail["status"].as_str(),
                    Some(FAILED),
                    "case {case}: an attempt past its allowance is ended {FAILED}, got {detail}"
                );
                assert_eq!(
                    detail["statusReason"].as_str(),
                    Some(ATTEMPT_TIMEOUT_REASON),
                    "case {case}: expected the attempt-timeout reason, got {detail}"
                );
                assert_eq!(
                    detail["attempts"][0]["statusReason"].as_str(),
                    Some(ATTEMPT_TIMEOUT_REASON),
                    "case {case}: the attempt reports why it ended too, got {detail}"
                );
                assert_eq!(
                    (
                        detail["isTerminated"].as_bool(),
                        detail["isCancelled"].as_bool(),
                    ),
                    (Some(true), Some(false)),
                    "case {case}: the SERVICE ended this attempt, nothing cancelled it, got \
                     {detail}"
                );
                assert!(
                    detail["container"]["exitCode"].is_null(),
                    "case {case}: no exit code is invented for a container the service stopped, \
                     got {detail}"
                );
                // The attempt is BRACKETED by the allowance: its stop is the deadline
                // `attemptDurationSeconds` named, so the duration it reports is the one the
                // request allowed and not the one its program would have taken. No wall-clock
                // duration is asserted — the waits a program states are performed in compressed
                // time.
                let allowance = row
                    .allowance
                    .unwrap_or_else(|| panic!("case {case}: a timed-out row states an allowance"));
                let started_at = detail["startedAt"].as_i64().unwrap_or_else(|| {
                    panic!("case {case}: a job whose attempt ran reports startedAt, got {detail}")
                });
                assert_eq!(
                    detail["stoppedAt"].as_i64(),
                    Some(started_at + allowance * 1_000),
                    "case {case}: expected the stop to be the deadline the allowance named \
                     ({started_at} + {allowance}s), got {detail}"
                );
            }
            Ends::OnItsOwn(exit) => {
                assert_eq!(
                    detail["status"].as_str(),
                    Some(SUCCEEDED),
                    "case {case}: a program inside its allowance ends on its own outcome, got \
                     {detail}"
                );
                assert_ne!(
                    detail["statusReason"].as_str(),
                    Some(ATTEMPT_TIMEOUT_REASON),
                    "case {case}: nothing ended this attempt early, got {detail}"
                );
                assert_eq!(
                    detail["container"]["exitCode"].as_i64(),
                    Some(exit),
                    "case {case}: expected the status its program exited with, got {detail}"
                );
            }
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
             before the attempt ended, got {held:?}"
        );
    }
}
