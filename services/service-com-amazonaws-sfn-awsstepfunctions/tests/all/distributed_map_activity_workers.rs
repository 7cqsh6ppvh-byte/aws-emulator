// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ACTIVITY WORKERS of a DISTRIBUTED `Map` state: the tasks its
//! child workflow executions schedule, driven over this service's own wire protocol
//! (`awsJson1_0`, `POST /` with `X-Amz-Target: AWSStepFunctions.<Operation>`) through the
//! production `MultiServiceRouter`, so what is asserted is what a signed AWS SDK request
//! observes.
//!
//! ONE rule, asserted over tables: **a `Task` state whose `Resource` names an activity
//! queues its task under that activity whichever execution reached it — a Distributed
//! Map's item runs as a CHILD workflow execution, so the child is what waits at the task,
//! `GetActivityTask` hands that task out like any other, and the worker's reply carries
//! that child to its own outcome, which the Map Run then counts for the item it ran.**
//!
//! So while a child waits, its item is one the run is WORKING on; a reply makes the item
//! succeed or fail as the child did; a stop of the parent aborts the children still
//! waiting and the token one of them held answers nothing (`TaskTimedOut`); and a run
//! whose items are all answered reaches the status they produced and carries the
//! execution around it on past the `Map` state.
//!
//! The rows differ along what the rule generalises over: how many items the state fans out
//! over, how many of them its `MaxConcurrency` admits at once, how many states the
//! processor runs after the one the worker answers, and which reply the worker sends.
//!
//! Nothing here asserts on how fast the host runs: every wait is for a CONDITION (a token
//! being handed out, a Map Run leaving `RUNNING`) under a generous deadline.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `string`) is the one
//! `state_machine_lifecycle` builds and the activity helpers are `activity_tasks`';
//! `tests/all/main.rs` picks this file up, so each is reached through `crate::<module>`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::{task_timed_out_message, TASK_TIMED_OUT};

use crate::activity_tasks::{create_activity, poll};
use crate::state_machine_lifecycle::{
    create_machine, describe_execution, settled_execution, start_execution, string, Emulator,
};

/// How often a condition is looked at again, and how long it is waited for at all. The
/// wait is for the CONDITION, so the deadline is generous and a host that gets there
/// quickly spends none of it.
const POLL: Duration = Duration::from_millis(25);
/// See [`POLL`].
const DEADLINE: Duration = Duration::from_secs(60);

/// The name the workers below poll under, which the service only logs.
const WORKER: &str = "map-item-worker";

/// The bound the processor's `Task` state declares on its task, in seconds: long enough
/// that no row below is answered by the clock instead of by its worker.
const TASK_BOUND_SECONDS: u64 = 600;

/// A state machine whose one state is a DISTRIBUTED `Map` over the items its input
/// carries, admitting `concurrency` of them at a time, each item's own child workflow
/// execution running a `Task` state on `activity_arn` — and, where `then` says so, one
/// more state after it, so the rows differ in how much of the processor the worker's
/// reply has still to drive.
fn definition(activity_arn: &str, concurrency: i64, then: bool) -> String {
    let ship = match then {
        true => json!({
            "Type": "Task",
            "Resource": activity_arn,
            "TimeoutSeconds": TASK_BOUND_SECONDS,
            "Next": "Label",
        }),
        false => json!({
            "Type": "Task",
            "Resource": activity_arn,
            "TimeoutSeconds": TASK_BOUND_SECONDS,
            "End": true,
        }),
    };
    let mut states = json!({ "Ship": ship });
    if then {
        states.as_object_mut().expect("an object").insert(
            "Label".to_string(),
            json!({
                "Type": "Pass",
                "Parameters": { "shipped.$": "$.by" },
                "End": true,
            }),
        );
    }
    json!({
        "StartAt": "Fan",
        "States": {
            "Fan": {
                "Type": "Map",
                "ItemsPath": "$.items",
                "MaxConcurrency": concurrency,
                "ItemProcessor": {
                    "ProcessorConfig": { "Mode": "DISTRIBUTED", "ExecutionType": "STANDARD" },
                    "StartAt": "Ship",
                    "States": states,
                },
                "End": true,
            },
        },
    })
    .to_string()
}

/// The execution input of a run over `items` items, each item a document of its own so a
/// worker can tell which item it was handed.
fn input(items: i64) -> String {
    let items: Vec<Value> = (0..items).map(|id| json!({ "id": id })).collect();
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

/// The `(taskToken, input)` of one task of `activity_arn`, polled for again until a
/// worker is handed one or [`DEADLINE`] passes.
///
/// The wait is for the CONDITION — a task being available — because what queues the task
/// of a later item is the Map Run starting that item, which happens when an earlier one
/// is answered.
async fn handed_a_task(emulator: &Emulator, case: &str, activity_arn: &str) -> (String, Value) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let answer = poll(emulator, activity_arn, Some(WORKER)).await;
        if let Some(token) = answer.get("taskToken").and_then(Value::as_str) {
            let text = answer
                .get("input")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: expected the task's input in {answer:?}"));
            let input: Value = serde_json::from_str(text)
                .unwrap_or_else(|_| panic!("case {case:?}: expected JSON input, got {text:?}"));
            return (token.to_string(), input);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected a task to be handed out, got {answer:?}"
        );
        tokio::time::sleep(POLL).await;
    }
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

/// The Map Run's counts under `tally` once they report `expected`, looked for again until
/// they do or [`DEADLINE`] passes: the item a reply answered is counted from the instant
/// the child's own outcome comes due.
async fn counted_as(
    emulator: &Emulator,
    case: &str,
    map_run_arn: &str,
    tally: &str,
    expected: (i64, i64, i64, i64, i64, i64),
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = describe_map_run(emulator, map_run_arn).await;
        if counts(case, &described, tally) == expected {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?} / {tally}: expected {expected:?}, got {described:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The child workflow executions the Map Run `map_run_arn` has started: `(status, name)`
/// each, sorted so a row can assert the set of outcomes whatever order they finished in.
async fn children_of(emulator: &Emulator, case: &str, map_run_arn: &str) -> Vec<(String, String)> {
    let listed = emulator
        .ok("ListExecutions", &json!({ "mapRunArn": map_run_arn }))
        .await;
    let executions = listed
        .get("executions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected an executions list in {listed:?}"));
    let mut children: Vec<(String, String)> = executions
        .iter()
        .map(|execution| (string(execution, "status"), string(execution, "name")))
        .collect();
    children.sort();
    children
}

/// The statuses of those children alone.
fn statuses(children: &[(String, String)]) -> Vec<String> {
    children.iter().map(|(status, _)| status.clone()).collect()
}

/// RULE: a task an item's CHILD workflow execution scheduled is queued under its activity
/// like any other, so every child the Map Run has started has a task a worker is handed —
/// and while it holds that token the item is one the run is WORKING on.
#[tokio::test]
async fn a_child_executions_activity_task_is_handed_to_a_polling_worker() {
    let emulator = Emulator::new();

    // (case, items, MaxConcurrency, how many items the state has started)
    let rows: [(&str, i64, i64, i64); 4] = [
        ("two items, both admitted at once", 2, 2, 2),
        ("three items, one at a time", 3, 1, 1),
        ("three items, two at a time", 3, 2, 2),
        ("two items with no declared limit", 2, 0, 2),
    ];

    for (index, (case, items, concurrency, started)) in rows.into_iter().enumerate() {
        let activity = create_activity(&emulator, &format!("map-worker-{index}")).await;
        let machine = create_machine(
            &emulator,
            &format!("map-worker-{index}"),
            &definition(&activity, concurrency, false),
        )
        .await;
        let execution = start_execution(&emulator, &machine, "only", &input(items)).await;
        let map_run = map_run_of(&emulator, case, &execution).await;

        // One task per item the run started, each handed out ONCE and carrying the item
        // that child was given.
        let mut handed: Vec<Value> = Vec::new();
        for _ in 0..started {
            let (token, task_input) = handed_a_task(&emulator, case, &activity).await;
            assert!(
                !token.is_empty(),
                "case {case:?}: expected a non-empty taskToken, got {token:?}"
            );
            handed.push(task_input);
        }
        handed.sort_by_key(|item| item.get("id").and_then(Value::as_i64).unwrap_or(-1));
        let expected: Vec<Value> = (0..started).map(|id| json!({ "id": id })).collect();
        assert_eq!(
            handed, expected,
            "case {case:?}: expected the items of the children the run started, got {handed:?}"
        );

        // The run is RUNNING with exactly those items in flight: a child waiting at its
        // task has finished nothing, and an item the run has not started is pending.
        let described = describe_map_run(&emulator, &map_run).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("RUNNING"),
            "case {case:?}: a Map Run whose children hold tasks is RUNNING, got {described:?}"
        );
        for tally in ["itemCounts", "executionCounts"] {
            assert_eq!(
                counts(case, &described, tally),
                (items, items - started, started, 0, 0, 0),
                "case {case:?} / {tally}: expected {started} of {items} running, got {described:?}"
            );
        }
        assert_eq!(
            statuses(&children_of(&emulator, case, &map_run).await),
            vec!["RUNNING".to_string(); usize::try_from(started).expect("a small count")],
            "case {case:?}: expected the children the run started, each RUNNING"
        );
        // And the parent execution is RUNNING too: its `Map` state has no result while
        // its items are being worked on.
        let parent = describe_execution(&emulator, &execution).await;
        assert_eq!(
            parent.get("status").and_then(Value::as_str),
            Some("RUNNING"),
            "case {case:?}: expected the parent execution to be RUNNING, got {parent:?}"
        );
    }
}

/// RULE, continued: the worker's reply is the result of the state that scheduled the
/// task, so it drives that CHILD execution on through the rest of the processor — and the
/// Map Run counts the item it ran, starts the items it had not reached, and carries the
/// execution around it past the `Map` state once they are all done.
#[tokio::test]
async fn a_workers_reply_finishes_the_item_its_child_execution_ran() {
    let emulator = Emulator::new();

    // (case, items, MaxConcurrency, a state after the answered one)
    let rows: [(&str, i64, i64, bool); 3] = [
        ("two items answered together", 2, 2, false),
        ("two items answered one after the other", 2, 1, false),
        ("one item, with a state after the task", 1, 1, true),
    ];

    for (index, (case, items, concurrency, then)) in rows.into_iter().enumerate() {
        let activity = create_activity(&emulator, &format!("map-reply-{index}")).await;
        let machine = create_machine(
            &emulator,
            &format!("map-reply-{index}"),
            &definition(&activity, concurrency, then),
        )
        .await;
        let execution = start_execution(&emulator, &machine, "only", &input(items)).await;
        let map_run = map_run_of(&emulator, case, &execution).await;

        // Each item in turn: its child is handed the task, and the worker answers it.
        // A row whose concurrency admits fewer items than it has proves the next item is
        // STARTED by the run once an earlier one is answered — the poll below is what
        // waits for its task.
        //
        // How many items the run works on at a time: the limit the state declares, and
        // every item at once for the documented default of `0`.
        let at_once = match concurrency {
            0 => items,
            declared => declared,
        };
        for item in 0..items {
            let (token, task_input) = handed_a_task(&emulator, case, &activity).await;
            let by = task_input
                .get("id")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| panic!("case {case:?}: expected the item, got {task_input:?}"));
            emulator
                .ok(
                    "SendTaskSuccess",
                    &json!({
                        "taskToken": token,
                        "output": json!({ "by": by }).to_string(),
                    }),
                )
                .await;
            // The item the reply answered is counted succeeded, with the run working on
            // as many of the items it has left as it admits at once and the rest pending.
            let answered = item + 1;
            let in_flight = at_once.min(items - answered);
            let expected = (
                items,
                items - answered - in_flight,
                in_flight,
                answered,
                0,
                0,
            );
            counted_as(&emulator, case, &map_run, "itemCounts", expected).await;
        }

        // Every item answered: the Map Run reports the status they produced and every
        // child reports the outcome its own processor reached.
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
        let children = children_of(&emulator, case, &map_run).await;
        assert_eq!(
            statuses(&children),
            vec!["SUCCEEDED".to_string(); usize::try_from(items).expect("a small count")],
            "case {case:?}: expected one SUCCEEDED child per item, got {children:?}"
        );

        // And the states after the `Map` state ran: the execution around the run reaches
        // its own outcome, over what the items produced.
        let parent = settled_execution(&emulator, case, &execution).await;
        assert_eq!(
            parent.get("status").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: expected the parent execution to succeed, got {parent:?}"
        );
        let output: Value = serde_json::from_str(&string(&parent, "output"))
            .unwrap_or_else(|_| panic!("case {case:?}: expected a JSON output in {parent:?}"));
        // "The output is a JSON array, where each element is the result of an iteration":
        // one element per item, in item order, carrying what the worker's reply produced
        // through the states after it.
        let expected: Vec<Value> = (0..items)
            .map(|id| match then {
                true => json!({ "shipped": id }),
                false => json!({ "by": id }),
            })
            .collect();
        assert_eq!(
            output,
            Value::Array(expected),
            "case {case:?}: expected the items' own results in item order, got {output:?}"
        );
    }
}

/// RULE, continued: a worker that reports its task FAILED fails the child execution that
/// held it, so the Map Run counts that item failed — and the run's own failure budget is
/// what decides the status it then reaches.
#[tokio::test]
async fn a_reported_failure_fails_the_item_and_is_weighed_against_the_budget() {
    let emulator = Emulator::new();

    // (case, how many failures the run tolerates, the status it reaches)
    let rows: [(&str, i64, &str); 2] = [
        ("one failure, tolerated", 1, "SUCCEEDED"),
        ("one failure, tolerated by nothing", 0, "FAILED"),
    ];

    for (index, (case, tolerated, status)) in rows.into_iter().enumerate() {
        let activity = create_activity(&emulator, &format!("map-failed-{index}")).await;
        // Two items, both admitted at once: one worker answers with a result and the
        // other reports a failure, so the run counts one of each.
        let mut definition: Value = serde_json::from_str(&definition(&activity, 2, false))
            .expect("the definition is JSON");
        definition
            .pointer_mut("/States/Fan")
            .and_then(Value::as_object_mut)
            .expect("the Map state")
            .insert("ToleratedFailureCount".to_string(), json!(tolerated));
        let machine = create_machine(
            &emulator,
            &format!("map-failed-{index}"),
            &definition.to_string(),
        )
        .await;
        let execution = start_execution(&emulator, &machine, "only", &input(2)).await;
        let map_run = map_run_of(&emulator, case, &execution).await;

        let (first, _) = handed_a_task(&emulator, case, &activity).await;
        let (second, _) = handed_a_task(&emulator, case, &activity).await;
        emulator
            .ok(
                "SendTaskSuccess",
                &json!({ "taskToken": first, "output": r#"{"ok":true}"# }),
            )
            .await;
        emulator
            .ok(
                "SendTaskFailure",
                &json!({
                    "taskToken": second,
                    "error": "WorkerBroke",
                    "cause": "the worker reported this item failed",
                }),
            )
            .await;

        let described = settled_map_run(&emulator, case, &map_run).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some(status),
            "case {case:?}: expected the Map Run to be {status}, got {described:?}"
        );
        assert_eq!(
            counts(case, &described, "itemCounts"),
            (2, 0, 0, 1, 1, 0),
            "case {case:?}: expected one item succeeded and one failed, got {described:?}"
        );
        let children = children_of(&emulator, case, &map_run).await;
        assert_eq!(
            statuses(&children),
            vec!["FAILED".to_string(), "SUCCEEDED".to_string()],
            "case {case:?}: expected one FAILED and one SUCCEEDED child, got {children:?}"
        );
    }
}

/// RULE, continued: a stop of the parent aborts the children still waiting at their
/// tasks, leaving the items an earlier reply already finished counted as they were — and
/// the token such a child's worker still holds answers nothing, because the task it names
/// has been closed.
#[tokio::test]
async fn stopping_the_parent_aborts_the_waiting_children_and_closes_their_tokens() {
    let emulator = Emulator::new();

    // (case, items, MaxConcurrency, how many of the started items a worker answers)
    let rows: [(&str, i64, i64, i64); 3] = [
        ("two in flight, one answered", 2, 2, 1),
        ("two in flight, neither answered", 2, 2, 0),
        ("three items, one in flight, none answered", 3, 1, 0),
    ];

    for (index, (case, items, concurrency, answered)) in rows.into_iter().enumerate() {
        let activity = create_activity(&emulator, &format!("map-stopped-{index}")).await;
        let machine = create_machine(
            &emulator,
            &format!("map-stopped-{index}"),
            &definition(&activity, concurrency, false),
        )
        .await;
        let execution = start_execution(&emulator, &machine, "only", &input(items)).await;
        let map_run = map_run_of(&emulator, case, &execution).await;

        let started = concurrency.max(1).min(items);
        let mut tokens: Vec<String> = Vec::new();
        for _ in 0..started {
            let (token, _) = handed_a_task(&emulator, case, &activity).await;
            tokens.push(token);
        }
        // The replies the workers DID send, each counted before the stop.
        for (item, token) in tokens.iter().take(usize::try_from(answered).unwrap()).enumerate() {
            emulator
                .ok(
                    "SendTaskSuccess",
                    &json!({ "taskToken": token, "output": r#"{"ok":true}"# }),
                )
                .await;
            let item = i64::try_from(item).expect("a small count");
            counted_as(
                &emulator,
                case,
                &map_run,
                "itemCounts",
                (items, items - started, started - item - 1, item + 1, 0, 0),
            )
            .await;
        }

        emulator
            .ok("StopExecution", &json!({ "executionArn": &execution }))
            .await;

        // The run is ABORTED, with exactly the items that were still in flight aborted:
        // the ones a reply finished keep what they reached, and the items the run never
        // started are left pending.
        let in_flight = started - answered;
        let described = settled_map_run(&emulator, case, &map_run).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("ABORTED"),
            "case {case:?}: a Map Run whose execution was stopped is ABORTED, got {described:?}"
        );
        for tally in ["itemCounts", "executionCounts"] {
            assert_eq!(
                counts(case, &described, tally),
                (items, items - started, 0, answered, 0, in_flight),
                "case {case:?} / {tally}: expected the {in_flight} item(s) in flight aborted, got \
                 {described:?}"
            );
        }
        let children = children_of(&emulator, case, &map_run).await;
        let mut expected = vec!["ABORTED".to_string(); usize::try_from(in_flight).unwrap()];
        expected.extend(vec!["SUCCEEDED".to_string(); usize::try_from(answered).unwrap()]);
        assert_eq!(
            statuses(&children),
            expected,
            "case {case:?}: expected the children in flight ABORTED, got {children:?}"
        );

        // And the token a worker still holds names a task that has been closed: the one
        // refusal every `SendTask*` answers such a token with, quoting the activity the
        // task was handed out by.
        for token in tokens.iter().skip(usize::try_from(answered).unwrap()) {
            let (status, body) = emulator
                .call(
                    "SendTaskSuccess",
                    &json!({ "taskToken": token, "output": r#"{"late":true}"# }),
                )
                .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected the late reply to be refused, got {body:?}"
            );
            assert_eq!(
                crate::state_machine_lifecycle::error_code(&body),
                "TaskTimedOut",
                "case {case:?}: expected TaskTimedOut, got {body:?}"
            );
            let message = body
                .get("message")
                .or_else(|| body.get("Message"))
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: expected a message in {body:?}"));
            assert_eq!(
                message,
                task_timed_out_message(token),
                "case {case:?}: expected the refusal to quote the activity the task belonged to, \
                 got {message:?}"
            );
            assert!(
                message.starts_with(&format!("{TASK_TIMED_OUT}: '")) && message.ends_with('\''),
                "case {case:?}: expected the condition and the quoted task, got {message:?}"
            );
            assert!(
                message.contains(":activity:"),
                "case {case:?}: expected the activity the task was handed out by, got {message:?}"
            );
        }
    }
}
