// SPDX-License-Identifier: CC0-1.0

//! What a SEQUENTIAL array job's children do to EACH OTHER, driven end to end across the
//! services that own the facts: Batch, Amazon ECS, Amazon VPC and CloudWatch Logs on one engine.
//!
//! The RULE under test: **a `dependsOn` entry of type `SEQUENTIAL` orders an array's own
//! children — "you can specify a SEQUENTIAL type dependency without specifying a job ID for
//! array jobs so that each child array job completes sequentially, starting at index 0"
//! (`SubmitJob$dependsOn`) — so the child at index `i` is not placed until the child at index
//! `i - 1` has reached a terminal status, whatever capacity the queue behind it has free; each
//! child still RUNS its own container with its own `ArrayPropertiesDetail$index` and delivers
//! the lines that container wrote to a stream of its own
//! (`AttemptContainerDetail$logStreamName`, "the name of the CloudWatch Logs log stream that's
//! associated with the container"), so child `i`'s first event is no earlier than child
//! `i - 1`'s last; and the parent — whose status is what its children add up to — ends
//! `SUCCEEDED` with `ArrayPropertiesDetail$statusSummary` counting every one of them.**
//!
//! The rows differ along what the rule generalises over: the array's SIZE, WHAT each child's
//! program states about its own time (a wait between the two lines it writes, against none at
//! all) — so the ordering is read off programs whose containers are up for very different spans —
//! and HOW the submit states the ordering: the documented entry that carries no job id, the same
//! type carrying one (a job the whole array waits for as well, which orders the children just the
//! same), and — the other end of the rule — an array submitted with NO dependency at all, whose
//! children are therefore ordered by nothing and run beside each other.
//! The capacity behind the queue is wide enough to run every child of every array at once, so
//! nothing but the dependency can serialise them, and every array is submitted before any of them
//! is waited on: the children of one array run BESIDE the children of the others, which is what
//! shows the ordering is per array rather than a queue that admits one job at a time.
//!
//! Sources: `smithy_query(query="shape",shape="ArrayJobDependency")` for the dependency types,
//! `smithy_query(query="doc",shape="SubmitJobRequest",member="dependsOn")` for the sequential
//! array form, `smithy_query(query="shape",shape="ArrayPropertiesDetail")` for a child's `index`
//! and a parent's `size`/`statusSummary`, `smithy_query(query="shape",shape="AttemptDetail")`
//! and `shape="AttemptContainerDetail"` for the attempt's instants and its `logStreamName`, and
//! `smithy_query(query="shape",shape="JobStatus")` for the statuses.
//!
//! Only the assembled router reaches this end of it: a placed Fargate child's container runs as
//! an Amazon ECS task of the compute environment's cluster, on a subnet Amazon VPC holds, and
//! the lines it writes are delivered to CloudWatch Logs. The sibling suites pin the pieces
//! either side — `batch_sequential_array_stops_at_the_first_failing_child.rs` the gate a FAILING
//! child closes, `batch_array_children_log_their_own_index.rs` the per-child index and stream —
//! and what this suite adds is the SERIALISATION of children that all succeed: that each one
//! really ran, in ascending index order, one after another.

use std::time::Instant;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The services, the network and the Batch call helper come from the sibling suite that already
/// exports them rather than being built again here.
use crate::batch_job_dependency_gate::{
    batch, deepest_overlap, network_of, router, until_terminal, DEADLINE, IMAGE, POLL_INTERVAL,
    REGION, SUCCEEDED,
};

/// The account this emulator mints its ARNs under, which the execution role below is named in.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The `CEStatus`/`JQStatus` a compute environment and a job queue come to rest in. Source:
/// `smithy_query(query="shape",shape="CEStatus,JQStatus")`.
const VALID: &str = "VALID";

/// The dependency type that orders an array's own children. Source:
/// `smithy_query(query="shape",shape="ArrayJobDependency")` — [N_TO_N, SEQUENTIAL].
const SEQUENTIAL: &str = "SEQUENTIAL";

/// The log group every child's `awslogs` configuration delivers to, created through CloudWatch
/// Logs' own API before anything is submitted, and the stream prefix it names.
const LOG_GROUP: &str = "/simparity/batch-sequential-array-order";
const STREAM_PREFIX: &str = "stage";

/// The compute environment and the queue in front of it that every array below is submitted to.
const ENVIRONMENT: &str = "sequential-order-ce";
const QUEUE: &str = "sequential-order-queue";

/// How many vCPUs that environment offers, against the quarter of one each child asks for: room
/// for every child of every row at the same time, so capacity is never what serialises them.
const MAX_VCPUS: u32 = 16;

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
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/logs/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        )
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

/// One event of a log stream: the instant it was delivered at and the line it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Event {
    at: i64,
    message: String,
}

/// The events CloudWatch Logs holds in `stream`, oldest first.
async fn events_in(router: &MultiServiceRouter, case: &str, stream: &str) -> Vec<Event> {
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
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| {
            Some(Event {
                at: event["timestamp"].as_i64()?,
                message: event["message"].as_str()?.to_string(),
            })
        })
        .collect()
}

/// Look again until `stream` holds exactly the lines `wanted`, and answer the events it holds
/// then. The driver delivers a line as the container writes it, so this waits for the CONDITION
/// rather than assuming one call sees every line.
async fn until_stream_holds(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    wanted: &[String],
) -> Vec<Event> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = events_in(router, case, stream).await;
        let lines: Vec<String> = held.iter().map(|event| event.message.clone()).collect();
        if lines == wanted {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stream {stream:?} to hold {wanted:?}, got {lines:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What a row's submit states about the ORDER of its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Orders {
    /// The documented form: "you can specify a SEQUENTIAL type dependency WITHOUT specifying a job
    /// ID for array jobs", so the type alone orders this submission's own children.
    ByTypeAlone,
    /// The same type carrying a job id as well — another job the whole array waits for — which
    /// orders the children just the same, because the TYPE is what says so.
    ByTypeWithAJobId,
    /// No `dependsOn` at all: nothing orders the children, so they are free to run beside each
    /// other on the capacity behind the queue.
    NotAtAll,
}

/// One row of the table: the array's size, the seconds each child's program states between the two
/// lines it writes (none for a program that states no wait at all), and how the submit orders them.
struct Row {
    case: &'static str,
    size: i64,
    waits_for: Option<u32>,
    orders: Orders,
}

/// The rows differ along the array's size, what each child's program states about its own time and
/// how the submit states the ordering — see the module header.
const ROWS: &[Row] = &[
    Row {
        case: "a size-three array whose children each state a wait",
        size: 3,
        waits_for: Some(15),
        orders: Orders::ByTypeAlone,
    },
    Row {
        case: "a size-two array whose children state no wait",
        size: 2,
        waits_for: None,
        orders: Orders::ByTypeAlone,
    },
    Row {
        case: "a size-two array whose SEQUENTIAL entry also names a job",
        size: 2,
        waits_for: Some(15),
        orders: Orders::ByTypeWithAJobId,
    },
    Row {
        case: "a size-three array ordered by no dependency at all",
        size: 3,
        waits_for: Some(15),
        orders: Orders::NotAtAll,
    },
];

/// The line a child writes BEFORE its program waits, and the one it writes after.
fn first_line(index: i64) -> String {
    format!("BEGIN={index}")
}

/// See [`first_line`].
fn last_line(index: i64) -> String {
    format!("END={index}")
}

/// The ONE program every child of a row runs: it labels the index its container reads on each of
/// the two lines it writes, waiting between them when the row states a wait.
fn program(row: &Row) -> String {
    let waiting = match row.waits_for {
        Some(seconds) => format!("sleep {seconds}; "),
        None => String::new(),
    };
    format!(
        "echo BEGIN=$AWS_BATCH_JOB_ARRAY_INDEX; {waiting}echo END=$AWS_BATCH_JOB_ARRAY_INDEX"
    )
}

/// Register one row's job definition and answer its name: a FARGATE container job delivering its
/// container's output through the `awslogs` driver into [`LOG_GROUP`].
async fn register(router: &MultiServiceRouter, row: &Row, index: usize) -> String {
    let name = format!("sequential-order-jd-{index}");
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
                "command": ["sh", "-c", program(row)],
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

/// The instant `name` carries on `detail`, and `None` for a member it does not report.
fn instant(detail: &Value, name: &str) -> Option<i64> {
    detail[name].as_i64().filter(|at| *at > 0)
}

/// RULE: a `SEQUENTIAL` array dependency releases an array's children one at a time in ascending
/// index order — each one placed only after the index before it has stopped — while every child
/// still runs its own container with its own index and writes its own lines to its own stream,
/// and the parent counts every one of them; an array ordered by no dependency at all runs its
/// children beside each other on the same capacity.
#[tokio::test]
async fn a_sequential_array_runs_its_children_one_at_a_time_in_index_order() {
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

    // Every array is submitted BEFORE any of them is waited on, so their children run beside one
    // another and the ordering each row asserts is its own array's.
    let mut submitted: Vec<(&Row, String)> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let definition = register(&router, row, index).await;
        let mut request = json!({
            "jobName": format!("sequential-order-{index}"),
            "jobQueue": QUEUE,
            "jobDefinition": &definition,
            "arrayProperties": {"size": row.size},
        });
        match row.orders {
            // The documented form: one `SEQUENTIAL` entry carrying no job id, which orders this
            // submission's own children.
            Orders::ByTypeAlone => request["dependsOn"] = json!([{"type": SEQUENTIAL}]),
            Orders::ByTypeWithAJobId => {
                // A plain job of the same queue for the entry to name beside its type: the whole
                // array waits for it, and the type still orders the children.
                let named = batch(
                    &router,
                    row.case,
                    "/v1/submitjob",
                    &json!({
                        "jobName": format!("sequential-order-named-{index}"),
                        "jobQueue": QUEUE,
                        "jobDefinition": &definition,
                    }),
                )
                .await;
                let named_id = named["jobId"].as_str().unwrap_or_else(|| {
                    panic!("case {:?}: expected the named job's id, got {named}", row.case)
                });
                request["dependsOn"] = json!([{"type": SEQUENTIAL, "jobId": named_id}]);
            }
            Orders::NotAtAll => {}
        }
        let answer = batch(&router, row.case, "/v1/submitjob", &request).await;
        let parent_id = answer["jobId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: expected the array parent's job id, got {answer}",
                    row.case
                )
            })
            .to_string();
        submitted.push((row, parent_id));
    }

    for (row, parent_id) in &submitted {
        let case = row.case;
        let mut streams: Vec<String> = Vec::new();
        // What the child before this one came to: its index, its stop instant and the instant
        // its last line was delivered, which is what the next child's own must not precede.
        struct Previous {
            index: i64,
            stopped_at: i64,
            last_event: i64,
        }
        let mut previous: Option<Previous> = None;
        // The windows the children ran in, which is what says whether anything serialised them.
        let mut windows: Vec<(i64, i64)> = Vec::with_capacity(usize::try_from(row.size).unwrap_or(0));
        for index in 0..row.size {
            let child_case = format!("{case}: child {index}");
            let child_id = format!("{parent_id}:{index}");
            let detail = until_terminal(&router, &child_case, &child_id).await;
            assert_eq!(
                detail["status"].as_str(),
                Some(SUCCEEDED),
                "case {child_case}: a child whose container exits 0 ends {SUCCEEDED}, got {detail}"
            );
            assert_eq!(
                detail["arrayProperties"]["index"].as_i64(),
                Some(index),
                "case {child_case}: expected the child to report its own index, got {detail}"
            );
            assert_eq!(
                detail["container"]["exitCode"].as_i64(),
                Some(0),
                "case {child_case}: expected the exit status its program ended with, got {detail}"
            );
            let stream = detail["attempts"][0]["container"]["logStreamName"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {child_case}: expected the attempt to name a log stream, {detail}")
                })
                .to_string();
            assert_eq!(
                detail["container"]["logStreamName"].as_str(),
                Some(stream.as_str()),
                "case {child_case}: the attempt and the container name one stream, got {detail}"
            );
            // The child RAN: the two lines its own container wrote, labelled with its own index,
            // are in its own stream.
            let wanted = vec![first_line(index), last_line(index)];
            let events = until_stream_holds(&router, &child_case, &stream, &wanted).await;
            let (Some(started_at), Some(stopped_at)) = (
                instant(&detail, "startedAt"),
                instant(&detail, "stoppedAt"),
            ) else {
                panic!(
                    "case {child_case}: a child that ran reports both startedAt and stoppedAt, \
                     got {detail}"
                );
            };
            assert!(
                started_at <= stopped_at,
                "case {child_case}: expected startedAt {started_at} at or before stoppedAt \
                 {stopped_at}"
            );
            let first_event = events
                .first()
                .map(|event| event.at)
                .unwrap_or_else(|| panic!("case {child_case}: the stream holds the lines above"));
            let last_event = events
                .last()
                .map(|event| event.at)
                .unwrap_or_else(|| panic!("case {child_case}: the stream holds the lines above"));

            // SERIALISED: this child's own work follows the whole of the child before it — it was
            // not placed until that one stopped, and nothing of it reached the log group earlier.
            // An array ordered by nothing owes that to nobody, which the overlap below asserts
            // instead.
            if let (Orders::ByTypeAlone | Orders::ByTypeWithAJobId, Some(before)) =
                (row.orders, &previous)
            {
                assert!(
                    started_at >= before.stopped_at,
                    "case {child_case}: expected this child to start ({started_at}) no earlier \
                     than child {} stopped ({}), got {detail}",
                    before.index,
                    before.stopped_at
                );
                assert!(
                    first_event >= before.last_event,
                    "case {child_case}: expected this child's first event ({first_event}) no \
                     earlier than child {}'s last ({})",
                    before.index,
                    before.last_event
                );
            }
            windows.push((started_at, stopped_at));
            previous = Some(Previous {
                index,
                stopped_at,
                last_event,
            });
            streams.push(stream);
        }
        let mut unique = streams.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            unique.len(),
            streams.len(),
            "case {case:?}: each child writes to a stream of its own, got {streams:?}"
        );
        // The other end of the rule: what the dependency does is what the capacity does not. An
        // array ordered by NOTHING ran its children beside each other on the same environment, so
        // the serialisation the rows above assert is the dependency's and never the queue's.
        if row.orders == Orders::NotAtAll {
            let deepest = deepest_overlap(&windows);
            assert!(
                deepest >= 2,
                "case {case:?}: an array ordered by no dependency runs its children beside each \
                 other, the windows {windows:?} overlap only {deepest} deep"
            );
        }

        // The parent is what its children add up to: every one of them succeeded, so it does.
        let parent_case = format!("{case}: the parent");
        let parent = until_terminal(&router, &parent_case, parent_id).await;
        assert_eq!(
            parent["status"].as_str(),
            Some(SUCCEEDED),
            "case {parent_case}: an array every child of which succeeded ends {SUCCEEDED}, got \
             {parent}"
        );
        assert_eq!(
            parent["arrayProperties"]["size"].as_i64(),
            Some(row.size),
            "case {parent_case}: expected the parent to report the array's size, got {parent}"
        );
        assert_eq!(
            parent["arrayProperties"]["statusSummary"][SUCCEEDED].as_i64(),
            Some(row.size),
            "case {parent_case}: expected every child counted as {SUCCEEDED}, got {parent}"
        );
    }
}
