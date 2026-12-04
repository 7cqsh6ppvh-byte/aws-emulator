// SPDX-License-Identifier: CC0-1.0

//! What a container's program PUBLISHES when it has to compose the identifier of what it
//! publishes itself, across the services the decision spans.
//!
//! RULE under test: a container of a running Amazon ECS task runs the program its launch names,
//! and a program that publishes a document whose identifier has a published FORM composes that
//! identifier out of the facilities its environment states the form in — `printf`, whose
//! conversion specification names the base, the field width and the padding of the value it
//! writes; `od`, which writes the bytes it is handed as the numbers its type names, and so
//! renders bytes that are no text as text; and `date`, which writes the instant it ran at in
//! the form the invocation asked for. A trace id is exactly such an identifier: "1", "the time
//! of the original request, in Unix epoch time, in 8 hexadecimal digits" and "a 96-bit
//! identifier … in 24 hexadecimal digits" (`PutTraceSegments`, trace ID format), which is what
//! the X-Ray documentation's own shell snippet composes with those three utilities. So the
//! segment such a program submits is INGESTED and the trace it belongs to is retrievable
//! (`GetTraceSummaries`) under the id the program itself reported.
//!
//! And the other way round: a value a form composed nothing of is EMPTY, so the document still
//! travels and the service that takes it refuses that document alone — HTTP 200 with the batch's
//! own refusals, which the CLI exits 0 for — so the program goes on to publish its counter while
//! NOTHING is ever retrievable for it. That contrast is the whole point of the suite: the
//! difference between a composed identifier and an empty one is invisible in the publish and
//! total in the read.
//!
//! Why this suite lives beside the router: nothing about the decision belongs to one service.
//! The role and its policies are IAM's records, the session is the token service's, the
//! parameter is Systems Manager's, the counter is CloudWatch's, the trace is X-Ray's and what
//! the container WROTE is CloudWatch Logs' — so all of them have to agree for the rule to hold.
//! Every resource below is created through the real operation of the service that owns it on ONE
//! shared engine, and everything asserted is read back through a real read: the container's
//! `exitCode` through `DescribeTasks`, its lines through `GetLogEvents`, the counter through
//! `GetMetricStatistics` and the trace through `GetTraceSummaries` and `BatchGetTraces`.
//!
//! The rows differ along what the rule generalises over: WHICH idiom composes the 96-bit part of
//! the identifier (a dump of the container's own random device, a digest of those bytes), whether
//! the stamp carries its sub-second part, and — the contrast — an idiom the session performs none
//! of, whose identifier is empty.
//!
//! Member and doc source: `smithy_query(query="operation", operation="PutTraceSegments")` for the
//! segment document's required fields and the trace id's form,
//! `smithy_query(query="operation", operation="GetTraceSummaries")` and
//! `smithy_query(query="operation", operation="BatchGetTraces")` for the reads that resolve it,
//! and `smithy_query(query="shape", shape="TaskDefinition")` for `taskRoleArn`.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The cluster every task below runs in.
const CLUSTER: &str = "composedtraceids";

/// The one container of every task definition below.
const CONTAINER: &str = "publisher";

/// The image the containers start from: the official AWS CLI image, which is what a workload
/// whose program is a sequence of `aws` commands is routinely built on.
const IMAGE: &str = "public.ecr.aws/aws-cli/aws-cli:2.36.44";

/// The log group every container delivers its output to, and the `awslogs-stream-prefix` every
/// revision configures.
const LOG_GROUP: &str = "/emulator/ecs/composed-trace-ids";
const STREAM_PREFIX: &str = "composed";

/// The parameter every row's program reads its configuration from, and the value the account
/// holds for it.
const PARAMETER: &str = "/flint/prod/quartz-latency-mode";
const PARAMETER_VALUE: &str = "degraded";

/// The metric every row's program publishes its own counter as, and the dimension it reports the
/// outcome of its submission under.
const METRIC: &str = "TraceWrites";
const RESULT_DIMENSION: &str = "Result";

/// The outcome the program reports for a submission the CLI exited 0 for.
const RESULT_OK: &str = "ok";

/// The task role every row's launch names, which carries every action its program's commands
/// need.
const TASK_ROLE: &str = "composedtraceidspublisher";

/// The subsegment every row's document carries, and the span its root covers — the shape an
/// instrumented workload's own frame has.
const SUBSEGMENT: &str = "QuartzAPI";
const ROOT_SPAN_SECS: i64 = 21;
const SUBSEGMENT_START_SECS: i64 = 2;

/// How long a poll keeps looking before it calls a clock-owed move stalled, and how long it
/// leaves between looks. Generous on purpose: the wait ends on the CONDITION, and the deadline is
/// only there so a move that never happens fails the test instead of hanging it.
const DEADLINE: Duration = Duration::from_secs(180);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(150);

/// The period a metric read aggregates into, and the span every read asks for around the publish —
/// both generous, so a read is never a race with the clock.
const PERIOD_SECS: i64 = 60;
const WINDOW_SECS: i64 = 300;

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request; the signature itself is the emulator's to verify.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Every service this suite drives, on ONE shared engine.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
        Arc::clone(&engine),
    ));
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
    router.register_service(service_com_amazonaws_xray_awsxray::EmulatedService::new(
        Arc::clone(&engine),
    ));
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

/// One CloudWatch Logs call that has to succeed.
async fn logs_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let (status, answer) = rpc(
        router,
        "logs",
        "application/x-amz-json-1.1",
        "Logs_20140328",
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: logs {operation} must answer 200, got {status} with {answer}"
    );
    answer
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

/// One X-Ray call that has to succeed: that service serves `restJson1`, so the operation is its
/// own URI and the body is JSON.
async fn xray_ok(router: &MultiServiceRouter, case: &str, uri: &str, body: Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", format!("xray.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("xray"))
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("the test body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = serde_json::from_slice(&payload).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: xray {uri} must answer 200, got {status} with {parsed}"
    );
    parsed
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

/// Create the role `name`, trusted by that principal, through IAM's own API.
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

/// Attach an inline policy to `role_name` allowing `actions` on every resource.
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

/// One row: how the program composes the 96-bit part of its trace id, and what that makes of the
/// publish and the read.
struct Row {
    case: &'static str,
    /// The family its revision is registered under.
    family: &'static str,
    /// The namespace its counter is published into and the `name` its segment carries — one per
    /// row, so each row's reads are about its own task alone.
    namespace: &'static str,
    service_name: &'static str,
    /// The command substitution the 96-bit part of the identifier comes out of.
    identifier: &'static str,
    /// The command substitution the instant the document is stamped with comes out of.
    stamp: &'static str,
    /// Whether the identifier that composes is one the trace can be retrieved under — false for
    /// the row whose idiom this session performs none of, whose identifier is empty.
    retrievable: bool,
}

const ROWS: &[Row] = &[
    Row {
        // The idiom the X-Ray documentation's own shell snippet uses.
        case: "an identifier dumped out of the container's own random device",
        family: "composeddumped",
        namespace: "flint/composed/dumped",
        service_name: "FlintMotionDetectionDumped",
        identifier: "$(dd if=/dev/urandom bs=12 count=1 2>/dev/null | od -An -tx1 \
                      | tr -d ' \\t\\n')",
        stamp: "$(date +%s)",
        retrievable: true,
    },
    Row {
        case: "an identifier digested out of those bytes, stamped to the nanosecond",
        family: "composeddigested",
        namespace: "flint/composed/digested",
        service_name: "FlintMotionDetectionDigested",
        identifier: "$(dd if=/dev/urandom bs=32 count=1 2>/dev/null | sha256sum | cut -c1-24)",
        stamp: "$(date +%s)",
        retrievable: true,
    },
    Row {
        // The contrast: the 96-bit part is composed by a command this session has no program
        // for, so it is EMPTY — and everything up to the read looks exactly like the rows above.
        case: "an identifier composed by a command this session performs none of",
        family: "composedunperformed",
        namespace: "flint/composed/unperformed",
        service_name: "FlintMotionDetectionUnperformed",
        identifier: "$(definitely-not-a-utility --hex 12)",
        stamp: "$(date +%s)",
        retrievable: false,
    },
];

/// The program one row's container runs: it reads the parameter the account holds, COMPOSES the
/// identifier and the stamp of the frame it is about to publish, submits that frame as one
/// segment carrying its downstream subsegment, and publishes its own counter under the outcome of
/// the submission — the shape an instrumented workload's own program has.
///
/// It reports the identifier it composed on its own output, so the read below can ask X-Ray for
/// exactly the trace the program said it submitted rather than for whatever is there.
fn program(row: &Row) -> String {
    format!(
        "MODE=$(aws ssm get-parameter --name {PARAMETER} --output text); \
         echo \"MODE=$MODE\"; \
         NOW={stamp}; \
         TRACE_ID=\"1-$(printf '%08x' $NOW)-{identifier}\"; \
         ROOT_ID=$(dd if=/dev/urandom bs=8 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\t\\n'); \
         SUB_ID=$(dd if=/dev/urandom bs=8 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\t\\n'); \
         echo \"TRACE_ID=$TRACE_ID\"; \
         DOC=$(cat <<EOF\n\
         {{\"name\":\"{service}\",\"id\":\"$ROOT_ID\",\"trace_id\":\"$TRACE_ID\",\
         \"start_time\":$NOW,\"end_time\":$((NOW+{span})),\
         \"subsegments\":[{{\"id\":\"$SUB_ID\",\"name\":\"{SUBSEGMENT}\",\
         \"start_time\":$((NOW+{offset})),\"end_time\":$((NOW+{span})),\
         \"namespace\":\"remote\"}}]}}\n\
         EOF\n\
         ); \
         echo \"DOC=$DOC\"; \
         if OUT=$(aws xray put-trace-segments --trace-segment-documents \"$DOC\" \
         --output text); \
         then RESULT={RESULT_OK}; else RESULT=denied; fi; \
         echo \"OUT=$OUT\"; \
         aws cloudwatch put-metric-data --namespace {namespace} --metric-name {METRIC} \
         --value 1 --unit Count --dimensions {RESULT_DIMENSION}=$RESULT; \
         echo \"RESULT=$RESULT\"; \
         exit 41",
        stamp = row.stamp,
        identifier = row.identifier,
        service = row.service_name,
        namespace = row.namespace,
        span = ROOT_SPAN_SECS,
        offset = SUBSEGMENT_START_SECS,
    )
}

/// Register one revision of `row`'s family whose single essential container runs `program`
/// through a shell and delivers its output through the `awslogs` driver.
async fn register(router: &MultiServiceRouter, case: &str, row: &Row, execution_role_arn: &str) {
    ecs_ok(
        router,
        case,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": execution_role_arn,
            "taskRoleArn": format!(
                "arn:aws:iam::{}:role/{TASK_ROLE}",
                engine::emulator_account_id()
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

/// `RunTask` one Fargate task of `family` in `subnet`, and answer its ARN.
async fn run_task(router: &MultiServiceRouter, case: &str, family: &str, subnet: &str) -> String {
    let answer = ecs_ok(
        router,
        case,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": family,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": { "subnets": [subnet], "assignPublicIp": "ENABLED" }
            },
        }),
    )
    .await;
    let tasks = answer["tasks"].as_array().cloned().unwrap_or_default();
    let task = tasks.first().unwrap_or_else(|| {
        panic!("case {case:?}: expected RunTask to place one task, got {answer}")
    });
    task["taskArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a taskArn, got {task}"))
        .to_string()
}

/// The lines the container of the task `task_arn` has delivered to its own `awslogs` stream so
/// far, and none at all while the driver has opened no stream for it yet — which is what a read
/// of a stream before the container's first line answers.
async fn delivered_lines(router: &MultiServiceRouter, task_arn: &str) -> Vec<String> {
    let task_id = task_arn.rsplit('/').next().unwrap_or_default();
    let (status, read) = rpc(
        router,
        "logs",
        "application/x-amz-json-1.1",
        "Logs_20140328",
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

/// The value a line `NAME=<value>` carries, and `None` when no line names it.
fn reported(lines: &[String], name: &str) -> Option<String> {
    lines
        .iter()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .map(str::to_string)
}

/// Look again until the container has reported the line `NAME=…`, and answer every line it has
/// delivered by then, beside the task as `DescribeTasks` reports it.
///
/// The CONDITION is polled rather than a span slept for: the line the program writes AFTER its
/// submission is what makes that submission certainly made, whether or not the run goes on to
/// claim an exit status of its own.
async fn once_reported(
    router: &MultiServiceRouter,
    case: &str,
    task_arn: &str,
    name: &str,
) -> (Vec<String>, Value) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let lines = delivered_lines(router, task_arn).await;
        let task = ecs_ok(
            router,
            case,
            "DescribeTasks",
            json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
        )
        .await;
        let task = task["tasks"][0].clone();
        if reported(&lines, name).is_some() {
            return (lines, task);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the container never reported {name:?}; delivered {lines:?} with \
             {task}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// How many observations the metric holds under `Result=<result>` in `namespace`, as a client
/// reads them: every datapoint's `SampleCount`, summed over the window around `at`.
async fn published_samples(
    router: &MultiServiceRouter,
    case: &str,
    namespace: &str,
    result: &str,
    at: i64,
) -> f64 {
    let read = cloudwatch_ok(
        router,
        case,
        "GetMetricStatistics",
        json!({
            "Namespace": namespace,
            "MetricName": METRIC,
            "Dimensions": [{ "Name": RESULT_DIMENSION, "Value": result }],
            "StartTime": at - WINDOW_SECS,
            "EndTime": at + WINDOW_SECS,
            "Period": PERIOD_SECS,
            "Statistics": ["SampleCount"],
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

/// The traces X-Ray holds for the service `name`, as a client asks for them: the summaries a
/// `service("<name>")` filter answers over the window around `at`.
async fn traced_summaries(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    at: i64,
) -> Vec<Value> {
    let read = xray_ok(
        router,
        case,
        "/TraceSummaries",
        json!({
            "StartTime": at - WINDOW_SECS,
            "EndTime": at + WINDOW_SECS,
            "FilterExpression": format!("service(\"{name}\")"),
        }),
    )
    .await;
    read["TraceSummaries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The segment documents X-Ray holds under the trace `id`, as `BatchGetTraces` answers them.
async fn traced_documents(router: &MultiServiceRouter, case: &str, id: &str) -> Vec<String> {
    let read = xray_ok(router, case, "/Traces", json!({ "TraceIds": [id] })).await;
    read["Traces"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .flat_map(|trace| trace["Segments"].as_array().cloned().unwrap_or_default())
        .filter_map(|segment| segment["Document"].as_str().map(str::to_string))
        .collect()
}

/// Whether `id` has the form `PutTraceSegments` publishes for a trace id: "1", "the time of the
/// original request, in Unix epoch time, in 8 hexadecimal digits" and "a 96-bit identifier …
/// in 24 hexadecimal digits".
fn is_trace_id(id: &str) -> bool {
    let mut parts = id.split('-');
    let (version, instant, unique) = match (parts.next(), parts.next(), parts.next(), parts.next())
    {
        (Some(version), Some(instant), Some(unique), None) => (version, instant, unique),
        _ => return false,
    };
    version == "1"
        && instant.len() == 8
        && unique.len() == 24
        && instant.chars().chain(unique.chars()).all(|digit| {
            digit.is_ascii_digit() || ('a'..='f').contains(&digit)
        })
}

/// Everything a launch below needs, each created through the API of the service that owns it.
/// Answers the subnet and the EXECUTION role's ARN.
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
    logs_ok(
        router,
        case,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    ssm_ok(
        router,
        case,
        "PutParameter",
        json!({ "Name": PARAMETER, "Value": PARAMETER_VALUE, "Type": "String" }),
    )
    .await;
    ecs_ok(
        router,
        case,
        "CreateCluster",
        json!({ "clusterName": CLUSTER }),
    )
    .await;
    let execution = role(router, case, "composedtraceidsexec").await;
    grant(
        router,
        case,
        "composedtraceidsexec",
        "deliver-container-logs",
        &["logs:CreateLogStream", "logs:PutLogEvents"],
    )
    .await;
    role(router, case, TASK_ROLE).await;
    grant(
        router,
        case,
        TASK_ROLE,
        "publish-read-and-trace",
        &[
            "cloudwatch:PutMetricData",
            "ssm:GetParameter",
            "xray:PutTraceSegments",
            "xray:PutTelemetryRecords",
        ],
    )
    .await;
    (subnet, execution)
}

/// RULE: a program composes the identifier of what it publishes out of the conversions, the dump
/// and the clock its environment states that identifier's form in, so the frame it submits is
/// retrievable under the id it reported — and an identifier a form composed nothing of is empty,
/// which the publish does not notice and the read answers nothing for.
#[tokio::test]
async fn a_containers_program_composes_the_identifier_of_the_frame_it_publishes() {
    let case = "the container's own composed trace id";
    let (router, engine) = emulator();
    let (subnet, execution) = given_the_account(&router, &engine, case).await;

    // The instant the reads below ask their window around, read once.
    let at = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is past the epoch")
            .as_secs(),
    )
    .expect("the epoch seconds fit");

    // Every row's task is launched FIRST and polled afterwards: the runs happen in parallel in the
    // one emulator, so the suite waits for the longest of them rather than for their sum.
    let mut launched: Vec<(&Row, String)> = Vec::new();
    for row in ROWS {
        register(&router, row.case, row, &execution).await;
        let task_arn = run_task(&router, row.case, row.family, &subnet).await;
        launched.push((row, task_arn));
    }

    for (row, task_arn) in &launched {
        let case = row.case;
        // The line the program writes after its submission is what makes that submission made.
        let (lines, task) = once_reported(&router, case, task_arn, "RESULT").await;

        // What the program READ, and what it reported about its submission: the CLI exits 0 for a
        // batch the service took, whether or not the document in it was one the service could
        // index.
        assert!(
            reported(&lines, "MODE")
                .as_deref()
                .is_some_and(|read| read.contains(PARAMETER_VALUE)),
            "case {case:?}: expected the program to report the parameter's value \
             {PARAMETER_VALUE:?} among what the read answered, got {lines:?}"
        );
        assert_eq!(
            reported(&lines, "RESULT").as_deref(),
            Some(RESULT_OK),
            "case {case:?}: expected the program to report {RESULT_OK:?}, got {lines:?}"
        );

        // What it PUBLISHED: one observation under the outcome it reported, which is the same
        // either way — the publish cannot tell a composed identifier from an empty one.
        let published = published_samples(&router, case, row.namespace, RESULT_OK, at).await;
        assert_eq!(
            published, 1.0,
            "case {case:?}: expected one observation of {METRIC} under \
             {RESULT_DIMENSION}={RESULT_OK:?} in {:?}, got {published}",
            row.namespace
        );

        // The identifier it COMPOSED, as the program itself reported it.
        let identifier = reported(&lines, "TRACE_ID")
            .unwrap_or_else(|| panic!("case {case:?}: expected a reported TRACE_ID, got {lines:?}"));
        assert_eq!(
            is_trace_id(&identifier),
            row.retrievable,
            "case {case:?}: expected the identifier {identifier:?} to have the published form: \
             {}",
            row.retrievable
        );

        // What it TRACED: the frame is retrievable under exactly that id, carrying the subsegment
        // the document named — and a frame whose identifier is empty is retrievable under none.
        let summaries = traced_summaries(&router, case, row.service_name, at).await;
        if !row.retrievable {
            assert!(
                summaries.is_empty(),
                "case {case:?}: expected no trace for {:?}, whose identifier was composed by \
                 nothing, got {summaries:?}",
                row.service_name
            );
            assert_eq!(
                task["containers"][0]["exitCode"].as_i64(),
                None,
                "case {case:?}: expected a run that reached a command this session has no \
                 program for to claim no exit status, got {task}"
            );
            continue;
        }
        let ids: Vec<&str> = summaries
            .iter()
            .filter_map(|summary| summary["Id"].as_str())
            .collect();
        assert_eq!(
            ids,
            vec![identifier.as_str()],
            "case {case:?}: expected exactly the trace the program said it submitted, got \
             {summaries:?}; the container wrote {lines:?}"
        );
        let documents = traced_documents(&router, case, &identifier).await;
        assert!(
            documents
                .iter()
                .any(|document| document.contains(SUBSEGMENT)),
            "case {case:?}: expected the stored frame to carry its {SUBSEGMENT:?} subsegment, \
             got {documents:?}"
        );
    }
}
