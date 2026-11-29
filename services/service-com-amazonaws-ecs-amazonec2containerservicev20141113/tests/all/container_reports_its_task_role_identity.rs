// SPDX-License-Identifier: CC0-1.0

//! The identity a container's own program reports, driven end to end through `RunTask`,
//! `DescribeTasks` and the stream the `awslogs` driver delivers to.
//!
//! RULE: the AWS CLI a container's session provides really makes the call its command line names,
//! signed as the TASK role — "the IAM role that grants containers in the task permission to call
//! Amazon Web Services APIs on your behalf" (`TaskDefinition$taskRoleArn`) — so
//! `aws sts get-caller-identity` ("returns details about the IAM user or role whose credentials
//! are used to call the operation") is answered that role's own assumed-role session and never the
//! task EXECUTION role's, the command exits with the status of the call
//! (`Container$exitCode` is "the exit code returned from the container"), and the document it
//! printed reaches the log group the container's `logConfiguration` names. A container whose task
//! resolves no task role holds no credential, so its CLI locates none and makes no call.
//!
//! Why it matters here: a container of an image whose own `ENTRYPOINT` is a program — the official
//! AWS CLI image is the everyday one — is given a `command` that names no program at all, so a
//! task definition carrying one is only ever carried out if the image's entry point is applied to
//! it; and the credential split a task definition states is observable from nowhere else than a
//! call the container itself makes.
//!
//! The rows differ along what the rule generalises over: where the program's argument vector comes
//! from (the image's own entry point with the command appended, an entry point the revision states
//! by hand, a shell program that BRANCHES on the call's status), the format the answer is printed
//! in, whether the line addresses a Region of its own, and whether the task resolves a task role
//! at all.
//!
//! Nothing here reaches into a state struct: the cluster, the revisions and the launches go
//! through the ECS front door, the roles and their policies through IAM's own `CreateRole` and
//! `PutRolePolicy`, and every value asserted is read back through `DescribeTasks` and
//! `GetLogEvents`. Every wait polls for its CONDITION until a generous deadline passes, so a
//! loaded host looks again instead of failing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    cluster_with_capacity, iam, list, logs, ok, present_count, string, ACCOUNT, SIGNED_REGION,
};

/// The cluster every launch below runs in.
const CLUSTER: &str = "identity";

/// The one container of every revision below.
const CONTAINER: &str = "app";

/// The image every container starts from: the official AWS CLI image, whose own entry point IS
/// the `aws` program, which is why a revision of it states a command naming no program.
const IMAGE: &str = "public.ecr.aws/aws-cli/aws-cli:2.36.44";

/// The log group every row delivers to, and the `awslogs-stream-prefix` its configuration names —
/// so its stream is `<prefix>/<container>/<task id>`.
const LOG_GROUP: &str = "/emulator/ecs/identity";
const STREAM_PREFIX: &str = "identity";

/// The task EXECUTION role every revision names, under which the `awslogs` driver creates the
/// stream and writes to it, and the SEPARATE task role whose session the program's own call is
/// signed with.
const EXECUTION_ROLE: &str = "identityExecutionRole";
const TASK_ROLE: &str = "identityTaskRole";

/// The service principal Amazon ECS assumes a task's roles as, and the action it performs to do
/// it.
const ECS_TASKS_PRINCIPAL: &str = "ecs-tasks.amazonaws.com";
const ASSUME_ROLE: &str = "sts:AssumeRole";

/// `Task$stopCode` of a task whose essential container ran and exited.
const ESSENTIAL_CONTAINER_EXITED: &str = "EssentialContainerExited";

/// What the CLI reports when it has no credential to sign with: "255 -- General error" with the
/// CLI's own sentence for one (`service_common::aws_s3_cli::NO_CREDENTIAL_LOCATED`).
const NO_CREDENTIAL_STATUS: i64 = 255;
const NO_CREDENTIAL_SENTENCE: &str = "Unable to locate credentials";

/// How often a poll re-reads the emulator, and how long it keeps looking. The deadline is
/// generous on purpose: it is only here so a run that never happens fails the test instead of
/// hanging it, and nothing below asserts on how long anything took.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLL_BUDGET: Duration = Duration::from_secs(120);

/// One row: the program a container runs, and what it therefore reports.
struct Row {
    case: &'static str,
    /// The family its revision is registered under.
    family: &'static str,
    /// Whether the revision names the task role — a revision naming none has containers that hold
    /// no credential.
    names_task_role: bool,
    /// The `entryPoint` the revision states, and `None` to leave it to the image's own.
    entry_point: Option<&'static [&'static str]>,
    /// The `command` the revision states.
    command: &'static [&'static str],
    /// The status the container exits with.
    exit_code: i64,
    /// Whether the identity the call reports is among what the container wrote.
    reports_identity: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the image's own entry point, with the command's words as its arguments",
        family: "identityentrypoint",
        names_task_role: true,
        entry_point: None,
        command: &["sts", "get-caller-identity"],
        exit_code: 0,
        reports_identity: true,
    },
    Row {
        case: "the entry point stated by hand, asking for the answer as tab-separated values",
        family: "identitystated",
        names_task_role: true,
        entry_point: Some(&["aws"]),
        command: &["sts", "get-caller-identity", "--output", "text"],
        exit_code: 0,
        reports_identity: true,
    },
    Row {
        case: "the line addressing a Region of its own",
        family: "identityregion",
        names_task_role: true,
        entry_point: None,
        command: &["sts", "get-caller-identity", "--region", SIGNED_REGION],
        exit_code: 0,
        reports_identity: true,
    },
    Row {
        case: "a shell program that branches on the status of the call",
        family: "identitybranch",
        names_task_role: true,
        entry_point: Some(&["sh", "-c"]),
        command: &["if aws sts get-caller-identity; then exit 7; else exit 8; fi"],
        exit_code: 7,
        reports_identity: true,
    },
    Row {
        case: "a revision naming no task role, whose container holds no credential",
        family: "identityroleless",
        names_task_role: false,
        entry_point: None,
        command: &["sts", "get-caller-identity"],
        exit_code: NO_CREDENTIAL_STATUS,
        reports_identity: false,
    },
];

/// A router carrying Amazon ECS and the services a container's program reaches through the CLI its
/// session provides, over ONE shared engine: IAM, which holds both roles; the token service, which
/// mints the session the program's call is signed with AND answers the call itself; and CloudWatch
/// Logs, which the container's output is delivered to.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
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
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// Create one role through IAM's OWN API, with a trust policy that lets Amazon ECS assume it and
/// `actions` as its one inline policy, and answer its ARN.
async fn create_role(
    router: &MultiServiceRouter,
    name: &str,
    actions: &[&str],
    case: &str,
) -> String {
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
            ("RoleName", name.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
        case,
    )
    .await;
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": "*" }],
    })
    .to_string();
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", name.to_string()),
            ("PolicyName", "inline".to_string()),
            ("PolicyDocument", document),
        ],
        case,
    )
    .await;
    format!("arn:aws:iam::{ACCOUNT}:role/{name}")
}

/// Register one revision of `row`'s family whose single essential container runs its program and
/// delivers its output through the `awslogs` driver.
async fn register(router: &MultiServiceRouter, row: &Row, execution_role: &str, task_role: &str) {
    let mut container = json!({
        "name": CONTAINER,
        "image": IMAGE,
        "memory": 128,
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
    let mut definition = json!({
        "family": row.family,
        "executionRoleArn": execution_role,
        "containerDefinitions": [container],
    });
    if row.names_task_role {
        definition["taskRoleArn"] = json!(task_role);
    }
    ok(router, "RegisterTaskDefinition", definition, row.case).await;
}

/// `RunTask` one task of `family`, and answer its ARN.
async fn run_task(router: &MultiServiceRouter, family: &str, case: &str) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({ "cluster": CLUSTER, "taskDefinition": family }),
        case,
    )
    .await;
    let tasks = list(&body, "tasks", case);
    let task = tasks
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected a task back, got {body}"));
    string(task, "taskArn", case)
}

/// Read one task again until its `lastStatus` is `STOPPED`, and answer it: a standalone task is
/// stopped once the essential container it was placed to run has exited, which is what makes that
/// container's program certainly over.
async fn stopped_task(router: &MultiServiceRouter, arn: &str, case: &str) -> Value {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let body = ok(
            router,
            "DescribeTasks",
            json!({ "cluster": CLUSTER, "tasks": [arn] }),
            case,
        )
        .await;
        let task = list(&body, "tasks", case)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected the task back, got {body}"));
        if string(&task, "lastStatus", case) == "STOPPED" {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the task to stop within the poll budget, got {task}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What the stream of the task `arn` holds, as one text — the lines the container wrote, in order,
/// read back through CloudWatch Logs' own `GetLogEvents`.
///
/// Polled until the stream holds something or the budget passes: the driver delivers a line as the
/// container writes it, so a read taken the instant the task stopped can be one event early.
async fn delivered_output(router: &MultiServiceRouter, arn: &str, case: &str) -> String {
    let task_id = arn.rsplit('/').next().unwrap_or_default();
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let (status, read) = logs(
            router,
            "GetLogEvents",
            json!({
                "logGroupName": LOG_GROUP,
                "logStreamName": format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}"),
                "startFromHead": true,
            }),
        )
        .await;
        let lines: Vec<String> = read["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|event| event["message"].as_str().map(str::to_string))
            .collect();
        if status == 200 && !lines.is_empty() {
            return lines.join("\n");
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the container's output in its stream within the poll \
             budget, got {status} with {read}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: the AWS CLI a container's session provides really makes the call its command line names —
/// whether the program's vector came from the image's own entry point, from one the revision
/// stated or from a shell program around it — reports the identity of the TASK role's session and
/// not the execution role's, exits with the status of that call, and writes its answer where the
/// container's log configuration sends it.
#[tokio::test]
async fn a_containers_program_reports_the_identity_of_its_task_role() {
    let case = "container identity";
    let router = emulator();
    cluster_with_capacity(&router, CLUSTER, case).await;
    let (status, created) = logs(
        &router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the log group to be created, got {status} with {created}"
    );
    let execution_role = create_role(
        &router,
        EXECUTION_ROLE,
        &["logs:CreateLogStream", "logs:PutLogEvents"],
        case,
    )
    .await;
    // "No permissions are required to perform this operation" (`GetCallerIdentity`), so the task
    // role carries no statement for the call its container makes: what it carries is what every
    // task role carries, and the point of it here is that it is a role of its OWN.
    let task_role = create_role(&router, TASK_ROLE, &["s3:GetObject"], case).await;

    // Every row's task is launched FIRST and polled afterwards: the runs happen in parallel in the
    // one emulator, so the suite waits for the longest of them rather than for their sum.
    let mut launched: Vec<(&Row, String)> = Vec::new();
    for row in ROWS {
        register(&router, row, &execution_role, &task_role).await;
        let arn = run_task(&router, row.family, row.case).await;
        launched.push((row, arn));
    }

    for (row, arn) in &launched {
        let case = row.case;
        let task = stopped_task(&router, arn, case).await;
        let container = list(&task, "containers", case)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected a container, got {task}"));
        let reported_code = present_count(&container, "exitCode", case);
        assert_eq!(
            reported_code,
            Some(row.exit_code),
            "case {case:?}: expected the program to run to its end and exit {:?}, got \
             {reported_code:?} in {task}",
            row.exit_code
        );
        assert_eq!(
            string(&task, "stopCode", case),
            ESSENTIAL_CONTAINER_EXITED,
            "case {case:?}: expected the stop of a task whose container ran and exited, got {task}"
        );

        // What the container WROTE, read back from the stream its log configuration names. The
        // session the call reports is the task role's, opened under the task's own id
        // (`arn:<partition>:sts::<account>:assumed-role/<role name>/<session name>`).
        let task_id = arn.rsplit('/').next().unwrap_or_default();
        let written = delivered_output(&router, arn, case).await;
        let task_role_session = format!("assumed-role/{TASK_ROLE}/{task_id}");
        let execution_role_session = format!("assumed-role/{EXECUTION_ROLE}/");
        match row.reports_identity {
            true => {
                assert!(
                    written.contains(&task_role_session),
                    "case {case:?}: expected the container to report the identity \
                     {task_role_session:?}, got {written:?}"
                );
                assert!(
                    written.contains(ACCOUNT),
                    "case {case:?}: expected the account the identity belongs to in what the \
                     container wrote, got {written:?}"
                );
            }
            false => {
                assert!(
                    !written.contains("assumed-role/"),
                    "case {case:?}: expected a container holding no credential to report no \
                     identity at all, got {written:?}"
                );
                assert!(
                    written.contains(NO_CREDENTIAL_SENTENCE),
                    "case {case:?}: expected the CLI's own account of a command it could not \
                     sign, got {written:?}"
                );
            }
        }
        assert!(
            !written.contains(&execution_role_session),
            "case {case:?}: expected the execution role's session NOWHERE in what the container \
             wrote, got {written:?}"
        );
    }
}
