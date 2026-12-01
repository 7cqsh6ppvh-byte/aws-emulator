// SPDX-License-Identifier: CC0-1.0

//! What a load-balanced Amazon ECS service's `runningCount` WAITS for, driven end to end over
//! the ECS, Amazon EC2 and Elastic Load Balancing v2 front doors on one shared engine.
//!
//! The rule under test, over the whole class rather than one target group:
//!
//! > Registering a task with the Elastic Load Balancing v2 target group its placement binds is
//! > task-level work Amazon ECS finishes after the task's containers are up and BEFORE the
//! > task is running — the ECS task lifecycle reports that work as `ACTIVATING`, "after a task
//! > has reached the RUNNING state, any container-level and task-level work is being
//! > performed" — so such a task is `RUNNING`, and counts toward `Service$runningCount` ("the
//! > number of tasks in the cluster that are in the RUNNING state"), only once the load
//! > balancer has DETERMINED the health of the target it registered. `initial` is the state
//! > the model words as the load balancer "still sending the target the minimum number of
//! > health checks required to determine its health status", so a target reported in it is one
//! > whose task is not running yet; every other state is a verdict, and the task is running
//! > whichever verdict the checks reached.
//!
//! The consequence a client depends on, and what every row below asserts: a client that waits
//! for its service to run the count it asked for and then reads the target group never finds a
//! registration still being checked. `TargetHealth$State`'s own documentation is the other
//! half — "if the target state is `healthy`, a reason code is not provided" — so a healthy
//! registration carries neither a `Reason` nor a `Description`.
//!
//! Sources: the `TargetHealthStateEnum` values and `TargetHealth$Reason`
//! (`smithy_query(query="shape",shape="TargetHealthStateEnum",
//! model_path="services/service-com-amazonaws-elasticloadbalancingv2-elasticloadbalancing-v10/smithy-model/com-amazonaws-elasticloadbalancingv2-elasticloadbalancing-v10.json")`,
//! `smithy_query(query="doc",shape="TargetHealth",member="Reason")`), the documented range of
//! `HealthCheckIntervalSeconds` ("the range is 5-300") and of `HealthCheckThresholdCount`
//! ("the range is 2-10"), and `LoadBalancer$targetGroupArn` for what an `awsvpc` task is
//! registered as.
//!
//! The rows differ along what the rule generalises over: how many tasks the service places
//! (so no row passes on one task being the only one there is), the CADENCE and thresholds the
//! group's checks run at — the shortest the member admits, one in between, and a group no
//! caller asked a cadence of at all, which is what decides how long the undetermined state
//! lasts — and the VERDICT those checks reach, the last row pointing its check at a port
//! nothing listens on so that the verdict is `unhealthy`: the task is running once the load
//! balancer has spoken, not once it has approved.
//!
//! Nothing reaches into a state struct: every value asserted is read back through
//! `DescribeServices`, `ListTasks`, `DescribeTasks` and `DescribeTargetHealth`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::default_network_alb_service::{gatewayed_vpc, security_group};
use crate::ecs_wire::{count, create_cluster, ec2_form, list, ok, string, AWSVPC_START};
use crate::load_balancer_target_groups::{elb_call, first_text, member_blocks, target_health_of};

/// The image every row's container runs, and the port it listens on.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";
const CONTAINER: &str = "web";
const CONTAINER_PORT: i64 = 80;

/// The `TargetHealthStateEnum` value of a registration the load balancer has NOT determined
/// the health of, spelled out here rather than imported so a wrong constant in the
/// implementation cannot make a test pass.
const INITIAL: &str = "initial";

/// The two verdicts the rows below reach.
const HEALTHY: &str = "healthy";
const UNHEALTHY: &str = "unhealthy";

/// The `Task$lastStatus` values this suite reads: the one a task is reported in while Amazon
/// ECS finishes its task-level work, and the one it reaches when that work is done.
const ACTIVATING: &str = "ACTIVATING";
const RUNNING: &str = "RUNNING";

/// A port the revision declares NO container listening on, so nothing in the task answers a
/// check of it.
const UNSERVED_PORT: &str = "8888";

/// `healthCheckGracePeriodSeconds` every row's service is created with — a value inside the
/// member's own range, carried because a load-balanced service is normally created with one.
const GRACE_PERIOD: i64 = 120;

/// How often a poll re-reads the surfaces it is waiting on.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// How long a row keeps polling: the whole start of an `awsvpc` task plus the run of checks
/// the slowest cadence below takes to reach a verdict, with generous margin for a loaded test
/// machine. The deadline is only here so a failure is a failure rather than a hang.
const POLL_BUDGET: Duration = AWSVPC_START.saturating_add(Duration::from_secs(90));

/// One row: the network it builds, the group's health-check configuration, how many tasks its
/// service places and the verdict its registrations must reach.
struct Row {
    case: &'static str,
    /// Names this row's cluster, service, target group and load balancer.
    label: &'static str,
    vpc_cidr: &'static str,
    subnet_cidrs: [&'static str; 2],
    desired: i64,
    /// `HealthCheckIntervalSeconds` as the create spells it, or `None` for a create that
    /// leaves it out.
    interval_seconds: Option<&'static str>,
    /// `(HealthyThresholdCount, UnhealthyThresholdCount)`, or `None` for a create that names
    /// neither.
    thresholds: Option<(&'static str, &'static str)>,
    /// `HealthCheckPort`, or `None` for a check left at the traffic port.
    health_check_port: Option<&'static str>,
    /// The `TargetHealth$State` every registration of the group must settle on.
    verdict: &'static str,
    /// Whether this row's cadence puts the verdict far enough out that the undetermined state
    /// is observable: a row that asks for a cadence is checked at the span it asked for, so
    /// the window its tasks spend waiting is many polls wide.
    observes_the_wait: bool,
}

const ROWS: [Row; 4] = [
    Row {
        // The recorded configuration: a ten-second cadence and a threshold of two, which puts
        // the first verdict two cadences past the registration.
        case: "a ten-second cadence and a threshold of two, one task",
        label: "lbrcslow",
        vpc_cidr: "10.42.0.0/16",
        subnet_cidrs: ["10.42.1.0/24", "10.42.2.0/24"],
        desired: 1,
        interval_seconds: Some("10"),
        thresholds: Some(("2", "2")),
        health_check_port: None,
        verdict: HEALTHY,
        observes_the_wait: true,
    },
    Row {
        // The shortest cadence the member admits, with more passing checks required — and two
        // tasks, so the count a client waits for is reached by more than one registration.
        case: "the shortest cadence the member admits and three passing checks, two tasks",
        label: "lbrcpair",
        vpc_cidr: "10.43.0.0/16",
        subnet_cidrs: ["10.43.1.0/24", "10.43.2.0/24"],
        desired: 2,
        interval_seconds: Some("5"),
        thresholds: Some(("3", "2")),
        health_check_port: None,
        verdict: HEALTHY,
        observes_the_wait: true,
    },
    Row {
        // A group no caller asked a cadence of, which settles on the span this emulator owes
        // its own transitions: the wait is short, and the rule is the same.
        case: "a group no caller asked a cadence of",
        label: "lbrcdflt",
        vpc_cidr: "10.44.0.0/16",
        subnet_cidrs: ["10.44.1.0/24", "10.44.2.0/24"],
        desired: 1,
        interval_seconds: None,
        thresholds: None,
        health_check_port: None,
        verdict: HEALTHY,
        observes_the_wait: false,
    },
    Row {
        // The contrast row: the checks reach a verdict that is NOT an approval, and the task
        // is running once they have reached it.
        case: "a health check on a port nothing listens on, so the verdict is unhealthy",
        label: "lbrcunhl",
        vpc_cidr: "10.45.0.0/16",
        subnet_cidrs: ["10.45.1.0/24", "10.45.2.0/24"],
        desired: 1,
        interval_seconds: Some("5"),
        thresholds: Some(("2", "2")),
        health_check_port: Some(UNSERVED_PORT),
        verdict: UNHEALTHY,
        observes_the_wait: true,
    },
];

/// A router carrying this service, Amazon EC2 and Elastic Load Balancing v2 over ONE shared
/// engine — the three stores this rule reads across, mounted the way the production router
/// mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// One Elastic Load Balancing v2 call that must succeed, as the body it answered.
async fn elb_ok(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, &str)],
    case: &str,
) -> String {
    let (status, body) = elb_call(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {action} to answer 200, got {status} with {body}"
    );
    body
}

/// The one security group this row's load balancer and its tasks share, with the
/// self-referencing inbound rule that lets a check from the load balancer reach the task on
/// any port it connects to: "the source is the security group associated with the load
/// balancer" (Amazon VPC User Guide, "Security groups").
async fn shared_security_group(
    router: &MultiServiceRouter,
    vpc: &str,
    label: &str,
    case: &str,
) -> String {
    let group = security_group(router, vpc, label, "the shared group of this row", case).await;
    ec2_form(
        router,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", &group),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", "0"),
            ("IpPermissions.1.ToPort", "65535"),
            ("IpPermissions.1.Groups.1.GroupId", &group),
        ],
        case,
    )
    .await;
    group
}

/// Create this row's `ip` target group, the internet-facing load balancer in front of it and
/// the listener that forwards to it, and answer the group's ARN.
///
/// A target group no load balancer forwards to is checked by nothing, so the listener is part
/// of the fixture rather than an extra.
async fn load_balanced_target_group(
    router: &MultiServiceRouter,
    row: &Row,
    vpc: &str,
    subnets: &[String],
    group_security: &str,
) -> String {
    let case = row.case;
    let mut params: Vec<(&str, &str)> = vec![
        ("Name", row.label),
        ("Protocol", "HTTP"),
        ("Port", "80"),
        ("TargetType", "ip"),
        ("VpcId", vpc),
        ("HealthCheckProtocol", "HTTP"),
        ("HealthCheckPath", "/"),
    ];
    if let Some(interval) = row.interval_seconds {
        params.push(("HealthCheckIntervalSeconds", interval));
    }
    if let Some((healthy, unhealthy)) = row.thresholds {
        params.push(("HealthyThresholdCount", healthy));
        params.push(("UnhealthyThresholdCount", unhealthy));
    }
    if let Some(port) = row.health_check_port {
        params.push(("HealthCheckPort", port));
    }
    let group = first_text(
        &elb_ok(router, "CreateTargetGroup", &params, case).await,
        "TargetGroupArn",
    )
    .unwrap_or_else(|| panic!("case {case:?}: the create answers the group's ARN"));
    let load_balancer = first_text(
        &elb_ok(
            router,
            "CreateLoadBalancer",
            &[
                ("Name", row.label),
                ("Scheme", "internet-facing"),
                ("IpAddressType", "ipv4"),
                ("Subnets.member.1", &subnets[0]),
                ("Subnets.member.2", &subnets[1]),
                ("SecurityGroups.member.1", group_security),
            ],
            case,
        )
        .await,
        "LoadBalancerArn",
    )
    .unwrap_or_else(|| panic!("case {case:?}: the create answers the load balancer's ARN"));
    // The load balancer is one a client waits for before it wires a listener to it, exactly as
    // the recorded client does: the wait is for the CONDITION the state reports.
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let described = elb_ok(
            router,
            "DescribeLoadBalancers",
            &[("LoadBalancerArns.member.1", &load_balancer)],
            case,
        )
        .await;
        if first_text(&described, "Code").as_deref() == Some("active") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the load balancer to become active, got {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    elb_ok(
        router,
        "CreateListener",
        &[
            ("LoadBalancerArn", &load_balancer),
            ("Protocol", "HTTP"),
            ("Port", "80"),
            ("DefaultActions.member.1.Type", "forward"),
            ("DefaultActions.member.1.TargetGroupArn", &group),
        ],
        case,
    )
    .await;
    group
}

/// One registration as `DescribeTargetHealth` reports it: the target's id, the
/// `TargetHealth$State` it is in, and whether that health carries a reason or a description.
///
/// The reason and the description are read out of the health's OWN block
/// ([`target_health_of`]), because a description also carries an `AdministrativeOverride`
/// whose members are named `State`, `Reason` and `Description` too.
async fn registrations(
    router: &MultiServiceRouter,
    group: &str,
    case: &str,
) -> Vec<(String, String, bool)> {
    let (status, body) =
        elb_call(router, "DescribeTargetHealth", &[("TargetGroupArn", group)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeTargetHealth must succeed, got {status} with {body}"
    );
    member_blocks(&body)
        .into_iter()
        .map(|block| {
            let health = target_health_of(block);
            (
                first_text(block, "Id").unwrap_or_default(),
                first_text(health, "State").unwrap_or_default(),
                first_text(health, "Reason").is_some()
                    || first_text(health, "Description").is_some(),
            )
        })
        .collect()
}

/// Every task of this row's service, as `(lastStatus, the address its interface holds)`.
async fn service_tasks(
    router: &MultiServiceRouter,
    row: &Row,
    case: &str,
) -> Vec<(String, String)> {
    let listed = ok(
        router,
        "ListTasks",
        json!({ "cluster": row.label, "serviceName": row.label }),
        case,
    )
    .await;
    let arns: Vec<Value> = list(&listed, "taskArns", case);
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": row.label, "tasks": arns }),
        case,
    )
    .await;
    list(&described, "tasks", case)
        .into_iter()
        .map(|task| {
            let address = list(&task, "attachments", case)
                .into_iter()
                .flat_map(|attachment| list(&attachment, "details", case))
                .find(|detail| detail["name"] == json!("privateIPv4Address"))
                .and_then(|detail| detail["value"].as_str().map(str::to_string))
                .unwrap_or_default();
            (string(&task, "lastStatus", case), address)
        })
        .collect()
}

/// This row's service, as `DescribeServices` reports it.
async fn described_service(router: &MultiServiceRouter, row: &Row, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": row.label, "services": [row.label] }),
        case,
    )
    .await;
    assert!(
        list(&body, "failures", case).is_empty(),
        "case {case:?}: DescribeServices must report no failure, got {body}"
    );
    list(&body, "services", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {body}"))
}

/// RULE: a load-balanced service's task counts toward `runningCount` only once the load
/// balancer has determined the health of the target it registered — so a client that waits for
/// the count it asked for and then reads the target group finds a verdict about every
/// registration and never one still being checked.
///
/// The rows share nothing — each builds its own engine, network and cluster — so they run
/// CONCURRENTLY: every one of them waits out a run of health checks at the cadence it asked
/// for, and waiting them out one after another would be the sum of those runs.
#[tokio::test]
async fn a_load_balanced_task_runs_only_once_its_target_has_a_verdict() {
    let (first, second, third, fourth) = (&ROWS[0], &ROWS[1], &ROWS[2], &ROWS[3]);
    tokio::join!(
        one_row(first),
        one_row(second),
        one_row(third),
        one_row(fourth),
    );
}

/// One row of the table, end to end.
async fn one_row(row: &Row) {
    let case = row.case;
    let router = emulator();
    let (vpc, subnets) = gatewayed_vpc(&router, case, row.vpc_cidr, row.subnet_cidrs).await;
    // The route that carries traffic off the VPC is the gateway's; the row's own security
    // group is what admits the checks.
    let group_security = shared_security_group(&router, &vpc, row.label, case).await;
    let group = load_balanced_target_group(&router, row, &vpc, &subnets, &group_security).await;
    create_cluster(&router, row.label, case).await;
    ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": row.label,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "portMappings": [{ "containerPort": CONTAINER_PORT, "protocol": "tcp" }],
            }],
        }),
        case,
    )
    .await;
    ok(
        &router,
        "CreateService",
        json!({
            "cluster": row.label,
            "serviceName": row.label,
            "taskDefinition": row.label,
            "desiredCount": row.desired,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": subnets,
                    "securityGroups": [&group_security],
                    "assignPublicIp": "ENABLED",
                }
            },
            "loadBalancers": [{
                "targetGroupArn": &group,
                "containerName": CONTAINER,
                "containerPort": CONTAINER_PORT,
            }],
            "healthCheckGracePeriodSeconds": GRACE_PERIOD,
        }),
        case,
    )
    .await;

    // Whether the row ever saw a task waiting on its own registration — which is what the
    // rule's own window looks like from outside.
    let mut saw_the_wait = false;
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        // The TASKS are read before the registrations, so the pairing below is sound: a
        // registration's health only ever LEAVES the undetermined state, so one reported
        // undetermined now was undetermined when the task was read a moment ago.
        let tasks = service_tasks(&router, row, case).await;
        let reported = registrations(&router, &group, case).await;
        for (status, address) in &tasks {
            let state = reported
                .iter()
                .find(|(id, _, _)| id == address)
                .map(|(_, state, _)| state.as_str());
            if status == ACTIVATING {
                saw_the_wait = true;
            }
            assert!(
                !(status == RUNNING && state == Some(INITIAL)),
                "case {case:?}: a task reported {RUNNING} must not hold a registration the \
                 load balancer is still checking, got the task at {address} as {status} with \
                 its target {state:?} among {reported:?}"
            );
        }

        let service = described_service(&router, row, case).await;
        let running = count(&service, "runningCount", case);
        if running == row.desired {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the service to run its {} task(s), got runningCount \
             {running} with the tasks {tasks:?} and the targets {reported:?} in {service}",
            row.desired
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // The count a client waits for has been reached, so the load balancer has spoken about
    // every registration the service's tasks hold: one per task, each on the verdict this
    // row's checks reach, and none still being checked.
    let reported = registrations(&router, &group, case).await;
    assert_eq!(
        reported.len(),
        usize::try_from(row.desired).unwrap_or_default(),
        "case {case:?}: expected one registration per task of the service, got {reported:?}"
    );
    for (address, state, carries_reason) in &reported {
        assert_eq!(
            state, row.verdict,
            "case {case:?}: expected the registration of {address} on {}, got {reported:?}",
            row.verdict
        );
        // "If the target state is healthy, a reason code is not provided": the verdict that
        // approves a target is the one state reported on its own.
        assert_eq!(
            *carries_reason,
            row.verdict != HEALTHY,
            "case {case:?}: a {} registration carries a reason code only when it is not \
             {HEALTHY}, got {reported:?}",
            row.verdict
        );
    }
    // And every task of the service is REPORTED running, at one of those addresses.
    let tasks = service_tasks(&router, row, case).await;
    for (status, address) in &tasks {
        assert_eq!(
            status, RUNNING,
            "case {case:?}: expected every task of the settled service to report {RUNNING}, \
             got the task at {address} as {status} among {tasks:?}"
        );
        assert!(
            reported.iter().any(|(id, _, _)| id == address),
            "case {case:?}: expected the group to hold the running task's own address \
             {address}, got {reported:?}"
        );
    }
    if row.observes_the_wait {
        assert!(
            saw_the_wait,
            "case {case:?}: a cadence of {:?} puts the verdict several spans out, so the \
             service's task must be observed waiting on its registration in {ACTIVATING}",
            row.interval_seconds
        );
    }
}
