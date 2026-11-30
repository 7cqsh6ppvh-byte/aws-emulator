// SPDX-License-Identifier: CC0-1.0

//! The WHOLE sequence a client watching a health-check-driven deployment rollback observes,
//! driven end to end over the shared wire harness in [`crate::ecs_wire`]: a Fargate service
//! that converges on the revision whose probe passes, a rollout onto a revision whose probe
//! never passes, and the rollback the deployment circuit breaker performs.
//!
//! The rule under test:
//!
//! > A rollout of a service whose own scheduler places its tasks "begins in an `IN_PROGRESS`
//! > state. When the service reaches a steady state, the deployment transitions to a
//! > `COMPLETED` state" (`Deployment$rolloutState`), and the steady state of a task whose
//! > essential container declares a health check includes that check PASSING — "if all
//! > essential containers in the task are reporting as `HEALTHY`, the task status also reports
//! > as `HEALTHY`" (`Task$healthStatus`). A task whose container fails that check is stopped by
//! > the scheduler and counted against the rollout that placed it
//! > (`Deployment$failedTasks`: "A task is considered a failure if the service scheduler can't
//! > launch the task, the task doesn't transition to a `RUNNING` state, or if it fails any of
//! > its defined health checks and is stopped"), and once the deployment circuit breaker's
//! > threshold is reached that rollout leaves `IN_PROGRESS` for `FAILED`, whereupon
//! > `DeploymentCircuitBreaker$rollback` — "if rollback is on, when a service deployment fails,
//! > the service is rolled back to the last deployment that completed successfully" — puts the
//! > service back on the revision that completed, under a `PRIMARY` deployment that itself
//! > reaches `COMPLETED`, with `Service$desiredCount` untouched and no task of the rejected
//! > revision left wanted running.
//!
//! The rows differ along HOW the probe fails, which is what "fails any of its defined health
//! checks" generalises over and the one thing the rule must not depend on
//! (`smithy_query(query="shape", shape="HealthCheck")` -> command, interval, timeout, retries,
//! startPeriod):
//!
//! * a `CMD-SHELL` probe that exits non-zero, which is the plainest reading of "an exit code of
//!   0 indicates success, and non-zero exit code indicates failure";
//! * a `CMD` probe whose program exits non-zero, believed only after a second retry — the same
//!   verdict reached through the other command form and more than one execution;
//! * a probe whose command the container cannot run at all, so the execution produces a
//!   non-zero status without the probe's own program ever deciding anything;
//! * a probe the `timeout` runs out on, which the member makes the same failure ("the time
//!   period in seconds to wait for a health check to succeed before it is considered a
//!   failure").
//!
//! Every row is the configuration a client protecting a deploy uses: `FARGATE`, one task, an
//! `awsvpc` network configuration, and a breaker with both `enable` and `rollback` on.
//!
//! What the breaker COUNTS and the thresholds it computes are
//! [`crate::health_check_rollout_failure`]'s table, and where the rollback leaves a service on
//! each launch type is [`crate::circuit_breaker_rollback_convergence`]'s; this suite is about
//! the PROGRESSION being observable at all — a converged good deployment, a counted failure
//! attributed to the probe, and a converged rollback — whichever way the probe fails.
//!
//! Nothing here reaches into the state struct: every value asserted is read back through
//! `DescribeServices`, `ListTasks` and `DescribeTasks`.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, count, create_cluster, list, ok, poll_until, service, string,
    POLL_BUDGET, POLL_INTERVAL,
};

/// The cluster every service below runs in.
const CLUSTER: &str = "healthprobemodes";

/// `Deployment$rolloutState` of a rollout that reached the steady state it was rolling out.
const COMPLETED: &str = "COMPLETED";

/// `Task$lastStatus` of a task that is up.
const RUNNING: &str = "RUNNING";

/// `Task$desiredStatus` of a task the scheduler no longer wants running.
const STOPPED: &str = "STOPPED";

/// `Container$healthStatus` of a container whose probe passed, from `HealthStatus`
/// (`smithy_query(query="shape", shape="HealthStatus")` -> HEALTHY, UNHEALTHY, UNKNOWN).
const HEALTHY: &str = "HEALTHY";

/// The same enum's reading for a container whose probe failed.
const UNHEALTHY: &str = "UNHEALTHY";

/// The `stoppedReason` Amazon ECS words the scheduler's stop of a task that failed its
/// container health checks with. Spelled out here rather than imported, so a wrong wording in
/// the implementation cannot make this suite pass.
const HEALTH_CHECK_FAILED_REASON: &str = "Task failed container health checks";

/// `Service$desiredCount` every row is created with, and the count a rollback leaves alone.
const DESIRED: i64 = 1;

/// How many launches of the rejected revision a client sees attempted: the breaker's default
/// threshold configuration "uses a type of `BOUNDED_PERCENT` with a value of 50", whose product
/// with one desired task clamps up to a minimum of three, so the scheduler replaces the task it
/// stopped rather than giving up on the first verdict.
const ATTEMPTS_EXPECTED: usize = 2;

/// `HealthCheck$interval` every probe below runs at: the smallest the member documents ("You
/// may specify between 5 and 300 seconds"), so a verdict lands inside a poll budget without
/// naming a value AWS refuses.
const INTERVAL_SECONDS: i64 = 5;

/// `HealthCheck$timeout` every probe below is given: the smallest the member documents ("You
/// may specify between 2 and 60 seconds"), which is also the span the row whose probe never
/// answers waits out.
const TIMEOUT_SECONDS: i64 = 2;

/// The image every container below runs, as a public registry reference.
const IMAGE: &str = "public.ecr.aws/amazonlinux/amazonlinux:latest";

/// The probe of the revision every row starts on: the one that passes.
fn passing_probe() -> Value {
    json!(["CMD-SHELL", "exit 0"])
}

/// One row: the service, the family it rolls revisions of, and the probe of the revision
/// nothing can make healthy.
struct Row {
    case: &'static str,
    /// `Service$serviceName`, one per row.
    service: &'static str,
    /// The task-definition family this row rolls its two revisions of, one per row so the
    /// revisions of one row are not the revisions of another.
    family: &'static str,
    /// `HealthCheck$command` of the revision this row updates onto.
    probe: fn() -> Value,
    /// `HealthCheck$retries` both of this row's revisions declare — "the number of times to
    /// retry a failed health check before the container is considered unhealthy".
    retries: i64,
}

/// The rows.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a CMD-SHELL probe that exits non-zero",
            service: "probeshellexit",
            family: "hpmshellexit",
            probe: || json!(["CMD-SHELL", "exit 1"]),
            retries: 1,
        },
        Row {
            case: "a CMD probe whose program exits non-zero, believed after two tries",
            service: "probecmdfalse",
            family: "hpmcmdfalse",
            probe: || json!(["CMD", "false"]),
            retries: 2,
        },
        Row {
            case: "a probe whose command the container cannot run at all",
            service: "probenocommand",
            family: "hpmnocommand",
            probe: || json!(["CMD-SHELL", "/usr/bin/nothing-here"]),
            retries: 1,
        },
        Row {
            case: "a probe the timeout runs out on",
            service: "probetimesout",
            family: "hpmtimesout",
            probe: || json!(["CMD-SHELL", "sleep 30"]),
            retries: 1,
        },
    ]
}

/// One container definition whose essential container stays up and is probed by `probe`.
fn probed_container(probe: Value, retries: i64) -> Value {
    json!({
        "name": "app",
        "image": IMAGE,
        "memory": 128,
        "command": ["sh", "-c", "sleep infinity"],
        "essential": true,
        "healthCheck": {
            "command": probe,
            "interval": INTERVAL_SECONDS,
            "timeout": TIMEOUT_SECONDS,
            "retries": retries,
        },
    })
}

/// Register one Fargate revision of `family` whose container is probed by `probe`, and answer
/// its ARN.
async fn register_revision(
    router: &MultiServiceRouter,
    family: &str,
    probe: Value,
    retries: i64,
    case: &str,
) -> String {
    let body = ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "requiresCompatibilities": ["FARGATE"],
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [probed_container(probe, retries)],
        }),
        case,
    )
    .await;
    string(&body["taskDefinition"], "taskDefinitionArn", case)
}

/// One service, as `DescribeServices` reports it now.
async fn describe(router: &MultiServiceRouter, name: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [name] }),
        case,
    )
    .await;
    list(&body, "services", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {body}"))
}

/// The service's current (`PRIMARY`) deployment, which is the first of the deployments it
/// reports.
fn primary(service_view: &Value, case: &str) -> Value {
    list(service_view, "deployments", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected a deployment, got {service_view}"))
}

/// The deployment of `service_view` that is rolling out `task_definition`, whichever position
/// it is reported in — a rollback supersedes it as `PRIMARY` while leaving it listed.
fn deployment_of(service_view: &Value, task_definition: &str, case: &str) -> Option<Value> {
    list(service_view, "deployments", case)
        .into_iter()
        .find(|deployment| deployment["taskDefinition"].as_str() == Some(task_definition))
}

/// Every task of `name`'s service whose `desiredStatus` is `wanted`, read back through
/// `ListTasks` and `DescribeTasks`.
async fn tasks_of(
    router: &MultiServiceRouter,
    name: &str,
    wanted: &str,
    case: &str,
) -> Vec<Value> {
    let listed = ok(
        router,
        "ListTasks",
        json!({ "cluster": CLUSTER, "serviceName": name, "desiredStatus": wanted }),
        case,
    )
    .await;
    let arns: Vec<Value> = list(&listed, "taskArns", case);
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": arns }),
        case,
    )
    .await;
    list(&described, "tasks", case)
}

/// Every task of `name`'s service the store still holds, wanted running or not.
async fn every_task_of(router: &MultiServiceRouter, name: &str, case: &str) -> Vec<Value> {
    let mut tasks = tasks_of(router, name, RUNNING, case).await;
    tasks.extend(tasks_of(router, name, STOPPED, case).await);
    tasks
}

/// The `healthStatus` of the one container of `task`.
fn container_health(task: &Value, case: &str) -> String {
    let container = list(task, "containers", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected a container, got {task}"));
    container["healthStatus"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Whether `task` was ever up: `Task$startedAt` is "the Unix timestamp for the time when the
/// task started (transitioned from the `PENDING` state to the `RUNNING` state)", so a task that
/// carries one reached `RUNNING` however it was left afterwards.
fn reached_running(task: &Value) -> bool {
    !task["startedAt"].is_null()
}

#[tokio::test]
async fn a_rollout_no_probe_passes_is_counted_failed_and_rolled_back_whichever_way_it_fails() {
    let router = service();
    create_cluster(&router, CLUSTER, "the cluster every row's service runs in").await;

    let rows = rows();
    let mut healthy = Vec::new();
    let mut failing = Vec::new();
    for row in &rows {
        healthy.push(
            register_revision(&router, row.family, passing_probe(), row.retries, row.case).await,
        );
        failing.push(
            register_revision(&router, row.family, (row.probe)(), row.retries, row.case).await,
        );
    }

    // Every service is created on the revision whose probe PASSES, with the breaker a client
    // protecting a deploy turns on.
    for (index, row) in rows.iter().enumerate() {
        ok(
            &router,
            "CreateService",
            json!({
                "cluster": CLUSTER,
                "serviceName": row.service,
                "taskDefinition": healthy[index],
                "desiredCount": DESIRED,
                "launchType": "FARGATE",
                "networkConfiguration": awsvpc_network_configuration(),
                "deploymentConfiguration": {
                    "deploymentCircuitBreaker": { "enable": true, "rollback": true },
                },
            }),
            row.case,
        )
        .await;
    }

    // Stage one: the first rollout converges. That is what a client waiting on a deploy reads —
    // a PRIMARY deployment of the revision it asked for, reporting the steady state it reached.
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let revision = healthy[index].clone();
        let service_view = poll_until(
            case,
            "the first rollout to complete with the task it wants running",
            || describe(&router, row.service, case),
            move |service_view| {
                let deployment = primary(service_view, case);
                string(&deployment, "taskDefinition", case) == revision
                    && string(&deployment, "rolloutState", case) == COMPLETED
                    && count(service_view, "runningCount", case) == DESIRED
            },
        )
        .await;
        assert_eq!(
            string(&service_view, "taskDefinition", case),
            healthy[index],
            "case {case:?}: expected the service to be on the revision it was created with, got \
             {service_view}"
        );

        // And the task that rollout placed is up with its probe passing, which is the reading
        // the steady state of a probed container includes.
        let revision = healthy[index].clone();
        let reported = poll_until(
            case,
            "the first rollout's task to be running and healthy",
            || async { json!({ "tasks": tasks_of(&router, row.service, RUNNING, case).await }) },
            move |reported| {
                let tasks = list(reported, "tasks", case);
                tasks.len() == 1
                    && tasks.iter().all(|task| {
                        string(task, "taskDefinitionArn", case) == revision
                            && string(task, "lastStatus", case) == RUNNING
                            && string(task, "healthStatus", case) == HEALTHY
                    })
            },
        )
        .await;
        for task in list(&reported, "tasks", case) {
            assert_eq!(
                container_health(&task, case),
                HEALTHY,
                "case {case:?}: expected the task's own container to report its passing probe, \
                 got {task}"
            );
        }
    }

    // Stage two: every service is moved onto the revision nothing can make healthy.
    for (index, row) in rows.iter().enumerate() {
        ok(
            &router,
            "UpdateService",
            json!({
                "cluster": CLUSTER,
                "service": row.service,
                "taskDefinition": failing[index],
                "networkConfiguration": awsvpc_network_configuration(),
            }),
            row.case,
        )
        .await;
    }

    // The rollout counts the tasks the scheduler stopped for failing their probes. Those counts
    // are read while the rejected rollout is still the one the service reports, so every row is
    // watched in ONE loop — each look re-reads the rows not seen counting yet — rather than one
    // row's wait after another's, which would spend one row's rollback span waiting for the
    // next row's first failure.
    let mut counted: Vec<Option<Value>> = rows.iter().map(|_| None).collect();
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let mut pending: Vec<&str> = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            if counted[index].is_some() {
                continue;
            }
            let service_view = describe(&router, row.service, row.case).await;
            match deployment_of(&service_view, &failing[index], row.case) {
                Some(rollout) if count(&rollout, "failedTasks", row.case) >= 1 => {
                    counted[index] = Some(rollout);
                }
                _ => pending.push(row.case),
            }
        }
        if pending.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "expected every rollout of a revision whose probe never passes to count a failed \
             task, still waiting on {pending:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // Stage three: the breaker rolls each service back onto the revision that completed, and
    // THAT rollout converges too.
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let restored = healthy[index].clone();
        let service_view = poll_until(
            case,
            "the service to be rolled back to the revision that completed, with a PRIMARY \
             deployment reporting the steady state it reached",
            || describe(&router, row.service, case),
            move |service_view| {
                let deployment = primary(service_view, case);
                string(service_view, "taskDefinition", case) == restored
                    && string(&deployment, "taskDefinition", case) == restored
                    && string(&deployment, "rolloutState", case) == COMPLETED
                    && count(service_view, "runningCount", case) == DESIRED
            },
        )
        .await;
        assert_eq!(
            count(&service_view, "desiredCount", case),
            DESIRED,
            "case {case:?}: expected the rollback to leave the desired count alone, got \
             {service_view}"
        );

        // One task of the restored revision survives, up and passing its probe, and none of the
        // rejected revision's is left wanted running.
        let restored = healthy[index].clone();
        let reported = poll_until(
            case,
            "the restored revision's task to be the one running and healthy",
            || async { json!({ "tasks": tasks_of(&router, row.service, RUNNING, case).await }) },
            move |reported| {
                let tasks = list(reported, "tasks", case);
                tasks.len() == 1
                    && tasks.iter().all(|task| {
                        string(task, "taskDefinitionArn", case) == restored
                            && string(task, "lastStatus", case) == RUNNING
                            && string(task, "healthStatus", case) == HEALTHY
                    })
            },
        )
        .await;
        for task in list(&reported, "tasks", case) {
            assert_ne!(
                string(&task, "taskDefinitionArn", case),
                failing[index],
                "case {case:?}: expected no task of the rejected revision to be left wanted \
                 running, got {task}"
            );
        }

        // And the rejected revision's own launches are there to be read: more than one was
        // attempted, at least one of them was up, and the failure is attributed to the probe —
        // either a reading of UNHEALTHY or the stop the scheduler worded for it.
        let attempts: Vec<Value> = every_task_of(&router, row.service, case)
            .await
            .into_iter()
            .filter(|task| task["taskDefinitionArn"].as_str() == Some(failing[index].as_str()))
            .collect();
        assert!(
            attempts.len() >= ATTEMPTS_EXPECTED,
            "case {case:?}: expected at least {ATTEMPTS_EXPECTED} launches of the rejected \
             revision to be attempted, got {attempts:?}"
        );
        assert!(
            attempts.iter().any(reached_running),
            "case {case:?}: expected at least one launch of the rejected revision to have \
             reached RUNNING, got {attempts:?}"
        );
        assert!(
            attempts.iter().any(|task| {
                container_health(task, case) == UNHEALTHY
                    || task["stoppedReason"].as_str() == Some(HEALTH_CHECK_FAILED_REASON)
            }),
            "case {case:?}: expected the failure to be attributed to the container health \
             check — a container reading {UNHEALTHY} or a stop worded \
             {HEALTH_CHECK_FAILED_REASON:?} — got {attempts:?}"
        );
    }
}
