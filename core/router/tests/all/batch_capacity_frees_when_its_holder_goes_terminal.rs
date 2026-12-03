// SPDX-License-Identifier: CC0-1.0

//! What RELEASES a compute environment's capacity, and what the job HELD behind it then does —
//! driven end to end across the services that own the facts: Batch, Amazon ECS, Amazon VPC and
//! CloudWatch Logs on one engine.
//!
//! The RULE under test: **`ComputeResource$maxvCpus` is "the maximum number of vCPUs that a
//! compute environment can support" and `ResourceRequirement$value` for `VCPU` is "the number of
//! vCPUs reserved for the container", so the maximum is a CONCURRENCY bound: a `RUNNABLE` job
//! whose reservation does not fit what is free waits where a job waits to be placed ("the job is
//! ready to be scheduled to a host", `JobStatus$RUNNABLE`) — unplaced, so with no attempt and no
//! log stream of its own — and the vCPUs a job holds go back the instant that job reaches a
//! TERMINAL status, whatever took it there, which is when the next job that fits is placed and
//! run.** So the cap serialises jobs rather than refusing them, and the hand-off is owed by the
//! terminal status and not by the call that happened to observe it.
//!
//! Sources: `smithy_query(query="shape",shape="ComputeResource")` for `maxvCpus`,
//! `smithy_query(query="shape",shape="ResourceRequirement")` for a reservation,
//! `smithy_query(query="shape",shape="JobStatus")` for the ladder and its terminal pair,
//! `smithy_query(query="operation",operation="TerminateJob")` ("terminates a job in a job queue.
//! Jobs that are in a `SUBMITTED`, `PENDING`, or `RUNNABLE` state are cancelled... Jobs that
//! progressed to the `STARTING` or `RUNNING` state are terminated") for the other way a holder
//! reaches one, and `smithy_query(query="shape",shape="AttemptContainerDetail")` for the attempt
//! a placement records and the stream it names.
//!
//! The rows differ along what the rule generalises over: **when the held job ARRIVES** (it is
//! submitted only once the holder is already observed `RUNNING`, so the cap is full before it is
//! asked for anything — the shape the sibling suite
//! `batch_queue_drains_as_its_capacity_frees.rs` does not cover, which submits every job up
//! front), **what takes the holder TERMINAL** (its own container running to its end, and a
//! `TerminateJob` that ends it while it runs) and **what one job reserves of the published
//! maximum** (a whole vCPU of one, two vCPUs of two).
//!
//! Nothing here asserts on elapsed time. Every wait looks again for the CONDITION, and the
//! orderings are read off the instants the SERVICE reports (`JobDetail$startedAt`/`stoppedAt`, a
//! log event's own timestamp), so a loaded machine makes fewer reads rather than a different
//! answer.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The wire plumbing an assembled-emulator Batch suite needs is this test tree's, declared once
// beside the suite that first needed it: the router mounting Batch, Amazon ECS, Amazon EC2 and
// CloudWatch Logs over one engine, the signed Batch call, and the network built through Amazon
// EC2's own API, so every id a placement names is one that service minted.
use crate::batch_job_dependency_gate::{
    batch, network_of, router, terminal, FAILED, IMAGE, POLL_INTERVAL, REGION, SUCCEEDED,
};

/// The account this emulator mints its ARNs under, which the execution role below is named in.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The `CEStatus`/`JQStatus` a compute environment and a job queue come to rest in.
const VALID: &str = "VALID";

/// The `JobStatus` members this suite judges by, spelled out rather than imported from the
/// service crate so a wrong constant in the implementation cannot make the suite pass. Source:
/// `smithy_query(query="shape",shape="JobStatus")`.
const RUNNABLE: &str = "RUNNABLE";
const STARTING: &str = "STARTING";
const RUNNING: &str = "RUNNING";

/// The log group every container below delivers to through the `awslogs` driver, created through
/// CloudWatch Logs' own API before anything is submitted.
const LOG_GROUP: &str = "/emulator/batch/capacity-handoff";

/// How long a wait gives the clocks: far above the spans Batch and Amazon ECS give the moves a
/// placed job's task makes, times the two jobs of a row that run one after another. Every wait
/// looks again for the CONDITION rather than sleeping a fixed stretch, so a loaded machine delays
/// a row instead of breaking it.
const DEADLINE: Duration = Duration::from_secs(240);

/// The seconds each container's program WAITS between the two lines it writes, as the value the
/// submit hands it. Wide enough that the held job is read while the holder still holds, and the
/// wall clock this emulator spends on it is the Amazon ECS crate's business: nothing here is
/// asserted off either number.
const HOLDS_FOR: &str = "30";

/// A SigV4 credential scope naming CloudWatch Logs, which is what routes the request. The key id
/// and signature are not credentials: the router runs with request authentication off.
fn logs_authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/logs/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One CloudWatch Logs call, which must answer 200.
async fn logs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("logs.{REGION}.amazonaws.com"))
        .header("authorization", logs_authorization())
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("Logs_20140328.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = serde_json::from_slice(&payload)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&payload).into_owned()));
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CloudWatch Logs {operation}, got {status} with \
         {parsed}"
    );
    parsed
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

/// Look again until `stream` holds exactly `wanted`, and answer the events it then holds. The
/// driver delivers a line as the container writes it, so this waits for the CONDITION rather than
/// assuming one call sees every line.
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

/// Look again until the one resource `request` describes reports `VALID`.
async fn until_valid(
    router: &MultiServiceRouter,
    case: &str,
    uri: &str,
    request: &Value,
    member: &str,
) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = batch(router, case, uri, request).await;
        if body[member][0]["status"].as_str() == Some(VALID) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {uri} never reported {VALID}, last {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The one `JobDetail` `DescribeJobs` reports for `id`.
async fn described(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let body = batch(router, case, "/v1/describejobs", &json!({"jobs": [id]})).await;
    let jobs = body["jobs"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        jobs.len(),
        1,
        "case {case:?}: expected exactly one described job, got {body}"
    );
    jobs[0].clone()
}

/// Whether `detail` is a job that has been given its turn and has not finished with it: it is
/// reported past its queue, or a task has already been made for it (an attempt
/// `AttemptContainerDetail$taskArn` names), which is the instant it starts holding capacity.
fn holds_its_turn(detail: &Value) -> bool {
    let status = detail["status"].as_str().unwrap_or_default();
    if terminal(status) {
        return false;
    }
    matches!(status, STARTING | RUNNING)
        || detail["attempts"]
            .as_array()
            .is_some_and(|attempts| !attempts.is_empty())
}

/// Whether `detail` is a job the scheduler has placed on NOTHING: no attempt was ever started for
/// it and no stream was ever named for its container.
fn unplaced(detail: &Value) -> bool {
    detail["attempts"]
        .as_array()
        .is_none_or(|attempts| attempts.is_empty())
        && detail["container"]["logStreamName"].is_null()
}

/// The instant `name` reports on `detail`, which a job that ran reports as an integer.
fn instant_of(case: &str, detail: &Value, name: &str) -> i64 {
    detail[name].as_i64().unwrap_or_else(|| {
        panic!("case {case:?}: expected an integral {name}, got {detail}")
    })
}

/// The stream a job's container wrote to, which the placement named
/// (`ContainerDetail$logStreamName`).
fn stream_of(case: &str, detail: &Value) -> String {
    detail["container"]["logStreamName"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: a container that ran names the stream it wrote to, got {detail}")
        })
        .to_string()
}

/// The two lines one container writes: one before its wait and one after, labelled with the
/// marker that container was handed, so no run can be read out of another's stream.
fn lines_of(marker: &str) -> [String; 2] {
    [format!("BEGIN={marker}"), format!("DONE={marker}")]
}

/// Register a Fargate job definition whose program writes a line, waits for the seconds the
/// submit hands it, and writes another — delivering its output through the `awslogs` driver into
/// [`LOG_GROUP`] under `prefix`.
async fn register(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    prefix: &str,
    marker: &str,
    reservation: (&str, &str),
) {
    let program = format!("echo BEGIN={marker}; sleep $HOLD; echo DONE={marker}");
    batch(
        router,
        case,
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
                    {"type": "VCPU", "value": reservation.0},
                    {"type": "MEMORY", "value": reservation.1},
                ],
                "networkConfiguration": {"assignPublicIp": "ENABLED"},
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": {
                        "awslogs-group": LOG_GROUP,
                        "awslogs-region": REGION,
                        "awslogs-stream-prefix": prefix,
                    },
                },
            },
        }),
    )
    .await;
}

/// Create a `MANAGED` Fargate compute environment publishing `max_vcpus`, the `ENABLED` queue
/// over it, and observe both come to rest in `VALID`.
async fn estate(
    router: &MultiServiceRouter,
    case: &str,
    environment: &str,
    queue: &str,
    max_vcpus: i64,
    network: &(String, String),
) {
    batch(
        router,
        case,
        "/v1/createcomputeenvironment",
        &json!({
            "computeEnvironmentName": environment,
            "type": "MANAGED",
            "state": "ENABLED",
            "computeResources": {
                "type": "FARGATE",
                "maxvCpus": max_vcpus,
                "subnets": [&network.0],
                "securityGroupIds": [&network.1],
            },
        }),
    )
    .await;
    batch(
        router,
        case,
        "/v1/createjobqueue",
        &json!({
            "jobQueueName": queue,
            "state": "ENABLED",
            "priority": 1,
            "computeEnvironmentOrder": [{"order": 1, "computeEnvironment": environment}],
        }),
    )
    .await;
    until_valid(
        router,
        case,
        "/v1/describecomputeenvironments",
        &json!({"computeEnvironments": [environment]}),
        "computeEnvironments",
    )
    .await;
    until_valid(
        router,
        case,
        "/v1/describejobqueues",
        &json!({"jobQueues": [queue]}),
        "jobQueues",
    )
    .await;
}

/// Submit one job of `definition` into `queue`, handing its container the seconds it waits, and
/// answer its `jobId`.
async fn submit(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    queue: &str,
    definition: &str,
) -> String {
    let answered = batch(
        router,
        case,
        "/v1/submitjob",
        &json!({
            "jobName": name,
            "jobQueue": queue,
            "jobDefinition": definition,
            "containerOverrides": {"environment": [{"name": "HOLD", "value": HOLDS_FOR}]},
        }),
    )
    .await;
    answered["jobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a jobId, got {answered}"))
        .to_string()
}

/// Look again until `id` reports `wanted`, and answer the detail that first did.
async fn until_status(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    wanted: &str,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let detail = described(router, case, id).await;
        if detail["status"].as_str() == Some(wanted) {
            return detail;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job never reported {wanted}, last {detail}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What ends the job holding the environment's capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// Its own container runs to its end, so the job SUCCEEDS.
    ItsOwnProgram,
    /// A `TerminateJob` ends it while it runs, so the job FAILS carrying the caller's reason.
    TerminateJob,
}

/// One row: what the environment publishes, what one job reserves of it, and what takes the
/// holder to a terminal status.
struct Row {
    case: &'static str,
    /// `ComputeResource$maxvCpus`, the maximum the environment publishes.
    max_vcpus: i64,
    /// The `VCPU` and `MEMORY` values each job's container reserves, as the members carry them.
    reservation: (&'static str, &'static str),
    /// What ends the holder.
    ends: Ends,
}

/// The rows. They differ along what takes the holder terminal and what one job reserves of the
/// published maximum; in every one of them the held job is submitted only once the holder is
/// already `RUNNING`, so the capacity is full before the held job asks for any.
const ROWS: &[Row] = &[
    Row {
        case: "one vCPU published, the holder's own program ends it",
        max_vcpus: 1,
        reservation: ("1", "2048"),
        ends: Ends::ItsOwnProgram,
    },
    Row {
        case: "one vCPU published, TerminateJob ends the holder",
        max_vcpus: 1,
        reservation: ("1", "2048"),
        ends: Ends::TerminateJob,
    },
    Row {
        case: "two vCPUs published, two reserved each, the holder's own program ends it",
        max_vcpus: 2,
        reservation: ("2", "4096"),
        ends: Ends::ItsOwnProgram,
    },
];

/// RULE: the vCPUs a job holds go back the instant it reaches a terminal status — whatever took it
/// there — and the job the maximum was holding `RUNNABLE` and UNPLACED is then placed, runs and
/// SUCCEEDS, with its own stream opening no earlier than its own placement.
#[tokio::test]
async fn capacity_frees_when_its_holder_goes_terminal_and_the_held_job_then_runs() {
    let router = router();
    let network = network_of(&router).await;
    logs(
        &router,
        "setup",
        "CreateLogGroup",
        &json!({"logGroupName": LOG_GROUP}),
    )
    .await;

    // The rows are driven beside one another in the one emulator, each over its own compute
    // environment and queue, so no row competes for another's capacity and the suite waits for
    // the longest row rather than for their sum.
    tokio::join!(
        drive(&router, 0, &ROWS[0], &network),
        drive(&router, 1, &ROWS[1], &network),
        drive(&router, 2, &ROWS[2], &network),
    );
}

/// Drive one row: fill the environment's capacity with a holder, submit the job that does not
/// fit, end the holder the row's own way, and judge the hand-off.
async fn drive(
    router: &MultiServiceRouter,
    index: usize,
    row: &Row,
    network: &(String, String),
) {
    let case = row.case;
    let environment = format!("batch-handoff-ce-{index}");
    let queue = format!("batch-handoff-queue-{index}");
    let prefix = format!("handoff{index}");
    estate(router, case, &environment, &queue, row.max_vcpus, network).await;

    let holder_definition = format!("batch-handoff-jd-{index}-holder");
    let held_definition = format!("batch-handoff-jd-{index}-held");
    let holder_marker = format!("HOLDER{index}");
    let held_marker = format!("HELD{index}");
    register(
        router,
        case,
        &holder_definition,
        &prefix,
        &holder_marker,
        row.reservation,
    )
    .await;
    register(
        router,
        case,
        &held_definition,
        &prefix,
        &held_marker,
        row.reservation,
    )
    .await;

    // The holder fills the published maximum on its own, and the held job is submitted only once
    // the holder is REPORTED running: the cap is full before the scheduler is ever asked for the
    // second job's reservation.
    let holder = submit(
        router,
        case,
        &format!("batch-handoff-holder-{index}"),
        &queue,
        &holder_definition,
    )
    .await;
    until_status(router, case, &holder, RUNNING).await;
    let held = submit(
        router,
        case,
        &format!("batch-handoff-held-{index}"),
        &queue,
        &held_definition,
    )
    .await;

    // The job that does not fit waits where a job waits to be placed, and it has been placed on
    // nothing: no attempt, no stream.
    let waiting = until_status(router, case, &held, RUNNABLE).await;
    assert!(
        unplaced(&waiting),
        "case {case:?}: a job the maximum holds back has been placed on nothing, so it has no \
         attempt and no log stream, got {waiting}"
    );
    let holding = described(router, case, &holder).await;
    assert!(
        holds_its_turn(&holding),
        "case {case:?}: the holder must still hold the capacity while the second job waits, got \
         {holding}"
    );

    // What takes the holder terminal is the row's own: its program running to its end, or a
    // caller's `TerminateJob` while it runs.
    let terminated_with = "freeing the capacity for the job behind it";
    if row.ends == Ends::TerminateJob {
        batch(
            router,
            case,
            "/v1/terminatejob",
            &json!({"jobId": &holder, "reason": terminated_with}),
        )
        .await;
    }
    let expected_end = match row.ends {
        Ends::ItsOwnProgram => SUCCEEDED,
        Ends::TerminateJob => FAILED,
    };

    // Until the holder is terminal the held job is still held: no read may show both of them
    // holding the capacity at once, because together they reserve more than the maximum.
    let deadline = Instant::now() + DEADLINE;
    let ended = loop {
        let holding = described(router, case, &holder).await;
        let waiting = described(router, case, &held).await;
        if !terminal(holding["status"].as_str().unwrap_or_default()) {
            assert!(
                !(holds_its_turn(&holding) && holds_its_turn(&waiting)),
                "case {case:?}: the jobs reserve {} vCPU each of a maximum of {}, so only one of \
                 them may hold it at any instant, got {holding} and {waiting}",
                row.reservation.0,
                row.max_vcpus
            );
        }
        if holding["status"].as_str() == Some(expected_end) {
            break holding;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the holder never reported {expected_end}, last {holding}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    if row.ends == Ends::TerminateJob {
        assert_eq!(
            ended["statusReason"].as_str(),
            Some(terminated_with),
            "case {case:?}: a terminated job carries the caller's own reason, got {ended}"
        );
    }

    // The capacity is back, so the held job is placed and runs to its own end — which is the
    // whole point of the cap: it serialises the work, it never refuses it.
    let ran = until_status(router, case, &held, SUCCEEDED).await;
    assert!(
        !unplaced(&ran),
        "case {case:?}: the job the hand-off released was placed, so it records an attempt and \
         the stream its container wrote to, got {ran}"
    );
    let released_at = instant_of(case, &ended, "stoppedAt");
    let started_at = instant_of(case, &ran, "startedAt");
    assert!(
        started_at >= released_at,
        "case {case:?}: the held job's container starts no earlier than the holder gave the \
         capacity back, got {started_at} after {released_at}"
    );

    // Its own output, in a stream of its own, holding its own two lines and nothing of the
    // holder's — and opening no earlier than its placement.
    let stream = stream_of(case, &ran);
    let events = until_delivered(router, case, &stream, &lines_of(&held_marker)).await;
    let first = events
        .first()
        .map(|(at, _)| *at)
        .unwrap_or_else(|| panic!("case {case:?}: the stream {stream} holds the lines it was just \
                                  asserted to hold"));
    assert!(
        first >= released_at,
        "case {case:?}: the held container's first line comes no earlier than the capacity it \
         waited for was released, got {first} after {released_at} in {events:?}"
    );
}
