// SPDX-License-Identifier: CC0-1.0

//! What a compute environment's PUBLISHED MAXIMUM does to the jobs of a queue in front of it, and
//! what happens to the one held behind — driven end to end across the services that own the facts:
//! Batch, Amazon ECS, Amazon VPC and CloudWatch Logs on one engine.
//!
//! The RULE under test: **`ComputeResource$maxvCpus` is "the maximum number of vCPUs that a compute
//! environment can support", and `ResourceRequirement$value` for `VCPU` is "the number of vCPUs
//! reserved for the container", so the maximum is a CONCURRENCY bound: the reservations of the jobs
//! placed on one environment never exceed it, a job whose reservation does not fit waits where a
//! job waits to be placed ("the job is ready to be scheduled to a host", `JobStatus$RUNNABLE`) —
//! unplaced, so with no attempt and no log stream of its own — and it is placed once a job holding
//! capacity reaches a terminal status and gives that capacity back.** So the maximum SERIALISES the
//! jobs rather than refusing any of them: every job submitted is eventually given its turn and
//! `SUCCEEDED`s, the windows they ran in never overlap more deeply than the maximum allows, and the
//! output of a job that had to wait is delivered to a stream of its own whose first event is no
//! earlier than the last event of the job it waited for.
//!
//! Sources: `smithy_query(query="shape",shape="ComputeResource")` for `maxvCpus`,
//! `smithy_query(query="shape",shape="ResourceRequirement")` for a reservation,
//! `smithy_query(query="shape",shape="JobStatus")` for the ladder,
//! `smithy_query(query="shape",shape="AttemptDetail")` and `shape="AttemptContainerDetail"` for the
//! attempt a placement records and the stream it names.
//!
//! The rows differ along what the rule generalises over: the maximum the environment publishes,
//! what ONE job reserves of it (a whole vCPU, and more than one) and how many jobs contend for it —
//! so one row admits a single job at a time and another admits two of three. Each row has its own
//! compute environment and queue, and every row is submitted before any of them is waited on, so
//! no row is competing for another's capacity and a row's hold is its own environment's.
//!
//! The sibling suites pin the neighbouring bounds — `batch_consumable_resource_caps_running_fargate_jobs.rs`
//! the quantity of a consumable resource, `batch_job_waits_for_the_capacity_behind_its_queue.rs` the
//! capacity an environment has to provision first, and
//! `batch_sequential_array_children_run_one_at_a_time.rs` the ordering a dependency imposes on an
//! array's children — and what this suite adds is the vCPU maximum: the hold, the hand-off when it
//! frees, and the per-job log ordering that follows.
//!
//! Nothing here asserts on elapsed time. Every wait looks again for the CONDITION, and the
//! orderings are read off the instants the SERVICE reports (`JobDetail$startedAt`/`stoppedAt`, a log
//! event's own timestamp), so a loaded machine makes fewer reads rather than a different answer.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The wire plumbing an assembled-emulator Batch suite needs is this test tree's, declared once
// beside the suite that first needed it: the router mounting Batch, Amazon ECS, Amazon EC2 and
// CloudWatch Logs over one engine, the signed Batch call, and the network built through Amazon
// EC2's own API, so every id a placement names is one that service minted.
use crate::batch_job_dependency_gate::{
    batch, deepest_overlap, network_of, router, IMAGE, POLL_INTERVAL, REGION, SUCCEEDED,
};

/// The account this emulator mints its ARNs under, which the execution role below is named in.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The `CEStatus`/`JQStatus` a compute environment and a job queue come to rest in.
const VALID: &str = "VALID";

/// The `JobStatus` members this suite judges by, spelled out rather than imported from the
/// service crate so a wrong constant in the implementation cannot make the suite pass. Source:
/// `smithy_query(query="shape",shape="JobStatus")`.
const SUBMITTED: &str = "SUBMITTED";
const PENDING: &str = "PENDING";
const RUNNABLE: &str = "RUNNABLE";
const STARTING: &str = "STARTING";
const RUNNING: &str = "RUNNING";
const FAILED: &str = "FAILED";

/// The statuses of a job that is still BEFORE its queue's gate: accepted, and waiting for its
/// turn, so holding nothing.
const BEFORE_THE_QUEUE: [&str; 3] = [SUBMITTED, PENDING, RUNNABLE];

/// The log group every container below delivers to through the `awslogs` driver, created through
/// CloudWatch Logs' own API before anything is submitted.
const LOG_GROUP: &str = "/emulator/batch/queue-drain";

/// How long a wait gives the clocks: far above the spans Batch and Amazon ECS give the moves a
/// placed job's task makes, times the jobs of one row that run one after another. Every wait looks
/// again for the CONDITION rather than sleeping a fixed stretch, so a loaded machine delays a row
/// instead of breaking it.
const DEADLINE: Duration = Duration::from_secs(240);

/// The seconds each container's program WAITS between the two lines it writes, as the value the
/// submit hands it. Its own words, so what it costs this emulator is the Amazon ECS crate's
/// business and not this suite's: nothing here is asserted off it.
const HOLDS_FOR: &str = "15";

/// A SigV4 credential scope naming CloudWatch Logs, which is what routes the request. The key id
/// and signature are not credentials: the router runs with request authentication off.
fn logs_authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/logs/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One CloudWatch Logs call, which must answer 200.
pub(crate) async fn logs(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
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

/// The `JobDetail`s `DescribeJobs` reports for `ids`, in the order asked for.
async fn describe_jobs(router: &MultiServiceRouter, case: &str, ids: &[String]) -> Vec<Value> {
    let body = batch(router, case, "/v1/describejobs", &json!({"jobs": ids})).await;
    let jobs = body["jobs"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        jobs.len(),
        ids.len(),
        "case {case:?}: expected one described job per id, got {body}"
    );
    jobs
}

/// Whether `detail` is a job that has been given its turn and has not finished with it: it is
/// reported past its queue, or a task has already been made for it (an attempt
/// `AttemptContainerDetail$taskArn` names), which is the instant it starts holding capacity.
fn holds_its_turn(detail: &Value) -> bool {
    let status = detail["status"].as_str().unwrap_or_default();
    if matches!(status, SUCCEEDED | FAILED) {
        return false;
    }
    matches!(status, STARTING | RUNNING)
        || detail["attempts"]
            .as_array()
            .is_some_and(|attempts| !attempts.is_empty())
}

/// The window `detail` ran in, read off the instants the SERVICE reports for it.
fn window(case: &str, detail: &Value) -> (i64, i64) {
    let started = detail["startedAt"].as_i64().unwrap_or_else(|| {
        panic!("case {case:?}: a job that ran reports an integral startedAt, got {detail}")
    });
    let stopped = detail["stoppedAt"].as_i64().unwrap_or_else(|| {
        panic!("case {case:?}: a job that ran reports an integral stoppedAt, got {detail}")
    });
    assert!(
        stopped >= started,
        "case {case:?}: a run stops at or after it started, got {detail}"
    );
    (started, stopped)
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

/// One row of the table: what the environment publishes, what one job reserves of it, and how many
/// jobs contend for it.
struct Row {
    case: &'static str,
    /// `ComputeResource$maxvCpus`, the maximum the environment publishes.
    max_vcpus: i64,
    /// The `VCPU` and `MEMORY` values each job's container reserves, as the members carry them.
    reservation: (&'static str, &'static str),
    /// How many jobs are submitted at once.
    jobs: usize,
    /// How many of them fit inside the maximum at one instant.
    fits: usize,
}

/// The rows. They differ along the maximum published, the reservation one job makes of it and how
/// many jobs contend — so one row admits one job at a time (the recorded shape), one admits two of
/// three, and one holds a job back on a reservation of more than a whole vCPU.
const ROWS: &[Row] = &[
    Row {
        case: "one vCPU published, two jobs reserving one each",
        max_vcpus: 1,
        reservation: ("1", "2048"),
        jobs: 2,
        fits: 1,
    },
    Row {
        case: "two vCPUs published, three jobs reserving one each",
        max_vcpus: 2,
        reservation: ("1", "2048"),
        jobs: 3,
        fits: 2,
    },
    Row {
        case: "two vCPUs published, two jobs reserving two each",
        max_vcpus: 2,
        reservation: ("2", "4096"),
        jobs: 2,
        fits: 1,
    },
];

/// One row being watched: its jobs, and what the reads of them have shown so far.
struct Watched<'row> {
    row: &'row Row,
    /// The jobs, in the order they were submitted, with the marker each one's container labels
    /// its lines with.
    jobs: Vec<(String, String)>,
    /// The jobs that have been OBSERVED holding their turn.
    seen_holding: BTreeSet<String>,
    /// The `JobDetail`s of the read that found every job terminal, and `None` while the row is
    /// still running.
    finals: Option<Vec<Value>>,
}

/// RULE: `maxvCpus` caps the reservations placed on one compute environment at any instant, a job
/// that does not fit waits UNPLACED in its queue — no attempt, no log stream — and is placed once a
/// job holding capacity goes terminal, so every job runs, the windows never overlap more deeply
/// than the maximum allows, and a job that waited writes its own stream no earlier than the job it
/// waited for finished writing.
#[tokio::test]
async fn a_capped_environment_holds_a_job_then_runs_it_when_capacity_frees() {
    let router = router();
    let network = network_of(&router).await;
    logs(
        &router,
        "setup",
        "CreateLogGroup",
        &json!({"logGroupName": LOG_GROUP}),
    )
    .await;

    // Every row's estate and jobs are built and SUBMITTED up front, so the rows contend beside one
    // another in the one emulator and the suite waits for the longest of them rather than for
    // their sum. Each row has its own compute environment and queue, so no row is competing for
    // another's capacity.
    let mut rows: Vec<Watched> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let environment = format!("batch-drain-ce-{index}");
        let queue = format!("batch-drain-queue-{index}");
        let prefix = format!("drain{index}");
        estate(
            &router,
            case,
            &environment,
            &queue,
            row.max_vcpus,
            &network,
        )
        .await;
        let mut jobs: Vec<(String, String)> = Vec::with_capacity(row.jobs);
        for position in 0..row.jobs {
            let marker = format!("CAP{index}-{position}");
            let definition = format!("batch-drain-jd-{index}-{position}");
            register(
                &router,
                case,
                &definition,
                &prefix,
                &marker,
                row.reservation,
            )
            .await;
            // The jobs are submitted one after another with nothing waited on in between, so
            // which of them the scheduler admits is the scheduler's decision and not this
            // suite's ordering. `HOLD` is handed to the container by the submit itself.
            let answered = batch(
                &router,
                case,
                "/v1/submitjob",
                &json!({
                    "jobName": format!("batch-drain-job-{index}-{position}"),
                    "jobQueue": &queue,
                    "jobDefinition": &definition,
                    "containerOverrides": {
                        "environment": [{"name": "HOLD", "value": HOLDS_FOR}],
                    },
                }),
            )
            .await;
            let id = answered["jobId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a jobId, got {answered}"))
                .to_string();
            jobs.push((id, marker));
        }
        rows.push(Watched {
            row,
            jobs,
            seen_holding: BTreeSet::new(),
            finals: None,
        });
    }

    // Watch every row until all its jobs are terminal, judging each observation as it is made: no
    // instant may show more jobs holding their turn than the maximum fits, and a job that has not
    // been given its turn has been placed on nothing — no attempt and no stream of its own.
    let deadline = Instant::now() + DEADLINE;
    loop {
        let mut all_settled = true;
        for watched in &mut rows {
            if watched.finals.is_some() {
                continue;
            }
            let row = watched.row;
            let case = row.case;
            let ids: Vec<String> = watched.jobs.iter().map(|(id, _)| id.clone()).collect();
            let details = describe_jobs(&router, case, &ids).await;
            let holding: Vec<&Value> = details
                .iter()
                .filter(|detail| holds_its_turn(detail))
                .collect();
            assert!(
                holding.len() <= row.fits,
                "case {case:?}: at most {} job(s) reserving {} vCPU fit inside {} at one \
                 instant, got {} holding: {details:?}",
                row.fits,
                row.reservation.0,
                row.max_vcpus,
                holding.len()
            );
            for detail in &holding {
                if let Some(id) = detail["jobId"].as_str() {
                    watched.seen_holding.insert(id.to_string());
                }
            }
            for detail in &details {
                let status = detail["status"].as_str().unwrap_or_default();
                if !BEFORE_THE_QUEUE.contains(&status) || holds_its_turn(detail) {
                    continue;
                }
                assert!(
                    detail["attempts"]
                        .as_array()
                        .is_none_or(|attempts| attempts.is_empty())
                        && detail["container"]["logStreamName"].is_null(),
                    "case {case:?}: a job still waiting for its turn has been placed on \
                     nothing, so it has no attempt and no log stream, got {detail}"
                );
            }
            if details
                .iter()
                .all(|detail| detail["status"].as_str() == Some(SUCCEEDED))
            {
                watched.finals = Some(details);
            } else {
                all_settled = false;
            }
        }
        if all_settled {
            break;
        }
        let unsettled: Vec<&str> = rows
            .iter()
            .filter(|watched| watched.finals.is_none())
            .map(|watched| watched.row.case)
            .collect();
        assert!(
            Instant::now() < deadline,
            "the jobs of {unsettled:?} never all reached {SUCCEEDED}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    for watched in &rows {
        let row = watched.row;
        let case = row.case;
        let finals = watched
            .finals
            .as_ref()
            .unwrap_or_else(|| panic!("case {case:?}: every row settled before this point"));
        // The cap SERIALISES the jobs, it never refuses them: every one of them was given its
        // turn and ran.
        assert_eq!(
            watched.seen_holding.len(),
            row.jobs,
            "case {case:?}: every job must be observed holding its turn, saw {:?} of {} jobs",
            watched.seen_holding,
            row.jobs
        );
        let windows: Vec<(i64, i64)> = finals.iter().map(|detail| window(case, detail)).collect();
        let deepest = deepest_overlap(&windows);
        assert!(
            deepest <= row.fits,
            "case {case:?}: at most {} job(s) can be in flight inside {} vCPU at one instant, \
             the windows {windows:?} overlap {deepest} deep",
            row.fits,
            row.max_vcpus
        );

        // Each job's own output, in its own stream — and for a row the maximum serialises, the
        // stream of the job that waited opens no earlier than the one it waited for closed.
        let mut ordered: Vec<(i64, Vec<(i64, String)>)> = Vec::with_capacity(finals.len());
        for (detail, (_, marker)) in finals.iter().zip(&watched.jobs) {
            let stream = stream_of(case, detail);
            let events = until_delivered(&router, case, &stream, &lines_of(marker)).await;
            ordered.push((window(case, detail).0, events));
        }
        if row.fits == 1 {
            ordered.sort_by_key(|(started, _)| *started);
            for pair in ordered.windows(2) {
                let earlier = pair[0].1.last().map(|(at, _)| *at).unwrap_or_default();
                let later = pair[1].1.first().map(|(at, _)| *at).unwrap_or_default();
                assert!(
                    later >= earlier,
                    "case {case:?}: the waiting job's first event comes no earlier than the \
                     last event of the job it waited for, got {later} after {earlier} in \
                     {ordered:?}"
                );
            }
        }
    }
}
