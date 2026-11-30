// SPDX-License-Identifier: CC0-1.0

//! A Fargate REPLICA service REACHES A STEADY STATE, and the plane behind that steady state
//! answers about the tasks it holds — driven end to end over the shared wire harness in
//! [`crate::ecs_wire`].
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > A service whose rollout the ECS scheduler owns places the `desiredCount` tasks the
//! > caller asked for and advances each of them to `lastStatus` `RUNNING`, so the service and
//! > its one PRIMARY deployment come to rest reporting `runningCount == desiredCount` with
//! > `pendingCount` 0, `failedTasks` 0 and `rolloutState` `COMPLETED`, and
//! > `ListTasks(desiredStatus=RUNNING)` names exactly those tasks. That convergence is reached
//! > for ANY count, from EVERY call that sets one: a count a later `UpdateService` raises,
//! > lowers, or takes to none converges the same way UNDER THE SAME deployment — the primary
//! > deployment keeps its id and its `createdAt` and no second service-deployment record is
//! > written, because a count is not a new workload configuration — and a service taken to no
//! > tasks at all is deleted to `INACTIVE`.
//!
//! The docs the rule is read off:
//!
//! * `CreateService`: a service "runs and maintains your desired number of tasks from a
//!   specified task definition", and `Service$desiredCount` is "The desired number of
//!   instantiations of the task definition to keep running on the service".
//! * `Service$runningCount`: "The number of tasks in the cluster that are in the RUNNING
//!   state"; `Service$pendingCount`: "The number of tasks in the cluster that are in the
//!   PENDING state".
//! * `Deployment$rolloutState`: "When a service deployment is started, it begins in an
//!   IN_PROGRESS state. When the service reaches a steady state, the deployment transitions to
//!   a COMPLETED state"; `Deployment$status`: `PRIMARY` is "The most recent deployment of a
//!   service"; `Deployment$failedTasks`: "Once a service deployment has one or more
//!   successfully running tasks, the failed task count resets to zero and stops being
//!   evaluated."
//! * `ListServiceDeployments`: "A service deployment happens when you release a software
//!   update for the service" — which a desired-count change is not.
//! * `ListTasks$desiredStatus`: "The default status filter is RUNNING, which shows tasks that
//!   Amazon ECS has set the desired status to RUNNING."
//! * `UpdateTaskProtection$expiresInMinutes`: "the duration for task protection in minutes",
//!   "You can specify a value from 1 minute to up to 2,880 minutes (48 hours)", and "the
//!   `expiresInMinutes` property is always reset when you invoke this operation for a task
//!   that already has `protectionEnabled` set to true"; `ProtectedTask$expirationDate`: "The
//!   epoch time when protection for the task will expire."
//! * `DeleteService`: "the service status moves from ACTIVE to DRAINING ... the status moves
//!   from DRAINING to INACTIVE".
//!
//! The rows span what the rule generalises over: HOW MANY tasks the service is asked for (one,
//! two, three, none), WHICH call asks for that count (the create, and an `UpdateService` that
//! raises it, lowers it or takes it to zero), and WHAT the task's container runs (the image's
//! own entry point, and a program that ends on a long wait — the shape a long-running service
//! container takes). A recording of a single `desiredCount=1` Fargate service is one row of it.
//!
//! Every count the rule is checked at is waited for as a CONDITION — each transition is one
//! the clock materialises — never by sleeping a span, and nothing here reaches into a state
//! struct: the cluster, the revisions and the services are created through the ECS front door
//! and every value asserted is read back through `DescribeServices`, `ListTasks`,
//! `DescribeTasks`, `ListServiceDeployments` and `GetTaskProtection`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, count, create_cluster, list, ok, poll_until, present_count,
    service, string,
};

/// The cluster every row's service runs in. It holds NO container instance: a Fargate service
/// places its tasks on capacity nobody registers.
const CLUSTER: &str = "steadystate";

/// The container every row's revision declares.
const CONTAINER: &str = "app";

/// The program the rows whose container states one run under a shell: a long-running service
/// container, which is what the task of a converged service is.
const LONG_WAIT: &str = "echo up; sleep 3600";

/// One row: the service, the revision it runs, the count it is created with and the counts
/// `UpdateService` then asks for, in order.
struct Row {
    case: &'static str,
    service_name: &'static str,
    family: &'static str,
    /// The program the container runs under a shell, or `None` for the image's own entry point.
    program: Option<&'static str>,
    desired: i64,
    walk: &'static [i64],
}

const ROWS: [Row; 4] = [
    Row {
        case: "one task, on the image's own entry point",
        service_name: "single",
        family: "steadysingle",
        program: None,
        desired: 1,
        walk: &[],
    },
    Row {
        case: "two tasks raised to three",
        service_name: "raised",
        family: "steadyraised",
        program: Some(LONG_WAIT),
        desired: 2,
        walk: &[3],
    },
    Row {
        case: "three tasks lowered to one",
        service_name: "lowered",
        family: "steadylowered",
        program: Some(LONG_WAIT),
        desired: 3,
        walk: &[1],
    },
    Row {
        case: "one task taken to none and deleted",
        service_name: "teardown",
        family: "steadyteardown",
        program: None,
        desired: 1,
        walk: &[0],
    },
];

impl Row {
    /// The last count this row asks for: the walk's final step where it makes one, the
    /// create's otherwise.
    fn wanted(&self) -> i64 {
        self.walk.last().copied().unwrap_or(self.desired)
    }
}

/// The deployment a service's rollout is reported under: the id and the instant it was
/// created, which a desired-count change must leave exactly as they are.
#[derive(Debug, Clone, PartialEq)]
struct DeploymentIdentity {
    id: String,
    created_at: Value,
}

impl DeploymentIdentity {
    /// The identity of the PRIMARY deployment of `service_view`, as any read reports it.
    fn of(service_view: &Value, case: &str) -> Self {
        let deployment = list(service_view, "deployments", case)
            .into_iter()
            .find(|deployment| deployment["status"] == json!("PRIMARY"))
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a PRIMARY deployment, got {service_view}")
            });
        Self {
            id: string(&deployment, "id", case),
            created_at: deployment["createdAt"].clone(),
        }
    }
}

/// Register one revision of `family`: Fargate-compatible, `awsvpc`, one essential container
/// running `program` (or the image's own entry point when the row names none).
async fn register_definition(router: &MultiServiceRouter, row: &Row) {
    let mut container = json!({
        "name": CONTAINER,
        "image": "public.ecr.aws/nginx/nginx:latest",
        "essential": true,
    });
    if let Some(program) = row.program {
        container["command"] = json!(["sh", "-c", program]);
    }
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            "containerDefinitions": [container],
        }),
        row.case,
    )
    .await;
}

/// Create one row's service and answer the identity of the deployment the create started,
/// asserting the create itself reports the count it was given with nothing running yet.
async fn create_service(router: &MultiServiceRouter, row: &Row) -> DeploymentIdentity {
    let created = ok(
        router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": row.service_name,
            "taskDefinition": row.family,
            "desiredCount": row.desired,
            "launchType": "FARGATE",
            "networkConfiguration": awsvpc_network_configuration(),
        }),
        row.case,
    )
    .await;
    let view = created["service"].clone();
    assert_eq!(
        present_count(&view, "desiredCount", row.case),
        Some(row.desired),
        "case {:?}: expected the create to keep desiredCount {}, got {created}",
        row.case,
        row.desired
    );
    assert_eq!(
        present_count(&view, "runningCount", row.case),
        Some(0),
        "case {:?}: expected runningCount 0 at the instant of the create, got {created}",
        row.case
    );
    // "When a service deployment is started, it begins in an IN_PROGRESS state": the steady
    // state is the clock's, so no create reports a rollout that is already over.
    assert_eq!(
        list(&view, "deployments", row.case)[0]["rolloutState"].as_str(),
        Some("IN_PROGRESS"),
        "case {:?}: expected the create's rollout to be IN_PROGRESS, got {created}",
        row.case
    );
    DeploymentIdentity::of(&view, row.case)
}

/// One row's service, as `DescribeServices` reports it.
async fn describe_service(router: &MultiServiceRouter, row: &Row) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [row.service_name] }),
        row.case,
    )
    .await;
    assert!(
        list(&body, "failures", row.case).is_empty(),
        "case {:?}: expected DescribeServices to report no failure, got {body}",
        row.case
    );
    list(&body, "services", row.case)
        .into_iter()
        .next()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: expected the service {} back, got {body}",
                row.case, row.service_name
            )
        })
}

/// Whether a service as read holds exactly `wanted` running tasks under ONE completed primary
/// deployment: the steady state the rule says is reached.
fn settled_at(service_view: &Value, wanted: i64) -> bool {
    let deployments = match &service_view["deployments"] {
        Value::Array(entries) => entries.clone(),
        _ => Vec::new(),
    };
    service_view["status"] == json!("ACTIVE")
        && service_view["runningCount"] == json!(wanted)
        && service_view["pendingCount"] == json!(0)
        && deployments.len() == 1
        && deployments[0]["status"] == json!("PRIMARY")
        && deployments[0]["rolloutState"] == json!("COMPLETED")
        && deployments[0]["runningCount"] == json!(wanted)
        && deployments[0]["pendingCount"] == json!(0)
}

/// Wait until one row's service has converged on `wanted` tasks, assert every count the steady
/// state is reported in, and answer the service as it is then reported.
///
/// `identity` is the deployment the rollout started under: a count change is no release, so the
/// converged service must still report THAT deployment.
async fn converged(
    router: &MultiServiceRouter,
    row: &Row,
    wanted: i64,
    identity: &DeploymentIdentity,
) -> Value {
    let case = row.case;
    let settled = poll_until(
        case,
        &format!(
            "the service to hold {wanted} RUNNING task(s) with pendingCount 0 under one \
             COMPLETED primary deployment"
        ),
        || describe_service(router, row),
        |service_view| settled_at(service_view, wanted),
    )
    .await;
    assert_eq!(
        (
            present_count(&settled, "desiredCount", case),
            present_count(&settled, "runningCount", case),
            present_count(&settled, "pendingCount", case),
        ),
        (Some(wanted), Some(wanted), Some(0)),
        "case {case:?}: expected a service wanting, running and pending {wanted}/{wanted}/0, \
         got {settled}"
    );
    let deployment = list(&settled, "deployments", case)[0].clone();
    assert_eq!(
        (
            present_count(&deployment, "desiredCount", case),
            present_count(&deployment, "runningCount", case),
            present_count(&deployment, "pendingCount", case),
        ),
        (Some(wanted), Some(wanted), Some(0)),
        "case {case:?}: expected the completed rollout to hold the tasks the service runs, got \
         {deployment}"
    );
    // "Once a service deployment has one or more successfully running tasks, the failed task
    // count resets to zero": a healthy revision converges without a failed launch behind it.
    assert_eq!(
        count(&deployment, "failedTasks", case),
        0,
        "case {case:?}: expected no failed task behind a converged rollout, got {deployment}"
    );
    assert_eq!(
        &DeploymentIdentity::of(&settled, case),
        identity,
        "case {case:?}: expected the rollout to stay the one the create started, got {settled}"
    );
    settled
}

/// The ARNs of the tasks one row's service still wants running, oldest first — a task ARN ends
/// with the id it was minted under, so sorting orders the set by age — with what a converged
/// service's task reports asserted on the way.
async fn running_tasks(router: &MultiServiceRouter, row: &Row, wanted: i64) -> Vec<String> {
    let case = row.case;
    let listed = ok(
        router,
        "ListTasks",
        json!({
            "cluster": CLUSTER,
            "serviceName": row.service_name,
            "desiredStatus": "RUNNING",
        }),
        case,
    )
    .await;
    let mut arns: Vec<String> = list(&listed, "taskArns", case)
        .into_iter()
        .map(|arn| arn.as_str().unwrap_or_default().to_string())
        .collect();
    arns.sort();
    assert_eq!(
        arns.len() as i64,
        wanted,
        "case {case:?}: expected {wanted} task ARN(s) of the converged service, got {listed}"
    );
    if arns.is_empty() {
        return arns;
    }
    let described = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": arns }),
        case,
    )
    .await;
    let tasks = list(&described, "tasks", case);
    assert_eq!(
        tasks.len(),
        arns.len(),
        "case {case:?}: expected every listed task to be describable, got {described}"
    );
    for task in &tasks {
        assert_eq!(
            (
                task["lastStatus"].as_str(),
                task["desiredStatus"].as_str(),
                task["launchType"].as_str(),
            ),
            (Some("RUNNING"), Some("RUNNING"), Some("FARGATE")),
            "case {case:?}: expected a RUNNING Fargate task of the service, got {task}"
        );
    }
    arns
}

/// Assert nothing of one row's service is on its way out: a launch the scheduler had to
/// replace would have left a task whose desired status is `STOPPED` behind.
async fn assert_no_stopped_task(router: &MultiServiceRouter, row: &Row) {
    let stopped = ok(
        router,
        "ListTasks",
        json!({
            "cluster": CLUSTER,
            "serviceName": row.service_name,
            "desiredStatus": "STOPPED",
        }),
        row.case,
    )
    .await;
    assert!(
        list(&stopped, "taskArns", row.case).is_empty(),
        "case {:?}: expected no stopped task behind the convergence, got {stopped}",
        row.case
    );
}

/// Set one row's desired count through `UpdateService`, asserting the call keeps the count it
/// was given.
async fn scale_to(router: &MultiServiceRouter, row: &Row, desired: i64) {
    let updated = ok(
        router,
        "UpdateService",
        json!({
            "cluster": CLUSTER,
            "service": row.service_name,
            "desiredCount": desired,
        }),
        row.case,
    )
    .await;
    assert_eq!(
        present_count(&updated["service"], "desiredCount", row.case),
        Some(desired),
        "case {:?}: expected the update to keep desiredCount {desired}, got {updated}",
        row.case
    );
}

/// How many service-deployment records one row's service has: a count change releases no
/// revision, so a scaled service still has the one its create recorded.
async fn recorded_deployments(router: &MultiServiceRouter, row: &Row) -> usize {
    let listed = ok(
        router,
        "ListServiceDeployments",
        json!({ "cluster": CLUSTER, "service": row.service_name }),
        row.case,
    )
    .await;
    list(&listed, "serviceDeployments", row.case).len()
}

/// The `protectedTasks` entry a protection call reports for `task`.
async fn protection(
    router: &MultiServiceRouter,
    operation: &str,
    mut request: Value,
    task: &str,
    case: &str,
) -> Value {
    request["cluster"] = json!(CLUSTER);
    request["tasks"] = json!([task]);
    let body = ok(router, operation, request, case).await;
    assert!(
        list(&body, "failures", case).is_empty(),
        "case {case:?}: expected {operation} to report no failure for a service task, got {body}"
    );
    list(&body, "protectedTasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected {operation} to answer about {task}, got {body}"))
}

/// The epoch instant a protection answer reports protection expires at.
fn expiry(reported: &Value, case: &str) -> f64 {
    reported["expirationDate"].as_f64().unwrap_or_else(|| {
        panic!("case {case:?}: expected an expirationDate on a protected task, got {reported}")
    })
}

/// The task-protection plane ANSWERS about a running task of a converged Fargate service: a
/// never-protected task is unprotected, a window stored for it is what every later read
/// reports, and a renewal RESETS that window rather than keeping the first one.
///
/// The two windows are the published bounds of `expiresInMinutes` ("from 1 minute to up to
/// 2,880 minutes"), so the renewal is weighed from the smallest window the member allows to
/// the largest: the second call cannot have been made before the first, so its own window makes
/// its expiry at least the difference between the two later than the first's, whatever the
/// machine was doing in between.
async fn assert_protection_plane(router: &MultiServiceRouter, task: &str, case: &str) {
    /// The bounds `UpdateTaskProtection$expiresInMinutes` publishes.
    const SHORTEST_WINDOW: i64 = 1;
    const LONGEST_WINDOW: i64 = 2_880;

    let unprotected = protection(router, "GetTaskProtection", json!({}), task, case).await;
    assert_eq!(
        unprotected["protectionEnabled"].as_bool(),
        Some(false),
        "case {case:?}: expected a never-protected task to read unprotected, got {unprotected}"
    );
    assert!(
        unprotected.get("expirationDate").is_none_or(Value::is_null),
        "case {case:?}: expected no expirationDate on an unprotected task, got {unprotected}"
    );

    let turned_on = protection(
        router,
        "UpdateTaskProtection",
        json!({ "protectionEnabled": true, "expiresInMinutes": SHORTEST_WINDOW }),
        task,
        case,
    )
    .await;
    assert_eq!(
        turned_on["protectionEnabled"].as_bool(),
        Some(true),
        "case {case:?}: expected the task to read protected, got {turned_on}"
    );
    let first = expiry(&turned_on, case);

    // "The epoch time when protection for the task will expire": ONE stored instant, which a
    // read reports and never moves — so two reads in a row answer the same date.
    for read in 0..2 {
        let got = protection(router, "GetTaskProtection", json!({}), task, case).await;
        assert_eq!(
            (got["protectionEnabled"].as_bool(), expiry(&got, case)),
            (Some(true), first),
            "case {case:?}: expected read {read} to report the stored window {first}, got {got}"
        );
    }

    // "the expiresInMinutes property is always reset when you invoke this operation for a task
    // that already has protectionEnabled set to true".
    let renewed = protection(
        router,
        "UpdateTaskProtection",
        json!({ "protectionEnabled": true, "expiresInMinutes": LONGEST_WINDOW }),
        task,
        case,
    )
    .await;
    let second = expiry(&renewed, case);
    let reset_by = ((LONGEST_WINDOW - SHORTEST_WINDOW) * 60) as f64;
    assert!(
        second >= first + reset_by,
        "case {case:?}: expected the renewal to reset the window to at least {}, got {second} \
         after {first}",
        first + reset_by
    );
    let after = protection(router, "GetTaskProtection", json!({}), task, case).await;
    assert_eq!(
        expiry(&after, case),
        second,
        "case {case:?}: expected the renewed window to be what a read reports, got {after}"
    );

    let turned_off = protection(
        router,
        "UpdateTaskProtection",
        json!({ "protectionEnabled": false }),
        task,
        case,
    )
    .await;
    assert_eq!(
        turned_off["protectionEnabled"].as_bool(),
        Some(false),
        "case {case:?}: expected protection to be taken off, got {turned_off}"
    );
    assert!(
        turned_off.get("expirationDate").is_none_or(Value::is_null),
        "case {case:?}: expected no expirationDate once protection is off, got {turned_off}"
    );
}

#[tokio::test]
async fn a_fargate_service_converges_on_every_count_it_is_asked_for() {
    let router = service();
    create_cluster(&router, CLUSTER, "the cluster every row's service runs in").await;

    // Every row's service is created up front, so the clock-owed work of all of them falls due
    // at once rather than one row's wait after another's.
    let mut identities = Vec::new();
    for row in &ROWS {
        register_definition(&router, row).await;
        identities.push(create_service(&router, row).await);
    }

    for (row, identity) in ROWS.iter().zip(&identities) {
        // The count the CREATE asked for, reached and reported.
        converged(&router, row, row.desired, identity).await;
        let placed = running_tasks(&router, row, row.desired).await;
        assert_no_stopped_task(&router, row).await;
        assert_eq!(
            recorded_deployments(&router, row).await,
            1,
            "case {:?}: expected the create's one service deployment to be recorded",
            row.case
        );
        // The protection plane answers about a task of the converged service, which is what a
        // client that protects a service task from scale-in reaches.
        if let Some(task) = placed.first() {
            assert_protection_plane(&router, task, row.case).await;
        }

        // And every count a LATER call asks for, reached the same way and under the same
        // rollout: raising, lowering and taking the service to no tasks at all.
        for wanted in row.walk {
            scale_to(&router, row, *wanted).await;
            converged(&router, row, *wanted, identity).await;
            running_tasks(&router, row, *wanted).await;
            assert_eq!(
                recorded_deployments(&router, row).await,
                1,
                "case {:?}: expected a desired-count change to record no new service \
                 deployment",
                row.case
            );
        }
        assert_eq!(
            row.wanted(),
            list(&describe_service(&router, row).await, "deployments", row.case)[0]
                ["desiredCount"]
                .as_i64()
                .unwrap_or_default(),
            "case {:?}: expected the primary deployment to want the count last asked for",
            row.case
        );
    }

    // A service taken to no tasks is deleted: "the service status moves from ACTIVE to
    // DRAINING", and the move on to INACTIVE is the clock's.
    let teardown = &ROWS[3];
    let deleted = ok(
        &router,
        "DeleteService",
        json!({ "cluster": CLUSTER, "service": teardown.service_name }),
        teardown.case,
    )
    .await;
    assert_eq!(
        string(&deleted["service"], "status", teardown.case),
        "DRAINING",
        "case {:?}: expected the delete to leave the service draining, got {deleted}",
        teardown.case
    );
    let gone = poll_until(
        teardown.case,
        "the deleted service to reach INACTIVE",
        || describe_service(&router, teardown),
        |service_view| service_view["status"] == json!("INACTIVE"),
    )
    .await;
    assert_eq!(
        count(&gone, "runningCount", teardown.case),
        0,
        "case {:?}: expected an inactive service to run nothing, got {gone}",
        teardown.case
    );
}
