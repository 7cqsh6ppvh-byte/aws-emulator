// SPDX-License-Identifier: CC0-1.0

//! What a `Submit*StateChange` report leaves a task WANTED at: the `desiredStatus` of a task
//! its own agent reports on its way out, and the stop an essential container of it earns the
//! task when it goes.
//!
//! Driven end to end over the shared wire harness in [`crate::ecs_wire`]: the host is
//! registered through the agent's own `RegisterContainerInstance`, every task is placed with
//! `RunTask` or by a service's scheduler, every report is made with the agent's own
//! `SubmitTaskStateChange`/`SubmitContainerStateChange`, and every value asserted is read back
//! through `DescribeTasks` and `ListTasks`.
//!
//! # The rules under test
//!
//! 1. > A task its agent reports at one of the TEARDOWN stages of the task lifecycle
//! >   (`DEACTIVATING`, `STOPPING`, `DEPROVISIONING`) or at `STOPPED` is not wanted running
//! >   any more: `Task$desiredStatus` is `STOPPED` from that report, which is also what a
//! >   `ListTasks` narrowed to stopped tasks reports it under — while a report of a stage on
//! >   the way UP leaves the task wanted `RUNNING`.
//!
//! 2. > An ESSENTIAL container the agent reports STOPPED takes its task with it:
//! >   `ContainerDefinition$essential` is "if the `essential` parameter of a container is
//! >   marked as `true`, and that container fails or stops for any reason, all other
//! >   containers that are part of the task are stopped", which is the task's own
//! >   `EssentialContainerExited` stop — so the task is wanted `STOPPED`, carries that stop
//! >   code and reaches `STOPPED`.
//!
//! 3. > `STOPPED` ends the lifecycle: a later report naming a stage behind it is absorbed, so
//! >   neither `lastStatus` nor `desiredStatus` is moved back by it.
//!
//! # What the rows span
//!
//! Rule 1: the stage reported (each of the three teardown stages, `STOPPED` itself, and
//! `RUNNING` as the control that must stay wanted running). Rule 2: which report carries the
//! container's stop (`SubmitContainerStateChange` on its own, and the `containers` entry of a
//! `SubmitTaskStateChange`) and who placed the task (a client's own `RunTask`, and a service's
//! scheduler, which is kept in place by that scheduler until the container goes).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{list, ok, poll_until, service, string};

/// The cluster every case below places into.
const CLUSTER: &str = "agentteardown";

/// The EC2 instance the host of that cluster is.
const INSTANCE_ID: &str = "i-0abcdefabcdefabc1";

/// The container every revision below runs, and the image the gallery of this emulator
/// serves.
const CONTAINER: &str = "app";
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// `Task$stopCode` for a task an essential container of which has gone.
const ESSENTIAL_CONTAINER_EXITED: &str = "EssentialContainerExited";

/// The statuses a task is reported at and read back under.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// A router carrying this service alone, with the cluster created, ONE host registered and one
/// revision of `family` registered — the capacity every case below places its task on.
async fn fleet(family: &str, case: &str) -> (MultiServiceRouter, String) {
    let router = service();
    crate::ecs_wire::create_cluster(&router, CLUSTER, case).await;
    ok(
        &router,
        "RegisterContainerInstance",
        json!({
            "cluster": CLUSTER,
            "instanceIdentityDocument": crate::ecs_wire::identity_document(INSTANCE_ID),
            "instanceIdentityDocumentSignature": crate::ecs_wire::identity_document_signature(),
            "totalResources": [
                { "name": "CPU", "type": "INTEGER", "integerValue": 4096 },
                { "name": "MEMORY", "type": "INTEGER", "integerValue": 4096 },
            ],
        }),
        case,
    )
    .await;
    let body = ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "networkMode": "bridge",
            "requiresCompatibilities": ["EC2"],
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "cpu": 64,
                "memory": 64,
                "command": ["sh", "-c", "sleep infinity"],
            }],
        }),
        case,
    )
    .await;
    let revision = string(&body["taskDefinition"], "taskDefinitionArn", case);
    (router, revision)
}

/// Run ONE task of `revision` onto that host and answer its ARN.
async fn run_task(
    router: &MultiServiceRouter,
    revision: &str,
    started_by: &str,
    case: &str,
) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": revision,
            "launchType": "EC2",
            "count": 1,
            "startedBy": started_by,
        }),
        case,
    )
    .await;
    let task = list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the run to place one task, got {body}"));
    string(&task, "taskArn", case)
}

/// One task, as `DescribeTasks` reports it.
async fn described(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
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
        .unwrap_or_else(|| panic!("case {case:?}: expected the task back, got {body}"))
}

/// The task ARNs `ListTasks` reports for one `desiredStatus`.
async fn listed(router: &MultiServiceRouter, desired: &str, case: &str) -> Vec<String> {
    let body = ok(
        router,
        "ListTasks",
        json!({ "cluster": CLUSTER, "desiredStatus": desired }),
        case,
    )
    .await;
    list(&body, "taskArns", case)
        .into_iter()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect()
}

/// Rule 1: the stage the agent reports decides whether the task is still wanted running.
#[tokio::test]
async fn a_task_reported_on_its_way_out_is_no_longer_wanted_running() {
    let (router, revision) = fleet("teardownstages", "teardown").await;

    // The rows differ along the stage reported: each of the teardown stages of the task
    // lifecycle, the terminal stage itself, and the one stage on the way UP that must leave
    // the task wanted running.
    let rows: [(&str, &str, &str); 5] = [
        ("the first teardown stage", "DEACTIVATING", STOPPED),
        ("the middle teardown stage", "STOPPING", STOPPED),
        ("the last teardown stage", "DEPROVISIONING", STOPPED),
        ("the terminal stage", STOPPED, STOPPED),
        ("a stage on the way up", RUNNING, RUNNING),
    ];

    for (case, reported, wanted) in rows {
        let task_arn = run_task(&router, &revision, case, case).await;
        let acknowledged = ok(
            &router,
            "SubmitTaskStateChange",
            json!({ "cluster": CLUSTER, "task": task_arn.clone(), "status": reported }),
            case,
        )
        .await;
        assert_eq!(
            acknowledged["acknowledgment"].as_str(),
            Some("ACK"),
            "case {case:?}: expected the report to be acknowledged, got {acknowledged}"
        );
        let task = described(&router, &task_arn, case).await;
        assert_eq!(
            task["lastStatus"].as_str(),
            Some(reported),
            "case {case:?}: expected the task at the stage reported, got {task}"
        );
        assert_eq!(
            task["desiredStatus"].as_str(),
            Some(wanted),
            "case {case:?}: expected the task to be wanted {wanted}, got {task}"
        );
        let stopped = listed(&router, STOPPED, case).await;
        let running = listed(&router, RUNNING, case).await;
        let (holds, misses) = if wanted == STOPPED {
            (&stopped, &running)
        } else {
            (&running, &stopped)
        };
        assert!(
            holds.contains(&task_arn),
            "case {case:?}: expected the listing of tasks wanted {wanted} to hold {task_arn}, \
             got {holds:?}"
        );
        assert!(
            !misses.contains(&task_arn),
            "case {case:?}: expected the other listing not to hold {task_arn}, got {misses:?}"
        );
    }
}

/// Rule 2: an essential container the agent reports stopped takes its task with it, whichever
/// report carried the container's stop and whoever placed the task.
#[tokio::test]
async fn an_essential_container_the_agent_reports_stopped_stops_its_task() {
    // The rows differ along the report the container's stop arrives in.
    let rows: [(&str, bool); 2] = [
        ("the container report of its own", false),
        ("the containers entry of a task report", true),
    ];

    for (case, through_task_report) in rows {
        let (router, revision) = fleet("containerexit", case).await;
        let task_arn = run_task(&router, &revision, case, case).await;
        // The report is the AGENT's word on a container of a task that is running, so the
        // case waits for the task to be running before it reports the container gone.
        poll_until(
            case,
            "the task to be running before its container is reported gone",
            || described(&router, &task_arn, case),
            |task| task["lastStatus"] == json!(RUNNING),
        )
        .await;
        if through_task_report {
            ok(
                &router,
                "SubmitTaskStateChange",
                json!({
                    "cluster": CLUSTER,
                    "task": task_arn.clone(),
                    "containers": [{
                        "containerName": CONTAINER,
                        "status": STOPPED,
                        "exitCode": 0,
                    }],
                }),
                case,
            )
            .await;
        } else {
            ok(
                &router,
                "SubmitContainerStateChange",
                json!({
                    "cluster": CLUSTER,
                    "task": task_arn.clone(),
                    "containerName": CONTAINER,
                    "status": STOPPED,
                    "exitCode": 0,
                }),
                case,
            )
            .await;
        }
        let stopping = described(&router, &task_arn, case).await;
        assert_eq!(
            stopping["desiredStatus"].as_str(),
            Some(STOPPED),
            "case {case:?}: expected the task to be wanted stopped once its essential \
             container went, got {stopping}"
        );
        assert_eq!(
            stopping["stopCode"].as_str(),
            Some(ESSENTIAL_CONTAINER_EXITED),
            "case {case:?}: expected the stop of an essential container's exit, got {stopping}"
        );
        // The STOPPED itself is the CLOCK's, one span from the stop, so the case waits for it
        // rather than for a span.
        let stopped = poll_until(
            case,
            "the task to reach STOPPED",
            || described(&router, &task_arn, case),
            |task| task["lastStatus"] == json!(STOPPED),
        )
        .await;
        assert_eq!(
            stopped["stopCode"].as_str(),
            Some(ESSENTIAL_CONTAINER_EXITED),
            "case {case:?}: expected the stop code to stand once the task stopped, got {stopped}"
        );
    }
}

/// Rule 2 again, for a task a SERVICE placed: the scheduler keeps such a task in place, so its
/// stop comes from the container going — and the service then holds its count with a
/// replacement.
#[tokio::test]
async fn a_services_task_stops_when_the_agent_reports_its_container_gone() {
    let case = "service container exit";
    let (router, revision) = fleet("servicecontainerexit", case).await;
    ok(
        &router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": "held",
            "taskDefinition": revision,
            "desiredCount": 1,
            "launchType": "EC2",
        }),
        case,
    )
    .await;
    let listing = poll_until(
        case,
        "the service's task to be placed",
        || {
            ok(
                &router,
                "ListTasks",
                json!({ "cluster": CLUSTER, "serviceName": "held" }),
                case,
            )
        },
        |body| body["taskArns"].as_array().is_some_and(|arns| !arns.is_empty()),
    )
    .await;
    let task_arn = list(&listing, "taskArns", case)
        .into_iter()
        .next()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| panic!("case {case:?}: expected the service's task ARN"));
    poll_until(
        case,
        "the service's task to be running",
        || described(&router, &task_arn, case),
        |task| task["lastStatus"] == json!(RUNNING),
    )
    .await;

    ok(
        &router,
        "SubmitContainerStateChange",
        json!({
            "cluster": CLUSTER,
            "task": task_arn.clone(),
            "containerName": CONTAINER,
            "status": STOPPED,
            "exitCode": 1,
        }),
        case,
    )
    .await;
    let stopped = poll_until(
        case,
        "the service's task to reach STOPPED",
        || described(&router, &task_arn, case),
        |task| task["lastStatus"] == json!(STOPPED),
    )
    .await;
    assert_eq!(
        stopped["stopCode"].as_str(),
        Some(ESSENTIAL_CONTAINER_EXITED),
        "case {case:?}: expected the task of a service to carry the essential-container stop, \
         got {stopped}"
    );
    // And the service holds its desired count: the scheduler places a replacement, which is a
    // task of its own.
    let replaced = poll_until(
        case,
        "the service to hold its desired count with a replacement",
        || {
            ok(
                &router,
                "ListTasks",
                json!({ "cluster": CLUSTER, "serviceName": "held", "desiredStatus": RUNNING }),
                case,
            )
        },
        |body| {
            body["taskArns"]
                .as_array()
                .is_some_and(|arns| arns.len() == 1 && arns[0] != json!(""))
        },
    )
    .await;
    let holding = list(&replaced, "taskArns", case)
        .into_iter()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect::<Vec<String>>();
    assert!(
        !holding.contains(&task_arn),
        "case {case:?}: expected the replacement to be a task of its own, got {holding:?}"
    );
}

/// Rule 3: nothing moves a task that has STOPPED back.
#[tokio::test]
async fn a_report_behind_a_stopped_task_moves_neither_status() {
    let case = "no regression";
    let (router, revision) = fleet("stoppedordering", case).await;
    let task_arn = run_task(&router, &revision, case, case).await;
    ok(
        &router,
        "SubmitTaskStateChange",
        json!({ "cluster": CLUSTER, "task": task_arn.clone(), "status": STOPPED }),
        case,
    )
    .await;

    // The rows are the stages BEHIND the terminal one, each of which is a retry or a replay
    // of a signal the agent already delivered.
    for reported in ["PENDING", RUNNING, "DEACTIVATING"] {
        let acknowledged = ok(
            &router,
            "SubmitTaskStateChange",
            json!({ "cluster": CLUSTER, "task": task_arn.clone(), "status": reported }),
            case,
        )
        .await;
        assert_eq!(
            acknowledged["acknowledgment"].as_str(),
            Some("ACK"),
            "case {case:?}: expected the stale {reported} report to be acknowledged, got \
             {acknowledged}"
        );
        let task = described(&router, &task_arn, case).await;
        assert_eq!(
            (
                task["lastStatus"].as_str(),
                task["desiredStatus"].as_str()
            ),
            (Some(STOPPED), Some(STOPPED)),
            "case {case:?}: expected the stale {reported} report to move neither status, got \
             {task}"
        );
    }
}
