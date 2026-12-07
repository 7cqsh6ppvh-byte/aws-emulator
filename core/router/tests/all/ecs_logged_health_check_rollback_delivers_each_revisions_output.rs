// SPDX-License-Identifier: CC0-1.0

//! The WHOLE health-check-driven deployment rollback a client watches through CloudWatch Logs:
//! a Fargate service converges on the revision whose probe passes, a rollout onto a revision
//! whose probe never passes is counted failed and rejected, the deployment circuit breaker puts
//! the service back on the revision that completed — and each of those launches delivers its own
//! container's output into the group its `awslogs` configuration names, so every stage of the
//! sequence is observable.
//!
//! RULE: a rollout of a service whose own scheduler places its tasks "begins in an `IN_PROGRESS`
//! state. When the service reaches a steady state, the deployment transitions to a `COMPLETED`
//! state. If the service fails to reach a steady state and circuit breaker is turned on, the
//! deployment transitions to a `FAILED` state" (`Deployment$rolloutState`), where the steady
//! state of a task whose essential container declares a health check includes that check
//! PASSING; a task stopped for failing it is counted against the rollout that placed it
//! (`Deployment$failedTasks`: "A task is considered a failure if the service scheduler can't
//! launch the task, the task doesn't transition to a `RUNNING` state, or if it fails any of its
//! defined health checks and is stopped"), and `DeploymentCircuitBreaker$rollback` — "if rollback
//! is on, when a service deployment fails, the service is rolled back to the last deployment that
//! completed successfully" — leaves the service under a `PRIMARY` deployment of that revision
//! which itself reaches `COMPLETED`, with `Service$desiredCount` untouched and no task of the
//! rejected revision left running. Independently of which stage placed it, every container the
//! scheduler starts has its `awslogs` driver initialised, and that driver "sends container logs
//! to Amazon CloudWatch Logs", so the lines a started container wrote are events of the stream
//! its own configuration names — the converged launch's, the rejected rollout's attempts, and the
//! restored launch's alike.
//!
//! Four crates have to agree for that to hold, which is why this suite lives here: Amazon ECS
//! owns the service, its deployment state machine, the tasks and the containers whose probes are
//! evaluated, CloudWatch Logs owns the group, the streams and the events, IAM holds the execution
//! role the driver is initialised as, and Amazon EC2 owns the network the `awsvpc` tasks take
//! their interfaces from. Everything is driven through the real operations on ONE shared engine,
//! so every value asserted is what each service persisted.
//!
//! The rows differ along what the rule generalises over: how many failed launches the breaker
//! tolerates before it rejects the rollout — the documented default threshold configuration
//! against an explicit `COUNT` of one — and whether the driver's configuration names a stream
//! prefix at all, which is what decides the name of the stream each launch delivers to.
//!
//! What the breaker counts, the thresholds it computes and the failure modes a probe can take are
//! the owning crate's own tables (`health_check_rollout_failure`,
//! `health_probe_failure_modes_roll_a_service_back`, `circuit_breaker_rollback_convergence`);
//! this suite is about the sequence being observable ACROSS the two services a client watches it
//! through.
//!
//! Every clock-owed move — the interface an `awsvpc` task takes, the task's start, each probe's
//! verdict, the rejection the breaker reaches, the rollback it then owes and the delivery of a
//! line — is POLLED for until it holds, never slept for, and each deadline is generous: a row
//! asserts that the move HAPPENS, not how fast this host runs.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The fixture for "an `awsvpc` Amazon ECS service whose container delivers through the `awslogs`
// driver" is owned by the suites that stood it up: the emulator carrying all four services over
// one engine, the task execution role the driver is initialised as, the CloudWatch Logs wire and
// the wait for a line to arrive, and the network an `awsvpc` task is placed in. This suite
// measures ANOTHER rule on that same topology, so it calls those helpers rather than keeping a
// second copy of them.
use crate::ecs_alb_serves_its_awsvpc_tasks_container::{ecs_ok, seed_network, Network, CONTAINER};
use crate::ecs_served_containers_output_reaches_its_log_stream::{
    delivered_lines, emulator, execution_role, id_of, logs_ok,
};

/// The Region every `awslogs` configuration below names, which is the one the suites this
/// harness comes from sign for.
const REGION: &str = "us-east-1";

/// The cluster every service below runs in.
const CLUSTER: &str = "loggedrollback";

/// `Service$desiredCount` every row is created with, and the count a rollback leaves alone.
const DESIRED: i64 = 1;

/// `Task$lastStatus` of a task that is up, and `Task$desiredStatus` of one the scheduler no
/// longer wants running.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// `Container$healthStatus` / `Task$healthStatus` of a container whose probe passed, and of one
/// whose probe failed (`HealthStatus` -> HEALTHY, UNHEALTHY, UNKNOWN).
const HEALTHY: &str = "HEALTHY";
const UNHEALTHY: &str = "UNHEALTHY";

/// `Deployment$rolloutState` of a rollout that reached the steady state it was rolling out, and
/// of one a monitor the deployment configuration turned on rejected (`DeploymentRolloutState` ->
/// COMPLETED, FAILED, IN_PROGRESS).
const COMPLETED: &str = "COMPLETED";
const FAILED: &str = "FAILED";

/// The words a stop attributed to the container health checks carries, matched case-insensitively
/// so the attribution is read rather than one wording pinned: the member only has to say that the
/// health checks are why the task was stopped.
const HEALTH_CHECK_WORDS: &str = "health check";

/// `HealthCheck$interval` every probe below runs at, the smallest the member documents ("You may
/// specify between 5 and 300 seconds"), and `HealthCheck$timeout` at the smallest it documents
/// ("You may specify between 2 and 60 seconds") — so a verdict lands inside a poll budget without
/// naming a value AWS refuses.
const INTERVAL_SECONDS: i64 = 5;
const TIMEOUT_SECONDS: i64 = 2;

/// `HealthCheck$retries` at the smallest the member documents ("You may specify between 1 and 10
/// retries"): one execution per verdict.
const RETRIES: i64 = 1;

/// The probe of the revision every row is created on, and of the revision every row is then moved
/// onto: "an exit code of 0 indicates success, and non-zero exit code indicates failure"
/// (`HealthCheck$command`).
const PASSING_PROBE: &str = "exit 0";
const FAILING_PROBE: &str = "exit 1";

/// The image every container below runs, as a public registry reference.
const IMAGE: &str = "public.ecr.aws/amazonlinux/amazonlinux:latest";

/// How long a clock-owed move is waited for before a row gives up, and how often it looks again.
/// Generous on purpose: the deadline is here so a failure is a failure rather than a hang.
const DEADLINE: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(100);

/// One row: the service, the family it rolls two revisions of, the group its containers deliver
/// into, and the breaker it is created with.
struct Row {
    case: &'static str,
    /// `Service$serviceName`, one per row.
    service: &'static str,
    /// The task-definition family this row rolls revisions of, one per row so the revisions of
    /// one row are not the revisions of another.
    family: &'static str,
    /// The group this row's `awslogs-group` names.
    log_group: &'static str,
    /// The `awslogs-stream-prefix` the configuration names, or `None` for a configuration that
    /// names none — which leaves the driver naming the stream after the container it delivers for.
    stream_prefix: Option<&'static str>,
    /// The `deploymentCircuitBreaker` the create configures.
    breaker: Value,
    /// How many launches of the rejected revision the row's threshold makes a client see
    /// attempted, at least.
    attempts_at_least: usize,
}

/// The rows.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the default threshold configuration, delivering to a prefixed stream",
            service: "loggedrollbackdefault",
            family: "loggedrollbackdefault",
            log_group: "/ecs/logged-rollback-default",
            stream_prefix: Some("ecs"),
            // "By default, the threshold configuration uses a type of BOUNDED_PERCENT with a
            // value of 50", whose product with one desired task clamps up to a minimum of three,
            // so the scheduler replaces the task it stopped rather than giving up on the first
            // verdict.
            breaker: json!({ "enable": true, "rollback": true }),
            attempts_at_least: 2,
        },
        Row {
            case: "a COUNT threshold of one, delivering to a stream named after the container",
            service: "loggedrollbackcount",
            family: "loggedrollbackcount",
            log_group: "/ecs/logged-rollback-count",
            stream_prefix: None,
            // "For COUNT, Amazon ECS uses value directly as the threshold"
            // (`ThresholdConfiguration$type`), so one failed launch is the whole tolerance.
            breaker: json!({
                "enable": true,
                "rollback": true,
                "thresholdConfiguration": { "type": "COUNT", "value": 1 },
            }),
            attempts_at_least: 1,
        },
    ]
}

/// The line the container of `row`'s revision `revision` writes on its standard output: the one
/// text that tells a reader of the group WHICH revision was running.
fn marker(row: &Row, revision: u32) -> String {
    format!("{}-REVISION-{revision}", row.family.to_uppercase())
}

/// The `String` member `name` of `body`, or a panic naming the case.
fn string(body: &Value, name: &str, case: &str) -> String {
    body[name]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {name} in {body}"))
        .to_string()
}

/// The `Integer` member `name` of `body`, or a panic naming the case.
fn count(body: &Value, name: &str, case: &str) -> i64 {
    body[name]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {name} in {body}"))
}

/// The list member `name` of `body`, empty where the answer carries none.
fn list(body: &Value, name: &str) -> Vec<Value> {
    body[name].as_array().cloned().unwrap_or_default()
}

/// Look again at what `read` answers until `settled` holds of it, and answer the value it settled
/// as — the loop waits for the CONDITION rather than for a fixed time.
async fn poll_until<Read, Reading>(
    case: &str,
    what: &str,
    mut read: Read,
    settled: impl Fn(&Value) -> bool,
) -> Value
where
    Read: FnMut() -> Reading,
    Reading: std::future::Future<Output = Value>,
{
    let deadline = Instant::now() + DEADLINE;
    loop {
        let answered = read().await;
        if settled(&answered) {
            return answered;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what}, got {answered}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Register one `awsvpc`, Fargate-compatible revision of `row`'s family: one essential container
/// of the row's image that writes `line` on its standard output and then stays up, probed by
/// `probe`, delivering through the `awslogs` driver as the execution role.
async fn register_revision(
    router: &MultiServiceRouter,
    row: &Row,
    role_arn: &str,
    line: &str,
    probe: &str,
) -> String {
    let mut options = json!({
        "awslogs-group": row.log_group,
        "awslogs-region": REGION,
    });
    if let Some(prefix) = row.stream_prefix {
        options["awslogs-stream-prefix"] = json!(prefix);
    }
    // A row that names NO stream prefix does not PIN its revision to Fargate: that option is
    // "Required: Yes, when using Fargate. Optional when using EC2"
    // (`LogConfiguration$options`), so a registration requiring that launch type and leaving it
    // out is one Amazon ECS refuses. The revision still declares the `awsvpc` networking and the
    // task size Fargate needs, so it is validated against that launch type all the same and the
    // service below is placed with it.
    let mut requires_compatibilities = json!([]);
    if row.stream_prefix.is_some() {
        requires_compatibilities = json!(["FARGATE"]);
    }
    let registered = ecs_ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": requires_compatibilities,
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": role_arn,
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "memory": 128,
                "command": ["/bin/sh", "-c", format!("echo {line} && sleep infinity")],
                "healthCheck": {
                    "command": ["CMD-SHELL", probe],
                    "interval": INTERVAL_SECONDS,
                    "timeout": TIMEOUT_SECONDS,
                    "retries": RETRIES,
                },
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": options,
                },
            }],
        }),
    )
    .await;
    string(&registered["taskDefinition"], "taskDefinitionArn", row.case)
}

/// One service, as `DescribeServices` reports it.
async fn describe(router: &MultiServiceRouter, name: &str, case: &str) -> Value {
    let body = ecs_ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [name] }),
    )
    .await;
    list(&body, "services")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {body}"))
}

/// The service's current (`PRIMARY`) deployment, which is the first of the deployments it reports.
fn primary(service_view: &Value, case: &str) -> Value {
    list(service_view, "deployments")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected a deployment, got {service_view}"))
}

/// The service's deployment of `revision`, where it reports one.
fn deployment_of(service_view: &Value, revision: &str, case: &str) -> Option<Value> {
    list(service_view, "deployments")
        .into_iter()
        .find(|deployment| string(deployment, "taskDefinition", case) == revision)
}

/// Every task of `name`'s service whose `desiredStatus` is `wanted`, read back through `ListTasks`
/// and `DescribeTasks`.
async fn tasks_of(router: &MultiServiceRouter, name: &str, wanted: &str) -> Vec<Value> {
    let listed = ecs_ok(
        router,
        "ListTasks",
        json!({ "cluster": CLUSTER, "serviceName": name, "desiredStatus": wanted }),
    )
    .await;
    let arns = list(&listed, "taskArns");
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ecs_ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": arns }),
    )
    .await;
    list(&described, "tasks")
}

/// The one container of `task`.
fn container_of(task: &Value, case: &str) -> Value {
    list(task, "containers")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected a container, got {task}"))
}

/// The stream `task`'s container delivers to: the prefix, the container's name and the task's id,
/// and the container's own id for a configuration naming no prefix.
fn stream_of(row: &Row, task: &Value) -> String {
    let case = row.case;
    match row.stream_prefix {
        Some(prefix) => format!(
            "{prefix}/{CONTAINER}/{}",
            id_of(&string(task, "taskArn", case))
        ),
        None => id_of(&string(&container_of(task, case), "containerArn", case)).to_string(),
    }
}

/// Whether `task` was ever up: `Task$startedAt` is "the Unix timestamp for the time when the task
/// started (transitioned from the `PENDING` state to the `RUNNING` state)", so a task carrying one
/// reached `RUNNING` however it was left afterwards.
fn reached_running(task: &Value) -> bool {
    !task["startedAt"].is_null()
}

/// Whether the stop of `task` is attributed to the probe its definition declares: the task or its
/// container reports the probe's own failing reading, or the reason the scheduler worded names the
/// container health checks.
fn attributed_to_the_probe(task: &Value, case: &str) -> bool {
    let reason = task["stoppedReason"].as_str().unwrap_or_default();
    task["healthStatus"].as_str() == Some(UNHEALTHY)
        || container_of(task, case)["healthStatus"].as_str() == Some(UNHEALTHY)
        || reason.to_lowercase().contains(HEALTH_CHECK_WORDS)
}

/// Create one Fargate service of `revision` in this row's cluster, with the breaker the row
/// configures.
async fn create_service(router: &MultiServiceRouter, row: &Row, network: &Network, revision: &str) {
    ecs_ok(
        router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": row.service,
            "taskDefinition": revision,
            "desiredCount": DESIRED,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": [network.subnets[0]],
                    "securityGroups": [network.task_group],
                    "assignPublicIp": "ENABLED",
                }
            },
            "deploymentConfiguration": { "deploymentCircuitBreaker": row.breaker.clone() },
        }),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_revisions_own_output_reaches_its_group_across_a_health_check_rollback() {
    let router = emulator();
    let network = seed_network(&router).await;
    let role_arn = execution_role(&router).await;
    ecs_ok(&router, "CreateCluster", json!({ "clusterName": CLUSTER })).await;

    let rows = rows();
    let mut healthy = Vec::new();
    let mut failing = Vec::new();
    for row in &rows {
        logs_ok(
            &router,
            row.case,
            "CreateLogGroup",
            &json!({ "logGroupName": row.log_group }),
        )
        .await;
        let first = marker(row, 1);
        let second = marker(row, 2);
        healthy.push(register_revision(&router, row, &role_arn, &first, PASSING_PROBE).await);
        failing.push(register_revision(&router, row, &role_arn, &second, FAILING_PROBE).await);
    }

    // Every service is created on the revision whose probe PASSES, with the breaker a client
    // protecting a deploy turns on. All of them first, so the spans the rows then wait out run
    // together rather than one row's rollout after another's.
    for (index, row) in rows.iter().enumerate() {
        create_service(&router, row, &network, &healthy[index]).await;
    }

    // Stage one: the first rollout converges — a PRIMARY deployment of the revision asked for,
    // reporting the steady state it reached, with its one task up and its probe passing — and
    // that container's own marker is readable from the stream its driver delivers to.
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let revision = healthy[index].clone();
        let for_poll = revision.clone();
        let service_view = poll_until(
            case,
            "the first rollout to complete with the task it wants running",
            || describe(&router, row.service, case),
            move |service_view| {
                let deployment = primary(service_view, case);
                string(&deployment, "taskDefinition", case) == for_poll
                    && string(&deployment, "rolloutState", case) == COMPLETED
                    && count(service_view, "runningCount", case) == DESIRED
            },
        )
        .await;
        assert_eq!(
            string(&service_view, "taskDefinition", case),
            revision,
            "case {case:?}: expected the service on the revision it was created with, got \
             {service_view}"
        );

        let for_poll = revision.clone();
        let reported = poll_until(
            case,
            "the first rollout's task to be running and healthy",
            || async { json!({ "tasks": tasks_of(&router, row.service, RUNNING).await }) },
            move |reported| {
                let tasks = list(reported, "tasks");
                tasks.len() == 1
                    && tasks.iter().all(|task| {
                        string(task, "taskDefinitionArn", case) == for_poll
                            && string(task, "lastStatus", case) == RUNNING
                            && string(task, "healthStatus", case) == HEALTHY
                    })
            },
        )
        .await;
        let task = list(&reported, "tasks")
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the converged task, got {reported}")
            });
        assert_eq!(
            string(&container_of(&task, case), "healthStatus", case),
            HEALTHY,
            "case {case:?}: expected the task's own container to report its passing probe, got \
             {task}"
        );
        let wanted = marker(row, 1);
        let delivered =
            delivered_lines(&router, case, row.log_group, &stream_of(row, &task), &wanted).await;
        assert!(
            delivered.iter().any(|message| message.contains(&wanted)),
            "case {case:?}: expected the converged container's own marker {wanted:?} in its \
             stream, got {delivered:?}"
        );
    }

    // Stage two: every service is moved onto the revision nothing can make healthy.
    for (index, row) in rows.iter().enumerate() {
        ecs_ok(
            &router,
            "UpdateService",
            json!({
                "cluster": CLUSTER,
                "service": row.service,
                "taskDefinition": failing[index],
            }),
        )
        .await;
    }

    // That rollout counts the tasks the scheduler stopped for failing their probes and the breaker
    // then rejects it. The rejection is read while the rejected rollout is still the one the
    // service reports, so every row is watched in ONE loop — each look re-reads only the rows not
    // seen rejected yet — rather than one row's wait after another's, which would spend one row's
    // rollback span waiting for the next row's first failure.
    let mut rejected: Vec<Option<Value>> = rows.iter().map(|_| None).collect();
    let deadline = Instant::now() + DEADLINE;
    loop {
        let mut pending: Vec<&str> = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            if rejected[index].is_some() {
                continue;
            }
            let service_view = describe(&router, row.service, row.case).await;
            match deployment_of(&service_view, &failing[index], row.case) {
                Some(rollout)
                    if string(&rollout, "rolloutState", row.case) == FAILED
                        && count(&rollout, "failedTasks", row.case) >= 1 =>
                {
                    rejected[index] = Some(rollout);
                }
                _ => pending.push(row.case),
            }
        }
        if pending.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "expected every rollout of a revision whose probe never passes to be counted failed \
             and rejected, still waiting on {pending:?}"
        );
        tokio::time::sleep(POLL).await;
    }
    for (index, row) in rows.iter().enumerate() {
        let rollout = rejected[index]
            .clone()
            .unwrap_or_else(|| panic!("case {:?}: the loop above settled every row", row.case));
        assert!(
            count(&rollout, "failedTasks", row.case) >= 1,
            "case {:?}: expected the rejected rollout to count the launches it lost, got {rollout}",
            row.case
        );
    }

    // Stage three: the breaker rolls each service back onto the revision that completed, and THAT
    // rollout converges too — the service's own taskDefinition moves back, the desired count is
    // untouched, and the tasks left running are the restored revision's, up and passing.
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let restored = healthy[index].clone();
        let rejected_revision = failing[index].clone();
        let for_poll = restored.clone();
        let service_view = poll_until(
            case,
            "the service to be rolled back onto the revision that completed, under a PRIMARY \
             deployment reporting the steady state it reached",
            || describe(&router, row.service, case),
            move |service_view| {
                let deployment = primary(service_view, case);
                string(service_view, "taskDefinition", case) == for_poll
                    && string(&deployment, "taskDefinition", case) == for_poll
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

        let for_poll = restored.clone();
        let reported = poll_until(
            case,
            "the restored revision's task to be running and healthy, with none of the rejected \
             revision's left running",
            || async { json!({ "tasks": tasks_of(&router, row.service, RUNNING).await }) },
            move |reported| {
                let tasks = list(reported, "tasks");
                tasks.len() == 1
                    && tasks.iter().all(|task| {
                        string(task, "taskDefinitionArn", case) == for_poll
                            && string(task, "lastStatus", case) == RUNNING
                            && string(task, "healthStatus", case) == HEALTHY
                    })
            },
        )
        .await;
        for task in list(&reported, "tasks") {
            assert_ne!(
                string(&task, "taskDefinitionArn", case),
                rejected_revision,
                "case {case:?}: expected no task of the rejected revision to be left running, got \
                 {task}"
            );
        }

        // The restored launch delivers its OWN marker, so the group tells a reader which revision
        // is running now as well as which one was rejected.
        let restored_task = list(&reported, "tasks")
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected the restored task, got {reported}"));
        let wanted = marker(row, 1);
        let delivered = delivered_lines(
            &router,
            case,
            row.log_group,
            &stream_of(row, &restored_task),
            &wanted,
        )
        .await;
        assert!(
            delivered.iter().any(|message| message.contains(&wanted)),
            "case {case:?}: expected the restored container's own marker {wanted:?} in its stream, \
             got {delivered:?}"
        );

        // And the attempts the rejected rollout made are all still accounted for: the row's
        // threshold is what decides how many a client sees, each attempt that was up is attributed
        // to the probe that rejected it, and the output of one of them is readable from the group
        // — which is how a client tells a rollout rejected for its probe from one rejected before
        // its containers ever ran.
        let attempts: Vec<Value> = tasks_of(&router, row.service, STOPPED)
            .await
            .into_iter()
            .filter(|task| string(task, "taskDefinitionArn", case) == rejected_revision)
            .collect();
        assert!(
            attempts.len() >= row.attempts_at_least,
            "case {case:?}: expected at least {} launches of the rejected revision attempted, got \
             {attempts:?}",
            row.attempts_at_least
        );
        let ran: Vec<Value> = attempts
            .iter()
            .filter(|task| reached_running(task))
            .cloned()
            .collect();
        assert!(
            !ran.is_empty(),
            "case {case:?}: expected a launch of the rejected revision to have reached {RUNNING}, \
             got {attempts:?}"
        );
        assert!(
            ran.iter().any(|task| attributed_to_the_probe(task, case)),
            "case {case:?}: expected a launch of the rejected revision to be attributed to its \
             probe — {UNHEALTHY} or a reason naming its container health checks — got {ran:?}"
        );
        let wanted = marker(row, 2);
        for task in &ran {
            let stream = stream_of(row, task);
            let delivered = delivered_lines(&router, case, row.log_group, &stream, &wanted).await;
            assert!(
                delivered.iter().any(|message| message.contains(&wanted)),
                "case {case:?}: expected the rejected revision's own marker {wanted:?} in the \
                 stream {stream:?} of a launch that ran, got {delivered:?}"
            );
        }
    }
}
