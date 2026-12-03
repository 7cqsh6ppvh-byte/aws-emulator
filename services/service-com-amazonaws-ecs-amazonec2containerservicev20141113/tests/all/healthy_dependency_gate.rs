// SPDX-License-Identifier: CC0-1.0

//! The START ORDERING a `dependsOn` condition of `HEALTHY` imposes, driven end to end over the
//! shared wire harness in [`crate::ecs_wire`], so every value asserted is read back through
//! `DescribeTasks`.
//!
//! RULE under test: **a container whose `dependsOn` names a condition of `HEALTHY` is permitted
//! to start only once the container it names has PASSED its health check, so its start lags that
//! container's by however long that container's own program takes to make the probe pass —
//! whatever span that is, because Amazon ECS monitors such a task and the probe's answer is what
//! the gate waits for. A condition of `START` asks nothing of the check ("validates that a
//! dependent container is started"), so an otherwise identical revision holds the dependent for
//! nothing at all.**
//!
//! Sources: `smithy_query(query="shape",shape="ContainerDependency")` for `containerName` and
//! `condition`, and `smithy_query(query="shape",shape="ContainerCondition")` for the four values
//! and their docs — `HEALTHY` "validates that the dependent container passes its Docker health
//! check before permitting other containers to start. This requires that the dependent container
//! has health checks configured", `START` "validates that a dependent container is started before
//! permitting other containers to start"; `smithy_query(query="shape",shape="HealthCheck")` for
//! `command` ("An exit code of 0 indicates success"), `interval` ("You may specify between 5 and
//! 300 seconds"), `timeout` and `retries`; `smithy_query(query="operation",
//! operation="DescribeTasks")` for `Container$lastStatus`, `Container$healthStatus` and
//! `Container$exitCode` ("the exit code returned from the container"). POSIX states what the
//! gate's own wait means for its program: "the `sleep` utility shall suspend execution for at
//! least the integral number of seconds specified by the `time` operand".
//!
//! The rows differ along what the rule generalises over: the CONDITION the dependent carries
//! (`HEALTHY`, `START`) and WHEN the gate's own program makes the probe pass (only after a wait
//! of its own, or at once). The wait of the first row is stated LONGER than the span this
//! emulator holds one wait of an unmonitored container for (`state::wait_ceiling`, pinned by
//! [`crate::container_wait_ceiling`]), because a gate whose readiness wait were cut short would
//! open early and the ordering the condition promises would be unobservable — which is exactly
//! what a target that treats `HEALTHY` as `START` looks like.
//!
//! How the ordering is observed: the gate stamps a shared volume with the instant it started, and
//! the dependent — whose program runs only once the gate let it — measures the span between that
//! stamp and its own reading of the clock and EXITS with it, so the hold is a value the task's
//! own containers computed and `DescribeTasks` reports. Nothing here sleeps for a span outside a
//! poll loop and nothing is read off the host's clock: the only tight limit is the floor the
//! first row's own readiness wait establishes, and every other limit is generous.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    cluster_with_capacity, container_of, list, ok, poll_until, present_count, service, string,
};

/// The cluster every task below runs in.
const CLUSTER: &str = "healthygates";

/// The image every container below names. Nothing is fetched from it: what runs is the `command`
/// the revision states.
const IMAGE: &str = "public.ecr.aws/amazonlinux/amazonlinux:latest";

/// The container that is WAITED on, and the one that waits.
const GATE: &str = "db";
const DEPENDENT: &str = "app";

/// How long the gate of the first rows spends before it writes the file its health check looks
/// for, in seconds.
///
/// Stated longer than the span this emulator holds ONE wait of an unmonitored container for, so a
/// gate whose wait was collapsed could not have become healthy this late and the floor below would
/// catch it. It is the one tight limit of this suite, and only as a FLOOR: the dependent's
/// measured hold can only be longer, never shorter, however slow the host is.
const READY_SECONDS: i64 = 12;

/// `Container$lastStatus` members this suite names, spelled out rather than imported so a wrong
/// value in the implementation cannot make the suite pass.
const PENDING: &str = "PENDING";
const RUNNING: &str = "RUNNING";

/// `Container$healthStatus` member this suite names.
const HEALTHY: &str = "HEALTHY";

/// The `ContainerCondition` values the rows carry: the one that waits for the check's answer and
/// the one that asks nothing of it.
const HEALTHY_CONDITION: &str = "HEALTHY";
const START_CONDITION: &str = "START";

/// How many times the INVARIANT of the waiting row is looked at again, each look a fresh read
/// through the front door, which materialises whatever the clock owes.
const LOOKS_FOR_AN_INVARIANT: usize = 4;

/// How long one of those looks waits before the next.
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// One row: the condition the dependent waits under, when the gate's probe starts passing, and
/// what the dependent's own measurement of its hold must come to.
struct Row {
    case: &'static str,
    /// The task-definition family, so every row carries a revision of its own.
    family: &'static str,
    /// `ContainerDependency$condition`.
    condition: &'static str,
    /// Whether the gate's program waits [`READY_SECONDS`] before it makes the probe pass.
    gate_waits: bool,
    /// The fewest seconds the dependent's own measurement may come to.
    floor: i64,
    /// The most it may come to, for a row whose condition holds the dependent for nothing or only
    /// until the first execution of the check has run.
    ceiling: Option<i64>,
}

/// The rows: the two conditions over the same gate, and the same condition over a gate that is
/// ready at once.
const ROWS: &[Row] = &[
    Row {
        // The subject: the gate becomes healthy only after its own readiness wait, so a HEALTHY
        // condition cannot have let the dependent start before that wait was over.
        case: "a HEALTHY condition on a gate that becomes healthy only after its own wait",
        family: "healthygatewaits",
        condition: HEALTHY_CONDITION,
        gate_waits: true,
        floor: READY_SECONDS,
        ceiling: None,
    },
    Row {
        // The CONTROL, built identically but for the condition: START asks nothing of the check,
        // so the dependent is held for nothing and its measurement cannot reach the floor above.
        case: "the identically built revision whose condition is START",
        family: "healthygatestart",
        condition: START_CONDITION,
        gate_waits: true,
        floor: 0,
        ceiling: Some(READY_SECONDS),
    },
    Row {
        // The same condition over a gate that makes its probe pass at once: what the gate holds
        // the dependent for is the ANSWER, so a gate that is ready from the start holds it only
        // until the first execution of its check has run.
        case: "a HEALTHY condition on a gate that is healthy at once",
        family: "healthygateready",
        condition: HEALTHY_CONDITION,
        gate_waits: false,
        floor: 0,
        ceiling: Some(READY_SECONDS),
    },
];

/// The gate's program: it stamps the shared volume with the instant it started, makes its probe
/// pass — after its own wait, for a row whose gate waits — and then stays up, so nothing it does
/// ends the task.
fn gate_program(gate_waits: bool) -> String {
    let ready = if gate_waits {
        format!("sleep {READY_SECONDS}; touch /shared/ready; ")
    } else {
        "touch /shared/ready; ".to_string()
    };
    format!("date +%s > /shared/at; {ready}sleep infinity")
}

/// The dependent's program: it waits for the stamp to BE there rather than for a span of its own,
/// then measures the span between that stamp and its own reading of the clock and exits with it —
/// so the hold its condition put on it is what its container reports.
const DEPENDENT_PROGRAM: &str = "while test ! -f /shared/at; do sleep 1; done; \
                                 now=$(date +%s); at=$(cat /shared/at); exit $((now - at))";

/// Register `row`'s revision and place one task of it, answering the task's ARN.
async fn place(router: &MultiServiceRouter, row: &Row) -> String {
    let case = row.case;
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "volumes": [{ "name": "shared", "host": {} }],
            "containerDefinitions": [
                {
                    "name": GATE,
                    "image": IMAGE,
                    // "at least one of 'memory' or 'memoryReservation' must be specified" for a
                    // container of a revision this service places.
                    "memory": 128,
                    // Essential, and it never exits: the task is there for as long as the row
                    // reads it, so the dependent's own exit is not what ends the reading.
                    "essential": true,
                    "command": ["sh", "-c", gate_program(row.gate_waits)],
                    "mountPoints": [{ "sourceVolume": "shared", "containerPath": "/shared" }],
                    // The check runs INSIDE the gate, so it asks about the file that container's
                    // own program writes. Spaced and timed at the smallest the members publish,
                    // and believed on one failing execution.
                    "healthCheck": {
                        "command": ["CMD-SHELL", "test -f /shared/ready"],
                        "interval": 5,
                        "timeout": 2,
                        "retries": 1,
                    },
                },
                {
                    "name": DEPENDENT,
                    "image": IMAGE,
                    "memory": 128,
                    // NOT essential: its exit reports the hold it measured and must not stop the
                    // task, so the gate's own reading is still readable afterwards.
                    "essential": false,
                    "command": ["sh", "-c", DEPENDENT_PROGRAM],
                    "mountPoints": [{ "sourceVolume": "shared", "containerPath": "/shared" }],
                    "dependsOn": [{ "containerName": GATE, "condition": row.condition }],
                },
            ],
        }),
        case,
    )
    .await;
    let run = ok(
        router,
        "RunTask",
        json!({ "cluster": CLUSTER, "taskDefinition": row.family, "count": 1 }),
        case,
    )
    .await;
    let tasks = list(&run, "tasks", case);
    assert_eq!(
        tasks.len(),
        1,
        "case {case:?}: RunTask must place the one task it was asked for, got {run}"
    );
    string(&tasks[0], "taskArn", case)
}

/// The task as `DescribeTasks` reports it now.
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
        .unwrap_or_else(|| panic!("case {case:?}: expected the task {task_arn} back, got {body}"))
}

/// The `lastStatus` of the container `name` in a described task.
fn status_of(task: &Value, name: &str, case: &str) -> String {
    container_of(task, name, case)["lastStatus"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The `healthStatus` of the container `name`, and the empty string for one that reported none.
fn health_of(task: &Value, name: &str, case: &str) -> String {
    container_of(task, name, case)["healthStatus"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The `exitCode` the dependent reported, and `None` while its program has not ended.
fn measured_hold(task: &Value, case: &str) -> Option<i64> {
    present_count(&container_of(task, DEPENDENT, case), "exitCode", case)
}

/// RULE: a `HEALTHY` condition holds the dependent until the gate's own check has PASSED — so its
/// start lags the gate by however long the gate's program takes to make it pass — while a `START`
/// condition over the same gate holds it for nothing.
#[tokio::test]
async fn a_healthy_condition_holds_the_dependent_until_the_gate_s_probe_passes() {
    let router = service();
    cluster_with_capacity(&router, CLUSTER, "gated starts").await;

    // Every row's task is placed first and read afterwards: the gates' waits and the probes run
    // in parallel in the one emulator, so the suite waits for the longest of them rather than for
    // their sum.
    let mut placed: Vec<(&Row, String)> = Vec::new();
    for row in ROWS {
        placed.push((row, place(&router, row).await));
    }

    // 1. While the gate of the subject row has not passed its check, the dependent has not
    //    started: the gate itself is running, so what holds the dependent is the CONDITION and
    //    not the gate.
    let (subject, subject_arn) = placed
        .iter()
        .find(|(row, _)| row.condition == HEALTHY_CONDITION && row.gate_waits)
        .map(|(row, arn)| (*row, arn.clone()))
        .expect("the rows carry the waiting HEALTHY subject");
    let case = subject.case;
    let running = poll_until(
        case,
        "the gate itself to be running",
        || describe(&router, &subject_arn, case),
        |task| status_of(task, GATE, case) == RUNNING,
    )
    .await;
    assert_eq!(
        status_of(&running, DEPENDENT, case),
        PENDING,
        "case {case:?}: a container waiting on a HEALTHY condition does not start with its task, \
         got {running}"
    );
    for look in 0..LOOKS_FOR_AN_INVARIANT {
        ::tokio::time::sleep(LOOK_INTERVAL).await;
        let task = describe(&router, &subject_arn, case).await;
        if health_of(&task, GATE, case) == HEALTHY {
            // The gate's own wait is over and the condition is met: the hold is measured below.
            break;
        }
        assert_eq!(
            status_of(&task, DEPENDENT, case),
            PENDING,
            "case {case:?}: the gate has not passed its check, so the dependent has still not \
             started (look {look}), got {task}"
        );
        assert_eq!(
            measured_hold(&task, case),
            None,
            "case {case:?}: a container that never started reports no exit status (look {look}), \
             got {task}"
        );
    }

    // 2. Each row's dependent then reports the hold it measured, and what that hold comes to is
    //    the condition's: at least the gate's own readiness wait where the condition waits for the
    //    check, and less than it where the condition asks nothing of the check or the check was
    //    already passing.
    for (row, task_arn) in &placed {
        let case = row.case;
        let task = poll_until(
            case,
            "the dependent to start and report the hold it measured",
            || describe(&router, task_arn, case),
            |task| measured_hold(task, case).is_some(),
        )
        .await;
        let measured = measured_hold(&task, case).unwrap_or_default();
        assert!(
            measured >= row.floor,
            "case {case:?}: expected the measured hold to be at least {} seconds, got {measured} \
             in {task}",
            row.floor
        );
        if let Some(ceiling) = row.ceiling {
            assert!(
                measured < ceiling,
                "case {case:?}: expected the measured hold to be under {ceiling} seconds, got \
                 {measured} in {task}"
            );
        }
        if row.condition == HEALTHY_CONDITION {
            assert_eq!(
                health_of(&task, GATE, case),
                HEALTHY,
                "case {case:?}: the gate opens on the gate's own HEALTHY reading, got {task}"
            );
        }
    }
}
