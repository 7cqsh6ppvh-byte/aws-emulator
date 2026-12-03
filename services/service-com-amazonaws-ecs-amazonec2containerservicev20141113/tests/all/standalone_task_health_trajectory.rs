// SPDX-License-Identifier: CC0-1.0

//! What the result of a container's health check means for a STANDALONE task — one placed by
//! `RunTask`, with no scheduler maintaining it — driven end to end over the shared wire harness
//! in [`crate::ecs_wire`], so every value asserted is read back through `DescribeTasks`.
//!
//! RULE under test: **`Container$healthStatus` is a REPORTED reading of the health-check
//! command's exit status, so it FOLLOWS that status for as long as the container's program is
//! alive — in both directions, as many times as the answer changes — and `Task$healthStatus` is
//! the same reading projected over the task's essential containers. A failed check is reported
//! and nothing more: a standalone task is never stopped for one, so its `lastStatus` stays
//! `RUNNING` with no `stopCode`, `stoppedReason` or `stoppedAt`, and its containers report no
//! `exitCode`, because nothing exited.**
//!
//! Sources: `smithy_query(query="shape",shape="HealthStatus")` for the three readings
//! ("`HEALTHY` — The container health check has passed successfully", "`UNHEALTHY` — The
//! container health check has failed", "`UNKNOWN` — The container health check is being
//! evaluated, there's no container health check defined, or Amazon ECS doesn't have the health
//! status of the container"); `smithy_query(query="shape",shape="HealthCheck")` for `command`
//! ("An exit code of 0 indicates success, and non-zero exit code indicates failure"), `interval`
//! ("You may specify between 5 and 300 seconds"), `timeout`, `retries` ("the number of times to
//! retry a failed health check before the container is considered unhealthy") and `startPeriod`
//! ("if a health check succeeds within the `startPeriod`, then the container is considered
//! healthy and any subsequent failures count toward the maximum number of retries");
//! `smithy_query(query="operation",operation="DescribeTasks")` for `Task$lastStatus`,
//! `Task$stopCode`, `Task$stoppedReason` and `Container$exitCode` ("the exit code returned from
//! the container"). What a SERVICE's scheduler does with an unhealthy task of its own is a
//! different rule, pinned by [`crate::container_health_checks`]; nothing here creates a service.
//!
//! The rows differ along what the rule generalises over: the TRAJECTORY the probe's answer takes
//! (failing first and then passing and failing again, passing first and then failing), the FORM
//! the command is written in (`CMD-SHELL` and `CMD`, the two forms the member documents), how
//! many `retries` a changed answer takes to be believed, and whether the check declares a grace
//! period at all. What makes each reading observable is the container's OWN program: it creates
//! and removes the file its probe asks about, so the answer changes while the program is still
//! there and nothing but that answer has changed.
//!
//! Nothing here sleeps for a span outside a poll loop and nothing is asserted on the wall clock:
//! every reading is waited for as a CONDITION, under a budget generous enough that it only turns
//! a failure into a failure rather than a hang.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    assert_absent, cluster_with_capacity, container_of, list, ok, present_count, service, string,
};

/// The cluster every task below runs in.
const CLUSTER: &str = "healthtrajectory";

/// The image every container below names. Nothing is fetched from it: what runs is the `command`
/// the revision states.
const IMAGE: &str = "public.ecr.aws/amazonlinux/amazonlinux:latest";

/// The container the rows read, and the only container each row's revision declares — essential,
/// so the task's own reading is this container's and a stop of it would be the stop the rule says
/// never happens.
const CONTAINER: &str = "app";

/// The path the probes below ask about, which the container's own program creates and removes.
const MARKER: &str = "/tmp/ok";

/// `HealthCheck$interval`, at the smallest the member publishes ("You may specify between 5 and
/// 300 seconds"), so a changed answer is picked up as soon as a request may ask.
const INTERVAL_SECONDS: i64 = 5;

/// `HealthCheck$timeout`, at the smallest the member publishes ("You may specify between 2 and 60
/// seconds").
const TIMEOUT_SECONDS: i64 = 2;

/// How long each STAGE of a row's program lasts: the span the probe's answer stays what the
/// program last made it, before the program changes it again.
///
/// Stated as two intervals plus one, so a reading stands for several executions of the check
/// before the next stage begins — a reading that arrives late is still read, and a row never
/// depends on how fast the host runs.
const STAGE_SECONDS: i64 = INTERVAL_SECONDS * 2 + 2;

/// The `startPeriod` the row that declares one carries, inside the published range ("You can
/// specify between 0 and 300 seconds") and shorter than one stage: its probe PASSES inside that
/// period, which "ends" the grace, so the failures of its later stage count as the member says.
const GRACE_SECONDS: i64 = INTERVAL_SECONDS;

/// `Container$healthStatus` and `Task$healthStatus` members this suite names, spelled out rather
/// than imported so a wrong value in the implementation cannot make the suite pass.
const HEALTHY: &str = "HEALTHY";
const UNHEALTHY: &str = "UNHEALTHY";

/// `Task$lastStatus`/`Container$lastStatus` members this suite names.
const RUNNING: &str = "RUNNING";

/// How often a poll looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(200);

/// How long a poll keeps looking before it gives up: every stage of every row, each of them
/// several intervals long, has to fall due inside it, and a poll stops the instant its condition
/// holds — so this is a generous deadline rather than a timing assertion.
const POLL_BUDGET: Duration = Duration::from_secs(90);

/// How many times the INVARIANT — that nothing about this task was ever stopped — is looked at
/// again once a row's whole trajectory has been observed. Each look is a fresh read through the
/// front door, which materialises whatever the clock owes.
const LOOKS_FOR_AN_INVARIANT: usize = 4;

/// One row: the program its container runs, the check that probes it, and the readings that
/// program's answer takes the container through, in order.
struct Row {
    case: &'static str,
    /// The task-definition family, so every row carries a revision of its own.
    family: &'static str,
    /// The `sh -c` program the container runs: it changes the probe's answer and then stays up.
    program: String,
    /// The `healthCheck` the container declares.
    check: Value,
    /// The readings the container must be seen to report, in the order the program produces them.
    readings: &'static [&'static str],
}

/// The rows: one trajectory each, written as a program that creates and removes the file its own
/// probe asks about. `rm -f` is what clears the marker, because that option "do[es] not write
/// diagnostic messages ... do[es] not modify the exit status" for a path there is nothing at.
fn rows() -> Vec<Row> {
    vec![
        Row {
            // The recorded shape and the way BACK out of it: the probe fails while the marker is
            // missing, passes once the program creates it, and fails again once the program
            // removes it — with the program alive throughout.
            case: "a probe that fails, then passes, then fails again",
            family: "healthflipdown",
            program: format!(
                "sleep {STAGE_SECONDS}; touch {MARKER}; sleep {STAGE_SECONDS}; rm -f {MARKER}; \
                 sleep infinity"
            ),
            check: health_check(json!(["CMD-SHELL", format!("test -f {MARKER}")]), 1, None),
            readings: &[UNHEALTHY, HEALTHY, UNHEALTHY],
        },
        Row {
            // The other direction, in the other command form, believed only after a second
            // failing execution, and under a grace period its FIRST execution passes inside.
            case: "a CMD-form probe that passes first and then fails, believed after two tries",
            family: "healthflipup",
            program: format!(
                "touch {MARKER}; sleep {STAGE_SECONDS}; rm -f {MARKER}; sleep infinity"
            ),
            check: health_check(
                json!(["CMD", "test", "-f", MARKER]),
                2,
                Some(GRACE_SECONDS),
            ),
            readings: &[HEALTHY, UNHEALTHY],
        },
    ]
}

/// One `healthCheck` object: the command array, the published-minimum spacing and timeout, how
/// many retries a failure takes to be believed, and the grace period when the row declares one.
fn health_check(command: Value, retries: i64, start_period: Option<i64>) -> Value {
    let mut check = json!({
        "command": command,
        "interval": INTERVAL_SECONDS,
        "timeout": TIMEOUT_SECONDS,
        "retries": retries,
    });
    if let Some(seconds) = start_period {
        check["startPeriod"] = json!(seconds);
    }
    check
}

/// Register `row`'s revision and place one task of it, answering the task's ARN.
async fn place(router: &MultiServiceRouter, row: &Row) -> String {
    let case = row.case;
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                // "at least one of 'memory' or 'memoryReservation' must be specified" for a
                // container of a revision this service places.
                "memory": 128,
                "essential": true,
                "command": ["sh", "-c", row.program.clone()],
                "healthCheck": row.check.clone(),
            }],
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

/// The `healthStatus` the read container reports, and the empty string for one that reported
/// none.
fn health_of(task: &Value, case: &str) -> String {
    container_of(task, CONTAINER, case)["healthStatus"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Look again at the described task until `settled` holds of it, answering it as it was then —
/// and failing with the last reading once [`POLL_BUDGET`] has passed.
async fn poll_task(
    router: &MultiServiceRouter,
    task_arn: &str,
    case: &str,
    wanted: &str,
    settled: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let task = describe(router, task_arn, case).await;
        if settled(&task) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted}, got {task}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Everything the rule says is NOT reported of a standalone task whose probe has spoken: the task
/// is up and wanted up, nothing about a stop of it is reported, and no container of it claims an
/// exit status for a program that is still there.
fn assert_nothing_stopped(task: &Value, row_case: &str, when: &str) {
    let case = format!("{row_case}, {when}");
    let case = case.as_str();
    assert_eq!(
        string(task, "lastStatus", case),
        RUNNING,
        "case {case:?}: a standalone task is not stopped for a health-check result, got {task}"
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
            string(&reported, "lastStatus", case),
            RUNNING,
            "case {case:?}: the container's program is still there, so it is still running, got \
             {reported}"
        );
        assert_eq!(
            present_count(&reported, "exitCode", case),
            None,
            "case {case:?}: no exit status is reported for a program that has not ended, got \
             {reported}"
        );
    }
}

/// RULE: a standalone task's `healthStatus` follows its probe's answer in both directions while
/// the container's program is alive, and the task is never stopped for a failed check.
#[tokio::test]
async fn a_standalone_task_reports_every_reading_its_probe_produces_and_is_never_stopped_for_one() {
    let router = service();
    cluster_with_capacity(&router, CLUSTER, "the cluster every row's task runs in").await;

    // Each row is placed and then walked through its OWN trajectory before the next one is
    // placed: the readings a row passes through are transient by design, so a row is watched for
    // them from the moment its task exists rather than after another row's stages have run.
    for row in rows() {
        let case = row.case;
        let task_arn = place(&router, &row).await;
        for (step, wanted) in row.readings.iter().enumerate() {
            let task = poll_task(
                &router,
                &task_arn,
                case,
                &format!("the container to report {wanted} at step {step}"),
                |task| string(task, "lastStatus", case) == RUNNING && health_of(task, case) == *wanted,
            )
            .await;
            assert_eq!(
                health_of(&task, case),
                *wanted,
                "case {case:?}: expected the container to report {wanted} at step {step}, got \
                 {task}"
            );
            // "If all essential containers in the task are reporting as HEALTHY, the task status
            // also reports as HEALTHY. If any essential containers in the task are reporting as
            // UNHEALTHY ... the task status also reports as UNHEALTHY": the one container of this
            // revision is essential, so the task reports exactly what it reports.
            assert_eq!(
                string(&task, "healthStatus", case),
                *wanted,
                "case {case:?}: the task reports the reading of its essential container at step \
                 {step}, got {task}"
            );
            assert_nothing_stopped(&task, case, &format!("at step {step}"));
        }

        // And the task is STILL up, read after read, now that every stage of its program's
        // trajectory has run: an implementation that turned a failing check into a stop would
        // have reported one by here.
        for look in 0..LOOKS_FOR_AN_INVARIANT {
            ::tokio::time::sleep(POLL_INTERVAL).await;
            let task = describe(&router, &task_arn, case).await;
            assert_nothing_stopped(&task, case, &format!("on a later read (look {look})"));
            let last = row.readings.last().copied().unwrap_or_default();
            assert_eq!(
                health_of(&task, case),
                last,
                "case {case:?}: the reading is still the one its probe last produced (look \
                 {look}), got {task}"
            );
        }
    }
}
