// SPDX-License-Identifier: CC0-1.0

//! HOW MANY Elastic Load Balancing v2 target groups one Amazon ECS service's `loadBalancers`
//! names does not change what the binding DOES: the service's running task is registered in
//! every group its own bindings name, and in no other group.
//!
//! RULE: **Amazon ECS registers each RUNNING task of an `awsvpc` service as an `ip` target — at
//! the private IPv4 address of the elastic network interface its placement gave it, on the
//! `containerPort` the binding names — in EVERY target group the service's `loadBalancers`
//! bindings name, whether that list holds one entry or the most a service may bind; a service
//! that declares no `loadBalancers` registers its task nowhere, and a group no service's
//! bindings name holds nothing.**
//!
//! The grounds. `CreateServiceRequest$loadBalancers`
//! (`smithy_query(query="doc", shape="CreateServiceRequest", member="loadBalancers")`) is "a load
//! balancer object representing the load balancers to use with your service" and says of the
//! `ECS` deployment controller behind an Application or Network Load Balancer that "you must
//! specify one or more target group ARNs to attach to the service", that for those load balancers
//! "this object must contain the load balancer target group ARN, the container name, and the
//! container port", and that "when a task from this service is placed … the container instance
//! and port combination is registered as a target in the target group that's specified here" —
//! "that's specified here" being each entry of the list, so the effect is per BINDING and the
//! length of the list is not a case of its own. The same member adds that a service whose tasks
//! use the `awsvpc` network mode must choose "`ip` as the target type, not `instance` … because
//! tasks that use the `awsvpc` network mode are associated with an elastic network interface, not
//! an Amazon EC2 instance", which is what the registration names, and the `LoadBalancer` shape
//! itself (`smithy_query(query="doc", shape="LoadBalancer")`) states that "a service-linked role
//! is required for services that use multiple target groups" — multiple target groups per service
//! being a configuration the API supports rather than one it refuses.
//!
//! The rows differ along what the rule generalises over: the NUMBER of target groups one
//! service's `loadBalancers` names — one, two, and the most a service may bind — beside a
//! service that names none. Every bound group of every row is read, so a registration that
//! reached only the first entry of a longer list, or leaked from one row's service into another
//! row's group, fails the suite.
//!
//! Three crates have to agree for the rule to hold, which is why this suite lives here: Amazon
//! EC2 owns the network the tasks are placed in and the security-group rule that lets the checks
//! arrive, Amazon ECS owns the tasks, their interfaces' addresses and the bindings that decide
//! where they are registered, and Elastic Load Balancing v2 holds the registrations and reports
//! them. Everything is driven through the real operations over ONE shared engine, through the
//! fixtures the suite that OWNS this topology already keeps
//! ([`crate::ecs_alb_serves_its_awsvpc_tasks_container`]), so this suite holds no second copy of
//! the network or the revision.
//!
//! Every clock-owed move — each task's start, the registrations its bindings owe, the verdict the
//! checks reach — is POLLED for until it holds, never slept for, and the deadline is generous:
//! the suite asserts that the move HAPPENS, not how fast this host runs.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The suite that OWNS this topology's fixtures invites a suite standing it up for another rule to
// call these rather than keeping a second copy of them.
use crate::ecs_alb_serves_its_awsvpc_tasks_container::{
    ecs_ok, elbv2, emulator, register_revision, reported_health, seed_network, serving_command,
    Network, ReportedHealth, CLUSTER, CONTAINER, HEALTHY,
};
// The reader for "the address every running task of one service holds", kept by the sibling suite
// that first needed it.
use crate::elbv2_unbound_group_stays_empty_beside_its_registered_ecs_task::task_addresses;
// The ONE reader this test crate keeps for awsQuery answers (`all/query_wire.rs`).
use crate::query_wire::{element, opt_element};

/// The revision every service below runs and the load balancer every bound group hangs off.
const FAMILY: &str = "bindcountfamily";
const LOAD_BALANCER: &str = "bindcount-lb";

/// The `containerPort` the revision declares and every binding names, which is the port each
/// registration receives traffic on.
const CONTAINER_PORT: i64 = 80;

/// The `HealthCheckIntervalSeconds` every group below is created with: the shortest
/// `CreateTargetGroup$HealthCheckIntervalSeconds` admits ("the range is 5-300"), so a suite
/// waiting for a verdict waits the least the configuration allows.
const HEALTH_CHECK_INTERVAL_SECONDS: &str = "5";

/// The marker the container's program writes into the document its server serves, so what answers
/// a health check of a registration is the task's own container.
const MARKER: &str = "BINDING-COUNT-SERVED";

/// The most target groups one service's `loadBalancers` may name: the Amazon ECS service quota
/// "target groups per service", which is 5 (Amazon ECS service quotas) — the longest list the
/// rule has to hold over, and the one the longest row below sends.
const MAX_TARGET_GROUPS_PER_SERVICE: usize = 5;

/// How long the convergence below is waited for, and how often it is looked at. Generous on
/// purpose: the deadline is only here so a failure is a failure rather than a hang.
const DEADLINE: Duration = Duration::from_secs(180);
const POLL: Duration = Duration::from_millis(100);

/// How many times every group is read AGAIN once every registration has settled, with nothing
/// else called in between: `DescribeTargetHealth` reports what a group holds, so no number of
/// reads may move a registration or conjure one into a group nothing binds.
const REREADS: usize = 4;

/// The listener port the FIRST bound group is published on; each further group takes the next one,
/// so every group of every row is reached through a listener of its own.
const FIRST_LISTENER_PORT: i64 = 80;

/// One row: a service, and how many target groups its `loadBalancers` names.
struct Row {
    case: &'static str,
    service: &'static str,
    /// The number of `loadBalancers` entries the create sends — `0` for a row that sends no
    /// `loadBalancers` member at all.
    bindings: usize,
}

/// The rows, differing along the number of target groups one service binds.
const ROWS: &[Row] = &[
    Row {
        case: "a service whose loadBalancers names one target group",
        service: "bindcountone",
        bindings: 1,
    },
    Row {
        case: "a service whose loadBalancers names two target groups",
        service: "bindcounttwo",
        bindings: 2,
    },
    Row {
        case: "a service whose loadBalancers names the most target groups a service may bind",
        service: "bindcountfive",
        bindings: MAX_TARGET_GROUPS_PER_SERVICE,
    },
    Row {
        case: "a service that declares no loadBalancers at all",
        service: "bindcountnone",
        bindings: 0,
    },
];

/// The case the group NO service's bindings name is read under.
const UNBOUND_CASE: &str = "a target group no service's loadBalancers names";

/// Create the internet-facing Application Load Balancer every bound group below is published
/// behind, and answer its ARN.
async fn load_balancer(router: &MultiServiceRouter, network: &Network) -> String {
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

/// Create one `ip` target group of the suite's VPC and answer its ARN.
async fn target_group(router: &MultiServiceRouter, network: &Network, name: &str) -> String {
    let created = elbv2(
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
            (
                "HealthCheckIntervalSeconds",
                HEALTH_CHECK_INTERVAL_SECONDS,
            ),
        ],
    )
    .await;
    opt_element(&created, "TargetGroupArn")
        .unwrap_or_else(|| panic!("no TargetGroupArn for {name} in {created}"))
}

/// Publish `group` behind `balancer` on `listener_port`, which is what associates a load balancer
/// with it — the association Amazon ECS requires of a group a service's `loadBalancers` names.
async fn publish(
    router: &MultiServiceRouter,
    balancer: &str,
    group: &str,
    listener_port: i64,
) {
    elbv2(
        router,
        "CreateListener",
        &[
            ("LoadBalancerArn", balancer),
            ("Protocol", "HTTP"),
            ("Port", &listener_port.to_string()),
            ("DefaultActions.member.1.Type", "forward"),
            ("DefaultActions.member.1.TargetGroupArn", group),
        ],
    )
    .await;
}

/// Create one Fargate service of `revision` binding every group in `groups` — and sending no
/// `loadBalancers` member at all when that slice is empty.
async fn create_service(
    router: &MultiServiceRouter,
    network: &Network,
    row: &Row,
    revision: &str,
    groups: &[String],
) -> Value {
    let mut request = json!({
        "cluster": CLUSTER,
        "serviceName": row.service,
        "taskDefinition": revision,
        "desiredCount": 1,
        "launchType": "FARGATE",
        "networkConfiguration": {
            "awsvpcConfiguration": {
                "subnets": [network.subnets[0]],
                "securityGroups": [network.task_group],
                "assignPublicIp": "ENABLED",
            }
        },
    });
    if !groups.is_empty() {
        request["loadBalancers"] = Value::Array(
            groups
                .iter()
                .map(|group| {
                    json!({
                        "targetGroupArn": group,
                        "containerName": CONTAINER,
                        "containerPort": CONTAINER_PORT,
                    })
                })
                .collect(),
        );
        // "The period of time … that the Amazon ECS service scheduler ignores unhealthy Elastic
        // Load Balancing … health checks after a task has first started", as a client deploying
        // behind a load balancer declares it.
        request["healthCheckGracePeriodSeconds"] = json!(120);
    }
    ecs_ok(router, "CreateService", request).await
}

/// One service as `DescribeServices` reports it, or `Value::Null` for an answer carrying none.
async fn described(router: &MultiServiceRouter, service: &str) -> Value {
    let answered = ecs_ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [service] }),
    )
    .await;
    answered["services"][0].clone()
}

/// `Service$runningCount`, "the number of tasks in the cluster that are in the `RUNNING` state",
/// and `None` for an answer carrying none — which no condition below is satisfied by.
fn running_count(service: &Value) -> Option<u64> {
    service["runningCount"].as_u64()
}

/// The `targetGroupArn` of every `loadBalancers` entry a reported service carries, in order.
fn reported_bindings(service: &Value) -> Vec<String> {
    service["loadBalancers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|binding| binding["targetGroupArn"].as_str().map(str::to_string))
        .collect()
}

/// RULE: a service's running task is registered in every target group its own `loadBalancers`
/// names — one, two or the most a service may bind — at its interface's address on the bound
/// `containerPort`, while a service that names none registers nowhere and a group nothing names
/// stays empty.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_group_a_services_bindings_name_holds_that_services_running_task() {
    let router = emulator();
    let network = seed_network(&router).await;
    ecs_ok(&router, "CreateCluster", json!({ "clusterName": CLUSTER })).await;
    let command = serving_command(MARKER);
    let command: Vec<&str> = command.iter().map(String::as_str).collect();
    let revision = register_revision(&router, FAMILY, CONTAINER_PORT, &command).await;
    let balancer = load_balancer(&router, &network).await;

    // The group NO service binds, created before anything is placed and published behind nothing,
    // so it is unbound for the whole window the tasks come up in.
    let unbound = target_group(&router, &network, "bindcount-free").await;

    // One published group per binding each row sends, so every group belongs to exactly one row.
    let mut listener_port = FIRST_LISTENER_PORT;
    let mut bound: Vec<Vec<String>> = Vec::new();
    for row in ROWS {
        let mut groups = Vec::new();
        for index in 0..row.bindings {
            let name = format!("bindcount-{}-{index}", row.service);
            let group = target_group(&router, &network, &name).await;
            publish(&router, &balancer, &group, listener_port).await;
            listener_port += 1;
            groups.push(group);
        }
        bound.push(groups);
    }

    // Each row's service, created with exactly the bindings its row names and reporting them back.
    for (row, groups) in ROWS.iter().zip(&bound) {
        let created = create_service(&router, &network, row, &revision, groups).await;
        assert_eq!(
            &reported_bindings(&created["service"]),
            groups,
            "case {:?}: the created service must carry the bindings it was created with, got {}",
            row.case,
            created
        );
    }

    // Converge: every row's service runs its task and every group it bound reports exactly one
    // registration settled at the verdict its checks reached. The unbound group is read on EVERY
    // pass, so a registration that leaked into it at any instant of the window fails the suite.
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = reported_health(&router, &unbound).await;
        assert!(
            reported.is_empty(),
            "case {UNBOUND_CASE:?}: expected an empty TargetHealthDescriptions list, got \
             {reported:?}"
        );
        let mut waiting: Vec<String> = Vec::new();
        for (row, groups) in ROWS.iter().zip(&bound) {
            let service = described(&router, row.service).await;
            if running_count(&service) != Some(1) {
                waiting.push(format!(
                    "case {:?}: runningCount {:?}",
                    row.case,
                    running_count(&service)
                ));
            }
            for group in groups {
                let reported = reported_health(&router, group).await;
                if reported.len() != 1 || reported[0].state != HEALTHY {
                    waiting.push(format!("case {:?}: {group} reports {reported:?}", row.case));
                }
            }
        }
        if waiting.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "expected every service to report runningCount 1 and every group its bindings name to \
             report one registration reported {HEALTHY}, still waiting on {waiting:?}"
        );
        ::tokio::time::sleep(POLL).await;
    }

    // What each row's registrations must BE: the row's own task, at the address its interface
    // holds, on the port every binding named — in every group the row bound, and in no other.
    let mut every_bound_address: BTreeSet<String> = BTreeSet::new();
    let mut settled: Vec<(String, Vec<ReportedHealth>)> = Vec::new();
    for (row, groups) in ROWS.iter().zip(&bound) {
        let addresses = task_addresses(&router, row.service).await;
        assert_eq!(
            addresses.len(),
            1,
            "case {:?}: expected one running task carrying an interface address, got {addresses:?}",
            row.case
        );
        let address = addresses[0].clone();
        for group in groups {
            let reported = reported_health(&router, group).await;
            assert_eq!(
                reported,
                vec![ReportedHealth {
                    id: address.clone(),
                    port: CONTAINER_PORT.to_string(),
                    state: HEALTHY.to_string(),
                    reason: String::new(),
                    description: String::new(),
                }],
                "case {:?}: {group} must hold this service's own task at {address} on \
                 {CONTAINER_PORT}, got {reported:?}",
                row.case
            );
            settled.push((group.clone(), reported));
            every_bound_address.insert(address.clone());
        }
        let service = described(&router, row.service).await;
        assert_eq!(
            &reported_bindings(&service),
            groups,
            "case {:?}: the running service must report the bindings it holds, got {service}",
            row.case
        );
        if row.bindings == 0 {
            // The negative row: it declares no binding, so it reports an empty list and its task
            // is a target of nothing anything else bound.
            assert_eq!(
                service["loadBalancers"],
                json!([]),
                "case {:?}: a service created with no loadBalancers reports an empty list, got \
                 {service}",
                row.case
            );
            assert!(
                !every_bound_address.contains(&address),
                "case {:?}: the task of a service with no loadBalancers is a target of no group, \
                 got {address} among {every_bound_address:?}",
                row.case
            );
        }
    }
    assert_eq!(
        settled.len(),
        ROWS.iter().map(|row| row.bindings).sum::<usize>(),
        "every binding of every row must have been read, got {settled:?}"
    );

    // And reading reports: every further read answers exactly what the first one did, and the
    // group nothing binds still answers an empty list.
    for pass in 0..REREADS {
        for (group, expected) in &settled {
            let reread = reported_health(&router, group).await;
            assert_eq!(
                &reread, expected,
                "pass {pass}: reading a target group's health must leave what the next caller \
                 reads unchanged, got {reread:?} after {expected:?} for {group}"
            );
        }
        let reported = reported_health(&router, &unbound).await;
        assert!(
            reported.is_empty(),
            "pass {pass}, case {UNBOUND_CASE:?}: expected an empty TargetHealthDescriptions list, \
             got {reported:?}"
        );
    }
}
