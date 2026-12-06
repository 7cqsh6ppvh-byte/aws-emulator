// SPDX-License-Identifier: CC0-1.0

//! WHO asked for a launch changes nothing: the path from the subnet a task was placed in to the
//! registry its images are held in is what decides whether that task runs.
//!
//! RULE: a container runs an image, and that image is fetched from its registry before the
//! container starts, so a task placed where no path reaches that registry never starts — whoever
//! asked for the launch. Amazon ECS reports such a task `Task$lastStatus` `STOPPED` with
//! `Task$stopCode` the `TaskStopCode` member for a task that failed before its containers started
//! ("the stop code indicating why a task was stopped"), a `Task$stoppedReason` ("The reason that
//! the task was stopped") carrying the container runtime's `CannotPullContainerError` for the
//! reference it could not fetch, NO `Task$startedAt` ("the time when the task transitioned from
//! the `PENDING` state to the `RUNNING` state"), and every container `STOPPED` with no `exitCode`;
//! a task the SCHEDULER of a service placed is reported by the listing narrowed to the tasks
//! WANTED stopped, and leaves `Service$runningCount` ("the number of tasks in the cluster that are
//! in the `RUNNING` state") 0. A task whose placement DOES reach the registry reaches `RUNNING`
//! and carries the instant it started, with no stop recorded against it, and its service runs it.
//! Either way it is an `awsvpc` task, so it carries exactly one `ElasticNetworkInterface`
//! attachment whose `Attachment$details` name the subnet it was placed in, and it runs the
//! revision the launch asked for.
//!
//! The rows span what that rule generalises over, in ONE estate and over ONE revision — so the
//! only thing that differs between a task that runs and a task that is stopped is its placement:
//!
//! * WHO asked for the launch: a caller's own `RunTask`, and the scheduler of a service whose
//!   `desiredCount` was raised from 0 to 1. The rule is the same for both, which is what makes a
//!   routed `RunTask` task the positive control for a service placed in isolated subnets;
//! * the PATH the placement has off the VPC: a subnet whose route table sends `0.0.0.0/0` to an
//!   attached internet gateway, and subnets whose own route table carries no route off the VPC;
//! * whether the launch asked for a public address (`AwsVpcConfiguration$assignPublicIp`), which
//!   is what an internet gateway's route carries traffic for — so the SAME routed subnet serves
//!   the fetch for one launch and not for the other;
//! * how many subnets the placement names: one, and a pair in two zones.
//!
//! Which route out a subnet has, and which registry the reference resolves to, are the dimensions
//! the sibling suite [`crate::image_pull_placement`] tables; this one is its launch-origin row set
//! and shares its whole fixture — the estate built through Amazon EC2's own API, the repository
//! pushed through Amazon ECR's own API, and the task reads and stop assertions over them — the way
//! the suites of this binary share `poll_until` and the reader of a task's interface attachment.
//! Nothing here reaches into a state struct: every value asserted is read back through
//! `DescribeTasks`, `ListTasks` and `DescribeServices`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{assert_absent, create_cluster, list, ok, poll_until, string, ACCOUNT};
// The ONE fixture of this binary for the image fetch, and the ONE reader of the elastic network
// interface an `awsvpc` task is allocated: shared, not copied.
use crate::image_pull_placement::{
    assert_failed_to_start, ecr_image, network, placement_in, push_ecr_image, run_in, settled,
    Network, CLUSTER, RUNNING, STOPPED,
};
use crate::task_verdict_is_owed_by_the_clock::attachment_subnets;

/// The family the revision every row runs is registered under.
const FAMILY: &str = "launchorigin";

/// The two containers it declares: a log router, which is NOT essential — "if the `essential`
/// parameter of a container is marked as `false`, its failure doesn't affect the rest of the
/// containers in a task" — beside the essential service container.
const LOG_ROUTER_CONTAINER: &str = "log-router";
const SERVICE_CONTAINER: &str = "service";

/// The program both of them run: a wait, so a task that starts STAYS `RUNNING` while the row that
/// placed it is read, rather than finishing the work it was placed to do.
const WAITING_PROGRAM: [&str; 3] = ["sh", "-c", "sleep 600"];

/// Who asked for the launch of one row's task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// A caller's own `RunTask`.
    RunTask,
    /// The scheduler of a service whose `desiredCount` was raised from 0 to 1.
    ServiceScale,
}

/// Which of the estate's subnets one row's placement names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
    /// The one subnet routed to the attached internet gateway.
    Routed,
    /// The PAIR of subnets, in two zones, whose own route table carries no route off the VPC.
    IsolatedPair,
}

/// One row of the table below.
struct Row {
    case: &'static str,
    /// The name a service of this row is created under; unused by a `RunTask` row.
    name: &'static str,
    origin: Origin,
    placement: Placement,
    assign_public_ip: &'static str,
    /// Whether the images the revision names can be fetched from that placement.
    fetchable: bool,
}

const ROWS: [Row; 6] = [
    Row {
        case: "RunTask into the routed subnet with a public address",
        name: "runroutedpublic",
        origin: Origin::RunTask,
        placement: Placement::Routed,
        assign_public_ip: "ENABLED",
        fetchable: true,
    },
    Row {
        case: "RunTask into the routed subnet with no public address",
        name: "runroutedprivate",
        origin: Origin::RunTask,
        placement: Placement::Routed,
        assign_public_ip: "DISABLED",
        fetchable: false,
    },
    Row {
        case: "RunTask into the pair of isolated subnets",
        name: "runisolated",
        origin: Origin::RunTask,
        placement: Placement::IsolatedPair,
        assign_public_ip: "DISABLED",
        fetchable: false,
    },
    Row {
        case: "a service scaled up into the routed subnet with a public address",
        name: "svcroutedpublic",
        origin: Origin::ServiceScale,
        placement: Placement::Routed,
        assign_public_ip: "ENABLED",
        fetchable: true,
    },
    Row {
        case: "a service scaled up into the routed subnet with no public address",
        name: "svcroutedprivate",
        origin: Origin::ServiceScale,
        placement: Placement::Routed,
        assign_public_ip: "DISABLED",
        fetchable: false,
    },
    Row {
        case: "a service scaled up into the pair of isolated subnets",
        name: "svcisolated",
        origin: Origin::ServiceScale,
        placement: Placement::IsolatedPair,
        assign_public_ip: "DISABLED",
        fetchable: false,
    },
];

/// The subnets one row's placement names, in the order the launch names them.
fn subnets_of(network: &Network, placement: Placement) -> Vec<String> {
    match placement {
        Placement::Routed => vec![network.routed_by_gateway.clone()],
        Placement::IsolatedPair => {
            vec![network.isolated.clone(), network.isolated_second.clone()]
        }
    }
}

/// Register the two-container `awsvpc` Fargate revision every row runs, both containers pulling
/// `image`, and answer the ARN Amazon ECS minted for it.
///
/// It names an EXECUTION role, the principal Amazon ECS fetches an image as: a Fargate revision
/// whose images are held in Amazon ECR and that names none could be pulled by nobody, which
/// `RegisterTaskDefinition` refuses.
async fn register_waiting_pair(router: &MultiServiceRouter, image: &str, case: &str) -> String {
    let registered = ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "512",
            "memory": "1024",
            "executionRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/ecs-execution"),
            "containerDefinitions": [
                {
                    "name": LOG_ROUTER_CONTAINER,
                    "image": image,
                    "essential": false,
                    "command": WAITING_PROGRAM,
                },
                {
                    "name": SERVICE_CONTAINER,
                    "image": image,
                    "essential": true,
                    "command": WAITING_PROGRAM,
                },
            ],
        }),
        case,
    )
    .await;
    string(&registered["taskDefinition"], "taskDefinitionArn", case)
}

/// The tasks of one service, optionally narrowed to those WANTED at `desired_status`.
async fn service_tasks(
    router: &MultiServiceRouter,
    name: &str,
    desired_status: Option<&str>,
    case: &str,
) -> Value {
    let mut request = json!({ "cluster": CLUSTER, "serviceName": name });
    if let Some(desired_status) = desired_status {
        request["desiredStatus"] = json!(desired_status);
    }
    ok(router, "ListTasks", request, case).await
}

/// Make one row's launch and answer the ARN of the task it placed.
async fn launch_of(router: &MultiServiceRouter, row: &Row, subnets: &[String]) -> String {
    let (case, name, assign_public_ip) = (row.case, row.name, row.assign_public_ip);
    match row.origin {
        Origin::RunTask => run_in(router, FAMILY, subnets, assign_public_ip, case).await,
        Origin::ServiceScale => {
            // Created wanting NO tasks and then asked for one, which is the sequence a client
            // scaling a settled service up makes.
            ok(
                router,
                "CreateService",
                json!({
                    "cluster": CLUSTER,
                    "serviceName": name,
                    "taskDefinition": FAMILY,
                    "desiredCount": 0,
                    "launchType": "FARGATE",
                    "networkConfiguration": placement_in(subnets, assign_public_ip),
                }),
                case,
            )
            .await;
            let updated = ok(
                router,
                "UpdateService",
                json!({ "cluster": CLUSTER, "service": name, "desiredCount": 1 }),
                case,
            )
            .await;
            assert_eq!(
                updated["service"]["desiredCount"].as_i64(),
                Some(1),
                "case {case:?}: the scale-up must be accepted, got {updated}"
            );
            // WHEN the scheduler places that task is the clock's, so this waits for the task
            // rather than for a span.
            let listed = poll_until(
                case,
                "the scheduler to place a task of the service",
                || async { service_tasks(router, name, None, case).await },
                |answered| {
                    answered["taskArns"]
                        .as_array()
                        .is_some_and(|arns| !arns.is_empty())
                },
            )
            .await;
            list(&listed, "taskArns", case)
                .first()
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected the scale to place one task, got {listed}")
                })
                .to_string()
        }
    }
}

#[tokio::test]
async fn what_a_placement_decides_is_decided_for_every_launch_of_it() {
    let router = crate::ecs_wire::emulator_with_ec2();
    create_cluster(&router, CLUSTER, "origins").await;
    push_ecr_image(&router, "origins").await;
    let network = network(&router).await;
    let image = ecr_image();
    let revision_arn = register_waiting_pair(&router, &image, "origins").await;

    // Every row is launched first and read afterwards: each settles on its own clock, so the whole
    // table costs one start rather than one per row.
    let mut launched = Vec::new();
    for row in &ROWS {
        let subnets = subnets_of(&network, row.placement);
        let task_arn = launch_of(&router, row, &subnets).await;
        launched.push((row, subnets, task_arn));
    }

    for (row, subnets, task_arn) in launched {
        let case = row.case;
        let task = settled(&router, &task_arn, case).await;
        assert_eq!(
            task["taskDefinitionArn"].as_str(),
            Some(revision_arn.as_str()),
            "case {case:?}: the task runs the revision the launch asked for, got {task}"
        );
        let attached = attachment_subnets(&task, case);
        assert!(
            attached.len() == 1 && subnets.contains(&attached[0]),
            "case {case:?}: expected the interface in one of {subnets:?}, got {attached:?} from \
             {task}"
        );
        if row.fetchable {
            assert_eq!(
                string(&task, "lastStatus", case),
                RUNNING,
                "case {case:?}: expected a task that can fetch {image} to reach {RUNNING}, got \
                 {task}"
            );
            // "The Unix timestamp for the time when the task started (the task transitioned from
            // the PENDING state to the RUNNING state)" — a task that started carries it.
            assert!(
                !task["startedAt"].is_null(),
                "case {case:?}: expected the instant a started task reached {RUNNING}, got {task}"
            );
            assert_absent(&task, "stopCode", case);
            assert_absent(&task, "stoppedReason", case);
        } else {
            assert_failed_to_start(&task, &image, case);
            assert_eq!(
                list(&task, "containers", case)
                    .iter()
                    .filter_map(|reported| reported["name"].as_str())
                    .collect::<Vec<&str>>(),
                vec![LOG_ROUTER_CONTAINER, SERVICE_CONTAINER],
                "case {case:?}: expected the containers the revision declares, got {task}"
            );
        }
        if row.origin == Origin::ServiceScale {
            // A service's own count of what it runs follows from that same verdict, and a task
            // that failed to start is on its way out — so the listing narrowed to the tasks
            // WANTED stopped is the one that reports it.
            let wanted_running = i64::from(row.fetchable);
            let described = poll_until(
                case,
                &format!("the service to report runningCount {wanted_running}"),
                || async {
                    ok(
                        &router,
                        "DescribeServices",
                        json!({ "cluster": CLUSTER, "services": [row.name] }),
                        case,
                    )
                    .await
                },
                |body| body["services"][0]["runningCount"] == json!(wanted_running),
            )
            .await;
            assert_eq!(
                described["services"][0]["runningCount"].as_i64(),
                Some(wanted_running),
                "case {case:?}: expected runningCount {wanted_running}, got {described}"
            );
            if !row.fetchable {
                let stopped = service_tasks(&router, row.name, Some(STOPPED), case).await;
                assert!(
                    list(&stopped, "taskArns", case)
                        .iter()
                        .any(|arn| arn.as_str() == Some(task_arn.as_str())),
                    "case {case:?}: expected the stopped task {task_arn} in {stopped}"
                );
            }
        }
    }
}
