// SPDX-License-Identifier: CC0-1.0

//! The TERMINAL states this service's clock owes a Fargate workload: the `STOPPED` a stopping
//! task always reaches, and the settled PRIMARY deployment every forced rollout of a service
//! ends in — driven end to end over the shared wire harness in [`crate::ecs_wire`].
//!
//! # The rules under test
//!
//! > `DEACTIVATING` is a state a task PASSES THROUGH, never one it comes to rest in: a task
//! > that has been asked to stop — by a caller's `StopTask` or by an essential container of it
//! > exiting — always reaches `lastStatus` `STOPPED` with the record of how it stopped (its
//! > `stopCode` and its `stoppedReason`, and the instant it stopped at), whatever started the
//! > stop and whatever the task held while it ran, because the transition is owed by the clock
//! > rather than by another call.
//!
//! > Every rollout the ECS service scheduler STARTS settles: an `UpdateService` with
//! > `forceNewDeployment` ("You can use this option to start a new deployment with no service
//! > definition changes") mints a deployment of its own on a converged service — a new PRIMARY
//! > `deployments[]` entry whose id differs from the one before it, reaching
//! > `runningCount == desiredCount` with `pendingCount` 0 and `rolloutState` `COMPLETED` — and
//! > records ONE more `ListServiceDeployments` entry for it, listed newest first, each entry
//! > carrying its own `createdAt`. That holds for every round, so a client walking repeated
//! > forced rollouts sees one settled deployment and one new record per round.
//!
//! The docs the rules are read off:
//!
//! * `Task$stoppingAt`: "The Unix timestamp for the time when the task stops. More specifically,
//!   it's for the time when the task transitions from the `RUNNING` state to `STOPPING`";
//!   `Task$stoppedAt`: "The Unix timestamp for the time when the task was stopped. More
//!   specifically, it's for the time when the task transitioned from the `RUNNING` state to
//!   `STOPPED`."
//! * `TaskStopCode` (`smithy_query(query="shape",shape="TaskStopCode")` -> `TaskFailedToStart`,
//!   `EssentialContainerExited`, `UserInitiated`, `ServiceSchedulerInitiated`,
//!   `SpotInterruption`, `TerminationNotice`): `EssentialContainerExited` is "The task stopped
//!   because an essential container exited" and `UserInitiated` is a stop a caller asked for.
//! * `ContainerDefinition$essential`: "If the `essential` parameter of a container is marked as
//!   `true`, and that container fails or stops for any reason, all other containers that are
//!   part of the task are stopped."
//! * `UpdateService$forceNewDeployment` (Boolean, default false) and `Deployment$rolloutState`:
//!   "When a service deployment is started, it begins in an `IN_PROGRESS` state. When the
//!   service reaches a steady state, the deployment transitions to a `COMPLETED` state."
//! * `ListServiceDeployments`: "A service deployment happens when you release a software update
//!   for the service"; `ServiceDeployment$createdAt`: "The time the service deployment was
//!   created."
//!
//! # What the rows span
//!
//! The stop rows differ along WHAT asked the task to stop (a caller's `StopTask`, an essential
//! container whose program ended successfully, one that ended with a status of its own) and so
//! along the stop record the task comes to rest with. The rollout rounds differ along how many
//! tasks the rollout has to place (the count the service was created with, and a count the
//! round raises with the force flag) and along how many rollouts came before them, which is
//! what the repeated walk is about. Every task of this suite runs on FARGATE with an `awsvpc`
//! interface, so each stop also waits out the release of the interface the task held and each
//! rollout places tasks that are allocated one.
//!
//! Every wait is a poll for the CONDITION the clock owes ([`crate::ecs_wire::poll_until`]),
//! never a sleep, and every value asserted is read back through `DescribeTasks`,
//! `DescribeServices`, `ListServiceDeployments` and `DescribeServiceDeployments`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, create_cluster, describe_service_deployment, list, ok,
    poll_until, service, string,
};

/// The cluster everything below runs in. It holds NO container instance: a Fargate workload
/// runs on capacity nobody registers.
const CLUSTER: &str = "clockowedfargate";

/// The container every revision below declares.
const CONTAINER: &str = "app";

/// The image they name. Nothing is fetched from it: what runs is the `command` the revision
/// states.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// The program a container that stays up for as long as this suite takes runs.
const STAYS_UP: &str = "echo up; sleep infinity";

/// `Task$stopCode` and `Task$stoppedReason` of a task a caller stopped.
const USER_INITIATED: &str = "UserInitiated";

/// `Task$stopCode` of a task whose essential container exited, and the reason Amazon ECS words
/// for that code.
const ESSENTIAL_CONTAINER_EXITED: &str = "EssentialContainerExited";
const ESSENTIAL_CONTAINER_EXITED_REASON: &str = "Essential container in task exited";

/// The status a task that has been asked to stop is reported in while the stop is under way —
/// the one the rule says is never where a task comes to rest.
const DEACTIVATING: &str = "DEACTIVATING";

/// Register one Fargate-compatible `awsvpc` revision of `family` whose one essential container
/// runs `program` under a shell.
async fn register_fargate_family(
    router: &MultiServiceRouter,
    family: &str,
    program: &str,
    case: &str,
) {
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "command": ["/bin/sh", "-c", program],
            }],
        }),
        case,
    )
    .await;
}

/// `RunTask` one standalone Fargate task of `family`, and answer its ARN.
async fn run_fargate_task(router: &MultiServiceRouter, family: &str, case: &str) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": family,
            "count": 1,
            "launchType": "FARGATE",
            "platformVersion": "1.4.0",
            "networkConfiguration": awsvpc_network_configuration(),
        }),
        case,
    )
    .await;
    let placed = list(&body, "tasks", case);
    assert_eq!(
        placed.len(),
        1,
        "case {case:?}: expected RunTask to place one task, got {body}"
    );
    string(&placed[0], "taskArn", case)
}

/// One task, as `DescribeTasks` reports it.
async fn describe_task(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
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
        .unwrap_or_else(|| panic!("case {case:?}: expected the task back, got {body}"))
}

/// How a row's task is asked to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// A caller's `StopTask`, carrying this reason.
    Caller(&'static str),
    /// The essential container's own program ending, with this exit status.
    EssentialExit(i64),
}

/// One stop row: the program the essential container runs, what asks the task to stop, and the
/// stop record it must come to rest with.
struct StopRow {
    case: &'static str,
    family: &'static str,
    program: &'static str,
    stop: Stop,
    code: &'static str,
}

const STOP_ROWS: [StopRow; 3] = [
    StopRow {
        case: "a caller's stop of a task whose program runs on",
        family: "clockowedcallerstop",
        program: STAYS_UP,
        stop: Stop::Caller("the suite's stop"),
        code: USER_INITIATED,
    },
    StopRow {
        case: "an essential container whose program writes a line and ends",
        family: "clockowedecho",
        program: "echo routed-line",
        stop: Stop::EssentialExit(0),
        code: ESSENTIAL_CONTAINER_EXITED,
    },
    StopRow {
        case: "an essential container whose program ends with a status of its own",
        family: "clockowedexitstatus",
        program: "echo leaving; exit 3",
        stop: Stop::EssentialExit(3),
        code: ESSENTIAL_CONTAINER_EXITED,
    },
];

#[tokio::test]
async fn a_task_asked_to_stop_always_reaches_stopped_with_the_record_of_its_stop() {
    let router = service();
    create_cluster(&router, CLUSTER, "the stopping tasks' cluster").await;

    // Every row's task is placed FIRST and read afterwards, so the rows wait out one another's
    // transitions rather than each one's in turn.
    let mut placed: Vec<(usize, String)> = Vec::new();
    for (index, row) in STOP_ROWS.iter().enumerate() {
        register_fargate_family(&router, row.family, row.program, row.case).await;
        placed.push((index, run_fargate_task(&router, row.family, row.case).await));
    }

    for (index, task_arn) in &placed {
        let row = &STOP_ROWS[*index];
        let case = row.case;

        if let Stop::Caller(reason) = row.stop {
            // The task has to be up before a caller stops it, and the stop itself answers the
            // transient status the stop opens: `STOPPED` is the clock's, not this call's.
            poll_until(
                case,
                "the task to be RUNNING before it is stopped",
                || describe_task(&router, task_arn, case),
                |task| task["lastStatus"] == json!("RUNNING"),
            )
            .await;
            let answered = ok(
                &router,
                "StopTask",
                json!({ "cluster": CLUSTER, "task": task_arn.clone(), "reason": reason }),
                case,
            )
            .await;
            assert_eq!(
                (
                    answered["task"]["desiredStatus"].as_str(),
                    answered["task"]["lastStatus"].as_str(),
                ),
                (Some("STOPPED"), Some(DEACTIVATING)),
                "case {case:?}: expected the stop to open with the transient status, got \
                 {answered}"
            );
        }

        let stopped = poll_until(
            case,
            "the task to reach its terminal STOPPED",
            || describe_task(&router, task_arn, case),
            |task| task["lastStatus"] == json!("STOPPED"),
        )
        .await;

        assert_eq!(
            (
                string(&stopped, "lastStatus", case).as_str(),
                string(&stopped, "desiredStatus", case).as_str(),
                string(&stopped, "stopCode", case).as_str(),
            ),
            ("STOPPED", "STOPPED", row.code),
            "case {case:?}: expected the terminal stop this row earns, got {stopped}"
        );
        let expected_reason = match row.stop {
            Stop::Caller(reason) => reason,
            Stop::EssentialExit(_) => ESSENTIAL_CONTAINER_EXITED_REASON,
        };
        assert_eq!(
            string(&stopped, "stoppedReason", case),
            expected_reason,
            "case {case:?}: expected the reason this stop carries, got {stopped}"
        );
        // The instants the stop passed through are both recorded: the task left RUNNING and
        // then reached STOPPED, so neither member is left for a later read to fill in.
        for member in ["stoppingAt", "stoppedAt"] {
            assert!(
                stopped[member].as_f64().is_some(),
                "case {case:?}: expected the stopped task to report {member}, got {stopped}"
            );
        }
        if let Stop::EssentialExit(status) = row.stop {
            let containers = list(&stopped, "containers", case);
            let container = containers
                .iter()
                .find(|held| held["name"] == json!(CONTAINER))
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected the container back, got {stopped}")
                });
            assert_eq!(
                container["exitCode"].as_i64(),
                Some(status),
                "case {case:?}: expected the exit status the program produced, got {stopped}"
            );
        }
    }
}

// --- the second rule: every forced rollout settles into a new deployment ------------------

/// One round of the forced-rollout walk: the members the `UpdateService` carries and the count
/// the service wants once it has been applied.
struct Round {
    case: &'static str,
    patch: Value,
    desired: i64,
}

/// The service's PRIMARY deployment once it reports a rollout OTHER than `previous_id` at its
/// steady state with the whole task set it wants.
async fn poll_settled_primary(
    router: &MultiServiceRouter,
    service_name: &str,
    desired: i64,
    previous_id: &str,
    case: &str,
) -> Value {
    let settled = poll_until(
        case,
        &format!("a settled PRIMARY deployment other than {previous_id:?}"),
        || describe_service(router, service_name, case),
        |reported| {
            list(reported, "deployments", case)
                .first()
                .is_some_and(|primary| {
                    primary["status"] == json!("PRIMARY")
                        && primary["rolloutState"] == json!("COMPLETED")
                        && primary["runningCount"] == json!(desired)
                        && primary["pendingCount"] == json!(0)
                        && primary["id"] != json!(previous_id)
                })
        },
    )
    .await;
    list(&settled, "deployments", case)
        .into_iter()
        .next()
        .expect("the poll settled on a reported PRIMARY deployment")
}

/// One service, as `DescribeServices` reports it.
async fn describe_service(router: &MultiServiceRouter, service_name: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [service_name] }),
        case,
    )
    .await;
    list(&body, "services", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {body}"))
}

/// Every record `ListServiceDeployments` reports for one service, in the order it reports them.
async fn history(router: &MultiServiceRouter, service_name: &str, case: &str) -> Vec<Value> {
    let body = ok(
        router,
        "ListServiceDeployments",
        json!({ "cluster": CLUSTER, "service": service_name }),
        case,
    )
    .await;
    list(&body, "serviceDeployments", case)
}

/// The instant a record carries, as the epoch seconds an `awsJson1_1` body renders it as.
fn created_at(record: &Value, case: &str) -> f64 {
    record["createdAt"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a createdAt, got {record}"))
}

#[tokio::test]
async fn every_forced_rollout_of_a_fargate_service_settles_into_a_record_of_its_own() {
    let router = service();
    let case = "the forced-rollout service's cluster";
    create_cluster(&router, CLUSTER, case).await;
    register_fargate_family(&router, "clockowedrollout", STAYS_UP, case).await;

    let service_name = "rolled";
    ok(
        &router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": service_name,
            "taskDefinition": "clockowedrollout",
            "desiredCount": 1,
            "launchType": "FARGATE",
            "platformVersion": "1.4.0",
            "networkConfiguration": awsvpc_network_configuration(),
        }),
        case,
    )
    .await;

    // The create started the service's first rollout, so once the clock has settled it the
    // history holds exactly its one record.
    let case = "the create's own rollout";
    let mut primary_id = string(
        &poll_settled_primary(&router, service_name, 1, "", case).await,
        "id",
        case,
    );
    let mut recorded = history(&router, service_name, case).await;
    assert_eq!(
        recorded.len(),
        1,
        "case {case:?}: expected the create to record one deployment, got {recorded:?}"
    );

    let rounds: [Round; 4] = [
        Round {
            case: "a first forced redeployment of the configuration already deployed",
            patch: json!({ "forceNewDeployment": true }),
            desired: 1,
        },
        Round {
            case: "a second forced redeployment, back to back",
            patch: json!({ "forceNewDeployment": true }),
            desired: 1,
        },
        Round {
            case: "a third forced redeployment, back to back",
            patch: json!({ "forceNewDeployment": true }),
            desired: 1,
        },
        Round {
            case: "a forced redeployment that scales the service out with it",
            patch: json!({ "forceNewDeployment": true, "desiredCount": 2 }),
            desired: 2,
        },
    ];

    for round in &rounds {
        let case = round.case;
        let mut request = json!({ "cluster": CLUSTER, "service": service_name });
        for (member, value) in round.patch.as_object().expect("the patch is an object") {
            request[member] = value.clone();
        }
        ok(&router, "UpdateService", request, case).await;

        // The rollout the round started settles: a NEW primary deployment, converged on the
        // count the service wants.
        let primary = poll_settled_primary(&router, service_name, round.desired, &primary_id, case)
            .await;
        let settled_id = string(&primary, "id", case);
        assert_ne!(
            settled_id, primary_id,
            "case {case:?}: expected a deployment id of its own, got {primary}"
        );

        // And ONE more record for it, at the head of the history the rounds before it left.
        let after = history(&router, service_name, case).await;
        let arns: Vec<String> = after
            .iter()
            .map(|record| string(record, "serviceDeploymentArn", case))
            .collect();
        let before: Vec<String> = recorded
            .iter()
            .map(|record| string(record, "serviceDeploymentArn", case))
            .collect();
        assert_eq!(
            arns.len(),
            before.len() + 1,
            "case {case:?}: expected {} record(s) after this round, got {arns:?}",
            before.len() + 1
        );
        assert_eq!(
            arns[1..],
            before[..],
            "case {case:?}: expected the new record at the head of the history it had, got \
             {arns:?} against {before:?}"
        );
        // Newest first, each with its own instant: a client walking the history can tell the
        // rounds apart and knows which is the latest.
        for window in after.windows(2) {
            assert!(
                created_at(&window[0], case) > created_at(&window[1], case),
                "case {case:?}: expected each record to carry its own createdAt, newest first, \
                 got {:?} before {:?}",
                window[0],
                window[1]
            );
        }
        let reported = describe_service(&router, service_name, case).await;
        assert_eq!(
            string(&reported, "currentServiceDeployment", case),
            arns[0],
            "case {case:?}: expected the newest record to be the service's current deployment, \
             got {reported}"
        );
        // The record the walk is watching is the rollout that just settled, and the instant it
        // is listed under is the instant its own read reports — one record, one rollout,
        // whichever of the two reads a client holds it by.
        let described = describe_service_deployment(&router, &arns[0], case).await;
        assert_eq!(
            (
                string(&described, "status", case).as_str(),
                created_at(&described, case),
            ),
            ("SUCCESSFUL", created_at(&after[0], case)),
            "case {case:?}: expected the settled rollout to be reported as one, got {described}"
        );

        primary_id = settled_id;
        recorded = after;
    }
}
