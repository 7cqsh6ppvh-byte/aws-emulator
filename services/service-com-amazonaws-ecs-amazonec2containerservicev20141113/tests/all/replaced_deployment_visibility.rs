// SPDX-License-Identifier: CC0-1.0

//! How long a service reports the deployment a newer one REPLACED — and with it the terminal
//! `rolloutState` that deployment ended in.
//!
//! The rule under test:
//!
//! > `Deployment$status` says which of a service's deployments are reported and when one stops
//! > being reported: `PRIMARY` is "the most recent deployment of a service", `ACTIVE` "a
//! > service deployment that still has running tasks, but are in the process of being replaced
//! > with a new `PRIMARY` deployment", and `INACTIVE` "a deployment that has been completely
//! > replaced". So a deployment a newer rollout replaces is reported for as long as the
//! > replacement is under way — every task of its own that is still running is a task it
//! > "still has" — and leaves `Service$deployments` only once that replacement is done. What
//! > that keeps readable is the account of what became of the replaced rollout: the
//! > `rolloutState` it ended in and, for one a monitor failed, the `rolloutStateReason` that
//! > monitor worded ("If the service fails to reach a steady state and circuit breaker is
//! > turned on, the deployment transitions to a `FAILED` state"), which nothing else reports.
//!
//! The rows of the first table differ along what STARTS the replacing rollout and how many
//! tasks it has to replace, which is what the rule generalises over — the replaced deployment
//! is reported the same way whichever rollout replaces it:
//!
//! * an update onto another revision of the family, replacing one task;
//! * a forced new deployment of the SAME revision, replacing two — so the deployment being
//!   replaced is one that still has running tasks of its own while the rollout runs.
//!
//! The second test is the other terminal state a replaced rollout can carry: one the
//! deployment circuit breaker FAILED, which is reported as the service's own current
//! deployment for the interval a client reads a service's rollout back at and then, once the
//! rollback that failure configured has taken over, as the deployment that rollback is
//! replacing — until that rollback has completed.
//!
//! Nothing here reaches into the state struct: every value asserted is read back through
//! `DescribeServices` and `DescribeTasks`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, count, create_cluster, list, ok, poll_until, service, string,
    with_members,
};

/// The cluster every service below runs in.
const CLUSTER: &str = "replaceddeployments";

/// `Deployment$status` of the service's most recent deployment.
const PRIMARY: &str = "PRIMARY";

/// `Deployment$status` of a deployment that is being replaced.
const ACTIVE: &str = "ACTIVE";

/// `Deployment$rolloutState` while a rollout is still placing tasks — the state the first
/// deployment of each row below is reported in while its tasks come up.
const IN_PROGRESS: &str = "IN_PROGRESS";

/// `Task$lastStatus` of a task that is up.
const RUNNING: &str = "RUNNING";

/// `Deployment$rolloutState` of a rollout that reached the steady state it was rolling out.
const COMPLETED: &str = "COMPLETED";

/// `Deployment$rolloutState` of a rollout a monitor failed.
const FAILED: &str = "FAILED";

/// What the circuit breaker's `rolloutStateReason` names, which is the whole point of the
/// reason being readable at all.
const CIRCUIT_BREAKER: &str = "circuit breaker";

/// The image the containers below run: a release the gallery's mirror of that official image
/// publishes, so the launches can fetch it.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// A second release of the same image, for a row that rolls one revision onto another.
const OTHER_IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.37";

/// A reference into the same repository naming a tag it publishes no release under, so every
/// launch of the revision that runs it fails to start — which is what the circuit breaker
/// counts.
const UNPULLABLE_IMAGE: &str = "public.ecr.aws/docker/library/busybox:no-such-release";

/// How long a wait for a condition the clock owes keeps looking: several rollouts, each a
/// handful of this scheduler's spans, with room for a loaded machine. The polls stop the
/// instant their condition holds.
const DEADLINE: Duration = Duration::from_secs(150);

/// How often those waits look again.
const INTERVAL: Duration = Duration::from_millis(100);

/// One container definition whose program keeps the container up.
fn container(image: &str) -> Value {
    json!({
        "name": "app",
        "image": image,
        "memory": 128,
        "command": ["sh", "-c", "sleep 3600"],
        "essential": true,
    })
}

/// Register one `awsvpc` Fargate revision of `family` running `image`, and answer its ARN.
async fn register(
    router: &MultiServiceRouter,
    family: &str,
    image: &str,
    case: &str,
) -> String {
    let body = ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            "containerDefinitions": [container(image)],
        }),
        case,
    )
    .await;
    string(&body["taskDefinition"], "taskDefinitionArn", case)
}

/// Create one Fargate service of `count` tasks on `revision`, with the deployment
/// configuration `configuration` adds to it.
async fn create_service(
    router: &MultiServiceRouter,
    name: &str,
    revision: &str,
    desired: i64,
    configuration: Value,
    case: &str,
) {
    let mut request = json!({
        "cluster": CLUSTER,
        "serviceName": name,
        "taskDefinition": revision,
        "desiredCount": desired,
        "launchType": "FARGATE",
    });
    request["networkConfiguration"] = awsvpc_network_configuration();
    with_members(&mut request, configuration);
    ok(router, "CreateService", request, case).await;
}

/// One service, as `DescribeServices` reports it.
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

/// The service's current (`PRIMARY`) deployment.
fn primary(service_view: &Value, case: &str) -> Value {
    list(service_view, "deployments", case)
        .into_iter()
        .find(|deployment| string(deployment, "status", case) == PRIMARY)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a PRIMARY deployment, got {service_view}")
        })
}

/// The deployment of `service_view` whose id is `id`, or `None` when the service no longer
/// reports it.
fn deployment(service_view: &Value, id: &str, case: &str) -> Option<Value> {
    list(service_view, "deployments", case)
        .into_iter()
        .find(|deployment| string(deployment, "id", case) == id)
}

/// The ids the service reports deployments under, in the order it reports them.
fn deployment_ids(service_view: &Value, case: &str) -> Vec<String> {
    list(service_view, "deployments", case)
        .iter()
        .map(|deployment| string(deployment, "id", case))
        .collect()
}

/// Wait for the service to report a `PRIMARY` deployment whose `rolloutState` is `wanted`,
/// and answer the service as it reported it.
async fn primary_rollout_state(
    router: &MultiServiceRouter,
    name: &str,
    wanted: &str,
    case: &str,
) -> Value {
    poll_until(
        case,
        &format!("the PRIMARY deployment to report {wanted}"),
        || describe(router, name, case),
        |service_view| string(&primary(service_view, case), "rolloutState", case) == wanted,
    )
    .await
}

/// The tasks `deployment` placed that the service still reports RUNNING, counted off
/// `Task$startedBy` — "the tag specified when a task is started", which for a service's task
/// is the id of the deployment that placed it.
async fn running_tasks_of(
    router: &MultiServiceRouter,
    name: &str,
    deployment: &str,
    case: &str,
) -> usize {
    let listed = ok(
        router,
        "ListTasks",
        json!({ "cluster": CLUSTER, "serviceName": name, "desiredStatus": "RUNNING" }),
        case,
    )
    .await;
    let arns: Vec<Value> = list(&listed, "taskArns", case);
    if arns.is_empty() {
        return 0;
    }
    let described = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": arns }),
        case,
    )
    .await;
    list(&described, "tasks", case)
        .iter()
        .filter(|task| {
            string(task, "startedBy", case) == deployment
                && string(task, "lastStatus", case) == RUNNING
        })
        .count()
}

/// Watch the service until the deployment `replaced` stops being reported, asserting at every
/// read that it is STILL reported — as `ACTIVE`, carrying the terminal `rolloutState` it ended
/// in (`ended_in`) — for as long as it still holds a task the service reports RUNNING.
///
/// The service is read BEFORE the tasks, so a task found running at the later read was already
/// running at the earlier one: a deployment the service dropped while a task of it was still
/// up fails here rather than racing.
async fn assert_reported_until_replaced(
    router: &MultiServiceRouter,
    name: &str,
    replaced: &str,
    ended_in: &str,
    case: &str,
) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let service_view = describe(router, name, case).await;
        let reported = deployment(&service_view, replaced, case);
        if running_tasks_of(router, name, replaced, case).await > 0 {
            let reported = reported.unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the deployment {replaced} to still be reported \
                     while it holds a running task of its own, got {service_view}"
                )
            });
            assert_eq!(
                string(&reported, "status", case),
                ACTIVE,
                "case {case:?}: expected the deployment being replaced to be {ACTIVE}, got \
                 {reported}"
            );
            assert_eq!(
                string(&reported, "rolloutState", case),
                ended_in,
                "case {case:?}: expected the replaced deployment to keep the rollout state it \
                 ended in, got {reported}"
            );
        } else if reported.is_none() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the completely replaced deployment {replaced} to stop \
             being reported, got {service_view}"
        );
        tokio::time::sleep(INTERVAL).await;
    }
}

/// One row of the first table: what starts the rollout that replaces the service's first
/// deployment, and how many tasks that rollout has to replace.
struct Row {
    case: &'static str,
    service: &'static str,
    family: &'static str,
    /// `Service$desiredCount`, which is also how many tasks of the replaced deployment are
    /// running when the replacing rollout starts.
    desired: i64,
    /// Whether the replacing rollout is started by moving the service onto a SECOND revision
    /// (`false` forces a new deployment of the same one instead).
    onto_another_revision: bool,
}

/// The rows.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an update onto another revision of the family",
            service: "replacedbyrevision",
            family: "replacedrevision",
            desired: 1,
            onto_another_revision: true,
        },
        Row {
            case: "a forced new deployment of the same revision, replacing two tasks",
            service: "replacedbyforce",
            family: "replacedforce",
            desired: 2,
            onto_another_revision: false,
        },
    ]
}

#[tokio::test(flavor = "current_thread")]
async fn a_replaced_deployment_is_reported_until_its_replacement_has_completed() {
    let router = service();
    create_cluster(&router, CLUSTER, "the cluster both rows run in").await;

    let rows = rows();
    let mut first = Vec::new();
    for row in &rows {
        let revision = register(&router, row.family, IMAGE, row.case).await;
        create_service(
            &router,
            row.service,
            &revision,
            row.desired,
            json!({}),
            row.case,
        )
        .await;
        first.push(revision);
    }

    // Each service's first rollout completes: that is the deployment the next one replaces,
    // and the state it ended in has to survive being replaced.
    let mut replaced = Vec::new();
    for row in &rows {
        let service_view = primary_rollout_state(&router, row.service, COMPLETED, row.case).await;
        assert_eq!(
            count(&service_view, "runningCount", row.case),
            row.desired,
            "case {:?}: expected the first rollout to run the desired count, got {service_view}",
            row.case
        );
        replaced.push(string(&primary(&service_view, row.case), "id", row.case));
    }

    // And each is replaced by a rollout of its own kind.
    for (index, row) in rows.iter().enumerate() {
        let mut request = json!({ "cluster": CLUSTER, "service": row.service });
        if row.onto_another_revision {
            request["taskDefinition"] =
                json!(register(&router, row.family, OTHER_IMAGE, row.case).await);
        } else {
            request["forceNewDeployment"] = json!(true);
        }
        let body = ok(&router, "UpdateService", request, row.case).await;
        let started = primary(&body["service"], row.case);
        let current = string(&started, "id", row.case);
        assert_ne!(
            current, replaced[index],
            "case {:?}: expected the update to start a deployment of its own, got {}",
            row.case, body["service"]
        );
        assert_eq!(
            string(&started, "rolloutState", row.case),
            IN_PROGRESS,
            "case {:?}: expected the rollout that replaces the first one to begin {IN_PROGRESS}, \
             got {started}",
            row.case
        );
        assert_eq!(
            deployment(&body["service"], &replaced[index], row.case)
                .map(|reported| string(&reported, "status", row.case)),
            Some(ACTIVE.to_string()),
            "case {:?}: expected the deployment being replaced to be reported as {ACTIVE} \
             straight away, got {}",
            row.case,
            body["service"]
        );
    }

    for (index, row) in rows.iter().enumerate() {
        assert_reported_until_replaced(
            &router,
            row.service,
            &replaced[index],
            COMPLETED,
            row.case,
        )
        .await;
        // And what is left is the deployment that replaced it, alone: the one it replaced
        // "has been completely replaced", so it is no longer one of the service's.
        let service_view = describe(&router, row.service, row.case).await;
        assert_eq!(
            deployment_ids(&service_view, row.case),
            vec![string(&primary(&service_view, row.case), "id", row.case)],
            "case {:?}: expected the service to report only the deployment that replaced the \
             first one, got {service_view}",
            row.case
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_failed_rollout_is_reported_until_its_rollback_has_completed() {
    let case = "a rollout the circuit breaker failed, with a rollback configured";
    let router = service();
    create_cluster(&router, CLUSTER, case).await;
    let family = "replacedfailed";
    let good = register(&router, family, IMAGE, case).await;
    create_service(
        &router,
        "replacedfailed",
        &good,
        1,
        json!({
            "deploymentConfiguration": {
                "deploymentCircuitBreaker": { "enable": true, "rollback": true },
            }
        }),
        case,
    )
    .await;
    let service_view = primary_rollout_state(&router, "replacedfailed", COMPLETED, case).await;
    let first_id = string(&primary(&service_view, case), "id", case);

    // The rollout that cannot be launched: every task of the revision it rolls out fails to
    // start, so the breaker fails it.
    let rejected = register(&router, family, UNPULLABLE_IMAGE, case).await;
    ok(
        &router,
        "UpdateService",
        json!({ "cluster": CLUSTER, "service": "replacedfailed", "taskDefinition": rejected }),
        case,
    )
    .await;

    // The verdict is the service's OWN current deployment, with the reason the monitor that
    // failed it worded — which is the reading a client watching a bad rollout is waiting for.
    let service_view = primary_rollout_state(&router, "replacedfailed", FAILED, case).await;
    let failed = primary(&service_view, case);
    assert_eq!(
        string(&failed, "taskDefinition", case),
        rejected,
        "case {case:?}: expected the failed rollout to be the rejected revision's, got {failed}"
    );
    assert!(
        string(&failed, "rolloutStateReason", case).contains(CIRCUIT_BREAKER),
        "case {case:?}: expected the failure to name the circuit breaker, got {failed}"
    );
    let failed_id = string(&failed, "id", case);

    // The rollback it configured then takes the service over, and the rollout it replaces —
    // the failed one — keeps the verdict it ended in for the whole of that rollback.
    let service_view = poll_until(
        case,
        "the rollback to take the service over",
        || describe(&router, "replacedfailed", case),
        |service_view| string(&primary(service_view, case), "id", case) != failed_id,
    )
    .await;
    let rollback = primary(&service_view, case);
    assert_eq!(
        string(&rollback, "taskDefinition", case),
        good,
        "case {case:?}: expected the rollback to put the completed revision back, got {rollback}"
    );
    assert_reported_until_replaced(&router, "replacedfailed", &failed_id, FAILED, case).await;
    // And so does the deployment the REJECTED rollout replaced, which is the one still
    // holding the service's running task while the rollback puts its revision back.
    assert_reported_until_replaced(&router, "replacedfailed", &first_id, COMPLETED, case).await;

    // Where the rollback leaves the service: its own revision, running the count it wants,
    // with no task of the rejected revision left.
    let service_view = poll_until(
        case,
        "the rollback's own rollout to complete with the count the service wants, alone",
        || describe(&router, "replacedfailed", case),
        |service_view| {
            let settled = primary(service_view, case);
            string(&settled, "rolloutState", case) == COMPLETED
                && count(&settled, "runningCount", case) == 1
                && deployment_ids(service_view, case).len() == 1
        },
    )
    .await;
    assert_eq!(
        deployment_ids(&service_view, case),
        vec![string(&primary(&service_view, case), "id", case)],
        "case {case:?}: expected the service to report only the rollback's deployment once it \
         has completely replaced the rollout it rolled back, got {service_view}"
    );
    let listed = ok(
        &router,
        "ListTasks",
        json!({ "cluster": CLUSTER, "serviceName": "replacedfailed", "desiredStatus": "RUNNING" }),
        case,
    )
    .await;
    let arns: Vec<Value> = list(&listed, "taskArns", case);
    let described = ok(
        &router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": arns }),
        case,
    )
    .await;
    for task in list(&described, "tasks", case) {
        assert_eq!(
            string(&task, "taskDefinitionArn", case),
            good,
            "case {case:?}: expected no task of the rejected revision to survive, got {task}"
        );
    }
}
