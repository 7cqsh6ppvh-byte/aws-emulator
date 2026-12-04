// SPDX-License-Identifier: CC0-1.0

//! The managed-scaling WIRING of a capacity provider whose Auto Scaling group really HOLDS
//! hosts: the Amazon ECS-owned target-tracking policy, the CloudWatch alarm that drives it,
//! and what an in-range and an out-of-range `targetCapacity` do to both.
//!
//! RULE under test, from `ManagedScaling`'s own documentation ("When managed scaling is turned
//! on, Amazon ECS manages the scale-in and scale-out actions of the Auto Scaling group. Amazon
//! ECS manages a target tracking scaling policy using an Amazon ECS managed CloudWatch metric
//! with the specified `targetCapacity` value as the target value for the metric") and
//! `ManagedScaling$targetCapacity` ("the target capacity utilization as a percentage for the
//! capacity provider. The specified value must be greater than `0` and less than or equal to
//! `100`"):
//!
//! > **A capacity provider over a caller's Auto Scaling group with managed scaling ENABLED,
//! > associated with a cluster, has exactly ONE Amazon ECS-owned `TargetTrackingScaling`
//! > policy on that group — over the `AWS/ECS/ManagedScaling` `CapacityProviderReservation`
//! > series of that `(provider, cluster)` pair, at the provider's own `targetCapacity` — with
//! > the scale-out CloudWatch alarm it is driven by grading that same series against that same
//! > value, and the group's hosts stay the cluster's registered capacity throughout.** An
//! > in-range update moves the policy, the alarm and the provider (which settles
//! > `UPDATE_COMPLETE`); a `targetCapacity` outside the published range is refused with
//! > `ClientException` and leaves the provider, the policy, the alarm and the capacity exactly
//! > as they stood.
//!
//! Why the suite lives beside the router: six crates have to agree over one engine for any of
//! this to hold. AWS IAM holds the instance profile the hosts run under, AWS Systems Manager
//! publishes the ECS-optimized AMI the launch template boots, Amazon EC2 holds that template
//! and the instances, Amazon EC2 Auto Scaling holds the group and reports the policy through
//! `DescribePolicies`, CloudWatch holds the alarm `DescribeAlarms` and
//! `DescribeAlarmsForMetric` resolve, and Amazon ECS owns the provider, the policy it manages
//! and the registrations its agents make. Every resource is created through its OWN API and
//! every value asserted is read back through one.
//!
//! What this suite spans that `ecs_managed_scaling_target_tracking_policy.rs` does not is the
//! WIRING AROUND the policy: a group whose desired capacity is non-zero, so the hosts are
//! launched, their agents register them as the cluster's container instances, and the
//! reservation series the policy tracks is published for a pair that really holds capacity.
//! The rows differ along what the rule generalises over: the target capacity the provider is
//! created with, the value an update moves it to, and how many hosts the group holds.
//!
//! Every wait here ends on the CONDITION a client polls for — never on a span of the clock;
//! the deadlines are only there so a convergence that never happens fails the case instead of
//! hanging it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element readers this test crate keeps for awsQuery suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{block_of, element, elements, form_encode, opt_element};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The API versions the ec2Query, Auto Scaling and IAM query bodies carry.
const EC2_API_VERSION: &str = "2016-11-15";
const ASG_API_VERSION: &str = "2011-01-01";
const IAM_API_VERSION: &str = "2010-05-08";

/// The `X-Amz-Target` prefixes Amazon ECS's and CloudWatch's models fix (service shapes
/// `AmazonEC2ContainerServiceV20141113` and `GraniteServiceVersion20100801`), and the signing
/// name CloudWatch's credential scope carries (`sigv4Name: monitoring`).
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";
const CLOUDWATCH_TARGET_PREFIX: &str = "GraniteServiceVersion20100801";
const CLOUDWATCH_SIGNING_NAME: &str = "monitoring";

/// The managed policy AWS publishes for an ECS container instance's role, and the trust policy
/// such a role carries: Amazon EC2 is what assumes it.
const INSTANCE_ROLE_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonEC2ContainerServiceforEC2Role";
const EC2_TRUST: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow",
 "Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The public parameter AWS publishes the ECS-optimized AMI's id under, which is where a
/// launch reads the image the container agent ships in.
const ECS_OPTIMIZED_AMI_PARAMETER: &str =
    "/aws/service/ecs/optimized-ami/amazon-linux-2/recommended/image_id";

/// The instance type every host below is launched as.
const INSTANCE_TYPE: &str = "t3.micro";

/// `ContainerInstance$status` of a registration whose host can take placements.
const ACTIVE: &str = "ACTIVE";

/// What the managed policy and its alarm ARE, spelled out here rather than imported from the
/// implementation, so a wrong constant in the implementation cannot make a row pass.
const TARGET_TRACKING: &str = "TargetTrackingScaling";
const METRIC_NAMESPACE: &str = "AWS/ECS/ManagedScaling";
const METRIC_NAME: &str = "CapacityProviderReservation";
const PROVIDER_DIMENSION: &str = "CapacityProviderName";
const CLUSTER_DIMENSION: &str = "ClusterName";

/// The comparison the alarm that makes the policy ADD capacity grades the metric with, and the
/// segment AWS's name for such an alarm carries.
const SCALE_OUT_COMPARISON: &str = "GreaterThanThreshold";
const SCALE_OUT_NAME_SEGMENT: &str = "AlarmHigh";

/// `CapacityProvider$updateStatus` an applied update settles in.
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The error code and the sentence a `targetCapacity` outside the published range is refused
/// with — AWS's fixed text, naming the bounds and nothing from the request.
const CLIENT_EXCEPTION: &str = "ClientException";
const TARGET_CAPACITY_MESSAGE: &str =
    "The managed scaling target capacity value is invalid. Specify an integer greater than 0 \
     and less than or equal to 100 and try again.";

/// How often a wait looks again, and how long it keeps looking: the launches, the agents'
/// registrations, the policy Amazon ECS manages and the update's completion are all owed by
/// the CLOCK, so each wait ends on its condition with generous margin for a loaded machine.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);
const DEADLINE: Duration = Duration::from_secs(180);

/// One row: the estate it builds, the target capacity the provider is created with, the
/// in-range value an update moves it to, how many hosts the group holds, and the out-of-range
/// values the refusal half of the rule is read with.
struct Row {
    case: &'static str,
    cluster: &'static str,
    provider: &'static str,
    group: &'static str,
    template: &'static str,
    role: &'static str,
    profile: &'static str,
    /// `managedScaling.targetCapacity` the create names.
    target_capacity: i64,
    /// The in-range value an update moves it to.
    retarget_to: i64,
    /// How many hosts the group is created holding.
    hosts: usize,
    /// The values outside the published range the refusal is read with.
    outside: &'static [i64],
}

const ROWS: &[Row] = &[
    Row {
        case: "the whole capacity reserved, one host in the group",
        cluster: "msholdfull",
        provider: "msholdfullprovider",
        group: "msholdfull-asg",
        template: "msholdfull-template",
        role: "msholdfullEcsInstanceRole",
        profile: "msholdfullEcsInstanceProfile",
        target_capacity: 100,
        retarget_to: 80,
        hosts: 1,
        // One step past the top of the range, and the far side of the bottom.
        outside: &[101, 0],
    },
    Row {
        case: "a mid-range target capacity, two hosts in the group",
        cluster: "msholdmid",
        provider: "msholdmidprovider",
        group: "msholdmid-asg",
        template: "msholdmid-template",
        role: "msholdmidEcsInstanceRole",
        profile: "msholdmidEcsInstanceProfile",
        target_capacity: 60,
        retarget_to: 100,
        hosts: 2,
        // Well past the top, and a negative utilization.
        outside: &[1000, -1],
    },
];

/// The emulator as it is ASSEMBLED, on one engine: every service the binary serves, which is
/// what makes the crates this rule spans agree the way they do in production.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification is the front door's concern, not this suite's: the credential
    // scope in the `Authorization` header is what names the caller.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request; no signature is checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host;x-amz-target, Signature=00"
    )
}

/// One AWS-JSON RPC call, answered with its status and parsed body.
async fn rpc_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let content_type = if signing_name == CLOUDWATCH_SIGNING_NAME {
        "application/x-amz-json-1.0"
    } else {
        "application/x-amz-json-1.1"
    };
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// One Amazon ECS call, answered with its status and parsed body.
async fn ecs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc_call(router, "ecs", ECS_TARGET_PREFIX, operation, body).await
}

/// One Amazon ECS call that has to succeed.
async fn ecs_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answer) = ecs(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected Amazon ECS {operation} to answer 200, got {status} with \
         {answer}"
    );
    answer
}

/// One CloudWatch call that has to succeed.
async fn cloudwatch_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answer) = rpc_call(
        router,
        CLOUDWATCH_SIGNING_NAME,
        CLOUDWATCH_TARGET_PREFIX,
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CloudWatch {operation} to answer 200, got {status} with \
         {answer}"
    );
    answer
}

/// One form-encoded query call that has to succeed, answered with its XML body: the one
/// calling convention Amazon EC2, Amazon EC2 Auto Scaling and AWS IAM are all reached through
/// here.
async fn query(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    // AWS IAM is a global service, so its host carries no Region.
    let host = if signing_name == "iam" {
        "iam.amazonaws.com".to_string()
    } else {
        format!("{signing_name}.{REGION}.amazonaws.com")
    };
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed query request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected {signing_name} {action} to answer 200, got {status} with \
         {payload}"
    );
    payload
}

/// One Amazon EC2 call.
async fn ec2(router: &MultiServiceRouter, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    query(router, case, "ec2", EC2_API_VERSION, action, params).await
}

/// One Amazon EC2 Auto Scaling call.
async fn asg(router: &MultiServiceRouter, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    query(router, case, "autoscaling", ASG_API_VERSION, action, params).await
}

/// One AWS IAM call.
async fn iam(router: &MultiServiceRouter, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    query(router, case, "iam", IAM_API_VERSION, action, params).await
}

/// The value AWS Systems Manager holds for one public parameter, read the way a client
/// resolves the ECS-optimized AMI before it configures a launch.
async fn ssm_parameter(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, parsed) = rpc_call(
        router,
        "ssm",
        "AmazonSSM",
        "GetParameter",
        &json!({ "Name": name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ssm GetParameter for {name} to answer 200, got {status} with \
         {parsed}"
    );
    parsed["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a value for {name}, got {parsed}"))
        .to_string()
}

/// The instance profile the hosts of one row run under, created through AWS IAM's own API with
/// the role and the managed policy the documented ECS-on-EC2 setup carries.
async fn instance_profile(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    iam(
        router,
        case,
        "CreateRole",
        &[
            ("RoleName", row.role),
            ("AssumeRolePolicyDocument", EC2_TRUST),
        ],
    )
    .await;
    iam(
        router,
        case,
        "AttachRolePolicy",
        &[("RoleName", row.role), ("PolicyArn", INSTANCE_ROLE_POLICY)],
    )
    .await;
    iam(
        router,
        case,
        "CreateInstanceProfile",
        &[("InstanceProfileName", row.profile)],
    )
    .await;
    iam(
        router,
        case,
        "AddRoleToInstanceProfile",
        &[
            ("InstanceProfileName", row.profile),
            ("RoleName", row.role),
        ],
    )
    .await;
}

/// One VPC, one subnet of it and one security group in it, created through Amazon EC2's own
/// API: where the group places its hosts, and the group the launch applies to them.
async fn network(router: &MultiServiceRouter, row: &Row, block: &str) -> (String, String) {
    let case = row.case;
    let vpc = element(
        &ec2(router, case, "CreateVpc", &[("CidrBlock", block)]).await,
        "vpcId",
    );
    let zone = format!("{REGION}a");
    let subnet_block = block.replace("0.0/16", "0.0/24");
    let subnet = element(
        &ec2(
            router,
            case,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", &subnet_block),
                ("AvailabilityZone", &zone),
            ],
        )
        .await,
        "subnetId",
    );
    let security_group = element(
        &ec2(
            router,
            case,
            "CreateSecurityGroup",
            &[
                ("GroupName", &format!("{}-sg", row.group)),
                ("GroupDescription", "the capacity hosts of this case"),
                ("VpcId", &vpc),
            ],
        )
        .await,
        "groupId",
    );
    (subnet, security_group)
}

/// Every container instance of `cluster` that is `ACTIVE` with its agent connected, as a client
/// reads the cluster's capacity: the listing first, then the describe over what it answered.
async fn connected_capacity(router: &MultiServiceRouter, case: &str, cluster: &str) -> Vec<Value> {
    let listed = ecs_ok(
        router,
        case,
        "ListContainerInstances",
        &json!({ "cluster": cluster }),
    )
    .await;
    let arns: Vec<Value> = listed["containerInstanceArns"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ecs_ok(
        router,
        case,
        "DescribeContainerInstances",
        &json!({ "cluster": cluster, "containerInstances": arns }),
    )
    .await;
    described["containerInstances"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|instance| {
            instance["status"].as_str() == Some(ACTIVE)
                && instance["agentConnected"].as_bool() == Some(true)
        })
        .collect()
}

/// That capacity once `wanted` hosts of it have registered: the registration is the agent's
/// own and owed by the clock, so the wait is for the condition a client polls for.
async fn settled_capacity(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    wanted: usize,
) -> Vec<Value> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let capacity = connected_capacity(router, case, cluster).await;
        if capacity.len() >= wanted {
            return capacity;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted} {ACTIVE}, agent-connected container instance(s) \
             of {cluster}, got {capacity:?}"
        );
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// One target-tracking policy as a client reads it off `DescribePolicies`.
#[derive(Debug, Clone, PartialEq)]
struct Policy {
    name: String,
    arn: String,
    policy_type: String,
    namespace: String,
    metric_name: String,
    /// The dimensions of the series it tracks, as `(name, value)` in document order.
    dimensions: Vec<(String, String)>,
    target_value: String,
    /// The names of the CloudWatch alarms the policy reports.
    alarms: Vec<String>,
}

/// Every scaling policy Amazon EC2 Auto Scaling reports for `group`, read through that
/// service's own API.
///
/// One policy is expected throughout, so the read panics where the answer carries two: a
/// second policy on the group is the rule failing, and it would otherwise be read as the
/// first one's members.
async fn group_policies(router: &MultiServiceRouter, case: &str, group: &str) -> Vec<Policy> {
    let body = asg(
        router,
        case,
        "DescribePolicies",
        &[("AutoScalingGroupName", group)],
    )
    .await;
    let names = elements(&body, "PolicyName");
    assert!(
        names.len() <= 1,
        "case {case:?}: expected at most one scaling policy on {group}, got {names:?} in {body}"
    );
    let Some(name) = names.into_iter().next() else {
        return Vec::new();
    };
    let dimensions = block_of(&body, "Dimensions").map_or_else(Vec::new, |block| {
        elements(block, "Name")
            .into_iter()
            .zip(elements(block, "Value"))
            .collect()
    });
    let alarms =
        block_of(&body, "Alarms").map_or_else(Vec::new, |block| elements(block, "AlarmName"));
    vec![Policy {
        name,
        arn: element(&body, "PolicyARN"),
        policy_type: element(&body, "PolicyType"),
        namespace: opt_element(&body, "Namespace").unwrap_or_default(),
        metric_name: opt_element(&body, "MetricName").unwrap_or_default(),
        dimensions,
        target_value: opt_element(&body, "TargetValue").unwrap_or_default(),
        alarms,
    }]
}

/// The one policy on `group` once its target value reads `wanted` — looked at again until it
/// does, or the deadline passes.
async fn settled_target_value(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    wanted: f64,
) -> Policy {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = group_policies(router, case, group).await;
        if let Some(policy) = read
            .iter()
            .find(|policy| policy.target_value.parse::<f64>().ok() == Some(wanted))
        {
            return policy.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the Amazon ECS-managed policy on {group} to track \
             {wanted}, got {read:?}"
        );
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The alarms CloudWatch holds under `names`, as a client resolves the alarms a policy reports.
async fn alarms_named(router: &MultiServiceRouter, case: &str, names: &[String]) -> Vec<Value> {
    if names.is_empty() {
        return Vec::new();
    }
    let described = cloudwatch_ok(
        router,
        case,
        "DescribeAlarms",
        &json!({ "AlarmNames": names }),
    )
    .await;
    described["MetricAlarms"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The one alarm of `names` that makes the policy ADD capacity: the one grading the metric
/// ABOVE its threshold.
async fn scale_out_alarm(router: &MultiServiceRouter, case: &str, names: &[String]) -> Value {
    let mut above: Vec<Value> = alarms_named(router, case, names)
        .await
        .into_iter()
        .filter(|alarm| alarm["ComparisonOperator"].as_str() == Some(SCALE_OUT_COMPARISON))
        .collect();
    assert_eq!(
        above.len(),
        1,
        "case {case:?}: expected exactly one {SCALE_OUT_COMPARISON} alarm among {names:?}, got \
         {above:?}"
    );
    above.remove(0)
}

/// The scale-out alarm once it grades against `wanted`, which is what an update of the
/// provider's target capacity moves it to.
async fn settled_alarm_threshold(
    router: &MultiServiceRouter,
    case: &str,
    names: &[String],
    wanted: f64,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let alarm = scale_out_alarm(router, case, names).await;
        if alarm["Threshold"].as_f64() == Some(wanted) {
            return alarm;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the scale-out alarm to grade against {wanted}, got {alarm}"
        );
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The dimensions of a CloudWatch alarm, as `(name, value)` in the order it reports them.
fn alarm_dimensions(alarm: &Value) -> Vec<(String, String)> {
    alarm["Dimensions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|dimension| {
            (
                dimension["Name"].as_str().unwrap_or_default().to_string(),
                dimension["Value"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// The series the managed policy and its alarm must be over, as the pair of dimensions the
/// metric is counted by.
fn expected_dimensions(provider: &str, cluster: &str) -> Vec<(String, String)> {
    vec![
        (PROVIDER_DIMENSION.to_string(), provider.to_string()),
        (CLUSTER_DIMENSION.to_string(), cluster.to_string()),
    ]
}

/// The capacity provider as `DescribeCapacityProviders` reports it.
async fn described_provider(router: &MultiServiceRouter, case: &str, provider: &str) -> Value {
    let read = ecs_ok(
        router,
        case,
        "DescribeCapacityProviders",
        &json!({ "capacityProviders": [provider] }),
    )
    .await;
    read["capacityProviders"][0].clone()
}

/// The provider once the update it accepted has been applied: `updateStatus`
/// `UPDATE_COMPLETE`, reporting the target capacity the update named.
async fn settled_provider(
    router: &MultiServiceRouter,
    case: &str,
    provider: &str,
    wanted: i64,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = described_provider(router, case, provider).await;
        let settled = read["updateStatus"].as_str() == Some(UPDATE_COMPLETE)
            && target_capacity_of(&read) == Some(wanted);
        if settled {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {provider} to settle {UPDATE_COMPLETE} at target capacity \
             {wanted}, got {read}"
        );
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// `managedScaling.targetCapacity` of a reported provider.
fn target_capacity_of(provider: &Value) -> Option<i64> {
    provider["autoScalingGroupProvider"]["managedScaling"]["targetCapacity"].as_i64()
}

/// The error code an Amazon ECS refusal carries, as a client reads it off the envelope.
fn error_code(answer: &Value) -> String {
    answer["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The task definition one run of the suite below places: the EC2 launch type, bridge
/// networking and one essential container whose command does not terminate.
fn long_running_revision(family: &str) -> Value {
    json!({
        "family": family,
        "networkMode": "bridge",
        "requiresCompatibilities": ["EC2"],
        "cpu": "256",
        "memory": "256",
        "containerDefinitions": [{
            "name": "app",
            "image": "public.ecr.aws/docker/library/busybox:1.36",
            "cpu": 256,
            "memory": 256,
            "essential": true,
            "command": ["sh", "-c", "sleep 3600"],
        }],
    })
}

/// The task, as `DescribeTasks` reports it.
async fn described_task(router: &MultiServiceRouter, case: &str, cluster: &str, task: &str) -> Value {
    let read = ecs_ok(
        router,
        case,
        "DescribeTasks",
        &json!({ "cluster": cluster, "tasks": [task] }),
    )
    .await;
    read["tasks"][0].clone()
}

/// That task once it is RUNNING: the placement, the capacity it waits for and the start are all
/// owed by the clock, so the wait is for the condition a client polls for.
async fn settled_running_task(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    task: &str,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = described_task(router, case, cluster, task).await;
        if read["lastStatus"].as_str() == Some("RUNNING") {
            return read;
        }
        assert!(
            read["lastStatus"].as_str() != Some("STOPPED"),
            "case {case:?}: expected the task to come up on the capacity the provider acquires, \
             got {read}"
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the task to reach RUNNING, got {read}"
        );
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// THE SAME RULE over the estate a run of work builds: a provider whose group starts EMPTY,
/// whose capacity Amazon ECS acquires for a task parked on it, still carries exactly one
/// managed policy and its scale-out alarm — and the re-target and the refusal behave there too.
///
/// This is the wiring a client that drives cluster capacity through managed scaling builds: the
/// group holds nothing, the run parks, Amazon ECS acquires the host, the agent registers it and
/// the task comes up on it, all while the policy it manages tracks the provider's target.
#[tokio::test]
async fn the_managed_scaling_wiring_stands_while_it_acquires_the_capacity_a_task_needs() {
    let case = "a task parked on a managed-scaling provider whose group starts empty";
    let row = &Row {
        case,
        cluster: "msacquire",
        provider: "msacquireprovider",
        group: "msacquire-asg",
        template: "msacquire-template",
        role: "msacquireEcsInstanceRole",
        profile: "msacquireEcsInstanceProfile",
        target_capacity: 100,
        retarget_to: 80,
        hosts: 0,
        outside: &[101],
    };
    let router = emulator();
    ecs_ok(
        &router,
        case,
        "CreateCluster",
        &json!({ "clusterName": row.cluster }),
    )
    .await;
    instance_profile(&router, row).await;
    let (subnet, security_group) = network(&router, row, "10.77.0.0/16").await;
    let image_id = ssm_parameter(&router, case, ECS_OPTIMIZED_AMI_PARAMETER).await;
    let user_data = ::aws_smithy_types::base64::encode(format!(
        "echo ECS_CLUSTER={} >> /etc/ecs/ecs.config\n",
        row.cluster
    ));
    ec2(
        &router,
        case,
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", row.template),
            ("LaunchTemplateData.ImageId", &image_id),
            ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
            ("LaunchTemplateData.IamInstanceProfile.Name", row.profile),
            ("LaunchTemplateData.SecurityGroupId.1", &security_group),
            ("LaunchTemplateData.UserData", &user_data),
        ],
    )
    .await;
    // The group holds NOTHING: the capacity is Amazon ECS's to acquire when work needs it.
    asg(
        &router,
        case,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", row.group),
            ("LaunchTemplate.LaunchTemplateName", row.template),
            ("LaunchTemplate.Version", "$Latest"),
            ("MinSize", "0"),
            ("MaxSize", "2"),
            ("DesiredCapacity", "0"),
            ("VPCZoneIdentifier", &subnet),
        ],
    )
    .await;
    let group_arn = element(
        &asg(
            &router,
            case,
            "DescribeAutoScalingGroups",
            &[("AutoScalingGroupNames.member.1", row.group)],
        )
        .await,
        "AutoScalingGroupARN",
    );
    ecs_ok(
        &router,
        case,
        "CreateCapacityProvider",
        &json!({
            "name": row.provider,
            "autoScalingGroupProvider": {
                "autoScalingGroupArn": group_arn,
                "managedScaling": { "status": "ENABLED", "targetCapacity": row.target_capacity },
                "managedTerminationProtection": "DISABLED",
            },
        }),
    )
    .await;
    ecs_ok(
        &router,
        case,
        "PutClusterCapacityProviders",
        &json!({
            "cluster": row.cluster,
            "capacityProviders": [row.provider],
            "defaultCapacityProviderStrategy": [
                { "capacityProvider": row.provider, "weight": 1, "base": 0 },
            ],
        }),
    )
    .await;

    // The work: a revision whose essential container's command does not terminate, run through
    // the provider while the group holds no capacity at all.
    let definition = ecs_ok(
        &router,
        case,
        "RegisterTaskDefinition",
        &long_running_revision("msacquire-family"),
    )
    .await;
    let revision = definition["taskDefinition"]["taskDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a registered revision, got {definition}"))
        .to_string();
    let run = ecs_ok(
        &router,
        case,
        "RunTask",
        &json!({
            "cluster": row.cluster,
            "taskDefinition": revision,
            "count": 1,
            "capacityProviderStrategy": [
                { "capacityProvider": row.provider, "weight": 1, "base": 0 },
            ],
        }),
    )
    .await;
    let task_arn = run["tasks"][0]["taskArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected the run to place a task, got {run}"))
        .to_string();

    // Amazon ECS acquires the capacity, its agent registers it, and the task comes up on it.
    let capacity = settled_capacity(&router, case, row.cluster, 1).await;
    let host = capacity[0]["containerInstanceArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a registered host, got {capacity:?}"))
        .to_string();
    let placed = settled_running_task(&router, case, row.cluster, &task_arn).await;
    assert_eq!(
        placed["containerInstanceArn"].as_str(),
        Some(host.as_str()),
        "case {case:?}: expected the task to report the host that runs it, got {placed}"
    );

    // THE WIRING holds over that estate: one policy at the provider's target, its scale-out
    // alarm grading the same series against the same value.
    let target = row.target_capacity as f64;
    let policy = settled_target_value(&router, case, row.group, target).await;
    assert_eq!(
        policy.dimensions,
        expected_dimensions(row.provider, row.cluster),
        "case {case:?}: expected the series to be named by the provider and its cluster, got \
         {policy:?}"
    );
    let alarm = settled_alarm_threshold(&router, case, &policy.alarms, target).await;
    assert_eq!(
        alarm_dimensions(&alarm),
        expected_dimensions(row.provider, row.cluster),
        "case {case:?}: expected the alarm's series to be the policy's, got {alarm}"
    );

    // The re-target moves both, and the provider settles the update it accepted.
    ecs_ok(
        &router,
        case,
        "UpdateCapacityProvider",
        &json!({
            "name": row.provider,
            "cluster": row.cluster,
            "autoScalingGroupProvider": {
                "managedScaling": { "status": "ENABLED", "targetCapacity": row.retarget_to },
            },
        }),
    )
    .await;
    let retargeted = row.retarget_to as f64;
    let moved = settled_target_value(&router, case, row.group, retargeted).await;
    settled_alarm_threshold(&router, case, &moved.alarms, retargeted).await;
    settled_provider(&router, case, row.provider, row.retarget_to).await;

    // And the out-of-range target is refused, with the task still running on its host.
    for outside in row.outside {
        let (status, answer) = ecs(
            &router,
            "UpdateCapacityProvider",
            &json!({
                "name": row.provider,
                "cluster": row.cluster,
                "autoScalingGroupProvider": {
                    "managedScaling": { "status": "ENABLED", "targetCapacity": outside },
                },
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the target capacity {outside} to be refused with 400, got \
             {status} with {answer}"
        );
        assert_eq!(
            error_code(&answer),
            CLIENT_EXCEPTION,
            "case {case:?}: expected {CLIENT_EXCEPTION} for the target capacity {outside}, got \
             {answer}"
        );
        assert_eq!(
            answer["message"].as_str().or(answer["Message"].as_str()),
            Some(TARGET_CAPACITY_MESSAGE),
            "case {case:?}: expected AWS's own sentence for the target capacity {outside}, got \
             {answer}"
        );
    }
    let still_running = described_task(&router, case, row.cluster, &task_arn).await;
    assert_eq!(
        still_running["lastStatus"].as_str(),
        Some("RUNNING"),
        "case {case:?}: expected the task to be running still, got {still_running}"
    );
    let held = group_policies(&router, case, row.group).await;
    assert_eq!(
        held,
        vec![moved],
        "case {case:?}: a refused update leaves the managed policy exactly as it was"
    );
}

/// THE RULE: the whole managed-scaling wiring of a provider whose group holds hosts — the
/// policy, its scale-out alarm, the re-target that moves both, and the out-of-range target
/// that moves nothing.
#[tokio::test]
async fn the_managed_scaling_wiring_stands_over_a_group_that_holds_hosts() {
    let router = emulator();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        ecs_ok(
            &router,
            case,
            "CreateCluster",
            &json!({ "clusterName": row.cluster }),
        )
        .await;
        instance_profile(&router, row).await;
        let (subnet, security_group) =
            network(&router, row, &format!("10.{}.0.0/16", 70 + index)).await;
        let image_id = ssm_parameter(&router, case, ECS_OPTIMIZED_AMI_PARAMETER).await;

        // The user data a launch carries: "user data must be base64-encoded"
        // (`RunInstancesRequest$UserData`), which is what an SDK does to the shell line the
        // documented way of joining a cluster writes ("echo ECS_CLUSTER=<cluster> >>
        // /etc/ecs/ecs.config").
        let user_data = ::aws_smithy_types::base64::encode(format!(
            "echo ECS_CLUSTER={} >> /etc/ecs/ecs.config\n",
            row.cluster
        ));
        ec2(
            &router,
            case,
            "CreateLaunchTemplate",
            &[
                ("LaunchTemplateName", row.template),
                ("LaunchTemplateData.ImageId", &image_id),
                ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
                ("LaunchTemplateData.IamInstanceProfile.Name", row.profile),
                ("LaunchTemplateData.SecurityGroupId.1", &security_group),
                ("LaunchTemplateData.UserData", &user_data),
            ],
        )
        .await;

        // The group holds the hosts from the start, exactly as a client that sizes its
        // capacity before it wires the provider leaves it.
        let hosts = row.hosts.to_string();
        let max_size = (row.hosts + 2).to_string();
        asg(
            &router,
            case,
            "CreateAutoScalingGroup",
            &[
                ("AutoScalingGroupName", row.group),
                ("LaunchTemplate.LaunchTemplateName", row.template),
                ("LaunchTemplate.Version", "$Latest"),
                ("MinSize", "0"),
                ("MaxSize", &max_size),
                ("DesiredCapacity", &hosts),
                ("VPCZoneIdentifier", &subnet),
            ],
        )
        .await;
        // The provider is bound onto the group by the ARN that service minted for it, which is
        // what a client has in hand after it created the group.
        let group_arn = element(
            &asg(
                &router,
                case,
                "DescribeAutoScalingGroups",
                &[("AutoScalingGroupNames.member.1", row.group)],
            )
            .await,
            "AutoScalingGroupARN",
        );
        ecs_ok(
            &router,
            case,
            "CreateCapacityProvider",
            &json!({
                "name": row.provider,
                "autoScalingGroupProvider": {
                    "autoScalingGroupArn": group_arn,
                    "managedScaling": {
                        "status": "ENABLED",
                        "targetCapacity": row.target_capacity,
                    },
                    "managedTerminationProtection": "DISABLED",
                },
            }),
        )
        .await;
        ecs_ok(
            &router,
            case,
            "PutClusterCapacityProviders",
            &json!({
                "cluster": row.cluster,
                "capacityProviders": [row.provider],
                "defaultCapacityProviderStrategy": [
                    { "capacityProvider": row.provider, "weight": 1, "base": 0 },
                ],
            }),
        )
        .await;

        // The hosts the group holds are the cluster's capacity: the agents register them, and
        // nothing about the managed-scaling wiring takes that capacity away again.
        let capacity = settled_capacity(&router, case, row.cluster, row.hosts).await;
        assert_eq!(
            capacity.len(),
            row.hosts,
            "case {case:?}: expected the group's {} host(s) to be {} container instance(s) of \
             {}, got {capacity:?}",
            row.hosts,
            row.hosts,
            row.cluster
        );

        // THE POLICY: one, Amazon ECS's own, over the managed-scaling series of this
        // `(provider, cluster)` pair, at the provider's own target capacity.
        let target = row.target_capacity as f64;
        let policy = settled_target_value(&router, case, row.group, target).await;
        assert_eq!(
            policy.policy_type, TARGET_TRACKING,
            "case {case:?}: expected a {TARGET_TRACKING} policy, got {policy:?}"
        );
        assert_eq!(
            policy.namespace, METRIC_NAMESPACE,
            "case {case:?}: expected the managed-scaling namespace, got {policy:?}"
        );
        assert_eq!(
            policy.metric_name, METRIC_NAME,
            "case {case:?}: expected the reservation metric, got {policy:?}"
        );
        assert_eq!(
            policy.dimensions,
            expected_dimensions(row.provider, row.cluster),
            "case {case:?}: expected the series to be named by the provider and its cluster, \
             got {policy:?}"
        );
        assert!(
            !policy.alarms.is_empty(),
            "case {case:?}: a target-tracking policy is driven by alarms, got {policy:?}"
        );

        // THE ALARM that makes it add capacity: over the same series, grading it above the
        // same value, executing that policy, and named as the high alarm of it.
        let alarm = settled_alarm_threshold(&router, case, &policy.alarms, target).await;
        assert_eq!(
            alarm["Namespace"].as_str(),
            Some(METRIC_NAMESPACE),
            "case {case:?}: expected the alarm over the managed-scaling namespace, got {alarm}"
        );
        assert_eq!(
            alarm["MetricName"].as_str(),
            Some(METRIC_NAME),
            "case {case:?}: expected the alarm over the reservation metric, got {alarm}"
        );
        assert_eq!(
            alarm_dimensions(&alarm),
            expected_dimensions(row.provider, row.cluster),
            "case {case:?}: expected the alarm's series to be the policy's, got {alarm}"
        );
        let alarm_name = alarm["AlarmName"].as_str().unwrap_or_default().to_string();
        assert!(
            alarm_name.contains(SCALE_OUT_NAME_SEGMENT),
            "case {case:?}: expected the scale-out alarm to be named as one, got {alarm}"
        );
        assert_eq!(
            alarm["AlarmActions"]
                .as_array()
                .and_then(|actions| actions.first())
                .and_then(Value::as_str),
            Some(policy.arn.as_str()),
            "case {case:?}: expected the alarm to execute the policy it drives, got {alarm}"
        );

        // And it is an alarm ON THAT METRIC, which is how a client finds it without reading the
        // policy first.
        let on_metric = cloudwatch_ok(
            &router,
            case,
            "DescribeAlarmsForMetric",
            &json!({
                "Namespace": METRIC_NAMESPACE,
                "MetricName": METRIC_NAME,
                "Dimensions": [
                    { "Name": PROVIDER_DIMENSION, "Value": row.provider },
                    { "Name": CLUSTER_DIMENSION, "Value": row.cluster },
                ],
            }),
        )
        .await;
        let named_on_metric: Vec<String> = on_metric["MetricAlarms"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|alarm| alarm["AlarmName"].as_str().unwrap_or_default().to_string())
            .collect();
        assert!(
            named_on_metric.contains(&alarm_name),
            "case {case:?}: expected {alarm_name} among the alarms on the managed-scaling \
             series, got {named_on_metric:?}"
        );

        // A RE-TARGET inside the range follows the provider: the same policy, re-targeted, its
        // alarm grading against the new value, and the provider settling UPDATE_COMPLETE.
        ecs_ok(
            &router,
            case,
            "UpdateCapacityProvider",
            &json!({
                "name": row.provider,
                "cluster": row.cluster,
                "autoScalingGroupProvider": {
                    "managedScaling": {
                        "status": "ENABLED",
                        "targetCapacity": row.retarget_to,
                    },
                },
            }),
        )
        .await;
        let retargeted = row.retarget_to as f64;
        let moved = settled_target_value(&router, case, row.group, retargeted).await;
        assert_eq!(
            moved.name, policy.name,
            "case {case:?}: expected the SAME policy to be re-targeted, got {moved:?} after \
             {policy:?}"
        );
        let moved_alarm = settled_alarm_threshold(&router, case, &moved.alarms, retargeted).await;
        assert_eq!(
            moved_alarm["AlarmName"].as_str(),
            Some(alarm_name.as_str()),
            "case {case:?}: expected the SAME alarm to follow the re-target, got {moved_alarm}"
        );
        settled_provider(&router, case, row.provider, row.retarget_to).await;

        // AND THE REFUSAL: a target capacity outside the published range is refused, and
        // leaves the provider, the policy, the alarm and the capacity exactly as they stood.
        for outside in row.outside {
            let (status, answer) = ecs(
                &router,
                "UpdateCapacityProvider",
                &json!({
                    "name": row.provider,
                    "cluster": row.cluster,
                    "autoScalingGroupProvider": {
                        "managedScaling": {
                            "status": "ENABLED",
                            "targetCapacity": outside,
                        },
                    },
                }),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected the target capacity {outside} to be refused with 400, \
                 got {status} with {answer}"
            );
            assert_eq!(
                error_code(&answer),
                CLIENT_EXCEPTION,
                "case {case:?}: expected {CLIENT_EXCEPTION} for the target capacity {outside}, \
                 got {answer}"
            );
            assert_eq!(
                answer["message"].as_str().or(answer["Message"].as_str()),
                Some(TARGET_CAPACITY_MESSAGE),
                "case {case:?}: expected AWS's own sentence for the target capacity {outside}, \
                 got {answer}"
            );

            let held = described_provider(&router, case, row.provider).await;
            assert_eq!(
                target_capacity_of(&held),
                Some(row.retarget_to),
                "case {case:?}: a refused update leaves the provider at the target capacity in \
                 force, got {held}"
            );
            assert_eq!(
                held["updateStatus"].as_str(),
                Some(UPDATE_COMPLETE),
                "case {case:?}: a refused update leaves the last applied update complete, got \
                 {held}"
            );
            let unchanged = group_policies(&router, case, row.group).await;
            assert_eq!(
                unchanged,
                vec![moved.clone()],
                "case {case:?}: a refused update leaves the managed policy exactly as it was"
            );
            let unchanged_alarm = scale_out_alarm(&router, case, &moved.alarms).await;
            assert_eq!(
                unchanged_alarm["Threshold"].as_f64(),
                Some(retargeted),
                "case {case:?}: a refused update leaves the alarm grading against the target \
                 capacity in force, got {unchanged_alarm}"
            );
            let still_there = connected_capacity(&router, case, row.cluster).await;
            assert_eq!(
                still_there.len(),
                row.hosts,
                "case {case:?}: expected the cluster to still hold its {} host(s), got \
                 {still_there:?}",
                row.hosts
            );
        }
    }
}
