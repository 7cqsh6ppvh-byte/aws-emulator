// SPDX-License-Identifier: CC0-1.0

//! A schedule whose target names an ECS CLUSTER is INVOKED: end to end over the real
//! `MultiServiceRouter`, with Amazon ECS and IAM mounted beside EventBridge Scheduler on
//! ONE engine — so the launch is asserted where a client observes it, in the tasks
//! `ListTasks` and `DescribeTasks` report for that cluster.
//!
//! RULE: `Target$EcsParameters` is "the templated target type for the Amazon ECS
//! `RunTask` API operation", so a schedule whose `Target.Arn` names a cluster invokes
//! that cluster by RUNNING the task those parameters describe — at each occurrence its
//! `ScheduleExpression` names, inside the window `FlexibleTimeWindow` allows, acting as
//! `Target.RoleArn` — and `Target.Input`, "the text, or well-formed JSON, passed to the
//! target", is the run's `overrides`. A `DISABLED` schedule launches nothing until an
//! update enables it.
//!
//! The rows span the class rather than one recorded case: they differ along the MEMBERS
//! the parameter block states (the bare block, a task count, a launch type and group, an
//! override document), along the FORM of the expression (a one-time instant, a rate), and
//! along the window and the state the schedule is written in.
//!
//! Nothing here waits for a fixed span: a test watches for the CONDITION it expects until
//! a generous deadline, and the one that expects NOTHING watches a second schedule whose
//! occurrence is LATER — once that one's task is there, the clock has run past the instant
//! the schedule under test named.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::schedule_invocation::{
    at_expression_body, given_execution_role_granting, seconds_from_now, POLL_INTERVAL, REGION,
};
use crate::wire_harness::{account_id, call_in};

/// How long a test watches for the launches it expects. Every schedule below names an
/// instant seconds ahead, except the recurring and flexible ones, whose second occurrence
/// and whose window are a minute wide — so this is room for those plus the clock's tick
/// and the call, and not a latency expectation of its own.
const PATIENCE: Duration = Duration::from_secs(110);

/// How far ahead a one-time schedule's occurrence is placed.
const OCCURRENCE_IN: u64 = 4;

/// How far ahead the SENTINEL schedule of a test that expects no launch is placed: later
/// than the schedule under test, so its own launch proves the clock has already performed
/// — or declined — the occurrence under test.
const SENTINEL_IN: u64 = 9;

/// The image every container definition below names, the one these suites pull from.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// The emulator: EventBridge Scheduler, Amazon ECS and IAM on ONE engine — the shape
/// `core/router/src/lib.rs` mounts them in.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_scheduler_awschronosservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// One awsJson1_1 call against Amazon ECS
/// (`AmazonEC2ContainerServiceV20141113.<Operation>`), in the Region every resource below
/// lives in.
async fn ecs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ecs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AmazonEC2ContainerServiceV20141113.{operation}"),
        )
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/ecs/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The same call, asserted to have been served.
async fn ecs_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = ecs(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ECS {operation} answered {status} {answered}"
    );
    answered
}

/// A cluster called `name` holding one container instance — capacity an `EC2` placement
/// needs — and its ARN, which is what a schedule's `Target.Arn` names.
async fn given_cluster(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = ecs_ok(router, case, "CreateCluster", &json!({ "clusterName": name })).await;
    let arn = created["cluster"]["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no clusterArn in {created}"))
        .to_string();
    // The identity document an agent presents to register the instance it runs on, which
    // is how capacity reaches a cluster.
    let identity = json!({
        "accountId": account_id(),
        "instanceId": format!("i-0{:015x}", name.len() + 1),
        "region": REGION,
        "instanceType": "m5.large",
        "availabilityZone": format!("{REGION}a"),
    })
    .to_string();
    ecs_ok(
        router,
        case,
        "RegisterContainerInstance",
        &json!({
            "cluster": name,
            "instanceIdentityDocument": identity,
            "instanceIdentityDocumentSignature": "ZXhhbXBsZQ".repeat(35),
            "totalResources": [
                { "name": "CPU", "type": "INTEGER", "integerValue": 4096 },
                { "name": "MEMORY", "type": "INTEGER", "integerValue": 8192 },
            ],
        }),
    )
    .await;
    arn
}

/// One revision of `family` carrying a single container called `container`, and its ARN —
/// what `EcsParameters.TaskDefinitionArn` names.
async fn given_task_definition(
    router: &MultiServiceRouter,
    case: &str,
    family: &str,
    container: &str,
) -> String {
    let registered = ecs_ok(
        router,
        case,
        "RegisterTaskDefinition",
        &json!({
            "family": family,
            "containerDefinitions": [{ "name": container, "image": IMAGE, "memory": 128 }],
        }),
    )
    .await;
    registered["taskDefinition"]["taskDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no taskDefinitionArn in {registered}"))
        .to_string()
}

/// A role EventBridge Scheduler may assume, granted `ecs:RunTask` on the task definition
/// `task_definition` names — the resource Amazon ECS publishes for that action — scoped by
/// the cluster condition key to `cluster`, which is the grant AWS documents for a
/// schedule's ECS target.
async fn given_run_task_role(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    task_definition: &str,
    cluster: &str,
) -> String {
    let arn = given_execution_role_granting(router, case, name, &[]).await;
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": "ecs:RunTask",
            "Resource": task_definition,
            "Condition": { "ArnEquals": { "ecs:cluster": cluster } },
        }],
    })
    .to_string();
    let (status, written) = crate::schedule_invocation::iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "run-the-task"),
            ("PolicyDocument", &policy),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRolePolicy answered {status}: {written}"
    );
    arn
}

/// Write one schedule called `name` whose target runs `parameters` in the cluster `cluster`
/// names, under `role`.
async fn given_schedule(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    body: Value,
) {
    let (status, created) = call_in(
        router,
        "POST",
        &format!("/schedules/{name}"),
        REGION,
        Some(body),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedule answered {status} {created}"
    );
}

/// The body of a one-time schedule `in_seconds` ahead, pointed at `cluster` with
/// `parameters` as its `EcsParameters`.
fn one_time(cluster: &str, role: &str, parameters: Value, in_seconds: u64) -> Value {
    json!({
        "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(in_seconds))),
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": "ENABLED",
        "Target": { "Arn": cluster, "RoleArn": role, "EcsParameters": parameters },
    })
}

/// The tasks `ListTasks` reports for `family` in `cluster`, in the order it reports them.
async fn tasks_of(router: &MultiServiceRouter, case: &str, cluster: &str, family: &str) -> Vec<String> {
    let listed = ecs_ok(
        router,
        case,
        "ListTasks",
        &json!({ "cluster": cluster, "family": family }),
    )
    .await;
    listed["taskArns"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|arn| arn.as_str().unwrap_or_default().to_string())
        .collect()
}

/// The tasks of `family` in `cluster` once there are at least `wanted` of them, or
/// whatever there is when [`PATIENCE`] runs out — so a test waits for the CONDITION
/// rather than for a span.
async fn tasks_once(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    family: &str,
    wanted: usize,
) -> Vec<String> {
    let began = Instant::now();
    loop {
        let held = tasks_of(router, case, cluster, family).await;
        if held.len() >= wanted || began.elapsed() >= PATIENCE {
            return held;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One task as `DescribeTasks` reports it, with the tags it carries — "if this field is
/// omitted, tags aren't included in the response" (`DescribeTasksRequest$include`), so the
/// read asks for them.
async fn described(router: &MultiServiceRouter, case: &str, cluster: &str, task: &str) -> Value {
    let read = ecs_ok(
        router,
        case,
        "DescribeTasks",
        &json!({ "cluster": cluster, "tasks": [task], "include": ["TAGS"] }),
    )
    .await;
    read["tasks"]
        .as_array()
        .and_then(|tasks| tasks.first())
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no task in {read}"))
}

/// One row of the launch table: the parameter block the target states, the `Input` it
/// hands over, how many tasks the occurrence places, and what the placed task reports.
struct Row {
    case: &'static str,
    /// The members of `EcsParameters` the row states beyond the task definition.
    parameters: fn() -> Value,
    /// `Target.Input`, for a row that states one.
    input: Option<&'static str>,
    /// How many tasks the one occurrence launches.
    tasks: usize,
    /// `(member pointer, expected value)` the launched task is read back for, where the
    /// row asserts more than the launch itself.
    reported: fn() -> Vec<(&'static str, Value)>,
}

const ROWS: &[Row] = &[
    Row {
        // The bare block: the one member `EcsParameters` requires, and nothing else.
        case: "the bare parameter block",
        parameters: || json!({}),
        input: None,
        tasks: 1,
        reported: Vec::new,
    },
    Row {
        // "The number of tasks to create based on `TaskDefinition`. The default is 1."
        case: "a task count of three",
        parameters: || json!({ "TaskCount": 3 }),
        input: None,
        tasks: 3,
        reported: Vec::new,
    },
    Row {
        // Members the run carries beyond the task: the launch type the placement is made
        // with and the group the task is associated with.
        case: "the launch type and the group the parameters state",
        parameters: || json!({ "LaunchType": "EC2", "Group": "nightly-reports" }),
        input: None,
        tasks: 1,
        reported: || vec![("/group", json!("nightly-reports"))],
    },
    Row {
        // `EcsParameters$Tags` is "the metadata that you apply to the task", a list of
        // string-to-string maps, and `RunTask$tags` is what carries it onto the task a
        // client then reads the tags of.
        case: "the tags the parameters apply to the task",
        parameters: || json!({ "Tags": [{ "key": "run-token", "value": "nightly-7" }] }),
        input: None,
        tasks: 1,
        reported: || {
            vec![(
                "/tags",
                json!([{ "key": "run-token", "value": "nightly-7" }]),
            )]
        },
    },
    Row {
        // The same tag written as the PAIR itself, which a string-to-string map is: one
        // tag either way, so the task carries the tag the parameters described.
        case: "a tag written as the pair itself",
        parameters: || json!({ "Tags": [{ "run-token": "nightly-8" }] }),
        input: None,
        tasks: 1,
        reported: || {
            vec![(
                "/tags",
                json!([{ "key": "run-token", "value": "nightly-8" }]),
            )]
        },
    },
    Row {
        // `Target.Input` is the run's own `overrides`, which is what carries a command
        // into the container the revision declares.
        case: "container overrides handed over as the Input",
        parameters: || json!({}),
        input: Some(r#"{"containerOverrides":[{"name":"reports","command":["echo","nightly"]}]}"#),
        tasks: 1,
        reported: || {
            vec![(
                "/overrides/containerOverrides",
                json!([{ "name": "reports", "command": ["echo", "nightly"] }]),
            )]
        },
    },
];

/// Every row: the occurrence runs the task the target's parameters describe, in the
/// cluster its ARN names, and the launched task carries what those parameters and the
/// `Input` stated.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cluster_target_runs_the_task_its_parameters_describe() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let emulator = emulator();
        let family = format!("reports{index}");
        let cluster = given_cluster(&emulator, case, &format!("batch{index}")).await;
        let task_definition =
            given_task_definition(&emulator, case, &family, "reports").await;
        let role = given_run_task_role(
            &emulator,
            case,
            &format!("runner{index}"),
            &task_definition,
            &cluster,
        )
        .await;
        let mut parameters = (row.parameters)();
        parameters["TaskDefinitionArn"] = json!(task_definition);
        let mut body = one_time(&cluster, &role, parameters.clone(), OCCURRENCE_IN);
        if let Some(input) = row.input {
            body["Target"]["Input"] = json!(input);
        }
        let name = format!("run{index}");
        given_schedule(&emulator, case, &name, body).await;
        // The parameters the run is made with are the ones the schedule HOLDS, so the
        // block is read back before the occurrence is waited for.
        let (status, read) = call_in(
            &emulator,
            "GET",
            &format!("/schedules/{name}?groupName=default"),
            REGION,
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetSchedule answered {status} {read}"
        );
        assert_eq!(
            read["Target"]["EcsParameters"], parameters,
            "case {case:?}: expected the EcsParameters block read back unchanged, got {read}"
        );

        let launched = tasks_once(&emulator, case, &cluster, &family, row.tasks).await;
        assert_eq!(
            launched.len(),
            row.tasks,
            "case {case:?}: expected {} task(s) launched by the schedule, got {launched:?}",
            row.tasks
        );
        for (member, expected) in (row.reported)() {
            let task = described(&emulator, case, &cluster, &launched[0]).await;
            let read = task.pointer(member).cloned().unwrap_or(Value::Null);
            assert_eq!(
                read, expected,
                "case {case:?}: expected {member} to be {expected}, got {read}"
            );
        }
    }
}

/// A RECURRING schedule runs a NEW task at each occurrence: a `rate(1 minute)` series
/// opens at the instant it is written and recurs a minute later, so the cluster holds two
/// tasks of the family rather than one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recurring_cluster_target_runs_a_task_at_each_occurrence() {
    let case = "a rate series launching a task at each occurrence";
    let emulator = emulator();
    let family = "recurring";
    let cluster = given_cluster(&emulator, case, "recurringbatch").await;
    let task_definition = given_task_definition(&emulator, case, family, "reports").await;
    let role =
        given_run_task_role(&emulator, case, "recurringrunner", &task_definition, &cluster).await;
    given_schedule(
        &emulator,
        case,
        "recurring",
        json!({
            "ScheduleExpression": "rate(1 minute)",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "State": "ENABLED",
            "Target": {
                "Arn": cluster,
                "RoleArn": role,
                "EcsParameters": { "TaskDefinitionArn": task_definition },
            },
        }),
    )
    .await;

    let launched = tasks_once(&emulator, case, &cluster, family, 2).await;
    assert!(
        launched.len() >= 2,
        "case {case:?}: expected a task at each occurrence of the series, got {launched:?}"
    );
}

/// A schedule inside a FLEXIBLE window runs its task once, at an instant inside the
/// window that opens at its occurrence.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flexible_window_cluster_target_runs_its_task_inside_the_window() {
    let case = "a one-time schedule with a flexible window";
    let emulator = emulator();
    let family = "flexible";
    let cluster = given_cluster(&emulator, case, "flexiblebatch").await;
    let task_definition = given_task_definition(&emulator, case, family, "reports").await;
    let role =
        given_run_task_role(&emulator, case, "flexiblerunner", &task_definition, &cluster).await;
    given_schedule(
        &emulator,
        case,
        "flexible",
        json!({
            "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(2))),
            "FlexibleTimeWindow": { "Mode": "FLEXIBLE", "MaximumWindowInMinutes": 1 },
            "State": "ENABLED",
            "Target": {
                "Arn": cluster,
                "RoleArn": role,
                "EcsParameters": { "TaskDefinitionArn": task_definition },
            },
        }),
    )
    .await;

    let launched = tasks_once(&emulator, case, &cluster, family, 1).await;
    assert_eq!(
        launched.len(),
        1,
        "case {case:?}: expected the one occurrence to launch one task, got {launched:?}"
    );
}

/// A DISABLED schedule runs nothing until an update enables it — and the clock is proven
/// to have run past the disabled schedule's own occurrence by a SENTINEL schedule whose
/// occurrence is later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disabled_cluster_target_runs_nothing_until_it_is_enabled() {
    let case = "a disabled schedule beside an enabled sentinel";
    let emulator = emulator();
    let (quiet_family, sentinel_family) = ("disabled", "sentinel");
    let cluster = given_cluster(&emulator, case, "disabledbatch").await;
    let quiet_definition = given_task_definition(&emulator, case, quiet_family, "reports").await;
    let sentinel_definition =
        given_task_definition(&emulator, case, sentinel_family, "reports").await;
    let quiet_role =
        given_run_task_role(&emulator, case, "disabledrunner", &quiet_definition, &cluster).await;
    let sentinel_role = given_run_task_role(
        &emulator,
        case,
        "sentinelrunner",
        &sentinel_definition,
        &cluster,
    )
    .await;
    let mut disabled = one_time(
        &cluster,
        &quiet_role,
        json!({ "TaskDefinitionArn": quiet_definition }),
        OCCURRENCE_IN,
    );
    disabled["State"] = json!("DISABLED");
    given_schedule(&emulator, case, "disabled", disabled).await;
    given_schedule(
        &emulator,
        case,
        "sentinel",
        one_time(
            &cluster,
            &sentinel_role,
            json!({ "TaskDefinitionArn": sentinel_definition }),
            SENTINEL_IN,
        ),
    )
    .await;

    let sentinel = tasks_once(&emulator, case, &cluster, sentinel_family, 1).await;
    assert_eq!(
        sentinel.len(),
        1,
        "case {case:?}: the sentinel schedule was never invoked, so nothing is known about \
         the disabled one: got {sentinel:?}"
    );
    let quiet = tasks_of(&emulator, case, &cluster, quiet_family).await;
    assert!(
        quiet.is_empty(),
        "case {case:?}: expected a disabled schedule to launch no task, got {quiet:?}"
    );

    // Enabled, the same schedule launches on its occurrences like any other: a `rate`
    // series opens at the instant the update writes it, so its first occurrence is that
    // instant.
    let (status, updated) = call_in(
        &emulator,
        "PUT",
        "/schedules/disabled",
        REGION,
        Some(json!({
            "ScheduleExpression": "rate(1 minute)",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "State": "ENABLED",
            "Target": {
                "Arn": cluster,
                "RoleArn": quiet_role,
                "EcsParameters": { "TaskDefinitionArn": quiet_definition },
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateSchedule answered {status} {updated}"
    );
    let launched = tasks_once(&emulator, case, &cluster, quiet_family, 1).await;
    assert_eq!(
        launched.len(),
        1,
        "case {case:?}: expected the enabled schedule to launch its task, got {launched:?}"
    );
}

/// A run the schedule's own permissions withhold launches NOTHING: a grant scoped by the
/// cluster condition key to ANOTHER cluster authorizes no run into this one, and the
/// sentinel proves the clock performed the occurrence all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_the_execution_role_withholds_launches_no_task() {
    let case = "a grant scoped to another cluster";
    let emulator = emulator();
    let (withheld_family, sentinel_family) = ("withheld", "allowed");
    let cluster = given_cluster(&emulator, case, "withheldbatch").await;
    let elsewhere = given_cluster(&emulator, case, "anotherbatch").await;
    let withheld_definition =
        given_task_definition(&emulator, case, withheld_family, "reports").await;
    let sentinel_definition =
        given_task_definition(&emulator, case, sentinel_family, "reports").await;
    // Granted on the right task definition, but only for runs into the OTHER cluster.
    let withheld_role = given_run_task_role(
        &emulator,
        case,
        "withheldrunner",
        &withheld_definition,
        &elsewhere,
    )
    .await;
    let sentinel_role = given_run_task_role(
        &emulator,
        case,
        "allowedrunner",
        &sentinel_definition,
        &cluster,
    )
    .await;
    given_schedule(
        &emulator,
        case,
        "withheld",
        one_time(
            &cluster,
            &withheld_role,
            json!({ "TaskDefinitionArn": withheld_definition }),
            OCCURRENCE_IN,
        ),
    )
    .await;
    given_schedule(
        &emulator,
        case,
        "allowed",
        one_time(
            &cluster,
            &sentinel_role,
            json!({ "TaskDefinitionArn": sentinel_definition }),
            SENTINEL_IN,
        ),
    )
    .await;

    let sentinel = tasks_once(&emulator, case, &cluster, sentinel_family, 1).await;
    assert_eq!(
        sentinel.len(),
        1,
        "case {case:?}: the granted schedule was never invoked, so nothing is known about \
         the withheld one: got {sentinel:?}"
    );
    let withheld = tasks_of(&emulator, case, &cluster, withheld_family).await;
    assert!(
        withheld.is_empty(),
        "case {case:?}: expected a run the role withholds to launch no task, got {withheld:?}"
    );
}
