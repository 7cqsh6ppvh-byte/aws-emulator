// SPDX-License-Identifier: CC0-1.0

//! A container program that factors its work into a SHELL FUNCTION really runs that work.
//!
//! RULE: a container's `command` is the argument vector its image runs — "the command that's
//! passed to the container" — so when that vector hands a program to a shell, every form of
//! the shell language is performed, a FUNCTION DEFINITION included: POSIX states that "a
//! function is a user-defined name that is used as a simple command to call a compound
//! command with new positional parameters", and that "when the function is named as a simple
//! command, the commands in the compound command shall be executed". A program whose only
//! publishing command sits inside such a function therefore makes that call on every call of
//! the function — the definition binds the name, the call runs the body with the call's own
//! `$1`, `$2` and `$#`, `return` ends the call with the status it names, and the positional
//! parameters around the call are the caller's again when it ends.
//!
//! Why it matters: a workload written the way real workloads are — one helper function
//! wrapping the metric publication, called from a loop or from several branches — reaches
//! `RUNNING`, reports no error and would publish NOTHING at all if the definition were a form
//! the session declined, so every observation built on it (a metric series, an alarm over it)
//! would be silently empty while the control plane looked healthy.
//!
//! The rows differ along what the rule generalises over: how the call's arguments reach the
//! body (none, `$1`/`$2`, `$#`), where the call stands (top level, inside a `for` loop,
//! inside another function's body), whether the body leaves early with `return` — and whether
//! that `return`'s operand is a number at all — and whether the name was defined once or
//! redefined. What each row's function really DID is read back from CloudWatch's own
//! `GetMetricStatistics` — the datapoints the body's `aws cloudwatch put-metric-data` left —
//! and from the lines the `awslogs` driver delivered.
//!
//! Member and doc source: `smithy_query(query="shape", shape="ContainerDefinition")` for
//! `command`/`entryPoint`/`logConfiguration`, `smithy_query(query="shape",
//! shape="TaskDefinition")` for `taskRoleArn`, and `smithy_query(query="operation",
//! operation="GetMetricStatistics")` for the read of the series.
//!
//! Every wait polls for its CONDITION until a generous deadline passes; nothing here asserts
//! how long anything took.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    cloudwatch, cluster_with_capacity, iam, list, logs, ok, present_count, string, ACCOUNT,
    SIGNED_REGION,
};

/// The cluster every launch below runs in.
const CLUSTER: &str = "functions";

/// The one container of every revision below.
const CONTAINER: &str = "publisher";

/// The image every container starts from: the official AWS CLI image, which is what a workload
/// whose program is a sequence of `aws` commands is routinely built on. Its own entry point is
/// that program, so every revision states the `entryPoint` the shell program it runs needs.
const IMAGE: &str = "public.ecr.aws/aws-cli/aws-cli:2.36.44";

/// The log group every row delivers to, and the `awslogs-stream-prefix` its configuration
/// names — so its stream is `<prefix>/<container>/<task id>`.
const LOG_GROUP: &str = "/emulator/ecs/functions";
const STREAM_PREFIX: &str = "publisher";

/// The execution role the revisions name, under which the `awslogs` driver creates the stream,
/// and the task role whose session the programs' calls are signed with.
const EXECUTION_ROLE: &str = "functionExecutionRole";
const TASK_ROLE: &str = "functionTaskRole";

/// The service principal Amazon ECS assumes a task's roles as, and the action it performs to
/// do it.
const ECS_TASKS_PRINCIPAL: &str = "ecs-tasks.amazonaws.com";
const ASSUME_ROLE: &str = "sts:AssumeRole";

/// The metric every row's function publishes, and the dimension naming which component of the
/// pipeline one reading covers.
const METRIC: &str = "Time";
const OPERATION_DIMENSION: &str = "Operation";

/// `Task$stopCode` of a task whose essential container exited.
const ESSENTIAL_CONTAINER_EXITED: &str = "EssentialContainerExited";

/// How often a poll re-reads the emulator, and how long it keeps looking. The deadline is
/// generous on purpose: it is here only so a publish that never happens fails the test instead
/// of hanging it.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLL_BUDGET: Duration = Duration::from_secs(120);

/// The period a metric read aggregates into, and the span it reads around the publish — both
/// generous, so a read is never a race with the clock.
const PERIOD_SECS: i64 = 60;
const WINDOW_SECS: i64 = 300;

/// One row: the program one container runs, what its functions publish, and what it reports.
struct Row {
    case: &'static str,
    /// The family its revision is registered under.
    family: &'static str,
    /// The namespace it publishes into, so each row's read is about its own task alone.
    namespace: &'static str,
    /// The program its container runs, which is handed to a shell.
    program: &'static str,
    /// The observations it leaves, as `(the component the Operation dimension names, how many)`.
    published: &'static [(&'static str, f64)],
    /// The `NAME=<value>` lines its program reports, each of which must be among the delivered
    /// lines.
    reported: &'static [&'static str],
    /// A line no run of it may deliver, for a row about a body that must NOT have run.
    withheld: Option<&'static str>,
    /// The status the program ends with.
    exit_code: i64,
}

const ROWS: &[Row] = &[
    Row {
        case: "a function wrapping the publish, called once",
        family: "functiononce",
        namespace: "flint/function/once",
        program: "put() { aws cloudwatch put-metric-data --namespace flint/function/once \
                  --metric-name Time --value 1200 --unit Milliseconds \
                  --dimensions Operation=ProcessFrame; }; \
                  put; echo \"STATUS=$?\"; exit 11",
        published: &[("ProcessFrame", 1.0)],
        reported: &["STATUS=0"],
        withheld: None,
        exit_code: 11,
    },
    Row {
        case: "a function taking the call's arguments, called once per component from a loop",
        family: "functionloop",
        namespace: "flint/function/loop",
        program: "put() { aws cloudwatch put-metric-data --namespace flint/function/loop \
                  --metric-name Time --value $2 --unit Milliseconds \
                  --dimensions Operation=$1; echo \"PUT=$1/$#\"; }; \
                  for COMPONENT in FrameQuartzLag HLSStartLag; do put $COMPONENT 19500; done; \
                  echo \"AFTER=$#\"; exit 12",
        published: &[("FrameQuartzLag", 1.0), ("HLSStartLag", 1.0)],
        reported: &["PUT=FrameQuartzLag/2", "PUT=HLSStartLag/2", "AFTER=0"],
        withheld: None,
        exit_code: 12,
    },
    Row {
        case: "a body that leaves early with return, so the publish after it does not run",
        family: "functionreturn",
        namespace: "flint/function/return",
        program: "emit() { if [ \"$1\" = skip ]; then echo \"SKIPPING=$1\"; return 3; fi; \
                  aws cloudwatch put-metric-data --namespace flint/function/return \
                  --metric-name Time --value 900 --unit Milliseconds \
                  --dimensions Operation=MotionDetection; echo \"EMITTED=$1\"; }; \
                  emit skip; echo \"SKIPPED=$?\"; emit publish; echo \"PUBLISHED=$?\"; exit 13",
        published: &[("MotionDetection", 1.0)],
        reported: &["SKIPPING=skip", "SKIPPED=3", "EMITTED=publish", "PUBLISHED=0"],
        withheld: None,
        exit_code: 13,
    },
    Row {
        case: "a function called from another function's body, each with its own arguments",
        family: "functionnested",
        namespace: "flint/function/nested",
        program: "inner() { aws cloudwatch put-metric-data --namespace flint/function/nested \
                  --metric-name Time --value $1 --unit Milliseconds \
                  --dimensions Operation=InternalPipelineTime; echo \"INNER=$1/$#\"; }; \
                  outer() { inner 450; echo \"OUTER=$1/$#\"; }; \
                  outer deep extra; exit 14",
        published: &[("InternalPipelineTime", 1.0)],
        reported: &["INNER=450/1", "OUTER=deep/2"],
        withheld: None,
        exit_code: 14,
    },
    Row {
        case: "a name defined twice, where the later definition is what the call runs",
        family: "functionredefined",
        namespace: "flint/function/redefined",
        program: "put() { echo FIRST; }; \
                  put() { aws cloudwatch put-metric-data --namespace flint/function/redefined \
                  --metric-name Time --value 2400 --unit Milliseconds \
                  --dimensions Operation=HLSStartLag; echo SECOND; }; \
                  put; exit 15",
        published: &[("HLSStartLag", 1.0)],
        reported: &["SECOND"],
        withheld: Some("FIRST"),
        exit_code: 15,
    },
    Row {
        // `return` with an operand that is not a number is the shell's own usage failure — "if n
        // is not a number, an error message is printed and the return status is 2" — and the
        // call still ends, so the program goes on from it.
        case: "a return whose operand is not a number, which ends the call with the usage status",
        family: "functionreturnusage",
        namespace: "flint/function/returnusage",
        program: "emit() { return oops; echo UNREACHED; }; \
                  emit; echo \"STATUS=$?\"; exit 16",
        published: &[],
        reported: &["STATUS=2"],
        withheld: Some("UNREACHED"),
        exit_code: 16,
    },
];

/// A router carrying Amazon ECS and the services a container's program reaches through the CLI
/// its session provides, over ONE shared engine: IAM and the token service, which hold the task
/// role and mint the session its calls are signed with; CloudWatch, which the readings are
/// published to; and CloudWatch Logs, which the container's output is delivered to.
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
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// Create one role through IAM's OWN API, with a trust policy that lets Amazon ECS assume it
/// and `actions` as its one inline policy, and answer its ARN.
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

/// Register one revision of `row`'s family whose single essential container runs its program
/// through a shell and delivers its output through the `awslogs` driver.
async fn register(router: &MultiServiceRouter, row: &Row, execution_role: &str, task_role: &str) {
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "executionRoleArn": execution_role,
            "taskRoleArn": task_role,
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "memory": 128,
                "essential": true,
                "entryPoint": ["sh", "-c"],
                "command": [row.program],
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": {
                        "awslogs-group": LOG_GROUP,
                        "awslogs-region": SIGNED_REGION,
                        "awslogs-stream-prefix": STREAM_PREFIX,
                    },
                },
            }],
        }),
        row.case,
    )
    .await;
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
/// stopped once the essential container it was placed to run has exited, which is what makes
/// that container's program certainly over.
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

/// The events the stream of the task `arn` holds, in order.
async fn delivered_lines(router: &MultiServiceRouter, arn: &str) -> Vec<String> {
    let task_id = arn.rsplit('/').next().unwrap_or_default();
    let (status, body) = logs(
        router,
        "GetLogEvents",
        json!({
            "logGroupName": LOG_GROUP,
            "logStreamName": format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}"),
            "startFromHead": true,
        }),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    body["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(str::to_string))
        .collect()
}

/// How many readings the metric holds under `Operation=<component>` of `namespace`, as a client
/// reads them: every datapoint's `SampleCount`, summed over the window around `at`.
async fn published_samples(
    router: &MultiServiceRouter,
    namespace: &str,
    component: &str,
    at: i64,
) -> f64 {
    let read = cloudwatch(
        router,
        "GetMetricStatistics",
        json!({
            "Namespace": namespace,
            "MetricName": METRIC,
            "Dimensions": [{ "Name": OPERATION_DIMENSION, "Value": component }],
            "StartTime": at - WINDOW_SECS,
            "EndTime": at + WINDOW_SECS,
            "Period": PERIOD_SECS,
            "Statistics": ["SampleCount", "Average"],
        }),
    )
    .await;
    read["Datapoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|point| point["SampleCount"].as_f64())
        .sum()
}

/// RULE: a program's function definition binds the name, and a call of it runs the body with
/// the call's own positional parameters — so the `aws cloudwatch put-metric-data` inside the
/// body is really made, and `return` ends the call with the status it names.
#[tokio::test]
async fn a_program_that_defines_a_function_runs_the_commands_in_its_body() {
    let case = "container program functions";
    let router = emulator();
    cluster_with_capacity(&router, CLUSTER, case).await;
    let (status, body) = logs(
        &router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateLogGroup to answer 200, got {status} with {body}"
    );
    let execution_role = create_role(
        &router,
        EXECUTION_ROLE,
        &["logs:CreateLogStream", "logs:PutLogEvents"],
        case,
    )
    .await;
    let task_role = create_role(&router, TASK_ROLE, &["cloudwatch:PutMetricData"], case).await;

    // The instant the reads below ask around, taken once so every row's window is the same.
    let at = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is past the epoch")
            .as_secs(),
    )
    .expect("the epoch seconds fit");

    // Every row's task is launched FIRST and polled afterwards: the runs happen in parallel in
    // the one emulator, so the suite waits for the longest of them rather than for their sum.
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
            "case {case:?}: expected the stop of a task whose container ran and exited, got \
             {task}"
        );

        let lines = delivered_lines(&router, arn).await;
        for expected in row.reported {
            assert!(
                lines.iter().any(|line| line == expected),
                "case {case:?}: expected the line {expected:?} among what the container wrote, \
                 got {lines:?}"
            );
        }
        if let Some(withheld) = row.withheld {
            assert!(
                !lines.iter().any(|line| line == withheld),
                "case {case:?}: expected no line {withheld:?} among what the container wrote, \
                 got {lines:?}"
            );
        }

        // What the function bodies PUBLISHED, read back through CloudWatch's own reader.
        for (component, expected) in row.published {
            let published = published_samples(&router, row.namespace, component, at).await;
            assert_eq!(
                published, *expected,
                "case {case:?}: expected {expected} reading(s) of {METRIC} under \
                 {OPERATION_DIMENSION}={component:?} in {:?}, got {published}",
                row.namespace
            );
        }
    }
}
