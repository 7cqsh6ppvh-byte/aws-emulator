// SPDX-License-Identifier: CC0-1.0

//! A container's program ALLOCATING a block of bytes in its own filesystem, driven end to end
//! over HTTP.
//!
//! The rule under test, over a table of programs rather than one:
//!
//! > A container's program allocates a block of bytes in its own filesystem with the utility
//! > that COPIES them (`dd`) or one of the two that SET a file's size (`truncate`,
//! > `fallocate`): the bytes land in the container's filesystem at the path the invocation
//! > names, the utility reports what it moved and answers success — so every command the
//! > program chains AFTER the allocation (`allocate && report`) is a command that runs, and
//! > what those commands write is delivered to the container's `awslogs` stream.
//!
//! That chaining is the whole observable point: a program whose allocation is performed by
//! nothing answers the status of a utility the container has no program for, every command
//! after the `&&` is skipped, and the container's log stream — which the driver creates
//! whatever the program then does — stays EMPTY while every control-plane call succeeds.
//!
//! The rows span what the rule generalises over: WHICH utility allocates (the copy from the
//! zero device, the copy from the random source, the two that size a file), the SIZE and the
//! multiple it is stated in (bytes, kibibytes, mebibytes, decimal kilobytes), WHERE the file
//! lands (the shared-memory filesystem a ballast is written to, the container's own working
//! tree) and whether the copy reports what it moved. The last row is the invariant's other
//! side: an allocation past what the filesystem can hold is REFUSED with the utility's own
//! diagnostic, and then the chained commands really do not run.
//!
//! CloudWatch Logs is mounted BESIDE Amazon ECS on the SAME engine, so what the driver
//! delivered is read back with that service's own `GetLogEvents`: nothing here reads the
//! producer's own buffer.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    cluster_with_capacity, list, logs, ok, seed_awsvpc_subnets, string, SIGNED_REGION,
};

/// The log group every container below delivers to, created through CloudWatch Logs' own API
/// before any task is launched — the way a client sets one up.
const LOG_GROUP: &str = "/emulator/ecs/ballast";

/// The `awslogs-stream-prefix` the task definitions below configure, and so the first segment
/// of every stream name they deliver to.
const STREAM_PREFIX: &str = "ecs";

/// The one container of every task definition below.
const CONTAINER: &str = "app";

/// The image the containers start from.
const IMAGE: &str = "public.ecr.aws/amazonlinux/amazonlinux:2023";

/// How often a poll re-reads the emulator.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How long a poll keeps trying before it gives up. Generous: a container's program takes as
/// long as it takes, and the budget has to hold on a loaded machine as well as an idle one.
const POLL_BUDGET: Duration = Duration::from_secs(180);

/// A router carrying Amazon ECS and CloudWatch Logs over ONE shared engine — the two services
/// a container's output travels through, mounted the way the production router mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    seed_awsvpc_subnets(&engine);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// The messages CloudWatch Logs holds in `stream`, oldest first — the events the container's
/// own output became. An unknown stream reads as no messages.
async fn delivered(router: &MultiServiceRouter, stream: &str) -> Vec<String> {
    let (status, body) = logs(
        router,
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

/// The stream the `awslogs` driver delivers one container of one task to:
/// `<prefix>/<container name>/<task id>`, the naming the driver's own
/// `awslogs-stream-prefix` documentation states. Spelled out here rather than imported, so a
/// wrong naming in the implementation cannot make this test pass.
fn stream_of(task_arn: &str) -> String {
    let task_id = task_arn.rsplit('/').next().unwrap_or_default();
    format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}")
}

/// Register one revision of `family` whose single container runs `program` through a shell and
/// delivers its output through the `awslogs` driver, and answer its ARN.
async fn register(
    router: &MultiServiceRouter,
    family: &str,
    program: &str,
    case: &str,
) -> String {
    let container = json!({
        "name": CONTAINER,
        "image": IMAGE,
        "memory": 512,
        "command": ["sh", "-c", program],
        "logConfiguration": {
            "logDriver": "awslogs",
            "options": {
                "awslogs-group": LOG_GROUP,
                "awslogs-region": SIGNED_REGION,
                "awslogs-stream-prefix": STREAM_PREFIX,
            },
        },
    });
    let body = ok(
        router,
        "RegisterTaskDefinition",
        json!({ "family": family, "containerDefinitions": [container] }),
        case,
    )
    .await;
    string(&body["taskDefinition"], "taskDefinitionArn", case)
}

/// Launch one standalone task of `task_definition` in `cluster` and answer its ARN.
async fn run_task(
    router: &MultiServiceRouter,
    cluster: &str,
    task_definition: &str,
    case: &str,
) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({
            "cluster": cluster,
            "taskDefinition": task_definition,
            "launchType": "EC2",
        }),
        case,
    )
    .await;
    let tasks = list(&body, "tasks", case);
    assert_eq!(
        tasks.len(),
        1,
        "case {case:?}: expected RunTask to place one task, got {body}"
    );
    string(&tasks[0], "taskArn", case)
}

/// Read the task again until it has STOPPED — waiting for the CONDITION rather than for a span,
/// since the run of a container's program takes as long as the program takes.
async fn stopped_task(
    router: &MultiServiceRouter,
    cluster: &str,
    task_arn: &str,
    case: &str,
) -> Value {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let body = ok(
            router,
            "DescribeTasks",
            json!({ "cluster": cluster, "tasks": [task_arn] }),
            case,
        )
        .await;
        let tasks = list(&body, "tasks", case);
        assert_eq!(
            tasks.len(),
            1,
            "case {case:?}: expected DescribeTasks to describe one task, got {body}"
        );
        let task = tasks[0].clone();
        if task["lastStatus"].as_str() == Some("STOPPED") {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the task never stopped within {POLL_BUDGET:?}, its last status was \
             {:?}",
            task["lastStatus"].as_str()
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row: a program that allocates a block of bytes and then REPORTS it, and what the
/// allocation leaves behind.
struct Row {
    /// What this row is called in every assertion.
    case: &'static str,
    /// The allocation itself, as the program writes it.
    allocation: &'static str,
    /// The path the allocated file is at.
    path: &'static str,
    /// How many bytes that file holds once the allocation has been performed — `None` for an
    /// allocation that is REFUSED, after which no command chained behind it runs.
    allocated: Option<usize>,
}

/// The rows of the table: four utilities, four ways of stating a size, two destinations, and
/// one allocation past what the container's filesystem can hold.
const ROWS: &[Row] = &[
    Row {
        case: "a copy of zeroes into the shared-memory filesystem, stated in kibibyte blocks",
        allocation: "dd if=/dev/zero of=/dev/shm/ballast bs=1K count=64",
        path: "/dev/shm/ballast",
        allocated: Some(64 * 1024),
    },
    Row {
        case: "a mebibyte-scale ballast, which is the size such a file really takes",
        allocation: "dd if=/dev/zero of=/dev/shm/ballast bs=1M count=2",
        path: "/dev/shm/ballast",
        allocated: Some(2 * 1024 * 1024),
    },
    Row {
        case: "a copy from the random source with its report suppressed",
        allocation: "dd if=/dev/urandom of=/var/tmp/ballast bs=512 count=8 status=none",
        path: "/var/tmp/ballast",
        allocated: Some(4096),
    },
    Row {
        case: "a copy at the default block size, with no block size stated at all",
        allocation: "dd if=/dev/zero of=/dev/shm/ballast count=3",
        path: "/dev/shm/ballast",
        allocated: Some(3 * 512),
    },
    Row {
        case: "a file sized in kibibytes",
        allocation: "truncate -s 128K /dev/shm/ballast",
        path: "/dev/shm/ballast",
        allocated: Some(128 * 1024),
    },
    Row {
        case: "a length allocated in mebibytes",
        allocation: "fallocate -l 1M /var/tmp/ballast",
        path: "/var/tmp/ballast",
        allocated: Some(1024 * 1024),
    },
    Row {
        case: "a length allocated in decimal kilobytes",
        allocation: "fallocate -l 9KB /var/tmp/ballast",
        path: "/var/tmp/ballast",
        allocated: Some(9000),
    },
    Row {
        // The other side of the invariant: an allocation the filesystem cannot hold is refused,
        // and what is chained behind it does not run. A gibibyte is past any ceiling an
        // in-process filesystem of this emulator states.
        case: "an allocation past what the container's filesystem can hold",
        allocation: "truncate -s 1G /dev/shm/ballast",
        path: "/dev/shm/ballast",
        allocated: None,
    },
];

/// The marker the program of row `index` writes once its allocation has been performed.
fn marker(index: usize) -> String {
    format!("BALLAST-ALLOCATED-{index}")
}

/// RULE: a container's program that allocates a block of bytes in its own filesystem performs
/// that allocation — the bytes are there, at the size the invocation asked for — and the
/// commands it chains behind the allocation run, so what they write reaches the container's
/// `awslogs` stream.
#[tokio::test]
async fn an_allocated_block_of_bytes_lands_and_the_commands_chained_behind_it_run() {
    let router = emulator();
    let cluster = "ballast";
    cluster_with_capacity(&router, cluster, "ballast").await;
    let (status, body) = logs(
        &router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected CreateLogGroup to answer 200, got {status} with {body}"
    );

    // Every row's task is launched FIRST and read afterwards, so the runs happen together in
    // the one emulator rather than one after another.
    let mut launched: Vec<(usize, &Row, String)> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        // `allocate && report the size && say so`: every command after the allocation runs only
        // where the allocation itself succeeded, which is what makes the marker the evidence.
        let program = format!(
            "{} && wc -c {} && echo {}",
            row.allocation,
            row.path,
            marker(index)
        );
        let family = format!("ballast-{index}");
        let definition = register(&router, &family, &program, row.case).await;
        launched.push((
            index,
            row,
            run_task(&router, cluster, &definition, row.case).await,
        ));
    }

    for (index, row, task_arn) in &launched {
        let case = row.case;
        let task = stopped_task(&router, cluster, task_arn, case).await;
        let containers = list(&task, "containers", case);
        let exit_code = containers
            .first()
            .and_then(|container| container["exitCode"].as_i64());
        let events = delivered(&router, &stream_of(task_arn)).await;
        let marker = marker(*index);

        match row.allocated {
            Some(bytes) => {
                assert_eq!(
                    exit_code,
                    Some(0),
                    "case {case:?}: expected the program to end successfully, got \
                     {exit_code:?} with the stream holding {events:?}"
                );
                // The commands chained behind the allocation ran: the marker is there.
                assert!(
                    events.iter().any(|message| message == &marker),
                    "case {case:?}: expected {marker:?} in the delivered events, got {events:?}"
                );
                // ... and the file really holds the bytes the invocation asked for, counted by
                // the container's own utility rather than by anything inside the emulator.
                let counted = format!("{bytes} {}", row.path);
                assert!(
                    events.iter().any(|message| message == &counted),
                    "case {case:?}: expected the allocated file to hold {bytes} bytes \
                     ({counted:?}), got {events:?}"
                );
            }
            None => {
                assert_eq!(
                    exit_code,
                    Some(1),
                    "case {case:?}: expected the refused allocation to fail the program, got \
                     {exit_code:?} with the stream holding {events:?}"
                );
                // Nothing behind the `&&` ran, and the utility said why on the stream its
                // diagnostics are delivered to.
                assert!(
                    !events.iter().any(|message| message == &marker),
                    "case {case:?}: expected nothing chained behind a refused allocation to run, \
                     got {events:?}"
                );
                assert!(
                    events
                        .iter()
                        .any(|message| message.contains("truncate:") && message.contains(row.path)),
                    "case {case:?}: expected the utility's own diagnostic for an allocation it \
                     could not perform, got {events:?}"
                );
            }
        }
    }
}
