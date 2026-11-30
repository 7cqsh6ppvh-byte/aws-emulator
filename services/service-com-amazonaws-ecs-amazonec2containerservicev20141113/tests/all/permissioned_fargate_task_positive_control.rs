// SPDX-License-Identifier: CC0-1.0

//! The POSITIVE CONTROL of a permission differential: a Fargate task whose roles Amazon ECS
//! can reach RUNS, and goes on running while its essential container's program does.
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > `Task$lastStatus` is "the last known status for the task", and a placed task is RUNNING
//! > exactly while its essential container's program is still there. `Task$stopCode` and
//! > `Task$stoppedReason` ("the reason that the task was stopped") describe a task that HAS
//! > stopped, and `Container$exitCode` ("the exit code returned from the container") is the
//! > status a program ENDED with, so a task whose program has not ended carries none of them;
//! > the one `ElasticNetworkInterface` an `awsvpc` task is allocated reports `ATTACHED` while
//! > that task runs, which is the status its own list of statuses gives an attachment that is
//! > in place. Naming roles the launch can resolve — a task role, an execution role, or both,
//! > each trusted to `ecs-tasks.amazonaws.com` and carrying the grants its work needs — takes
//! > nothing away from that: a correctly configured placement reaches RUNNING and stays there,
//! > which is what makes it DISTINGUISHABLE from the misconfigured one whose refusal
//! > `crate::run_task_execution_role_trust` pins.
//!
//! The rows differ along what the rule generalises over: WHICH roles the revision names (none,
//! an execution role alone, a task role alone, both), the grants the execution role carries
//! (including the log-group creation an `awslogs` delivery needs), HOW the program that is
//! still there is spelled (a finite wait as the container's own argument vector, a longer one
//! of the same spelling, a wait under a shell, a wait with no end of its own, a wait gone round
//! a loop) and HOW MANY tasks one `RunTask` places.
//!
//! What is this suite's own: the roles are REALLY THERE and really assumable, created through
//! IAM's own API — the sibling suites that pin a program staying up name no role at all, and
//! the suites that name a role are about the launch it FAILS. Nothing here reaches into a state
//! struct: every value asserted is read back through `DescribeTasks`, and every wait is a poll
//! for the CONDITION rather than for a span.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    assert_absent, awsvpc_network_configuration, container_of, create_cluster,
    emulator_with_ecr_and_iam, iam, list, ok, poll_until, string, ACCOUNT,
};

/// The cluster every row's task is placed into.
const CLUSTER: &str = "positivecontrol";

/// The one container name every revision below declares.
const CONTAINER: &str = "app";

/// The image its container starts from, held in the one public gallery these suites pull
/// through. Nothing is read off it: what runs is the program the revision states.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// The service principal a task's roles have to admit, and the action a trust policy has to
/// allow it.
const ECS_TASKS: &str = "ecs-tasks.amazonaws.com";
const ASSUME_ROLE: &str = "sts:AssumeRole";

/// How a task that is up reports itself: the status it reaches, the status it is wanted at, and
/// the status it is still in on a later read.
const RUNNING: &str = "RUNNING";

/// How a task that has settled the other way reports itself — named only so a poll for the
/// condition ends on it, and the assertion that follows reports the stop.
const STOPPED: &str = "STOPPED";

/// The `Attachment$type` of the interface an `awsvpc` task is allocated, and the
/// `Attachment$status` one that is in place reports — spelled out here rather than imported, so
/// a wrong constant in the implementation cannot make a test pass.
///
/// SOURCE: `smithy_query(query="shape",shape="Attachment")`, whose `status` doc lists
/// "`PRECREATED`, `CREATED`, `ATTACHING`, `ATTACHED`, `DETACHING`, `DETACHED`, `DELETED`, and
/// `FAILED`".
const ELASTIC_NETWORK_INTERFACE: &str = "ElasticNetworkInterface";
const ATTACHED: &str = "ATTACHED";

/// The two roles this suite holds in IAM, each trusted to this service.
const EXECUTION_ROLE: &str = "positive-control-execution";
const TASK_ROLE: &str = "positive-control-task";

/// One row: the revision it registers, the roles that revision names, the program its single
/// essential container runs, and how many tasks one call places of it.
struct Row {
    case: &'static str,
    family: &'static str,
    /// Whether the revision names the correctly trusted EXECUTION role
    /// (`TaskDefinition$executionRoleArn`).
    execution_role: bool,
    /// Whether it names the correctly trusted TASK role (`TaskDefinition$taskRoleArn`).
    task_role: bool,
    /// `ContainerDefinition$command`, a program that is still there while the task is read.
    command: &'static [&'static str],
    /// `RunTask$count`.
    count: i64,
    /// Whether this row is read AGAIN at the end of the suite, once every other row's start has
    /// run.
    ///
    /// A row whose wait names a length is one whose program really does end — the wait is spent
    /// (`state::wait_ceiling`) and the program then carries on to its own end — so only a row
    /// whose program outlasts the whole suite by a wide margin is asserted up on that second
    /// read. The row carrying the RECORDED wait is graded on the first read alone, where the
    /// rule it is a case of is exactly as observable.
    read_again: bool,
}

const ROWS: &[Row] = &[
    Row {
        // The recorded shape of the positive control: a finite wait as the container's own
        // argument vector, under a placement that names no role at all.
        case: "a finite wait as the container's own argument vector, naming no role",
        family: "controlnoroles",
        execution_role: false,
        task_role: false,
        command: &["sleep", "60"],
        count: 1,
        read_again: false,
    },
    Row {
        case: "a longer wait, the same spelling, under an execution role carrying the \
               log-group grants",
        family: "controlexecutionrole",
        execution_role: true,
        task_role: false,
        command: &["sleep", "3600"],
        count: 1,
        read_again: true,
    },
    Row {
        case: "a correctly trusted task role alone, with a wait that names no end of its own",
        family: "controltaskrole",
        execution_role: false,
        task_role: true,
        command: &["sleep", "infinity"],
        count: 1,
        read_again: true,
    },
    Row {
        case: "both roles correctly trusted, the wait written out under a shell",
        family: "controlbothroles",
        execution_role: true,
        task_role: true,
        command: &["sh", "-c", "sleep 1800"],
        count: 1,
        read_again: true,
    },
    Row {
        case: "both roles correctly trusted, two tasks placed by one call",
        family: "controltwotasks",
        execution_role: true,
        task_role: true,
        command: &["sh", "-c", "while true; do sleep 1; done"],
        count: 2,
        read_again: true,
    },
];

/// A trust policy admitting this service the assume, which is what makes a role one Amazon ECS
/// can reach.
fn trust_document() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": [ECS_TASKS] },
            "Action": [ASSUME_ROLE],
        }],
    })
    .to_string()
}

/// An inline permission document allowing `actions` on everything.
fn grant_document(actions: &[&str]) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": actions,
            "Resource": "*",
        }],
    })
    .to_string()
}

/// Create one role in IAM through its OWN API — the trust policy above, plus one inline
/// document granting `actions` — and answer the role's ARN.
async fn role(router: &MultiServiceRouter, name: &str, actions: &[&str], case: &str) -> String {
    iam(
        router,
        "CreateRole",
        &[
            ("RoleName", name.to_string()),
            ("AssumeRolePolicyDocument", trust_document()),
        ],
        case,
    )
    .await;
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", name.to_string()),
            ("PolicyName", "positive-control".to_string()),
            ("PolicyDocument", grant_document(actions)),
        ],
        case,
    )
    .await;
    format!("arn:aws:iam::{ACCOUNT}:role/{name}")
}

/// Register one row's revision and place its tasks, answering every placed task's ARN.
async fn place(
    router: &MultiServiceRouter,
    row: &Row,
    execution_role: &str,
    task_role: &str,
) -> Vec<String> {
    let case = row.case;
    let mut definition = json!({
        "family": row.family,
        "networkMode": "awsvpc",
        "requiresCompatibilities": ["FARGATE"],
        // The task size the reported placement asked for.
        "cpu": "256",
        "memory": "512",
        "containerDefinitions": [{
            "name": CONTAINER,
            "image": IMAGE,
            "essential": true,
            "command": row.command,
        }],
    });
    if row.execution_role {
        definition["executionRoleArn"] = json!(execution_role);
    }
    if row.task_role {
        definition["taskRoleArn"] = json!(task_role);
    }
    ok(router, "RegisterTaskDefinition", definition, case).await;

    // `AwsVpcConfiguration$assignPublicIp` ENABLED, which is how a placement into a public
    // subnet is given an address of its own.
    let mut network = awsvpc_network_configuration();
    network["awsvpcConfiguration"]["assignPublicIp"] = json!("ENABLED");
    let placed = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": row.family,
            "launchType": "FARGATE",
            "networkConfiguration": network,
            "count": row.count,
        }),
        case,
    )
    .await;
    assert!(
        list(&placed, "failures", case).is_empty(),
        "case {case:?}: a placement of correctly trusted roles reports no failure, got {placed}"
    );
    let tasks = list(&placed, "tasks", case);
    assert_eq!(
        tasks.len() as i64,
        row.count,
        "case {case:?}: expected {} task(s) placed, got {placed}",
        row.count
    );
    tasks
        .iter()
        .map(|task| string(task, "taskArn", case))
        .collect()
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

/// Everything the rule says of a task whose program is still there: it is RUNNING and wanted
/// RUNNING, it carries the instant it started, nothing is recorded about a stop of it, the
/// interface it was allocated is in place, and its container reports no exit status.
///
/// `when` names the phase the reading was taken in, so a failure says which read of the row
/// failed.
fn assert_up(task: &Value, row_case: &str, when: &str) {
    let case = format!("{row_case}, {when}");
    let case = case.as_str();
    assert_eq!(
        task["lastStatus"],
        json!(RUNNING),
        "case {case:?}: expected the task to be {RUNNING}, got {task}"
    );
    assert_eq!(
        task["desiredStatus"],
        json!(RUNNING),
        "case {case:?}: expected the task to be wanted {RUNNING}, got {task}"
    );
    // `Task$startedAt` is "the Unix timestamp for the time when the task started", so a task
    // that reached RUNNING carries one.
    assert!(
        task["startedAt"].is_number(),
        "case {case:?}: expected the instant the task started, got {task}"
    );
    for member in ["stopCode", "stoppedReason", "stoppedAt", "stoppingAt"] {
        assert_absent(task, member, case);
    }

    // The one interface an awsvpc task is allocated, in place while the task runs.
    let interfaces: Vec<Value> = list(task, "attachments", case)
        .into_iter()
        .filter(|attachment| attachment["type"] == json!(ELASTIC_NETWORK_INTERFACE))
        .collect();
    assert_eq!(
        interfaces.len(),
        1,
        "case {case:?}: expected one {ELASTIC_NETWORK_INTERFACE} attachment, got {task}"
    );
    assert_eq!(
        interfaces[0]["status"],
        json!(ATTACHED),
        "case {case:?}: expected the interface of a running task to be {ATTACHED}, got {task}"
    );

    let container = container_of(task, CONTAINER, case);
    assert_eq!(
        container["lastStatus"],
        json!(RUNNING),
        "case {case:?}: expected the container to be {RUNNING}, got {container}"
    );
    assert_absent(&container, "exitCode", case);
}

/// RULE: a placement whose roles Amazon ECS can reach, running a program that is still there,
/// reaches RUNNING with its interface attached and no exit status — and is still RUNNING on
/// every later read.
#[tokio::test]
async fn a_task_whose_roles_ecs_can_assume_reaches_running_and_stays_there() {
    let router = emulator_with_ecr_and_iam();
    create_cluster(&router, CLUSTER, "the cluster every row's task is placed into").await;

    // The execution role carries the grants Amazon ECS itself makes for a task: the image pull
    // and the log-group/stream creation an awslogs delivery needs — `logs:CreateLogGroup`
    // among them, which is the grant the reported negative half withholds.
    let execution_role = role(
        &router,
        EXECUTION_ROLE,
        &[
            "ecr:GetAuthorizationToken",
            "ecr:BatchGetImage",
            "ecr:GetDownloadUrlForLayer",
            "logs:CreateLogGroup",
            "logs:CreateLogStream",
            "logs:PutLogEvents",
        ],
        "the execution role every row that names one uses",
    )
    .await;
    // The task role is the one the containers themselves are given.
    let task_role = role(
        &router,
        TASK_ROLE,
        &["s3:GetObject"],
        "the task role every row that names one uses",
    )
    .await;

    // Every row's tasks are placed up front, so each row's own clock-owed start runs beside the
    // others rather than one row's after another's.
    let mut placed: Vec<(&Row, Vec<String>)> = Vec::new();
    for row in ROWS {
        placed.push((row, place(&router, row, &execution_role, &task_role).await));
    }

    for (row, task_arns) in &placed {
        let case = row.case;
        for task_arn in task_arns {
            let task = poll_until(
                case,
                &format!("the task to reach {RUNNING}"),
                || describe(&router, task_arn, case),
                // A task that STOPPED is settled too: the poll ends on it so the assertions
                // report the stop rather than timing out on it.
                |task| task["lastStatus"] == json!(RUNNING) || task["lastStatus"] == json!(STOPPED),
            )
            .await;
            assert_up(&task, case, "once its start has fallen due");
        }
    }

    // Read every task whose program outlasts the suite again, now that every other row's start
    // has run: a task held up by a program that is still there is still up, and the reads above
    // took nothing from it.
    for (row, task_arns) in placed.iter().filter(|(row, _)| row.read_again) {
        let case = row.case;
        for task_arn in task_arns {
            let task = describe(&router, task_arn, case).await;
            assert_up(&task, case, "on a later read");
        }
    }
}
