// SPDX-License-Identifier: CC0-1.0

//! A PUBLISHER program that factors its one AWS call into a shell FUNCTION and calls that
//! function from a loop really makes the call once per call of the function.
//!
//! RULE: a container's `command` is "the command that's passed to the container" and its
//! `entryPoint` the "entry point that's passed to the container", so the vector is run by the
//! program the image holds — a shell, when the vector names one — and every form of the shell
//! language that shell admits is performed. A FUNCTION DEFINITION is one of those forms:
//! POSIX states that "a function is a user-defined name that is used as a simple command to
//! call a compound command with new positional parameters", that the definition itself only
//! binds the name ("the function shall be defined"), and that "when the function is named as a
//! simple command, the commands in the compound command shall be executed". A program whose
//! only publishing command sits inside such a function therefore publishes once per CALL of
//! it, whatever compound command the body was written as, wherever the call stands, and
//! whichever of the two spellings a definition is written in — and publishes nothing at all if
//! the name is defined but never called.
//!
//! Why it matters: this is how real containerised workloads are written — one helper function
//! wrapping the metric publication, called from a loop or from several branches — so a session
//! that declined the definition would run a task that reaches `RUNNING`, reports no error and
//! emits NOTHING, leaving every observation built on it (a metric series, an alarm over it, a
//! differential between two task roles) silently empty while the control plane looked healthy.
//!
//! The rows differ along what the rule generalises over: WHICH compound command the body is
//! (a brace group, a `for` loop), WHICH spelling defines it (`name() …` and the `function
//! name …` keyword), WHERE the call stands (the body of a `while` loop, the body of a `for`
//! loop, an `if` branch inside a loop, nowhere at all), HOW MANY calls the program makes, how
//! the call's arguments reach the body (the whole datum document as `$1`, a dimension value
//! and a value as `$1`/`$2`, no argument at all), and which form the publish names its data in
//! (the datum document, the inline observation). Each row's namespace comes from the
//! container's own `environment`, the way such a program is parameterised, and each row's
//! function body ends with the `|| echo …` fallback such a program is written with — so a
//! publish that did not happen is visible as a line as well as as a missing series.
//!
//! What each row's function really DID is read back through CloudWatch's own
//! `GetMetricStatistics` — the datapoints the body's `aws cloudwatch put-metric-data` left —
//! and through the events the `awslogs` driver delivered.
//!
//! Member and doc source: `smithy_query(query="shape", shape="ContainerDefinition")` for
//! `command`, `entryPoint`, `environment` and `logConfiguration`, `smithy_query(query="shape",
//! shape="TaskDefinition")` for `taskRoleArn`, and `smithy_query(query="operation",
//! operation="GetMetricStatistics")` for the read of the series.
//!
//! Nothing here reaches into a state struct: the cluster, the revisions and the launches go
//! through the ECS front door, the roles through IAM's own `CreateRole` and `PutRolePolicy`,
//! the group through CloudWatch Logs' own `CreateLogGroup`, and every value asserted is read
//! back through `DescribeTasks`, `GetLogEvents` and `GetMetricStatistics`. Every wait polls for
//! its CONDITION until a generous deadline passes; nothing asserts how long anything took.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    cloudwatch, cluster_with_capacity, iam, list, logs, ok, present_count, string, ACCOUNT,
    SIGNED_REGION,
};

/// The cluster every launch below runs in.
const CLUSTER: &str = "functionpublisher";

/// The one container of every revision below.
const CONTAINER: &str = "publisher";

/// The image every container starts from: the official AWS CLI image, which is what a workload
/// whose program is a sequence of `aws` commands is routinely built on. Its own entry point is
/// that program, so every revision states the `entryPoint` the shell program it runs needs.
const IMAGE: &str = "public.ecr.aws/aws-cli/aws-cli:2.36.44";

/// The log group every row delivers to, and the `awslogs-stream-prefix` its configuration
/// names — so its stream is `<prefix>/<container>/<task id>`.
const LOG_GROUP: &str = "/emulator/ecs/function-publisher";
const STREAM_PREFIX: &str = "publisher";

/// The execution role the revisions name, under which the `awslogs` driver creates the stream,
/// and the task role whose session the programs' publishes are signed with.
const EXECUTION_ROLE: &str = "functionPublisherExecutionRole";
const TASK_ROLE: &str = "functionPublisherTaskRole";

/// The service principal Amazon ECS assumes a task's roles as, and the action it performs to
/// do it.
const ECS_TASKS_PRINCIPAL: &str = "ecs-tasks.amazonaws.com";
const ASSUME_ROLE: &str = "sts:AssumeRole";

/// The metric every row's function publishes, and the dimension naming the outcome one reading
/// covers.
const METRIC: &str = "FlagReads";
const RESULT_DIMENSION: &str = "Result";

/// The environment variable every row's program takes its namespace from, the way such a
/// program is parameterised ("the environment variables to pass to a container",
/// `ContainerDefinition$environment`).
const NAMESPACE_VARIABLE: &str = "NS";

/// The line a row's function writes when its publish did NOT succeed, which no row may deliver.
const PUBLISH_FALLBACK: &str = "put failed";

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

/// One row: the program one container runs, what its function published, and what it reported.
struct Row {
    case: &'static str,
    /// The family its revision is registered under.
    family: &'static str,
    /// The namespace its container's environment names, so each row's read is about its own
    /// task alone.
    namespace: &'static str,
    /// The program its container runs, which is handed to a shell.
    program: &'static str,
    /// The readings it leaves, as `(the Result dimension's value, how many)`.
    published: &'static [(&'static str, f64)],
    /// The `NAME=<value>` lines its program reports, each of which must be among the delivered
    /// events.
    reported: &'static [&'static str],
    /// The status the program ends with.
    exit_code: i64,
}

const ROWS: &[Row] = &[
    Row {
        // The shape a recorded publisher workload is written in: one helper function wrapping
        // the publish, with a fallback line, called once per iteration of a counted `while`
        // loop, with the datum document handed to it as the call's `$1`.
        case: "a function wrapping the publish, called once per iteration of a `while` loop",
        family: "functionwhileloop",
        namespace: "flint/function/whileloop",
        program: "put() { aws cloudwatch put-metric-data --namespace \"$NS\" \
                  --metric-data \"$1\" || echo \"put failed\"; }; \
                  N=0; while [ $N -lt 3 ]; do N=$((N + 1)); \
                  put '[{\"MetricName\":\"FlagReads\",\
                  \"Dimensions\":[{\"Name\":\"Result\",\"Value\":\"ok\"}],\
                  \"Value\":1,\"Unit\":\"Count\"}]'; done; \
                  echo \"CALLS=$N\"; exit 31",
        published: &[("ok", 3.0)],
        reported: &["CALLS=3"],
        exit_code: 31,
    },
    Row {
        // The OTHER spelling of a definition — bash's `function` keyword — over the publish's
        // inline form, with the dimension's value and the observation's value as the call's
        // `$1` and `$2`.
        case: "the `function` keyword spelling, called once per word of a `for` loop",
        family: "functionkeyword",
        namespace: "flint/function/keyword",
        program: "function emit { aws cloudwatch put-metric-data --namespace \"$NS\" \
                  --metric-name FlagReads --value \"$2\" --unit Count \
                  --dimensions Result=\"$1\" || echo \"put failed\"; }; \
                  N=0; for R in ok denied; do N=$((N + 1)); emit \"$R\" 1; done; \
                  echo \"CALLS=$N\"; exit 32",
        published: &[("ok", 1.0), ("denied", 1.0)],
        reported: &["CALLS=2"],
        exit_code: 32,
    },
    Row {
        // A workload whose branches decide whether to publish: the call stands in an `if`
        // branch inside the loop, so only the iterations that chose it publish.
        case: "a call standing in an `if` branch inside the loop, so only some iterations publish",
        family: "functionbranch",
        namespace: "flint/function/branch",
        program: "put() { aws cloudwatch put-metric-data --namespace \"$NS\" \
                  --metric-data \"$1\" || echo \"put failed\"; }; \
                  for R in ok skip ok; do if [ \"$R\" = ok ]; then \
                  put '[{\"MetricName\":\"FlagReads\",\
                  \"Dimensions\":[{\"Name\":\"Result\",\"Value\":\"ok\"}],\
                  \"Value\":1,\"Unit\":\"Count\"}]'; \
                  else echo \"SKIPPED=$R\"; fi; done; exit 33",
        published: &[("ok", 2.0)],
        reported: &["SKIPPED=skip"],
        exit_code: 33,
    },
    Row {
        // The body is a compound command, and a `for` loop is one: a single call of such a
        // function publishes once per word of ITS OWN list, with no argument of its own.
        case: "a body written as a `for` loop, whose one call publishes once per word of it",
        family: "functionloopbody",
        namespace: "flint/function/loopbody",
        program: "publish() for V in 1 2; do \
                  aws cloudwatch put-metric-data --namespace \"$NS\" --metric-name FlagReads \
                  --value \"$V\" --unit Count --dimensions Result=ok || echo \"put failed\"; \
                  done; \
                  publish; echo \"STATUS=$?\"; exit 34",
        published: &[("ok", 2.0)],
        reported: &["STATUS=0"],
        exit_code: 34,
    },
    Row {
        // The definition alone runs NONE of the body: it binds the name and answers success, so
        // a program that never calls it publishes nothing.
        case: "a name defined and never called, which publishes nothing and answers success",
        family: "functionuncalled",
        namespace: "flint/function/uncalled",
        program: "put() { aws cloudwatch put-metric-data --namespace \"$NS\" \
                  --metric-data \"$1\" || echo \"put failed\"; }; \
                  echo \"DEFINED=$?\"; exit 35",
        published: &[("ok", 0.0)],
        reported: &["DEFINED=0"],
        exit_code: 35,
    },
];

/// A router carrying Amazon ECS and the services a container's program reaches through the CLI
/// its session provides, over ONE shared engine: IAM and the token service, which hold the task
/// role and mint the session its publishes are signed with; CloudWatch, which the readings are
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
/// through a shell, takes its namespace from its own environment, and delivers its output
/// through the `awslogs` driver.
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
                "environment": [
                    { "name": NAMESPACE_VARIABLE, "value": row.namespace },
                ],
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

/// How many readings the metric holds under `Result=<result>` of `namespace`, as a client reads
/// them: every datapoint's `SampleCount`, summed over the window around `at`.
async fn published_samples(
    router: &MultiServiceRouter,
    namespace: &str,
    result: &str,
    at: i64,
) -> f64 {
    let read = cloudwatch(
        router,
        "GetMetricStatistics",
        json!({
            "Namespace": namespace,
            "MetricName": METRIC,
            "Dimensions": [{ "Name": RESULT_DIMENSION, "Value": result }],
            "StartTime": at - WINDOW_SECS,
            "EndTime": at + WINDOW_SECS,
            "Period": PERIOD_SECS,
            "Statistics": ["SampleCount", "Sum"],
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

/// RULE: a definition binds the name and each CALL of it runs the body, so a publisher program
/// whose only `aws cloudwatch put-metric-data` sits inside a function leaves one reading per
/// call of that function — and none at all while the name is only defined.
#[tokio::test]
async fn a_function_wrapping_the_publish_publishes_once_per_call() {
    let case = "function publisher loop";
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
        // No call of a body may have reported its publish as having failed.
        assert!(
            !lines.iter().any(|line| line == PUBLISH_FALLBACK),
            "case {case:?}: expected no {PUBLISH_FALLBACK:?} line among what the container \
             wrote, got {lines:?}"
        );

        // What the function bodies PUBLISHED, read back through CloudWatch's own reader.
        for (result, expected) in row.published {
            let published = published_samples(&router, row.namespace, result, at).await;
            assert_eq!(
                published, *expected,
                "case {case:?}: expected {expected} reading(s) of {METRIC} under \
                 {RESULT_DIMENSION}={result:?} in {:?}, got {published}",
                row.namespace
            );
        }
    }
}
