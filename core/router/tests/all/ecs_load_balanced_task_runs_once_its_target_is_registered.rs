// SPDX-License-Identifier: CC0-1.0

//! When a load-balanced Amazon ECS task reaches `RUNNING`, and so when its service reports it in
//! `Service$runningCount`.
//!
//! RULE: **a task of a service whose `loadBalancers` bind a target group reaches `RUNNING` — and
//! is counted by `Service$runningCount` — once Amazon ECS has finished the task-level work of
//! REGISTERING it as a target of each bound group, at the address of the elastic network interface
//! it holds on the port the binding names; the health VERDICT the load balancer's own checks later
//! reach about that registration decides only the `TargetHealth$State` the group reports, never
//! whether the task is running — whatever cadence those checks run at and whether anything answers
//! them. A target group no service's `loadBalancers` name holds nothing throughout.**
//!
//! The grounds. `Task$lastStatus` follows the ECS task lifecycle, whose `ACTIVATING` stage is the
//! task-level work performed around the start — of which attaching the task to its load balancer
//! target group is one — so what that stage waits for is the registration being MADE.
//! `CreateService$healthCheckGracePeriodSeconds`
//! (`smithy_query(query="doc",shape="CreateServiceRequest",member="healthCheckGracePeriodSeconds")`)
//! settles that the verdict comes later: it is "the period of time, in seconds, that the Amazon ECS
//! service scheduler ignores unhealthy Elastic Load Balancing, VPC Lattice, and container health
//! checks after a task has first started", and adds that "if your service has more running tasks
//! than desired, unhealthy tasks in the grace period might be stopped" — a task that has STARTED
//! and is RUNNING while the load balancer reports it anything but healthy. `LoadBalancer$targetGroupArn`
//! is "the full Amazon Resource Name (ARN) of the Elastic Load Balancing target group … associated
//! with a service", and "tasks that use the `awsvpc` network mode are associated with an elastic
//! network interface, not an Amazon EC2 instance", so the target is that interface's private
//! address and `TargetDescription$Port` is "the port on which the target is listening".
//!
//! The rows differ along what the rule generalises over: the health-check CADENCE of the bound
//! group — and so how long a verdict about its registration takes — plus whether anything answers
//! those checks at all. The discriminating row is the one nothing answers at the longest interval
//! the member admits (`CreateTargetGroup$HealthCheckIntervalSeconds`, "the range is 5-300") under
//! the highest failure threshold: a check that is never answered reaches a verdict only after that
//! many consecutive failures one interval apart, so no verdict about that registration can exist
//! for the better part of an hour, and the task must be RUNNING long before that — which is
//! asserted by reading the state that registration is reported in at the instant the service
//! reports the task running.
//!
//! Three crates have to agree for the rule to hold, which is why this suite lives here: Amazon EC2
//! owns the network the task is placed in, Amazon ECS owns the task, its interface's address and
//! the binding that decides where it is registered, and Elastic Load Balancing v2 holds the
//! registration and reports it. Everything is driven through the real operations over ONE shared
//! engine, through the fixtures the suite that OWNS this topology keeps
//! ([`crate::ecs_alb_serves_its_awsvpc_tasks_container`]), so this suite holds no second copy of the
//! network or the revision.
//!
//! Every clock-owed move — the tasks' starts and the registrations their bindings owe — is POLLED
//! for until it holds, never slept for, and the deadline is generous: the suite asserts that the
//! move HAPPENS, not how fast this host runs.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The suite that OWNS this topology's fixtures invites a suite standing it up for another rule to
// call these rather than keeping a second copy of them.
use crate::ecs_alb_serves_its_awsvpc_tasks_container::{
    ecs_ok, elbv2, emulator, register_revision, reported_health, seed_network, serving_command,
    Network, ReportedHealth, CLUSTER, CONTAINER,
};
// The ONE reading of "the interface addresses the tasks of one service hold", kept by the sibling
// suite that measures the negative control of a binding.
use crate::elbv2_unbound_group_stays_empty_beside_its_registered_ecs_task::task_addresses;
// The ONE reader this test crate keeps for awsQuery answers (`all/query_wire.rs`).
use crate::query_wire::{element, opt_element};

/// The revision every service below runs.
const FAMILY: &str = "runsonregistration";

/// The `containerPort` the revision declares and every binding names, which is the port each
/// registration receives traffic on.
const CONTAINER_PORT: i64 = 80;

/// What `desiredCount` each service asks for, and so how many registrations each bound group holds.
const DESIRED_COUNT: usize = 1;

/// The load balancer whose listeners make every bound group one it forwards to, and the group no
/// service's `loadBalancers` name.
const LOAD_BALANCER: &str = "runsonreg-lb";
const UNUSED_GROUP: &str = "runsonreg-unused";

/// The marker the container's program writes into the document its server serves.
const MARKER: &str = "RUNS-ON-REGISTRATION";

/// `TargetHealth$State` for a registration the load balancer has reached no verdict about: the
/// state the model words as it "still sending the target the minimum number of health checks
/// required to determine its health status".
const INITIAL: &str = "initial";

/// How long the convergence below is waited for, and how often it is looked at. Generous on
/// purpose: the deadline is only here so a failure is a failure rather than a hang.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(100);

/// One row: the bound target group's health-check configuration, and the service that binds it.
struct Row {
    case: &'static str,
    /// The group's name, which is what its ARN is minted from, and the listener port that makes it
    /// one the load balancer forwards to.
    group_name: &'static str,
    listener_port: &'static str,
    service_name: &'static str,
    /// The health-check parameters the group is created with — empty for a row that takes the
    /// group's own defaults.
    health_check: &'static [(&'static str, &'static str)],
    /// Whether this row's cadence makes a VERDICT about its registration impossible for minutes,
    /// so the state that registration is reported in at the instant the task runs pins that the
    /// task did not wait for one.
    verdict_impossible: bool,
}

/// The rows, differing along the cadence of the bound group's health check and whether anything
/// answers it.
const ROWS: &[Row] = &[
    Row {
        case: "a group carrying the health check a client deploying behind an ALB asks for, at the \
               group's own default cadence, answered by the container's own server",
        group_name: "runsonreg-default",
        listener_port: "80",
        service_name: "runsonregdefault",
        health_check: &[("HealthCheckProtocol", "HTTP"), ("HealthCheckPath", "/")],
        verdict_impossible: false,
    },
    Row {
        case: "the same default cadence, with the check naming a port nothing in the task listens \
               on, so nothing answers it",
        group_name: "runsonreg-unanswered",
        listener_port: "8080",
        service_name: "runsonregunanswered",
        health_check: &[
            ("HealthCheckProtocol", "HTTP"),
            ("HealthCheckPath", "/"),
            ("HealthCheckPort", "9099"),
        ],
        verdict_impossible: false,
    },
    Row {
        case: "nothing answering the check at the longest interval the member admits, under the \
               highest failure threshold, so no verdict about the registration can be reached",
        group_name: "runsonreg-slowest",
        listener_port: "8081",
        service_name: "runsonregslowest",
        health_check: &[
            ("HealthCheckProtocol", "HTTP"),
            ("HealthCheckPath", "/unserved"),
            ("HealthCheckPort", "9099"),
            ("HealthCheckIntervalSeconds", "300"),
            ("HealthyThresholdCount", "10"),
            ("UnhealthyThresholdCount", "10"),
        ],
        verdict_impossible: true,
    },
    Row {
        case: "a group checking at the shortest interval the member admits, answered by the \
               container's own server",
        group_name: "runsonreg-quickest",
        listener_port: "8082",
        service_name: "runsonregquickest",
        health_check: &[
            ("HealthCheckProtocol", "HTTP"),
            ("HealthCheckPath", "/"),
            ("HealthCheckIntervalSeconds", "5"),
            ("HealthyThresholdCount", "2"),
        ],
        verdict_impossible: false,
    },
];

/// Create the internet-facing load balancer every row's listener is created on, and answer its ARN.
async fn create_load_balancer(router: &MultiServiceRouter, network: &Network) -> String {
    let created = elbv2(
        router,
        "CreateLoadBalancer",
        &[
            ("Name", LOAD_BALANCER),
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
    .await;
    element(&created, "LoadBalancerArn")
}

/// Create one `ip` target group in the suite's VPC, carrying `health_check`, and answer its ARN.
async fn create_group(
    router: &MultiServiceRouter,
    network: &Network,
    case: &str,
    name: &str,
    health_check: &[(&str, &str)],
) -> String {
    let port = CONTAINER_PORT.to_string();
    let mut params: Vec<(&str, &str)> = vec![
        ("Name", name),
        ("Protocol", "HTTP"),
        ("Port", port.as_str()),
        ("TargetType", "ip"),
        ("VpcId", network.vpc.as_str()),
    ];
    params.extend_from_slice(health_check);
    let created = elbv2(router, "CreateTargetGroup", &params).await;
    opt_element(&created, "TargetGroupArn")
        .unwrap_or_else(|| panic!("case {case:?}: no TargetGroupArn in {created}"))
}

/// Create one row's bound group and the listener that forwards to it, and answer the group's ARN.
async fn bound_group(
    router: &MultiServiceRouter,
    network: &Network,
    load_balancer: &str,
    row: &Row,
) -> String {
    let group = create_group(router, network, row.case, row.group_name, row.health_check).await;
    elbv2(
        router,
        "CreateListener",
        &[
            ("LoadBalancerArn", load_balancer),
            ("Protocol", "HTTP"),
            ("Port", row.listener_port),
            ("DefaultActions.member.1.Type", "forward"),
            ("DefaultActions.member.1.TargetGroupArn", group.as_str()),
        ],
    )
    .await;
    group
}

/// Create one row's Fargate service over the whole network, binding `group` on the revision's own
/// container port — exactly the shape a client deploying behind a load balancer asks for, grace
/// period included.
async fn create_service(
    router: &MultiServiceRouter,
    network: &Network,
    row: &Row,
    revision: &str,
    group: &str,
) {
    ecs_ok(
        router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": row.service_name,
            "taskDefinition": revision,
            "desiredCount": DESIRED_COUNT,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": network.subnets,
                    "securityGroups": [network.task_group],
                    "assignPublicIp": "ENABLED",
                }
            },
            "loadBalancers": [{
                "targetGroupArn": group,
                "containerName": CONTAINER,
                "containerPort": CONTAINER_PORT,
            }],
            // "The period of time … that the Amazon ECS service scheduler ignores unhealthy
            // Elastic Load Balancing … health checks after a task has first started."
            "healthCheckGracePeriodSeconds": 120,
        }),
    )
    .await;
}

/// One service as `DescribeServices` reports it, or `Value::Null` for an answer carrying none.
async fn described(router: &MultiServiceRouter, service_name: &str) -> Value {
    let answered = ecs_ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [service_name] }),
    )
    .await;
    answered["services"][0].clone()
}

/// `Service$runningCount`, "the number of tasks in the cluster that are in the `RUNNING` state",
/// and `None` for an answer carrying none — which no condition below is satisfied by.
fn running_count(service: &Value) -> Option<usize> {
    service["runningCount"]
        .as_u64()
        .and_then(|count| usize::try_from(count).ok())
}

/// RULE: every bound group holds its service's running task as soon as that service reports the
/// task running — whatever its health-check cadence says, and with the unreferenced group empty
/// throughout.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_load_balanced_task_runs_as_soon_as_its_registration_is_made() {
    let router = emulator();
    let network = seed_network(&router).await;
    ecs_ok(&router, "CreateCluster", json!({ "clusterName": CLUSTER })).await;
    let command = serving_command(MARKER);
    let command: Vec<&str> = command.iter().map(String::as_str).collect();
    let revision = register_revision(&router, FAMILY, CONTAINER_PORT, &command).await;

    // The control group, created before anything is placed and named by no service's bindings.
    let unused = create_group(&router, &network, "the unreferenced group", UNUSED_GROUP, &[]).await;
    let load_balancer = create_load_balancer(&router, &network).await;

    // Every row's front door and the service that binds it, all placed before anything is waited
    // for, so one convergence window covers them all.
    let mut bound: Vec<(&Row, String)> = Vec::new();
    for row in ROWS {
        let group = bound_group(&router, &network, &load_balancer, row).await;
        create_service(&router, &network, row, &revision, &group).await;
        bound.push((row, group));
    }

    // Converge: each service reports its task running and its own group reports exactly one
    // registration. The unreferenced group is read on EVERY pass, so a registration that leaked
    // into it at any instant of the window fails the suite.
    let deadline = Instant::now() + DEADLINE;
    let settled: Vec<(&Row, String, Vec<ReportedHealth>)> = loop {
        let unreferenced = reported_health(&router, &unused).await;
        assert!(
            unreferenced.is_empty(),
            "a target group no service's loadBalancers names reports an empty \
             TargetHealthDescriptions list, got {unreferenced:?}"
        );
        let mut reached: Vec<(&Row, String, Vec<ReportedHealth>)> = Vec::new();
        let mut pending: Vec<(&str, usize, Option<usize>)> = Vec::new();
        for (row, group) in &bound {
            let service = described(&router, row.service_name).await;
            let reported = reported_health(&router, group).await;
            if running_count(&service) == Some(DESIRED_COUNT) && reported.len() == DESIRED_COUNT {
                reached.push((row, group.clone(), reported));
            } else {
                pending.push((row.case, reported.len(), running_count(&service)));
            }
        }
        if pending.is_empty() {
            break reached;
        }
        assert!(
            Instant::now() < deadline,
            "every service must report runningCount {DESIRED_COUNT} with {DESIRED_COUNT} \
             registration(s) in the group it binds; still waiting on (case, registrations, \
             runningCount): {pending:?}"
        );
        ::tokio::time::sleep(POLL).await;
    };

    // Each registration is that service's own task, at the address its interface holds, on the port
    // the binding named — and a row whose checks cannot have run yet is reported in the state of a
    // registration no verdict has been reached about, which is what pins that the task reaching
    // RUNNING did not wait for one.
    for (row, group, reported) in &settled {
        let addresses = task_addresses(&router, row.service_name).await;
        assert_eq!(
            addresses.len(),
            DESIRED_COUNT,
            "case {:?}: expected {DESIRED_COUNT} running task(s) carrying an interface address, \
             got {addresses:?}",
            row.case
        );
        let entry = &reported[0];
        assert_eq!(
            entry.id, addresses[0],
            "case {:?}: group {group} must hold the service's own interface address, got {entry:?} \
             beside {addresses:?}",
            row.case
        );
        assert_eq!(
            entry.port,
            CONTAINER_PORT.to_string(),
            "case {:?}: the registration receives traffic on the bound containerPort, got {entry:?}",
            row.case
        );
        if row.verdict_impossible {
            assert_eq!(
                entry.state, INITIAL,
                "case {:?}: the task runs before the load balancer has reached any verdict about \
                 its registration, so that registration is still reported {INITIAL:?}, got \
                 {entry:?}",
                row.case
            );
        }
    }

    // And the control is still empty once every row has converged.
    let unreferenced = reported_health(&router, &unused).await;
    assert!(
        unreferenced.is_empty(),
        "the unreferenced group reports nothing after every bound group converged, got \
         {unreferenced:?}"
    );
}
