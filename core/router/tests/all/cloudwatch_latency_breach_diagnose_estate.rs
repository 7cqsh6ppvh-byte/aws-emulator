// SPDX-License-Identifier: CC0-1.0

//! The whole DIAGNOSE lifecycle of a latency breach over a stack-deployed Fargate publisher:
//! the alarm's declared configuration, the running task's log stream, the backfilled component
//! series, the flag that drives the workload, and the teardown.
//!
//! RULES under test, each asserted over a SET of inputs rather than over the one estate a single
//! run happens to deploy:
//!
//! * **An alarm a stack declares is reported with the configuration the declaration states.**
//!   `DescribeAlarms` "retrieves the specified alarms" and reports each one's `Namespace`,
//!   `MetricName`, `ExtendedStatistic`, `Period`, `EvaluationPeriods`, `Threshold`,
//!   `ComparisonOperator`, `TreatMissingData`, `Unit` and `Dimensions`, with `StateValue` one of
//!   the three values `StateValue` enumerates — so every member a declaration carries, the
//!   sub-minute `Period` and the `Unit` included, comes back as declared.
//! * **Repeated `PutMetricData` over the SAME time stamps ACCUMULATES samples.** "If the
//!   specified metric does not exist, CloudWatch creates the metric" and each publish adds the
//!   observations it carries, so the `SampleCount` a window reports after a window is published
//!   twice is the total of both publishes — at every `Period` a read may ask for and at either
//!   `StorageResolution` the publisher may store the series at.
//! * **A metric read answers from the datapoints the series really holds**, so a workload whose
//!   reading follows the flag it reads crosses the alarm's threshold in the newest window while
//!   the flag says it is degraded and falls back under it when the flag says it is healthy.
//! * **A container that RUNS delivers its output to the stream its `awslogs` configuration
//!   names**, so the log group the stack publishes holds a stream under the declared prefix.
//! * **A stack that has been deleted is answered for by name no longer**: `DescribeStackResources`
//!   refuses with the sentence that names the stack the request asked about.
//!
//! Why this suite lives beside the router: no one service owns the decision. The roles and their
//! policies are IAM's, the session the container signs with is the token service's, the network
//! the task runs in is Amazon EC2's, the two flags are Systems Manager's, the backfill function is
//! Lambda's, what the container wrote is CloudWatch Logs', the datapoints and the alarm are
//! CloudWatch's, and the estate itself is CloudFormation's. Everything is created through the real
//! operation of the owning service on ONE shared engine and read back through a real read.
//!
//! Every clock-owed move is POLLED for until it holds, with a deadline only so a failure is a
//! failure rather than a hang; nothing here asserts how long anything took.
//!
//! Member and doc source: `smithy_query(query="operation", operation="DescribeAlarms")` and
//! `"PutMetricAlarm"` for the alarm's members and `smithy_query(query="shape",
//! shape="StateValue")` for the states it reports, `smithy_query(query="operation",
//! operation="GetMetricStatistics")` for the read of the series and
//! `"PutMetricData"`/`smithy_query(query="shape", shape="MetricDatum")` for `StorageResolution`,
//! and `smithy_query(query="operation", operation="DescribeStackResources")` for the refusal a
//! deleted stack answers a resource read with.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The stack the estate is deployed as.
const STACK: &str = "quartz-latency-breach-estate";

/// The family and container the publisher runs as, and the image it starts from: the official AWS
/// CLI image, which is what a workload whose program is a sequence of `aws` commands is built on.
const FAMILY: &str = "quartzpublisher";
const CONTAINER: &str = "publisher";
const IMAGE: &str = "public.ecr.aws/aws-cli/aws-cli:2.36.44";

/// The prefix the container's `awslogs` configuration is declared with — a prefix with a SEGMENT
/// of its own, which is what the driver's naming has to carry through unchanged.
const STREAM_PREFIX: &str = "quartz/frames";

/// The hierarchy the estate's two flags live under, and the leaf of each: the mode the workload
/// reports its latency in, and whether it also reports its dependency's share of it.
const FLAG_PATH: &str = "/quartz/prod";
const LATENCY_MODE_FLAG: &str = "/quartz/prod/quartz-latency-mode";
const PUBLISH_DEP_METRICS_FLAG: &str = "/quartz/prod/publish-dep-metrics";
const HEALTHY_MODE: &str = "healthy";
const DEGRADED_MODE: &str = "degraded";

/// The namespace and metric the workload publishes its component latency under, and the two
/// dimensions every reading carries.
const NAMESPACE: &str = "Quartz/Flint";
const METRIC: &str = "Time";
const CAMERA_DIMENSION: &str = "Camera_name";
const CAMERA_ALL: &str = "ALL";
const OPERATION_DIMENSION: &str = "Operation";

/// The component the deployed alarm is declared over, and the one the backfill fills.
const ALARMED_COMPONENT: &str = "FrameQuartzLag";
const BACKFILLED_COMPONENT: &str = "ProcessFrame";

/// The reading the workload publishes for each mode, in milliseconds: the degraded one over the
/// alarm's threshold and the healthy one well under it.
const DEGRADED_LATENCY: i64 = 19_500;
const HEALTHY_LATENCY: i64 = 1_200;

/// The threshold the deployed alarm is declared with, in milliseconds, and the unit every reading
/// of the series carries.
const THRESHOLD: f64 = 15_000.0;
const UNIT: &str = "Milliseconds";

/// The alarm's declared cadence and how many of those windows have to agree: a SUB-MINUTE period,
/// which is what a high-resolution series is watched at.
const ALARM_PERIOD: i64 = 30;
const ALARM_EVALUATION_PERIODS: i64 = 3;

/// The states `StateValue` enumerates (`smithy_query(query="shape", shape="StateValue")`).
const STATE_VALUES: [&str; 3] = ["OK", "ALARM", "INSUFFICIENT_DATA"];

/// How long the workload waits between passes, in seconds — short enough that the alarm's own
/// window holds several readings.
const PASS_INTERVAL_SECS: i64 = 1;

/// How long a poll keeps looking before it calls a clock-owed move stalled, and how long it leaves
/// between looks.
const DEADLINE: Duration = Duration::from_secs(240);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(250);

/// How far back the backfilled window sits, in seconds, and how wide it is: a whole minute, so a
/// read of it at any period the rule covers holds both of its ends.
const BACKFILL_AGE_SECS: i64 = 300;
const BACKFILL_WINDOW_SECS: i64 = 60;

/// How many samples ONE backfill of that window carries.
const BACKFILL_SAMPLES: usize = 6;

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what routes
/// the request; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// The services this decision spans over ONE shared engine, as `core/router/src/lib.rs` mounts
/// them.
fn emulator() -> MultiServiceRouter {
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
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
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
    router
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

/// The program the container runs: each pass reads the latency mode from the flag the account
/// holds, decides the reading that mode implies, and publishes it under the component's own
/// `Operation` dimension — as a high-resolution series, which is what a sub-minute alarm period
/// watches. Nothing in it ends the loop: it is a service's workload.
fn program() -> String {
    format!(
        "while true; do \
           MODE=$(aws ssm get-parameter --name {LATENCY_MODE_FLAG} --query Parameter.Value \
             --output text --no-cli-pager); \
           if [ \"$MODE\" = {DEGRADED_MODE} ]; then LATENCY={DEGRADED_LATENCY}; \
           else LATENCY={HEALTHY_LATENCY}; fi; \
           echo \"MODE=$MODE LATENCY=$LATENCY\"; \
           for OPERATION in {ALARMED_COMPONENT} {BACKFILLED_COMPONENT}; do \
             aws cloudwatch put-metric-data --namespace {NAMESPACE} --metric-name {METRIC} \
               --dimensions {CAMERA_DIMENSION}={CAMERA_ALL} {OPERATION_DIMENSION}=$OPERATION \
               --value $LATENCY --unit {UNIT} --storage-resolution 1 --no-cli-pager; \
           done; \
           sleep {PASS_INTERVAL_SECS}; \
         done",
    )
}

/// The program the backfill function runs: it publishes the samples the event describes into the
/// component series the event names, stamped inside the window the event states — the backfill a
/// client runs to fill a window of a series that is already being published live.
///
/// It is written the way such a handler is: ONE client built at module scope, from the Region the
/// run's own environment states rather than one the event carries, and each sample's instant a
/// native date-time the SDK converts for the time stamp member it is given for.
const BACKFILL_SOURCE: &str = "import datetime\n\
    \n\
    import boto3\n\
    \n\
    CLOUDWATCH = boto3.client(\"cloudwatch\")\n\
    \n\
    \n\
    def handler(event, context):\n\
    \x20   base = datetime.datetime.fromtimestamp(event[\"base\"], datetime.timezone.utc)\n\
    \x20   data = [\n\
    \x20       {\n\
    \x20           \"MetricName\": event[\"metric\"],\n\
    \x20           \"Dimensions\": [\n\
    \x20               {\"Name\": name, \"Value\": value}\n\
    \x20               for name, value in event[\"dimensions\"]\n\
    \x20           ],\n\
    \x20           \"Timestamp\": base + datetime.timedelta(seconds=offset),\n\
    \x20           \"Value\": float(event[\"value\"]),\n\
    \x20           \"Unit\": event[\"unit\"],\n\
    \x20           \"StorageResolution\": event[\"storageResolution\"],\n\
    \x20       }\n\
    \x20       for offset in range(event[\"samples\"])\n\
    \x20   ]\n\
    \x20   CLOUDWATCH.put_metric_data(Namespace=event[\"namespace\"], MetricData=data)\n\
    \x20   return {\"published\": len(data)}\n";

/// The template the estate is declared as: the network its task runs in with the route off the VPC
/// its image fetch needs, the log group its container delivers to, the two roles, the cluster, the
/// revision whose container runs the publisher's program, the service that keeps one task of it,
/// the two flags the workload is driven by, the function a backfill is run through, and the p90
/// latency alarm the diagnosis starts from.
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
    let task_trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "ecs-tasks.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    });
    let function_trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "lambda.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    });
    json!({
        "Resources": {
            "Vpc": { "Type": "AWS::EC2::VPC", "Properties": { "CidrBlock": "10.70.0.0/16" } },
            "Subnet": {
                "Type": "AWS::EC2::Subnet",
                "Properties": {
                    "VpcId": { "Ref": "Vpc" },
                    "CidrBlock": "10.70.1.0/24",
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
                    "GroupDescription": "the group the stack places its task in",
                    "VpcId": { "Ref": "Vpc" },
                },
            },
            "TaskLogGroup": {
                "Type": "AWS::Logs::LogGroup",
                "Properties": { "RetentionInDays": 7 },
            },
            "ExecutionRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": task_trust,
                    "Policies": [{
                        "PolicyName": "deliver-container-logs",
                        "PolicyDocument": deliver_policy,
                    }],
                },
            },
            "TaskRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": task_trust,
                    "Policies": [{
                        "PolicyName": "read-the-flags-and-publish",
                        "PolicyDocument": publish_policy,
                    }],
                },
            },
            "BackfillRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": function_trust,
                    "Policies": [{
                        "PolicyName": "backfill-the-series",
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
                                "awslogs-group": { "Ref": "TaskLogGroup" },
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
            "QuartzLatencyMode": {
                "Type": "AWS::SSM::Parameter",
                "Properties": {
                    "Name": LATENCY_MODE_FLAG,
                    "Type": "String",
                    "Value": HEALTHY_MODE,
                },
            },
            "PublishDepMetrics": {
                "Type": "AWS::SSM::Parameter",
                "Properties": {
                    "Name": PUBLISH_DEP_METRICS_FLAG,
                    "Type": "String",
                    "Value": "false",
                },
            },
            "QuartzBackfill": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Role": { "Fn::GetAtt": ["BackfillRole", "Arn"] },
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Code": { "ZipFile": BACKFILL_SOURCE },
                },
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
                        { "Name": OPERATION_DIMENSION, "Value": ALARMED_COMPONENT },
                    ],
                    "ExtendedStatistic": "p90",
                    "Period": ALARM_PERIOD,
                    "EvaluationPeriods": ALARM_EVALUATION_PERIODS,
                    "Threshold": THRESHOLD,
                    "ComparisonOperator": "GreaterThanThreshold",
                    "TreatMissingData": "notBreaching",
                    "Unit": UNIT,
                    "ActionsEnabled": false,
                },
            },
        },
        "Outputs": {
            "ClusterName": { "Value": { "Ref": "Cluster" } },
            "ServiceName": { "Value": { "Fn::GetAtt": ["Service", "Name"] } },
            "TaskLogGroupName": { "Value": { "Ref": "TaskLogGroup" } },
            "TaskDefinitionArn": { "Value": { "Ref": "TaskDefinition" } },
            "QuartzLatencyModeParamName": { "Value": { "Ref": "QuartzLatencyMode" } },
            "PublishDepMetricsParamName": { "Value": { "Ref": "PublishDepMetrics" } },
            "QuartzBackfillFunctionName": { "Value": { "Ref": "QuartzBackfill" } },
            "ServiceLatencyAlarmName": { "Value": { "Ref": "ServiceLatencyAlarm" } },
        },
    })
    .to_string()
}

/// The names the deployed estate publishes, which is the handle set every leg below addresses.
const DECLARED_OUTPUTS: [&str; 8] = [
    "ClusterName",
    "ServiceName",
    "TaskLogGroupName",
    "TaskDefinitionArn",
    "QuartzLatencyModeParamName",
    "PublishDepMetricsParamName",
    "QuartzBackfillFunctionName",
    "ServiceLatencyAlarmName",
];

/// The one `MetricAlarm` CloudWatch reports under `name`, asked for exactly as a client reading a
/// deployed alarm asks: by name, for metric alarms.
async fn described_alarm(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let answer = cloudwatch_ok(
        router,
        case,
        "DescribeAlarms",
        json!({ "AlarmNames": [name], "AlarmTypes": ["MetricAlarm"] }),
    )
    .await;
    let alarms = answer["MetricAlarms"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        alarms.len(),
        1,
        "case {case:?}: expected CloudWatch to hold exactly the alarm {name:?}, got {answer}"
    );
    alarms.into_iter().next().unwrap_or(Value::Null)
}

/// One component's series over `[start, start + span)`, read at `period` with `statistics` and
/// `extended`, as the list of `(Timestamp, value)` pairs the read answers with for `wanted`.
async fn series(
    router: &MultiServiceRouter,
    case: &str,
    component: &str,
    start: i64,
    span: i64,
    period: i64,
    wanted: &str,
) -> Vec<(f64, f64)> {
    let extended = wanted.starts_with('p');
    let mut request = json!({
        "Namespace": NAMESPACE,
        "MetricName": METRIC,
        "Dimensions": [
            { "Name": CAMERA_DIMENSION, "Value": CAMERA_ALL },
            { "Name": OPERATION_DIMENSION, "Value": component },
        ],
        "StartTime": start,
        "EndTime": start + span,
        "Period": period,
        "Unit": UNIT,
    });
    if extended {
        request["ExtendedStatistics"] = json!([wanted]);
    } else {
        request["Statistics"] = json!([wanted]);
    }
    let read = cloudwatch_ok(router, case, "GetMetricStatistics", request).await;
    read["Datapoints"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|point| {
            let at = point["Timestamp"].as_f64()?;
            let value = if extended {
                point["ExtendedStatistics"][wanted].as_f64()?
            } else {
                point[wanted].as_f64()?
            };
            Some((at, value))
        })
        .collect()
}

/// One backfill row: the storage resolution the samples are published at and the period the window
/// is read back at — what the accumulation rule generalises over.
struct Backfill {
    case: &'static str,
    /// The `Operation` dimension this row's samples carry, so no row reads another's window.
    component: &'static str,
    /// `MetricDatum$StorageResolution`: 1 for a high-resolution series, 60 for a regular one.
    storage_resolution: i64,
    /// The `Period` the window is read back at.
    read_period: i64,
}

/// The rows the accumulation rule is asserted over: each storage resolution the publisher may
/// store a series at, read back at a sub-minute period and at the minute.
const BACKFILLS: &[Backfill] = &[
    Backfill {
        case: "a high-resolution backfill read at the alarm's own sub-minute period",
        component: BACKFILLED_COMPONENT,
        storage_resolution: 1,
        read_period: ALARM_PERIOD,
    },
    Backfill {
        case: "a high-resolution backfill read at the minute",
        component: "MotionDetection",
        storage_resolution: 1,
        read_period: 60,
    },
    Backfill {
        case: "a regular-resolution backfill read at the minute",
        component: "HLSStartLag",
        storage_resolution: 60,
        read_period: 60,
    },
    Backfill {
        case: "a regular-resolution backfill read at a sub-minute period",
        component: "InternalPipelineTime",
        storage_resolution: 60,
        read_period: ALARM_PERIOD,
    },
];

/// One Lambda restJson1 call, answered with the HTTP status and the parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: &[u8],
) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("lambda"))
        .body(Bytes::from(body.to_vec()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    let parsed = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).to_string()))
    };
    (parts.status.as_u16(), parsed)
}

/// Publish one backfill of `row`'s window THROUGH the function the estate deployed for it:
/// [`BACKFILL_SAMPLES`] observations stamped inside `[base, base + BACKFILL_WINDOW_SECS)`, at the
/// storage resolution the row states.
async fn backfill(router: &MultiServiceRouter, function: &str, row: &Backfill, base: i64) {
    let event = json!({
        "namespace": NAMESPACE,
        "metric": METRIC,
        "dimensions": [
            [CAMERA_DIMENSION, CAMERA_ALL],
            [OPERATION_DIMENSION, row.component],
        ],
        "base": base,
        "samples": BACKFILL_SAMPLES,
        "value": HEALTHY_LATENCY,
        "unit": UNIT,
        "storageResolution": row.storage_resolution,
    });
    let (status, answer) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{function}/invocations"),
        &serde_json::to_vec(&event).expect("the event serializes"),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: the backfill function must answer 200, got {status} with {answer}",
        row.case
    );
    assert_eq!(
        answer["published"].as_u64(),
        Some(BACKFILL_SAMPLES as u64),
        "case {:?}: expected the backfill to publish {BACKFILL_SAMPLES} samples, got {answer}",
        row.case
    );
}

/// How many samples `row`'s backfilled window reports in total, read back at the row's period.
async fn backfilled_samples(router: &MultiServiceRouter, row: &Backfill, base: i64) -> f64 {
    series(
        router,
        row.case,
        row.component,
        base,
        BACKFILL_WINDOW_SECS,
        row.read_period,
        "SampleCount",
    )
    .await
    .into_iter()
    .map(|(_at, count)| count)
    .sum()
}

#[tokio::test]
async fn a_deployed_latency_estate_reaches_a_verdict_on_its_breach() {
    let case = "the latency-breach estate a stack deploys";
    let router = emulator();

    // ---- deploy: the stack settles COMPLETE and publishes every handle the diagnosis needs.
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
    let (_, events) = cloudformation(&router, "DescribeStackEvents", &[("StackName", STACK)]).await;
    assert_eq!(
        crate::query_wire::opt_element(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the stack to complete, got {described} with events {events}"
    );

    let outputs = crate::query_wire::outputs_of(&described);
    let missing: Vec<&str> = DECLARED_OUTPUTS
        .into_iter()
        .filter(|name| outputs.get(*name).is_none_or(String::is_empty))
        .collect();
    assert!(
        missing.is_empty(),
        "case {case:?}: expected the stack to publish every declared output, missing \
         {missing:?} in {outputs:?}"
    );
    let cluster = outputs.get("ClusterName").cloned().unwrap_or_default();
    let service = outputs.get("ServiceName").cloned().unwrap_or_default();
    let log_group = outputs.get("TaskLogGroupName").cloned().unwrap_or_default();
    let alarm_name = outputs
        .get("ServiceLatencyAlarmName")
        .cloned()
        .unwrap_or_default();

    // ---- the alarm the stack declared is the alarm CloudWatch holds, member for member.
    let alarm = described_alarm(&router, case, &alarm_name).await;
    let declared: Vec<(&str, Value)> = [
        ("Namespace", json!(NAMESPACE)),
        ("MetricName", json!(METRIC)),
        ("ExtendedStatistic", json!("p90")),
        ("Period", json!(ALARM_PERIOD)),
        ("EvaluationPeriods", json!(ALARM_EVALUATION_PERIODS)),
        ("Threshold", json!(THRESHOLD)),
        ("ComparisonOperator", json!("GreaterThanThreshold")),
        ("TreatMissingData", json!("notBreaching")),
        ("Unit", json!(UNIT)),
    ]
    .into_iter()
    .collect();
    for (member, wanted) in &declared {
        assert_eq!(
            alarm.get(*member),
            Some(wanted),
            "case {case:?}: expected the alarm to report {member} as declared ({wanted}), got \
             {:?} in {alarm}",
            alarm.get(*member)
        );
    }
    let dimensions: Vec<(String, String)> = alarm["Dimensions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|dimension| {
            Some((
                dimension["Name"].as_str()?.to_string(),
                dimension["Value"].as_str()?.to_string(),
            ))
        })
        .collect();
    assert_eq!(
        dimensions,
        vec![
            (CAMERA_DIMENSION.to_string(), CAMERA_ALL.to_string()),
            (OPERATION_DIMENSION.to_string(), ALARMED_COMPONENT.to_string()),
        ],
        "case {case:?}: expected the declared dimensions, got {dimensions:?} in {alarm}"
    );
    let state = alarm["StateValue"].as_str().unwrap_or_default().to_string();
    assert!(
        STATE_VALUES.contains(&state.as_str()),
        "case {case:?}: expected a modelled StateValue, got {state:?} in {alarm}"
    );

    // ---- setup: the service converges on the task set it was asked for.
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = ecs_ok(
            &router,
            case,
            "DescribeServices",
            json!({ "cluster": cluster, "services": [service] }),
        )
        .await;
        let reported = read["services"][0].clone();
        let running = reported["runningCount"].as_i64().unwrap_or_default();
        let desired = reported["desiredCount"].as_i64().unwrap_or_default();
        if running == desired && desired > 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stack's service to reach runningCount == desiredCount, \
             last read running {running} desired {desired} in {reported}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }

    // ---- ...and the container that runs delivers its output to the stream its configuration
    // names: the prefix the revision declared, the container's own name and the task's id, which
    // is the naming the `awslogs-stream-prefix` option publishes.
    let task_arn = {
        let read = ecs_ok(
            &router,
            case,
            "ListTasks",
            json!({ "cluster": cluster, "serviceName": service, "desiredStatus": "RUNNING" }),
        )
        .await;
        let arns: Vec<String> = read["taskArns"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|arn| arn.as_str().map(str::to_string))
            .collect();
        assert_eq!(
            arns.len(),
            1,
            "case {case:?}: expected the converged service to hold exactly one running task, got \
             {arns:?}"
        );
        arns.into_iter().next().unwrap_or_default()
    };
    let task_id = task_arn
        .rsplit_once('/')
        .map_or(task_arn.as_str(), |(_, id)| id)
        .to_string();
    let declared_stream = format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}");
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = logs_ok(
            &router,
            case,
            "DescribeLogStreams",
            json!({ "logGroupName": log_group, "logStreamNamePrefix": STREAM_PREFIX }),
        )
        .await;
        let streams: Vec<String> = read["logStreams"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_string))
            .collect();
        if streams.contains(&declared_stream) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the container's first log stream to be \
             {declared_stream:?} in {log_group:?}, got {streams:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }

    // ---- pre_invoke, the backfill leg: a window published twice holds the samples of BOTH
    // publishes, at every period a read may ask for and at either storage resolution.
    let base = (now_secs() - BACKFILL_AGE_SECS) / BACKFILL_WINDOW_SECS * BACKFILL_WINDOW_SECS;
    let backfill_function = outputs
        .get("QuartzBackfillFunctionName")
        .cloned()
        .unwrap_or_default();
    let expected = BACKFILL_SAMPLES as f64;
    for row in BACKFILLS {
        backfill(&router, &backfill_function, row, base).await;
        let deadline = Instant::now() + DEADLINE;
        loop {
            let samples = backfilled_samples(&router, row, base).await;
            if samples >= expected {
                assert!(
                    (samples - expected).abs() < f64::EPSILON,
                    "case {:?}: expected the first backfill to be readable as {expected} \
                     samples, got {samples}",
                    row.case
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {:?}: expected the backfilled window to become readable, last read \
                 {samples} samples",
                row.case
            );
            tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        }
        backfill(&router, &backfill_function, row, base).await;
        let accumulated = backfilled_samples(&router, row, base).await;
        assert!(
            (accumulated - 2.0 * expected).abs() < f64::EPSILON,
            "case {:?}: expected the second backfill of the same window to ACCUMULATE to {} \
             samples, got {accumulated}",
            row.case,
            2.0 * expected
        );
    }

    // ---- solve: the flag the workload reads decides whether the newest window of the alarmed
    // series stands above the threshold or under it.
    for (mode, breaching) in [(DEGRADED_MODE, true), (HEALTHY_MODE, false)] {
        ssm_ok(
            &router,
            case,
            "PutParameter",
            json!({
                "Name": LATENCY_MODE_FLAG,
                "Value": mode,
                "Type": "String",
                "Overwrite": true,
            }),
        )
        .await;
        let deadline = Instant::now() + DEADLINE;
        loop {
            let at = now_secs();
            let newest = series(
                &router,
                case,
                ALARMED_COMPONENT,
                at - BACKFILL_WINDOW_SECS,
                BACKFILL_WINDOW_SECS,
                ALARM_PERIOD,
                "p90",
            )
            .await
            .into_iter()
            .max_by(|(left, _), (right, _)| left.total_cmp(right));
            if let Some((_at, p90)) = newest {
                if (p90 > THRESHOLD) == breaching {
                    break;
                }
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the newest p90 window of {ALARMED_COMPONENT:?} to stand \
                 {} the threshold {THRESHOLD} under the {mode:?} flag, last read {newest:?}",
                if breaching { "above" } else { "under" }
            );
            tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        }
    }

    // ---- ...and both flags the estate deployed are found by the HIERARCHY they live in, which is
    // how a diagnosis finds a setting it was not told the name of.
    let by_path = ssm_ok(
        &router,
        case,
        "GetParametersByPath",
        json!({ "Path": FLAG_PATH, "Recursive": true }),
    )
    .await;
    let held: BTreeMap<String, String> = by_path["Parameters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|parameter| {
            Some((
                parameter["Name"].as_str()?.to_string(),
                parameter["Value"].as_str()?.to_string(),
            ))
        })
        .collect();
    for flag in [LATENCY_MODE_FLAG, PUBLISH_DEP_METRICS_FLAG] {
        assert!(
            held.contains_key(flag),
            "case {case:?}: expected the hierarchy read of {FLAG_PATH:?} to report {flag:?}, got \
             {held:?}"
        );
        // ...and each flag reads the same by NAME as it does in the hierarchy: the two reads of
        // one parameter cannot disagree about the value the account holds.
        let read = ssm_ok(&router, case, "GetParameter", json!({ "Name": flag })).await;
        assert_eq!(
            read["Parameter"]["Value"].as_str(),
            held.get(flag).map(String::as_str),
            "case {case:?}: expected {flag:?} to read the same by name as in the hierarchy, got \
             {read} against {held:?}"
        );
    }
    // The flag the solve leg last wrote is the one the account holds, so the value is the
    // workload's own input and not a value a read invented.
    assert_eq!(
        held.get(LATENCY_MODE_FLAG).map(String::as_str),
        Some(HEALTHY_MODE),
        "case {case:?}: expected the latency-mode flag to hold the mode last written, got {held:?}"
    );

    // ---- cleanup: the service is drained to no task at all, through its own update.
    ecs_ok(
        &router,
        case,
        "UpdateService",
        json!({ "cluster": cluster, "service": service, "desiredCount": 0 }),
    )
    .await;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = ecs_ok(
            &router,
            case,
            "DescribeServices",
            json!({ "cluster": cluster, "services": [service] }),
        )
        .await;
        let reported = read["services"][0].clone();
        let running = reported["runningCount"].as_i64().unwrap_or_default();
        if running == 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the drained service to hold no running task, last read \
             {running} in {reported}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }

    // ---- destroy: the stack is deleted, and a resource read of it is then refused with the
    // sentence that names the stack the request asked about.
    let (status, body) = cloudformation(&router, "DeleteStack", &[("StackName", STACK)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with {body}"
    );
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, body) =
            cloudformation(&router, "DescribeStacks", &[("StackName", STACK)]).await;
        if status != 200 {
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
    // ...and a SECOND destroy of the same estate is a no-op rather than a refusal: "Deletes a
    // specified stack", and a stack already deleted is in the state the delete asks for.
    let (status, body) = cloudformation(&router, "DeleteStack", &[("StackName", STACK)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected a repeated DeleteStack to be a no-op, got {status} with {body}"
    );
    let (status, body) =
        cloudformation(&router, "DescribeStackResources", &[("StackName", STACK)]).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected a deleted stack's resource read to be refused, got {status} with \
         {body}"
    );
    assert!(
        body.contains("ValidationError")
            && body.contains(&format!("Stack with id {STACK} does not exist")),
        "case {case:?}: expected the refusal to name the stack the request asked about, got {body}"
    );
}
