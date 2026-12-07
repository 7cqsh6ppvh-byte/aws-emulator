// SPDX-License-Identifier: CC0-1.0

//! What a `SEQUENTIAL` array dependency ORDERS, and what each child of the array then reports —
//! driven end to end against the services that own the facts.
//!
//! The RULE under test: **a `dependsOn` entry whose type is `SEQUENTIAL` orders the children of
//! the array it is submitted with — child `i` is held until the child at `i - 1` is terminal,
//! whatever capacity is free — and each child is an INDEPENDENT run of the one program the job
//! definition declares, performed with the reserved array-index variable set to its own index: so
//! each child reports its own `arrayProperties.index`, the exit status that program ended with and
//! hence its own terminal `JobStatus`, writes exactly the lines its own container printed into a
//! log stream of its own, and the parent's `arrayProperties.statusSummary` counts those real
//! outcomes while its terminal status is what they add up to.**
//!
//! `SubmitJob$dependsOn`: "You can specify a `SEQUENTIAL` type dependency without specifying a job
//! ID for array jobs so that each child array job completes sequentially, starting at index 0" —
//! so the ordering is the DEPENDENCY's and not the capacity's, which is why the compute
//! environment below offers far more vCPUs than the children ask for together.
//! `ArrayPropertiesDetail$index` is "the job index within the array that's associated with this job
//! … returned for array job children", `$statusSummary` is "a summary of the number of array job
//! children in each available job status … returned for parent array jobs", and
//! `ContainerDetail$logStreamName` is "the name of the Amazon CloudWatch Logs log stream that's
//! associated with the container". `ListJobs$arrayJobId`: "specifying an array job ID with this
//! parameter lists all child jobs from within the specified array".
//!
//! The rows differ along what the rule generalises over: the array's SIZE, the shape of the program
//! each child runs (one that states a wait of its own and writes two lines, one that writes a
//! single line and ends at once), and — the CONTRAST row — whether the submit names the dependency
//! at all, which is what shows the serialisation comes from the dependency rather than from the
//! capacity or from the array itself: the same size and the same program with no `dependsOn` leaves
//! the children's runs overlapping.
//!
//! Sources: `smithy_query(query="doc",shape="SubmitJob",member="dependsOn")`,
//! `smithy_query(query="shape",shape="ArrayProperties,ArrayPropertiesDetail,JobDependency")`,
//! `smithy_query(query="shape",shape="ContainerDetail")` for `exitCode`/`logStreamName`,
//! `smithy_query(query="shape",shape="JobStatus")` for the statuses, and
//! `smithy_query(query="doc",shape="ListJobs",member="arrayJobId")`.
//!
//! What is NOT asserted here, because other suites assert it: which per-index dependency each array
//! form INHERITS at submit (`list_jobs_by_array_parent.rs`, `dependency_hold_at_submit.rs`), and
//! what a child's index does to the program it runs on capacity no task is placed on
//! (`array_child_index_drives_its_own_run.rs`). What this suite adds is the ordering between
//! consecutive children of a `SEQUENTIAL` array all the way through the Amazon ECS tasks they run
//! as, and the per-child log delivery that ordering is observable in.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::fargate_job_execution_role_and_task_tags::{
    batch, ec2, element, execution_role, router, rpc, DEFAULT_ROUTE, FAILED, IMAGE,
    PUBLISHED_EXECUTION_POLICY, REGION, SUCCEEDED, VALID,
};

/// Every name this suite creates begins with this, so nothing of it collides with another suite's
/// resources in the one test binary.
const PREFIX: &str = "seqarray";

/// The reserved variable a child's container reads its own index from. Source: the AWS Batch User
/// Guide's reserved variables, under `ContainerProperties$environment`'s "This naming convention is
/// reserved for variables that Batch sets".
///
/// `pub(crate)` here, like the fixture below and the handful of helpers around it, because
/// `settled_array_output_converges.rs` asserts a further rule about the SAME estate — a Fargate
/// queue, an execution role and the network its tasks are placed in — and one definition of that
/// estate is what keeps the two suites from drifting into two readings of it.
pub(crate) const INDEX_VARIABLE: &str = "AWS_BATCH_JOB_ARRAY_INDEX";

/// `ArrayJobDependency$SEQUENTIAL`, spelled out rather than imported so a wrong constant in the
/// implementation cannot make this suite pass. Source:
/// `smithy_query(query="shape",shape="ArrayJobDependency")`.
pub(crate) const SEQUENTIAL: &str = "SEQUENTIAL";

/// The `JobStatus` values no child of a settled array is in any more. Source:
/// `smithy_query(query="shape",shape="JobStatus")`.
const LIVE_STATUSES: &[&str] = &["SUBMITTED", "PENDING", "RUNNABLE", "STARTING", "RUNNING"];

/// How long the whole array of a row is given to settle, polled for the CONDITION rather than
/// waited out.
///
/// A `SEQUENTIAL` array settles one child's lifecycle after another — each of them a job plane
/// transition, an Amazon ECS task and that task's own container run — so this is many times the
/// spans those really take, and a loaded host delays a row instead of breaking it.
pub(crate) const SETTLES_WITHIN: Duration = Duration::from_secs(240);

/// How long the setup is given to bring the compute environment and the queue to `VALID`.
const SETUP_WITHIN: Duration = Duration::from_secs(120);

/// How long one look waits before the next.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The vCPUs the compute environment offers, which is DELIBERATELY far more than the children of
/// any row ask for together ([`CHILD_VCPUS`]): what orders a `SEQUENTIAL` array is the dependency,
/// so the capacity must not be what serialises it.
const MAX_VCPUS: i64 = 4;

/// The vCPUs one child asks for (`ResourceRequirement$type` `VCPU`).
const CHILD_VCPUS: &str = "0.25";

/// What one row submits, and what each of its children must then report.
struct Row {
    case: &'static str,
    /// `ArrayProperties$size` — how many children the submit spawns.
    size: i32,
    /// Whether the submit names the `SEQUENTIAL` dependency at all. The contrast row does not, so
    /// its children are ordered by nothing.
    ordered: bool,
    /// The program every child runs, as the `sh -c` text of its container's command.
    program: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "three children ordered by a SEQUENTIAL entry, each stating a wait of its own",
        size: 3,
        ordered: true,
        program: "echo BEGIN=$AWS_BATCH_JOB_ARRAY_INDEX; sleep 15; \
                  echo END=$AWS_BATCH_JOB_ARRAY_INDEX",
    },
    Row {
        case: "two children ordered by a SEQUENTIAL entry, each ending at once",
        size: 2,
        ordered: true,
        program: "echo ONLY=$AWS_BATCH_JOB_ARRAY_INDEX",
    },
    Row {
        // The CONTRAST: the same size and the same program with NO dependency, so nothing orders
        // the children and the capacity holds them all at once.
        case: "three children of an array that names no dependency at all",
        size: 3,
        ordered: false,
        program: "echo BEGIN=$AWS_BATCH_JOB_ARRAY_INDEX; sleep 15; \
                  echo END=$AWS_BATCH_JOB_ARRAY_INDEX",
    },
];

/// The lines child `index` of `row` prints, in order: what its container really wrote, with the
/// index variable expanded to its own index.
fn expected_lines(row: &Row, index: i32) -> Vec<String> {
    if row.program.contains("BEGIN=") {
        vec![format!("BEGIN={index}"), format!("END={index}")]
    } else {
        vec![format!("ONLY={index}")]
    }
}

/// The log group this row's children deliver to: one per row, so "the group holds exactly these
/// streams" is a statement about this row's own children.
fn log_group(row_index: usize) -> String {
    format!("/emulator/batch/{PREFIX}-{row_index}")
}

/// `containerProperties` running `program` as `role`, delivering its output to `group` through the
/// `awslogs` driver.
pub(crate) fn container(program: &str, role: &str, group: &str) -> Value {
    json!({
        "image": IMAGE,
        "command": ["sh", "-c", program],
        // "For jobs that run on Fargate resources, you must provide an execution role"
        // (`ContainerProperties$executionRoleArn`).
        "executionRoleArn": role,
        // The public address an internet gateway carries traffic for, which is what lets the
        // task's interface reach the registry the image names.
        "networkConfiguration": {"assignPublicIp": "ENABLED"},
        "resourceRequirements": [
            {"type": "VCPU", "value": CHILD_VCPUS},
            {"type": "MEMORY", "value": "512"},
        ],
        "logConfiguration": {
            "logDriver": "awslogs",
            "options": {"awslogs-group": group},
        },
    })
}

/// Stand the network, the execution role, the compute environment and the queue up, and answer the
/// router, the queue name and the role ARN.
///
/// The network is built through Amazon EC2's own API — with a way off the VPC, because the fetch of
/// the image the containers run has to reach the registry that serves it — so every id the
/// placement names is one that service minted and holds.
pub(crate) async fn fixture() -> (MultiServiceRouter, String, String) {
    let router = router();
    let vpc = element(
        &ec2(&router, "CreateVpc", &[("CidrBlock", "10.93.0.0/16")]).await,
        "vpcId",
    );
    let subnet = element(
        &ec2(
            &router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", "10.93.1.0/24"),
                ("AvailabilityZone", &format!("{REGION}a")),
            ],
        )
        .await,
        "subnetId",
    );
    let security_group = element(
        &ec2(
            &router,
            "CreateSecurityGroup",
            &[
                ("GroupName", &format!("{PREFIX}-group")),
                ("GroupDescription", "the-group-this-suites-tasks-run-under"),
                ("VpcId", vpc.as_str()),
            ],
        )
        .await,
        "groupId",
    );
    let gateway = element(
        &ec2(&router, "CreateInternetGateway", &[]).await,
        "internetGatewayId",
    );
    ec2(
        &router,
        "AttachInternetGateway",
        &[
            ("InternetGatewayId", gateway.as_str()),
            ("VpcId", vpc.as_str()),
        ],
    )
    .await;
    let table = element(
        &ec2(&router, "CreateRouteTable", &[("VpcId", vpc.as_str())]).await,
        "routeTableId",
    );
    ec2(
        &router,
        "AssociateRouteTable",
        &[
            ("RouteTableId", table.as_str()),
            ("SubnetId", subnet.as_str()),
        ],
    )
    .await;
    ec2(
        &router,
        "CreateRoute",
        &[
            ("RouteTableId", table.as_str()),
            ("DestinationCidrBlock", DEFAULT_ROUTE),
            ("GatewayId", gateway.as_str()),
        ],
    )
    .await;
    let role = execution_role(
        &router,
        &format!("{PREFIX}Exec"),
        &[PUBLISHED_EXECUTION_POLICY],
    )
    .await;

    let environment = format!("{PREFIX}-ce");
    let queue = format!("{PREFIX}-queue");
    batch(
        &router,
        "/v1/createcomputeenvironment",
        json!({
            "computeEnvironmentName": &environment,
            "type": "MANAGED",
            "computeResources": {
                "type": "FARGATE",
                "maxvCpus": MAX_VCPUS,
                "subnets": [&subnet],
                "securityGroupIds": [&security_group],
            },
        }),
    )
    .await;
    batch(
        &router,
        "/v1/createjobqueue",
        json!({
            "jobQueueName": &queue,
            "priority": 1,
            "computeEnvironmentOrder": [{"order": 1, "computeEnvironment": &environment}],
        }),
    )
    .await;
    // Both the compute environment and the queue have to be able to hold a job before one is
    // submitted to them.
    let deadline = Instant::now() + SETUP_WITHIN;
    loop {
        let environments = batch(
            &router,
            "/v1/describecomputeenvironments",
            json!({"computeEnvironments": [&environment]}),
        )
        .await;
        let queues = batch(
            &router,
            "/v1/describejobqueues",
            json!({"jobQueues": [&queue]}),
        )
        .await;
        let settled = environments["computeEnvironments"][0]["status"].as_str() == Some(VALID)
            && queues["jobQueues"][0]["status"].as_str() == Some(VALID);
        if settled {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the compute environment and the queue never both reached {VALID}, last \
             {environments} {queues}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    (router, queue, role)
}

/// The `JobDetail` `DescribeJobs` reports for `job_id`.
async fn described(router: &MultiServiceRouter, job_id: &str) -> Value {
    let body = batch(router, "/v1/describejobs", json!({"jobs": [job_id]})).await;
    body["jobs"][0].clone()
}

/// Look again until `job_id` reports a terminal `JobStatus`, and answer its detail.
pub(crate) async fn until_terminal(
    router: &MultiServiceRouter,
    case: &str,
    job_id: &str,
) -> Value {
    let deadline = Instant::now() + SETTLES_WITHIN;
    loop {
        let detail = described(router, job_id).await;
        let status = detail["status"].as_str().unwrap_or_default();
        if status == SUCCEEDED || status == FAILED {
            return detail;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the array to settle inside {SETTLES_WITHIN:?}, last {detail}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One CloudWatch Logs call that must succeed.
pub(crate) async fn logs(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    rpc(router, "logs", "Logs_20140328", operation, body).await
}

/// The events CloudWatch Logs holds in `stream` of `group`, oldest first, as (timestamp, message).
async fn delivered(router: &MultiServiceRouter, group: &str, stream: &str) -> Vec<(i64, String)> {
    let body = logs(
        router,
        "GetLogEvents",
        json!({
            "logGroupName": group,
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
            Some((
                event["timestamp"].as_i64()?,
                event["message"].as_str()?.to_string(),
            ))
        })
        .collect()
}

/// Look again until `stream` holds `wanted` events, and answer them.
///
/// A container's output is delivered where CloudWatch Logs holds it, which the job's own end does
/// not wait for, so the delivery is polled for like every other condition here.
async fn until_delivered(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    stream: &str,
    wanted: usize,
) -> Vec<(i64, String)> {
    let deadline = Instant::now() + SETTLES_WITHIN;
    loop {
        let held = delivered(router, group, stream).await;
        if held.len() >= wanted {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted} event(s) in {stream:?}, got {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The streams `group` holds, by name.
async fn streams_of(router: &MultiServiceRouter, group: &str) -> Vec<String> {
    let body = logs(router, "DescribeLogStreams", json!({"logGroupName": group})).await;
    let mut names: Vec<String> = body["logStreams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_string))
        .collect();
    names.sort_unstable();
    names
}

/// The ids `ListJobs` enumerates for the array `parent_id` in `status`, sorted.
async fn listed_children(router: &MultiServiceRouter, parent_id: &str, status: &str) -> Vec<String> {
    let body = batch(
        router,
        "/v1/listjobs",
        json!({"arrayJobId": parent_id, "jobStatus": status}),
    )
    .await;
    let mut ids: Vec<String> = body["jobSummaryList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|summary| summary["jobId"].as_str().map(str::to_string))
        .collect();
    ids.sort_unstable();
    ids
}

/// What one child of a settled array was observed to be: the instants of its own run and the events
/// its own stream holds.
struct Observed {
    started_at: i64,
    stopped_at: i64,
    events: Vec<(i64, String)>,
}

/// RULE: a `SEQUENTIAL` entry orders an array's children one at a time by index on capacity that
/// would have held them together, and every child is an independent run reporting its own index,
/// exit status, terminal status and log stream — with the parent's summary counting them.
#[tokio::test]
async fn a_sequential_array_runs_its_children_one_at_a_time_in_index_order() {
    let (router, queue, role) = fixture().await;

    // Every row is submitted BEFORE any is waited on, so the spans the clocks owe the rows run
    // together rather than one row after another.
    let mut submitted: Vec<String> = Vec::with_capacity(ROWS.len());
    for (row_index, row) in ROWS.iter().enumerate() {
        let group = log_group(row_index);
        logs(&router, "CreateLogGroup", json!({"logGroupName": &group})).await;
        let definition = format!("{PREFIX}-jd-{row_index}");
        batch(
            &router,
            "/v1/registerjobdefinition",
            json!({
                "jobDefinitionName": &definition,
                "type": "container",
                "platformCapabilities": ["FARGATE"],
                "containerProperties": container(row.program, &role, &group),
            }),
        )
        .await;
        let mut request = json!({
            "jobName": format!("{PREFIX}-job-{row_index}"),
            "jobQueue": &queue,
            "jobDefinition": &definition,
            "arrayProperties": {"size": row.size},
        });
        if row.ordered {
            // The documented sequential-array form: a type with no job id, so the dependency is
            // between the children of this very submission.
            request["dependsOn"] = json!([{"type": SEQUENTIAL}]);
        }
        let answered = batch(&router, "/v1/submitjob", request).await;
        submitted.push(
            answered["jobId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {}: expected the array's jobId in {answered}", row.case))
                .to_string(),
        );
    }

    for ((row_index, row), parent_id) in ROWS.iter().enumerate().zip(submitted.iter()) {
        let case = row.case;
        let group = log_group(row_index);

        // The PARENT settles on what its children add up to, with the summary counting them.
        let parent = until_terminal(&router, case, parent_id).await;
        assert_eq!(
            parent["status"].as_str(),
            Some(SUCCEEDED),
            "case {case:?}: every child's program exits zero, so the parent settles {SUCCEEDED}, \
             got {parent}"
        );
        assert_eq!(
            parent["arrayProperties"]["size"].as_i64(),
            Some(i64::from(row.size)),
            "case {case:?}: expected the parent to report the array's size, got {parent}"
        );
        let summary = &parent["arrayProperties"]["statusSummary"];
        assert_eq!(
            summary[SUCCEEDED].as_i64(),
            Some(i64::from(row.size)),
            "case {case:?}: expected all {} children counted as {SUCCEEDED}, got {parent}",
            row.size
        );
        for live in LIVE_STATUSES {
            assert_eq!(
                summary[*live].as_i64(),
                Some(0),
                "case {case:?}: every child is terminal, so {live} counts none, got {parent}"
            );
        }
        assert_eq!(
            summary[FAILED].as_i64(),
            Some(0),
            "case {case:?}: no child failed, so {FAILED} counts none, got {parent}"
        );

        // `ListJobs` over the array enumerates exactly its children, under the `<parent>:<index>`
        // ids every job-addressing call takes.
        let wanted_ids: Vec<String> = (0..row.size)
            .map(|index| format!("{parent_id}:{index}"))
            .collect();
        let mut sorted_ids = wanted_ids.clone();
        sorted_ids.sort_unstable();
        assert_eq!(
            listed_children(&router, parent_id, SUCCEEDED).await,
            sorted_ids,
            "case {case:?}: expected {SUCCEEDED} to enumerate exactly the array's children"
        );
        for live in LIVE_STATUSES {
            assert!(
                listed_children(&router, parent_id, live).await.is_empty(),
                "case {case:?}: every child is terminal, so {live} enumerates none"
            );
        }

        // Each CHILD is an independent run of the one program, with its own index.
        let mut observed: Vec<Observed> = Vec::with_capacity(row.size as usize);
        let mut streams: Vec<String> = Vec::with_capacity(row.size as usize);
        for index in 0..row.size {
            let child_case = format!("{case}: child {index}");
            let child_id = &wanted_ids[index as usize];
            let detail = until_terminal(&router, &child_case, child_id).await;
            assert_eq!(
                detail["status"].as_str(),
                Some(SUCCEEDED),
                "case {child_case}: expected the child to settle {SUCCEEDED}, got {detail}"
            );
            assert_eq!(
                detail["arrayProperties"]["index"].as_i64(),
                Some(i64::from(index)),
                "case {child_case}: expected the child to report its own index, got {detail}"
            );
            assert_eq!(
                detail["container"]["exitCode"].as_i64(),
                Some(0),
                "case {child_case}: expected the status its program exited with, got {detail}"
            );
            // WHAT holds the child back is the dependency the array form gave it: the index before
            // it for an ordered array, and nothing at all for the contrast row.
            let wanted_dependencies = if row.ordered && index > 0 {
                json!([{"jobId": format!("{parent_id}:{}", index - 1), "type": SEQUENTIAL}])
            } else {
                json!([])
            };
            assert_eq!(
                detail["dependsOn"], wanted_dependencies,
                "case {child_case}: expected {wanted_dependencies} as the child's own \
                 dependencies, got {detail}"
            );
            let stream = detail["container"]["logStreamName"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {child_case}: expected the container to name its log stream, got {detail}")
                })
                .to_string();
            assert_eq!(
                detail["attempts"][0]["container"]["logStreamName"].as_str(),
                Some(stream.as_str()),
                "case {child_case}: the attempt and the container report one stream, got {detail}"
            );

            // The lines that stream holds are the ones this child's own container printed, with
            // the index variable expanded to ITS index.
            let wanted = expected_lines(row, index);
            let events = until_delivered(&router, &child_case, &group, &stream, wanted.len()).await;
            let messages: Vec<String> = events.iter().map(|(_, line)| line.clone()).collect();
            assert_eq!(
                messages, wanted,
                "case {child_case}: expected exactly the lines its container printed with \
                 {INDEX_VARIABLE} expanded to {index}, got {messages:?}"
            );

            let started_at = detail["startedAt"].as_i64().unwrap_or_else(|| {
                panic!("case {child_case}: a child whose container ran reports startedAt, got {detail}")
            });
            let stopped_at = detail["stoppedAt"].as_i64().unwrap_or_else(|| {
                panic!("case {child_case}: a child whose container ran reports stoppedAt, got {detail}")
            });
            observed.push(Observed {
                started_at,
                stopped_at,
                events,
            });
            streams.push(stream);
        }

        // Each child writes to a stream of its OWN, and the group holds exactly those streams.
        let mut unique = streams.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            unique.len(),
            streams.len(),
            "case {case:?}: each child writes to a stream of its own, got {streams:?}"
        );
        assert_eq!(
            streams_of(&router, &group).await,
            unique,
            "case {case:?}: expected {group} to hold exactly the children's own streams"
        );

        // THE ORDERING: an ordered array runs child i only once child i-1 has stopped, and the
        // events of their streams say the same; the contrast row, submitted with no dependency, is
        // ordered by nothing — its children's runs overlap on the capacity that held them.
        let serialised = (1..observed.len()).all(|index| {
            observed[index].started_at >= observed[index - 1].stopped_at
                && observed[index].events.first().map(|(at, _)| *at)
                    >= observed[index - 1].events.last().map(|(at, _)| *at)
        });
        let windows: Vec<(i64, i64)> = observed
            .iter()
            .map(|child| (child.started_at, child.stopped_at))
            .collect();
        if row.ordered {
            assert!(
                serialised,
                "case {case:?}: a SEQUENTIAL array runs each child only after the index before it \
                 stopped, and {MAX_VCPUS} vCPUs against {} children of {CHILD_VCPUS} would have \
                 allowed them to overlap, got the run windows {windows:?}",
                row.size
            );
        } else {
            assert!(
                !serialised,
                "case {case:?}: an array that names no dependency is ordered by nothing, so its \
                 children do not run one strictly after another, got the run windows {windows:?}"
            );
        }
    }
}
