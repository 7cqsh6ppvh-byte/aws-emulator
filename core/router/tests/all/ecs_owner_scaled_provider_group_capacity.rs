// SPDX-License-Identifier: CC0-1.0

//! The capacity an OWNER gives a cluster through the Auto Scaling group a capacity provider
//! binds onto: a capacity change the owner makes on that group is what the cluster's capacity
//! follows.
//!
//! RULE under test, from `ManagedScaling`'s own documentation — "If managed scaling is off,
//! the user must manage the scaling of the Auto Scaling group" — read together with
//! `AutoScalingGroupProvider$autoScalingGroupArn` ("The Amazon Resource Name (ARN) that
//! identifies the Auto Scaling group, or the Auto Scaling group name"),
//! `RegisterContainerInstance` ("this action is only used by the Amazon ECS agent, and it is
//! not intended for use outside of the agent ... Registers an EC2 instance into the specified
//! cluster") and the EC2 launch type ("runs your tasks on Amazon EC2 instances registered to
//! your cluster"):
//!
//! > **A capacity change the OWNER makes on the group a capacity provider binds onto is the
//! > cluster's capacity**: every instance the group launches with the container agent's
//! > cluster in its user data becomes an `ACTIVE`, agent-connected container instance of that
//! > cluster carrying its own `ec2InstanceId` and naming that provider as the one it belongs
//! > to, a service placed through the provider runs its tasks on those container instances and
//! > nowhere else, and a capacity change that takes the instances away takes their
//! > registrations with them — whichever writer the owner makes the change with, and however
//! > the provider's (off) managed scaling is stated.
//!
//! Five crates have to agree for this to hold, which is why the suite lives here: AWS IAM
//! holds the instance profile the hosts run under, AWS Systems Manager publishes the
//! ECS-optimized AMI the launch template boots, Amazon EC2 holds that template and the
//! instances, Amazon EC2 Auto Scaling holds the group and launches into it, and Amazon ECS
//! owns the provider, the registrations and the service placed through it. Every resource is
//! created through its OWN API and every value asserted is read back through one — nothing is
//! written into a store by hand.
//!
//! The rows differ along what the rule generalises over: WHICH writer the owner raises the
//! capacity with (`UpdateAutoScalingGroup`, `SetDesiredCapacity`), how many instances the
//! change asks for (one, two), how the provider states that its managed scaling is off (a
//! `DISABLED` block, and no `managedScaling` block at all — the documented default), where the
//! strategy that routes the service's tasks through the provider is declared (the cluster's
//! default strategy, or the service's own) and how many tasks that service asks for. The case
//! beside the table is the contrast the rule is read against: a machine the group did not
//! launch.
//!
//! Every wait here ends on the CONDITION a client polls for — the group's instances, the
//! registrations the agents make, the placements the scheduler then makes, and the
//! registrations the scale-in withdraws — never on a span of the clock; the deadlines are only
//! there so a convergence that never happens fails the case instead of hanging it.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element readers this test crate keeps for awsQuery suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{element, elements, form_encode};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The API versions the ec2Query, Auto Scaling and IAM query bodies carry.
const EC2_API_VERSION: &str = "2016-11-15";
const ASG_API_VERSION: &str = "2011-01-01";
const IAM_API_VERSION: &str = "2010-05-08";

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

/// `Task$lastStatus` of a task that is running.
const RUNNING: &str = "RUNNING";

/// How often a wait looks again, and how long it keeps looking: the launches, the agents'
/// registrations, the placements and the terminations are all owed by the CLOCK, so each wait
/// ends on its condition with generous margin for a loaded test machine.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);
const DEADLINE: Duration = Duration::from_secs(180);

/// Which writer the owner raises the group's capacity with. Both are capacity changes a client
/// makes on a group it owns: `SetDesiredCapacity` "sets the size of the specified Auto Scaling
/// group", and `UpdateAutoScalingGroup` carries `DesiredCapacity` beside the rest of the
/// group's configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writer {
    UpdateAutoScalingGroup,
    SetDesiredCapacity,
}

impl Writer {
    /// The Auto Scaling action this writer is.
    fn action(self) -> &'static str {
        match self {
            Self::UpdateAutoScalingGroup => "UpdateAutoScalingGroup",
            Self::SetDesiredCapacity => "SetDesiredCapacity",
        }
    }
}

/// Where the strategy that routes the service's tasks through the provider is declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Strategy {
    /// `PutClusterCapacityProviders$defaultCapacityProviderStrategy` — "the capacity provider
    /// strategy to use by default for the cluster".
    ClusterDefault,
    /// `CreateService$capacityProviderStrategy` — the service's own.
    ServiceOwn,
}

/// One row: how the owner raises the capacity, how much of it, how the provider states its
/// (off) managed scaling, where the strategy lives, how many tasks the service wants, and the
/// names this row's own resources take so no two rows collide.
struct Row {
    case: &'static str,
    writer: Writer,
    /// The `DesiredCapacity` the owner raises the group to, which is how many hosts must
    /// register.
    capacity: i64,
    /// Whether the provider states `managedScaling: {status: DISABLED}`, or no
    /// `managedScaling` block at all (the documented default, which is off).
    states_managed_scaling: bool,
    strategy: Strategy,
    /// `CreateService$desiredCount`: how many tasks the cluster places on that capacity.
    desired_count: i64,
    cluster: &'static str,
    group: &'static str,
    provider: &'static str,
    template: &'static str,
    family: &'static str,
    service: &'static str,
    role: &'static str,
    profile: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "the recorded shape: one host raised by UpdateAutoScalingGroup, one task through \
               the cluster's default strategy",
        writer: Writer::UpdateAutoScalingGroup,
        capacity: 1,
        states_managed_scaling: true,
        strategy: Strategy::ClusterDefault,
        desired_count: 1,
        cluster: "ownerscaleone",
        group: "ownerscaleone-asg",
        provider: "ownerscaleone-cp",
        template: "ownerscaleone-lt",
        family: "ownerscaleoneapp",
        service: "ownerscaleone-service",
        role: "ownerscaleoneEcsInstanceRole",
        profile: "ownerscaleoneEcsInstanceProfile",
    },
    Row {
        case: "two hosts raised by SetDesiredCapacity on a provider stating no managed-scaling \
               block, two tasks through the service's own strategy",
        writer: Writer::SetDesiredCapacity,
        capacity: 2,
        states_managed_scaling: false,
        strategy: Strategy::ServiceOwn,
        desired_count: 2,
        cluster: "ownerscaletwo",
        group: "ownerscaletwo-asg",
        provider: "ownerscaletwo-cp",
        template: "ownerscaletwo-lt",
        family: "ownerscaletwoapp",
        service: "ownerscaletwo-service",
        role: "ownerscaletwoEcsInstanceRole",
        profile: "ownerscaletwoEcsInstanceProfile",
    },
];

/// The emulator as it is ASSEMBLED, on one engine: every service the binary serves, which is
/// what makes the five crates this rule spans agree the way they do in production.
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

/// One `awsJson1_1` Amazon ECS call that has to succeed, answered with the parsed body.
async fn ecs(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ecs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AmazonEC2ContainerServiceV20141113.{operation}"),
        )
        .header("authorization", authorization("ecs"))
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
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
    assert_eq!(
        status, 200,
        "case {case:?}: expected ecs {operation} to answer 200, got {status} with {parsed}"
    );
    parsed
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
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    query(router, case, "ec2", EC2_API_VERSION, action, params).await
}

/// One Amazon EC2 Auto Scaling call.
async fn asg(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    query(router, case, "autoscaling", ASG_API_VERSION, action, params).await
}

/// One AWS IAM call.
async fn iam(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    query(router, case, "iam", IAM_API_VERSION, action, params).await
}

/// The value AWS Systems Manager holds for one public parameter, read the way a client
/// resolves the ECS-optimized AMI before it configures a launch.
async fn ssm_parameter(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ssm.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", "AmazonSSM.GetParameter")
        .header("authorization", authorization("ssm"))
        .body(Bytes::from(
            serde_json::to_vec(&json!({ "Name": name })).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = serde_json::from_slice(&payload).unwrap_or(Value::Null);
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

/// The instance ids Amazon EC2 Auto Scaling reports for `group`, read through that service's
/// own API — the hosts the group's capacity change launched.
async fn group_instances(router: &MultiServiceRouter, case: &str, group: &str) -> Vec<String> {
    let described = asg(
        router,
        case,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    elements(&described, "InstanceId")
}

/// The container instances of `cluster` whose status is `ACTIVE` and whose agent is connected,
/// as a client reads them: `ListContainerInstances` and then `DescribeContainerInstances`.
async fn connected_capacity(router: &MultiServiceRouter, case: &str, cluster: &str) -> Vec<Value> {
    let listed = ecs(
        router,
        case,
        "ListContainerInstances",
        json!({ "cluster": cluster, "status": ACTIVE }),
    )
    .await;
    let arns: Vec<Value> = listed["containerInstanceArns"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ecs(
        router,
        case,
        "DescribeContainerInstances",
        json!({ "cluster": cluster, "containerInstances": arns }),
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

/// The service's `RUNNING` tasks, as a client reads them: `ListTasks` narrowed to the service,
/// then `DescribeTasks` over what it answered.
async fn running_tasks(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    service: &str,
) -> Vec<Value> {
    let listed = ecs(
        router,
        case,
        "ListTasks",
        json!({ "cluster": cluster, "serviceName": service, "desiredStatus": RUNNING }),
    )
    .await;
    let arns: Vec<Value> = listed["taskArns"].as_array().cloned().unwrap_or_default();
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ecs(
        router,
        case,
        "DescribeTasks",
        json!({ "cluster": cluster, "tasks": arns }),
    )
    .await;
    described["tasks"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|task| task["lastStatus"].as_str() == Some(RUNNING))
        .collect()
}

/// A required string member of one record.
fn member(record: &Value, name: &str, case: &str) -> String {
    record[name]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {name} on {record}"))
        .to_string()
}

#[tokio::test]
async fn an_owner_scaled_provider_group_is_the_clusters_capacity() {
    let router = emulator();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        ecs(
            &router,
            case,
            "CreateCluster",
            json!({ "clusterName": row.cluster }),
        )
        .await;
        instance_profile(&router, row).await;
        let (subnet, security_group) =
            network(&router, row, &format!("10.{}.0.0/16", 90 + index)).await;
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

        // The group holds NO capacity when it is created: the whole point of the rule is that
        // the capacity is the OWNER's to add afterwards.
        let max_size = (row.capacity + 1).to_string();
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

        let mut provider = json!({
            "autoScalingGroupArn": group_arn,
            "managedTerminationProtection": "DISABLED",
        });
        if row.states_managed_scaling {
            provider["managedScaling"] = json!({ "status": "DISABLED" });
        }
        ecs(
            &router,
            case,
            "CreateCapacityProvider",
            json!({ "name": row.provider, "autoScalingGroupProvider": provider }),
        )
        .await;
        let strategy = json!([{ "capacityProvider": row.provider, "weight": 1, "base": 0 }]);
        let association = match row.strategy {
            Strategy::ClusterDefault => json!({
                "cluster": row.cluster,
                "capacityProviders": [row.provider],
                "defaultCapacityProviderStrategy": strategy,
            }),
            Strategy::ServiceOwn => json!({
                "cluster": row.cluster,
                "capacityProviders": [row.provider],
                "defaultCapacityProviderStrategy": [],
            }),
        };
        ecs(&router, case, "PutClusterCapacityProviders", association).await;

        // The capacity change the OWNER makes, the only thing that adds capacity while the
        // provider's managed scaling is off.
        let capacity = row.capacity.to_string();
        let parameters: Vec<(&str, &str)> = match row.writer {
            Writer::UpdateAutoScalingGroup => vec![
                ("AutoScalingGroupName", row.group),
                ("DesiredCapacity", &capacity),
                ("MinSize", "0"),
            ],
            Writer::SetDesiredCapacity => vec![
                ("AutoScalingGroupName", row.group),
                ("DesiredCapacity", &capacity),
            ],
        };
        asg(&router, case, row.writer.action(), &parameters).await;

        // The hosts the change launched are the account's own, reported by the group...
        let launched = group_instances(&router, case, row.group).await;
        assert_eq!(
            launched.len(),
            row.capacity as usize,
            "case {case:?}: expected the {} to launch {} instance(s) into {}, got {launched:?}",
            row.writer.action(),
            row.capacity,
            row.group
        );

        // ...and every one of them registers as this cluster's capacity, carrying its own
        // Amazon EC2 instance id.
        let capacity = settled_capacity(&router, case, row.cluster, launched.len()).await;
        let registered: BTreeSet<String> = capacity
            .iter()
            .map(|instance| member(instance, "ec2InstanceId", case))
            .collect();
        assert_eq!(
            registered,
            launched.iter().cloned().collect::<BTreeSet<String>>(),
            "case {case:?}: expected the registrations of {} to carry the launched instance \
             ids {launched:?}, got {registered:?}",
            row.cluster
        );
        let hosts: BTreeSet<String> = capacity
            .iter()
            .map(|instance| member(instance, "containerInstanceArn", case))
            .collect();

        // Each registration reports the PROVIDER whose group brought the machine up:
        // "The capacity provider that's associated with the container instance."
        for instance in &capacity {
            assert_eq!(
                instance["capacityProviderName"].as_str(),
                Some(row.provider),
                "case {case:?}: expected the container instance of {} to report the capacity \
                 provider whose group launched it, got {instance}",
                member(instance, "ec2InstanceId", case)
            );
        }

        // A service placed THROUGH the provider runs its tasks on that capacity.
        let definition = ecs(
            &router,
            case,
            "RegisterTaskDefinition",
            json!({
                "family": row.family,
                "networkMode": "bridge",
                "requiresCompatibilities": ["EC2"],
                "containerDefinitions": [{
                    "name": "app",
                    "image": "public.ecr.aws/docker/library/busybox:stable",
                    "cpu": 64,
                    "memory": 128,
                    "command": ["sh", "-c", "sleep 3600"],
                    "essential": true,
                }],
            }),
        )
        .await;
        let revision = member(&definition["taskDefinition"], "taskDefinitionArn", case);
        let mut service = json!({
            "cluster": row.cluster,
            "serviceName": row.service,
            "taskDefinition": revision,
            "desiredCount": row.desired_count,
            "placementConstraints": [{ "type": "distinctInstance" }],
        });
        if row.strategy == Strategy::ServiceOwn {
            service["capacityProviderStrategy"] = strategy;
        }
        ecs(&router, case, "CreateService", service).await;

        let wanted = row.desired_count as usize;
        let deadline = Instant::now() + DEADLINE;
        let mut placed = running_tasks(&router, case, row.cluster, row.service).await;
        while placed.len() < wanted && Instant::now() < deadline {
            ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
            placed = running_tasks(&router, case, row.cluster, row.service).await;
        }
        assert_eq!(
            placed.len(),
            wanted,
            "case {case:?}: expected {wanted} {RUNNING} task(s) of {}, got {placed:?}",
            row.service
        );
        for task in &placed {
            let host = member(task, "containerInstanceArn", case);
            assert!(
                hosts.contains(&host),
                "case {case:?}: expected the task {} to run on one of the cluster's hosts \
                 {hosts:?}, got {host:?}",
                member(task, "taskArn", case)
            );
        }

        // The service reports the same arithmetic, and so do the hosts themselves.
        let described = ecs(
            &router,
            case,
            "DescribeServices",
            json!({ "cluster": row.cluster, "services": [row.service] }),
        )
        .await;
        assert_eq!(
            described["services"][0]["runningCount"].as_i64(),
            Some(row.desired_count),
            "case {case:?}: expected {} to report {} running task(s), got {described}",
            row.service,
            row.desired_count
        );
        let hosted = connected_capacity(&router, case, row.cluster).await;
        let on_hosts: i64 = hosted
            .iter()
            .map(|instance| instance["runningTasksCount"].as_i64().unwrap_or_default())
            .sum();
        assert_eq!(
            on_hosts, row.desired_count,
            "case {case:?}: expected the cluster's hosts to carry {} running task(s) between \
             them, got {hosted:?}",
            row.desired_count
        );

        // And the capacity is the owner's to take back: a change down to none leaves the
        // cluster reporting no capacity at all.
        asg(
            &router,
            case,
            "SetDesiredCapacity",
            &[
                ("AutoScalingGroupName", row.group),
                ("DesiredCapacity", "0"),
            ],
        )
        .await;
        let deadline = Instant::now() + DEADLINE;
        loop {
            let remaining = connected_capacity(&router, case, row.cluster).await;
            if remaining.is_empty() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the scale-in to leave {} with no {ACTIVE} capacity, \
                 got {remaining:?}",
                row.cluster
            );
            ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        }
    }
}

/// The contrast the rule is read against: a machine the provider's group did NOT launch is
/// capacity of the cluster all the same, and belongs to no capacity provider — so the member
/// tracks the group the machine came up in rather than the providers its cluster happens to be
/// associated with.
#[tokio::test]
async fn a_host_no_providers_group_launched_belongs_to_no_capacity_provider() {
    let case = "a host launched by its owner into a cluster that has a provider-backed group";
    let row = &ROWS[0];
    let cluster = "ownerscalecontrast";
    let router = emulator();
    ecs(
        &router,
        case,
        "CreateCluster",
        json!({ "clusterName": cluster }),
    )
    .await;
    instance_profile(&router, row).await;
    let (subnet, _) = network(&router, row, "10.95.0.0/16").await;
    let image_id = ssm_parameter(&router, case, ECS_OPTIMIZED_AMI_PARAMETER).await;

    // The group and the provider over it exist and are associated with the cluster — but this
    // host is launched by the CALLER, outside the group.
    ec2(
        &router,
        case,
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", row.template),
            ("LaunchTemplateData.ImageId", &image_id),
            ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
        ],
    )
    .await;
    asg(
        &router,
        case,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", row.group),
            ("LaunchTemplate.LaunchTemplateName", row.template),
            ("MinSize", "0"),
            ("MaxSize", "1"),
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
    ecs(
        &router,
        case,
        "CreateCapacityProvider",
        json!({
            "name": row.provider,
            "autoScalingGroupProvider": {
                "autoScalingGroupArn": group_arn,
                "managedScaling": { "status": "DISABLED" },
                "managedTerminationProtection": "DISABLED",
            },
        }),
    )
    .await;
    ecs(
        &router,
        case,
        "PutClusterCapacityProviders",
        json!({
            "cluster": cluster,
            "capacityProviders": [row.provider],
            "defaultCapacityProviderStrategy": [
                { "capacityProvider": row.provider, "weight": 1, "base": 0 },
            ],
        }),
    )
    .await;

    let user_data = ::aws_smithy_types::base64::encode(format!(
        "#!/bin/bash\necho ECS_CLUSTER={cluster} >> /etc/ecs/ecs.config\n"
    ));
    let launched = element(
        &ec2(
            &router,
            case,
            "RunInstances",
            &[
                ("ImageId", &image_id),
                ("InstanceType", INSTANCE_TYPE),
                ("SubnetId", &subnet),
                ("MinCount", "1"),
                ("MaxCount", "1"),
                ("UserData", &user_data),
                ("IamInstanceProfile.Name", row.profile),
            ],
        )
        .await,
        "instanceId",
    );

    let capacity = settled_capacity(&router, case, cluster, 1).await;
    assert_eq!(
        capacity
            .iter()
            .map(|instance| member(instance, "ec2InstanceId", case))
            .collect::<Vec<String>>(),
        vec![launched.clone()],
        "case {case:?}: expected the cluster's one host to be the launched machine \
         {launched:?}, got {capacity:?}"
    );
    assert!(
        capacity[0]
            .get("capacityProviderName")
            .is_none_or(Value::is_null),
        "case {case:?}: expected the host {launched:?} to belong to no capacity provider, got \
         {}",
        capacity[0]
    );
}
