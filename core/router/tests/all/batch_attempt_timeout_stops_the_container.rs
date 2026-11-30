// SPDX-License-Identifier: CC0-1.0

//! What the ATTEMPT TIMEOUT does to the container that is still running, driven end to end
//! across the services that own the facts: Batch, Amazon ECS, Amazon VPC and CloudWatch Logs on
//! one engine.
//!
//! The RULE under test: **`JobTimeout$attemptDurationSeconds` is "the job timeout time (in
//! seconds) that's measured from the job attempt's `startedAt` timestamp. After this time
//! passes, Batch terminates your jobs if they aren't finished" — so an attempt whose work does
//! not finish inside that allowance is ENDED BY THE SERVICE rather than by its work: the job
//! reaches the terminal `FAILED` reporting `isTerminated` ("indicates whether the job is
//! terminated") and NO `ContainerDetail$exitCode` ("the exit code returned upon completion"),
//! because the container it was running never exited — and that container is STOPPED at the
//! deadline, so the stream its attempt names holds what it had written by then and nothing its
//! program would only have written afterwards.** An attempt whose work fits inside its
//! allowance, and one bounded by no timeout at all, is left to its own outcome: it exits 0, its
//! job `SUCCEEDED`, and both the line before its wait and the line after it are delivered.
//!
//! The rows differ along what the rule generalises over: HOW LONG the work states it takes, WHAT
//! the request allows the attempt (the documented minimum, a couple of minutes, an hour, and no
//! timeout at all), and therefore WHICH SIDE of the comparison the row falls on. The two rows
//! nobody times out are the control the others' absent line is read against: the SAME program,
//! left to reach the line after its wait, does deliver it — so its absence elsewhere is the
//! timeout's doing and not something this emulator never writes.
//!
//! Sources: `smithy_query(query="shape",shape="JobTimeout")` for the member and its documented
//! minimum, `smithy_query(query="shape",shape="JobStatus")` for the terminal pair,
//! `smithy_query(query="shape",shape="JobDetail")` for `statusReason`, `isTerminated`,
//! `startedAt`/`stoppedAt` and `attempts`, and
//! `smithy_query(query="shape",shape="AttemptContainerDetail")` for the attempt's `taskArn`,
//! `exitCode` and `logStreamName` ("Each container attempt receives a log stream name when they
//! reach the RUNNING status"). On the Amazon ECS side,
//! `smithy_query(query="operation",operation="DescribeTasks")` for the task whose `lastStatus`
//! says the container can write no more.
//!
//! Only the assembled router reaches this end of it: a Fargate job's container really runs as an
//! Amazon ECS task of the compute environment's cluster, on a subnet Amazon VPC holds, and the
//! lines it writes are delivered to CloudWatch Logs as it writes them. The owning crate's suite
//! `attempt_timeout_on_declared_work.rs` pins the comparison itself over both paths, and
//! `batch_terminate_job_stops_a_running_container.rs` the same absence for a container a CALLER
//! stopped; what this suite adds is the container the SERVICE stopped at its own deadline.

use std::collections::BTreeMap;
use std::time::Instant;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The services, the network and the Batch call helper come from the sibling suite that already
/// exports them rather than being built again here.
use crate::batch_job_dependency_gate::{
    batch, network_of, router, until_terminal, DEADLINE, IMAGE, POLL_INTERVAL, REGION, SUCCEEDED,
};

/// The account this emulator mints its ARNs under, which the execution role below is named in.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The `CEStatus`/`JQStatus` a compute environment and a job queue come to rest in. Source:
/// `smithy_query(query="shape",shape="CEStatus,JQStatus")`.
const VALID: &str = "VALID";

/// The terminal `JobStatus` a timed-out job reaches. Source:
/// `smithy_query(query="shape",shape="JobStatus")`.
const FAILED: &str = "FAILED";

/// The Amazon ECS `lastStatus` of a task that is over, after which its container can write
/// nothing more. Source: `smithy_query(query="shape",shape="Task",member="lastStatus")` on the
/// Amazon ECS model.
const STOPPED: &str = "STOPPED";

/// The `statusReason` AWS Batch words the end of an attempt it terminated for its timeout with:
/// one fixed sentence naming that failure class — the attempt's duration exceeding the timeout
/// the request asked for — with nothing of the job in it. Spelled out here rather than imported,
/// so a wrong constant in the implementation cannot make this suite pass. Source: the member's
/// own documentation ("Batch terminates your jobs if they aren't finished") and the job-timeout
/// class of the AWS Batch User Guide.
const ATTEMPT_TIMEOUT_REASON: &str = "Job attempt duration exceeded timeout";

/// The log group every job's `awslogs` driver delivers to — the CALLER's own group, created
/// through CloudWatch Logs before any job runs — and the stream prefix its options name.
const LOG_GROUP: &str = "/simparity/batch-attempt-timeout";
const STREAM_PREFIX: &str = "attempt";

/// The compute environment and the queue in front of it that every row is submitted to.
const ENVIRONMENT: &str = "attempt-timeout-ce";
const QUEUE: &str = "attempt-timeout-queue";

/// How many vCPUs that environment offers, against the quarter of one each job asks for: room
/// for every row at once, so no row's attempt waits behind another row's.
const MAX_VCPUS: u32 = 16;

/// One CloudWatch Logs call, which must answer 200.
async fn logs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    json_rpc(router, case, "logs", "Logs_20140328", operation, body).await
}

/// One Amazon ECS call, which must answer 200.
async fn ecs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    json_rpc(
        router,
        case,
        "ecs",
        "AmazonEC2ContainerServiceV20141113",
        operation,
        body,
    )
    .await
}

/// One `awsJson1_1` call to the service signing as `service`, under `prefix.<operation>`.
async fn json_rpc(
    router: &MultiServiceRouter,
    case: &str,
    service: &str,
    prefix: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        )
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{prefix}.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = serde_json::from_slice(&payload)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&payload).into_owned()));
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {service} {operation}, got {status} with {parsed}"
    );
    parsed
}

/// What one row's attempt must come to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// The work states more than the allowance, so the SERVICE ends the attempt at its deadline.
    TimedOut,
    /// The work fits inside the allowance, or nothing bounds it, so the program reaches its own
    /// end and the job ends on the status it exited with.
    OnItsOwn,
}

/// One row of the table: the seconds its container's program states between the two lines it
/// writes, what the submit allows its attempt, and which side of the comparison that puts it on.
struct Row {
    case: &'static str,
    /// The seconds the program WAITS between the line it writes first and the line it writes
    /// last.
    waits_for: u32,
    /// `timeout.attemptDurationSeconds`, or `None` for a submit that states none.
    allowance: Option<u32>,
    ends: Ends,
}

/// The rows differ along what the rule generalises over — see the module header.
const ROWS: &[Row] = &[
    Row {
        case: "ten minutes of work under the documented minimum allowance",
        waits_for: 600,
        allowance: Some(60),
        ends: Ends::TimedOut,
    },
    Row {
        case: "five minutes of work under a two-minute allowance",
        waits_for: 300,
        allowance: Some(120),
        ends: Ends::TimedOut,
    },
    Row {
        // The control: the SAME work as the row above, inside an allowance it fits in, so the
        // program reaches the line after its wait and that line IS delivered.
        case: "five minutes of work inside an hour-long allowance",
        waits_for: 300,
        allowance: Some(3_600),
        ends: Ends::OnItsOwn,
    },
    Row {
        // And the same work with nothing bounding it at all: a job that states no timeout is
        // never terminated for one, however long its work states it takes.
        case: "five minutes of work and no timeout at all",
        waits_for: 300,
        allowance: None,
        ends: Ends::OnItsOwn,
    },
];

/// The line one row's container writes BEFORE its program waits, and the one it writes after.
/// Distinct per row, so no row can be read out of another row's stream.
fn first_line(index: usize) -> String {
    format!("START={index}")
}

/// See [`first_line`].
fn last_line(index: usize) -> String {
    format!("DONE={index}")
}

/// Register one row's job definition and answer its name: a FARGATE container job whose program
/// writes a line, waits, and writes another, delivering its output through the `awslogs` driver
/// into the caller's own log group.
async fn register(router: &MultiServiceRouter, row: &Row, index: usize) -> String {
    let name = format!("attempt-timeout-jd-{index}");
    let program = format!(
        "echo {}; sleep {}; echo {}",
        first_line(index),
        row.waits_for,
        last_line(index)
    );
    batch(
        router,
        row.case,
        "/v1/registerjobdefinition",
        &json!({
            "jobDefinitionName": &name,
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
                        "awslogs-stream-prefix": STREAM_PREFIX,
                    },
                },
            },
        }),
    )
    .await;
    name
}

/// Create the compute environment and the queue in front of it, and look again until both report
/// `VALID`.
async fn estate(router: &MultiServiceRouter, subnet: &str, security_group: &str) {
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
                "maxvCpus": MAX_VCPUS,
                "subnets": [subnet],
                "securityGroupIds": [security_group],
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
            "priority": 1,
            "state": "ENABLED",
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
            "setup: the estate never came to rest in {VALID}, last {environments} {queues}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again until Amazon ECS reports `task_arn` `STOPPED`: after that the container that ran
/// the program can write nothing more, which is what makes the absence of a line an answer
/// rather than a race.
async fn until_task_stopped(router: &MultiServiceRouter, case: &str, task_arn: &str) {
    let cluster = task_arn
        .split('/')
        .nth(1)
        .unwrap_or_else(|| panic!("case {case:?}: expected a task ARN, got {task_arn}"))
        .to_string();
    let deadline = Instant::now() + DEADLINE;
    loop {
        let tasks = ecs(
            router,
            case,
            "DescribeTasks",
            &json!({"cluster": &cluster, "tasks": [task_arn]}),
        )
        .await;
        if tasks["tasks"][0]["lastStatus"].as_str() == Some(STOPPED) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the task the attempt ran as never reached {STOPPED}, last {tasks}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The messages CloudWatch Logs holds in `stream`, oldest first.
async fn stream_messages(router: &MultiServiceRouter, case: &str, stream: &str) -> Vec<String> {
    let held = logs(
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
    held["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(str::to_string))
        .collect()
}

/// Look again until `stream` holds `wanted`, and answer every message it holds then. The driver
/// delivers a line as the container writes it, so this waits for the line rather than assuming
/// one call sees it.
async fn until_stream_holds(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    wanted: &str,
) -> Vec<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let messages = stream_messages(router, case, stream).await;
        if messages.iter().any(|message| message == wanted) {
            return messages;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted:?} in the stream {stream:?}, got {messages:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: an attempt whose work outlasts its `attemptDurationSeconds` is ended by the service at
/// that deadline — `FAILED`, carrying the attempt-timeout reason on the job and on the attempt,
/// `isTerminated`, no exit code — and the container it was running is STOPPED there, so its
/// stream holds only what it wrote before the deadline; an attempt inside its allowance, and one
/// bounded by no timeout, runs its program to the end and delivers every line of it.
#[tokio::test]
async fn an_attempt_past_its_timeout_is_terminated_and_its_container_stopped() {
    let router = router();
    let (subnet, security_group) = network_of(&router).await;
    logs(
        &router,
        "setup",
        "CreateLogGroup",
        &json!({"logGroupName": LOG_GROUP}),
    )
    .await;
    estate(&router, &subnet, &security_group).await;

    // Every row is submitted BEFORE any is waited on, so their attempts run together rather than
    // one after another.
    let mut submitted: BTreeMap<usize, String> = BTreeMap::new();
    for (index, row) in ROWS.iter().enumerate() {
        let definition = register(&router, row, index).await;
        let mut request = json!({
            "jobName": format!("attempt-timeout-job-{index}"),
            "jobQueue": QUEUE,
            "jobDefinition": &definition,
        });
        if let Some(seconds) = row.allowance {
            request["timeout"] = json!({"attemptDurationSeconds": seconds});
        }
        let answer = batch(&router, row.case, "/v1/submitjob", &request).await;
        let job_id = answer["jobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {:?}: expected a jobId in {answer}", row.case))
            .to_string();
        submitted.insert(index, job_id);
    }

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let job_id = &submitted[&index];
        let detail = until_terminal(&router, case, job_id).await;
        let stream = detail["attempts"][0]["container"]["logStreamName"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the attempt that ran must name its log stream, got {detail}")
            })
            .to_string();
        assert_eq!(
            detail["container"]["logStreamName"].as_str(),
            Some(stream.as_str()),
            "case {case:?}: the attempt and the container name one stream, got {detail}"
        );
        let task_arn = detail["attempts"][0]["container"]["taskArn"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the attempt must name the task it ran as, got {detail}")
            })
            .to_string();
        // Read once the task is over: after that nothing can write to the stream at all, so what
        // it holds is final and an absent line is an answer rather than a race.
        until_task_stopped(&router, case, &task_arn).await;

        match row.ends {
            Ends::TimedOut => {
                assert_eq!(
                    detail["status"].as_str(),
                    Some(FAILED),
                    "case {case:?}: work past its allowance is terminated {FAILED}, got {detail}"
                );
                assert_eq!(
                    detail["statusReason"].as_str(),
                    Some(ATTEMPT_TIMEOUT_REASON),
                    "case {case:?}: expected the attempt-timeout reason, got {detail}"
                );
                assert_eq!(
                    detail["attempts"][0]["statusReason"].as_str(),
                    Some(ATTEMPT_TIMEOUT_REASON),
                    "case {case:?}: the attempt reports why it ended too, got {detail}"
                );
                assert_eq!(
                    (
                        detail["isTerminated"].as_bool(),
                        detail["isCancelled"].as_bool()
                    ),
                    (Some(true), Some(false)),
                    "case {case:?}: the SERVICE terminated this job, nothing cancelled it, got \
                     {detail}"
                );
                assert!(
                    detail["container"]["exitCode"].is_null()
                        && detail["attempts"][0]["container"]["exitCode"].is_null(),
                    "case {case:?}: no exit code is invented for a container the service \
                     stopped, got {detail}"
                );
                // The attempt is BRACKETED by the instants it ran between, and its stop is the
                // DEADLINE the allowance named — `attemptDurationSeconds` after it started,
                // whatever instant the service noticed. No wall-clock duration is asserted of
                // it: a wait a container's program states is performed in compressed time, so
                // the clock between the two instants says nothing about the work the program
                // declared.
                let started_at = detail["startedAt"].as_i64().filter(|at| *at > 0);
                let stopped_at = detail["stoppedAt"].as_i64().filter(|at| *at > 0);
                let (Some(started_at), Some(stopped_at)) = (started_at, stopped_at) else {
                    panic!(
                        "case {case:?}: a terminated attempt reports both startedAt and \
                         stoppedAt, got {detail}"
                    );
                };
                let allowance = i64::from(row.allowance.unwrap_or_default());
                assert_eq!(
                    stopped_at,
                    started_at + allowance * 1_000,
                    "case {case:?}: expected the stop to be the deadline the allowance named \
                     ({started_at} + {allowance}s), got {detail}"
                );
                // And the container was really STOPPED there: the line its program wrote before
                // its wait is in the stream, and the line it would only have reached afterwards
                // is not.
                let messages = until_stream_holds(&router, case, &stream, &first_line(index)).await;
                assert_eq!(
                    messages,
                    vec![first_line(index)],
                    "case {case:?}: expected only the line written before the wait in \
                     {stream:?}, got {messages:?}"
                );
            }
            Ends::OnItsOwn => {
                assert_eq!(
                    detail["status"].as_str(),
                    Some(SUCCEEDED),
                    "case {case:?}: work inside its allowance ends on its own outcome, got \
                     {detail}"
                );
                assert_ne!(
                    detail["statusReason"].as_str(),
                    Some(ATTEMPT_TIMEOUT_REASON),
                    "case {case:?}: nothing timed this attempt out, got {detail}"
                );
                assert_eq!(
                    detail["container"]["exitCode"].as_i64(),
                    Some(0),
                    "case {case:?}: expected the status its container exited with, got {detail}"
                );
                assert_eq!(
                    detail["isTerminated"].as_bool(),
                    Some(false),
                    "case {case:?}: nothing terminated this job, got {detail}"
                );
                let messages = until_stream_holds(&router, case, &stream, &last_line(index)).await;
                assert_eq!(
                    messages,
                    vec![first_line(index), last_line(index)],
                    "case {case:?}: a program left to run writes the line before its wait AND \
                     the line after it, got {messages:?}"
                );
            }
        }
    }
}
