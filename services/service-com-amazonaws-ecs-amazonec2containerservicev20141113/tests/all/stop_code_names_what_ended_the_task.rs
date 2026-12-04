// SPDX-License-Identifier: CC0-1.0

//! What `Task$stopCode` names is the ORIGIN of the stop, read side by side through
//! `DescribeTasks` for every origin a stopped task can have.
//!
//! The rule under test: `Task$stopCode` is "the stop code indicating why a task was stopped",
//! so the `TaskStopCode` member a stopped task reports is decided by WHAT ended it
//! (`smithy_query(query="shape",shape="TaskStopCode")` -> EssentialContainerExited,
//! InfrastructureHealth, ServiceSchedulerInitiated, SpotInterruption, TaskFailedToStart,
//! TerminationNotice, UserInitiated), not by who placed it:
//!
//! * a launch Amazon ECS could not MAKE at all is `TaskFailedToStart` — the task never ran,
//!   so it reports no `startedAt` ("the Unix timestamp for the time when the task started
//!   (the task transitioned from the PENDING state to the RUNNING state)") and its containers
//!   no `exitCode`, with `Task$stoppedReason` ("the reason that the task was stopped")
//!   carrying the class the container runtime words the failure in, which for an image it
//!   could not fetch is a leading `CannotPullContainerError` token;
//! * a task the SERVICE SCHEDULER took out of a set it was holding up — a scaling activity, a
//!   deployment, a failed health check — is `ServiceSchedulerInitiated`, and such a task had
//!   run, so it reports when it started and its stop says nothing about a fetch;
//! * a task a CALLER asked to stop is `UserInitiated`, with the caller's own `reason` as the
//!   `stoppedReason` (`StopTask$reason`: "an optional message specified when a task is
//!   stopped").
//!
//! The rows differ along what the rule generalises over: the origin of the stop, and — for
//! each origin — whether the task was placed by a service's scheduler or run on its own, since
//! the origin is what decides the code and the placer is not. A client diagnosing why a
//! service serves no traffic branches on exactly this difference: a start that could not be
//! made means the placement is wrong, while the scheduler's own stop means ECS asked for it.
//!
//! Nothing here reaches into either state struct: the network the image fetch is decided
//! against is created through Amazon EC2's own API, and every value asserted is read back
//! through `ListTasks`, `DescribeTasks` and `DescribeServices`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    create_cluster, ec2, ec2_element, emulator_with_ec2, list, ok, string, ACCOUNT, AWSVPC_START,
    SIGNED_REGION,
};
use crate::task_lifecycle::container;

/// The cluster every task below runs in.
const CLUSTER: &str = "stopcodeorigin";

/// How often a poll re-reads a task, and how long it keeps trying: the whole start of an
/// `awsvpc` task, the attempt a launch failure waits out where nothing answers the fetch, and
/// the stop that follows it — with generous margin for a loaded test machine, since the
/// deadline is only here so a failure is a failure rather than a hang.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLL_BUDGET: Duration = AWSVPC_START
    .saturating_add(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::state::FAILED_IMAGE_FETCH_TIMEOUT,
    )
    .saturating_add(Duration::from_secs(60));

/// The image a launch that cannot be made runs: a reference into a PUBLIC container registry,
/// whose registry is no AWS service and so is reachable only over the internet — which the
/// isolated placement below has no route to.
const UNPULLABLE_IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// The image a launch that CAN be made runs: a reference that names no registry at all, which
/// a container runtime resolves against Docker Hub — an image this emulator's gallery serves.
const RUNNABLE_IMAGE: &str = "nginx:1.27";

/// `Task$lastStatus` of a task that is running, and of one that has stopped.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// The three `TaskStopCode` members this suite tells apart.
const TASK_FAILED_TO_START: &str = "TaskFailedToStart";
const SERVICE_SCHEDULER_INITIATED: &str = "ServiceSchedulerInitiated";
const USER_INITIATED: &str = "UserInitiated";

/// The error class a container runtime words a fetch it could not make in, which is the fixed
/// leading token of the `stoppedReason` such a stop carries.
const CANNOT_PULL: &str = "CannotPullContainerError";

/// The message the caller-stopped row names its own stop with.
const CALLER_REASON: &str = "the operator took this task out of service";

/// What the `stoppedReason` of a row must report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    /// The container runtime's account of a fetch it could not make, for the image named.
    Pull(&'static str),
    /// The scheduler's own sentence: it says why the scheduler stopped the task, and nothing
    /// about a fetch — the task's images were fetched, since it ran.
    Scheduler,
    /// The caller's own message, exactly as the caller gave it.
    Caller(&'static str),
}

/// One row: the task whose stop is read, the origin that ended it, and what that origin makes
/// of the three members a client branches on.
struct Row {
    case: &'static str,
    /// The task ARN, filled in once the row's task has been placed.
    task_arn: String,
    /// `Task$stopCode` the origin earns.
    stop_code: &'static str,
    /// Whether the task RAN before it stopped, which decides whether it reports a `startedAt`
    /// and whether its containers can report an `exitCode`.
    ran: bool,
    /// What its `stoppedReason` reports.
    reason: Reason,
}

/// One subnet of `vpc_id`, created over Amazon EC2's own wire.
async fn subnet(router: &MultiServiceRouter, vpc_id: &str, cidr_block: &str, case: &str) -> String {
    let body = ec2(
        router,
        "CreateSubnet",
        &[
            ("VpcId", vpc_id),
            ("CidrBlock", cidr_block),
            ("AvailabilityZone", &format!("{SIGNED_REGION}a")),
        ],
        case,
    )
    .await;
    ec2_element(&body, "subnetId", case)
}

/// A route table of `vpc_id` associated with `subnet_id`, which is then the table that decides
/// where that subnet's traffic goes. Answers its id.
async fn route_table(
    router: &MultiServiceRouter,
    vpc_id: &str,
    subnet_id: &str,
    case: &str,
) -> String {
    let body = ec2(router, "CreateRouteTable", &[("VpcId", vpc_id)], case).await;
    let route_table_id = ec2_element(&body, "routeTableId", case);
    ec2(
        router,
        "AssociateRouteTable",
        &[("RouteTableId", &route_table_id), ("SubnetId", subnet_id)],
        case,
    )
    .await;
    route_table_id
}

/// The two subnets this suite places tasks in: one with a route table of its own and no route
/// in it — which is what makes it isolated, since every route table comes with the local route
/// of its VPC alone — and one whose table sends `0.0.0.0/0` to an attached internet gateway.
struct Network {
    isolated: String,
    routed: String,
}

/// Build that network through Amazon EC2's own API.
async fn network(router: &MultiServiceRouter) -> Network {
    let case = "network";
    let vpc = ec2_element(
        &ec2(router, "CreateVpc", &[("CidrBlock", "10.99.0.0/16")], case).await,
        "vpcId",
        case,
    );
    let isolated = subnet(router, &vpc, "10.99.0.0/20", case).await;
    route_table(router, &vpc, &isolated, case).await;

    // "To use an internet gateway, your subnet's route table must contain a route that directs
    // internet-bound traffic to the internet gateway" (Amazon VPC User Guide).
    let routed = subnet(router, &vpc, "10.99.16.0/20", case).await;
    let gateway = ec2_element(
        &ec2(router, "CreateInternetGateway", &[], case).await,
        "internetGatewayId",
        case,
    );
    ec2(
        router,
        "AttachInternetGateway",
        &[("InternetGatewayId", &gateway), ("VpcId", &vpc)],
        case,
    )
    .await;
    let table = route_table(router, &vpc, &routed, case).await;
    ec2(
        router,
        "CreateRoute",
        &[
            ("RouteTableId", &table),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", &gateway),
        ],
        case,
    )
    .await;
    Network { isolated, routed }
}

/// Register one Fargate-compatible `awsvpc` revision of `family` running `image`, pulling as an
/// execution role: the principal Amazon ECS fetches an image as.
async fn register(router: &MultiServiceRouter, family: &str, image: &str, case: &str) {
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            "executionRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/ecs-execution"),
            "containerDefinitions": [container("app", image)],
        }),
        case,
    )
    .await;
}

/// The `networkConfiguration` a placement in `subnet_id` runs under.
fn placement(subnet_id: &str, assign_public_ip: &str) -> Value {
    json!({
        "awsvpcConfiguration": {
            "subnets": [subnet_id],
            "securityGroups": ["sg-0123456789abcdef0"],
            "assignPublicIp": assign_public_ip,
        }
    })
}

/// Create one service of `family` placed in `subnet_id`, wanting `desired` tasks.
async fn create_service(
    router: &MultiServiceRouter,
    name: &str,
    family: &str,
    subnet_id: &str,
    assign_public_ip: &str,
    desired: i64,
    case: &str,
) {
    ok(
        router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": name,
            "taskDefinition": family,
            "desiredCount": desired,
            "launchType": "FARGATE",
            "networkConfiguration": placement(subnet_id, assign_public_ip),
        }),
        case,
    )
    .await;
}

/// Scale one service to `count` through `UpdateService`.
async fn scale(router: &MultiServiceRouter, name: &str, count: i64, case: &str) {
    let body = ok(
        router,
        "UpdateService",
        json!({ "cluster": CLUSTER, "service": name, "desiredCount": count }),
        case,
    )
    .await;
    assert_eq!(
        body["service"]["desiredCount"].as_i64(),
        Some(count),
        "case {case:?}: the scaled service must want {count} task(s), got {body}"
    );
}

/// The ONE task a service wants running, as `ListTasks` reports it.
async fn one_placed_task(router: &MultiServiceRouter, name: &str, case: &str) -> String {
    let body = ok(
        router,
        "ListTasks",
        json!({ "cluster": CLUSTER, "serviceName": name, "desiredStatus": RUNNING }),
        case,
    )
    .await;
    let arns: Vec<String> = list(&body, "taskArns", case)
        .into_iter()
        .filter_map(|arn| arn.as_str().map(str::to_string))
        .collect();
    assert_eq!(
        arns.len(),
        1,
        "case {case:?}: expected the service to have placed one task, got {arns:?}"
    );
    arns.into_iter().next().expect("just asserted")
}

/// Run one standalone task of `family` into `subnet_id` and answer its ARN.
async fn run(
    router: &MultiServiceRouter,
    family: &str,
    subnet_id: &str,
    assign_public_ip: &str,
    case: &str,
) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": family,
            "launchType": "FARGATE",
            "networkConfiguration": placement(subnet_id, assign_public_ip),
        }),
        case,
    )
    .await;
    let tasks = list(&body, "tasks", case);
    let task = tasks
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected RunTask to place one task, got {body}"));
    string(task, "taskArn", case)
}

/// Read ONE task back through `DescribeTasks` — the stored record, not the answer of the call
/// that placed it.
async fn describe(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
        case,
    )
    .await;
    list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected one task back, got {body}"))
}

/// Poll one task until it reports `status`, and answer the record it reported it in. The wait is
/// for the CONDITION: every move here is one the clock owes, not one a call makes.
async fn reported_as(
    router: &MultiServiceRouter,
    task_arn: &str,
    status: &str,
    case: &str,
) -> Value {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let task = describe(router, task_arn, case).await;
        let last_status = string(&task, "lastStatus", case);
        if last_status == status {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the task to reach {status}, it was still \
             {last_status:?}: {task}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One service as `DescribeServices` reports it.
async fn describe_service(router: &MultiServiceRouter, name: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [name] }),
        case,
    )
    .await;
    list(&body, "services", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service {name} back, got {body}"))
}

#[tokio::test]
async fn the_stop_code_of_a_stopped_task_names_the_origin_of_its_stop() {
    let router = emulator_with_ec2();
    let network = network(&router).await;
    create_cluster(&router, CLUSTER, "setup").await;
    register(&router, "stopcode-unpullable", UNPULLABLE_IMAGE, "setup").await;
    register(&router, "stopcode-runnable", RUNNABLE_IMAGE, "setup").await;

    // ORIGIN 1: a launch Amazon ECS cannot make, for a task the SERVICE SCHEDULER placed —
    // the shape a client scaling a service up into subnets with no path to the registry
    // produces, which is why the service is created wanting nothing and then scaled up.
    let scheduler_placed_failure = "a launch that could not be made, placed by the scheduler";
    create_service(
        &router,
        "stopcode-failed-service",
        "stopcode-unpullable",
        &network.isolated,
        "DISABLED",
        0,
        scheduler_placed_failure,
    )
    .await;
    scale(
        &router,
        "stopcode-failed-service",
        1,
        scheduler_placed_failure,
    )
    .await;
    let failed_service_task = one_placed_task(
        &router,
        "stopcode-failed-service",
        scheduler_placed_failure,
    )
    .await;

    // ORIGIN 1 again, for a task a CALLER ran on its own — and asking for a public address,
    // which an isolated subnet carries no traffic for either: the origin decides the code, so
    // the same failure earns the same one however the task was placed.
    let caller_placed_failure = "a launch that could not be made, run by a caller";
    let failed_standalone_task = run(
        &router,
        "stopcode-unpullable",
        &network.isolated,
        "ENABLED",
        caller_placed_failure,
    )
    .await;

    // ORIGIN 2: the service scheduler's own stop, which only a task that RAN can take — so
    // this service is placed where the registry is reachable.
    let scheduler_stop = "a task the scheduler scaled in after it ran";
    create_service(
        &router,
        "stopcode-scaled-in",
        "stopcode-runnable",
        &network.routed,
        "ENABLED",
        1,
        scheduler_stop,
    )
    .await;
    let scaled_in_task = one_placed_task(&router, "stopcode-scaled-in", scheduler_stop).await;

    // ORIGIN 3: the caller's own stop, of a standalone task that ran.
    let caller_stop = "a task a caller stopped after it ran";
    let caller_stopped_task = run(
        &router,
        "stopcode-runnable",
        &network.routed,
        "ENABLED",
        caller_stop,
    )
    .await;

    // The two reachable placements run their tasks, and only then is each asked to stop: a
    // stop whose origin is the scheduler or the caller is a stop OF A RUNNING TASK.
    for (arn, case) in [
        (&scaled_in_task, scheduler_stop),
        (&caller_stopped_task, caller_stop),
    ] {
        let running = reported_as(&router, arn, RUNNING, case).await;
        assert!(
            running["stopCode"].is_null(),
            "case {case:?}: a running task carries no stop code, got {running}"
        );
        assert!(
            !running["startedAt"].is_null(),
            "case {case:?}: a running task reports when it started, got {running}"
        );
    }
    scale(&router, "stopcode-scaled-in", 0, scheduler_stop).await;
    ok(
        &router,
        "StopTask",
        json!({ "cluster": CLUSTER, "task": caller_stopped_task, "reason": CALLER_REASON }),
        caller_stop,
    )
    .await;

    let rows = [
        Row {
            case: scheduler_placed_failure,
            task_arn: failed_service_task,
            stop_code: TASK_FAILED_TO_START,
            ran: false,
            reason: Reason::Pull(UNPULLABLE_IMAGE),
        },
        Row {
            case: caller_placed_failure,
            task_arn: failed_standalone_task,
            stop_code: TASK_FAILED_TO_START,
            ran: false,
            reason: Reason::Pull(UNPULLABLE_IMAGE),
        },
        Row {
            case: scheduler_stop,
            task_arn: scaled_in_task,
            stop_code: SERVICE_SCHEDULER_INITIATED,
            ran: true,
            reason: Reason::Scheduler,
        },
        Row {
            case: caller_stop,
            task_arn: caller_stopped_task,
            stop_code: USER_INITIATED,
            ran: true,
            reason: Reason::Caller(CALLER_REASON),
        },
    ];

    for row in &rows {
        let case = row.case;
        let task = reported_as(&router, &row.task_arn, STOPPED, case).await;
        assert_eq!(
            string(&task, "stopCode", case),
            row.stop_code,
            "case {case:?}: expected the stop code {:?}, got {task}",
            row.stop_code
        );
        let reason = string(&task, "stoppedReason", case);
        match row.reason {
            Reason::Pull(image) => {
                // The class the runtime words the failure in leads the sentence, which is the
                // fixed part a client matches on; what follows it is the attempt's own detail.
                assert!(
                    reason.starts_with(CANNOT_PULL) && reason.contains(image),
                    "case {case:?}: expected a {CANNOT_PULL} reason for {image}, got {reason:?}"
                );
            }
            Reason::Scheduler => {
                assert!(
                    !reason.is_empty() && !reason.contains(CANNOT_PULL),
                    "case {case:?}: expected the scheduler's own reason, which says nothing \
                     about a fetch, got {reason:?}"
                );
            }
            Reason::Caller(given) => {
                assert_eq!(
                    reason, given,
                    "case {case:?}: expected the caller's own reason, got {reason:?}"
                );
            }
        }
        // "The Unix timestamp for the time when the task started (the task transitioned from
        // the PENDING state to the RUNNING state)": a task that never ran has none, and its
        // containers never exited, so they report no exit code either.
        assert_eq!(
            !task["startedAt"].is_null(),
            row.ran,
            "case {case:?}: expected startedAt reported: {}, got {task}",
            row.ran
        );
        if !row.ran {
            for reported in list(&task, "containers", case) {
                assert!(
                    reported["exitCode"].is_null(),
                    "case {case:?}: expected no exitCode on a container that never ran, got \
                     {reported}"
                );
            }
        }
    }

    // And the service whose launches cannot be made goes on wanting its task and running
    // none: what its scheduler keeps placing keeps failing to start, so a client reading the
    // service sees the shortfall the stop code explains.
    let service =
        describe_service(&router, "stopcode-failed-service", scheduler_placed_failure).await;
    assert_eq!(
        (
            service["desiredCount"].as_i64(),
            service["runningCount"].as_i64()
        ),
        (Some(1), Some(0)),
        "case {scheduler_placed_failure:?}: expected the service to want one task and run \
         none, got {service}"
    );
}
