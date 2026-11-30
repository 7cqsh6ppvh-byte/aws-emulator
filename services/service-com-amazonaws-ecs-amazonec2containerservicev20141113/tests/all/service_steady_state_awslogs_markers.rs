// SPDX-License-Identifier: CC0-1.0

//! The whole of what a client waiting on `aws ecs wait services-stable` and then reading the
//! group its revision names observes, for a container whose program ends on a wait of a STATED
//! length and whose image comes from the public gallery this emulator serves.
//!
//! RULE under test, over the class rather than the one launch:
//!
//! > `Service$desiredCount` is "the desired number of instantiations of the task definition to
//! > keep running on the service" and `Service$runningCount` "the number of tasks in the cluster
//! > that are in the RUNNING state", so a `REPLICA` service whose deployment controller is the
//! > ECS one converges — off the clock, with no further call — on holding exactly that many tasks
//! > in `RUNNING` with `Service$pendingCount` ("the number of tasks in the cluster that are in
//! > the PENDING state") back to zero and the PRIMARY `Deployment$rolloutState` at `COMPLETED`,
//! > and it KEEPS that count. None of that is decided by the FORM of the program its essential
//! > container runs or by how long a wait that program ends on names: a container with nothing
//! > to do but wait is running for the seconds it named. Each line such a container writes
//! > before that wait is delivered by its `logConfiguration` ("the log configuration
//! > specification for the container") as one event of the stream
//! > `<awslogs-stream-prefix>/<container name>/<task id>` of the group that configuration names,
//! > and a container that writes nothing delivers no event while its service converges just the
//! > same.
//!
//! Sources: `smithy_query(query="operation",operation="CreateService,DescribeServices,ListTasks,
//! DescribeTasks")` for those members and the projections read back, and
//! `smithy_query(query="shape",shape="LogConfiguration")` for the driver and its options. POSIX
//! states what the wait means for the program ("the `sleep` utility shall suspend execution for
//! at least the integral number of seconds specified by the `time` operand").
//!
//! Why this suite is beside [`crate::service_container_log_delivery`], which pins the same
//! convergence-and-delivery rule for a container whose wait names NO end of its own, and beside
//! [`crate::service_container_stated_waits`], which pins the count a stated wait leaves a service
//! holding but reads no delivery: what a client actually runs is both halves at once — a marker
//! line written before a wait of a stated length — and nothing pinned that combination.
//!
//! The rows differ along what the rule generalises over: HOW MANY tasks the service wants (one,
//! two), the SECONDS the program's wait names (an hour, five minutes, ten minutes), HOW MANY
//! lines the container writes before it (one, two, none at all), the FORM the program is written
//! in (a shell program, the argument vector the image exec's), the gallery image TAG the revision
//! names, and whether the log configuration names the Region its group is in at all.
//!
//! Amazon ECS, IAM and CloudWatch Logs are mounted on ONE shared engine the way the production
//! router mounts them: the execution role and the managed policy in force on it are created
//! through IAM's own API, the group through CloudWatch Logs' own `CreateLogGroup`, and every
//! value asserted is read back through `DescribeServices`, `ListTasks`, `DescribeTasks` and
//! `GetLogEvents`. The stream naming is spelled out here rather than imported, so a wrong naming
//! in the implementation cannot make this suite pass. Every clock-owed move is POLLED for until
//! it holds; nothing here asserts on how long anything took.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    assert_absent, awsvpc_network_configuration, count, create_cluster, iam, list, logs, ok,
    poll_until, seed_awsvpc_subnets, string, ACCOUNT, SIGNED_REGION,
};

/// The cluster every row's service runs in.
const CLUSTER: &str = "steadystatelogs";

/// The one container of every revision below.
const CONTAINER: &str = "app";

/// The execution role every revision below names — "the task execution role that grants the
/// Amazon ECS container agent permission to make Amazon Web Services API calls on your behalf"
/// (`TaskDefinition$executionRoleArn`) — created through IAM's own API.
const EXECUTION_ROLE: &str = "ecsSteadyStateLogsExecutionRole";

/// The managed policy AWS publishes for a task execution role, which is how a console client and
/// AWS's own templates grant the calls the `awslogs` driver makes.
const TASK_EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy";

/// The service principal Amazon ECS assumes a task's roles as, and the action its trust policy
/// admits.
const ECS_TASKS_PRINCIPAL: &str = "ecs-tasks.amazonaws.com";
const ASSUME_ROLE: &str = "sts:AssumeRole";

/// `Task$lastStatus` / `Service` counters this suite names.
const RUNNING: &str = "RUNNING";

/// `Deployment$rolloutState` of a rollout that has reached the service's steady state, and the
/// `Deployment$status` of the rollout the service is currently on.
const COMPLETED: &str = "COMPLETED";
const PRIMARY: &str = "PRIMARY";

/// One row: the service the scheduler is given, the program its one essential container runs and
/// the lines that program writes before its wait.
struct Row {
    case: &'static str,
    /// The `desiredCount` the service is created with.
    desired: i64,
    /// `ContainerDefinition$image`: a tag of the one public gallery this emulator serves.
    image: &'static str,
    /// `ContainerDefinition$command`.
    command: &'static [&'static str],
    /// The lines the program writes before its wait, in order, each of which the `awslogs`
    /// driver delivers as one log event.
    delivered: &'static [&'static str],
    /// Whether the log configuration names the Region its group is in (`awslogs-region`).
    names_region: bool,
    service_name: &'static str,
    family: &'static str,
    log_group: &'static str,
    stream_prefix: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        // The reported shape: one task, one marker line, then an hour's wait.
        case: "one task whose shell program writes a marker and then waits an hour",
        desired: 1,
        image: "public.ecr.aws/docker/library/busybox:latest",
        command: &["sh", "-c", "echo steady-state-marker; sleep 3600"],
        delivered: &["steady-state-marker"],
        names_region: true,
        service_name: "marker-one",
        family: "steadystatelogs-one",
        log_group: "/emulator/ecs/steady-state-one",
        stream_prefix: "ecs",
    },
    Row {
        // Two tasks, two lines each, a shorter wait, and a configuration naming no Region: the
        // delivery then goes to the Region the task was launched in.
        case: "two tasks whose shell programs write two lines and then wait five minutes",
        desired: 2,
        image: "public.ecr.aws/docker/library/busybox:1.36",
        command: &["sh", "-c", "echo booting; echo ready; sleep 300"],
        delivered: &["booting", "ready"],
        names_region: false,
        service_name: "marker-two",
        family: "steadystatelogs-two",
        log_group: "/emulator/ecs/steady-state-two",
        stream_prefix: "svc",
    },
    Row {
        // The boundary: the wait as the WHOLE argument vector, so the container writes nothing
        // at all. The service converges just the same and no event is delivered.
        case: "one task whose whole program is a ten-minute wait, writing nothing",
        desired: 1,
        image: "public.ecr.aws/docker/library/busybox:latest",
        command: &["sleep", "600"],
        delivered: &[],
        names_region: true,
        service_name: "marker-three",
        family: "steadystatelogs-three",
        log_group: "/emulator/ecs/steady-state-three",
        stream_prefix: "worker",
    },
];

/// Amazon ECS, IAM — which holds the execution role Amazon ECS assumes before it launches a task
/// — and CloudWatch Logs, which a container's output is delivered to, over ONE shared engine,
/// holding the Amazon VPC subnets an `awsvpc` placement of this suite names.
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
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// Create the task execution role every revision below names, through IAM's OWN API: a trust
/// policy admitting the assume Amazon ECS reaches a task's roles by, and the managed policy AWS
/// publishes for such a role attached to it. Answers the role's ARN.
async fn create_execution_role(router: &MultiServiceRouter, case: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": ECS_TASKS_PRINCIPAL },
            "Action": ASSUME_ROLE,
        }],
    })
    .to_string();
    iam(
        router,
        "CreateRole",
        &[
            ("RoleName", EXECUTION_ROLE.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
        case,
    )
    .await;
    iam(
        router,
        "AttachRolePolicy",
        &[
            ("RoleName", EXECUTION_ROLE.to_string()),
            ("PolicyArn", TASK_EXECUTION_POLICY.to_string()),
        ],
        case,
    )
    .await;
    format!("arn:aws:iam::{ACCOUNT}:role/{EXECUTION_ROLE}")
}

/// Create one row's log group through CloudWatch Logs' OWN API, the way a client sets one up
/// before the workload that writes to it.
async fn create_log_group(router: &MultiServiceRouter, row: &Row) {
    let (status, body) = logs(
        router,
        "CreateLogGroup",
        json!({ "logGroupName": row.log_group }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: CreateLogGroup must answer 200, got {status} with {body}",
        row.case
    );
}

/// Register one row's FARGATE/`awsvpc` revision: one essential container running the row's
/// program and delivering its output through the `awslogs` driver to the row's group.
async fn register_definition(router: &MultiServiceRouter, row: &Row, execution_role: &str) {
    let mut options = json!({
        "awslogs-group": row.log_group,
        "awslogs-stream-prefix": row.stream_prefix,
    });
    if row.names_region {
        options["awslogs-region"] = json!(SIGNED_REGION);
    }
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": execution_role,
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": row.image,
                "essential": true,
                "command": row.command,
                "logConfiguration": { "logDriver": "awslogs", "options": options },
            }],
        }),
        row.case,
    )
    .await;
}

/// Create one row's service and assert the create itself keeps the count the caller asked for:
/// the convergence is owed by the CLOCK, not done by this call.
async fn create_service(router: &MultiServiceRouter, row: &Row) {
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
    let case = row.case;
    assert_eq!(
        count(&created["service"], "desiredCount", case),
        row.desired,
        "case {case:?}: the create must keep the count the caller asked for, got {created}"
    );
}

/// One row's service, as `DescribeServices` reports it.
async fn describe_service(router: &MultiServiceRouter, row: &Row) -> Value {
    let case = row.case;
    let described = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [row.service_name] }),
        case,
    )
    .await;
    assert!(
        list(&described, "failures", case).is_empty(),
        "case {case:?}: DescribeServices must report no failure, got {described}"
    );
    described["services"][0].clone()
}

/// Whether one reading of a service holds exactly the task set the row asked for.
fn holds_its_count(service: &Value, row: &Row) -> bool {
    service["runningCount"].as_i64() == Some(row.desired)
        && service["pendingCount"].as_i64() == Some(0)
}

/// Wait until one row's service holds the task set it was asked for with its rollout completed,
/// and answer the service as it is then reported.
async fn converged_service(router: &MultiServiceRouter, row: &Row) -> Value {
    let case = row.case;
    let service = poll_until(
        case,
        &format!(
            "runningCount {} with pendingCount 0 and a {COMPLETED} rollout",
            row.desired
        ),
        || describe_service(router, row),
        |service| {
            holds_its_count(service, row)
                && service["deployments"][0]["rolloutState"] == json!(COMPLETED)
        },
    )
    .await;
    let deployment = service["deployments"][0].clone();
    assert_eq!(
        string(&deployment, "status", case),
        PRIMARY,
        "case {case:?}: the rollout that completed is the primary deployment, got {deployment}"
    );
    assert_eq!(
        count(&deployment, "runningCount", case),
        row.desired,
        "case {case:?}: the completed rollout holds the tasks the service runs, got {deployment}"
    );
    service
}

/// The ARNs of one row's RUNNING tasks, waited for rather than read once: the counters
/// [`converged_service`] settled on are the service's own projection of the task records, so a
/// list still one scheduler pass behind them is a condition to look again on.
async fn running_task_arns(router: &MultiServiceRouter, row: &Row) -> Vec<String> {
    let case = row.case;
    let listed = poll_until(
        case,
        &format!("{} RUNNING task ARN(s) of the service", row.desired),
        || async {
            ok(
                router,
                "ListTasks",
                json!({
                    "cluster": CLUSTER,
                    "serviceName": row.service_name,
                    "desiredStatus": RUNNING,
                }),
                case,
            )
            .await
        },
        |listed| {
            listed["taskArns"].as_array().map(Vec::len)
                == Some(usize::try_from(row.desired).unwrap_or(0))
        },
    )
    .await;
    // Ordered, so the set this answers can be compared with a later reading of it rather than
    // only counted.
    let mut arns: Vec<String> = list(&listed, "taskArns", case)
        .iter()
        .filter_map(|arn| arn.as_str().map(str::to_string))
        .collect();
    arns.sort();
    let described = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": &arns }),
        case,
    )
    .await;
    let tasks = list(&described, "tasks", case);
    assert_eq!(
        tasks.len(),
        arns.len(),
        "case {case:?}: every listed task must be describable, got {described}"
    );
    for task in &tasks {
        assert_eq!(
            string(task, "lastStatus", case),
            RUNNING,
            "case {case:?}: a task counted as running reports {RUNNING}, got {task}"
        );
        assert_eq!(
            string(task, "group", case),
            format!("service:{}", row.service_name),
            "case {case:?}: the task the scheduler placed carries the service's own group, got \
             {task}"
        );
        for member in ["stopCode", "stoppedReason", "stoppedAt"] {
            assert_absent(task, member, case);
        }
    }
    arns
}

/// The stream one task's container delivers to, as the driver's own `awslogs-stream-prefix`
/// documentation names it: `<prefix>/<container name>/<task id>`. Spelled out here rather than
/// imported, so a wrong naming in the implementation cannot make this suite pass.
fn stream_of(row: &Row, task_arn: &str) -> String {
    let task_id = task_arn.rsplit('/').next().unwrap_or_default();
    format!("{}/{CONTAINER}/{task_id}", row.stream_prefix)
}

/// The messages one stream holds, oldest first. A stream nothing has been delivered to yet is
/// not there to read, which reads as no messages — what such a stream holds.
async fn delivered_lines(router: &MultiServiceRouter, row: &Row, stream: &str) -> Vec<String> {
    let (status, body) = logs(
        router,
        "GetLogEvents",
        json!({
            "logGroupName": row.log_group,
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

/// Everything one row's delivery owes: each line its container wrote before its wait, in order,
/// in the stream its configuration names — and nothing at all for a container that wrote none.
async fn assert_delivered(router: &MultiServiceRouter, row: &Row, task_arn: &str) {
    let case = row.case;
    let stream = stream_of(row, task_arn);
    let expected: Vec<String> = row.delivered.iter().map(|line| line.to_string()).collect();
    if expected.is_empty() {
        let lines = delivered_lines(router, row, &stream).await;
        assert!(
            lines.is_empty(),
            "case {case:?}: a container that writes nothing delivers no event to {stream}, got \
             {lines:?}"
        );
        return;
    }
    let read = poll_until(
        case,
        &format!("{} line(s) delivered to {stream}", expected.len()),
        || async { json!(delivered_lines(router, row, &stream).await) },
        |read| {
            read.as_array()
                .is_some_and(|lines| lines.len() >= expected.len())
        },
    )
    .await;
    let lines: Vec<String> = read
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|line| line.as_str().map(str::to_string))
        .collect();
    assert_eq!(
        lines, expected,
        "case {case:?}: expected {expected:?} in {stream}, got {lines:?}"
    );
}

/// RULE: a Fargate service converges on `runningCount == desiredCount` and KEEPS it however long
/// a wait its container's program ends on names, and each line that container wrote before the
/// wait is delivered into the `awslogs` group its revision names.
#[tokio::test]
async fn a_service_whose_containers_wait_converges_and_delivers_what_they_wrote() {
    let router = emulator();
    create_cluster(&router, CLUSTER, "the cluster every row's service runs in").await;
    let execution_role = create_execution_role(&router, "the task execution role").await;

    // Every row's service is created up front, so each row's clock-owed convergence runs beside
    // the others rather than one row's after another's.
    for row in ROWS {
        create_log_group(&router, row).await;
        register_definition(&router, row, &execution_role).await;
        create_service(&router, row).await;
    }

    let mut placed: Vec<Vec<String>> = Vec::new();
    for row in ROWS {
        converged_service(&router, row).await;
        let task_arns = running_task_arns(&router, row).await;
        for task_arn in &task_arns {
            assert_delivered(&router, row, task_arn).await;
        }
        placed.push(task_arns);
    }

    // The count is KEPT, not one instant that happened to look right: every reading above drove
    // the clock on, and a container whose wait had been read as work already done would have
    // exited and left the scheduler replacing its task.
    for (row, task_arns) in ROWS.iter().zip(&placed) {
        let case = row.case;
        let service = describe_service(&router, row).await;
        assert!(
            holds_its_count(&service, row),
            "case {case:?}: expected the service to still hold runningCount {} with pendingCount \
             0, got {service}",
            row.desired
        );
        let still = running_task_arns(&router, row).await;
        assert_eq!(
            &still, task_arns,
            "case {case:?}: expected the very tasks that came up to still be the running set, \
             got {still:?}"
        );
    }
}
