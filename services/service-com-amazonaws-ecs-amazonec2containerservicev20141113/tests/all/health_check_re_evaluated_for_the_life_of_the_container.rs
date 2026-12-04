// SPDX-License-Identifier: CC0-1.0

//! The container health check a task definition declares is re-evaluated for the WHOLE LIFE of
//! the container, so a container that stops answering its probe stops reporting `HEALTHY`.
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > `HealthCheck$command` is "the command that the container runs to determine if it is healthy
//! > ... An exit code of 0 indicates success, and non-zero exit code indicates failure", and
//! > `interval` is "the time period in seconds between each health check execution" — so the
//! > command is run AGAIN every interval for as long as the container runs, not once. A container
//! > whose command begins exiting non-zero therefore reports `Container$healthStatus` `UNHEALTHY`
//! > ("the container health check has failed") after `retries` consecutive failures
//! > (`HealthCheck$retries`: "the number of times to retry a failed health check before the
//! > container is considered unhealthy"), however long it had been reporting `HEALTHY` before
//! > that; and a container whose command keeps exiting zero keeps reporting `HEALTHY`. The TASK's
//! > own reading follows from its essential containers (`Task$healthStatus`).
//!
//! The rows differ along what the rule generalises over: WHAT about the container stops satisfying
//! the probe (a path it had created is removed, the contents of the file it keeps its state in
//! change to ones the command rejects, a path under a directory it made is removed), WHICH form
//! the command is written in (`CMD-SHELL` and `CMD`, the two forms `HealthCheck$command`
//! documents), and how many consecutive failures the check asks to be believed on (one, two,
//! three). The last row is the rule's other side: a container that goes on satisfying its probe
//! goes on reporting `HEALTHY` and is not stopped, so no row passes by every container eventually
//! being called unhealthy.
//!
//! Nothing here reaches into the state struct: every reading asserted is read back through
//! `DescribeTasks`. Every row is placed up front and then looked at in ROUND ROBIN, so each row's
//! healthy phase is observed while it lasts rather than after the row before it has finished — and
//! every wait is a poll for the CONDITION rather than a span.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{cluster_with_capacity, container_of, list, ok, service, string};

/// The cluster every row's task runs in.
const CLUSTER: &str = "healthreevaluated";

/// The one container every row's revision declares.
const CONTAINER: &str = "app";

/// The `interval` and `timeout` every row's check declares: the smallest each member admits
/// ("You may specify between 5 and 300 seconds", "between 2 and 60 seconds"), so a row's next
/// execution falls due in the least the configuration allows.
const INTERVAL_SECONDS: i64 = 5;
const TIMEOUT_SECONDS: i64 = 2;

/// How long a row's program goes on satisfying its probe before it stops: longer than the span
/// the first execution falls due in, so every row is observed reporting `HEALTHY` before anything
/// about its container changes.
const SATISFIES_FOR_SECONDS: u64 = 8;

/// The two readings a declared check produces, from the `HealthStatus` enum.
const HEALTHY: &str = "HEALTHY";
const UNHEALTHY: &str = "UNHEALTHY";

/// How often a round of looks is taken, and how long the rounds keep going: generous on purpose,
/// since what is under test is WHICH reading each row reaches and not how fast — the rounds stop
/// the instant every row's condition holds.
const POLL_INTERVAL: Duration = Duration::from_millis(200);
const POLL_BUDGET: Duration = Duration::from_secs(100);

/// How many times the row whose probe keeps passing is looked at before its invariant is
/// accepted. Each look is a fresh read through the front door, which materialises whatever the
/// clock owes.
const LOOKS_FOR_AN_INVARIANT: usize = 5;

/// One row: the program its container runs, the probe that reads it, and which reading the rule
/// says that pairing comes to.
struct Row {
    case: &'static str,
    /// The task-definition family, so every row carries a revision of its own.
    family: &'static str,
    /// What the container's program does: satisfy the probe, then stop satisfying it, then stay
    /// up for as long as the row is observed.
    program: String,
    /// The `HealthCheck$command` array.
    command: Value,
    /// `HealthCheck$retries`.
    retries: i64,
    /// Whether this row's container goes on satisfying its probe — the rule's other side.
    keeps_passing: bool,
}

/// The program a row's container runs: what it does at once, what it does once its probe has
/// found it healthy, and then the wait that keeps the container up for as long as the row
/// observes it.
fn program(at_once: &str, then: &str) -> String {
    format!("{at_once}sleep {SATISFIES_FOR_SECONDS}; {then}sleep infinity")
}

/// The rows: every kind of change a container can make that its own probe reads, in both forms
/// the command member documents, at one, two and three retries — and the container that changes
/// nothing.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a path the program removes after its probe has found it",
            family: "reevalpathgone",
            program: program("touch /tmp/healthy; ", "rm -f /tmp/healthy; "),
            command: json!(["CMD-SHELL", "test -f /tmp/healthy"]),
            retries: 2,
            keeps_passing: false,
        },
        Row {
            case: "the same, believed on the first failing execution",
            family: "reevalpathgoneonce",
            program: program("touch /tmp/healthy; ", "rm -f /tmp/healthy; "),
            command: json!(["CMD-SHELL", "test -f /tmp/healthy"]),
            retries: 1,
            keeps_passing: false,
        },
        Row {
            case: "contents the program changes to ones the probe rejects",
            family: "reevalcontents",
            program: program("echo ready > /tmp/state; ", "echo down > /tmp/state; "),
            command: json!(["CMD-SHELL", "test \"$(cat /tmp/state)\" = ready"]),
            retries: 2,
            keeps_passing: false,
        },
        Row {
            case: "a CMD-form probe over a path under a directory the program made",
            family: "reevalcmdform",
            program: program(
                "mkdir -p /var/run/app; touch /var/run/app/ready; ",
                "rm -f /var/run/app/ready; ",
            ),
            command: json!(["CMD", "test", "-f", "/var/run/app/ready"]),
            retries: 3,
            keeps_passing: false,
        },
        Row {
            case: "a path the program never removes",
            family: "reevalpathkept",
            program: program("touch /tmp/healthy; ", ""),
            command: json!(["CMD-SHELL", "test -f /tmp/healthy"]),
            retries: 1,
            keeps_passing: true,
        },
    ]
}

/// Register one revision of the row's family whose container runs its program under its check,
/// and run one task of it, answering the task's ARN.
async fn run_one(router: &MultiServiceRouter, row: &Row) -> String {
    let case = row.case;
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": "public.ecr.aws/amazonlinux/amazonlinux:latest",
                "memory": 128,
                "essential": true,
                "command": ["sh", "-c", row.program],
                "healthCheck": {
                    "command": row.command,
                    "interval": INTERVAL_SECONDS,
                    "timeout": TIMEOUT_SECONDS,
                    "retries": row.retries,
                },
            }],
        }),
        case,
    )
    .await;
    let placed = ok(
        router,
        "RunTask",
        json!({ "cluster": CLUSTER, "taskDefinition": row.family, "count": 1 }),
        case,
    )
    .await;
    let tasks = list(&placed, "tasks", case);
    assert_eq!(
        tasks.len(),
        1,
        "case {case:?}: expected RunTask to place the one task it was asked for, got {placed}"
    );
    string(&tasks[0], "taskArn", case)
}

/// One task as `DescribeTasks` reports it now.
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

/// The reading `DescribeTasks` reports for that task's one container.
fn container_health(task: &Value, case: &str) -> String {
    container_of(task, CONTAINER, case)["healthStatus"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// What one row has been OBSERVED reporting.
#[derive(Debug, Default, Clone)]
struct Observed {
    /// Whether the row was seen reporting `HEALTHY` — the pass the rule says is re-evaluated.
    healthy: bool,
    /// Whether it was seen reporting `UNHEALTHY` AFTER that pass, which is the re-evaluation.
    unhealthy_after_healthy: bool,
}

/// RULE: a container's health check is run again every interval, so a container that stops
/// satisfying its command reports `UNHEALTHY` after `retries` consecutive failures however long it
/// had been `HEALTHY`, and one that goes on satisfying it goes on reporting `HEALTHY`.
#[tokio::test]
async fn a_probe_that_has_passed_is_re_evaluated_for_the_life_of_the_container() {
    let router = service();
    cluster_with_capacity(&router, CLUSTER, "the cluster every row's task runs in").await;

    // Every row's task is placed up front, so their executions fall due together rather than one
    // row's budget after another's.
    let rows = rows();
    let mut placed: Vec<String> = Vec::new();
    for row in &rows {
        placed.push(run_one(&router, row).await);
    }

    // ROUND ROBIN: every row is looked at in every round, so a row's healthy phase is observed
    // while it lasts rather than after the row before it has reached its own verdict.
    let mut observed: Vec<Observed> = rows.iter().map(|_| Observed::default()).collect();
    let mut last: Vec<Value> = rows.iter().map(|_| Value::Null).collect();
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let mut waiting: Vec<&str> = Vec::new();
        for (index, (row, task_arn)) in rows.iter().zip(&placed).enumerate() {
            let task = describe(&router, task_arn, row.case).await;
            let reading = container_health(&task, row.case);
            if reading == HEALTHY {
                observed[index].healthy = true;
            }
            if reading == UNHEALTHY && observed[index].healthy {
                observed[index].unhealthy_after_healthy = true;
            }
            last[index] = task;
            let settled = if row.keeps_passing {
                observed[index].healthy
            } else {
                observed[index].unhealthy_after_healthy
            };
            if !settled {
                waiting.push(row.case);
            }
        }
        if waiting.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "expected every row to reach its reading, still waiting on {waiting:?}; observed \
             {observed:?} over {last:?}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }

    for ((row, seen), task) in rows.iter().zip(&observed).zip(&last) {
        let case = row.case;
        assert!(
            seen.healthy,
            "case {case:?}: expected the container's first execution to pass, got {task}"
        );
        if row.keeps_passing {
            continue;
        }
        assert!(
            seen.unhealthy_after_healthy,
            "case {case:?}: expected the probe to be run again and report UNHEALTHY once the \
             container stopped satisfying it, got {task}"
        );
        assert_eq!(
            container_health(task, case),
            UNHEALTHY,
            "case {case:?}: expected the container to report UNHEALTHY, got {task}"
        );
        // "If any essential containers in the task are reporting as UNHEALTHY ... the task status
        // also reports as UNHEALTHY": the one container of this task is essential.
        assert_eq!(
            task["healthStatus"].as_str(),
            Some(UNHEALTHY),
            "case {case:?}: expected the task to report its essential container's reading, got \
             {task}"
        );
    }

    // And the row whose container goes on satisfying its probe goes on reporting HEALTHY, and
    // nothing stops it: read AFTER every row above has reached its verdict, so this container has
    // had at least as long as they took, and over repeated reads, each of which materialises
    // whatever the clock owes.
    for (row, task_arn) in rows
        .iter()
        .zip(&placed)
        .filter(|(row, _)| row.keeps_passing)
    {
        let case = row.case;
        for look in 0..LOOKS_FOR_AN_INVARIANT {
            let task = describe(&router, task_arn, case).await;
            assert_eq!(
                container_health(&task, case),
                HEALTHY,
                "case {case:?}: expected the container to keep reporting HEALTHY (look {look}), \
                 got {task}"
            );
            assert_eq!(
                task["lastStatus"].as_str(),
                Some("RUNNING"),
                "case {case:?}: expected the task to keep running (look {look}), got {task}"
            );
            ::tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}
