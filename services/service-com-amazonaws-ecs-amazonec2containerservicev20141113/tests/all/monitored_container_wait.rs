// SPDX-License-Identifier: CC0-1.0

//! What a wait a container's program names means for a task Amazon ECS MONITORS — one whose
//! definition declares a `healthCheck` — driven end to end over the shared wire harness in
//! [`crate::ecs_wire`], so every value asserted is read back through `DescribeTasks`.
//!
//! RULE under test: **a container of a task that declares a health check is one "the Amazon ECS
//! container agent ... monitors and reports on", so what such a task is read for is the reading
//! that check produces and not the end of its containers' programs: the seconds a wait of those
//! programs names are seconds the containers are UP, for the whole schedule the check's own
//! members describe — a `startPeriod` of up to five minutes and then `retries` executions one
//! `interval` apart — and nothing in that span is reported as a stop. The task goes on reporting
//! `lastStatus` `RUNNING` with no `stopCode`, `stoppedReason` or `stoppedAt` and its containers
//! report no `exitCode`, while `healthStatus` is whatever the probe's exit status made of it.
//! A task that declares NO check is monitored by nobody, so this emulator's own bound on one
//! named wait still applies to it.**
//!
//! Sources: `smithy_query(query="shape",shape="HealthCheck")` for `command` ("An exit code of 0
//! indicates success, and non-zero exit code indicates failure"), `interval` ("You may specify
//! between 5 and 300 seconds"), `timeout`, `retries` ("the number of times to retry a failed
//! health check before the container is considered unhealthy") and `startPeriod` ("The optional
//! grace period to provide containers time to bootstrap before failed health checks count
//! towards the maximum number of retries ... You can specify between 0 and 300 seconds");
//! `smithy_query(query="shape",shape="HealthStatus")` for `HEALTHY`/`UNHEALTHY`/`UNKNOWN` ("there's
//! no container health check defined" is the third); `smithy_query(query="operation",
//! operation="DescribeTasks")` for `Task$lastStatus`, `Task$stopCode`, `Task$stoppedReason` and
//! `Container$exitCode` ("the exit code returned from the container");
//! `smithy_query(query="shape",shape="TaskStopCode")` for `EssentialContainerExited`, the code of
//! a task that "stopped because an essential container exited". POSIX states what the wait means
//! for the program: "the `sleep` utility shall suspend execution for at least the integral number
//! of seconds specified by the `time` operand".
//!
//! The rows differ along what the rule generalises over: the VERDICT the probe produces (a
//! passing one, a failing one believed after its retry, and one the container cannot run at
//! all), whether the check declares a GRACE PERIOD, the FORM the waiting program is written in
//! (a shell program and the argument vector the runtime exec's), HOW LONG the wait names, how
//! many CONTAINERS the task has and whether the one being read is the one declaring the check —
//! plus the BOUNDARY, a task that declares no check at all, whose program of the same shape this
//! emulator's bound on one named wait does end (`state::wait_ceiling` and the reading a container
//! occupying a container instance's capacity takes,
//! `state::hosted_capacity_wait_ceiling`, pinned by [`crate::container_wait_ceiling`] and
//! [`crate::launched_capacity_reservation_series`]).
//!
//! Nothing here is asserted on the wall clock: each reading is waited for as a CONDITION, and the
//! grace period of the first row is longer than the bound the boundary row's wait is held to, so
//! the invariant pass that follows every verdict reads every row well past that bound.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    assert_absent, cluster_with_capacity, container_of, list, ok, present_count, service, string,
};

/// The cluster every task below runs in.
const CLUSTER: &str = "monitoredwaits";

/// The image every container below names. Nothing is fetched from it: what runs is the program
/// the revision states.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// The smallest `HealthCheck$interval` the member publishes ("You may specify between 5 and 300
/// seconds"), so a row's executions are spaced as closely as a request may ask.
const INTERVAL_SECONDS: i64 = 5;

/// `HealthCheck$timeout`, at the smallest the member publishes ("You may specify between 2 and 60
/// seconds").
const TIMEOUT_SECONDS: i64 = 2;

/// `HealthCheck$retries`, at the smallest the member publishes ("You may specify between 1 and 10
/// retries"), so one failing execution is believed as soon as the member allows.
const RETRIES: i64 = 1;

/// The `startPeriod` the grace-period row declares, inside the published range ("You can specify
/// between 0 and 300 seconds").
///
/// It is stated LONGER than the span this emulator holds the boundary row's unmonitored named
/// wait for — the reading a container occupying a container instance's capacity takes of it
/// (`state::hosted_capacity_wait_ceiling`, a third of the seconds named) — so a container that
/// reports the verdict this period suppressed is a container that was still up long after an
/// unmonitored one would have been read past its wait.
const START_PERIOD_SECONDS: i64 = 30;

/// `Container$healthStatus` members this suite names, spelled out rather than imported so a wrong
/// value in the implementation cannot make the suite pass.
const HEALTHY: &str = "HEALTHY";
const UNHEALTHY: &str = "UNHEALTHY";
const UNKNOWN: &str = "UNKNOWN";

/// `Task$lastStatus` members this suite names.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// `Task$stopCode` and `Task$stoppedReason` of a task whose essential container really exited.
const ESSENTIAL_CONTAINER_EXITED: &str = "EssentialContainerExited";
const ESSENTIAL_CONTAINER_EXITED_REASON: &str = "Essential container in task exited";

/// How often a reading is looked for again.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);

/// How long a reading is looked for before the suite gives up on it. Generous: the grace period
/// of the first row, the executions that follow it and every other row's own schedule all have to
/// fall due inside it, and a poll stops the instant its condition holds, so this only turns a
/// failure into a failure rather than a hang.
const POLL_BUDGET: std::time::Duration = std::time::Duration::from_secs(90);

/// How many times an invariant is re-read once every row has produced its verdict.
const LOOKS_FOR_AN_INVARIANT: usize = 4;

/// One `healthCheck` object: the command, the published-minimum spacing and retry count, and the
/// grace period when the row declares one.
fn health_check(command: Value, start_period: Option<i64>) -> Value {
    let mut check = json!({
        "command": command,
        "interval": INTERVAL_SECONDS,
        "timeout": TIMEOUT_SECONDS,
        "retries": RETRIES,
    });
    if let Some(seconds) = start_period {
        check["startPeriod"] = json!(seconds);
    }
    check
}

/// A container definition named `name` running `command`, carrying `health_check` when the row
/// gives it one.
fn container(name: &str, command: Value, health_check: Value) -> Value {
    let mut container = json!({
        "name": name,
        "image": IMAGE,
        // "at least one of 'memory' or 'memoryReservation' must be specified" for a container of
        // a revision this service places.
        "memory": 128,
        "essential": true,
        "command": command,
    });
    if !health_check.is_null() {
        container["healthCheck"] = health_check;
    }
    container
}

/// One row: the containers its revision declares, which of them is read, and the reading that
/// container must reach.
struct Row {
    case: &'static str,
    /// The task-definition family the row registers.
    family: &'static str,
    /// Its `containerDefinitions`.
    containers: Value,
    /// The container whose `healthStatus` the row waits for.
    read: &'static str,
    /// The reading it must reach.
    reaches: &'static str,
    /// The readings the row's OTHER containers must report beside it, by name.
    others: &'static [(&'static str, &'static str)],
    /// `Task$healthStatus`, the task-level projection of its essential containers' readings:
    /// "If all essential containers in the task are reporting as HEALTHY, the task status also
    /// reports as HEALTHY. If any essential containers in the task are reporting as UNHEALTHY or
    /// UNKNOWN, the task status also reports as UNHEALTHY or UNKNOWN".
    task_health: &'static str,
    /// Whether the task is one this emulator ends the wait of: a row declaring NO check anywhere
    /// is monitored by nobody, so its program is read past its wait and its task stops.
    monitored: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // The recorded shape: a long-lived program under a failing probe whose grace period
            // is longer than any bound this emulator puts on one unmonitored wait.
            case: "a failing probe under a grace period, on a program that waits",
            family: "monitoredgrace",
            containers: json!([container(
                "app",
                json!(["sh", "-c", "echo up; sleep 900"]),
                health_check(json!(["CMD-SHELL", "exit 1"]), Some(START_PERIOD_SECONDS)),
            )]),
            read: "app",
            reaches: UNHEALTHY,
            others: &[],
            task_health: UNHEALTHY,
            monitored: true,
        },
        Row {
            // No grace period, and the wait is the whole argument vector the runtime exec's.
            case: "a failing probe with no grace period, the wait as the whole argument vector",
            family: "monitorednograce",
            containers: json!([container(
                "app",
                json!(["sleep", "600"]),
                health_check(json!(["CMD-SHELL", "exit 1"]), None),
            )]),
            read: "app",
            reaches: UNHEALTHY,
            others: &[],
            task_health: UNHEALTHY,
            monitored: true,
        },
        Row {
            // A probe in the `CMD` form, naming a command this container provides no program
            // for: it produces failures like any other, and the container is up for them.
            case: "a probe this container cannot run at all",
            family: "monitorednoprobe",
            containers: json!([container(
                "app",
                json!(["/bin/sh", "-c", "sleep 1200"]),
                health_check(json!(["CMD", "/usr/bin/nothing-here"]), None),
            )]),
            read: "app",
            reaches: UNHEALTHY,
            others: &[],
            task_health: UNHEALTHY,
            monitored: true,
        },
        Row {
            // The container READ is the SIBLING, which declares no check of its own: it reports
            // UNKNOWN for ever, and its own wait is not ended either — the task is monitored,
            // and a sibling read past its wait would have stopped the task as one whose
            // essential container exited.
            case: "a passing probe beside a sibling container that declares none",
            family: "monitoredsibling",
            containers: json!([
                container(
                    "app",
                    json!(["sh", "-c", "sleep 1200"]),
                    health_check(json!(["CMD-SHELL", "exit 0"]), None),
                ),
                container("side", json!(["sleep", "900"]), Value::Null),
            ]),
            read: "side",
            reaches: UNKNOWN,
            // And the container that DOES declare the check passes it, in the same task.
            others: &[("app", HEALTHY)],
            // One essential container reporting HEALTHY and one UNKNOWN: the task reports the
            // reading of the one that is not HEALTHY.
            task_health: UNKNOWN,
            monitored: true,
        },
        Row {
            // The BOUNDARY: a program of the same shape with NO check anywhere in the revision.
            // Nothing monitors this task, so this emulator's bound on one named wait applies and
            // the program is read past it to its own end — the one thing that earns a stop. The
            // wait it names is the one whose bound this suite's own budget can observe: the
            // container occupies a container instance's capacity, so its bound is stated in the
            // periods that capacity is published over
            // (`state::hosted_capacity_wait_ceiling`), which a wait of minutes would put far
            // beyond this suite.
            case: "the same program in a task that declares no check at all",
            family: "unmonitoredwait",
            containers: json!([container("app", json!(["sh", "-c", "sleep 60"]), Value::Null)]),
            read: "app",
            reaches: UNKNOWN,
            others: &[],
            task_health: UNKNOWN,
            monitored: false,
        },
    ]
}

/// Register `row`'s revision and place one task of it, answering the task's ARN.
async fn place(router: &MultiServiceRouter, row: &Row) -> String {
    let case = row.case;
    ok(
        router,
        "RegisterTaskDefinition",
        json!({ "family": row.family, "containerDefinitions": row.containers.clone() }),
        case,
    )
    .await;
    let body = ok(
        router,
        "RunTask",
        json!({ "cluster": CLUSTER, "taskDefinition": row.family }),
        case,
    )
    .await;
    let tasks = list(&body, "tasks", case);
    let task = tasks
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected RunTask to place one task, got {body}"));
    string(task, "taskArn", case)
}

/// One task, as `DescribeTasks` reports it now.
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

/// The `healthStatus` the container `name` of a described task reports, and the empty string for
/// a container that reported none.
fn health_of(task: &Value, name: &str, case: &str) -> String {
    container_of(task, name, case)["healthStatus"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Look again at the described task until `settled` holds of it, answering it as it was then —
/// and failing with the last reading when [`POLL_BUDGET`] runs out.
async fn poll_task(
    router: &MultiServiceRouter,
    task_arn: &str,
    case: &str,
    wanted: &str,
    settled: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = std::time::Instant::now() + POLL_BUDGET;
    loop {
        let task = describe(router, task_arn, case).await;
        if settled(&task) {
            return task;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected {wanted}, got {task}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Everything the rule says of a monitored task while its containers' waits are outstanding:
/// it is up, and nothing about a stop of it or a status its programs have not produced is
/// reported.
fn assert_nothing_stopped(task: &Value, row_case: &str, when: &str) {
    let case = format!("{row_case}, {when}");
    let case = case.as_str();
    assert_eq!(
        string(task, "lastStatus", case),
        RUNNING,
        "case {case:?}: a monitored task whose containers are waiting is up, so it goes on \
         running, got {task}"
    );
    assert_eq!(
        string(task, "desiredStatus", case),
        RUNNING,
        "case {case:?}: expected the task to be wanted {RUNNING}, got {task}"
    );
    for member in ["stopCode", "stoppedReason", "stoppedAt", "stoppingAt"] {
        assert_absent(task, member, case);
    }
    for reported in list(task, "containers", case) {
        assert_eq!(
            present_count(&reported, "exitCode", case),
            None,
            "case {case:?}: no exit status is reported for a program that has not ended, got \
             {reported}"
        );
    }
}

/// RULE: a task that declares a health check is monitored for that check's readings, so the waits
/// its containers' programs name are spent in full and nothing in them is reported as a stop —
/// while an identical program in a task that declares no check is read past its wait.
#[tokio::test]
async fn a_monitored_task_is_up_for_the_waits_its_containers_name() {
    let router = service();
    cluster_with_capacity(&router, CLUSTER, "monitored waits").await;

    // Every row's task is placed FIRST and read afterwards: the runs and the probes happen in
    // parallel in the one emulator, so the suite waits for the longest of them rather than for
    // their sum.
    let rows = rows();
    let mut placed: Vec<(&Row, String)> = Vec::new();
    for row in &rows {
        placed.push((row, place(&router, row).await));
    }

    // 1. Each monitored row reaches the reading its probe decides, with its task still RUNNING:
    //    the first row's verdict is the one its grace period held back, so it cannot be read
    //    before that period — longer than the bound an unmonitored wait is held to — has run
    //    out.
    for (row, task_arn) in &placed {
        if !row.monitored {
            continue;
        }
        let case = row.case;
        let wanted = row.reaches;
        let read = row.read;
        let task = poll_task(
            &router,
            task_arn,
            case,
            &format!("the container {read:?} to report {wanted}"),
            |task| {
                string(task, "lastStatus", case) == RUNNING && health_of(task, read, case) == wanted
            },
        )
        .await;
        assert_eq!(
            health_of(&task, read, case),
            wanted,
            "case {case:?}: expected the container {read:?} to report {wanted}, got {task}"
        );
        assert_nothing_stopped(&task, row.case, "when its probe had spoken");
        for (name, reading) in row.others {
            assert_eq!(
                health_of(&task, name, case),
                *reading,
                "case {case:?}: expected the container {name:?} to report {reading}, got {task}"
            );
        }
    }

    // 2. The BOUNDARY row: nothing monitors that task, so its program was read past the wait
    //    this emulator bounds and the task stopped on the status it ended with — the contrast
    //    that makes the exemption above keyed to the declared check rather than to nothing.
    for (row, task_arn) in &placed {
        if row.monitored {
            continue;
        }
        let case = row.case;
        let task = poll_task(
            &router,
            task_arn,
            case,
            "the unmonitored task to be read past its wait",
            |task| string(task, "lastStatus", case) == STOPPED,
        )
        .await;
        assert_eq!(
            string(&task, "stopCode", case),
            ESSENTIAL_CONTAINER_EXITED,
            "case {case:?}: the task stopped because its essential container exited, got {task}"
        );
        assert_eq!(
            string(&task, "stoppedReason", case),
            ESSENTIAL_CONTAINER_EXITED_REASON,
            "case {case:?}: expected the sentence Amazon ECS words that stop with, got {task}"
        );
    }

    // 3. And every monitored row is STILL up, read after read, now that the grace period of the
    //    first row and the stop of the unmonitored row have both fallen due: a wait any of these
    //    containers had been read past would have ended its program, and its task with it.
    for look in 0..LOOKS_FOR_AN_INVARIANT {
        ::tokio::time::sleep(POLL_INTERVAL).await;
        for (row, task_arn) in &placed {
            if !row.monitored {
                continue;
            }
            let task = describe(&router, task_arn, row.case).await;
            assert_nothing_stopped(&task, row.case, &format!("on a later read (look {look})"));
            // The reading itself is still the probe's, and a sibling that declares no check of
            // its own still reports the value a container with none reports.
            for (name, reading) in std::iter::once(&(row.read, row.reaches)).chain(row.others) {
                assert_eq!(
                    health_of(&task, name, row.case),
                    *reading,
                    "case {:?}: expected the container {name:?} to still report {reading} (look \
                     {look}), got {task}",
                    row.case
                );
            }
        }
    }

    // 4. One last reading of the task-level projection of the same results: a task "reports as
    //    HEALTHY" when all its essential containers do, and UNHEALTHY when any of them is.
    for (row, task_arn) in &placed {
        if !row.monitored {
            continue;
        }
        let case = row.case;
        let task = describe(&router, task_arn, case).await;
        assert_eq!(
            string(&task, "healthStatus", case),
            row.task_health,
            "case {case:?}: the task reports the reading of its essential containers, got {task}"
        );
    }
}
