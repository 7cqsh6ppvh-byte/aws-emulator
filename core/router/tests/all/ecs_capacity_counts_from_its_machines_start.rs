// SPDX-License-Identifier: CC0-1.0

//! WHEN capacity an Amazon EC2 instance gives a cluster starts counting: the instant that
//! MACHINE came up, and never a span Amazon ECS adds after it.
//!
//! RULE under test, from `RegisterContainerInstance` ("this action is only used by the Amazon
//! ECS agent, and it is not intended for use outside of the agent ... Registers an EC2
//! instance into the specified cluster") read together with the EC2 launch type ("runs your
//! tasks on Amazon EC2 instances registered to your cluster") and `ManagedScaling`'s "if
//! managed scaling is off, the user must manage the scaling of the Auto Scaling group":
//!
//! > **An instance of the account whose user data configures the container agent with a
//! > cluster of the account is that cluster's `ACTIVE`, agent-connected container instance
//! > from the instant its MACHINE CAME UP** — so a machine Amazon EC2 is still bringing up is
//! > no capacity yet, while a machine another service of this emulator already brought up
//! > inside the call that asked for it (an Auto Scaling group's capacity change, which holds
//! > the member in service by the time it answers) is capacity on the FIRST read after that
//! > call, with no further span of Amazon ECS's own to wait out.
//!
//! Why it is a rule about the FIRST read rather than about a duration: a client of a
//! capacity-provider flow chains several lifecycle steps (capacity registers, a service places
//! a task on it, the task stops, the capacity goes) and polls each one at AWS scale — tens of
//! seconds per look. Every span this emulator interposes AFTER the call that already decided a
//! step costs such a client one whole polling interval, so a span added on top of a machine's
//! own start is invisible work that pushes a chained flow past its own deadlines. It is the
//! same reading Amazon EC2 Auto Scaling settles its launches on, which is why the two agree:
//! a member the group reports in service is an instance Amazon EC2 reports running, on a
//! machine whose guest has booted.
//!
//! Four crates have to agree for this to hold, which is why the suite lives here: AWS Systems
//! Manager publishes the ECS-optimized AMI the launch template boots, Amazon EC2 holds that
//! template, the instances and their guests, Amazon EC2 Auto Scaling holds the group and
//! launches into it, and Amazon ECS owns the provider, the registrations and the service placed
//! through them. Every resource is created through its OWN API and every value asserted is
//! read back through one — nothing is written into a store by hand.
//!
//! The rows differ along what the rule generalises over: HOW the machine was launched (an Auto
//! Scaling group capacity change through `UpdateAutoScalingGroup`, the same change through
//! `SetDesiredCapacity`, and a `RunInstances` launch the caller made itself), how many machines
//! the change asks for (one, two) and how the group's provider states its (off) managed
//! scaling. The `RunInstances` row is the other half of the rule: a machine Amazon EC2 is still
//! bringing up is not capacity, which is asserted against Amazon EC2's own reading of that same
//! machine rather than against a stopwatch.
//!
//! The last leg drives the whole capacity-provider flow the rule exists for — a service placed
//! through the provider reaching `runningCount` 1 on the registered host, scaled back to zero,
//! deleted, and the capacity taken away again — so the chain a client polls is proved to settle
//! and not merely its first step. Every wait there ends on the CONDITION, with a deadline only
//! so a convergence that never happens fails the case instead of hanging it.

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

/// The API versions the ec2Query and Auto Scaling query bodies carry.
const EC2_API_VERSION: &str = "2016-11-15";
const ASG_API_VERSION: &str = "2011-01-01";

/// The public parameter AWS publishes the ECS-optimized AMI's id under, which is where a launch
/// reads the image the container agent ships in.
const ECS_OPTIMIZED_AMI_PARAMETER: &str =
    "/aws/service/ecs/optimized-ami/amazon-linux-2/recommended/image_id";

/// The instance type every machine below is launched as.
const INSTANCE_TYPE: &str = "t3.micro";

/// `ContainerInstance$status` of a registration whose host can take placements.
const ACTIVE: &str = "ACTIVE";

/// `Task$lastStatus` of a task that is running.
const RUNNING: &str = "RUNNING";

/// `Instance$State` of a machine Amazon EC2 is still bringing up, and of one that is up
/// (`InstanceStateName`).
const EC2_PENDING: &str = "pending";
const EC2_RUNNING: &str = "running";

/// How often a wait looks again, and how long it keeps looking: the placements and the
/// terminations the last leg waits on are owed by the CLOCK, so each wait ends on its condition
/// with generous margin for a loaded test machine.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);
const DEADLINE: Duration = Duration::from_secs(120);

/// Which writer the owner raises the group's capacity with, or no group at all: a machine the
/// CALLER launched itself through Amazon EC2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Launch {
    /// `UpdateAutoScalingGroup`, which carries `DesiredCapacity` beside the rest of the
    /// group's configuration.
    UpdateAutoScalingGroup,
    /// `SetDesiredCapacity`, which "sets the size of the specified Auto Scaling group".
    SetDesiredCapacity,
    /// `RunInstances`: the machine is the caller's own, and Amazon EC2 brings it up on its own
    /// span.
    RunInstances,
}

/// One row: how the machines are launched, how many of them, how the provider states its (off)
/// managed scaling, whether the row drives the whole capacity-provider flow afterwards, and the
/// names this row's own resources take so no two rows collide.
struct Row {
    case: &'static str,
    launch: Launch,
    /// How many machines the launch brings up, which is how many hosts must register.
    hosts: usize,
    /// Whether the provider states `managedScaling: {status: DISABLED}`, or no `managedScaling`
    /// block at all (the documented default, which is off).
    states_managed_scaling: bool,
    /// Whether this row goes on to place a service through the provider and tear it down again.
    drives_the_flow: bool,
    slug: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "one host raised by UpdateAutoScalingGroup, then the whole provider-driven flow",
        launch: Launch::UpdateAutoScalingGroup,
        hosts: 1,
        states_managed_scaling: true,
        drives_the_flow: true,
        slug: "cpspanone",
    },
    Row {
        case: "two hosts raised by SetDesiredCapacity on a provider stating no managed-scaling \
               block",
        launch: Launch::SetDesiredCapacity,
        hosts: 2,
        states_managed_scaling: false,
        drives_the_flow: false,
        slug: "cpspantwo",
    },
    Row {
        case: "a machine the caller launched itself with RunInstances",
        launch: Launch::RunInstances,
        hosts: 1,
        states_managed_scaling: true,
        drives_the_flow: false,
        slug: "cpspanown",
    },
];

/// The emulator as it is ASSEMBLED, on one engine: every service the binary serves, which is
/// what makes the four crates this rule spans agree the way they do in production.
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

/// One form-encoded query call that has to succeed, answered with its XML body: the one calling
/// convention Amazon EC2, Amazon EC2 Auto Scaling and AWS Systems Manager's query siblings are
/// reached through here.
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
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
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

/// The value AWS Systems Manager holds for one public parameter, read the way a client resolves
/// the ECS-optimized AMI before it configures a launch.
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
    let payload = response.into_body();
    let parsed: Value = serde_json::from_slice(&payload).unwrap_or(Value::Null);
    parsed["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a value for {name}, got {parsed}"))
        .to_string()
}

/// The user data a launch carries: "user data must be base64-encoded"
/// (`RunInstancesRequest$UserData`), which is what an SDK does to the shell line the documented
/// way of joining a cluster writes ("echo ECS_CLUSTER=<cluster> >> /etc/ecs/ecs.config").
fn agent_user_data(cluster: &str) -> String {
    ::aws_smithy_types::base64::encode(format!(
        "#!/bin/bash\necho ECS_CLUSTER={cluster} >> /etc/ecs/ecs.config\n"
    ))
}

/// One VPC and one subnet of it, created through Amazon EC2's own API: where this row's
/// machines are placed.
async fn given_subnet(router: &MultiServiceRouter, case: &str, block: &str) -> String {
    let vpc = element(
        &ec2(router, case, "CreateVpc", &[("CidrBlock", block)]).await,
        "vpcId",
    );
    let zone = format!("{REGION}a");
    element(
        &ec2(
            router,
            case,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", &block.replace("0.0/16", "0.0/24")),
                ("AvailabilityZone", &zone),
            ],
        )
        .await,
        "subnetId",
    )
}

/// The state Amazon EC2 reports for ONE instance of the account — its own reading of whether
/// that machine is up.
async fn ec2_instance_state(router: &MultiServiceRouter, case: &str, instance_id: &str) -> String {
    let described = ec2(
        router,
        case,
        "DescribeInstances",
        &[("InstanceId.1", instance_id)],
    )
    .await;
    // `Instance$State` is the `instanceState` structure, whose `name` is the state name.
    let state = element(&described, "instanceState");
    element(&state, "name")
}

/// The container-instance ARNs the cluster reports as `ACTIVE` capacity.
async fn active_capacity(router: &MultiServiceRouter, case: &str, cluster: &str) -> Vec<Value> {
    let listed = ecs(
        router,
        case,
        "ListContainerInstances",
        json!({ "cluster": cluster, "status": ACTIVE }),
    )
    .await;
    listed["containerInstanceArns"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Those container instances as `DescribeContainerInstances` reports them, narrowed to the ones
/// whose agent is connected and whose status is `ACTIVE`.
async fn described_capacity(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    arns: &[Value],
) -> Vec<Value> {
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

/// A required string member of one record.
fn member(record: &Value, name: &str, case: &str) -> String {
    record[name]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {name} on {record}"))
        .to_string()
}

/// `Service$runningCount` of one service, as a client reads it.
async fn running_count(router: &MultiServiceRouter, case: &str, cluster: &str, service: &str) -> i64 {
    let described = ecs(
        router,
        case,
        "DescribeServices",
        json!({ "cluster": cluster, "services": [service] }),
    )
    .await;
    described["services"][0]["runningCount"]
        .as_i64()
        .unwrap_or(-1)
}

#[tokio::test]
async fn capacity_counts_from_the_instant_its_machine_came_up() {
    let router = emulator();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let cluster = format!("{}-cluster", row.slug);
        let group = format!("{}-asg", row.slug);
        let provider = format!("{}-cp", row.slug);
        let template = format!("{}-lt", row.slug);

        ecs(&router, case, "CreateCluster", json!({ "clusterName": cluster })).await;
        let subnet = given_subnet(&router, case, &format!("10.{}.0.0/16", 70 + index)).await;
        let image_id = ssm_parameter(&router, case, ECS_OPTIMIZED_AMI_PARAMETER).await;
        let user_data = agent_user_data(&cluster);
        ec2(
            &router,
            case,
            "CreateLaunchTemplate",
            &[
                ("LaunchTemplateName", &template),
                ("LaunchTemplateData.ImageId", &image_id),
                ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
                ("LaunchTemplateData.UserData", &user_data),
            ],
        )
        .await;

        // The group holds NO capacity when it is created, and the provider over it is the
        // cluster's default strategy: the capacity is the owner's to add afterwards.
        let max_size = (row.hosts + 1).to_string();
        asg(
            &router,
            case,
            "CreateAutoScalingGroup",
            &[
                ("AutoScalingGroupName", &group),
                ("LaunchTemplate.LaunchTemplateName", &template),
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
                &[("AutoScalingGroupNames.member.1", &group)],
            )
            .await,
            "AutoScalingGroupARN",
        );
        let mut binding = json!({
            "autoScalingGroupArn": group_arn,
            "managedTerminationProtection": "DISABLED",
        });
        if row.states_managed_scaling {
            binding["managedScaling"] = json!({ "status": "DISABLED" });
        }
        ecs(
            &router,
            case,
            "CreateCapacityProvider",
            json!({ "name": provider, "autoScalingGroupProvider": binding }),
        )
        .await;
        let strategy = json!([{ "capacityProvider": provider, "weight": 1, "base": 0 }]);
        ecs(
            &router,
            case,
            "PutClusterCapacityProviders",
            json!({
                "cluster": cluster,
                "capacityProviders": [provider],
                "defaultCapacityProviderStrategy": strategy,
            }),
        )
        .await;

        // The launch, and the machines it brought up — read back through the service that
        // launched them.
        let wanted = row.hosts.to_string();
        let launched: Vec<String> = match row.launch {
            Launch::UpdateAutoScalingGroup | Launch::SetDesiredCapacity => {
                let parameters: Vec<(&str, &str)> = match row.launch {
                    Launch::UpdateAutoScalingGroup => vec![
                        ("AutoScalingGroupName", group.as_str()),
                        ("DesiredCapacity", wanted.as_str()),
                        ("MinSize", "0"),
                    ],
                    _ => vec![
                        ("AutoScalingGroupName", group.as_str()),
                        ("DesiredCapacity", wanted.as_str()),
                    ],
                };
                let action = match row.launch {
                    Launch::UpdateAutoScalingGroup => "UpdateAutoScalingGroup",
                    _ => "SetDesiredCapacity",
                };
                asg(&router, case, action, &parameters).await;
                elements(
                    &asg(
                        &router,
                        case,
                        "DescribeAutoScalingGroups",
                        &[("AutoScalingGroupNames.member.1", &group)],
                    )
                    .await,
                    "InstanceId",
                )
            }
            Launch::RunInstances => elements(
                &ec2(
                    &router,
                    case,
                    "RunInstances",
                    &[
                        ("ImageId", &image_id),
                        ("InstanceType", INSTANCE_TYPE),
                        ("SubnetId", &subnet),
                        ("MinCount", &wanted),
                        ("MaxCount", &wanted),
                        ("UserData", &user_data),
                    ],
                )
                .await,
                "instanceId",
            ),
        };
        assert_eq!(
            launched.len(),
            row.hosts,
            "case {case:?}: expected the launch to bring up {} machine(s), got {launched:?}",
            row.hosts
        );

        // THE RULE, on the FIRST read after the launch: the cluster's capacity is exactly the
        // machines that are UP. Amazon ECS is asked first and Amazon EC2 second, and a machine
        // only ever moves forward, so a machine Amazon EC2 still reports `pending` here was
        // `pending` when the cluster was read — no stopwatch is involved either way.
        let listed = active_capacity(&router, case, &cluster).await;
        let states: Vec<String> = {
            let mut read = Vec::new();
            for instance_id in &launched {
                read.push(ec2_instance_state(&router, case, instance_id).await);
            }
            read
        };
        let up = states.iter().all(|state| state == EC2_RUNNING);
        let coming_up = states.iter().all(|state| state == EC2_PENDING);
        assert!(
            up || coming_up,
            "case {case:?}: expected Amazon EC2 to report every machine of one launch at one \
             state, got {states:?}"
        );
        if up {
            assert_eq!(
                listed.len(),
                row.hosts,
                "case {case:?}: the machines {launched:?} are up ({states:?}), so the first read \
                 of {cluster} must report all {} of them as capacity, got {listed:?}",
                row.hosts
            );
        } else {
            assert!(
                listed.is_empty(),
                "case {case:?}: Amazon EC2 is still bringing the machines {launched:?} up \
                 ({states:?}), so {cluster} must report no capacity yet, got {listed:?}"
            );
        }
        // An Auto Scaling group holds its member in service by the time the capacity change
        // answers, so that half of the rule is pinned outright for the rows that launched one.
        if row.launch != Launch::RunInstances {
            assert!(
                up,
                "case {case:?}: a group's capacity change holds its machines in service by the \
                 time it answers, so {launched:?} must be up on the next read, got {states:?}"
            );
        }

        // Whichever half the first read was, the capacity settles on the machines' own start
        // and carries what the agent reports about each of them.
        let deadline = Instant::now() + DEADLINE;
        let arns = loop {
            let arns = active_capacity(&router, case, &cluster).await;
            if arns.len() == row.hosts {
                break arns;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {} {ACTIVE} container instance(s) of {cluster}, got \
                 {arns:?}",
                row.hosts
            );
            ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        };
        let hosts = described_capacity(&router, case, &cluster, &arns).await;
        assert_eq!(
            hosts
                .iter()
                .map(|host| member(host, "ec2InstanceId", case))
                .collect::<BTreeSet<String>>(),
            launched.iter().cloned().collect::<BTreeSet<String>>(),
            "case {case:?}: expected the agent-connected registrations of {cluster} to carry the \
             launched machines {launched:?}, got {hosts:?}"
        );
        for host in &hosts {
            // "The capacity provider that's associated with the container instance" — the
            // provider whose group launched the machine, and none for a machine no group did.
            let belongs_to = host.get("capacityProviderName").and_then(Value::as_str);
            let expected = (row.launch != Launch::RunInstances).then_some(provider.as_str());
            assert_eq!(
                belongs_to, expected,
                "case {case:?}: expected the host {} to report {expected:?} as its capacity \
                 provider, got {host}",
                member(host, "ec2InstanceId", case)
            );
        }

        if !row.drives_the_flow {
            continue;
        }

        // The flow the rule exists for, from the capacity above: a service placed THROUGH the
        // provider reaches its desired count on that host, reports it there, scales back to
        // zero, is deleted, and the capacity is taken away again.
        let family = format!("{}app", row.slug);
        let service = format!("{}-service", row.slug);
        let definition = ecs(
            &router,
            case,
            "RegisterTaskDefinition",
            json!({
                "family": family,
                "networkMode": "bridge",
                "requiresCompatibilities": ["EC2"],
                "containerDefinitions": [{
                    "name": "app",
                    "image": "public.ecr.aws/docker/library/busybox:stable",
                    "cpu": 64,
                    "memory": 64,
                    "command": ["sh", "-c", "sleep 3600"],
                    "essential": true,
                }],
            }),
        )
        .await;
        let revision = member(&definition["taskDefinition"], "taskDefinitionArn", case);
        ecs(
            &router,
            case,
            "CreateService",
            json!({
                "cluster": cluster,
                "serviceName": service,
                "taskDefinition": revision,
                "desiredCount": 1,
                "capacityProviderStrategy": strategy,
            }),
        )
        .await;
        let deadline = Instant::now() + DEADLINE;
        loop {
            let running = running_count(&router, case, &cluster, &service).await;
            if running == 1 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {service} to reach runningCount 1 on the registered \
                 capacity, got {running}"
            );
            ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        }
        let hosted = described_capacity(&router, case, &cluster, &arns).await;
        let on_hosts: i64 = hosted
            .iter()
            .map(|host| host["runningTasksCount"].as_i64().unwrap_or_default())
            .sum();
        assert_eq!(
            on_hosts, 1,
            "case {case:?}: expected the cluster's hosts to carry the service's one running \
             task between them, got {hosted:?}"
        );

        ecs(
            &router,
            case,
            "UpdateService",
            json!({ "cluster": cluster, "service": service, "desiredCount": 0 }),
        )
        .await;
        let deadline = Instant::now() + DEADLINE;
        loop {
            let running = running_count(&router, case, &cluster, &service).await;
            if running == 0 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {service} to scale back to runningCount 0, got {running}"
            );
            ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        }
        ecs(
            &router,
            case,
            "DeleteService",
            json!({ "cluster": cluster, "service": service, "force": true }),
        )
        .await;

        // And the capacity is the owner's to take back: the group at zero leaves the cluster
        // reporting none.
        asg(
            &router,
            case,
            "SetDesiredCapacity",
            &[
                ("AutoScalingGroupName", group.as_str()),
                ("DesiredCapacity", "0"),
            ],
        )
        .await;
        let deadline = Instant::now() + DEADLINE;
        loop {
            let remaining = active_capacity(&router, case, &cluster).await;
            if remaining.is_empty() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the scale-in to leave {cluster} with no {ACTIVE} \
                 capacity, got {remaining:?}"
            );
            ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        }
        let described = ecs(
            &router,
            case,
            "DescribeClusters",
            json!({ "clusters": [cluster] }),
        )
        .await;
        let found = &described["clusters"][0];
        assert_eq!(
            (
                found["registeredContainerInstancesCount"].as_i64(),
                found["runningTasksCount"].as_i64(),
            ),
            (Some(0), Some(0)),
            "case {case:?}: expected {cluster} to report no registered capacity and no running \
             task once the group is empty, got {described}"
        );
        // The tasks that ran on that capacity are gone with it, and nothing was left RUNNING.
        let listed = ecs(
            &router,
            case,
            "ListTasks",
            json!({ "cluster": cluster, "desiredStatus": RUNNING }),
        )
        .await;
        assert_eq!(
            listed["taskArns"].as_array().map(Vec::len).unwrap_or(0),
            0,
            "case {case:?}: expected no task of {cluster} to want to run once its capacity is \
             gone, got {listed}"
        );
    }
}
