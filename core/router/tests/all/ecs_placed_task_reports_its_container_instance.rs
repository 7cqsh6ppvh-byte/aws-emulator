// SPDX-License-Identifier: CC0-1.0

//! The HOST an Amazon ECS task placed on a cluster's own registered capacity reports.
//!
//! RULE under test, from `Task$containerInstanceArn` ("The ARN of the container instances that
//! host the task") read together with `RunTask$launchType` ("The EC2 launch type runs your tasks
//! on Amazon EC2 instances registered to your cluster"):
//!
//! > **A task whose infrastructure is the cluster's own registered capacity carries, once it is
//! > placed, the ARN of the container instance hosting it — one of the ARNs
//! > `ListContainerInstances` reports for that cluster — however that placement came about (a
//! > launch type the request named, a capacity provider over an Auto Scaling group, capacity
//! > that was already registered, or capacity Amazon ECS acquired for a task it had parked),
//! > and a task placed on capacity AWS owns carries none.**
//!
//! Why the suite lives beside the router: the capacity is Amazon EC2's instances, launched into
//! an Amazon EC2 Auto Scaling group that Amazon ECS scales for a capacity provider, and the
//! binding is read back through Amazon ECS's own `DescribeTasks` and `ListContainerInstances` —
//! three crates over one engine.
//!
//! The rows differ along what the rule generalises over: whether the capacity was registered
//! BEFORE the run or acquired for a task that was parked waiting for it, whether the placement
//! names a launch type or a capacity provider strategy, and how many tasks one run places.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element readers this test crate keeps for awsQuery suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{element, form_encode};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The `X-Amz-Target` prefix Amazon ECS's model fixes (service shape
/// `AmazonEC2ContainerServiceV20141113`); it speaks awsJson1_1.
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";

/// The Amazon EC2 and Amazon EC2 Auto Scaling API versions a query body carries.
const EC2_API_VERSION: &str = "2016-11-15";
const ASG_API_VERSION: &str = "2011-01-01";

/// The AMI every launch boots and the instance type it is. Well-formed
/// (`ami-<17 hexadecimal digits>`), which is all a launch needs.
const IMAGE_ID: &str = "ami-0123456789abcdef0";
const INSTANCE_TYPE: &str = "t3.micro";

/// The lifecycle statuses this suite waits on, spelled out here rather than imported from the
/// implementation so a wrong constant there cannot make a row pass.
const TASK_RUNNING: &str = "RUNNING";
const INSTANCE_ACTIVE: &str = "ACTIVE";

/// The launch types the rows place with. `EC2` runs on the cluster's registered capacity;
/// `FARGATE` runs on capacity AWS owns.
const LAUNCH_TYPE_EC2: &str = "EC2";
const LAUNCH_TYPE_FARGATE: &str = "FARGATE";

/// How a read waits for the moves this scenario is made of — the scale-out Amazon ECS owes the
/// group, the agent registration the launched instances owe their cluster, and the placement
/// and start the tasks are then owed. Every wait ends on the CONDITION; the deadline is only
/// there so a move that never happens fails the row instead of hanging it.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);
const DEADLINE: Duration = Duration::from_secs(120);

/// Where a row's placement says its tasks run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
    /// `RunTask$capacityProviderStrategy` naming the provider over the group.
    ProviderStrategy,
    /// `RunTask$launchType` naming `EC2` directly.
    LaunchType,
}

/// One row: the names its own resources take (so no two rows collide), where its placement
/// comes from, whether the capacity is registered before the run, and how many tasks it runs.
struct Row {
    case: &'static str,
    cluster: &'static str,
    group: &'static str,
    template: &'static str,
    provider: &'static str,
    family: &'static str,
    placement: Placement,
    /// Whether the row waits for capacity to register BEFORE it runs the tasks. A row that
    /// does not leaves the group empty, so the tasks are parked and Amazon ECS has to acquire
    /// the capacity for them.
    capacity_first: bool,
    /// `RunTask$count`.
    count: u64,
}

const PARKED_ROWS: &[Row] = &[
    Row {
        case: "the recorded shape: one task parked on a managed-scaling provider until its \
               capacity registers",
        cluster: "bindparkedone",
        group: "bindparkedone-group",
        template: "bindparkedone-template",
        provider: "bindparkedone-provider",
        family: "bindparkedone-task",
        placement: Placement::ProviderStrategy,
        capacity_first: false,
        count: 1,
    },
    Row {
        case: "two tasks of one run parked on a managed-scaling provider",
        cluster: "bindparkedtwo",
        group: "bindparkedtwo-group",
        template: "bindparkedtwo-template",
        provider: "bindparkedtwo-provider",
        family: "bindparkedtwo-task",
        placement: Placement::ProviderStrategy,
        capacity_first: false,
        count: 2,
    },
];

const REGISTERED_ROWS: &[Row] = &[
    Row {
        case: "one task through a capacity provider whose group already holds the capacity",
        cluster: "bindreadyprovider",
        group: "bindreadyprovider-group",
        template: "bindreadyprovider-template",
        provider: "bindreadyprovider-provider",
        family: "bindreadyprovider-task",
        placement: Placement::ProviderStrategy,
        capacity_first: true,
        count: 1,
    },
    Row {
        case: "two tasks of one run on the EC2 launch type, over capacity already registered",
        cluster: "bindreadylaunch",
        group: "bindreadylaunch-group",
        template: "bindreadylaunch-template",
        provider: "bindreadylaunch-provider",
        family: "bindreadylaunch-task",
        placement: Placement::LaunchType,
        capacity_first: true,
        count: 2,
    },
];

/// One emulator carrying the services this suite exercises over ONE shared engine, as the
/// production router mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_autoscaling_autoscaling_2011_01_01::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    // The managed-scaling policy Amazon ECS mints for such a provider is driven by alarms of
    // CloudWatch's, so its owner is mounted too and the create path writes where it really
    // writes.
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            engine,
        ),
    );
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
        .header("x-amz-target", format!("{ECS_TARGET_PREFIX}.{operation}"))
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

/// One form-encoded (`ec2Query` / `awsQuery`) call that has to succeed, answered with its XML.
async fn form_call(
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
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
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
    form_call(router, case, "ec2", EC2_API_VERSION, action, params).await
}

/// One Amazon EC2 Auto Scaling call.
async fn asg(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    form_call(router, case, "autoscaling", ASG_API_VERSION, action, params).await
}

/// The default destination a route to the internet carries.
const INTERNET_DESTINATION: &str = "0.0.0.0/0";

/// The network one row's capacity sits in: a VPC, one subnet of it, and the default route to
/// an internet gateway that gives a task placed there a path to the registry its containers'
/// images come from. Answered as the subnet id the group launches into.
async fn network(router: &MultiServiceRouter, case: &str) -> String {
    let vpc_id = element(
        &ec2(router, case, "CreateVpc", &[("CidrBlock", "10.70.0.0/16")]).await,
        "vpcId",
    );
    let zone = format!("{REGION}a");
    let subnet = element(
        &ec2(
            router,
            case,
            "CreateSubnet",
            &[
                ("VpcId", &vpc_id),
                ("CidrBlock", "10.70.1.0/24"),
                ("AvailabilityZone", &zone),
            ],
        )
        .await,
        "subnetId",
    );
    let gateway = element(
        &ec2(router, case, "CreateInternetGateway", &[]).await,
        "internetGatewayId",
    );
    ec2(
        router,
        case,
        "AttachInternetGateway",
        &[("InternetGatewayId", &gateway), ("VpcId", &vpc_id)],
    )
    .await;
    let table = element(
        &ec2(
            router,
            case,
            "DescribeRouteTables",
            &[("Filter.1.Name", "vpc-id"), ("Filter.1.Value.1", &vpc_id)],
        )
        .await,
        "routeTableId",
    );
    ec2(
        router,
        case,
        "CreateRoute",
        &[
            ("RouteTableId", &table),
            ("DestinationCidrBlock", INTERNET_DESTINATION),
            ("GatewayId", &gateway),
        ],
    )
    .await;
    subnet
}

/// Stand up one row's cluster, the launch template whose user data configures the container
/// agent with that cluster, the Auto Scaling group over it holding NO capacity, and the
/// capacity provider whose managed scaling Amazon ECS runs — associated with the cluster.
///
/// Answered with the subnet the group launches into, which is also the subnet an `awsvpc`
/// placement of the same cluster names.
async fn capacity_wiring(router: &MultiServiceRouter, row: &Row) -> String {
    let case = row.case;
    ecs(
        router,
        case,
        "CreateCluster",
        json!({ "clusterName": row.cluster }),
    )
    .await;
    let subnet = network(router, case).await;

    // The documented way to launch an instance into a cluster: the agent's `ECS_CLUSTER`
    // variable, appended to its configuration file by the launch's user data, base64 as a
    // launch carries it ("user data must be base64-encoded").
    let user_data = ::aws_smithy_types::base64::encode(format!(
        "#!/bin/bash\necho ECS_CLUSTER={} >> /etc/ecs/ecs.config\n",
        row.cluster
    ));
    ec2(
        router,
        case,
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", row.template),
            ("LaunchTemplateData.ImageId", IMAGE_ID),
            ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
            ("LaunchTemplateData.UserData", &user_data),
        ],
    )
    .await;
    let max_size = (row.count + 1).to_string();
    asg(
        router,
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
            router,
            case,
            "DescribeAutoScalingGroups",
            &[("AutoScalingGroupNames.member.1", row.group)],
        )
        .await,
        "AutoScalingGroupARN",
    );
    ecs(
        router,
        case,
        "CreateCapacityProvider",
        json!({
            "name": row.provider,
            "autoScalingGroupProvider": {
                "autoScalingGroupArn": group_arn,
                "managedScaling": {
                    "status": "ENABLED",
                    "targetCapacity": 100,
                    "minimumScalingStepSize": 1,
                    "maximumScalingStepSize": 2,
                },
                "managedTerminationProtection": "DISABLED",
            },
        }),
    )
    .await;
    ecs(
        router,
        case,
        "PutClusterCapacityProviders",
        json!({
            "cluster": row.cluster,
            "capacityProviders": [row.provider],
            "defaultCapacityProviderStrategy": [
                { "capacityProvider": row.provider, "weight": 1, "base": 0 },
            ],
        }),
    )
    .await;
    subnet
}

/// Register one `bridge` revision reserving a task-level 256 CPU units and 256 MiB, and answer
/// its ARN. Its container runs a long-lived command, so the task it is placed as keeps running
/// rather than finishing the work it was placed for.
async fn placed_revision(router: &MultiServiceRouter, row: &Row) -> String {
    let registered = ecs(
        router,
        row.case,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "networkMode": "bridge",
            "requiresCompatibilities": [LAUNCH_TYPE_EC2],
            "cpu": "256",
            "memory": "256",
            "containerDefinitions": [{
                "name": "app",
                "image": "public.ecr.aws/docker/library/busybox:stable",
                "command": ["sh", "-c", "sleep 3600"],
                "essential": true,
            }],
        }),
    )
    .await;
    registered["taskDefinition"]["taskDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: no revision ARN in {registered}", row.case))
        .to_string()
}

/// The ARNs `ListContainerInstances(status=ACTIVE)` reports for `cluster` — the capacity a
/// client joins its tasks to hosts by.
async fn active_capacity(router: &MultiServiceRouter, case: &str, cluster: &str) -> Vec<String> {
    let listed = ecs(
        router,
        case,
        "ListContainerInstances",
        json!({ "cluster": cluster, "status": INSTANCE_ACTIVE }),
    )
    .await;
    listed["containerInstanceArns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// Read the listing until `cluster` reports at least `wanted` ACTIVE container instance(s).
async fn settled_capacity(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    wanted: usize,
) -> Vec<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = active_capacity(router, case, cluster).await;
        if reported.len() >= wanted || Instant::now() >= deadline {
            return reported;
        }
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// `DescribeTasks` over the task ARNs one run placed.
async fn described_tasks(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    arns: &[String],
) -> Vec<Value> {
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
}

/// Read `DescribeTasks` until every task of the run reports `RUNNING`, which is what a client
/// polling it does, and answer the last reading either way.
async fn running_tasks(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    arns: &[String],
) -> Vec<Value> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = described_tasks(router, case, cluster, arns).await;
        let running = described
            .iter()
            .filter(|task| task["lastStatus"].as_str() == Some(TASK_RUNNING))
            .count();
        if running == arns.len() || Instant::now() >= deadline {
            return described;
        }
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Run `row.count` tasks of `revision` the way the row's placement says, and answer the task
/// ARNs the run placed.
async fn run_tasks(router: &MultiServiceRouter, row: &Row, revision: &str) -> Vec<String> {
    let case = row.case;
    let mut request = json!({
        "cluster": row.cluster,
        "taskDefinition": revision,
        "count": row.count,
    });
    match row.placement {
        Placement::ProviderStrategy => {
            request["capacityProviderStrategy"] =
                json!([{ "capacityProvider": row.provider, "weight": 1, "base": 0 }]);
        }
        Placement::LaunchType => {
            request["launchType"] = json!(LAUNCH_TYPE_EC2);
        }
    }
    let run = ecs(router, case, "RunTask", request).await;
    let placed: Vec<String> = run["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|task| task["taskArn"].as_str())
        .map(str::to_string)
        .collect();
    assert_eq!(
        placed.len(),
        row.count as usize,
        "case {case:?}: expected RunTask to place {} task(s), got {run}",
        row.count
    );
    placed
}

/// What the rule asks of ONE row, asserted over the capacity the cluster reports and the tasks
/// the run placed.
async fn assert_bound_to_a_host(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let wanted = row.count as usize;
    capacity_wiring(router, row).await;
    let revision = placed_revision(router, row).await;

    // A row whose capacity comes FIRST asks the owner for it and waits; a row whose capacity
    // does not leaves the group empty, so the run is parked and Amazon ECS acquires it.
    if row.capacity_first {
        let desired = row.count.to_string();
        asg(
            router,
            case,
            "SetDesiredCapacity",
            &[
                ("AutoScalingGroupName", row.group),
                ("DesiredCapacity", &desired),
            ],
        )
        .await;
        let registered = settled_capacity(router, case, row.cluster, wanted).await;
        assert_eq!(
            registered.len(),
            wanted,
            "case {case:?}: expected {wanted} ACTIVE container instance(s) of {} before the run, \
             got {registered:?}",
            row.cluster
        );
    }

    let placed = run_tasks(router, row, &revision).await;

    // The capacity the cluster holds once the run has what it needs: the ARNs a client joining
    // tasks to hosts reads.
    let hosts: BTreeSet<String> = settled_capacity(router, case, row.cluster, wanted)
        .await
        .into_iter()
        .collect();
    assert!(
        hosts.len() >= wanted,
        "case {case:?}: expected at least {wanted} ACTIVE container instance(s) of {}, got \
         {hosts:?}",
        row.cluster
    );

    let described = running_tasks(router, case, row.cluster, &placed).await;
    assert_eq!(
        described.len(),
        wanted,
        "case {case:?}: expected DescribeTasks to report the {wanted} task(s) the run placed, \
         got {described:?}"
    );
    for task in &described {
        let arn = task["taskArn"].as_str().unwrap_or_default();
        assert_eq!(
            task["lastStatus"].as_str(),
            Some(TASK_RUNNING),
            "case {case:?}: expected {arn} to reach {TASK_RUNNING}, got {task}"
        );
        assert_eq!(
            task["launchType"].as_str(),
            Some(LAUNCH_TYPE_EC2),
            "case {case:?}: expected {arn} to run on the {LAUNCH_TYPE_EC2} launch type, got {task}"
        );
        let host = task["containerInstanceArn"].as_str();
        assert!(
            host.is_some_and(|host| hosts.contains(host)),
            "case {case:?}: expected {arn} to report one of the cluster's container instances \
             {hosts:?}, got {host:?} in {task}"
        );
    }

    // And the binding is one record, not two readings: each host counts the tasks placed on it,
    // so the per-instance tally a client sizes a cluster by adds up to the run.
    let described_hosts = ecs(
        router,
        case,
        "DescribeContainerInstances",
        json!({
            "cluster": row.cluster,
            "containerInstances": hosts.iter().cloned().collect::<Vec<String>>(),
        }),
    )
    .await;
    let counted: i64 = described_hosts["containerInstances"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|instance| instance["runningTasksCount"].as_i64().unwrap_or_default())
        .sum();
    assert_eq!(
        counted,
        wanted as i64,
        "case {case:?}: expected the cluster's hosts to carry the run's {wanted} running \
         task(s) between them, got {described_hosts}"
    );
}

/// A task Amazon ECS PARKED until its capacity provider acquired capacity is bound to the
/// instance that capacity registered as.
#[tokio::test]
async fn a_task_placed_on_acquired_capacity_reports_the_instance_hosting_it() {
    for row in PARKED_ROWS {
        // A router of its own per row, so what a row reads is its own cluster's capacity.
        let router = emulator();
        assert_bound_to_a_host(&router, row).await;
    }
}

/// A task placed on capacity that was ALREADY registered is bound to it the same way, whether
/// the request named a launch type or a capacity provider strategy.
#[tokio::test]
async fn a_task_placed_on_registered_capacity_reports_the_instance_hosting_it() {
    for row in REGISTERED_ROWS {
        let router = emulator();
        assert_bound_to_a_host(&router, row).await;
    }
}

/// The other side of the rule: a task placed on capacity AWS owns has no container instance at
/// all, so the member is absent rather than filled with a host of the cluster.
#[tokio::test]
async fn a_task_placed_on_capacity_aws_owns_reports_no_container_instance() {
    let case = "a FARGATE task of a cluster that also holds registered capacity";
    let row = &Row {
        case,
        cluster: "bindfargate",
        group: "bindfargate-group",
        template: "bindfargate-template",
        provider: "bindfargate-provider",
        family: "bindfargate-task",
        placement: Placement::LaunchType,
        capacity_first: true,
        count: 1,
    };
    let router = emulator();
    let subnet = capacity_wiring(&router, row).await;
    asg(
        &router,
        case,
        "SetDesiredCapacity",
        &[
            ("AutoScalingGroupName", row.group),
            ("DesiredCapacity", "1"),
        ],
    )
    .await;
    let hosts = settled_capacity(&router, case, row.cluster, 1).await;
    assert_eq!(
        hosts.len(),
        1,
        "case {case:?}: expected one ACTIVE container instance of {}, got {hosts:?}",
        row.cluster
    );

    // A Fargate revision of the same shape, placed on Fargate.
    let registered = ecs(
        &router,
        case,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": [LAUNCH_TYPE_FARGATE],
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": "app",
                "image": "public.ecr.aws/docker/library/busybox:stable",
                "command": ["sh", "-c", "sleep 3600"],
                "essential": true,
            }],
        }),
    )
    .await;
    let revision = registered["taskDefinition"]["taskDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no revision ARN in {registered}"))
        .to_string();
    let run = ecs(
        &router,
        case,
        "RunTask",
        json!({
            "cluster": row.cluster,
            "taskDefinition": revision,
            "count": 1,
            "launchType": LAUNCH_TYPE_FARGATE,
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": [subnet],
                    // The address `assignPublicIp` asks for is what gives a task in a public
                    // subnet its path out ("If you don't specify an IP address ... the task
                    // won't have access to the internet"), which is how its image is fetched.
                    "assignPublicIp": "ENABLED",
                },
            },
        }),
    )
    .await;
    let placed: Vec<String> = run["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|task| task["taskArn"].as_str())
        .map(str::to_string)
        .collect();
    assert_eq!(
        placed.len(),
        1,
        "case {case:?}: expected RunTask to place one task, got {run}"
    );

    // The answer the run itself gave, and then the record `DescribeTasks` serializes once the
    // task is RUNNING: a task on capacity AWS owns carries no container instance at either
    // point, even though the cluster holds one a host-bound placement would have been given.
    assert_eq!(
        run["tasks"][0]["containerInstanceArn"].as_str(),
        None,
        "case {case:?}: expected the run of a task on capacity AWS owns to report no container \
         instance, got {run}"
    );
    let described = running_tasks(&router, case, row.cluster, &placed).await;
    let task = described
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: no task reported for {placed:?}"));
    assert_eq!(
        task["lastStatus"].as_str(),
        Some(TASK_RUNNING),
        "case {case:?}: expected the Fargate task to reach {TASK_RUNNING}, got {task}"
    );
    assert_eq!(
        task["launchType"].as_str(),
        Some(LAUNCH_TYPE_FARGATE),
        "case {case:?}: expected the task to run on {LAUNCH_TYPE_FARGATE}, got {task}"
    );
    assert_eq!(
        task["containerInstanceArn"].as_str(),
        None,
        "case {case:?}: expected a task on capacity AWS owns to report no container instance, \
         got {task}"
    );
}
