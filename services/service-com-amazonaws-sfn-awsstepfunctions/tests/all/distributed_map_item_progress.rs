// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the PROGRESS a Distributed Map's Map Run reports while it runs,
//! driven over this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`, so what is asserted is what a signed AWS SDK request observes.
//!
//! ONE rule, asserted over a table: **a Map Run counts each of its items under the status
//! that item's own iteration has reached at the instant of the read — PENDING until the
//! run STARTS it, RUNNING from then until its iteration finishes, and succeeded or failed
//! from the instant it finished — and a stop of the execution around it ABORTS exactly the
//! items it had started and not finished, leaving the ones it never started pending.** The
//! same arithmetic answers `itemCounts` and `executionCounts`, over the items and over the
//! child workflow executions that ran them — and a Map Run "starts a child workflow
//! execution for each item" it has reached, so an item still waiting its turn has no
//! execution of its own and a stopped run leaves behind only the children it started.
//!
//! The rows differ along what the rule generalises over: how many items the state fans out
//! over, how many of them its `MaxConcurrency` admits at once (so how many are started and
//! how many are left for later), and how long each item's own iteration takes — a span the
//! item's data names, so the rows differ in it without any row waiting for it.
//!
//! Nothing here asserts on how fast the host runs: an execution's clock is its own, every
//! wait a definition asks for is charged to it rather than slept, and the one wait below
//! is for a CONDITION (the Map Run leaving `RUNNING`) under a generous deadline.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `string`) is the one
//! `state_machine_lifecycle` builds; `tests/all/main.rs` picks this file up, so each is
//! reached through `crate::state_machine_lifecycle`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{create_machine, start_execution, string, Emulator};

/// How often a condition is looked at again, and how long it is waited for at all. The
/// wait is for the CONDITION, so the deadline is generous and a host that gets there
/// quickly spends none of it.
const POLL: Duration = Duration::from_millis(25);
/// See [`POLL`].
const DEADLINE: Duration = Duration::from_secs(120);

/// The span one item's iteration holds the Map Run for, in seconds, for a row whose items
/// are meant to still be running when it reads the counts.
///
/// It is charged to the EXECUTION's clock — "a `Wait` state delays the state machine from
/// continuing for a specified time", and the emulator never sleeps for it — so a row that
/// uses it costs the test nothing and its items are unfinished for as long as the row
/// needs them to be.
const LONG_HOLD: u64 = 600;

/// A state machine whose one state is a DISTRIBUTED `Map` over the items its input
/// carries, admitting `concurrency` of them at a time, each item's iteration waiting the
/// span that item's own data names.
fn definition(concurrency: i64) -> String {
    json!({
        "StartAt": "Fan",
        "States": {
            "Fan": {
                "Type": "Map",
                "ItemsPath": "$.items",
                "MaxConcurrency": concurrency,
                "ItemProcessor": {
                    "ProcessorConfig": { "Mode": "DISTRIBUTED", "ExecutionType": "STANDARD" },
                    "StartAt": "Hold",
                    "States": {
                        "Hold": { "Type": "Wait", "SecondsPath": "$.hold", "Next": "Done" },
                        "Done": { "Type": "Pass", "End": true },
                    },
                },
                "End": true,
            },
        },
    })
    .to_string()
}

/// The execution input of a run over `items` items, each iteration holding for `hold`
/// seconds.
fn input(items: i64, hold: u64) -> String {
    let items: Vec<Value> = (0..items).map(|_| json!({ "hold": hold })).collect();
    json!({ "items": items }).to_string()
}

/// The ARN of the one Map Run `execution_arn` started.
async fn map_run_of(emulator: &Emulator, case: &str, execution_arn: &str) -> String {
    let listed = emulator
        .ok("ListMapRuns", &json!({ "executionArn": execution_arn }))
        .await;
    let runs = listed
        .get("mapRuns")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a mapRuns list in {listed:?}"));
    assert_eq!(
        runs.len(),
        1,
        "case {case:?}: expected the one Map Run the state started, got {runs:?}"
    );
    string(&runs[0], "mapRunArn")
}

async fn describe_map_run(emulator: &Emulator, map_run_arn: &str) -> Value {
    emulator
        .ok("DescribeMapRun", &json!({ "mapRunArn": map_run_arn }))
        .await
}

/// The counts `described` reports under `tally` (`itemCounts` or `executionCounts`), as
/// `(total, pending, running, succeeded, failed, aborted)`.
fn counts(case: &str, described: &Value, tally: &str) -> (i64, i64, i64, i64, i64, i64) {
    let read = |member: &str| {
        described
            .pointer(&format!("/{tally}/{member}"))
            .and_then(Value::as_i64)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a {tally}.{member} in {described:?}")
            })
    };
    (
        read("total"),
        read("pending"),
        read("running"),
        read("succeeded"),
        read("failed"),
        read("aborted"),
    )
}

/// The record of the Map Run `map_run_arn` once it has left `RUNNING`, looked for again
/// until it has or [`DEADLINE`] passes.
async fn settled_map_run(emulator: &Emulator, case: &str, map_run_arn: &str) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = describe_map_run(emulator, map_run_arn).await;
        if described.get("status").and_then(Value::as_str) != Some("RUNNING") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the Map Run to settle, got {described:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The child workflow executions the Map Run `map_run_arn` has started, as
/// `ListExecutions` scoped to that Map Run reports them: `(name, status)` each.
async fn children_of(emulator: &Emulator, case: &str, map_run_arn: &str) -> Vec<(String, String)> {
    let listed = emulator
        .ok("ListExecutions", &json!({ "mapRunArn": map_run_arn }))
        .await;
    let executions = listed
        .get("executions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected an executions list in {listed:?}"));
    executions
        .iter()
        .map(|execution| (string(execution, "name"), string(execution, "status")))
        .collect()
}

/// RULE: while a Map Run is running, its items are counted as RUNNING from the instant
/// their own iteration was started and PENDING before it — so a state that admits fewer
/// iterations at a time than it has items reports exactly that many running and the rest
/// pending.
#[tokio::test]
async fn a_running_map_run_counts_the_items_it_has_started_as_running() {
    let emulator = Emulator::new();

    // (case, items, MaxConcurrency, how many of them the state has started)
    let rows: [(&str, i64, i64, i64); 4] = [
        ("one item at a time out of four", 4, 1, 1),
        ("two at a time out of four", 4, 2, 2),
        ("two at a time out of three", 3, 2, 2),
        ("no limit, so every item at once", 3, 0, 3),
    ];

    for (index, (case, items, concurrency, started)) in rows.into_iter().enumerate() {
        let machine = create_machine(
            &emulator,
            &format!("map-progress-{index}"),
            &definition(concurrency),
        )
        .await;
        let execution =
            start_execution(&emulator, &machine, "only", &input(items, LONG_HOLD)).await;
        let map_run = map_run_of(&emulator, case, &execution).await;
        let described = describe_map_run(&emulator, &map_run).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("RUNNING"),
            "case {case:?}: a Map Run whose items are still holding is RUNNING, got {described:?}"
        );
        for tally in ["itemCounts", "executionCounts"] {
            assert_eq!(
                counts(case, &described, tally),
                (items, items - started, started, 0, 0, 0),
                "case {case:?} / {tally}: expected {started} of {items} started and the rest \
                 pending, got {described:?}"
            );
        }
        // "Step Functions starts a child workflow execution for each item": one per item
        // it has STARTED, so an item still waiting its turn has no execution of its own
        // for a caller to read.
        let children = children_of(&emulator, case, &map_run).await;
        let running: Vec<&(String, String)> = children
            .iter()
            .filter(|(_, status)| status == "RUNNING")
            .collect();
        assert_eq!(
            (
                i64::try_from(children.len()).expect("a small count"),
                i64::try_from(running.len()).expect("a small count")
            ),
            (started, started),
            "case {case:?}: expected the {started} child execution(s) the run started, all \
             RUNNING, got {children:?}"
        );
    }
}

/// RULE, continued: a stop of the execution around a Map Run aborts the items it had
/// STARTED and not finished; the items it never started are left pending, because there
/// was nothing of them begun to abort.
#[tokio::test]
async fn stopping_the_execution_aborts_only_the_items_in_flight() {
    let emulator = Emulator::new();

    // (case, items, MaxConcurrency, how many the stop catches in flight)
    let rows: [(&str, i64, i64, i64); 3] = [
        ("one of four in flight", 4, 1, 1),
        ("two of four in flight", 4, 2, 2),
        ("every item in flight", 2, 0, 2),
    ];

    for (index, (case, items, concurrency, in_flight)) in rows.into_iter().enumerate() {
        let machine = create_machine(
            &emulator,
            &format!("map-stopped-{index}"),
            &definition(concurrency),
        )
        .await;
        let execution =
            start_execution(&emulator, &machine, "only", &input(items, LONG_HOLD)).await;
        let map_run = map_run_of(&emulator, case, &execution).await;

        emulator
            .ok("StopExecution", &json!({ "executionArn": &execution }))
            .await;

        let described = settled_map_run(&emulator, case, &map_run).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("ABORTED"),
            "case {case:?}: a Map Run whose execution was stopped is ABORTED, got {described:?}"
        );
        for tally in ["itemCounts", "executionCounts"] {
            assert_eq!(
                counts(case, &described, tally),
                (items, items - in_flight, 0, 0, 0, in_flight),
                "case {case:?} / {tally}: expected the {in_flight} item(s) in flight aborted and \
                 the rest pending, got {described:?}"
            );
        }
        // And the stop leaves behind only the child executions the run really started,
        // each ABORTED with the run: an item it never began has no execution at all, so
        // nothing reports one that was aborted without ever running.
        let children = children_of(&emulator, case, &map_run).await;
        let aborted: Vec<&(String, String)> = children
            .iter()
            .filter(|(_, status)| status == "ABORTED")
            .collect();
        assert_eq!(
            (
                i64::try_from(children.len()).expect("a small count"),
                i64::try_from(aborted.len()).expect("a small count")
            ),
            (in_flight, in_flight),
            "case {case:?}: expected the {in_flight} child execution(s) in flight, all ABORTED, \
             got {children:?}"
        );
    }
}

/// And the control: a Map Run whose items all finish counts every one of them under the
/// status its iteration reached, with none left pending or running.
#[tokio::test]
async fn a_finished_map_run_counts_every_item_as_its_iteration_ended() {
    let emulator = Emulator::new();

    // (case, items, MaxConcurrency) — each item's iteration holds for no time at all, so
    // every one of them finishes.
    let rows: [(&str, i64, i64); 3] = [
        ("four items, one at a time", 4, 1),
        ("four items, two at a time", 4, 2),
        ("four items with no limit", 4, 0),
    ];

    for (index, (case, items, concurrency)) in rows.into_iter().enumerate() {
        let machine = create_machine(
            &emulator,
            &format!("map-finished-{index}"),
            &definition(concurrency),
        )
        .await;
        let execution = start_execution(&emulator, &machine, "only", &input(items, 0)).await;
        let map_run = map_run_of(&emulator, case, &execution).await;
        let described = settled_map_run(&emulator, case, &map_run).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: expected the Map Run to succeed, got {described:?}"
        );
        for tally in ["itemCounts", "executionCounts"] {
            assert_eq!(
                counts(case, &described, tally),
                (items, 0, 0, items, 0, 0),
                "case {case:?} / {tally}: expected every item succeeded, got {described:?}"
            );
        }
        // One child workflow execution per item, each reporting the outcome its own
        // iteration reached.
        let children = children_of(&emulator, case, &map_run).await;
        let succeeded: Vec<&(String, String)> = children
            .iter()
            .filter(|(_, status)| status == "SUCCEEDED")
            .collect();
        assert_eq!(
            (
                i64::try_from(children.len()).expect("a small count"),
                i64::try_from(succeeded.len()).expect("a small count")
            ),
            (items, items),
            "case {case:?}: expected one SUCCEEDED child per item, got {children:?}"
        );
    }
}
