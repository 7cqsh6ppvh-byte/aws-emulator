// SPDX-License-Identifier: CC0-1.0

//! A `PercentChangeInCapacity` step scaling policy over the capacity an ECS service is RUNNING,
//! and the movement it makes SETTLING so the policy's cooldown window can be computed.
//!
//! RULE, in two halves a client needs both of:
//!
//! * a `REPLICA` service whose launch type is `FARGATE` and whose revision's network mode is
//!   `awsvpc` CONVERGES on the count it was created with, in a network the caller created
//!   itself: `Service$runningCount` ("the number of tasks in the cluster that are in the RUNNING
//!   state") rises to `Service$desiredCount` and its `PRIMARY` deployment reports
//!   `Deployment$desiredCount` == `Deployment$runningCount` with `Deployment$rolloutState`
//!   `COMPLETED` ("When the service reaches a steady state, the deployment transitions to a
//!   COMPLETED state"). That running capacity is what the next adjustment is computed from;
//! * a capacity movement a policy makes is recorded as a scaling activity that SETTLES: its
//!   `Description` is the fixed sentence "Setting desired count to <N>." for the capacity the
//!   policy computed, and once the owning service holds that capacity the activity reaches a
//!   TERMINAL `ScalingActivityStatusCode` — `Successful` for a capacity that landed, out of
//!   [Pending, InProgress, Successful, Overridden, Unfulfilled, Failed] — with an `EndTime`
//!   ("the Unix timestamp for when the scaling activity ended") at or after its `StartTime`. So
//!   the wait the policy asks for, "the amount of time, in seconds, to wait for a previous
//!   scaling activity to take effect" (`StepScalingPolicyConfiguration$Cooldown`), is a window a
//!   client can compute — `EndTime` plus that `Cooldown` — and no later movement of the same
//!   target starts inside it.
//!
//! What the rows generalise over is the ARITHMETIC that reads that running capacity: a
//! `PercentChangeInCapacity` step moves the capacity by that percentage OF the capacity the
//! resource holds, taken toward zero, and never by nothing — raised to
//! `MinAdjustmentMagnitude`, "the minimum value to scale by when the adjustment type is
//! PercentChangeInCapacity", whenever that floor is the larger of the two. The rows cross which
//! of the two decides the magnitude (the floor, the percentage itself, the one-unit floor a
//! policy that names no magnitude still has) and the DIRECTION the movement goes, each with its
//! own starting capacity. The numbers are inputs; the rule is what every row asserts.
//!
//! Why this suite is here rather than beside one service's own: the chain spans five services
//! over one engine — Amazon EC2 holds the VPC, subnet, gateway and security group the caller
//! created and the tasks are placed in, IAM the execution role the revision names, Amazon ECS
//! runs the tasks and reports the counts, CloudWatch grades the datapoint that moves the alarm,
//! and Application Auto Scaling computes the movement and records the activity — which is what
//! `build_router` assembles.
//!
//! Each row is its own test, so the rows wait for their estates side by side rather than one
//! after another.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element readers this test crate keeps for awsQuery suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{element, form_encode, opt_element};

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The ECS cluster, task-definition family, container and service every row creates. Each row
/// builds its own emulator, so the names are the same from row to row.
const CLUSTER: &str = "percentstep";
const FAMILY: &str = "percentstepfamily";
const CONTAINER: &str = "app";
const SERVICE: &str = "web";

/// The capacity window the scalable target is registered with. Both bounds leave every row's
/// movement room, so no row's capacity is held at a bound.
const MIN_CAPACITY: i64 = 1;
const MAX_CAPACITY: i64 = 20;

/// The metric the alarm watches, in a customer namespace so every datapoint goes over the wire
/// exactly as a client's does, and the threshold a step's interval is a difference from.
const METRIC_NAMESPACE: &str = "Emulator/PercentStep";
const METRIC_NAME: &str = "Load";
const THRESHOLD: f64 = 50.0;

/// How far past the threshold each published datapoint is, in the direction of the breach.
const BREACH: f64 = 25.0;

/// The alarm's evaluation cadence, in seconds: the shortest CloudWatch grades an alarm at, so
/// the window that grades a just-published datapoint rolls past it promptly.
const ALARM_PERIOD: i64 = 10;

/// The policy every row puts, and the alarm whose `AlarmActions` name it.
const POLICY: &str = "percent-step";
const ALARM: &str = "percent-step-alarm";

/// The wait the policy asks for, in seconds: long enough that the window opened by the first
/// movement's `EndTime` is the one every later reading of the log is judged against.
const COOLDOWN: i32 = 180;

/// The terminal `ScalingActivityStatusCode` of a movement whose capacity the owning service
/// took on, out of the enum's own values [Pending, InProgress, Successful, Overridden,
/// Unfulfilled, Failed].
const SUCCESSFUL: &str = "Successful";

/// `Deployment$rolloutState` of a rollout that has reached its steady state, out of that enum's
/// own values [COMPLETED, FAILED, IN_PROGRESS].
const ROLLOUT_COMPLETED: &str = "COMPLETED";

/// How often a poll re-reads, and how long it keeps trying.
///
/// Generous: every leg of the chain is owed by a clock — the tasks coming up, the alarm's
/// evaluation, the execution that follows, the fulfilment that ends the activity — and each poll
/// stops the instant its own condition holds, so the deadline only turns a failure into a
/// failure rather than a hang. Nothing is waited out by sleeping for it.
const POLL: Duration = Duration::from_millis(200);
const BUDGET: Duration = Duration::from_secs(240);

/// How many further invocations the breach is kept up for once the movement has settled.
///
/// A COUNT rather than a span: each round publishes the datapoint the alarm goes on breaching and
/// gives the clock a poll to act on, so a policy that ignored the wait it asked for would have
/// stepped the capacity again by the end of them. Nothing here is waited out by sleeping for it,
/// and the assertion the rounds feed judges the instants the activities themselves carry.
const BREACH_ROUNDS_INSIDE_THE_WINDOW: usize = 10;

/// One row: the capacity the service starts at, the percentage step the policy takes, the
/// magnitude floor it names (if any), and the capacity those two come to.
struct Row {
    case: &'static str,
    /// The `desiredCount` the service is created with, inside the registered window.
    starting: i64,
    /// The `ScalingAdjustment` of the policy's single step, read as a percentage — negative to
    /// remove capacity.
    percent: i64,
    /// `MinAdjustmentMagnitude`, where the policy names one.
    magnitude: Option<i64>,
    /// The capacity the movement must land on, which is what its activity's `Description` names.
    scaled: i64,
}

/// What the ECS service reports about itself and about the rollout a client waits on.
#[derive(Debug, PartialEq, Eq)]
struct Counts {
    desired: i64,
    running: i64,
    /// The `PRIMARY` deployment's own counts and terminal state.
    deployment_desired: i64,
    deployment_running: i64,
    rollout_state: String,
}

impl Counts {
    /// What a service holding `count` tasks in a steady state reports.
    fn settled_at(count: i64) -> Self {
        Self {
            desired: count,
            running: count,
            deployment_desired: count,
            deployment_running: count,
            rollout_state: ROLLOUT_COMPLETED.to_string(),
        }
    }
}

/// The `Authorization` header a call carries while the router authenticates nothing: the
/// credential scope, which is what names the target service and its Region.
fn credential_scope(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0"
    )
}

/// One emulator: every service the production router assembles, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<aws_emulator_router::InMemoryEngine> =
        Arc::new(aws_emulator_router::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// One `awsJson1_1` call that must succeed, answered with the parsed body.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: Value,
    case: &str,
) -> Value {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", &host)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", credential_scope(signing_name))
        .body(Bytes::from(body.to_string().into_bytes()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = serde_json::from_slice(&payload)
        .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }));
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} {parsed}"
    );
    parsed
}

/// One Amazon ECS call.
async fn ecs(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    json_call(
        router,
        "ecs",
        "AmazonEC2ContainerServiceV20141113",
        operation,
        body,
        case,
    )
    .await
}

/// One Application Auto Scaling call.
async fn aas(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    json_call(
        router,
        "application-autoscaling",
        "AnyScaleFrontendService",
        operation,
        body,
        case,
    )
    .await
}

/// One CloudWatch call.
async fn cloudwatch(
    router: &MultiServiceRouter,
    operation: &str,
    body: Value,
    case: &str,
) -> Value {
    json_call(
        router,
        "monitoring",
        "GraniteServiceVersion20100801",
        operation,
        body,
        case,
    )
    .await
}

/// One `awsQuery`/`ec2Query` call that must succeed, answered with its XML body.
async fn query_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, &str)],
    case: &str,
) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", &host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", credential_scope(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected {action} to answer 200, got {status} {text}"
    );
    text
}

/// One Amazon EC2 call.
async fn ec2(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, &str)],
    case: &str,
) -> String {
    query_call(router, "ec2", "2016-11-15", action, params, case).await
}

/// One IAM call.
async fn iam(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, &str)],
    case: &str,
) -> String {
    query_call(router, "iam", "2010-05-08", action, params, case).await
}

/// The network a row's tasks are placed in, as Amazon EC2 minted it for the caller.
struct Network {
    subnet: String,
    /// The VPC's own default security group, which is the group the placement names.
    security_group: Option<String>,
}

/// Create the VPC, the public subnet and the gateway route a caller builds for itself, through
/// Amazon EC2's own API, and take that VPC's default security group.
async fn network(router: &MultiServiceRouter, case: &str) -> Network {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", "10.80.0.0/24")], case).await,
        "vpcId",
    );
    let zone = format!("{REGION}a");
    let subnet = element(
        &ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", "10.80.0.0/28"),
                ("AvailabilityZone", zone.as_str()),
            ],
            case,
        )
        .await,
        "subnetId",
    );
    // "To use an internet gateway, your subnet's route table must contain a route that directs
    // internet-bound traffic to the internet gateway" — the path Amazon ECS reads off these
    // records for the image the container runs, so the subnet is a public one.
    let gateway = element(
        &ec2(router, "CreateInternetGateway", &[], case).await,
        "internetGatewayId",
    );
    ec2(
        router,
        "AttachInternetGateway",
        &[
            ("InternetGatewayId", gateway.as_str()),
            ("VpcId", vpc.as_str()),
        ],
        case,
    )
    .await;
    let route_table = element(
        &ec2(router, "CreateRouteTable", &[("VpcId", vpc.as_str())], case).await,
        "routeTableId",
    );
    ec2(
        router,
        "AssociateRouteTable",
        &[
            ("RouteTableId", route_table.as_str()),
            ("SubnetId", subnet.as_str()),
        ],
        case,
    )
    .await;
    ec2(
        router,
        "CreateRoute",
        &[
            ("RouteTableId", route_table.as_str()),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", gateway.as_str()),
        ],
        case,
    )
    .await;
    let groups = ec2(
        router,
        "DescribeSecurityGroups",
        &[
            ("Filter.1.Name", "vpc-id"),
            ("Filter.1.Value.1", vpc.as_str()),
            ("Filter.2.Name", "group-name"),
            ("Filter.2.Value.1", "default"),
        ],
        case,
    )
    .await;
    Network {
        subnet,
        security_group: opt_element(&groups, "groupId"),
    }
}

/// The task execution role the revision names — "the task execution role that grants the Amazon
/// ECS container agent permission to make Amazon Web Services API calls on your behalf" —
/// created through IAM's own API with the trust policy an Amazon ECS task role carries.
async fn execution_role(router: &MultiServiceRouter, case: &str) -> String {
    let document = json!({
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
        "CreateRole",
        &[
            ("RoleName", "percentstep-execution"),
            ("AssumeRolePolicyDocument", document.as_str()),
        ],
        case,
    )
    .await;
    element(&created, "Arn")
}

/// The three identity members of the `ecs` scalable target: "ecs:service:DesiredCount — The task
/// count of an ECS service".
fn target() -> Value {
    json!({
        "ServiceNamespace": "ecs",
        "ResourceId": format!("service/{CLUSTER}/{SERVICE}"),
        "ScalableDimension": "ecs:service:DesiredCount",
    })
}

/// Build the estate one row scales: the caller's own network, the execution role, the cluster,
/// the `FARGATE`/`awsvpc` revision and the service created at the row's starting count.
async fn given_estate(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let network = network(router, case).await;
    let role = execution_role(router, case).await;
    ecs(
        router,
        "CreateCluster",
        json!({ "clusterName": CLUSTER }),
        case,
    )
    .await;
    ecs(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": role,
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": "public.ecr.aws/docker/library/busybox:1.36",
                "essential": true,
                // A program that stays up, so the task it runs stays RUNNING.
                "command": ["sh", "-c", "sleep 3600"],
            }],
        }),
        case,
    )
    .await;
    ecs(
        router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": SERVICE,
            "taskDefinition": FAMILY,
            "desiredCount": row.starting,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": [network.subnet],
                    "securityGroups": network.security_group.iter().collect::<Vec<_>>(),
                    // The task's own public address, which is what makes the internet gateway
                    // its subnet routes through a path to the image's registry.
                    "assignPublicIp": "ENABLED",
                }
            },
        }),
        case,
    )
    .await;
}

/// Register the scalable target, put the row's percentage step policy and the alarm that invokes
/// it.
async fn given_policy(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let mut registration = target();
    registration["MinCapacity"] = json!(MIN_CAPACITY);
    registration["MaxCapacity"] = json!(MAX_CAPACITY);
    aas(router, "RegisterScalableTarget", registration, case).await;

    let mut configuration = json!({
        "AdjustmentType": "PercentChangeInCapacity",
        "MetricAggregationType": "Maximum",
        "Cooldown": COOLDOWN,
        // "If the metric value is above the breach threshold, the lower bound is inclusive
        // [...] Otherwise, it's exclusive": the step of a scale out is an interval of the
        // difference ABOVE the threshold, and a scale in's of the difference below it.
        "StepAdjustments": [if row.percent >= 0 {
            json!({ "MetricIntervalLowerBound": 0.0, "ScalingAdjustment": row.percent })
        } else {
            json!({ "MetricIntervalUpperBound": 0.0, "ScalingAdjustment": row.percent })
        }],
    });
    if let Some(magnitude) = row.magnitude {
        configuration["MinAdjustmentMagnitude"] = json!(magnitude);
    }
    let mut request = target();
    request["PolicyName"] = json!(POLICY);
    request["PolicyType"] = json!("StepScaling");
    request["StepScalingPolicyConfiguration"] = configuration;
    let put = aas(router, "PutScalingPolicy", request, case).await;
    let policy_arn = put["PolicyARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a PolicyARN, got {put}"))
        .to_string();

    // The alarm a client wires itself: its `AlarmActions` name the policy's ARN, which is "the
    // actions to execute when this alarm transitions to the ALARM state from any other state".
    let comparison = if row.percent >= 0 {
        "GreaterThanThreshold"
    } else {
        "LessThanThreshold"
    };
    cloudwatch(
        router,
        "PutMetricAlarm",
        json!({
            "AlarmName": ALARM,
            "Namespace": METRIC_NAMESPACE,
            "MetricName": METRIC_NAME,
            "Statistic": "Maximum",
            "Period": ALARM_PERIOD,
            "EvaluationPeriods": 1,
            "DatapointsToAlarm": 1,
            "Threshold": THRESHOLD,
            "ComparisonOperator": comparison,
            "TreatMissingData": "notBreaching",
            "AlarmActions": [policy_arn],
        }),
        case,
    )
    .await;
}

/// Publish one datapoint on the side of the threshold this row's step is an interval of, the way
/// a client does on every probe so its alarm reaches `ALARM` and stays there.
async fn publish(router: &MultiServiceRouter, row: &Row) {
    let value = if row.percent >= 0 {
        THRESHOLD + BREACH
    } else {
        THRESHOLD - BREACH
    };
    cloudwatch(
        router,
        "PutMetricData",
        json!({
            "Namespace": METRIC_NAMESPACE,
            "MetricData": [{
                "MetricName": METRIC_NAME,
                "Value": value,
            }],
        }),
        row.case,
    )
    .await;
}

/// What the ECS service and the `PRIMARY` deployment of it report right now.
async fn counts(router: &MultiServiceRouter, case: &str) -> Counts {
    let described = ecs(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [SERVICE] }),
        case,
    )
    .await;
    let service = &described["services"][0];
    let primary = service["deployments"]
        .as_array()
        .and_then(|deployments| {
            deployments
                .iter()
                .find(|deployment| deployment["status"] == json!("PRIMARY"))
        })
        .cloned()
        .unwrap_or(Value::Null);
    Counts {
        desired: service["desiredCount"].as_i64().unwrap_or_default(),
        running: service["runningCount"].as_i64().unwrap_or_default(),
        deployment_desired: primary["desiredCount"].as_i64().unwrap_or_default(),
        deployment_running: primary["runningCount"].as_i64().unwrap_or_default(),
        rollout_state: primary["rolloutState"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    }
}

/// Re-read the ECS service until it reports `wanted`, publishing the datapoint that keeps the
/// alarm breaching as it goes. Answers what it last read.
async fn until_counts(router: &MultiServiceRouter, row: &Row, wanted: &Counts) -> Counts {
    let deadline = Instant::now() + BUDGET;
    let mut last = counts(router, row.case).await;
    while &last != wanted && Instant::now() < deadline {
        tokio::time::sleep(POLL).await;
        publish(router, row).await;
        last = counts(router, row.case).await;
    }
    last
}

/// The target's scaling-activity log, newest first.
async fn activities(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let mut request = target();
    request["IncludeNotScaledActivities"] = json!(true);
    let body = aas(router, "DescribeScalingActivities", request, case).await;
    body["ScalingActivities"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ScalingActivities list, got {body}"))
}

/// The `Description` of the activity that records the INVOCATION an alarm breach raised on a
/// policy: the record of the invocation itself, which names the trigger rather than a capacity.
const POLICY_INVOCATION_DESCRIPTION: &str = "Attempting to scale due to alarm triggered";

/// The activity whose `Description` is `description` and which has ENDED, read again until there
/// is one. Answers the whole log beside it, for a failure to quote.
async fn until_ended(
    router: &MultiServiceRouter,
    row: &Row,
    description: &str,
) -> (Option<Value>, Vec<Value>) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let listed = activities(router, row.case).await;
        let ended = listed
            .iter()
            .find(|activity| {
                activity["Description"] == json!(description) && activity["EndTime"] != Value::Null
            })
            .cloned();
        if ended.is_some() || Instant::now() >= deadline {
            return (ended, listed);
        }
        tokio::time::sleep(POLL).await;
        publish(router, row).await;
    }
}

/// Drive ONE row end to end and assert the rule on it.
async fn percent_step_settles(row: &Row) {
    let case = row.case;
    let router = emulator();
    given_estate(&router, row).await;

    // The capacity the adjustment is computed from: the service RUNNING the count it was created
    // with, its `PRIMARY` deployment reporting the same count at a completed rollout.
    let wanted = Counts::settled_at(row.starting);
    let started = until_counts(&router, row, &wanted).await;
    assert_eq!(
        started, wanted,
        "case {case:?}: expected the created service to run its {} task(s) with a {} rollout, \
         got {started:?}",
        row.starting, ROLLOUT_COMPLETED
    );

    given_policy(&router, row).await;
    publish(&router, row).await;

    // The percentage of that running capacity, raised to the magnitude floor where that is the
    // larger, is the capacity the movement drives the service to — and Amazon ECS runs it.
    let settled_counts = Counts::settled_at(row.scaled);
    let moved = until_counts(&router, row, &settled_counts).await;
    assert_eq!(
        moved, settled_counts,
        "case {case:?}: expected the {}% step over {} task(s){} to move the service to {} and \
         Amazon ECS to run them, got {moved:?}",
        row.percent,
        row.starting,
        match row.magnitude {
            Some(magnitude) => format!(" with a magnitude floor of {magnitude}"),
            None => " with no magnitude floor".to_string(),
        },
        row.scaled
    );

    // And the activity that movement recorded SETTLES: the fixed sentence naming the capacity it
    // set, a terminal status, and an `EndTime` at or after its `StartTime`.
    let description = format!("Setting desired count to {}.", row.scaled);
    let (ended, listed) = until_ended(&router, row, &description).await;
    let activity = ended.unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the activity {description:?} to reach an EndTime, got \
             {listed:?}"
        )
    });
    assert_eq!(
        activity["StatusCode"],
        json!(SUCCESSFUL),
        "case {case:?}: expected a fulfilled movement to be {SUCCESSFUL}, got {activity}"
    );
    let start = activity["StartTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a StartTime on {activity}"));
    let end = activity["EndTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected an EndTime on {activity}"));
    assert!(
        end >= start,
        "case {case:?}: expected EndTime {end} at or after StartTime {start}, got {activity}"
    );

    // So the window the policy's wait names is computable from that instant. The breach is kept
    // up for a bounded run of further invocations, each of which a policy that ignored the wait
    // would step the capacity again on — and every movement of this target but the one that
    // opened the window has to start at or after it.
    let window_opens_at = end + f64::from(COOLDOWN);
    let activity_id = activity["ActivityId"].clone();
    for _ in 0..BREACH_ROUNDS_INSIDE_THE_WINDOW {
        publish(&router, row).await;
        tokio::time::sleep(POLL).await;
    }
    let log = activities(&router, case).await;
    for later in &log {
        if later["ActivityId"] == activity_id {
            continue;
        }
        // The record of an invocation is not a movement of the target: it reports that the
        // policy was invoked and the change issued, at the instant of the movement it belongs
        // to, so the window is about the movements beside it.
        if later["Description"] == json!(POLICY_INVOCATION_DESCRIPTION) {
            continue;
        }
        let later_start = later["StartTime"]
            .as_f64()
            .unwrap_or_else(|| panic!("case {case:?}: expected a StartTime on {later}"));
        assert!(
            later_start >= window_opens_at,
            "case {case:?}: expected no movement inside the cooldown window that opened at \
             EndTime {end} plus {COOLDOWN}s, got one starting at {later_start}: {later}"
        );
    }
    // And the capacity the target holds is the one the NEWEST movement of it set, which inside
    // that window is still the capacity this row's step computed: an invocation raised inside the
    // wait adds nothing beyond the movement it is a wait on.
    let newest = log
        .iter()
        .filter(|logged| logged["Description"] != json!(POLICY_INVOCATION_DESCRIPTION))
        .find(|logged| {
            logged["NotScaledReasons"]
                .as_array()
                .is_none_or(|reasons| reasons.is_empty())
        })
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a movement in the log, got {log:?}"));
    assert_eq!(
        newest["Description"],
        json!(description),
        "case {case:?}: expected {description:?} to be the newest movement of the target, got \
         {newest}"
    );
    let held = counts(&router, case).await;
    assert_eq!(
        held, settled_counts,
        "case {case:?}: expected the service to still run the {} task(s) that movement set, got \
         {held:?}",
        row.scaled
    );

    // And reading the log does not change what the next reader sees.
    let again = activities(&router, case).await;
    let once_more = activities(&router, case).await;
    assert_eq!(
        again, once_more,
        "case {case:?}: expected a second read of the log to answer identically, got \
         {once_more:?}"
    );
}

/// The magnitude floor decides the step: a quarter of four tasks is one task, and a floor of two
/// raises it — the worked example `MinAdjustmentMagnitude`'s own documentation states.
#[tokio::test]
async fn a_sub_unit_percentage_is_raised_to_the_magnitude_floor() {
    percent_step_settles(&Row {
        case: "a quarter of four tasks, floored at two",
        starting: 4,
        percent: 25,
        magnitude: Some(2),
        scaled: 6,
    })
    .await;
}

/// The percentage itself decides the step, the floor being the smaller of the two: the fraction
/// it comes to is taken toward zero.
#[tokio::test]
async fn a_percentage_above_the_floor_decides_the_step() {
    percent_step_settles(&Row {
        case: "three fifths of six tasks, above a floor of two",
        starting: 6,
        percent: 60,
        magnitude: Some(2),
        scaled: 9,
    })
    .await;
}

/// A policy that names NO magnitude still moves the capacity: a non-zero percentage that comes
/// to less than one unit moves one, or the policy would record a movement it never made.
#[tokio::test]
async fn a_percentage_under_one_unit_still_moves_one_task() {
    percent_step_settles(&Row {
        case: "a tenth of three tasks, with no magnitude floor",
        starting: 3,
        percent: 10,
        magnitude: None,
        scaled: 4,
    })
    .await;
}

/// The same arithmetic in the other direction: the floor raises the magnitude of a scale in too,
/// and the capacity comes DOWN by it.
#[tokio::test]
async fn the_magnitude_floor_raises_a_scale_in_too() {
    percent_step_settles(&Row {
        case: "a quarter off four tasks, floored at two",
        starting: 4,
        percent: -25,
        magnitude: Some(2),
        scaled: 2,
    })
    .await;
}
