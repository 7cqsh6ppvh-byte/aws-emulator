// SPDX-License-Identifier: CC0-1.0

//! How long a placed container job is reported RUNNING, driven end to end across the services
//! that own the facts: AWS Batch, Amazon ECS, Amazon VPC and CloudWatch Logs on one engine.
//!
//! The RULE under test: **a job is `RUNNING` while the container it was placed as is running the
//! program it declared — `JobStatus$RUNNING` is where "the job is in the `RUNNING` state",
//! `ContainerDetail$exitCode` is "the exit code returned upon completion" and
//! `JobDetail$stoppedAt` is "the Unix timestamp for when the job was stopped (it transitioned
//! from the `RUNNING` state to a terminal state)" — so what ENDS the window is the program
//! ending, and the window is therefore ORDERED by the duration that program's own waits state.
//! The waits are the request's words: `ContainerOverrides$environment` is "the environment
//! variables to send to the container", so two jobs of ONE job definition handed different
//! values are reported running for different lengths, and neither window is a fixed span of this
//! service's.** How much wall clock one such wait may spend is this emulator's own bound and
//! never the request's (the Amazon ECS container session's `wait_ceiling`), which is why the
//! window is read here as the account the SERVICE reports of it rather than as a stretch of this
//! suite's clock.
//!
//! Sources: `smithy_query(query="shape",shape="JobStatus")` for the status ladder and its
//! terminal pair; `smithy_query(query="doc",shape="JobDetail",member="stoppedAt")` and
//! `member="startedAt"` for the instants that bracket the window;
//! `smithy_query(query="shape",shape="ContainerOverrides")` for the per-job environment;
//! `smithy_query(query="shape",shape="AttemptContainerDetail")` for the attempt's `exitCode` and
//! `logStreamName`. POSIX states what `sleep` means for the program ("suspend execution for at
//! least the integral number of seconds specified by the `time` operand"), which is the duration
//! the program states.
//!
//! The rows differ along what the rule generalises over: the number of seconds the per-job
//! environment hands the SAME job definition's program (one second, half a minute, a minute, and
//! the two and a half minutes of the recorded case), and what the program ends with once its wait
//! is over (a zero exit, and a non-zero one) — so no row's verdict comes from one recorded pair
//! of values, and the ordering is asserted between rows rather than against any number.
//!
//! Nothing here asserts on elapsed time or sleeps outside a poll loop: every wait looks again for
//! the CONDITION under a generous deadline, and every window is read off the instants the SERVICE
//! reports (`JobDetail$startedAt`/`stoppedAt`) and the timestamps CloudWatch Logs holds for the
//! lines the container wrote, so a loaded machine makes fewer reads rather than a different
//! answer.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::batch_job_dependency_gate::{batch, network_of, router, IMAGE, POLL_INTERVAL, REGION};
use crate::batch_queue_drains_as_its_capacity_frees::logs;

/// The account this emulator mints its ARNs under, which the execution role below is named in.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The `CEStatus`/`JQStatus` a compute environment and a job queue come to rest in.
const VALID: &str = "VALID";

/// The `JobStatus` members this suite judges by, spelled out rather than imported from the
/// service crate so a wrong constant in the implementation cannot make the suite pass. Source:
/// `smithy_query(query="shape",shape="JobStatus")`.
const RUNNING: &str = "RUNNING";
const SUCCEEDED: &str = "SUCCEEDED";
const FAILED: &str = "FAILED";

/// The log group every container below delivers to through the `awslogs` driver.
const LOG_GROUP: &str = "/emulator/batch/running-window";

/// The compute environment and the queue every row's job is submitted to. Its maximum is far
/// above the sum of the rows' reservations, so the rows run BESIDE one another and nothing of
/// this suite is about capacity.
const ENVIRONMENT: &str = "batch-window-ce";
const QUEUE: &str = "batch-window-queue";

/// The job definitions: one program that ends on a zero exit after its wait, and one that ends
/// on a non-zero status after it. Both take the seconds of their wait from the environment the
/// SUBMIT hands them.
const SUCCEEDING_DEFINITION: &str = "batch-window-jd-succeeds";
const FAILING_DEFINITION: &str = "batch-window-jd-fails";

/// The status the failing definition's program exits with once its wait is over.
const FAILING_EXIT: i64 = 7;

/// How long one condition of this suite is given to hold, polled for rather than waited out:
/// far above the bound this emulator puts on one wait a container's program names, times the
/// handful of moves a placed job and its task make, so a loaded machine delays the suite instead
/// of breaking it.
const DEADLINE: Duration = Duration::from_secs(180);

/// One row: what the per-job environment hands the program, and what that program ends with.
struct Row {
    case: &'static str,
    /// The seconds the program's wait is handed through `containerOverrides.environment`.
    hold: &'static str,
    /// The status the program exits with once the wait is over, and so the job's own terminal
    /// status.
    exits: i64,
}

/// The rows: four lengths of ONE definition's wait, and a fifth whose program ends on a non-zero
/// status after the same wait as the second — so what the window follows is the duration the
/// program states and not what it comes to.
///
/// The lengths are picked so that the bound this emulator puts on one named wait keeps them
/// APART: that bound is ordered by the seconds the wait names and capped, so two rows whose
/// seconds are far enough apart below the cap, plus one at it, are reported running for lengths
/// that differ by seconds rather than by milliseconds. A row added above the cap would be
/// reported for the same length as the row at it and tie the ordering below, which is a fact
/// about the table and not about the rule — so a new row belongs between these, not past them.
const ROWS: &[Row] = &[
    Row {
        case: "a wait of one second",
        hold: "1",
        exits: 0,
    },
    Row {
        case: "a wait of half a minute",
        hold: "30",
        exits: 0,
    },
    Row {
        case: "a wait of a minute",
        hold: "60",
        exits: 0,
    },
    Row {
        case: "a wait of two and a half minutes",
        hold: "150",
        exits: 0,
    },
    Row {
        case: "a wait of half a minute before a non-zero exit",
        hold: "30",
        exits: FAILING_EXIT,
    },
];

impl Row {
    /// The job definition this row's job runs.
    fn definition(&self) -> &'static str {
        if self.exits == 0 {
            SUCCEEDING_DEFINITION
        } else {
            FAILING_DEFINITION
        }
    }

    /// The terminal `JobStatus` the status its program exits with decides.
    fn ends(&self) -> &'static str {
        if self.exits == 0 {
            SUCCEEDED
        } else {
            FAILED
        }
    }

    /// The marker this row's container labels its lines with, so no run can be read out of
    /// another's stream.
    fn marker(&self, index: usize) -> String {
        format!("W{index}-{}", self.hold)
    }

    /// The lines its program writes: the one before the wait, and — for a program that goes on
    /// to end zero — the one after it.
    fn lines(&self, index: usize) -> Vec<String> {
        let marker = self.marker(index);
        if self.exits == 0 {
            vec![format!("BEGIN={marker}"), format!("DONE={marker}")]
        } else {
            vec![format!("BEGIN={marker}")]
        }
    }

    /// The seconds its wait names, as a number, for the ordering between rows.
    fn stated_seconds(&self) -> i64 {
        self.hold
            .parse()
            .expect("every row's hold is a number of seconds")
    }
}

/// Register the job definition `name`, whose Fargate container writes a line, waits for the
/// seconds the submit hands it in `HOLD`, and then ends `program_end`.
async fn register(router: &MultiServiceRouter, name: &str, program_end: &str) {
    let program = format!("echo BEGIN=$MARKER; sleep $HOLD; {program_end}");
    batch(
        router,
        "setup",
        "/v1/registerjobdefinition",
        &json!({
            "jobDefinitionName": name,
            "type": "container",
            "platformCapabilities": ["FARGATE"],
            "containerProperties": {
                "image": IMAGE,
                "command": ["sh", "-c", &program],
                // "For jobs that run on Fargate resources, you must provide an execution role"
                // (`ContainerProperties$executionRoleArn`).
                "executionRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/batchExecutionRole"),
                "resourceRequirements": [
                    {"type": "VCPU", "value": "0.25"},
                    {"type": "MEMORY", "value": "512"},
                ],
                "networkConfiguration": {"assignPublicIp": "ENABLED"},
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": {
                        "awslogs-group": LOG_GROUP,
                        "awslogs-region": REGION,
                        "awslogs-stream-prefix": "batch",
                    },
                },
            },
        }),
    )
    .await;
}

/// Create the `MANAGED` Fargate compute environment and the `ENABLED` queue over it, and look
/// again until both report `VALID`.
async fn estate(router: &MultiServiceRouter, network: &(String, String)) {
    batch(
        router,
        "setup",
        "/v1/createcomputeenvironment",
        &json!({
            "computeEnvironmentName": ENVIRONMENT,
            "type": "MANAGED",
            "state": "ENABLED",
            "computeResources": {
                "type": "FARGATE",
                "maxvCpus": 16,
                "subnets": [&network.0],
                "securityGroupIds": [&network.1],
            },
        }),
    )
    .await;
    batch(
        router,
        "setup",
        "/v1/createjobqueue",
        &json!({
            "jobQueueName": QUEUE,
            "state": "ENABLED",
            "priority": 1,
            "computeEnvironmentOrder": [{"order": 1, "computeEnvironment": ENVIRONMENT}],
        }),
    )
    .await;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let environments = batch(
            router,
            "setup",
            "/v1/describecomputeenvironments",
            &json!({"computeEnvironments": [ENVIRONMENT]}),
        )
        .await;
        let queues = batch(
            router,
            "setup",
            "/v1/describejobqueues",
            &json!({"jobQueues": [QUEUE]}),
        )
        .await;
        if environments["computeEnvironments"][0]["status"].as_str() == Some(VALID)
            && queues["jobQueues"][0]["status"].as_str() == Some(VALID)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the compute environment and the queue must both reach {VALID}, last \
             {environments} and {queues}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `JobDetail`s `DescribeJobs` reports for `ids`, keyed by job id: ONE call, so every status
/// it reports is from one instant of the store.
async fn describe(router: &MultiServiceRouter, ids: &[String]) -> BTreeMap<String, Value> {
    let body = batch(router, "the watch", "/v1/describejobs", &json!({"jobs": ids})).await;
    let listed = body["jobs"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        listed.len(),
        ids.len(),
        "the watch: expected one JobDetail per id, got {body}"
    );
    listed
        .into_iter()
        .map(|detail| {
            let id = detail["jobId"].as_str().unwrap_or_default().to_string();
            (id, detail)
        })
        .collect()
}

/// Whether `status` is one of the terminal pair.
fn is_terminal(status: &str) -> bool {
    status == SUCCEEDED || status == FAILED
}

/// The window the SERVICE reports `detail` ran in, in milliseconds: from the instant the job
/// transitioned into `RUNNING` to the instant it left it.
fn reported_window(case: &str, detail: &Value) -> i64 {
    let started = detail["startedAt"].as_i64().unwrap_or_else(|| {
        panic!("case {case:?}: a job whose container ran reports startedAt, got {detail}")
    });
    let stopped = detail["stoppedAt"].as_i64().unwrap_or_else(|| {
        panic!("case {case:?}: a job that stopped reports stoppedAt, got {detail}")
    });
    assert!(
        stopped >= started,
        "case {case:?}: a run stops no earlier than it started, got {detail}"
    );
    stopped - started
}

/// The events CloudWatch Logs holds in `stream`, oldest first, as (timestamp, message).
async fn delivered(router: &MultiServiceRouter, case: &str, stream: &str) -> Vec<(i64, String)> {
    let body = logs(
        router,
        case,
        "GetLogEvents",
        &json!({
            "logGroupName": LOG_GROUP,
            "logStreamName": stream,
            "startFromHead": true,
        }),
    )
    .await;
    body["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| {
                    Some((
                        event["timestamp"].as_i64()?,
                        event["message"].as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Look again until `stream` holds exactly `wanted`, and answer the events it then holds: the
/// driver delivers a line as the container writes it, so one call need not see every line yet.
async fn until_delivered(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    wanted: &[String],
) -> Vec<(i64, String)> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = delivered(router, case, stream).await;
        let messages: Vec<&str> = held.iter().map(|(_, message)| message.as_str()).collect();
        if messages == wanted {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stream {stream} to hold {wanted:?}, got {messages:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a placed job is reported `RUNNING` until the container's program ENDS, so the window
/// the service reports for it is ordered by the duration that program's own waits state — handed
/// to it per job through `containerOverrides.environment` — while the terminal status is the one
/// the program exited with.
#[tokio::test]
async fn a_jobs_running_window_follows_the_duration_its_container_was_commanded() {
    let router = router();
    let network = network_of(&router).await;
    logs(
        &router,
        "setup",
        "CreateLogGroup",
        &json!({"logGroupName": LOG_GROUP}),
    )
    .await;
    estate(&router, &network).await;
    register(&router, SUCCEEDING_DEFINITION, "echo DONE=$MARKER").await;
    register(&router, FAILING_DEFINITION, &format!("exit {FAILING_EXIT}")).await;

    // Every row is submitted BEFORE any is waited on, so the rows run beside one another and the
    // suite waits for the longest of them rather than for their sum. One definition per ending,
    // so what differs between the rows of one definition is the environment the SUBMIT hands the
    // container and nothing else.
    let mut ids: Vec<String> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let answered = batch(
            &router,
            row.case,
            "/v1/submitjob",
            &json!({
                "jobName": format!("batch-window-job-{index}"),
                "jobQueue": QUEUE,
                "jobDefinition": row.definition(),
                "containerOverrides": {
                    "environment": [
                        {"name": "MARKER", "value": row.marker(index)},
                        {"name": "HOLD", "value": row.hold},
                    ],
                },
            }),
        )
        .await;
        ids.push(
            answered["jobId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {:?}: expected a jobId, got {answered}", row.case))
                .to_string(),
        );
    }

    // Watch every row until all of them are terminal: each pass is ONE `DescribeJobs` over every
    // id, so the statuses of one pass are the statuses of one instant.
    let mut observed_running: Vec<bool> = vec![false; ROWS.len()];
    let mut settled: Vec<Option<Value>> = vec![None; ROWS.len()];
    // The pass in which the row with the SHORTEST wait was first found terminal, as the statuses
    // of every row at that one instant.
    let mut when_the_shortest_ended: Option<Vec<String>> = None;
    let shortest = ROWS
        .iter()
        .enumerate()
        .min_by_key(|(_, row)| row.stated_seconds())
        .map(|(index, _)| index)
        .expect("the table carries rows");
    let longest = ROWS
        .iter()
        .enumerate()
        .max_by_key(|(_, row)| row.stated_seconds())
        .map(|(index, _)| index)
        .expect("the table carries rows");
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = describe(&router, &ids).await;
        let statuses: Vec<String> = ids
            .iter()
            .enumerate()
            .map(|(index, id)| {
                let detail = described.get(id).unwrap_or_else(|| {
                    panic!("case {:?}: expected a JobDetail for {id}", ROWS[index].case)
                });
                let status = detail["status"].as_str().unwrap_or_default().to_string();
                if status == RUNNING {
                    observed_running[index] = true;
                }
                if is_terminal(&status) && settled[index].is_none() {
                    settled[index] = Some(detail.clone());
                }
                status
            })
            .collect();
        if when_the_shortest_ended.is_none() && is_terminal(&statuses[shortest]) {
            when_the_shortest_ended = Some(statuses.clone());
        }
        if settled.iter().all(Option::is_some) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the watch: every job must reach a terminal status inside {DEADLINE:?}, last \
             {statuses:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // A client polling the job OBSERVES the steady state of its run: the window is occupied
    // rather than skipped.
    for (index, row) in ROWS.iter().enumerate() {
        assert!(
            observed_running[index],
            "case {:?}: a polling client must observe the job {RUNNING} while its container runs",
            row.case
        );
    }

    // The job whose container was commanded the SHORTEST wait is already terminal while the one
    // commanded the longest is still running — read in the one pass that found the first of them
    // terminal, so this is one instant of the store and not two reads.
    let at_that_instant = when_the_shortest_ended
        .as_ref()
        .expect("the shortest row was observed terminal");
    assert!(
        !is_terminal(&at_that_instant[longest]),
        "case {:?}: the job commanded {} seconds is still running at the instant the job \
         commanded {} seconds has already ended, got {at_that_instant:?}",
        ROWS[longest].case,
        ROWS[longest].hold,
        ROWS[shortest].hold
    );

    // What each row ended with, the window the service reports for it, and the lines its
    // container wrote.
    let mut windows: Vec<(i64, Option<i64>, &'static str)> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let detail = settled[index]
            .as_ref()
            .unwrap_or_else(|| panic!("case {case:?}: expected a settled JobDetail"));
        assert_eq!(
            detail["status"].as_str(),
            Some(row.ends()),
            "case {case:?}: the terminal status is the one its program exited with, got {detail}"
        );
        for (where_, found) in [
            ("the job's container", &detail["container"]["exitCode"]),
            (
                "the attempt's container",
                &detail["attempts"][0]["container"]["exitCode"],
            ),
        ] {
            assert_eq!(
                found.as_i64(),
                Some(row.exits),
                "case {case:?}: expected the status its program exited with on {where_}, got \
                 {detail}"
            );
        }

        let stream = detail["container"]["logStreamName"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: a container that ran names the stream it wrote to, got {detail}"
                )
            })
            .to_string();
        let events = until_delivered(&router, case, &stream, &row.lines(index)).await;
        let first = events
            .first()
            .map(|(at, _)| *at)
            .unwrap_or_else(|| panic!("case {case:?}: expected the line before the wait"));
        let last = events
            .last()
            .map(|(at, _)| *at)
            .unwrap_or_else(|| panic!("case {case:?}: expected the line its program last wrote"));
        // Nothing of the run is reported before the container wrote it, and the job did not
        // leave RUNNING before its container's last line.
        let stopped = detail["stoppedAt"].as_i64().unwrap_or_default();
        let started = detail["startedAt"].as_i64().unwrap_or_default();
        assert!(
            first >= started && last <= stopped,
            "case {case:?}: the lines its container wrote fall inside the window the service \
             reports, got events {events:?} in {started}..{stopped}"
        );
        // The span between the container's OWN lines, for a program that writes one after its
        // wait; a program that ends on a non-zero status writes none, so it states no span of
        // its own to compare.
        let lines_span = (events.len() > 1).then_some(last - first);
        windows.push((reported_window(case, detail), lines_span, row.case));
    }

    // The ORDERING, which is the rule: a container commanded a longer wait is reported running
    // for longer, and its own lines are further apart — compared between rows, never against a
    // number of this emulator's own.
    for (index, row) in ROWS.iter().enumerate() {
        for (other, against) in ROWS.iter().enumerate() {
            if row.stated_seconds() >= against.stated_seconds() {
                continue;
            }
            let (shorter, shorter_lines, shorter_case) = windows[index];
            let (longer, longer_lines, longer_case) = windows[other];
            assert!(
                shorter < longer,
                "case {shorter_case:?} against {longer_case:?}: a container commanded {} \
                 seconds must be reported running for less than one commanded {} seconds, got \
                 {shorter}ms against {longer}ms",
                row.hold,
                against.hold
            );
            if let (Some(shorter_lines), Some(longer_lines)) = (shorter_lines, longer_lines) {
                assert!(
                    shorter_lines < longer_lines,
                    "case {shorter_case:?} against {longer_case:?}: the lines of a container \
                     commanded {} seconds must be closer together than those of one commanded \
                     {} seconds, got {shorter_lines}ms against {longer_lines}ms",
                    row.hold,
                    against.hold
                );
            }
        }
    }
}
