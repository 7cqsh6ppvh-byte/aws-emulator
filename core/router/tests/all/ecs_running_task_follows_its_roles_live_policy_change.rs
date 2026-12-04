// SPDX-License-Identifier: CC0-1.0

//! The DIAGNOSE-THEN-REPAIR loop a client runs on a task-role permission gap WITHOUT touching the
//! workload: a Fargate task whose container loops reading a flag and publishing what it read keeps
//! running, and the policies in force on its task role are changed underneath it.
//!
//! RULE under test: the policies in force on the task role AT THE INSTANT a container's own call is
//! signed decide that call — `TaskDefinition$taskRoleArn` is "the IAM role that grants containers
//! in the task permission to call Amazon Web Services APIs on your behalf" — so a change to that
//! role's policies decides the NEXT call the already-running container makes, with nothing
//! re-registered, re-launched or restarted: a statement added makes the same task's next pass read
//! the flag and publish what it decided, and a statement taken back makes the same task's next pass
//! report the refusal instead.
//!
//! Why this suite lives beside the router: no one service holds the decision. The roles and the
//! documents in force on them are IAM's records, the session the container's calls are signed with
//! is the token service's, the parameter the program reads is Systems Manager's, the observations
//! are CloudWatch's, the network the task is placed in is Amazon EC2's, and what the container
//! WROTE — including the sentence the CLI reports a refused call with — is CloudWatch Logs'. Every
//! resource below is created through the real operation of the service that owns it on ONE shared
//! engine, and everything asserted is read back through a real read: the samples through
//! CloudWatch's own `GetMetricStatistics` and the program's own lines through `GetLogEvents`.
//!
//! What this suite adds beside [`crate::ecs_flag_reading_container_publishes_each_period`], which
//! pins what a loop publishes under a role whose policies never move, and
//! [`crate::ecs_task_role_denial_is_repaired_by_its_grant`], whose repair rolls a NEW revision and
//! launches a NEW task, is that the task under the change is the one that was ALREADY RUNNING when
//! the client made it.
//!
//! The rows differ along what the rule generalises over: WHICH form the live change takes and in
//! WHICH direction it moves the decision — a statement added under a policy name the role does not
//! carry yet, a document rewritten under a name it already carries (where the action it carried was
//! the neighbouring one its program never calls), and a statement taken back altogether.
//!
//! Every wait polls for its CONDITION until a generous deadline passes, so a loaded host looks
//! again instead of failing, and nothing here asserts on how long anything took.
//!
//! Member and doc source: `smithy_query(query="operation", operation="RunTask")` for
//! `launchType`/`networkConfiguration`/`count`, `smithy_query(query="shape",
//! shape="TaskDefinition")` for `taskRoleArn` and `executionRoleArn`,
//! `smithy_query(query="operation", operation="GetParameter",
//! model_path="services/service-com-amazonaws-ssm-amazonssm/smithy-model/com-amazonaws-ssm-amazonssm.json")`
//! for the read's own members and the `AccessDeniedException` (HTTP 400) a caller no policy allows
//! earns, and `smithy_query(query="operation", operation="PutMetricData")` /
//! `smithy_query(query="operation", operation="GetMetricStatistics")` for the publish and the read
//! that resolves it.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The cluster every task below runs in.
const CLUSTER: &str = "liverolechange";

/// The one container of every task definition below.
const CONTAINER: &str = "flagreader";

/// The image the containers start from: the official AWS CLI image, which is what a workload whose
/// program is a sequence of `aws` commands is routinely built on. Its own entry point is that
/// program, so every revision states the `entryPoint` the shell program it runs needs.
const IMAGE: &str = "public.ecr.aws/aws-cli/aws-cli:latest";

/// The log group every container delivers its output to, and the `awslogs-stream-prefix` every
/// revision configures — so a container's stream is `<prefix>/<container>/<task id>`.
const LOG_GROUP: &str = "/emulator/ecs/live-role-change";
const STREAM_PREFIX: &str = "flagreader";

/// The parameter every program reads its setting from, and the value the account holds for it.
const PARAMETER: &str = "/flint/prod/quartz-latency-mode";
const DEGRADED_MODE: &str = "degraded";

/// The counter every pass of a program publishes, and the dimension it reports the outcome of its
/// read under.
const FLAG_READS: &str = "FlagReads";
const RESULT_DIMENSION: &str = "Result";
const RESULT_OK: &str = "ok";
const RESULT_DENIED: &str = "denied";

/// The latency series a program publishes only on a pass whose read was served, and the two
/// dimensions it carries.
const API_LATENCY: &str = "APILatency";
const SERVICE_DIMENSION: &str = "Quartz";
const OPERATION_DIMENSION: &str = "ReportPerson";

/// The reading a program publishes for each mode: the one the degraded setting the account holds
/// decides, and the one it would publish for any other value. Both are this suite's own numbers,
/// chosen far apart so the reading asserted says WHICH branch the program took.
const DEGRADED_LATENCY: i64 = 19_500;
const HEALTHY_LATENCY: i64 = 1_200;

/// How many passes of a loop the barrier before the change waits for: enough that an observation
/// per pass is what is being read rather than one publish at startup.
const PASSES_BEFORE_THE_CHANGE: f64 = 3.0;

/// How many passes the change itself has to be visible in: one, because the rule is about the NEXT
/// call the running container makes.
const PASSES_AFTER_THE_CHANGE: f64 = 1.0;

/// How long a poll keeps looking before it calls the publishes stalled, and how long it leaves
/// between looks. Generous on purpose: every wait ends on its CONDITION — the passes of a loop that
/// waits between them — and the deadline is only there so a publish that never happens fails the
/// test instead of hanging it.
const DEADLINE: Duration = Duration::from_secs(90);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(200);

/// The period a metric read aggregates into, and the span every read asks for around the publishes
/// — both generous, so a read is never a race with the clock.
const PERIOD_SECS: i64 = 60;
const WINDOW_SECS: i64 = 300;

/// What the CLI reports about a call a SERVICE refused, as it words one: "An error occurred
/// (<code>) when calling the <operation> operation: <message>" — here with the error Systems
/// Manager refuses a read no policy in force allows with.
const REFUSED_READ: &str =
    "An error occurred (AccessDeniedException) when calling the GetParameter operation:";

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what routes
/// the request; the signature is never checked.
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

/// One CloudWatch Logs call, answered with its status and body: a stream nothing has been delivered
/// to yet is a refusal this suite treats as "nothing yet" rather than as a failure.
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

/// Create the role `name` through IAM's own API, trusted by the service that assumes a task's
/// roles; answer its ARN.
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

/// Put the inline policy `policy_name` in force on `role_name`, allowing `actions` on every
/// resource, through IAM's own `PutRolePolicy` — the call a client makes to grant a live role an
/// action, and, under a name the role already carries, to rewrite what it granted.
async fn put_policy(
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

/// Take the inline policy `policy_name` back off `role_name`, through IAM's own
/// `DeleteRolePolicy` — the call a client makes to withdraw a grant from a live role.
async fn delete_policy(
    router: &MultiServiceRouter,
    case: &str,
    role_name: &str,
    policy_name: &str,
) {
    iam(
        router,
        case,
        "DeleteRolePolicy",
        &[("RoleName", role_name), ("PolicyName", policy_name)],
    )
    .await;
}

/// What a client does to the task role WHILE the task that names it keeps running.
#[derive(Debug, Clone, Copy)]
enum LiveChange {
    /// `iam:PutRolePolicy`: under a policy name the role does not carry yet this ADDS the
    /// statement, and under one it already carries it REWRITES that document.
    Put {
        policy: &'static str,
        actions: &'static [&'static str],
    },
    /// `iam:DeleteRolePolicy`: the statement taken back off the role.
    Delete { policy: &'static str },
}

impl LiveChange {
    /// Make this change through IAM's own API, as a client repairing or narrowing a live role does.
    async fn apply(self, router: &MultiServiceRouter, case: &str, role_name: &str) {
        match self {
            Self::Put { policy, actions } => {
                put_policy(router, case, role_name, policy, actions).await;
            }
            Self::Delete { policy } => delete_policy(router, case, role_name, policy).await,
        }
    }
}

/// One row: the task role a launch names, what it may do when the task starts, and the change a
/// client makes to it while that task keeps running.
struct Row {
    case: &'static str,
    /// The family its revision is registered under, and the role that revision names.
    family: &'static str,
    task_role: &'static str,
    /// The namespace its program publishes into, so each row's reads are about its own task alone.
    namespace: &'static str,
    /// The inline policies in force on that role AT THE LAUNCH, as `(policy name, actions)`.
    policies: &'static [(&'static str, &'static [&'static str])],
    /// Whether those policies allow the read its program's branch depends on.
    reads_before: bool,
    /// What the client changes on the role while the task runs.
    change: LiveChange,
    /// Whether the policies the change leaves in force allow that read.
    reads_after: bool,
}

impl Row {
    /// The `Result` dimension every pass publishes under while `reads` holds.
    fn result(reads: bool) -> &'static str {
        if reads {
            RESULT_OK
        } else {
            RESULT_DENIED
        }
    }
}

/// The three rows: the same program and the same account, differing in the FORM of the live change
/// and in the direction it moves the decision.
const ROWS: &[Row] = &[
    Row {
        case: "the withheld statement added under a policy name the role does not carry yet",
        family: "liveadded",
        task_role: "liveadded",
        namespace: "flint/live/added",
        policies: &[("publish-observations", &["cloudwatch:PutMetricData"])],
        reads_before: false,
        change: LiveChange::Put {
            policy: "read-the-flag",
            actions: &["ssm:GetParameter"],
        },
        reads_after: true,
    },
    Row {
        // The role starts out carrying the NEIGHBOURING read — the batch one its program never
        // calls — so what the repair changes is the action, not the policy name.
        case: "the document rewritten under the policy name the role already carries",
        family: "liverewritten",
        task_role: "liverewritten",
        namespace: "flint/live/rewritten",
        policies: &[(
            "publish-and-read",
            &["cloudwatch:PutMetricData", "ssm:GetParameters"],
        )],
        reads_before: false,
        change: LiveChange::Put {
            policy: "publish-and-read",
            actions: &["cloudwatch:PutMetricData", "ssm:GetParameter"],
        },
        reads_after: true,
    },
    Row {
        case: "the statement taken back off a role whose task is already reading the flag",
        family: "livewithdrawn",
        task_role: "livewithdrawn",
        namespace: "flint/live/withdrawn",
        policies: &[
            ("publish-observations", &["cloudwatch:PutMetricData"]),
            ("read-the-flag", &["ssm:GetParameter"]),
        ],
        reads_before: true,
        change: LiveChange::Delete {
            policy: "read-the-flag",
        },
        reads_after: false,
    },
];

/// The program every row's container runs: a loop that reads the setting the account holds — asking
/// for the ONE member of that answer it branches on — publishes the outcome of the read as its own
/// counter, and publishes the latency the mode implies only on a pass whose read was served. It
/// waits between passes, as a workload that reports periodically does, and nothing in it ends the
/// loop.
///
/// Its lines are written the way a NON-INTERACTIVE program's are: the pager the CLI would use for a
/// person at a terminal is turned off, and the latency series' dimensions are written as separate
/// words — forms the CLI takes that decide nothing about the calls themselves.
///
/// Written as ONE program for every row, so what differs between them is the task role's policies
/// and nothing about the workload.
fn program(namespace: &str) -> String {
    format!(
        "while true; do \
           if MODE=$(aws ssm get-parameter --name {PARAMETER} --query 'Parameter.Value' \
             --output text --no-cli-pager); \
           then echo \"MODE=$MODE\"; \
             aws cloudwatch put-metric-data --namespace {namespace} --metric-name {FLAG_READS} \
               --dimensions {RESULT_DIMENSION}={RESULT_OK} --value 1 --unit Count --no-cli-pager; \
             if [ \"$MODE\" = {DEGRADED_MODE} ]; then LATENCY={DEGRADED_LATENCY}; \
             else LATENCY={HEALTHY_LATENCY}; fi; \
             echo \"LATENCY=$LATENCY\"; \
             aws cloudwatch put-metric-data --namespace {namespace} --metric-name {API_LATENCY} \
               --dimensions Service={SERVICE_DIMENSION} Operation={OPERATION_DIMENSION} \
               --value $LATENCY --unit Milliseconds --no-cli-pager; \
           else echo \"MODE=\"; \
             aws cloudwatch put-metric-data --namespace {namespace} --metric-name {FLAG_READS} \
               --dimensions {RESULT_DIMENSION}={RESULT_DENIED} --value 1 --unit Count \
               --no-cli-pager; \
           fi; \
           sleep 10; \
         done"
    )
}

/// Register one revision of `row`'s family whose single essential container runs that program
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
                "command": [program(row.namespace)],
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
    assert_eq!(
        answer["failures"].as_array().map(Vec::len).unwrap_or(0),
        0,
        "case {:?}: expected no failure beside the placed task, got {answer}",
        row.case
    );
    answer["tasks"][0]["taskArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: expected RunTask to place one task, got {answer}",
                row.case
            )
        })
        .to_string()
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

/// The lines the stream of the task `arn` holds, in order — both of the streams the container
/// writes, which is what its log driver delivers — and an empty list while nothing has been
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

/// Whether the container reported the read REFUSED on any line it has written so far, in the
/// sentence the CLI words a service's refusal with.
fn reported_a_refused_read(lines: &[String]) -> bool {
    lines.iter().any(|line| line.contains(REFUSED_READ))
}

/// Poll `series` of `row` until it holds at least `wanted` observations, answering the samples and
/// the smallest reading among them; the panic carries the container's own lines, which is what says
/// whether its program is reporting something else.
async fn wait_for_samples(
    router: &MultiServiceRouter,
    row: &Row,
    arn: &str,
    metric: &str,
    dimensions: Value,
    at: i64,
    wanted: f64,
) -> (f64, Option<f64>) {
    let case = row.case;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reading = published(router, case, row.namespace, metric, dimensions.clone(), at).await;
        if reading.0 >= wanted {
            return reading;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected at least {wanted} observation(s) of {metric} under \
             {dimensions} in {:?}, got {} with the container's own lines {:?}",
            row.namespace,
            reading.0,
            delivered_lines(router, arn).await
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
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
    ecs_ok(
        router,
        case,
        "CreateCluster",
        json!({ "clusterName": CLUSTER }),
    )
    .await;
    let execution = role(router, case, "liverolechangeexec").await;
    put_policy(
        router,
        case,
        "liverolechangeexec",
        "deliver-container-logs",
        &["logs:CreateLogStream", "logs:PutLogEvents"],
    )
    .await;
    (subnet, execution)
}

/// RULE: the policies in force on the task role at the instant a container's call is signed decide
/// that call, so a change a client makes to that role — a statement added, a document rewritten, a
/// statement taken back — decides the next pass of the task that was ALREADY RUNNING when the
/// change was made, with nothing re-registered or re-launched.
#[tokio::test]
async fn a_running_tasks_next_pass_follows_the_policies_in_force_on_its_role() {
    let case = "a live change to a running task's role";
    let (router, engine) = emulator();
    let (subnet, execution) = given_the_account(&router, &engine, case).await;

    for row in ROWS {
        role(&router, row.case, row.task_role).await;
        for (policy, actions) in row.policies {
            put_policy(&router, row.case, row.task_role, policy, actions).await;
        }
    }

    // The instant every read below asks around, taken once so every row's window is the same.
    let at = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is past the epoch")
            .as_secs(),
    )
    .expect("the epoch seconds fit");

    // Every row's task is launched FIRST and polled afterwards: the loops run in parallel in the
    // one emulator, so this suite waits for the slowest of them rather than for their sum.
    let mut launched: Vec<(&Row, String)> = Vec::new();
    for row in ROWS {
        register(&router, row, &execution).await;
        launched.push((row, run_task(&router, row, &subnet).await));
    }

    // The barrier: each row's loop has made several passes under the policies the launch found, so
    // what every later assertion is about is a task that is RUNNING and publishing.
    for (row, arn) in &launched {
        let case = row.case;
        let before = Row::result(row.reads_before);
        wait_for_samples(
            &router,
            row,
            arn,
            FLAG_READS,
            flag_dimensions(before),
            at,
            PASSES_BEFORE_THE_CHANGE,
        )
        .await;

        // Nothing has been published under the OTHER outcome yet: the change that would decide it
        // has not been made, and the two rows run the same program.
        let after = Row::result(row.reads_after);
        let (early, _) = published(
            &router,
            case,
            row.namespace,
            FLAG_READS,
            flag_dimensions(after),
            at,
        )
        .await;
        assert_eq!(
            early, 0.0,
            "case {case:?}: expected nothing published under {RESULT_DIMENSION}={after:?} in {:?} \
             before the change, got {early}",
            row.namespace
        );

        // The latency series carries a reading per pass exactly where the read was served, and the
        // reading is the one the value the account holds decides.
        let (latency, lowest) = published(
            &router,
            case,
            row.namespace,
            API_LATENCY,
            latency_dimensions(),
            at,
        )
        .await;
        let lines = delivered_lines(&router, arn).await;
        match row.reads_before {
            true => {
                assert!(
                    latency >= PASSES_BEFORE_THE_CHANGE,
                    "case {case:?}: expected at least {PASSES_BEFORE_THE_CHANGE} observation(s) \
                     of {API_LATENCY} in {:?} before the change, got {latency} with the \
                     container's own lines {lines:?}",
                    row.namespace
                );
                assert_eq!(
                    lowest,
                    Some(DEGRADED_LATENCY as f64),
                    "case {case:?}: expected every reading to be the one the degraded mode \
                     decides, got {lowest:?} with the container's own lines {lines:?}"
                );
                assert!(
                    !reported_a_refused_read(&lines),
                    "case {case:?}: expected no refused read while the role carried the \
                     statement, got the container's own lines {lines:?}"
                );
            }
            false => {
                assert_eq!(
                    latency, 0.0,
                    "case {case:?}: expected no {API_LATENCY} observation from passes that never \
                     read the mode, got {latency} with the container's own lines {lines:?}"
                );
                assert!(
                    reported_a_refused_read(&lines),
                    "case {case:?}: expected the container to report the read refused as \
                     {REFUSED_READ:?}, got its own lines {lines:?}"
                );
            }
        }
    }

    // The change itself: one IAM call per row on the role its RUNNING task names, and nothing
    // else — no revision rolled, no task launched, no container restarted.
    for (row, _) in &launched {
        row.change.apply(&router, row.case, row.task_role).await;
    }

    for (row, arn) in &launched {
        let case = row.case;
        let after = Row::result(row.reads_after);

        // The next passes of the SAME task follow the policies the change left in force.
        wait_for_samples(
            &router,
            row,
            arn,
            FLAG_READS,
            flag_dimensions(after),
            at,
            PASSES_AFTER_THE_CHANGE,
        )
        .await;

        if row.reads_after {
            // A pass whose read is now served publishes the latency the value it read decides, in
            // a series that was empty while the read was refused.
            let (latency, lowest) = wait_for_samples(
                &router,
                row,
                arn,
                API_LATENCY,
                latency_dimensions(),
                at,
                PASSES_AFTER_THE_CHANGE,
            )
            .await;
            let lines = delivered_lines(&router, arn).await;
            assert_eq!(
                lowest,
                Some(DEGRADED_LATENCY as f64),
                "case {case:?}: expected the {latency} reading(s) published after the change to \
                 be the one the degraded mode decides, got {lowest:?} with the container's own \
                 lines {lines:?}"
            );
            let reported_mode = format!("MODE={DEGRADED_MODE}");
            assert!(
                lines.contains(&reported_mode),
                "case {case:?}: expected the container to report the value it read after the \
                 change as {reported_mode:?}, got its own lines {lines:?}"
            );
        } else {
            // A pass whose read is now refused reports that refusal, which it had never reported
            // while the statement was in force.
            let deadline = Instant::now() + DEADLINE;
            loop {
                let lines = delivered_lines(&router, arn).await;
                if reported_a_refused_read(&lines) {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "case {case:?}: expected the container to report the read refused as \
                     {REFUSED_READ:?} once the statement was taken back, got its own lines \
                     {lines:?}"
                );
                tokio::time::sleep(LOOK_AGAIN_AFTER).await;
            }
        }
    }
}
