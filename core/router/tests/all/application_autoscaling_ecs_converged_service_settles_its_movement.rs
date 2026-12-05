// SPDX-License-Identifier: CC0-1.0

//! An ECS service RUNS the task count it wants, and the Application Auto Scaling movement that
//! set that count SETTLES — the two halves a client reads back, in that order.
//!
//! RULE:
//!
//! * the ECS service scheduler "runs and maintains your desired number of tasks from a
//!   specified task definition" (`CreateService`), so a service whose revision is healthy
//!   CONVERGES whatever form its container's program takes and whatever count it holds:
//!   `Service$runningCount` ("the number of tasks in the cluster that are in the RUNNING
//!   state") rises to `Service$desiredCount`, and its `PRIMARY` deployment reports
//!   `Deployment$desiredCount` == `Deployment$runningCount` with `Deployment$rolloutState`
//!   `COMPLETED` ("When the service reaches a steady state, the deployment transitions to a
//!   COMPLETED state") and `Deployment$failedTasks` 0 — "the number of consecutively failed
//!   tasks in the deployment. A task is considered a failure if the service scheduler can't
//!   launch the task, the task doesn't transition to a `RUNNING` state, or if it fails any of
//!   its defined health checks and is stopped" — because a rollout that loses no task has none
//!   to count, with `Service$pendingCount` ("the number of tasks in the cluster that are in the
//!   PENDING state") back to zero because nothing of it is still coming up. That count is
//!   BACKED: the cluster holds exactly that many tasks of the service whose `Task$lastStatus` is
//!   `RUNNING`, each allocated its own elastic network interface ("If the network mode is
//!   `awsvpc`, the task is allocated an elastic network interface") in the subnet the placement
//!   named and at an address no other task of the service holds;
//! * the capacity movement Application Auto Scaling then makes on that service is NON-TERMINAL
//!   only while the owning service has still to take the count on: while it has no `EndTime`
//!   ("the Unix timestamp for when the scaling activity ended") the activity reports
//!   `ScalingActivityStatusCode` `InProgress` out of [Pending, InProgress, Successful,
//!   Overridden, Unfulfilled, Failed] with the in-flight message "Successfully set desired
//!   count to <N>. Waiting for change to be fulfilled by ecs.", and at the instant Amazon ECS
//!   holds that count it reaches the terminal `Successful`, stamped with an `EndTime` at or
//!   after its `StartTime` and carrying the settled message "Successfully set desired count to
//!   <N>. Change successfully fulfilled by ecs.". So a client that gates its next adjustment, or
//!   a cooldown measurement, on the activity ending gets its answer, and one that counts
//!   terminal activities counts the movements that landed — so a client filtering
//!   `DescribeScalingActivities(IncludeNotScaledActivities=true)` on that terminal status finds
//!   exactly the one movement the policy made.
//!
//! The rows differ along what the rule generalises over: where the container's PROGRAM comes
//! from (the command the revision declares, in either form a program states a wait in, and the
//! one its IMAGE declares for a revision that declares none — two different images of those),
//! the COUNT the service holds while it is read back (one task, a few, and a dozen), the
//! DIRECTION the movement goes, the NETWORK the caller builds for it (each row its own VPC and
//! subnet block, from a wide `/24` to a `/28`), and which part of the
//! percentage arithmetic decides the magnitude (`MinAdjustmentMagnitude`, "the minimum value to
//! scale by when the adjustment type is PercentChangeInCapacity", and the one-unit floor a
//! policy naming no magnitude still has). The numbers are inputs; what every row asserts is the
//! rule.
//!
//! Why this suite is here rather than beside one service's own: the chain spans five services
//! over one engine — Amazon EC2 holds the VPC, subnet, gateway and security group the tasks are
//! placed in, IAM the execution role the revision names, Amazon ECS runs the tasks and reports
//! the counts and the rollout, CloudWatch grades the datapoint that moves the alarm, and
//! Application Auto Scaling decides the movement and records the activity — which is what
//! `build_router` assembles.
//!
//! Each row is its own test, so the rows wait out their estates side by side rather than one
//! after another. Nothing here is waited out by sleeping for a span: every wait is a poll for
//! the condition it is waiting on.

use std::collections::BTreeSet;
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
const CLUSTER: &str = "settledscale";
const FAMILY: &str = "settledscalefamily";
const CONTAINER: &str = "app";
const SERVICE: &str = "web";

/// The port the container declares in its `portMappings`.
const CONTAINER_PORT: i64 = 80;

/// The capacity window the scalable target is registered with. Both bounds leave every row's
/// movement room, so no row's capacity is held at a bound.
const MIN_CAPACITY: i64 = 1;
const MAX_CAPACITY: i64 = 20;

/// The metric the alarm watches, in a customer namespace so every datapoint goes over the wire
/// exactly as a client's does, the threshold a step's interval is a difference from, and how far
/// past it each published datapoint is.
const METRIC_NAMESPACE: &str = "Emulator/SettledScale";
const METRIC_NAME: &str = "Load";
const THRESHOLD: f64 = 50.0;
const BREACH: f64 = 25.0;

/// The alarm's evaluation cadence, in seconds: the shortest CloudWatch grades an alarm at, so
/// the window that grades a just-published datapoint rolls past it promptly.
const ALARM_PERIOD: i64 = 10;

/// The policy every row puts, and the alarm whose `AlarmActions` name it.
const POLICY: &str = "settled-step";
const ALARM: &str = "settled-step-alarm";

/// The wait the policy asks for, in seconds — "the amount of time, in seconds, to wait for a
/// previous scaling activity to take effect" — long enough that the breach each row keeps up
/// moves its capacity once.
const COOLDOWN: i64 = 180;

/// The two non-terminal and terminal `ScalingActivityStatusCode` values this suite reads, out of
/// that enum's own [Pending, InProgress, Successful, Overridden, Unfulfilled, Failed].
const IN_PROGRESS: &str = "InProgress";
const SUCCESSFUL: &str = "Successful";

/// `Deployment$rolloutState` of a rollout that has reached its steady state, out of that enum's
/// own [COMPLETED, FAILED, IN_PROGRESS].
const ROLLOUT_COMPLETED: &str = "COMPLETED";

/// How often a poll re-reads, and how long it keeps trying.
///
/// Generous: every leg of the chain is owed by a clock — the tasks coming up, the alarm's
/// evaluation, the execution that follows, the fulfilment that ends the activity — and each poll
/// stops the instant its own condition holds, so the deadline only turns a failure into a
/// failure rather than a hang.
const POLL: Duration = Duration::from_millis(200);
const BUDGET: Duration = Duration::from_secs(60);

/// One row: the image the container runs and the program it runs from, the count the service is
/// created at, the percentage step the policy takes with the magnitude floor it names, and the
/// capacity those two come to.
///
/// `pub(crate)` because the sibling suite
/// [`crate::ecs_fargate_converged_count_backs_its_scaling_movement`] states a row of its own and
/// drives it through the same runner: the rule is one rule, so the two suites differ in their
/// rows and not in what they assert.
pub(crate) struct Row {
    pub(crate) case: &'static str,
    /// The image the revision's one container runs, as the public gallery publishes it.
    pub(crate) image: &'static str,
    /// The `command` that container declares — and, where it is EMPTY, the container declares
    /// none at all, so what runs is the command its image declares.
    pub(crate) command: &'static [&'static str],
    /// The `desiredCount` the service is created with, inside the registered window.
    pub(crate) starting: i64,
    /// The `ScalingAdjustment` of the policy's single step, read as a percentage — negative to
    /// remove capacity.
    pub(crate) percent: i64,
    /// `MinAdjustmentMagnitude`, where the policy names one.
    pub(crate) magnitude: Option<i64>,
    /// The capacity the movement must land on, which is what its activity's `Description` names.
    pub(crate) scaled: i64,
    /// The CIDR block of the VPC the caller creates for this row, which holds its subnet's.
    pub(crate) vpc_cidr: &'static str,
    /// `Subnet$cidrBlock` of the one subnet this row's placements name. Wide enough for every
    /// task the row holds to be given an address of it.
    pub(crate) subnet_cidr: &'static str,
}

/// A revision that declares no command runs the one its IMAGE declares, which for either web
/// server image is that server in the foreground — a program that does not return, so the task
/// running it stays `RUNNING`.
const NGINX_IMAGE: &str = "public.ecr.aws/docker/library/nginx:1.27";
const HTTPD_IMAGE: &str = "public.ecr.aws/docker/library/httpd:2.4";

/// And a small image whose container runs the wait the revision itself declares.
pub(crate) const BUSYBOX_IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The one task's row: a container running the command its image declares, moved by a percentage
/// that comes to less than one task — which still moves it, by the one-unit floor a policy that
/// names no magnitude has.
const ONE_TASK_UNDER_A_UNIT: Row = Row {
    case: "the image's own command on one task, a percentage under one unit",
    image: NGINX_IMAGE,
    command: &[],
    starting: 1,
    percent: 10,
    magnitude: None,
    scaled: 2,
    vpc_cidr: "10.90.0.0/24",
    subnet_cidr: "10.90.0.0/28",
};

/// The magnitude floor's own row, on the arithmetic `MinAdjustmentMagnitude` documents: 25
/// percent of four tasks is one, and the floor of two is what the movement takes.
const FOUR_TASKS_AT_THE_MAGNITUDE_FLOOR: Row = Row {
    case: "a declared wait on four tasks, 25 percent raised to a magnitude of two",
    image: BUSYBOX_IMAGE,
    command: &["sh", "-c", "sleep 3600"],
    starting: 4,
    percent: 25,
    magnitude: Some(2),
    scaled: 6,
    vpc_cidr: "172.22.0.0/16",
    subnet_cidr: "172.22.7.0/27",
};

/// A service holding many more tasks than one, moved by a percentage that comes to several of
/// them: the same two halves at the scale a client runs a service at.
const EIGHT_TASKS_HALF_AGAIN: Row = Row {
    case: "a declared wait on eight tasks, moved by half again as many",
    image: BUSYBOX_IMAGE,
    command: &["sh", "-c", "while true; do sleep 1; done"],
    starting: 8,
    percent: 50,
    magnitude: None,
    scaled: 12,
    vpc_cidr: "10.121.0.0/16",
    subnet_cidr: "10.121.4.0/24",
};

/// The other direction, on the other image's own command: half of three tasks is one and a half,
/// taken toward zero, so the service comes down by one.
const THREE_TASKS_SCALED_IN: Row = Row {
    case: "the other image's own command on three tasks, scaled in by half",
    image: HTTPD_IMAGE,
    command: &[],
    starting: 3,
    percent: -50,
    magnitude: None,
    scaled: 2,
    vpc_cidr: "192.168.0.0/16",
    subnet_cidr: "192.168.40.0/22",
};

/// What a count carries when the surface reports no member for it at all: a count no service
/// and no deployment can have, so a member that went missing is a failure rather than a reading
/// of zero — which is the value a converged service reports for two of them.
const COUNT_NOT_REPORTED: i64 = -1;

/// What the ECS service and the `PRIMARY` deployment of it report about the count it holds.
#[derive(Debug, PartialEq, Eq)]
struct Counts {
    desired: i64,
    running: i64,
    /// The tasks still coming up, which a service that has converged has none of.
    pending: i64,
    deployment_desired: i64,
    deployment_running: i64,
    /// The rollout's consecutively failed tasks, which a rollout that lost none reports as 0.
    failed_tasks: i64,
    rollout_state: String,
}

impl Counts {
    /// What a service that has converged on `count` tasks reports.
    fn converged_at(count: i64) -> Self {
        Self {
            desired: count,
            running: count,
            pending: 0,
            deployment_desired: count,
            deployment_running: count,
            failed_tasks: 0,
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

/// Create the VPC, the public subnet and the gateway route a caller builds for itself, in the
/// blocks ONE row names, through Amazon EC2's own API, and take that VPC's default security
/// group.
async fn network(router: &MultiServiceRouter, row: &Row) -> Network {
    let case = row.case;
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", row.vpc_cidr)], case).await,
        "vpcId",
    );
    let zone = format!("{REGION}a");
    let subnet = element(
        &ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", row.subnet_cidr),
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
    let security_group = opt_element(&groups, "groupId");
    assert!(
        security_group.is_some(),
        "case {case:?}: expected the VPC's own default security group, got {groups}"
    );
    Network {
        subnet,
        security_group,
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
            ("RoleName", "settledscale-execution"),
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
/// the `FARGATE`/`awsvpc` revision running the row's program and the service created at the
/// row's starting count. No policy exists yet — this is the estate the first half of the rule is
/// read on.
///
/// Answers the network it built, so the tasks the counts report can be read back against the
/// subnet they were placed in.
async fn given_estate(router: &MultiServiceRouter, row: &Row) -> Network {
    let case = row.case;
    let network = network(router, row).await;
    let role = execution_role(router, case).await;
    ecs(
        router,
        "CreateCluster",
        json!({ "clusterName": CLUSTER }),
        case,
    )
    .await;
    let mut container = json!({
        "name": CONTAINER,
        "image": row.image,
        "essential": true,
        "portMappings": [{ "containerPort": CONTAINER_PORT, "protocol": "tcp" }],
    });
    // A revision that declares no command runs "the default command from the Docker image"
    // (`ContainerOverride$command`), so a row with no command of its own states none.
    if !row.command.is_empty() {
        container["command"] = json!(row.command);
    }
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
            "containerDefinitions": [container],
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
                    "subnets": [network.subnet.clone()],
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
    network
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
        // Read STRICTLY: a modelled count the service does not report at all is a failure
        // rather than a reading of zero, which is what the converged value happens to be
        // ([`COUNT_NOT_REPORTED`], the reading `failedTasks` is held to as well).
        pending: service["pendingCount"]
            .as_i64()
            .unwrap_or(COUNT_NOT_REPORTED),
        deployment_desired: primary["desiredCount"].as_i64().unwrap_or_default(),
        deployment_running: primary["runningCount"].as_i64().unwrap_or_default(),
        failed_tasks: primary["failedTasks"]
            .as_i64()
            .unwrap_or(COUNT_NOT_REPORTED),
        rollout_state: primary["rolloutState"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    }
}

/// Re-read the ECS service until it reports `wanted`, keeping the alarm breaching as it goes
/// where the row has one (`breaching`). Answers what it last read.
async fn until_counts(
    router: &MultiServiceRouter,
    row: &Row,
    wanted: &Counts,
    breaching: bool,
) -> Counts {
    let deadline = Instant::now() + BUDGET;
    let mut last = counts(router, row.case).await;
    while &last != wanted && Instant::now() < deadline {
        tokio::time::sleep(POLL).await;
        if breaching {
            publish(router, row).await;
        }
        last = counts(router, row.case).await;
    }
    last
}

/// The target's scaling-activity log, newest first.
async fn activities(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let body = aas(router, "DescribeScalingActivities", target(), case).await;
    body["ScalingActivities"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ScalingActivities list, got {body}"))
}

/// The `Description` of the activity that records the INVOCATION an alarm breach raised on a
/// policy: the record of the invocation itself, which names the trigger rather than a capacity.
const POLICY_INVOCATION_DESCRIPTION: &str = "Attempting to scale due to alarm triggered";

/// That same log in the view that holds the activities a policy declined to scale on too
/// (`DescribeScalingActivitiesRequest$IncludeNotScaledActivities`) — the view a client polling
/// for its movement reads.
async fn activities_including_not_scaled(
    router: &MultiServiceRouter,
    case: &str,
) -> Vec<Value> {
    let mut request = target();
    request["IncludeNotScaledActivities"] = json!(true);
    let body = aas(router, "DescribeScalingActivities", request, case).await;
    body["ScalingActivities"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ScalingActivities list, got {body}"))
}

/// The tasks of the service that are `RUNNING`, as `ListTasks` and `DescribeTasks` report them.
async fn running_tasks(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let listed = ecs(
        router,
        "ListTasks",
        json!({ "cluster": CLUSTER, "serviceName": SERVICE }),
        case,
    )
    .await;
    let arns: Vec<Value> = listed["taskArns"].as_array().cloned().unwrap_or_default();
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ecs(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": arns }),
        case,
    )
    .await;
    described["tasks"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|task| task["lastStatus"] == json!("RUNNING"))
        .collect()
}

/// The value of the attachment detail `name` on one task, or `None` where it carries none —
/// `Attachment$details` lists "the network interface ID, the MAC address, the subnet ID, and the
/// private IPv4 address" for an elastic network interface.
fn interface_detail(task: &Value, name: &str) -> Option<String> {
    task["attachments"]
        .as_array()?
        .iter()
        .filter_map(|attachment| attachment["details"].as_array())
        .flatten()
        .find(|detail| detail["name"] == json!(name))
        .and_then(|detail| detail["value"].as_str().map(str::to_string))
}

/// Assert the count the service REPORTS is backed: exactly `count` tasks of it are `RUNNING`,
/// each in the subnet the placement named and at an address no other task of it holds.
async fn assert_count_is_backed(
    router: &MultiServiceRouter,
    case: &str,
    network: &Network,
    count: i64,
) {
    let tasks = running_tasks(router, case).await;
    assert_eq!(
        i64::try_from(tasks.len()).unwrap_or(i64::MAX),
        count,
        "case {case:?}: expected {count} RUNNING task(s) behind the reported count, got {}: \
         {tasks:?}",
        tasks.len()
    );
    let mut addresses: BTreeSet<String> = BTreeSet::new();
    for task in &tasks {
        let subnet = interface_detail(task, "subnetId").unwrap_or_else(|| {
            panic!("case {case:?}: expected the task's interface to report its subnet, got {task}")
        });
        assert_eq!(
            subnet, network.subnet,
            "case {case:?}: expected the interface in the subnet the placement named ({}), got \
             {subnet:?}",
            network.subnet
        );
        let address = interface_detail(task, "privateIPv4Address").unwrap_or_else(|| {
            panic!("case {case:?}: expected the task's interface to report an address, got {task}")
        });
        assert!(
            addresses.insert(address.clone()),
            "case {case:?}: expected an address no other task of the service holds, got {address} \
             among {addresses:?}"
        );
    }
}

/// The activity of the log whose `Description` is `description`, read again until it has ENDED —
/// asserting on every reading that one which has not reports the in-flight status and message.
///
/// Answers that activity and the whole log it was read out of, so a row that never sees one end
/// reports what it did see.
async fn until_settled(
    router: &MultiServiceRouter,
    row: &Row,
    description: &str,
) -> (Option<Value>, Vec<Value>) {
    let case = row.case;
    let waiting = format!(
        "Successfully set desired count to {}. Waiting for change to be fulfilled by ecs.",
        row.scaled
    );
    let deadline = Instant::now() + BUDGET;
    loop {
        let listed = activities(router, case).await;
        let movement = listed
            .iter()
            .find(|activity| activity["Description"] == json!(description))
            .cloned();
        match movement {
            Some(activity) if activity["EndTime"] != Value::Null => {
                return (Some(activity), listed)
            }
            // An activity still on its way reports the state it is IN: no `EndTime`, the
            // non-terminal status code, and the message of a change the owning service has still
            // to take on.
            Some(activity) => {
                assert_eq!(
                    activity["StatusCode"],
                    json!(IN_PROGRESS),
                    "case {case:?}: expected an activity with no EndTime to be {IN_PROGRESS}, \
                     got {activity}"
                );
                assert_eq!(
                    activity["StatusMessage"],
                    json!(waiting),
                    "case {case:?}: expected the in-flight message {waiting:?}, got {activity}"
                );
            }
            None => {}
        }
        if Instant::now() >= deadline {
            return (None, listed);
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Drive ONE row end to end and assert the rule on it.
///
/// `pub(crate)` because the sibling suite
/// [`crate::ecs_fargate_converged_count_backs_its_scaling_movement`] drives its own row through
/// it.
pub(crate) async fn a_converged_service_settles_its_movement(row: &Row) {
    let case = row.case;
    let router = emulator();
    let network = given_estate(&router, row).await;

    // Half one, with no policy in the picture at all: the service RUNS the count it was created
    // with, its rollout completes, and it has lost no task on the way.
    let started = Counts::converged_at(row.starting);
    let converged = until_counts(&router, row, &started, false).await;
    assert_eq!(
        converged, started,
        "case {case:?}: expected the created service to converge on {} task(s), got {converged:?}",
        row.starting
    );
    // And that count is BACKED: one RUNNING task of the service per unit of it, each carrying
    // its own interface in the subnet the caller's network put it in.
    assert_count_is_backed(&router, case, &network, row.starting).await;

    given_policy(&router, row).await;
    publish(&router, row).await;

    // The breach moves the count the policy's arithmetic asks for, and Amazon ECS runs it — the
    // same convergence, at the capacity the movement set.
    let scaled = Counts::converged_at(row.scaled);
    let moved = until_counts(&router, row, &scaled, true).await;
    assert_eq!(
        moved, scaled,
        "case {case:?}: expected the breach to take the service to {} task(s) and Amazon ECS to \
         converge on them, got {moved:?}",
        row.scaled
    );
    assert_count_is_backed(&router, case, &network, row.scaled).await;

    // Half two: the activity that movement recorded ENDS, terminally, with the settled message.
    let description = format!("Setting desired count to {}.", row.scaled);
    let (ended, listed) = until_settled(&router, row, &description).await;
    let settled = ended.unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the activity {description:?} to reach an EndTime, got \
             {listed:?}"
        )
    });
    assert_eq!(
        settled["StatusCode"],
        json!(SUCCESSFUL),
        "case {case:?}: expected a fulfilled movement to be {SUCCESSFUL}, got {settled}"
    );
    let fulfilled = format!(
        "Successfully set desired count to {}. Change successfully fulfilled by ecs.",
        row.scaled
    );
    assert_eq!(
        settled["StatusMessage"],
        json!(fulfilled),
        "case {case:?}: expected the settled message {fulfilled:?}, got {settled}"
    );
    let start = settled["StartTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a StartTime on {settled}"));
    let end = settled["EndTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected an EndTime on {settled}"));
    assert!(
        end >= start,
        "case {case:?}: expected EndTime {end} at or after StartTime {start}, got {settled}"
    );
    let cause = settled["Cause"].as_str().unwrap_or_default().to_string();
    assert!(
        cause.contains(ALARM) && cause.contains(POLICY),
        "case {case:?}: expected the Cause to name the alarm {ALARM:?} and the policy {POLICY:?}, \
         got {cause:?}"
    );

    // And the ONE movement the policy made is the one terminal MOVEMENT a client filtering the
    // log on that status finds, beside the record of the invocation that issued it, in the view
    // that holds the not-scaled activities too.
    let whole_log = activities_including_not_scaled(&router, case).await;
    let terminal: Vec<&Value> = whole_log
        .iter()
        .filter(|activity| activity["StatusCode"] == json!(SUCCESSFUL))
        .collect();
    assert_eq!(
        terminal.len(),
        2,
        "case {case:?}: expected the movement and the invocation that issued it to be the \
         {SUCCESSFUL} activities once Amazon ECS had reconciled to {}, got {terminal:?} of \
         {whole_log:?}",
        row.scaled
    );
    let invocations: Vec<&&Value> = terminal
        .iter()
        .filter(|activity| activity["Description"] == json!(POLICY_INVOCATION_DESCRIPTION))
        .collect();
    assert_eq!(
        invocations.len(),
        1,
        "case {case:?}: expected exactly one of them to be the record of the invocation, got \
         {terminal:?}"
    );

    // And reading the log is a read: it does not change what the next reader sees.
    let again = activities(&router, case).await;
    let once_more = activities(&router, case).await;
    assert_eq!(
        again, once_more,
        "case {case:?}: expected a second read of the log to answer identically, got {once_more:?}"
    );
}

#[tokio::test]
async fn one_task_moved_by_a_sub_unit_percentage_settles_on_its_converged_service() {
    a_converged_service_settles_its_movement(&ONE_TASK_UNDER_A_UNIT).await;
}

#[tokio::test]
async fn four_tasks_moved_by_the_magnitude_floor_settle_on_their_converged_service() {
    a_converged_service_settles_its_movement(&FOUR_TASKS_AT_THE_MAGNITUDE_FLOOR).await;
}

#[tokio::test]
async fn eight_tasks_moved_by_half_again_settle_on_their_converged_service() {
    a_converged_service_settles_its_movement(&EIGHT_TASKS_HALF_AGAIN).await;
}

#[tokio::test]
async fn three_tasks_scaled_in_by_half_settle_on_their_converged_service() {
    a_converged_service_settles_its_movement(&THREE_TASKS_SCALED_IN).await;
}
