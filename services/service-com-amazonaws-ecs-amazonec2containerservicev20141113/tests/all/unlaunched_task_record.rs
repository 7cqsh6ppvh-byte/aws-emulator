// SPDX-License-Identifier: CC0-1.0

//! The RECORD a task that never started leaves behind, and the one a task that ran leaves —
//! driven end to end over the shared wire harness in [`crate::ecs_wire`], so every value
//! asserted here crossed the wire of the operation that produced it.
//!
//! # The rule under test
//!
//! > A container runs an image, and the image is fetched before the container starts, so a
//! > task whose reference the registry that holds it resolves to no image never reaches
//! > `RUNNING`: its record is the record of a task that NEVER RAN. `Task$stopCode` is "the
//! > stop code indicating why a task was stopped" and the `TaskStopCode` member for a task
//! > that failed before its containers started is `TaskFailedToStart`; `Task$stoppedReason`
//! > ("The reason that the task was stopped") carries the container runtime's whole
//! > `CannotPullContainerError` sentence — the class, the agent's retry budget, the reference
//! > the fetch asked for and the condition the registry answered about it — and
//! > `Task$startedAt`, "the time when the task transitioned from the PENDING state to the
//! > RUNNING state", is reported for NO such task. Because such a task is already terminal, a
//! > later `StopTask` finds nothing of it live and answers that same stop record alone, with
//! > no container, no attachment and no per-container override on it.
//! >
//! > A task whose image a registry here DID serve is the other side of the same reading: it
//! > ran, so its record carries the size the capacity was provisioned at
//! > (`Task$provisionedCpu`/`$provisionedMemory`, the size Amazon ECS provisioned for a task
//! > it provisions capacity for) and its container the digest of the manifest its image was
//! > resolved to (`Container$imageDigest`, "The container image manifest digest"). Either
//! > way every instant such a record reports is a modelled `Timestamp` this API serves at no
//! > finer than millisecond resolution.
//!
//! # What the rows span
//!
//! Whatever the rule generalises over. The first test's rows differ along HOW the reference
//! that resolves to no image is spelled (the bare repository name, the gallery alias that
//! mirrors it, that registry's own host), WHICH repository it names, and WHAT the registry
//! answered about it — a published repository under a tag it holds no manifest for, and a
//! repository the catalogue publishes nothing under, which are the two conditions the one
//! error class words. The second test's rows differ along the SIZE the task is provisioned
//! at, which is the pair of strings the record reports.
//!
//! Nothing here asserts one run's instants, digests or references: the digest is asserted by
//! its form, the instants by their resolution, and each `stoppedReason` against the sentence
//! the class words for the reference THAT row asked for.
//!
//! What this suite adds to its siblings is the WHOLE record: [`crate::mirrored_namespace_repository_pull`]
//! pins WHICH references a registry answers for, [`crate::stop_task_answers_the_stop_record`]
//! what `StopTask` answers for a task that already stopped,
//! [`crate::published_image_digest`] the digest a served release reports and
//! [`crate::task_platform_and_sizing`] the provisioned size — this one pins what ONE task's
//! record carries across all of them: the runtime's whole sentence, the absent `startedAt`
//! beside the empty stop record, and the resolution of every instant either record reports.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    assert_absent, assert_millisecond_resolution, awsvpc_network_configuration, create_cluster,
    is_sha256_digest, list, ok, poll_until, service, string,
};

/// The cluster every task below runs in.
const CLUSTER: &str = "unlaunchedrecord";

/// `Task$lastStatus` members this suite names.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// `Task$stopCode` of a task Amazon ECS could not launch the containers of
/// (`smithy_query(query="shape",shape="TaskStopCode")` -> TaskFailedToStart,
/// EssentialContainerExited, UserInitiated, ServiceSchedulerInitiated, SpotInterruption,
/// TerminationNotice, InfrastructureHealth).
const TASK_FAILED_TO_START: &str = "TaskFailedToStart";

/// The same enum's member for a stop a caller asked for, which is how the task that RAN
/// stops here.
const USER_INITIATED: &str = "UserInitiated";

/// How many times the container agent retries a manifest fetch before it gives up, as the
/// `CannotPullContainerError` sentence publishes the count. The number is the agent's own
/// retry budget, so between two such failures what differs is the reference rather than the
/// count: it is fixed text of the class.
const MANIFEST_FETCH_RETRIES: u32 = 7;

/// A program that keeps its container up for as long as its task lives, so a task whose
/// image WAS fetched is told from one whose was not by where it settles rather than by how
/// quickly its program ended.
const STAYS_UP: [&str; 3] = ["sh", "-c", "while true; do sleep 1; done"];

/// A release the registry that mirrors it holds the image of, which is fetched.
const HELD_RELEASE: &str = "busybox:1.36";

/// Every instant a task record reports: `Task$connectivityAt`, `$createdAt`,
/// `$executionStoppedAt`, `$pullStartedAt`, `$pullStoppedAt`, `$startedAt`, `$stoppedAt` and
/// `$stoppingAt` — the whole set of `Timestamp` members
/// (`smithy_query(query="operation",operation="DescribeTasks")`).
const TASK_INSTANTS: [&str; 8] = [
    "connectivityAt",
    "createdAt",
    "executionStoppedAt",
    "pullStartedAt",
    "pullStoppedAt",
    "startedAt",
    "stoppedAt",
    "stoppingAt",
];

/// What the registry answered about a reference it serves no image for, which is the
/// condition the runtime's sentence reports.
#[derive(Debug, Clone, Copy)]
enum Answered {
    /// The repository is published, and the tag the fetch asked for resolves to no manifest.
    NoSuchManifest,
    /// The registry publishes no such repository, so the pull is denied its scope rather than
    /// answered with a missing manifest.
    NoSuchRepository,
}

/// The whole `stoppedReason` a task whose image could not be fetched carries: the class, the
/// agent's retry budget, the reference the fetch asked for, and the condition the registry
/// answered about it — the runtime naming a reference that resolves to nothing twice, once as
/// what was asked for and once as what came back.
fn cannot_pull_reason(image: &str, answered: Answered) -> String {
    let condition = match answered {
        Answered::NoSuchManifest => format!("{image}: not found"),
        Answered::NoSuchRepository => "pull access denied, repository does not exist or may \
                                       require authorization: server message: \
                                       insufficient_scope: authorization failed"
            .to_string(),
    };
    format!(
        "CannotPullContainerError: pull image manifest has been retried \
         {MANIFEST_FETCH_RETRIES} time(s): failed to resolve ref {image}: {condition}"
    )
}

/// One row of the never-started table: the reference a revision names, and what the registry
/// answered about it.
struct Row {
    case: &'static str,
    family: &'static str,
    image: &'static str,
    answered: Answered,
}

/// The rows, each its own revision in the one cluster.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a tag a held repository publishes no release under, by the bare name",
            family: "unlaunchedbare",
            image: "busybox:no-such-release",
            answered: Answered::NoSuchManifest,
        },
        Row {
            case: "the same tag through the gallery alias that mirrors that repository",
            family: "unlaunchedalias",
            image: "public.ecr.aws/docker/library/busybox:no-such-release",
            answered: Answered::NoSuchManifest,
        },
        Row {
            case: "the same tag under that registry's own host",
            family: "unlaunchedhosted",
            image: "docker.io/library/busybox:no-such-release",
            answered: Answered::NoSuchManifest,
        },
        Row {
            case: "another held repository, under a tag it publishes no release of",
            family: "unlaunchedsecond",
            image: "nginx:no-such-release",
            answered: Answered::NoSuchManifest,
        },
        Row {
            case: "a repository the mirrored catalogue publishes nothing under",
            family: "unlaunchednorepository",
            image: "no-such-official-image:1.0",
            answered: Answered::NoSuchRepository,
        },
    ]
}

/// Register one Fargate-compatible `awsvpc` revision of `family` running `image` at the task
/// size `cpu`/`memory`.
async fn register(
    router: &MultiServiceRouter,
    family: &str,
    image: &str,
    (cpu, memory): (&str, &str),
    case: &str,
) {
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "networkMode": "awsvpc",
            "cpu": cpu,
            "memory": memory,
            "requiresCompatibilities": ["FARGATE"],
            "containerDefinitions": [{
                "name": "app",
                "image": image,
                "memory": 128,
                "essential": true,
                "command": STAYS_UP,
            }],
        }),
        case,
    )
    .await;
}

/// Run one Fargate task of `family` and answer its ARN.
async fn run(router: &MultiServiceRouter, family: &str, case: &str) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": family,
            "launchType": "FARGATE",
            "count": 1,
            "networkConfiguration": awsvpc_network_configuration(),
        }),
        case,
    )
    .await;
    let tasks = list(&body, "tasks", case);
    let task = tasks
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected RunTask to place one task, got {body}"));
    string(task, "taskArn", case)
}

/// One task, as `DescribeTasks` reports it.
async fn describe(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
        case,
    )
    .await;
    list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task {task_arn} back, got {body}"))
}

/// That task once it reports `wanted`, read again until it does: where a task is left is the
/// CLOCK's, so every case waits for the status rather than for a span.
async fn task_at(router: &MultiServiceRouter, task_arn: &str, wanted: &str, case: &str) -> Value {
    poll_until(
        case,
        &format!("the task to reach {wanted}"),
        || describe(router, task_arn, case),
        |task| task["lastStatus"] == json!(wanted),
    )
    .await
}

/// `StopTask` on one task, naming `reason`, and the task record it answered.
async fn stop(router: &MultiServiceRouter, task_arn: &str, reason: &str, case: &str) -> Value {
    let body = ok(
        router,
        "StopTask",
        json!({ "cluster": CLUSTER, "task": task_arn, "reason": reason }),
        case,
    )
    .await;
    body["task"].clone()
}

/// Assert every instant `record` reports is served at no finer than millisecond resolution.
fn assert_instant_resolution(record: &Value, surface: &str, case: &str) {
    for member in TASK_INSTANTS {
        if record.get(member).is_none_or(Value::is_null) {
            continue;
        }
        assert_millisecond_resolution(
            case,
            &format!("{surface}.{member}"),
            &record[member],
        );
    }
}

/// RULE: a task whose image reference resolves to no image never ran, so its record is
/// `TaskFailedToStart` with the runtime's whole `CannotPullContainerError` sentence and no
/// `startedAt`, and a `StopTask` on it answers that stop record alone.
#[tokio::test]
async fn a_task_whose_image_was_never_fetched_reports_the_record_of_a_task_that_never_ran() {
    let router = service();
    create_cluster(&router, CLUSTER, "never ran").await;

    let rows = rows();
    for row in &rows {
        register(&router, row.family, row.image, ("256", "512"), row.case).await;
    }
    // Every task is placed first and read afterwards: each settles on its own clock, so the
    // whole table costs one failed launch rather than one per row.
    let mut placed = Vec::new();
    for row in &rows {
        placed.push(run(&router, row.family, row.case).await);
    }

    for (row, task_arn) in rows.iter().zip(&placed) {
        let case = row.case;
        let expected = cannot_pull_reason(row.image, row.answered);
        let stopped = task_at(&router, task_arn, STOPPED, case).await;

        assert_eq!(
            string(&stopped, "stopCode", case),
            TASK_FAILED_TO_START,
            "case {case:?}: expected stopCode {TASK_FAILED_TO_START} for the image {}, got \
             {stopped}",
            row.image
        );
        assert_eq!(
            string(&stopped, "stoppedReason", case),
            expected,
            "case {case:?}: expected the runtime's sentence for {}, got {stopped}",
            row.image
        );
        // The ONE signal that tells "my image is wrong" from "my container ran": a task that
        // never reached RUNNING has no instant it reached it at.
        assert_absent(&stopped, "startedAt", case);
        for container in list(&stopped, "containers", case) {
            assert_absent(&container, "exitCode", case);
        }
        assert_instant_resolution(&stopped, "DescribeTasks", case);

        // The stop of a task that has ALREADY stopped: the stop record it found, and nothing
        // of a task that never had a container to signal, an interface to tear down or a
        // per-container override to apply.
        let answered = stop(&router, task_arn, "asked afterwards", case).await;
        assert_eq!(
            (
                answered["lastStatus"].as_str(),
                answered["desiredStatus"].as_str(),
                answered["stopCode"].as_str(),
                answered["stoppedReason"].as_str(),
            ),
            (
                Some(STOPPED),
                Some(STOPPED),
                Some(TASK_FAILED_TO_START),
                Some(expected.as_str()),
            ),
            "case {case:?}: expected the stop record of a task that never started, got \
             {answered}"
        );
        assert_absent(&answered, "startedAt", case);
        for member in ["containers", "attachments"] {
            assert!(
                list(&answered, member, case).is_empty(),
                "case {case:?}: expected no {member} on the stop record of a task that never \
                 started, got {answered}"
            );
        }
        assert!(
            list(&answered["overrides"], "containerOverrides", case).is_empty(),
            "case {case:?}: expected no container overrides on that stop record, got {answered}"
        );
        assert_instant_resolution(&answered, "StopTask", case);
    }
}

/// One row of the provisioned-size table: the size a revision registers, which is the size
/// the task it places is provisioned at.
struct SizeRow {
    case: &'static str,
    family: &'static str,
    cpu: &'static str,
    memory: &'static str,
}

/// RULE: a task whose image a registry here SERVED ran, so its record carries the size the
/// capacity was provisioned at and the digest of the manifest its image resolved to, and
/// every instant the stopped record reports is served at millisecond resolution.
#[tokio::test]
async fn a_task_that_ran_reports_the_size_it_was_provisioned_at_and_the_digest_it_pulled() {
    let router = service();
    let setup = "provisioned record";
    create_cluster(&router, CLUSTER, setup).await;

    // The rows differ along the size the task is provisioned at, each a published Fargate
    // task size (`TaskDefinition$cpu`: 512 (.5 vCPU) takes 1024-4096 MiB, 1024 (1 vCPU) takes
    // 2048-8192 MiB).
    let rows = [
        SizeRow {
            case: "half a vCPU with a gibibyte of memory",
            family: "provisionedhalfvcpu",
            cpu: "512",
            memory: "1024",
        },
        SizeRow {
            case: "a whole vCPU with three gibibytes of memory",
            family: "provisionedwholevcpu",
            cpu: "1024",
            memory: "3072",
        },
    ];

    for row in &rows {
        register(
            &router,
            row.family,
            HELD_RELEASE,
            (row.cpu, row.memory),
            row.case,
        )
        .await;
    }
    let mut placed = Vec::new();
    for row in &rows {
        placed.push(run(&router, row.family, row.case).await);
    }

    for (row, task_arn) in rows.iter().zip(&placed) {
        let case = row.case;
        // A task whose image WAS fetched reaches RUNNING, which is the other side of the
        // first test: it has an instant it started at.
        let running = task_at(&router, task_arn, RUNNING, case).await;
        assert!(
            !running["startedAt"].is_null(),
            "case {case:?}: expected a task whose image was fetched to report when it \
             started, got {running}"
        );

        stop(&router, task_arn, "the stop this row asks for", case).await;
        let stopped = task_at(&router, task_arn, STOPPED, case).await;

        assert_eq!(
            (
                stopped["provisionedCpu"].as_str(),
                stopped["provisionedMemory"].as_str(),
                stopped["stopCode"].as_str(),
            ),
            (Some(row.cpu), Some(row.memory), Some(USER_INITIATED)),
            "case {case:?}: expected the size Amazon ECS provisioned for the task beside the \
             stop a caller asked for, got {stopped}"
        );
        let containers = list(&stopped, "containers", case);
        let container = containers.first().unwrap_or_else(|| {
            panic!("case {case:?}: expected the container the task ran, got {stopped}")
        });
        let digest = string(container, "imageDigest", case);
        assert!(
            is_sha256_digest(&digest),
            "case {case:?}: expected the sha256 manifest digest of {HELD_RELEASE}, got \
             {digest:?}"
        );
        // Every instant of a record that ran and stopped: all eight are reported, each at no
        // finer than the millisecond this API serves a Timestamp at.
        for member in TASK_INSTANTS {
            assert!(
                !stopped[member].is_null(),
                "case {case:?}: expected {member} on the record of a task that ran and \
                 stopped, got {stopped}"
            );
        }
        assert_instant_resolution(&stopped, "DescribeTasks", case);
    }
}
