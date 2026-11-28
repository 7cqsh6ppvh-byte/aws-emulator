// SPDX-License-Identifier: CC0-1.0

//! An Amazon ECS service's running task is registered as an Elastic Load Balancing v2 `ip`
//! target of the group its own `loadBalancers` names BY THE SCHEDULER — so a client that only
//! ever asks Elastic Load Balancing v2 sees it appear — whatever ROUTE TABLE carries the
//! placement's path to the image registry and whichever SECURITY GROUP governs the address the
//! load balancer reaches it at.
//!
//! RULE: **a Fargate `awsvpc` service whose placement has a path off its VPC to the registry its
//! containers' images are held in runs the tasks it wants and registers each RUNNING task into
//! exactly the target groups its own `loadBalancers` bindings name — at the private IPv4 address
//! of that task's interface, on the bound `containerPort` — without any further call to Amazon
//! ECS after the service was created; and that path is the default route of the route table that
//! APPLIES to the placement's subnet, which is the one a caller associated with it and otherwise
//! the VPC's own main table, so a group no service binds stays empty while those tasks come up
//! and after they are registered.**
//!
//! The grounds. "Each subnet in your VPC must be associated with a route table ... A subnet can
//! be explicitly associated with a route table, or implicitly or explicitly associated with the
//! main route table" (Amazon VPC User Guide, "Route tables"), so the table that decides where a
//! placement's traffic goes is the explicit one when there is one and the VPC's main table when
//! there is not — "your VPC automatically comes with a main route table". A task that cannot
//! fetch its image never runs, so no path means no target at all.
//! `LoadBalancer$targetGroupArn` is "the full Amazon Resource Name (ARN) of the Elastic Load
//! Balancing target group ... associated with a service", and its own note says what such a task
//! is registered AS: "tasks that use the `awsvpc` network mode are associated with an elastic
//! network interface, not an Amazon EC2 instance", so the target is that interface's address and
//! `TargetDescription$Port` is "the port on which the target is listening".
//!
//! The rows differ along what the rule generalises over: WHERE the default route to the internet
//! gateway lives — the VPC's own main route table, which every subnet is implicitly associated
//! with, or a table the row associates with each subnet explicitly — and whether the load
//! balancer and the tasks are governed by ONE self-referencing security group or by two, the
//! tasks' group admitting the load balancer's. Neither is something the registration may turn on,
//! and each row carries the same differential: a service that declares the binding and an
//! otherwise identical service that declares none.
//!
//! Three crates have to agree for that to hold, which is why this suite lives here: Amazon EC2
//! owns the VPC, the route tables and the groups, Amazon ECS places the tasks and registers
//! their addresses, and Elastic Load Balancing v2 holds the registrations and reports them.
//! Everything is driven through the real operations over ONE shared engine.
//!
//! Every clock-owed move — the task's start, the registration it owes — is POLLED for until it
//! holds, never slept for, and the deadline is generous: a row asserts that the move HAPPENS,
//! not how fast this host runs.
//!
//! The sibling suites `ecs_targets_follow_the_services_own_bindings.rs` and
//! `ecs_ecr_image_backed_service_targets.rs` pin the same rule over the bindings a service
//! declares and over the registry its image comes from, each reading Amazon ECS on every pass of
//! its own wait and each on a network written one way. This one pins the two halves neither of
//! them can: that the registration is the SCHEDULER's — every row waits for it through
//! `DescribeTargetHealth` alone, making no Amazon ECS call between `CreateService` and the target
//! appearing, so a registration that only materialised because somebody read the service would
//! fail the row — and that it does not turn on how the placement's own network was written: the
//! table its path off the VPC lives in, the subnet attribute it carries, or whether the load
//! balancer and the tasks share one self-referencing group, which is the shape a client that
//! wires a public subnet with one group deploys.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The fixtures of the topology this rule is measured on belong to the suite that OWNS them,
// whose own header invites a suite standing it up for another rule to call these.
use crate::ecs_alb_serves_its_awsvpc_tasks_container::{ecs_ok, elbv2, emulator};
// The ONE percent-encoder and element readers this test crate keeps for awsQuery suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{element, elements, form_encode, items_of, members_of};

/// The region every request below is signed for, and the version an ec2Query request carries.
const REGION: &str = "us-east-1";
const EC2_API_VERSION: &str = "2016-11-15";

/// The status a control-plane call that must succeed answers with.
const OK: u16 = 200;

/// The network every row stands up, in its own emulator.
const VPC_CIDR: &str = "10.97.0.0/16";
const SUBNET_CIDRS: [(&str, &str); 2] = [
    ("10.97.1.0/24", "us-east-1a"),
    ("10.97.2.0/24", "us-east-1b"),
];

/// The cluster, the task-definition family and the container every row runs.
const CLUSTER: &str = "registered";
const FAMILY: &str = "registeredfamily";
const CONTAINER: &str = "app";

/// The port the container declares a `portMappings` entry for, which every binding names and
/// every target group is created on.
const CONTAINER_PORT: i64 = 80;

/// The two services every row creates: the one that declares the binding, and the otherwise
/// identical one that declares no `loadBalancers` block at all.
const WIRED_SERVICE: &str = "wiredsvc";
const UNWIRED_SERVICE: &str = "unwiredsvc";

/// The group the wired service binds and the group no service references.
const WIRED_GROUP: &str = "registered-wired";
const UNWIRED_GROUP: &str = "registered-unwired";

/// How long a clock-owed move is waited for before a row gives up, how often it is looked at,
/// and how many further looks the group nothing references is held empty over once the wired
/// one holds its target — the sustained half of the differential.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(100);
const SUSTAINED_LOOKS: usize = 10;

/// Where the default route that carries the placement's traffic off the VPC lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathTable {
    /// The VPC's OWN main route table, which every subnet is implicitly associated with.
    Main,
    /// A table of the row's own, explicitly associated with each subnet of the placement.
    Associated,
}

/// One row: where the placement's path off the VPC is written, and how the load balancer's and
/// the tasks' addresses are governed.
struct Row {
    case: &'static str,
    table: PathTable,
    /// Whether ONE self-referencing group governs both the load balancer and the tasks, rather
    /// than two with the tasks' group admitting the load balancer's.
    shared_group: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the default route in the VPC's own main route table, one self-referencing group",
        table: PathTable::Main,
        shared_group: true,
    },
    Row {
        case: "the default route in a table associated with each subnet, two groups",
        table: PathTable::Associated,
        shared_group: false,
    },
    Row {
        case: "the default route in the VPC's own main route table, two groups",
        table: PathTable::Main,
        shared_group: false,
    },
    Row {
        case: "the default route in a table associated with each subnet, one shared group",
        table: PathTable::Associated,
        shared_group: true,
    },
];

/// The network one row runs in: the VPC, the subnets the placement names, and the groups the
/// load balancer and the tasks are in.
struct Network {
    vpc: String,
    subnets: Vec<String>,
    load_balancer_group: String,
    task_group: String,
}

/// One form body: the action, the version and the parameters.
fn form(action: &str, version: &str, params: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    body
}

/// Drive one ec2Query action that must succeed, and answer its body.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://ec2.{REGION}.amazonaws.com/"))
        .header("host", format!("ec2.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(form(action, EC2_API_VERSION, params)))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, OK,
        "setup: EC2 {action} must succeed, got {status} with body {body}"
    );
    body
}

/// Create one row's network through Amazon EC2 itself, so every id below is one EC2 minted and
/// every route the image fetch is decided over is one its own records hold.
async fn seed_network(router: &MultiServiceRouter, row: &Row) -> Network {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", VPC_CIDR)]).await,
        "vpcId",
    );
    let gateway = element(
        &ec2(router, "CreateInternetGateway", &[]).await,
        "internetGatewayId",
    );
    ec2(
        router,
        "AttachInternetGateway",
        &[
            ("InternetGatewayId", gateway.as_str()),
            ("VpcId", vpc.as_str()),
        ],
    )
    .await;
    let mut subnets = Vec::new();
    for (cidr, zone) in SUBNET_CIDRS {
        let subnet = element(
            &ec2(
                router,
                "CreateSubnet",
                &[
                    ("VpcId", vpc.as_str()),
                    ("CidrBlock", cidr),
                    ("AvailabilityZone", zone),
                ],
            )
            .await,
            "subnetId",
        );
        // The subnet attribute a public subnet carries, which is what the placements below sit
        // in: "Specify true to indicate that network interfaces created in the specified subnet
        // should be assigned a public IPv4 address" (`ModifySubnetAttribute`).
        ec2(
            router,
            "ModifySubnetAttribute",
            &[
                ("SubnetId", subnet.as_str()),
                ("MapPublicIpOnLaunch.Value", "true"),
            ],
        )
        .await;
        subnets.push(subnet);
    }
    write_path_off_the_vpc(router, row, &vpc, &subnets, &gateway).await;
    let group = |name: &'static str, description: &'static str| {
        let vpc = vpc.clone();
        async move {
            element(
                &ec2(
                    router,
                    "CreateSecurityGroup",
                    &[
                        ("GroupName", name),
                        ("GroupDescription", description),
                        ("VpcId", vpc.as_str()),
                    ],
                )
                .await,
                "groupId",
            )
        }
    };
    let task_group = group("registered-tasks", "the group the tasks are placed in").await;
    let load_balancer_group = if row.shared_group {
        task_group.clone()
    } else {
        group("registered-alb", "the load balancers own group").await
    };
    // The ONE rule each row authorizes: the group the tasks are in takes the load balancer's
    // group as a source on the port the container listens on — which for a shared group is that
    // group itself, the intra-group rule a single-group topology is wired with.
    ec2(
        router,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", task_group.as_str()),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", &CONTAINER_PORT.to_string()),
            ("IpPermissions.1.ToPort", &CONTAINER_PORT.to_string()),
            (
                "IpPermissions.1.Groups.1.GroupId",
                load_balancer_group.as_str(),
            ),
        ],
    )
    .await;
    Network {
        vpc,
        subnets,
        load_balancer_group,
        task_group,
    }
}

/// Write the default route that carries the placement's traffic to `gateway`, where this row
/// puts it: into the VPC's own main route table, or into a table of the row's own that each
/// subnet is explicitly associated with.
async fn write_path_off_the_vpc(
    router: &MultiServiceRouter,
    row: &Row,
    vpc: &str,
    subnets: &[String],
    gateway: &str,
) {
    let table = match row.table {
        // "Your VPC automatically comes with a main route table": the one table a fresh VPC
        // holds, read back out of Amazon EC2 rather than minted here.
        PathTable::Main => main_route_table(router, row, vpc).await,
        PathTable::Associated => {
            let table = element(
                &ec2(router, "CreateRouteTable", &[("VpcId", vpc)]).await,
                "routeTableId",
            );
            for subnet in subnets {
                ec2(
                    router,
                    "AssociateRouteTable",
                    &[("RouteTableId", table.as_str()), ("SubnetId", subnet)],
                )
                .await;
            }
            table
        }
    };
    ec2(
        router,
        "CreateRoute",
        &[
            ("RouteTableId", table.as_str()),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", gateway),
        ],
    )
    .await;
}

/// The id of the MAIN route table of `vpc`: the table Amazon EC2 reports with an association
/// that is the main one ("Indicates whether this is the main route table",
/// `RouteTableAssociation$Main`).
async fn main_route_table(router: &MultiServiceRouter, row: &Row, vpc: &str) -> String {
    let described = ec2(
        router,
        "DescribeRouteTables",
        &[("Filter.1.Name", "vpc-id"), ("Filter.1.Value.1", vpc)],
    )
    .await;
    let main = items_of(&described)
        .into_iter()
        .find(|item| elements(item, "main").iter().any(|value| value == "true"))
        .map(|item| element(item, "routeTableId"));
    main.unwrap_or_else(|| {
        panic!(
            "case {:?}: a fresh VPC comes with a main route table, got {described}",
            row.case
        )
    })
}

/// Register the awsvpc, Fargate-compatible revision both services of every row run, and the
/// cluster they run in.
async fn seed_ecs(router: &MultiServiceRouter) {
    ecs_ok(router, "CreateCluster", json!({ "clusterName": CLUSTER })).await;
    ecs_ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": "public.ecr.aws/docker/library/busybox:latest",
                "portMappings": [{ "containerPort": CONTAINER_PORT, "protocol": "tcp" }],
            }],
        }),
    )
    .await;
}

/// Create one `ip` target group of `name` in the row's VPC, with the health check the recorded
/// topology configures, and answer its ARN.
async fn target_group(router: &MultiServiceRouter, network: &Network, name: &str) -> String {
    element(
        &elbv2(
            router,
            "CreateTargetGroup",
            &[
                ("Name", name),
                ("Protocol", "HTTP"),
                ("Port", &CONTAINER_PORT.to_string()),
                ("TargetType", "ip"),
                ("VpcId", network.vpc.as_str()),
                ("HealthCheckProtocol", "HTTP"),
                ("HealthCheckPath", "/"),
                ("HealthCheckIntervalSeconds", "10"),
                ("HealthyThresholdCount", "2"),
                ("Matcher.HttpCode", "200"),
            ],
        )
        .await,
        "TargetGroupArn",
    )
}

/// Create one service of the row's revision, bound to `group` when it names one.
async fn create_service(
    router: &MultiServiceRouter,
    network: &Network,
    service_name: &str,
    group: Option<&str>,
) {
    let mut request = json!({
        "cluster": CLUSTER,
        "serviceName": service_name,
        "taskDefinition": FAMILY,
        "desiredCount": 1,
        "launchType": "FARGATE",
        "networkConfiguration": {
            "awsvpcConfiguration": {
                "subnets": network.subnets,
                "securityGroups": [network.task_group],
                // The task's own public address, which is what makes the internet gateway the
                // placement's subnet routes through a path to the image's registry.
                "assignPublicIp": "ENABLED",
            }
        },
    });
    if let Some(group) = group {
        request["loadBalancers"] = json!([{
            "targetGroupArn": group,
            "containerName": CONTAINER,
            "containerPort": CONTAINER_PORT,
        }]);
        request["healthCheckGracePeriodSeconds"] = json!(120);
    }
    ecs_ok(router, "CreateService", request).await;
}

/// Every `(address, port)` the group `arn` reports a target at.
async fn registered(router: &MultiServiceRouter, arn: &str) -> BTreeSet<(String, String)> {
    let body = elbv2(router, "DescribeTargetHealth", &[("TargetGroupArn", arn)]).await;
    members_of(&body)
        .into_iter()
        .filter_map(|description| {
            let text = |tag: &str| {
                elements(description, tag)
                    .into_iter()
                    .next()
                    .unwrap_or_default()
            };
            let id = text("Id");
            (!id.is_empty()).then(|| (id, text("Port")))
        })
        .collect()
}

/// What `DescribeServices` reports for one service: how many tasks it runs, how many are still
/// coming up, and the `loadBalancers` it carries.
async fn reported_service(router: &MultiServiceRouter, service_name: &str) -> (i64, i64, Value) {
    let described = ecs_ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [service_name] }),
    )
    .await;
    let service = &described["services"][0];
    (
        service["runningCount"].as_i64().unwrap_or(-1),
        service["pendingCount"].as_i64().unwrap_or(-1),
        service["loadBalancers"].clone(),
    )
}

/// The private IPv4 addresses of the RUNNING tasks of `service_name`, read out of Amazon ECS.
async fn task_addresses(router: &MultiServiceRouter, service_name: &str) -> BTreeSet<String> {
    let listed = ecs_ok(
        router,
        "ListTasks",
        json!({
            "cluster": CLUSTER,
            "serviceName": service_name,
            "desiredStatus": "RUNNING",
        }),
    )
    .await;
    let arns: Vec<String> = listed["taskArns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|arn| arn.as_str().map(str::to_string))
        .collect();
    if arns.is_empty() {
        return BTreeSet::new();
    }
    let described = ecs_ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": arns }),
    )
    .await;
    described["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|task| task["lastStatus"].as_str() == Some("RUNNING"))
        .filter_map(|task| {
            task["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|attachment| attachment["details"].as_array())
                .flatten()
                .find(|detail| detail["name"].as_str() == Some("privateIPv4Address"))
                .and_then(|detail| detail["value"].as_str())
                .map(str::to_string)
        })
        .collect()
}

/// RULE: a service's running task is registered into exactly the group its own `loadBalancers`
/// names, at that task's own interface address on the bound port, over EITHER route table that
/// can carry the placement's path off the VPC and under either security-group form — while the
/// group no service references stays empty, both while the tasks come up and afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_ecs_services_task_is_registered_over_every_path_to_its_registry() {
    for row in ROWS {
        // One emulator per row, so every row decides the rule on a network of its own.
        let router = emulator();
        let network = seed_network(&router, row).await;
        seed_ecs(&router).await;

        // The group NOTHING references, created first, forwarded to by no listener and bound by
        // no service — and the group the wired service binds, behind a listener of an
        // internet-facing load balancer, exactly as the topology wires one.
        let unwired = target_group(&router, &network, UNWIRED_GROUP).await;
        let wired = target_group(&router, &network, WIRED_GROUP).await;
        let load_balancer = element(
            &elbv2(
                &router,
                "CreateLoadBalancer",
                &[
                    ("Name", "registered-alb"),
                    ("Type", "application"),
                    ("Scheme", "internet-facing"),
                    ("Subnets.member.1", network.subnets[0].as_str()),
                    ("Subnets.member.2", network.subnets[1].as_str()),
                    (
                        "SecurityGroups.member.1",
                        network.load_balancer_group.as_str(),
                    ),
                ],
            )
            .await,
            "LoadBalancerArn",
        );
        elbv2(
            &router,
            "CreateListener",
            &[
                ("LoadBalancerArn", load_balancer.as_str()),
                ("Protocol", "HTTP"),
                ("Port", "80"),
                ("DefaultActions.member.1.Type", "forward"),
                ("DefaultActions.member.1.TargetGroupArn", wired.as_str()),
            ],
        )
        .await;

        create_service(&router, &network, UNWIRED_SERVICE, None).await;
        create_service(&router, &network, WIRED_SERVICE, Some(&wired)).await;

        // Wait for the registration through Elastic Load Balancing v2 ALONE: from here until it
        // holds, no Amazon ECS call is made at all, so the target the binding owes is one the
        // scheduler put there rather than one a read of the service produced. The group nothing
        // references is read on every pass, so its emptiness holds throughout the window the
        // tasks are coming up in rather than once at the end.
        let deadline = Instant::now() + DEADLINE;
        let mut looks = 0usize;
        let reported = loop {
            let leaked = registered(&router, &unwired).await;
            assert!(
                leaked.is_empty(),
                "case {:?}: a target group no service's loadBalancers names holds no \
                 registration, got {leaked:?}",
                row.case
            );
            let reported = registered(&router, &wired).await;
            if !reported.is_empty() {
                break reported;
            }
            looks += 1;
            // The reading in the failure message is taken only when the assertion FAILS — the
            // macro formats its arguments nowhere else — so the wait itself still makes no
            // Amazon ECS call, which is the property this loop is here to decide.
            assert!(
                Instant::now() < deadline,
                "case {:?}: the group the service binds must come to hold its running task's \
                 target without any further Amazon ECS call; it reported none over {looks} \
                 look(s), while Amazon ECS reports {:?} for the wired service",
                row.case,
                reported_service(&router, WIRED_SERVICE).await
            );
            ::tokio::time::sleep(POLL).await;
        };

        // What Amazon ECS holds for the two services, read only NOW: each runs the one task it
        // wants, and the address the wired group reports is exactly that task's own interface
        // address on the port the binding named.
        for service in [WIRED_SERVICE, UNWIRED_SERVICE] {
            let mut counts = reported_service(&router, service).await;
            while (counts.0, counts.1) != (1, 0) && Instant::now() < deadline {
                ::tokio::time::sleep(POLL).await;
                counts = reported_service(&router, service).await;
            }
            assert_eq!(
                (counts.0, counts.1),
                (1, 0),
                "case {:?}: {service} must run the one task it wants with none still coming up, \
                 got runningCount {} and pendingCount {}",
                row.case,
                counts.0,
                counts.1
            );
        }
        let addresses = task_addresses(&router, WIRED_SERVICE).await;
        assert_eq!(
            addresses.len(),
            1,
            "case {:?}: expected the wired service's one running task to carry one interface \
             address, got {addresses:?}",
            row.case
        );
        let expected: BTreeSet<(String, String)> = addresses
            .iter()
            .map(|address| (address.clone(), CONTAINER_PORT.to_string()))
            .collect();
        assert_eq!(
            reported, expected,
            "case {:?}: the bound group must hold exactly the running task's own address on the \
             bound port, got {reported:?}",
            row.case
        );

        // The group nothing references is still empty, and stays empty over a series of further
        // looks: the negative half of the differential, which is only meaningful beside the
        // registration above.
        for look in 0..SUSTAINED_LOOKS {
            let leaked = registered(&router, &unwired).await;
            assert!(
                leaked.is_empty(),
                "case {:?}: look {look}: the group no service binds stays empty while the wired \
                 group holds {reported:?}, got {leaked:?}",
                row.case
            );
            ::tokio::time::sleep(POLL).await;
        }

        // And the two services report their own bindings: the one that declared none carries an
        // empty list, which is what makes the contrast above readable from Amazon ECS itself.
        let (_, _, wired_bindings) = reported_service(&router, WIRED_SERVICE).await;
        assert_eq!(
            wired_bindings,
            json!([{
                "targetGroupArn": wired,
                "containerName": CONTAINER,
                "containerPort": CONTAINER_PORT,
            }]),
            "case {:?}: the wired service reports the binding it was created with, got \
             {wired_bindings}",
            row.case
        );
        let (_, _, unwired_bindings) = reported_service(&router, UNWIRED_SERVICE).await;
        assert_eq!(
            unwired_bindings,
            json!([]),
            "case {:?}: a service created with no loadBalancers block reports an empty list, got \
             {unwired_bindings}",
            row.case
        );
    }
}
