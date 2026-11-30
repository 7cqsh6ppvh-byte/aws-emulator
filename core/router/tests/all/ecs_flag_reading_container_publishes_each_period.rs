// SPDX-License-Identifier: CC0-1.0

//! What a LONG-RUNNING container's program observes and publishes each pass, across the services
//! the decision spans.
//!
//! RULE under test: the AWS CLI a container's session provides really makes the call each of its
//! command lines names, and `--query` — "a JMESPath query to use in filtering the response data"
//! (the AWS CLI's reference of the options every command takes) — decides WHICH PART of the
//! answer the command prints. So a program that reads its configuration with
//! `aws ssm get-parameters --names … --query 'Parameters[*].Value' --output text` is given those
//! members' values as words of its own, branches on them, and publishes what it decided through
//! `aws cloudwatch put-metric-data` — every pass of its loop leaving one more observation of the
//! metric it named. Each call is signed with a session of the TASK ROLE the launch resolved
//! (`TaskDefinition$taskRoleArn` is "the IAM role that grants containers in the task permission to
//! call Amazon Web Services APIs on your behalf"), so a role withholding the parameter read is
//! refused exactly that call and the same loop publishes its refusal counter instead.
//!
//! Why this suite lives beside the router: nothing about the decision belongs to one service. The
//! roles and their policies are IAM's records, the session is the token service's, the parameter
//! and the value selected out of its answer are Systems Manager's, the observations are
//! CloudWatch's, the network the task is placed in is Amazon EC2's and what the container WROTE is
//! CloudWatch Logs' — all of them have to agree for the rule to hold. Every resource below is
//! created through the real operation of the service that owns it on ONE shared engine, and
//! everything asserted is read back through a real read: the samples through CloudWatch's own
//! `GetMetricStatistics` and the program's own report through `GetLogEvents`.
//!
//! The rows differ along what the rule generalises over: which actions the task role carries (one
//! with the read, one without it), and therefore which branch each pass of the SAME program takes,
//! which series it publishes into and whether the value the selection answered is there to decide
//! the latency it reports.
//!
//! Every wait polls for its CONDITION until a generous deadline passes, so a loaded host looks
//! again instead of failing, and nothing here asserts on how long anything took.
//!
//! Member and doc source: `smithy_query(query="shape", shape="TaskDefinition")` for `taskRoleArn`,
//! `smithy_query(query="operation", operation="GetParameters")` for the answer's `Parameters` and
//! their `Value`, and `smithy_query(query="operation", operation="PutMetricData")` /
//! `"GetMetricStatistics"` for the publish's own members and the read that resolves them.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The cluster both tasks run in.
const CLUSTER: &str = "flagreaders";

/// The one container of every task definition below.
const CONTAINER: &str = "flagreader";

/// The image the containers start from: the official AWS CLI image, which is what a workload whose
/// program is a sequence of `aws` commands is routinely built on. Its own entry point is that
/// program, so every revision states the `entryPoint` the shell program it runs needs.
const IMAGE: &str = "public.ecr.aws/aws-cli/aws-cli:2.36.44";

/// The log group every container delivers its output to, and the `awslogs-stream-prefix` every
/// revision configures.
const LOG_GROUP: &str = "/emulator/ecs/flag-readers";
const STREAM_PREFIX: &str = "flagreader";

/// The parameters every program reads its settings from, and the values the account holds for
/// them: the mode its latency depends on, and the flag that says whether it reports at all. The
/// two are read in ONE call, which is the batch form such a program is written with.
const PARAMETER: &str = "/flint/prod/quartz-latency-mode";
const PUBLISH_PARAMETER: &str = "/flint/prod/quartz-publish";
const DEGRADED_MODE: &str = "degraded";
const PUBLISH_ON: &str = "on";

/// The counter every pass of a program publishes, and the dimension it reports the outcome of its
/// read under.
const FLAG_READS: &str = "FlagReads";
const RESULT_DIMENSION: &str = "Result";
const RESULT_OK: &str = "ok";
const RESULT_DENIED: &str = "denied";

/// The latency series a program publishes only where it read the mode, and the two dimensions it
/// carries.
const API_LATENCY: &str = "APILatency";
const SERVICE_DIMENSION: &str = "Quartz";
const OPERATION_DIMENSION: &str = "ReportPerson";

/// The reading a program publishes for each mode: the degraded one the account holds, and the one
/// it would publish for any other value. Both are this suite's own numbers, chosen far apart so
/// the reading asserted says WHICH branch the program took.
const DEGRADED_LATENCY: i64 = 19_500;
const HEALTHY_LATENCY: i64 = 1_200;

/// How many passes of the loop the barrier below waits for: enough that an observation per pass is
/// what is being read rather than one publish at startup.
const WANTED_SAMPLES: f64 = 3.0;

/// How long a poll keeps looking before it calls the publishes stalled, and how long it leaves
/// between looks. Generous on purpose: the wait ends on the CONDITION — three passes of a loop
/// that waits between them — and the deadline is only there so a publish that never happens fails
/// the test instead of hanging it.
const DEADLINE: Duration = Duration::from_secs(60);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(200);

/// The period a metric read aggregates into, and the span every read asks for around the publishes
/// — both generous, so a read is never a race with the clock.
const PERIOD_SECS: i64 = 60;
const WINDOW_SECS: i64 = 300;

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// The services this decision spans over ONE shared engine, as `core/router/src/lib.rs` mounts
/// them, with the engine handle the network records are written through.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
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
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// One RPC call to the service `signing_name` under `target_prefix`, in the JSON protocol
/// `content_type` names, answered with the HTTP status and the parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target_prefix: &str,
    operation: &str,
    body: Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("the test body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// One Amazon ECS call that has to succeed.
async fn ecs_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let (status, answer) = rpc(
        router,
        "ecs",
        "application/x-amz-json-1.1",
        "AmazonEC2ContainerServiceV20141113",
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ecs {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// One CloudWatch Logs call, answered with its status and body: a stream nothing has been
/// delivered to yet is a refusal this suite treats as "nothing yet" rather than as a failure.
async fn logs(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    rpc(
        router,
        "logs",
        "application/x-amz-json-1.1",
        "Logs_20140328",
        operation,
        body,
    )
    .await
}

/// One Systems Manager call that has to succeed.
async fn ssm_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let (status, answer) = rpc(
        router,
        "ssm",
        "application/x-amz-json-1.1",
        "AmazonSSM",
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ssm {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// One CloudWatch call that has to succeed, over that service's `x-amz-json-1.0` wire.
async fn cloudwatch_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: Value,
) -> Value {
    let (status, answer) = rpc(
        router,
        "monitoring",
        "application/x-amz-json-1.0",
        "GraniteServiceVersion20100801",
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: cloudwatch {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// One awsQuery call to IAM that has to succeed, answered with its XML body.
async fn iam(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(&crate::query_wire::form_encode(name));
        body.push('=');
        body.push_str(&crate::query_wire::form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "iam.amazonaws.com")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("iam"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: iam {action} must answer 200, got {status} with {text}"
    );
    text
}

/// One ec2Query action that has to succeed, answered with the first `element` of its XML body.
async fn ec2_element(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
    element: &str,
) -> String {
    let mut body = format!("Action={action}&Version=2016-11-15");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(&crate::query_wire::form_encode(name));
        body.push('=');
        body.push_str(&crate::query_wire::form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ec2.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("ec2"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: ec2 {action} must answer 200, got {status} with {text}"
    );
    crate::query_wire::opt_element(&text, element)
        .unwrap_or_else(|| panic!("case {case:?}: no <{element}> in {text}"))
}

/// The trust policy a role Amazon ECS assumes for a task carries.
fn ecs_tasks_trust() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "ecs-tasks.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// Create the role `name`, trusted by that principal, through IAM's own API; answer its ARN.
async fn role(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = iam(
        router,
        case,
        "CreateRole",
        &[
            ("RoleName", name),
            ("AssumeRolePolicyDocument", &ecs_tasks_trust()),
        ],
    )
    .await;
    crate::query_wire::opt_element(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: no <Arn> in {created}"))
}

/// Give `role_name` an inline policy allowing `actions` on every resource, through IAM's own
/// `PutRolePolicy` — the call a client makes to grant a task role an action.
async fn grant(
    router: &MultiServiceRouter,
    case: &str,
    role_name: &str,
    policy_name: &str,
    actions: &[&str],
) {
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": "*" }],
    })
    .to_string();
    iam(
        router,
        case,
        "PutRolePolicy",
        &[
            ("RoleName", role_name),
            ("PolicyName", policy_name),
            ("PolicyDocument", &document),
        ],
    )
    .await;
}

/// One row: the task role a launch names and what it may do, and therefore which branch every pass
/// of the one program below takes.
struct Row {
    case: &'static str,
    /// The family its revision is registered under, and the role that revision names.
    family: &'static str,
    task_role: &'static str,
    /// Whether that role carries the parameter reads, which is the one thing the two differ by.
    reads_the_flag: bool,
    /// The namespace its program publishes into, so each row's reads are about its own task alone.
    namespace: &'static str,
    /// The outcome its passes report: `ok` where the read was made, `denied` where it was refused.
    result: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a task role carrying the read its program's branch depends on",
        family: "flagreaderallowed",
        task_role: "flagreaderallowed",
        reads_the_flag: true,
        namespace: "flint/flags/allowed",
        result: RESULT_OK,
    },
    Row {
        case: "a task role withholding exactly that read",
        family: "flagreaderdenied",
        task_role: "flagreaderdenied",
        reads_the_flag: false,
        namespace: "flint/flags/denied",
        result: RESULT_DENIED,
    },
];

/// The program every row's container runs: a loop that reads the two settings the account holds in
/// ONE batch read — asking for ONE member of that answer, which is what it branches on — publishes
/// the outcome of the read as its own counter, and publishes the latency the mode implies only
/// where it was read. It waits between passes, as a workload that reports periodically does, and
/// nothing in it ends the loop.
///
/// Its lines are written the way a NON-INTERACTIVE program's are: the pager and the automatic
/// pagination the CLI would apply for a person at a terminal are turned off, and the dimensions of
/// the latency series are written as separate words — forms the CLI takes and that decide nothing
/// about the calls themselves.
///
/// Written as ONE program for both rows, so what differs between them is the task role's
/// permissions and nothing about the program.
fn program(row: &Row) -> String {
    format!(
        "while true; do \
           if SETTINGS=$(aws ssm get-parameters --names {PARAMETER} {PUBLISH_PARAMETER} \
             --query 'Parameters[*].Value' --output text --no-cli-pager); \
           then MODE=$(echo \"$SETTINGS\" | head -n 1); \
             echo \"MODE=$MODE\"; \
             aws cloudwatch put-metric-data --namespace {namespace} --metric-name {FLAG_READS} \
               --dimensions {RESULT_DIMENSION}={RESULT_OK} --value 1 --unit Count --no-cli-pager; \
             if [ \"$MODE\" = {DEGRADED_MODE} ]; then LATENCY={DEGRADED_LATENCY}; \
             else LATENCY={HEALTHY_LATENCY}; fi; \
             echo \"LATENCY=$LATENCY\"; \
             aws cloudwatch put-metric-data --namespace {namespace} --metric-name {API_LATENCY} \
               --dimensions Service={SERVICE_DIMENSION} Operation={OPERATION_DIMENSION} \
               --value $LATENCY --unit Milliseconds --no-paginate --no-cli-pager; \
           else echo \"MODE=\"; \
             aws cloudwatch put-metric-data --namespace {namespace} --metric-name {FLAG_READS} \
               --dimensions {RESULT_DIMENSION}={RESULT_DENIED} --value 1 --unit Count \
               --no-cli-pager; \
           fi; \
           sleep 10; \
         done",
        namespace = row.namespace,
    )
}

/// Register one revision of `row`'s family whose single essential container runs its program
/// through a shell and delivers its output through the `awslogs` driver.
///
/// `entryPoint` is stated because the image's own entry point is the CLI itself: "the entry point
/// that's passed to the container" (`ContainerDefinition$entryPoint`) is what the runtime exec's,
/// and a task definition carrying a script states the shell there exactly like this.
async fn register(router: &MultiServiceRouter, row: &Row, execution_role_arn: &str) {
    ecs_ok(
        router,
        row.case,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": execution_role_arn,
            "taskRoleArn": format!(
                "arn:aws:iam::{}:role/{}",
                engine::emulator_account_id(),
                row.task_role
            ),
            "requiresCompatibilities": ["FARGATE"],
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "entryPoint": ["bash", "-c"],
                "command": [program(row)],
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": {
                        "awslogs-group": LOG_GROUP,
                        "awslogs-region": REGION,
                        "awslogs-stream-prefix": STREAM_PREFIX,
                    },
                },
            }],
        }),
    )
    .await;
}

/// `RunTask` one Fargate task of `row`'s family in `subnet`, with a public address as a task that
/// fetches its image from a public registry is launched with, and answer its ARN.
async fn run_task(router: &MultiServiceRouter, row: &Row, subnet: &str) -> String {
    let answer = ecs_ok(
        router,
        row.case,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": row.family,
            "count": 1,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": { "subnets": [subnet], "assignPublicIp": "ENABLED" }
            },
        }),
    )
    .await;
    let task = answer["tasks"][0]["taskArn"].as_str().unwrap_or_else(|| {
        panic!(
            "case {:?}: expected RunTask to place one task, got {answer}",
            row.case
        )
    });
    assert_eq!(
        answer["failures"].as_array().map(Vec::len).unwrap_or(0),
        0,
        "case {:?}: expected no failure beside the placed task, got {answer}",
        row.case
    );
    task.to_string()
}

/// How many observations the series `metric` of `namespace` holds under `dimensions`, as a client
/// reads them: every datapoint's `SampleCount` summed over the window around `at`, beside the
/// smallest value any of them reports.
async fn published(
    router: &MultiServiceRouter,
    case: &str,
    namespace: &str,
    metric: &str,
    dimensions: Value,
    at: i64,
) -> (f64, Option<f64>) {
    let read = cloudwatch_ok(
        router,
        case,
        "GetMetricStatistics",
        json!({
            "Namespace": namespace,
            "MetricName": metric,
            "Dimensions": dimensions,
            "StartTime": at - WINDOW_SECS,
            "EndTime": at + WINDOW_SECS,
            "Period": PERIOD_SECS,
            "Statistics": ["SampleCount", "Minimum"],
        }),
    )
    .await;
    let points = read["Datapoints"].as_array().cloned().unwrap_or_default();
    let samples = points
        .iter()
        .filter_map(|point| point["SampleCount"].as_f64())
        .sum();
    let minimum = points
        .iter()
        .filter_map(|point| point["Minimum"].as_f64())
        .fold(None, |held: Option<f64>, value| {
            Some(held.map_or(value, |held| held.min(value)))
        });
    (samples, minimum)
}

/// The `Result=<result>` dimension set a `FlagReads` observation carries.
fn flag_dimensions(result: &str) -> Value {
    json!([{ "Name": RESULT_DIMENSION, "Value": result }])
}

/// The dimension set an `APILatency` observation carries.
fn latency_dimensions() -> Value {
    json!([
        { "Name": "Service", "Value": SERVICE_DIMENSION },
        { "Name": "Operation", "Value": OPERATION_DIMENSION },
    ])
}

/// The lines the stream of the task `arn` holds, in order, and an empty list while nothing has been
/// delivered to it yet.
async fn delivered_lines(router: &MultiServiceRouter, arn: &str) -> Vec<String> {
    let task_id = arn.rsplit('/').next().unwrap_or_default();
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
    if status != 200 {
        return Vec::new();
    }
    read["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(str::to_string))
        .collect()
}

/// The value a line `NAME=<value>` carries, and `None` while no line names it.
fn reported(lines: &[String], name: &str) -> Option<String> {
    lines
        .iter()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .map(str::to_string)
}

/// Everything a launch below needs, each created through the API of the service that owns it: the
/// network the Fargate tasks are placed in (with the route off the VPC a task that fetches an image
/// needs), the log group the containers deliver to, the parameter their programs read, the cluster
/// they run in, and the EXECUTION role the agent acts as. Answers the subnet and that role's ARN.
async fn given_the_account(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
) -> (String, String) {
    let vpc = ec2_element(
        router,
        case,
        "CreateVpc",
        &[("CidrBlock", "10.0.0.0/16")],
        "vpcId",
    )
    .await;
    let subnet = ec2_element(
        router,
        case,
        "CreateSubnet",
        &[
            ("VpcId", vpc.as_str()),
            ("CidrBlock", "10.0.0.0/24"),
            ("AvailabilityZone", &format!("{REGION}a")),
        ],
        "subnetId",
    )
    .await;
    crate::ec2_network::register_internet_route(engine, &vpc);
    let (status, answer) = logs(
        router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: logs CreateLogGroup must answer 200, got {status} with {answer}"
    );
    ssm_ok(
        router,
        case,
        "PutParameter",
        json!({ "Name": PARAMETER, "Value": DEGRADED_MODE, "Type": "String" }),
    )
    .await;
    ssm_ok(
        router,
        case,
        "PutParameter",
        json!({ "Name": PUBLISH_PARAMETER, "Value": PUBLISH_ON, "Type": "String" }),
    )
    .await;
    ecs_ok(
        router,
        case,
        "CreateCluster",
        json!({ "clusterName": CLUSTER }),
    )
    .await;
    let execution = role(router, case, "flagreaderexec").await;
    grant(
        router,
        case,
        "flagreaderexec",
        "deliver-container-logs",
        &["logs:CreateLogStream", "logs:PutLogEvents"],
    )
    .await;
    (subnet, execution)
}

/// RULE: every pass of a running container's loop really makes the calls its command lines name —
/// the read whose ONE SELECTED MEMBER its branch depends on, and the publishes that branch decides
/// — signed as the task role, so the observations pile up in the series the program named and a
/// role withholding the read publishes its refusal counter instead.
#[tokio::test]
async fn a_long_running_containers_passes_publish_what_its_selected_flag_decided() {
    let case = "the flag a container's loop reads";
    let (router, engine) = emulator();
    let (subnet, execution) = given_the_account(&router, &engine, case).await;

    for row in ROWS {
        role(&router, row.case, row.task_role).await;
        grant(
            &router,
            row.case,
            row.task_role,
            "publish-observations",
            &["cloudwatch:PutMetricData"],
        )
        .await;
        if row.reads_the_flag {
            grant(
                &router,
                row.case,
                row.task_role,
                "read-the-flags",
                &["ssm:GetParameter", "ssm:GetParameters"],
            )
            .await;
        }
    }

    // The instant the reads below ask around, taken once so every row's window is the same.
    let at = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is past the epoch")
            .as_secs(),
    )
    .expect("the epoch seconds fit");

    // Both tasks are launched FIRST and polled afterwards: their loops run in parallel in the one
    // emulator, so this suite waits for the slower of them rather than for their sum.
    let mut launched: Vec<(&Row, String)> = Vec::new();
    for row in ROWS {
        register(&router, row, &execution).await;
        launched.push((row, run_task(&router, row, &subnet).await));
    }

    // The barrier: every row's own series carries an observation per pass, which is what says the
    // loop is still running and still publishing rather than having published once.
    let deadline = Instant::now() + DEADLINE;
    for (row, arn) in &launched {
        let case = row.case;
        loop {
            let (samples, _) = published(
                &router,
                case,
                row.namespace,
                FLAG_READS,
                flag_dimensions(row.result),
                at,
            )
            .await;
            if samples >= WANTED_SAMPLES {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected at least {WANTED_SAMPLES} observation(s) of \
                 {FLAG_READS} under {RESULT_DIMENSION}={:?} in {:?}, got {samples} with the \
                 container's own lines {:?}",
                row.result,
                row.namespace,
                delivered_lines(&router, arn).await
            );
            tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        }
    }

    for (row, arn) in &launched {
        let case = row.case;
        let lines = delivered_lines(&router, arn).await;

        // What the SELECTION answered the program: the value the account holds for the parameter
        // and nothing else — the member asked for, not the whole document — and nothing at all
        // where the read was refused.
        let reported_mode = reported(&lines, "MODE");
        let expected_mode = if row.reads_the_flag { DEGRADED_MODE } else { "" };
        assert_eq!(
            reported_mode.as_deref(),
            Some(expected_mode),
            "case {case:?}: expected the program to report the selected mode \
             {expected_mode:?}, got {lines:?}"
        );

        // The series the other branch would have published into stays empty: the two rows run the
        // same program, so an observation there would be a branch the permissions did not decide.
        let other = if row.result == RESULT_OK {
            RESULT_DENIED
        } else {
            RESULT_OK
        };
        let (unpublished, _) = published(
            &router,
            case,
            row.namespace,
            FLAG_READS,
            flag_dimensions(other),
            at,
        )
        .await;
        assert_eq!(
            unpublished, 0.0,
            "case {case:?}: expected nothing published under {RESULT_DIMENSION}={other:?} in \
             {:?}, got {unpublished}",
            row.namespace
        );

        // The latency the MODE implies is published only where the mode was read, and the reading
        // is the one that value decides.
        let (latency_samples, lowest) = published(
            &router,
            case,
            row.namespace,
            API_LATENCY,
            latency_dimensions(),
            at,
        )
        .await;
        match row.reads_the_flag {
            true => {
                assert!(
                    latency_samples >= WANTED_SAMPLES,
                    "case {case:?}: expected at least {WANTED_SAMPLES} observation(s) of \
                     {API_LATENCY} in {:?}, got {latency_samples}",
                    row.namespace
                );
                assert_eq!(
                    lowest,
                    Some(DEGRADED_LATENCY as f64),
                    "case {case:?}: expected every reading to be the one the degraded mode \
                     decides, got {lowest:?} with the container's own lines {lines:?}"
                );
            }
            false => assert_eq!(
                latency_samples, 0.0,
                "case {case:?}: expected no {API_LATENCY} observation from a task that never \
                 read the mode, got {latency_samples}"
            ),
        }
    }
}
