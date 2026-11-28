// SPDX-License-Identifier: CC0-1.0

//! Routing the `ECS Task State Change` events of tasks of ONE revision whose exit status
//! comes from the LAUNCH's container overrides.
//!
//! The RULE under test: an `ECS Task State Change` event's `detail` is the task Amazon ECS
//! holds at the instant it moved — the projection `DescribeTasks` answers with — so the exit
//! status a stop reports is the one the container's program really ended with, whichever
//! layer stated that program: the revision's own `command` or the override the launch
//! carried for that container. EventBridge then routes each envelope by its `EventPattern`
//! ALONE, so tasks of the SAME task definition that differ only in the override they were
//! launched with are SPLIT between rules naming different `detail.containers[].exitCode`
//! values and JOINED on a rule naming a `detail.lastStatus`, while a rule naming a status no
//! container of any of them ended with receives nothing. A stop an essential container's
//! exit earned reports that stop's `stopCode` and `stoppedReason`, a container that has not
//! ended reports no exit status at all, and the `version` counter a task bumps on every
//! change orders the envelopes, so the stop's version is above the run's.
//!
//! The rows span what the rule generalises over: the exit status the override produces —
//! the success status, a failure status, and the largest status a shell reports (`exit`
//! takes its operand modulo 256, so `0..=255` are the statuses a container can end with) —
//! and whether the overridden program ends the instant it starts or runs for a span first,
//! so the status is produced while the task is already running. The revision every row is
//! launched from states a command of its OWN that ends with a status NO rule names, so a row
//! that routed by the revision rather than by its override would route nowhere.
//!
//! Every status below is produced by a REAL program run through the container data plane,
//! and every value asserted is read back off the delivered envelope or through
//! `DescribeTasks` — nothing here reaches into the state struct.
//!
//! EventBridge and Amazon SQS are mounted BESIDE Amazon ECS on the same engine
//! ([`crate::task_state_change_events::emulator`]), so a publication travels the real
//! in-process callback, through the real bus, to a real queue.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{awsvpc_network_configuration, list, ok, string};
use crate::task_exit_code_event_routing::{event_in, exit_codes_of, reported_exit_codes, version_of};
use crate::task_state_change_events::{
    cluster_arn_of, describe_task_in, drain, emulator, events_of, exit_code_pattern, given_queue,
    given_rule, grant_delivery, EVENT_SOURCE, POLL_INTERVAL, RUNNING, STANDALONE_RUN_POLL_BUDGET,
    STOPPED, TASK_STATE_CHANGE,
};

/// The cluster every task below runs in.
const CLUSTER: &str = "overriderouting";

/// The ONE task definition family every task below is launched from.
const FAMILY: &str = "overrideexit";

/// The single, essential container of that revision — the container every launch below
/// overrides the command of.
const CONTAINER: &str = "work";

/// The image that container starts from. Nothing is fetched from it: what runs is the
/// `command` the launch's override states.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:latest";

/// The status the REVISION's own command ends with: a status no row's override produces and
/// no rule below names, so a task routed by the revision instead of by its override would
/// reach no rule's target at all.
const REVISION_EXIT_CODE: i64 = 3;

/// The stop an ESSENTIAL container's exit earns, from the model's `TaskStopCode` enum
/// (`smithy_query(query="shape", shape="com.amazonaws.ecs#TaskStopCode")` ->
/// `EssentialContainerExited`, `InfrastructureHealth`, `ServiceSchedulerInitiated`,
/// `SpotInterruption`, `TaskFailedToStart`, `TerminationNotice`, `UserInitiated`). Spelled
/// out here rather than imported, so a wrong constant in the implementation cannot make this
/// suite pass.
const ESSENTIAL_CONTAINER_EXITED: &str = "EssentialContainerExited";

/// One row: the program the LAUNCH overrides the container's command with, and the status
/// that program ends with — so the status named by the rule that is to receive this task's
/// `STOPPED` envelope.
struct Row {
    case: &'static str,
    /// The operand the overridden shell runs. The container is live for as long as the
    /// program waits before it ends.
    program: &'static str,
    /// The status that program ends with — a shell reports `0..=255`.
    exit_code: i64,
}

/// The table spans the exit status the override produces and how long the overridden program
/// runs before producing it. Every wait is the container program's own, performed behind the
/// container; nothing here waits on the test's thread outside a poll loop.
const ROWS: &[Row] = &[
    Row {
        case: "an override that runs for a span and then fails",
        program: "sleep 1; exit 7",
        exit_code: 7,
    },
    Row {
        case: "an override that runs for a span and then succeeds",
        program: "sleep 1; exit 0",
        exit_code: 0,
    },
    Row {
        // The largest status a shell reports: `exit` takes its operand modulo 256.
        case: "an override that ends the moment it starts with the largest status a shell reports",
        program: "exit 255",
        exit_code: 255,
    },
];

/// The ARN of the cluster this suite runs its tasks in.
fn cluster_arn() -> String {
    cluster_arn_of(CLUSTER)
}

/// The pattern of a rule scoped to the tasks of ONE cluster that moved into `status`.
fn status_pattern(cluster_arn: &str, status: &str) -> Value {
    json!({
        "source": [EVENT_SOURCE],
        "detail-type": [TASK_STATE_CHANGE],
        "detail": { "clusterArn": [cluster_arn], "lastStatus": [status] },
    })
}

/// Register the ONE revision every task below is launched from: `awsvpc`, Fargate-compatible
/// at the documented smallest task size, with a single essential container whose own command
/// ends with [`REVISION_EXIT_CODE`].
async fn register_revision(router: &MultiServiceRouter, case: &str) {
    let revision_program = format!("exit {REVISION_EXIT_CODE}");
    ok(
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
                "image": IMAGE,
                "essential": true,
                "command": ["sh", "-c", revision_program],
            }],
        }),
        case,
    )
    .await;
}

/// Place ONE task of that revision, overriding its container's command with `program`.
/// Answers the task's ARN.
async fn place_with_override(router: &MultiServiceRouter, program: &str, case: &str) -> String {
    let placed = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": FAMILY,
            "launchType": "FARGATE",
            "count": 1,
            "networkConfiguration": awsvpc_network_configuration(),
            "overrides": {
                "containerOverrides": [{
                    "name": CONTAINER,
                    "command": ["sh", "-c", program],
                }],
            },
        }),
        case,
    )
    .await;
    let tasks = list(&placed, "tasks", case);
    assert_eq!(
        tasks.len(),
        1,
        "case {case:?}: expected RunTask to place one task, got {placed}"
    );
    string(&tasks[0], "taskArn", case)
}

#[tokio::test]
async fn tasks_of_one_revision_are_routed_by_the_exit_status_their_override_produced() {
    let setup = "rules differing only in the exit status they name";
    let router = emulator();
    let cluster_arn = cluster_arn();
    ok(
        &router,
        "CreateCluster",
        json!({ "clusterName": CLUSTER }),
        setup,
    )
    .await;
    register_revision(&router, setup).await;

    // One rule per row, each naming its row's exit status and pointed at its own queue; one
    // rule naming the RUNNING status, which every row's task passes through; and one rule
    // naming the status the REVISION's own command ends with, whose target must stay empty.
    let mut scoped: Vec<String> = Vec::new();
    for row in ROWS {
        let name = format!("override-exit-{}", row.exit_code);
        let (url, queue_arn) = given_queue(&router, row.case, &name).await;
        grant_delivery(&router, row.case, &url, &queue_arn).await;
        given_rule(
            &router,
            row.case,
            &format!("stopped-with-{name}"),
            exit_code_pattern(&cluster_arn, row.exit_code),
            &queue_arn,
        )
        .await;
        scoped.push(url);
    }
    let (running_url, running_arn) = given_queue(&router, setup, "running-moves").await;
    grant_delivery(&router, setup, &running_url, &running_arn).await;
    given_rule(
        &router,
        setup,
        "tasks-that-are-running",
        status_pattern(&cluster_arn, RUNNING),
        &running_arn,
    )
    .await;
    let (revision_url, revision_arn) = given_queue(&router, setup, "revision-exit").await;
    grant_delivery(&router, setup, &revision_url, &revision_arn).await;
    given_rule(
        &router,
        setup,
        "stopped-with-the-revisions-own-status",
        exit_code_pattern(&cluster_arn, REVISION_EXIT_CODE),
        &revision_arn,
    )
    .await;

    // Every row's task is placed before any of them is waited on, so all of them run at once
    // in the one cluster, from the one revision, and the routing is decided by the published
    // envelopes alone.
    let mut task_arns: Vec<String> = Vec::new();
    for row in ROWS {
        task_arns.push(place_with_override(&router, row.program, row.case).await);
    }

    // ONLY the queues are polled here: a client that watches a task through EventBridge makes
    // no further Amazon ECS call. The loop waits for the CONDITION — each scoped queue
    // holding its own task's stop, and the RUNNING rule's queue holding every task's run —
    // and stops the instant it holds.
    let mut delivered: Vec<Vec<Value>> = ROWS.iter().map(|_| Vec::new()).collect();
    let mut running_moves: Vec<Value> = Vec::new();
    let mut revision_moves: Vec<Value> = Vec::new();
    let deadline = Instant::now() + STANDALONE_RUN_POLL_BUDGET;
    loop {
        for (index, url) in scoped.iter().enumerate() {
            let batch = drain(&router, ROWS[index].case, url).await;
            delivered[index].extend(batch);
        }
        running_moves.extend(drain(&router, setup, &running_url).await);
        revision_moves.extend(drain(&router, setup, &revision_url).await);
        let settled = delivered.iter().enumerate().all(|(index, events)| {
            event_in(&events_of(events, &task_arns[index]), STOPPED).is_some()
        }) && task_arns.iter().all(|task_arn| {
            event_in(&events_of(&running_moves, task_arn), RUNNING).is_some()
        });
        if settled || Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let task_arn = &task_arns[index];
        let wanted = row.exit_code;

        // The STOPPED envelope of THIS row's task is on the queue of the rule naming the
        // status its override produced.
        let mine = events_of(&delivered[index], task_arn);
        let stopped = event_in(&mine, STOPPED).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the rule naming exit status {wanted} to receive the \
                 STOPPED event of task {task_arn}, got {:?}",
                delivered[index]
            )
        });
        assert_eq!(
            stopped["source"],
            json!(EVENT_SOURCE),
            "case {case:?}: expected source {EVENT_SOURCE}, got {stopped}"
        );
        assert_eq!(
            stopped["detail-type"],
            json!(TASK_STATE_CHANGE),
            "case {case:?}: expected detail-type {TASK_STATE_CHANGE}, got {stopped}"
        );
        assert_eq!(
            stopped["resources"],
            json!([task_arn.clone()]),
            "case {case:?}: expected the stopped task's ARN alone in resources, got {stopped}"
        );
        assert_eq!(
            exit_codes_of(stopped),
            vec![wanted],
            "case {case:?}: expected the STOPPED event to report exit status {wanted}, got \
             {stopped}"
        );
        assert_eq!(
            stopped["detail"]["stopCode"],
            json!(ESSENTIAL_CONTAINER_EXITED),
            "case {case:?}: an essential container that exited stops the task as \
             {ESSENTIAL_CONTAINER_EXITED}, got {stopped}"
        );

        // Every envelope this rule's target received is about THIS row's task: the sibling
        // rules' tasks are withheld from it.
        for event in &delivered[index] {
            assert_eq!(
                event["detail"]["taskArn"],
                json!(task_arn),
                "case {case:?}: a rule naming exit status {wanted} must receive only the task \
                 whose override ended with it ({task_arn}), got {event}"
            );
        }
        // ... and the sibling rules' targets never saw this row's task.
        for (other, url) in scoped.iter().enumerate() {
            if other == index {
                continue;
            }
            let others = events_of(&delivered[other], task_arn);
            assert!(
                others.is_empty(),
                "case {case:?}: the rule naming exit status {} must not receive the task whose \
                 override ended with {wanted} ({url}), got {others:?}",
                ROWS[other].exit_code
            );
        }

        // What the envelope says about the stop is what the control plane says about it.
        let task = describe_task_in(&router, CLUSTER, task_arn, case).await;
        assert_eq!(
            task["lastStatus"],
            json!(STOPPED),
            "case {case:?}: expected the task to report STOPPED, got {task}"
        );
        assert_eq!(
            exit_codes_of(stopped),
            reported_exit_codes(&task, case),
            "case {case:?}: the event's container exit statuses must be the task's, got \
             {stopped} and {task}"
        );
        assert_eq!(
            stopped["detail"]["stopCode"],
            task["stopCode"].clone(),
            "case {case:?}: the event's stopCode must be the task's, got {stopped} and {task}"
        );
        assert_eq!(
            stopped["detail"]["stoppedReason"],
            task["stoppedReason"].clone(),
            "case {case:?}: the event's stoppedReason must be the task's, got {stopped} and \
             {task}"
        );

        // The RUNNING rule JOINS what the exit-status rules split: it holds this task's run,
        // which reports no exit status — nothing of the container had ended at that instant —
        // and carries a LOWER version than the stop, the counter the task bumps on every
        // change.
        let runs = events_of(&running_moves, task_arn);
        let running = event_in(&runs, RUNNING).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the rule naming {RUNNING} to receive the run of task \
                 {task_arn}, got {runs:?}"
            )
        });
        assert_eq!(
            running["resources"],
            json!([task_arn.clone()]),
            "case {case:?}: expected the running task's ARN alone in resources, got {running}"
        );
        assert!(
            exit_codes_of(running).is_empty(),
            "case {case:?}: a task that is {RUNNING} has produced no exit status, got {running}"
        );
        let (running_version, stopped_version) = (version_of(running), version_of(stopped));
        assert!(
            running_version
                .is_some_and(|earlier| stopped_version.is_some_and(|later| earlier < later)),
            "case {case:?}: expected the {RUNNING} event's version below the {STOPPED} event's, \
             got {running_version:?} and {stopped_version:?} ({running} then {stopped})"
        );
    }

    // Every envelope the RUNNING rule took reports that status and nothing else, and it took
    // one for every task placed.
    for event in &running_moves {
        assert_eq!(
            event["detail"]["lastStatus"],
            json!(RUNNING),
            "case {setup:?}: a rule naming {RUNNING} must receive no other status, got {event}"
        );
    }

    // No row routed by the revision's own command: the rule naming the status that command
    // ends with received nothing, though the stops that would have matched it have been
    // delivered by now.
    assert!(
        revision_moves.is_empty(),
        "case {setup:?}: no task ended with the revision's own exit status \
         {REVISION_EXIT_CODE}, so the rule naming it must receive nothing, got \
         {revision_moves:?}"
    );
}
