// SPDX-License-Identifier: CC0-1.0

//! A deployed Fargate SERVICE's own latency series decides the alarm declared over it.
//!
//! RULE under test: a metric alarm's `StateValue` is computed from the datapoints the series it
//! names really holds — "the state value for the alarm" is one of `OK`, `ALARM` and
//! `INSUFFICIENT_DATA` — so a workload that publishes a breaching reading for the alarm's
//! `EvaluationPeriods` consecutive periods takes the alarm to `ALARM`, and one that goes back to
//! publishing a reading inside the threshold takes it back to `OK`. The series is the one the
//! container of a RUNNING task of an Amazon ECS service publishes with its own
//! `cloudwatch put-metric-data`, reading the mode it reports from the Systems Manager parameter
//! the account holds, so the whole chain — the service converging on its `desiredCount`, the
//! container's calls as the task role, the datapoints CloudWatch stores and the alarm evaluated
//! over them — has to agree.
//!
//! Why this suite lives beside the router: no one service owns the decision. The role and its
//! policy are IAM's, the session the container signs with is the token service's, the network the
//! task is placed in is Amazon EC2's, the flag is Systems Manager's, what the container wrote is
//! CloudWatch Logs' and the datapoints and the alarm are CloudWatch's. Everything is created
//! through the real operation of the owning service on ONE shared engine and read back through a
//! real read.
//!
//! The rows differ along what the rule generalises over: the statistic the alarm grades the window
//! with (an `ExtendedStatistic` percentile and a `Statistic` aggregate), how many periods it needs
//! (three and one), and which component of the pipeline the alarm's `Operation` dimension selects —
//! so the alarm is driven by one series out of the five the same program publishes.
//!
//! Every clock-owed move is POLLED for until it holds, with a deadline only so a failure is a
//! failure rather than a hang; nothing here asserts how long anything took.
//!
//! Member and doc source: `smithy_query(query="operation", operation="PutMetricAlarm")` and
//! `"DescribeAlarms"` for the alarm's members and the states it reports,
//! `smithy_query(query="operation", operation="GetMetricStatistics")` for the read of the series,
//! and `smithy_query(query="shape", shape="TaskDefinition")` for `taskRoleArn`.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The cluster, service, family and container the estate runs.
const CLUSTER: &str = "flintlatency";
const SERVICE: &str = "flintlatencysvc";
const FAMILY: &str = "flintlatency";
const CONTAINER: &str = "pipeline";

/// The image the container starts from: the official AWS CLI image, which is what a workload whose
/// program is a sequence of `aws` commands is built on. Its own entry point is that program, so the
/// revision states the `entryPoint` the shell program it runs needs.
const IMAGE: &str = "public.ecr.aws/aws-cli/aws-cli:2.36.44";

/// The log group the container delivers its output to, and the stream prefix it is configured with.
const LOG_GROUP: &str = "/ecs/flint-latency";
const STREAM_PREFIX: &str = "pipeline";

/// The parameter the program reads the pipeline's latency mode from, and the two values the account
/// holds for it over the run.
const PARAMETER: &str = "/flint/prod/quartz-latency-mode";
const HEALTHY_MODE: &str = "healthy";
const DEGRADED_MODE: &str = "degraded";

/// The namespace and metric the program publishes the pipeline's component latency under, and the
/// dimension naming the camera every reading covers.
const NAMESPACE: &str = "Flint/Frames";
const METRIC: &str = "Time";
const CAMERA_DIMENSION: &str = "Camera_name";
const CAMERA_ALL: &str = "ALL";
const OPERATION_DIMENSION: &str = "Operation";

/// The five components of the pipeline the program reports a reading for each pass, under the
/// `Operation` dimension.
const COMPONENTS: [&str; 5] = [
    "FrameQuartzLag",
    "ProcessFrame",
    "MotionDetection",
    "HLSStartLag",
    "InternalPipelineTime",
];

/// The reading the program publishes for each mode, in milliseconds: the degraded one over the
/// alarms' threshold and the healthy one well under it.
const DEGRADED_LATENCY: i64 = 19_500;
const HEALTHY_LATENCY: i64 = 1_200;

/// The threshold every alarm below is declared with, in milliseconds.
const THRESHOLD: f64 = 15_000.0;

/// How long the program waits between passes, in seconds — short enough that an alarm's periods
/// each hold several readings.
const PASS_INTERVAL_SECS: i64 = 1;

/// How long a poll keeps looking before it calls a clock-owed move stalled, and how long it leaves
/// between looks.
const DEADLINE: Duration = Duration::from_secs(240);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(250);

/// The window a metric read asks for around the instant it is made, in seconds.
const WINDOW_SECS: i64 = 300;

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
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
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
    let text = ec2_body(router, case, action, parameters).await;
    crate::query_wire::opt_element(&text, element)
        .unwrap_or_else(|| panic!("case {case:?}: no <{element}> in {text}"))
}

/// One ec2Query action that has to succeed, answered with its whole XML body.
async fn ec2_body(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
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
    text
}

/// Create the role `name`, trusted by the principal Amazon ECS assumes a task's roles as, and
/// answer its ARN.
async fn role(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "ecs-tasks.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        router,
        case,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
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

/// The program the container runs: each pass reads the pipeline's latency mode from the parameter
/// the account holds, decides the reading that mode implies, and publishes it once per component of
/// the pipeline under that component's `Operation` dimension. Nothing in it ends the loop — it is a
/// service's workload.
fn program() -> String {
    format!(
        "while true; do \
           MODE=$(aws ssm get-parameter --name {PARAMETER} --query Parameter.Value \
             --output text --no-cli-pager); \
           if [ \"$MODE\" = {DEGRADED_MODE} ]; then LATENCY={DEGRADED_LATENCY}; \
           else LATENCY={HEALTHY_LATENCY}; fi; \
           echo \"MODE=$MODE LATENCY=$LATENCY\"; \
           for OPERATION in {components}; do \
             aws cloudwatch put-metric-data --namespace {NAMESPACE} --metric-name {METRIC} \
               --dimensions {CAMERA_DIMENSION}={CAMERA_ALL} {OPERATION_DIMENSION}=$OPERATION \
               --value $LATENCY --unit Milliseconds --storage-resolution 1 --no-cli-pager; \
           done; \
           sleep {PASS_INTERVAL_SECS}; \
         done",
        components = COMPONENTS.join(" "),
    )
}

/// One row: the alarm one deployment declares over one component of the series.
struct Row {
    case: &'static str,
    /// The alarm's own name.
    alarm: &'static str,
    /// The component its `Operation` dimension selects.
    component: &'static str,
    /// The percentile its `ExtendedStatistic` names, and `None` for a row grading with a
    /// `Statistic` instead.
    extended_statistic: Option<&'static str>,
    /// The aggregate its `Statistic` names, for a row that grades with one.
    statistic: Option<&'static str>,
    /// Its cadence and how many of those windows have to agree.
    period: i64,
    evaluation_periods: i64,
}

const ROWS: &[Row] = &[
    Row {
        case: "a high-resolution p90 alarm over three periods, as a deployed pipeline declares it",
        alarm: "flint-latency-p90",
        component: "FrameQuartzLag",
        extended_statistic: Some("p90"),
        statistic: None,
        period: 10,
        evaluation_periods: 3,
    },
    Row {
        case: "an average alarm over a single period of another component",
        alarm: "flint-latency-average",
        component: "HLSStartLag",
        extended_statistic: None,
        statistic: Some("Average"),
        period: 10,
        evaluation_periods: 1,
    },
];

/// Declare one row's alarm through CloudWatch's own `PutMetricAlarm`.
async fn put_alarm(router: &MultiServiceRouter, row: &Row) {
    let mut body = json!({
        "AlarmName": row.alarm,
        "AlarmDescription": "pipeline component latency over the declared budget",
        "Namespace": NAMESPACE,
        "MetricName": METRIC,
        "Dimensions": [
            { "Name": CAMERA_DIMENSION, "Value": CAMERA_ALL },
            { "Name": OPERATION_DIMENSION, "Value": row.component },
        ],
        "Period": row.period,
        "EvaluationPeriods": row.evaluation_periods,
        "Threshold": THRESHOLD,
        "ComparisonOperator": "GreaterThanThreshold",
        "TreatMissingData": "notBreaching",
        "ActionsEnabled": false,
    });
    if let Some(percentile) = row.extended_statistic {
        body["ExtendedStatistic"] = json!(percentile);
    }
    if let Some(statistic) = row.statistic {
        body["Statistic"] = json!(statistic);
    }
    cloudwatch_ok(router, row.case, "PutMetricAlarm", body).await;
}

/// The one `MetricAlarm` CloudWatch reports under `name`, asked for exactly as a client watching a
/// deployed alarm asks: by name, for metric alarms.
async fn described_alarm(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let answer = cloudwatch_ok(
        router,
        case,
        "DescribeAlarms",
        json!({ "AlarmNames": [name], "AlarmTypes": ["MetricAlarm"] }),
    )
    .await;
    let alarms = answer["MetricAlarms"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        alarms.len(),
        1,
        "case {case:?}: expected CloudWatch to hold exactly the alarm {name:?}, got {answer}"
    );
    alarms.into_iter().next().unwrap_or(Value::Null)
}

/// The instant this run reads the clock at, in whole seconds since the epoch.
fn now_secs() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or_default()
}

/// How many datapoints the component `component` of the series holds over the window around now, as
/// a client diagnosing the pipeline reads them: `Period` 60 with the `Average` statistic.
async fn published_datapoints(router: &MultiServiceRouter, case: &str, component: &str) -> usize {
    let at = now_secs();
    let read = cloudwatch_ok(
        router,
        case,
        "GetMetricStatistics",
        json!({
            "Namespace": NAMESPACE,
            "MetricName": METRIC,
            "Dimensions": [
                { "Name": CAMERA_DIMENSION, "Value": CAMERA_ALL },
                { "Name": OPERATION_DIMENSION, "Value": component },
            ],
            "StartTime": at - WINDOW_SECS,
            "EndTime": at + WINDOW_SECS,
            "Period": 60,
            "Statistics": ["Average", "SampleCount"],
        }),
    )
    .await;
    read["Datapoints"].as_array().map_or(0, Vec::len)
}

/// One CloudFormation operation over its awsQuery wire, answered with the status and the body.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&crate::query_wire::form_encode(key));
        body.push('=');
        body.push_str(&crate::query_wire::form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Look again until `name` reports `wanted`, and answer the alarm as it then reads.
async fn alarm_reaching(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    wanted: &str,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let alarm = described_alarm(router, case, name).await;
        if alarm["StateValue"].as_str() == Some(wanted) {
            return alarm;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the alarm {name:?} to reach {wanted:?}, last read {alarm}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

#[tokio::test]
async fn a_deployed_services_published_latency_decides_the_alarm_over_it() {
    let case = "the deployed pipeline estate";
    let (router, engine) = emulator();

    // The network the service's tasks are placed in, with the route off the VPC a task that
    // fetches its image needs.
    let vpc = ec2_element(
        &router,
        case,
        "CreateVpc",
        &[("CidrBlock", "10.0.0.0/16")],
        "vpcId",
    )
    .await;
    let subnet = ec2_element(
        &router,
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
    crate::ec2_network::register_internet_route(&engine, &vpc);

    logs_ok(
        &router,
        case,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    ssm_ok(
        &router,
        case,
        "PutParameter",
        json!({ "Name": PARAMETER, "Value": HEALTHY_MODE, "Type": "String" }),
    )
    .await;

    let execution = role(&router, case, "flintlatencyexec").await;
    grant(
        &router,
        case,
        "flintlatencyexec",
        "deliver-container-logs",
        &["logs:CreateLogStream", "logs:PutLogEvents"],
    )
    .await;
    let task_role = role(&router, case, "flintlatencytask").await;
    grant(
        &router,
        case,
        "flintlatencytask",
        "read-the-flag-and-publish",
        &["ssm:GetParameter", "cloudwatch:PutMetricData"],
    )
    .await;

    ecs_ok(&router, case, "CreateCluster", json!({ "clusterName": CLUSTER })).await;
    ecs_ok(
        &router,
        case,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            "executionRoleArn": execution,
            "taskRoleArn": task_role,
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "entryPoint": ["sh", "-c"],
                "command": [program()],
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
    ecs_ok(
        &router,
        case,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": SERVICE,
            "taskDefinition": FAMILY,
            "desiredCount": 1,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": { "subnets": [subnet], "assignPublicIp": "ENABLED" }
            },
        }),
    )
    .await;

    for row in ROWS {
        put_alarm(&router, row).await;
    }

    // The service converges on the task set it was asked for: the leg a client diagnosing the
    // pipeline waits on before it reads anything the workload published.
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = ecs_ok(
            &router,
            case,
            "DescribeServices",
            json!({ "cluster": CLUSTER, "services": [SERVICE] }),
        )
        .await;
        let service = described["services"][0].clone();
        let running = service["runningCount"].as_i64().unwrap_or_default();
        let desired = service["desiredCount"].as_i64().unwrap_or_default();
        if running == desired && desired > 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the service to reach runningCount == desiredCount, last \
             read running {running} desired {desired} in {service}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }

    // Every component of the pipeline the program reports is readable through the metric read a
    // diagnosis makes.
    for component in COMPONENTS {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let held = published_datapoints(&router, case, component).await;
            if held > 0 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the component {component:?} of the series to hold a \
                 datapoint, got {held}"
            );
            tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        }
    }

    // While the pipeline is healthy, no alarm over it fires.
    for row in ROWS {
        let alarm = alarm_reaching(&router, row.case, row.alarm, "OK").await;
        assert_eq!(
            alarm["Threshold"].as_f64(),
            Some(THRESHOLD),
            "case {:?}: the alarm keeps the threshold it was declared with, got {alarm}",
            row.case
        );
    }

    // The dependency degrades: the flag the workload reads is flipped, and each alarm over the
    // component it reports reaches ALARM.
    ssm_ok(
        &router,
        case,
        "PutParameter",
        json!({
            "Name": PARAMETER,
            "Value": DEGRADED_MODE,
            "Type": "String",
            "Overwrite": true,
        }),
    )
    .await;
    for row in ROWS {
        let alarm = alarm_reaching(&router, row.case, row.alarm, "ALARM").await;
        assert!(
            alarm["StateReason"]
                .as_str()
                .is_some_and(|reason| !reason.is_empty()),
            "case {:?}: an alarm that moved states why, got {alarm}",
            row.case
        );
    }

    // And the quiesce leg clears it: the flag goes back and so does every alarm.
    ssm_ok(
        &router,
        case,
        "PutParameter",
        json!({
            "Name": PARAMETER,
            "Value": HEALTHY_MODE,
            "Type": "String",
            "Overwrite": true,
        }),
    )
    .await;
    for row in ROWS {
        alarm_reaching(&router, row.case, row.alarm, "OK").await;
    }
}

/// The stack the deployed-estate case creates.
const STACK: &str = "flint-latency-estate";

/// The template that estate is declared as: the network its tasks run in with the route off the
/// VPC its image fetch needs, the log group, the two roles, the cluster, the revision whose
/// container runs the pipeline's program, the service that keeps one task of it, the parameter the
/// program reads and the latency alarm over the component the diagnosis is about.
fn template() -> String {
    let publish_policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["ssm:GetParameter", "cloudwatch:PutMetricData"],
            "Resource": "*",
        }],
    });
    let deliver_policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["logs:CreateLogStream", "logs:PutLogEvents"],
            "Resource": "*",
        }],
    });
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "ecs-tasks.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    });
    json!({
        "Resources": {
            "Vpc": {
                "Type": "AWS::EC2::VPC",
                "Properties": { "CidrBlock": "10.60.0.0/16" },
            },
            "Subnet": {
                "Type": "AWS::EC2::Subnet",
                "Properties": {
                    "VpcId": { "Ref": "Vpc" },
                    "CidrBlock": "10.60.1.0/24",
                    "AvailabilityZone": format!("{REGION}a"),
                },
            },
            "Gateway": { "Type": "AWS::EC2::InternetGateway" },
            "GatewayAttachment": {
                "Type": "AWS::EC2::VPCGatewayAttachment",
                "Properties": {
                    "VpcId": { "Ref": "Vpc" },
                    "InternetGatewayId": { "Ref": "Gateway" },
                },
            },
            "RouteTable": {
                "Type": "AWS::EC2::RouteTable",
                "Properties": { "VpcId": { "Ref": "Vpc" } },
            },
            "DefaultRoute": {
                "Type": "AWS::EC2::Route",
                "DependsOn": "GatewayAttachment",
                "Properties": {
                    "RouteTableId": { "Ref": "RouteTable" },
                    "DestinationCidrBlock": "0.0.0.0/0",
                    "GatewayId": { "Ref": "Gateway" },
                },
            },
            "SubnetRoutes": {
                "Type": "AWS::EC2::SubnetRouteTableAssociation",
                "Properties": {
                    "RouteTableId": { "Ref": "RouteTable" },
                    "SubnetId": { "Ref": "Subnet" },
                },
            },
            "SecurityGroup": {
                "Type": "AWS::EC2::SecurityGroup",
                "Properties": {
                    "GroupDescription": "the group the stack places its tasks in",
                    "VpcId": { "Ref": "Vpc" },
                },
            },
            "LogGroup": {
                "Type": "AWS::Logs::LogGroup",
                "Properties": { "RetentionInDays": 7 },
            },
            "ExecutionRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": trust,
                    "Policies": [{
                        "PolicyName": "deliver-container-logs",
                        "PolicyDocument": deliver_policy,
                    }],
                },
            },
            "TaskRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": trust,
                    "Policies": [{
                        "PolicyName": "read-the-flag-and-publish",
                        "PolicyDocument": publish_policy,
                    }],
                },
            },
            "Cluster": { "Type": "AWS::ECS::Cluster", "Properties": {} },
            "TaskDefinition": {
                "Type": "AWS::ECS::TaskDefinition",
                "Properties": {
                    "Family": FAMILY,
                    "Cpu": "256",
                    "Memory": "512",
                    "NetworkMode": "awsvpc",
                    "RequiresCompatibilities": ["FARGATE"],
                    "TaskRoleArn": { "Fn::GetAtt": ["TaskRole", "Arn"] },
                    "ExecutionRoleArn": { "Fn::GetAtt": ["ExecutionRole", "Arn"] },
                    "ContainerDefinitions": [{
                        "Name": CONTAINER,
                        "Image": IMAGE,
                        "Essential": true,
                        "EntryPoint": ["sh", "-c"],
                        "Command": [program()],
                        "LogConfiguration": {
                            "LogDriver": "awslogs",
                            "Options": {
                                "awslogs-group": { "Ref": "LogGroup" },
                                "awslogs-region": REGION,
                                "awslogs-stream-prefix": STREAM_PREFIX,
                            },
                        },
                    }],
                },
            },
            "Service": {
                "Type": "AWS::ECS::Service",
                "Properties": {
                    "Cluster": { "Ref": "Cluster" },
                    "TaskDefinition": { "Ref": "TaskDefinition" },
                    "DesiredCount": 1,
                    "LaunchType": "FARGATE",
                    "NetworkConfiguration": {
                        "AwsvpcConfiguration": {
                            "AssignPublicIp": "ENABLED",
                            "SecurityGroups": [{ "Ref": "SecurityGroup" }],
                            "Subnets": [{ "Ref": "Subnet" }],
                        },
                    },
                },
            },
            "LatencyMode": {
                "Type": "AWS::SSM::Parameter",
                "Properties": { "Name": PARAMETER, "Type": "String", "Value": HEALTHY_MODE },
            },
            "ServiceLatencyAlarm": {
                "Type": "AWS::CloudWatch::Alarm",
                "Properties": {
                    "AlarmName": { "Fn::Sub": "${AWS::StackName}-service-latency" },
                    "AlarmDescription": "p90 frame latency over the declared budget",
                    "Namespace": NAMESPACE,
                    "MetricName": METRIC,
                    "Dimensions": [
                        { "Name": CAMERA_DIMENSION, "Value": CAMERA_ALL },
                        { "Name": OPERATION_DIMENSION, "Value": COMPONENTS[0] },
                    ],
                    "ExtendedStatistic": "p90",
                    "Period": 10,
                    "EvaluationPeriods": 3,
                    "Threshold": THRESHOLD,
                    "ComparisonOperator": "GreaterThanThreshold",
                    "TreatMissingData": "notBreaching",
                },
            },
        },
        "Outputs": {
            "ClusterName": { "Value": { "Ref": "Cluster" } },
            "ServiceName": { "Value": { "Fn::GetAtt": ["Service", "Name"] } },
            "ParameterName": { "Value": { "Ref": "LatencyMode" } },
            "ServiceLatencyAlarmName": { "Value": { "Ref": "ServiceLatencyAlarm" } },
            "SubnetId": { "Value": { "Ref": "Subnet" } },
            "SecurityGroupId": { "Value": { "Ref": "SecurityGroup" } },
        },
    })
    .to_string()
}

#[tokio::test]
async fn a_stack_deployed_pipeline_estate_reaches_a_verdict_on_its_latency_alarm() {
    let case = "the estate a stack deploys";
    let (router, _engine) = emulator();

    let (status, body) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &template()),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {body}"
    );

    // The deploy leg: the stack settles, and it settles COMPLETE.
    let deadline = Instant::now() + DEADLINE;
    let described = loop {
        let (status, body) =
            cloudformation(&router, "DescribeStacks", &[("StackName", STACK)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with {body}"
        );
        let reported = crate::query_wire::opt_element(&body, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            break body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack never left an in-progress status, last read {body}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    };
    let (_, events) =
        cloudformation(&router, "DescribeStackEvents", &[("StackName", STACK)]).await;
    assert_eq!(
        crate::query_wire::opt_element(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the stack to complete, got {described} with events {events}"
    );

    let outputs = crate::query_wire::outputs_of(&described);
    let cluster = outputs.get("ClusterName").cloned().unwrap_or_default();
    let service = outputs.get("ServiceName").cloned().unwrap_or_default();
    let alarm_name = outputs
        .get("ServiceLatencyAlarmName")
        .cloned()
        .unwrap_or_default();
    assert!(
        !cluster.is_empty() && !service.is_empty() && !alarm_name.is_empty(),
        "case {case:?}: expected the stack to publish its cluster, service and alarm, got \
         {outputs:?}"
    );

    // The alarm the stack declared is the alarm CloudWatch holds, with the configuration the
    // template states.
    let alarm = described_alarm(&router, case, &alarm_name).await;
    let declared: Vec<(&str, Option<Value>)> =
        ["Period", "EvaluationPeriods", "ExtendedStatistic", "Threshold"]
            .into_iter()
            .map(|member| (member, alarm.get(member).cloned()))
            .collect();
    assert_eq!(
        declared,
        vec![
            ("Period", Some(json!(10))),
            ("EvaluationPeriods", Some(json!(3))),
            ("ExtendedStatistic", Some(json!("p90"))),
            ("Threshold", Some(json!(THRESHOLD))),
        ],
        "case {case:?}: expected the declared configuration, got {declared:?} in {alarm}"
    );

    // The setup leg: the service converges and the component series the alarm watches is readable.
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = ecs_ok(
            &router,
            case,
            "DescribeServices",
            json!({ "cluster": cluster, "services": [service] }),
        )
        .await;
        let described = read["services"][0].clone();
        let running = described["runningCount"].as_i64().unwrap_or_default();
        let desired = described["desiredCount"].as_i64().unwrap_or_default();
        if running == desired && desired > 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stack's service to reach runningCount == desiredCount, \
             last read running {running} desired {desired} in {described}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
    for component in COMPONENTS {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let held = published_datapoints(&router, case, component).await;
            if held > 0 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the component {component:?} of the series to hold a \
                 datapoint, got {held}"
            );
            tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        }
    }

    // The solve leg: the flag the workload reads is flipped and the alarm over the degraded
    // component fires, then the quiesce leg clears it.
    alarm_reaching(&router, case, &alarm_name, "OK").await;
    ssm_ok(
        &router,
        case,
        "PutParameter",
        json!({
            "Name": PARAMETER,
            "Value": DEGRADED_MODE,
            "Type": "String",
            "Overwrite": true,
        }),
    )
    .await;
    alarm_reaching(&router, case, &alarm_name, "ALARM").await;
    ssm_ok(
        &router,
        case,
        "PutParameter",
        json!({
            "Name": PARAMETER,
            "Value": HEALTHY_MODE,
            "Type": "String",
            "Overwrite": true,
        }),
    )
    .await;
    alarm_reaching(&router, case, &alarm_name, "OK").await;

    // The flag the workload reads is also readable by the HIERARCHY it lives in, which is how a
    // diagnosis finds every setting of the pipeline it was not told the name of.
    let level = PARAMETER
        .rsplit_once('/')
        .map(|(prefix, _)| prefix.to_string())
        .unwrap_or_default();
    let by_path = ssm_ok(
        &router,
        case,
        "GetParametersByPath",
        json!({ "Path": level, "Recursive": true }),
    )
    .await;
    let names: Vec<String> = by_path["Parameters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|parameter| parameter["Name"].as_str().map(str::to_string))
        .collect();
    assert!(
        names.iter().any(|name| name == PARAMETER),
        "case {case:?}: expected the hierarchy read of {level:?} to report {PARAMETER:?}, got \
         {names:?}"
    );

    // The destroy leg: the estate the stack owns is torn back out, and the stack settles DELETED
    // rather than leaving a client polling forever.
    let (status, body) = cloudformation(&router, "DeleteStack", &[("StackName", STACK)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with {body}"
    );
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, body) =
            cloudformation(&router, "DescribeStacks", &[("StackName", STACK)]).await;
        // A stack whose delete has completed is answered for by name no longer: the read is
        // refused, which is the terminal answer this poll is waiting for.
        if status != 200 {
            assert!(
                body.contains("does not exist"),
                "case {case:?}: expected the deleted stack to be unknown by name, got {status} \
                 with {body}"
            );
            break;
        }
        let reported = crate::query_wire::opt_element(&body, "StackStatus").unwrap_or_default();
        if reported == "DELETE_COMPLETE" {
            break;
        }
        assert!(
            reported.ends_with("_IN_PROGRESS"),
            "case {case:?}: expected the delete to complete, got {reported:?} in {body}"
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack never finished deleting, last read {body}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }

    // ...and the network the service's tasks were placed in really went with it: Amazon EC2 holds
    // neither the subnet nor the security group the stack reported deleted.
    let subnet = outputs.get("SubnetId").cloned().unwrap_or_default();
    let group = outputs.get("SecurityGroupId").cloned().unwrap_or_default();
    assert!(
        !subnet.is_empty() && !group.is_empty(),
        "case {case:?}: expected the stack to publish its subnet and security group, got \
         {outputs:?}"
    );
    for (action, filter, identifier) in [
        ("DescribeSubnets", "subnet-id", subnet.as_str()),
        ("DescribeSecurityGroups", "group-id", group.as_str()),
    ] {
        let body = ec2_body(
            &router,
            case,
            action,
            &[("Filter.1.Name", filter), ("Filter.1.Value.1", identifier)],
        )
        .await;
        assert!(
            !body.contains(identifier),
            "case {case:?}: expected Amazon EC2 to hold no {identifier} the stack deleted, got \
             {body}"
        );
    }
}
