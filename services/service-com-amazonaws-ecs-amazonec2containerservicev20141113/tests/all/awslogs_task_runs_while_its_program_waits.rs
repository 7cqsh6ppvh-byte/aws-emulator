// SPDX-License-Identifier: CC0-1.0

//! A Fargate task whose essential container DELIVERS THROUGH `awslogs` under a task execution
//! role carrying the managed policy AWS publishes for one, and whose program is a WAIT: it is
//! reported `RUNNING` while that wait is outstanding, and only a program that really ended earns
//! a stop record.
//!
//! RULE under test, over the whole class rather than one launch:
//!
//! > `Task$lastStatus` is "the last known status for the task" and `Task$startedAt` "the Unix
//! > timestamp for the time when the task started", so a task whose essential container is still
//! > performing its program is `RUNNING`, wanted `RUNNING`, and carries that instant.
//! > `Task$stoppedReason` is "the reason that the task was stopped" and `Task$stopCode`
//! > classifies that stop, so each describes a task that HAS stopped and a task that has not
//! > carries neither; the `EssentialContainerExited` member of `TaskStopCode` states that "the
//! > task stopped because an essential container exited", so it is recorded only for a container
//! > whose program really ended, with the status that program ended with as its
//! > `Container$exitCode` ("the exit code returned from the container"). None of that is decided
//! > by HOW the container's output is carried: a `logConfiguration` says where the lines a
//! > container writes are delivered ("the log configuration specification for the container"),
//! > not when its program ends.
//!
//! Sources: `smithy_query(query="shape",shape="Task,Container,TaskStopCode")` for those members
//! and that stop code, and `smithy_query(query="operation",operation="RunTask,DescribeTasks")`
//! for the placement and the projection read back.
//!
//! The rows differ along what the rule generalises over: the SPELLING of the wait (a shell
//! program that is nothing but it, a wait after a line the container wrote, the wait as the whole
//! argument vector, the same wait as an entry point and its argument, a wait a loop goes round),
//! the SECONDS it names (a minute, two, five, ten — and no end of its own), whether the container
//! WROTE anything before it, and the BOUNDARY: a program that really ends, with a failing status
//! and with a successful one, which is the only thing that earns a stop record.
//!
//! Amazon ECS, IAM and CloudWatch Logs are mounted on ONE shared engine, the way the production
//! router mounts them: the execution role and the policy in force on it are created through IAM's
//! own API, the group through CloudWatch Logs' own `CreateLogGroup`, and what the container wrote
//! is read back through that service's own `GetLogEvents` — which is what says the program really
//! ran while the task reads `RUNNING`. Every clock-owed move is POLLED for until it holds; no
//! assertion is about how long anything took.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    assert_absent, awsvpc_network_configuration, create_cluster, iam, list, logs, ok, poll_until,
    present_count, seed_awsvpc_subnets, string, ACCOUNT, SIGNED_REGION,
};

/// The cluster every task below is placed in.
const CLUSTER: &str = "awslogswaits";

/// The one container of every revision below.
const CONTAINER: &str = "app";

/// The image the containers start from: a release of the one public gallery this emulator
/// serves, which any principal may pull.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The execution role every revision below names — "the task execution role that grants the
/// Amazon ECS container agent permission to make Amazon Web Services API calls on your behalf"
/// (`TaskDefinition$executionRoleArn`) — created through IAM's own API.
const EXECUTION_ROLE: &str = "ecsAwslogsWaitExecutionRole";

/// The managed policy AWS publishes for a task execution role, which is how a console client and
/// AWS's own templates grant the calls the `awslogs` driver makes. Attached through IAM's own
/// `AttachRolePolicy`, so what the driver is authorized by is the policy IAM really holds.
const TASK_EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy";

/// The service principal Amazon ECS assumes a task's roles as, and the action its trust policy
/// admits.
const ECS_TASKS_PRINCIPAL: &str = "ecs-tasks.amazonaws.com";
const ASSUME_ROLE: &str = "sts:AssumeRole";

/// The log group every container below delivers to, created through CloudWatch Logs' own API the
/// way a client sets one up.
const LOG_GROUP: &str = "/emulator/ecs/awslogs-waits";

/// The `awslogs-stream-prefix` the revisions configure, and so the first segment of every stream
/// name they deliver to.
const STREAM_PREFIX: &str = "ecs";

/// `Task$lastStatus` / `Container$lastStatus` members this suite names.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// `Attachment$status` of an interface that is in place — where an `awsvpc` task's own elastic
/// network interface settles while the task is up.
const ATTACHED: &str = "ATTACHED";

/// `Task$stopCode` of a task stopped because an essential container of it exited, and the
/// sentence Amazon ECS words that stop with. Spelled out here rather than imported from the
/// service crate, so a wrong constant in the implementation cannot make this suite pass.
const ESSENTIAL_CONTAINER_EXITED: &str = "EssentialContainerExited";
const ESSENTIAL_CONTAINER_EXITED_REASON: &str = "Essential container in task exited";

/// What a row's program does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// It waits for the seconds it NAMES: the task settles at `RUNNING` while that wait is
    /// outstanding. How long this emulator spends on seconds a request named is its own bounded
    /// reading of them (`state::wait_ceiling`), so a row like this is asserted up on the read
    /// its start settled at rather than again later — nothing here is about how long anything
    /// takes.
    Waits,
    /// It names NO end of its own — a wait nothing follows, a loop that goes round forever — so
    /// only something from outside the container ends it: the task is up on the read its start
    /// settled at and on every later read of this suite.
    WaitsWithNoEnd,
    /// It ends with this status, which is the one thing that earns a stop record.
    Exits(i64),
}

impl Ends {
    /// Whether the program of a row holds its container open rather than ending.
    fn is_waiting(self) -> bool {
        matches!(self, Ends::Waits | Ends::WaitsWithNoEnd)
    }
}

/// One row: the program its single essential container is given, the lines that program delivers
/// before anything else, and what it then does.
struct Row {
    case: &'static str,
    /// `ContainerDefinition$entryPoint`, which the runtime exec's before the command.
    entry_point: Option<&'static [&'static str]>,
    /// `ContainerDefinition$command`.
    command: &'static [&'static str],
    /// The lines the program writes before it waits or ends, in order, each of which the
    /// `awslogs` driver delivers as one log event.
    delivered: &'static [&'static str],
    ends: Ends,
}

const ROWS: &[Row] = &[
    Row {
        // The reported class: a shell program that is nothing but a wait of a minute, under a
        // role carrying the managed policy and delivering through `awslogs`.
        case: "a shell program that is nothing but a wait of a minute",
        entry_point: None,
        command: &["sh", "-c", "sleep 60"],
        delivered: &[],
        ends: Ends::Waits,
    },
    Row {
        // The wait stands after a step of its own, so the line is delivered while the task runs.
        case: "a wait of two minutes after a line the container wrote",
        entry_point: None,
        command: &["sh", "-c", "echo ready; sleep 120"],
        delivered: &["ready"],
        ends: Ends::Waits,
    },
    Row {
        case: "a wait of five minutes as the whole argument vector",
        entry_point: None,
        command: &["sleep", "300"],
        delivered: &[],
        ends: Ends::Waits,
    },
    Row {
        case: "a wait of ten minutes spelled as an entry point and its argument",
        entry_point: Some(&["sleep"]),
        command: &["600"],
        delivered: &[],
        ends: Ends::Waits,
    },
    Row {
        // A loop names no end of its own: whatever its body waits for, the program never
        // reaches a step after it.
        case: "a wait a loop goes round, after a line the container wrote",
        entry_point: None,
        command: &["sh", "-c", "echo looping; while true; do sleep 1; done"],
        delivered: &["looping"],
        ends: Ends::WaitsWithNoEnd,
    },
    Row {
        // A wait that names no end of its own: nothing in the program follows it.
        case: "a wait with no end of its own",
        entry_point: None,
        command: &["sh", "-c", "sleep infinity"],
        delivered: &[],
        ends: Ends::WaitsWithNoEnd,
    },
    Row {
        // The boundary: a program that really ends is the one case a stop record states.
        case: "a program that writes a line and ends with a failing status",
        entry_point: None,
        command: &["sh", "-c", "echo leaving; exit 5"],
        delivered: &["leaving"],
        ends: Ends::Exits(5),
    },
    Row {
        case: "a program that writes a line and ends successfully",
        entry_point: None,
        command: &["sh", "-c", "echo done"],
        delivered: &["done"],
        ends: Ends::Exits(0),
    },
];

/// Amazon ECS, IAM and CloudWatch Logs over ONE shared engine — the three services this launch
/// travels through — holding the Amazon VPC subnet an `awsvpc` placement of this suite names in
/// the account's records.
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

/// The stream one task's container delivers to, as the driver's own `awslogs-stream-prefix`
/// documentation names it: `<prefix>/<container name>/<task id>`.
fn stream_of(task_arn: &str) -> String {
    let task_id = task_arn.rsplit('/').next().unwrap_or_default();
    format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}")
}

/// The messages one stream holds, oldest first, and an empty list for a stream nothing has
/// delivered to yet.
async fn delivered_lines(router: &MultiServiceRouter, stream: &str) -> Vec<String> {
    let (_, body) = logs(
        router,
        "GetLogEvents",
        json!({
            "logGroupName": LOG_GROUP,
            "logStreamName": stream,
            "startFromHead": true,
        }),
    )
    .await;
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

/// Register one row's FARGATE/`awsvpc` revision — one essential container, the row's program, the
/// `awslogs` configuration and the execution role — and place one task of it. Answers the task's
/// ARN.
async fn place(
    router: &MultiServiceRouter,
    index: usize,
    row: &Row,
    execution_role: &str,
) -> String {
    let case = row.case;
    let family = format!("awslogswaits-{index}");
    let mut container = json!({
        "name": CONTAINER,
        "image": IMAGE,
        "essential": true,
        "command": row.command,
        "logConfiguration": {
            "logDriver": "awslogs",
            "options": {
                "awslogs-group": LOG_GROUP,
                "awslogs-region": SIGNED_REGION,
                "awslogs-stream-prefix": STREAM_PREFIX,
            },
        },
    });
    if let Some(entry_point) = row.entry_point {
        container["entryPoint"] = json!(entry_point);
    }
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": &family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": execution_role,
            "containerDefinitions": [container],
        }),
        case,
    )
    .await;
    let placed = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": &family,
            "launchType": "FARGATE",
            "count": 1,
            "networkConfiguration": awsvpc_network_configuration(),
        }),
        case,
    )
    .await;
    let tasks = list(&placed, "tasks", case);
    assert_eq!(
        tasks.len(),
        1,
        "case {case:?}: expected RunTask to place one task, got {placed}"
    );
    assert!(
        list(&placed, "failures", case).is_empty(),
        "case {case:?}: expected the placement to report no failure, got {placed}"
    );
    string(&tasks[0], "taskArn", case)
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

/// The one container of a described task.
fn only_container(task: &Value, case: &str) -> Value {
    let containers = list(task, "containers", case);
    assert_eq!(
        containers.len(),
        1,
        "case {case:?}: expected the one container the revision declares, got {task}"
    );
    containers[0].clone()
}

/// Everything the rule says of a task whose program has not ended: it is up, it records when it
/// started, the interface it was allocated is in place, its container reports no exit status, and
/// nothing about a stop of it is reported.
///
/// `when` names the phase the reading was taken in, so a failure says which read of the row
/// failed.
fn assert_up(task: &Value, row_case: &str, when: &str) {
    let case = format!("{row_case}, {when}");
    let case = case.as_str();
    assert_eq!(
        string(task, "lastStatus", case),
        RUNNING,
        "case {case:?}: expected the task to be {RUNNING}, got {task}"
    );
    assert_eq!(
        string(task, "desiredStatus", case),
        RUNNING,
        "case {case:?}: expected the task to be wanted {RUNNING}, got {task}"
    );
    assert!(
        task["startedAt"].as_f64().is_some(),
        "case {case:?}: expected the instant the task started at, got {task}"
    );
    for member in ["stopCode", "stoppedReason", "stoppedAt", "stoppingAt"] {
        assert_absent(task, member, case);
    }
    let attachments = list(task, "attachments", case);
    assert_eq!(
        attachments.len(),
        1,
        "case {case:?}: expected the one interface an awsvpc task is allocated, got {task}"
    );
    assert_eq!(
        string(&attachments[0], "status", case),
        ATTACHED,
        "case {case:?}: expected the task's interface to be in place, got {task}"
    );
    let container = only_container(task, case);
    assert_eq!(
        string(&container, "lastStatus", case),
        RUNNING,
        "case {case:?}: expected the container to be {RUNNING}, got {container}"
    );
    assert_absent(&container, "exitCode", case);
}

/// The lines `row` writes, read back from the group its configuration names until every one of
/// them has arrived.
async fn assert_delivered(router: &MultiServiceRouter, task_arn: &str, row: &Row) {
    let case = row.case;
    let expected: Vec<String> = row.delivered.iter().map(|line| line.to_string()).collect();
    if expected.is_empty() {
        return;
    }
    let stream = stream_of(task_arn);
    let read = poll_until(
        case,
        &format!("{} line(s) delivered to {stream}", expected.len()),
        || async { json!(delivered_lines(router, &stream).await) },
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

/// RULE: a Fargate task delivering through `awslogs` under a task execution role is `RUNNING`
/// while its essential container's program waits, and only a program that really ended earns
/// `EssentialContainerExited` with that program's own exit status.
#[tokio::test]
async fn an_awslogs_task_runs_while_its_essential_containers_program_waits() {
    let router = emulator();
    create_cluster(&router, CLUSTER, "the cluster every row's task is placed into").await;
    let execution_role = create_execution_role(&router, "the task execution role").await;
    let (status, created) = logs(
        &router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateLogGroup must answer 200, got {status} with {created}"
    );

    // Every row's task is placed up front, so each row's clock-owed start runs beside the others
    // rather than one row's after another's.
    let mut placed: Vec<String> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        placed.push(place(&router, index, row, &execution_role).await);
    }

    // The rows whose program waits: each task settles at RUNNING with no stop recorded against
    // it, and what its container wrote before the wait is already delivered.
    for (row, task_arn) in ROWS.iter().zip(&placed) {
        if !row.ends.is_waiting() {
            continue;
        }
        let case = row.case;
        let task = poll_until(
            case,
            &format!("the task to reach {RUNNING}"),
            || describe(&router, task_arn, case),
            // A task that STOPPED is settled too: the poll ends on it so the assertion below
            // reports the stop rather than timing out on it.
            |task| task["lastStatus"] == json!(RUNNING) || task["lastStatus"] == json!(STOPPED),
        )
        .await;
        assert_up(&task, case, "once its start has fallen due");
        assert_delivered(&router, task_arn, row).await;
    }

    // The boundary rows: a program that really ended is what a stop record states, carrying the
    // status that program ended with and the lines it wrote on its way out.
    for (row, task_arn) in ROWS.iter().zip(&placed) {
        let Ends::Exits(expected) = row.ends else {
            continue;
        };
        let case = row.case;
        let task = poll_until(
            case,
            "the task to stop on the status its program ended with",
            || describe(&router, task_arn, case),
            |task| task["lastStatus"] == json!(STOPPED),
        )
        .await;
        assert_eq!(
            string(&task, "stopCode", case),
            ESSENTIAL_CONTAINER_EXITED,
            "case {case:?}: expected the stop its essential container's exit earns, got {task}"
        );
        assert_eq!(
            string(&task, "stoppedReason", case),
            ESSENTIAL_CONTAINER_EXITED_REASON,
            "case {case:?}: expected the sentence Amazon ECS words that stop with, got {task}"
        );
        let container = only_container(&task, case);
        assert_eq!(
            present_count(&container, "exitCode", case),
            Some(expected),
            "case {case:?}: expected the status the container's own program ended with, got \
             {container}"
        );
        assert_delivered(&router, task_arn, row).await;
    }

    // Read the rows whose program names NO END of its own again, now that the rows whose
    // programs ended have stopped and every clock pass those reads drove has run: only something
    // from outside such a container ends it, so it is still up and nothing those reads did took
    // it down. A row whose wait names a length is left out of this pass on purpose: how much wall
    // clock this emulator spends on seconds a request named is its own bounded reading of them,
    // so a later read of one of those is a statement about the clock rather than about the rule.
    for (row, task_arn) in ROWS.iter().zip(&placed) {
        if row.ends != Ends::WaitsWithNoEnd {
            continue;
        }
        assert_up(
            &describe(&router, task_arn, row.case).await,
            row.case,
            "on a later read",
        );
    }
}
