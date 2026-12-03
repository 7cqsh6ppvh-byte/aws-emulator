// SPDX-License-Identifier: CC0-1.0

//! How an execution standing at `pausedByFailedStep` ENDS: the operator's call is what
//! ends it, and each exit ends it as that exit's own outcome.
//!
//! The rule under test, asserted over a SET of inputs rather than one recorded case: a
//! paused execution has not ended — it carries no `endTime` and still holds its plan — so
//! the exit the operator takes decides the state it ends in. `CancelPlanExecution` ends it
//! `canceled`, stopping every step it had still to get through while the step that failed
//! keeps the outcome of its own; taking the failed step out of the way with
//! `UpdatePlanExecutionStep(skip)` lets the workflow run on, and a workflow that runs out
//! of steps with one of them skipped ends `completedWithExceptions`. Either way the ending
//! stamps an `endTime`, releases the plan, and moves which `ListPlanExecutions(state=...)`
//! selection reports the execution.
//!
//! The rows differ along what the rule generalises over: how many approval gates the
//! workflow runs, where in that list the gate nobody decides sits (so how many finished
//! steps and how many unreached ones the ending has to account for), and the length of the
//! window that closed, across `ExecutionApprovalConfiguration$timeoutMinutes`' published
//! range.
//!
//! Every case drives the emulator through the same `MultiServiceRouter::dispatch` the
//! router serves on a socket, so what these tests observe is what an SDK observes:
//! `awsJson1_0`, `POST /`, `X-Amz-Target: ArcRegionSwitch.<Operation>`.

use serde_json::{json, Value};

use crate::switch_support::{
    event_types, events_of, get_execution, listed_in_state, paused_on_an_undecided_gate,
    poll_until_state, start_execution, step_statuses, update_step, Emulator,
};

/// The Region every plan below covers beside the one it is executed in.
const TARGET_REGION: &str = "us-west-2";

/// One row of the operator-exit table: the gates the workflow runs, in order, with the
/// window each one's execution block configures, and which of them the case lets close
/// undecided (every gate before it is approved).
struct Row {
    case: &'static str,
    /// `(step name, timeoutMinutes)`, from `ExecutionApprovalConfiguration$timeoutMinutes`
    /// (`@range(min: 1)`, `@default: 60`).
    gates: &'static [(&'static str, u32)],
    /// The position of the gate nobody decides.
    undecided: usize,
}

/// The rows the cancel exit is asserted on: the failed gate first, in the middle, and as
/// the only step, so the ending has steps before it, steps behind it, and neither.
const CANCEL_ROWS: &[Row] = &[
    Row {
        case: "the only step, at the shortest window the member allows",
        gates: &[("OnlyGate", 1)],
        undecided: 0,
    },
    Row {
        case: "the first of two steps, with one behind it the clock never reached",
        gates: &[("FirstGate", 1), ("SecondGate", 60)],
        undecided: 0,
    },
    Row {
        case: "the middle of three steps, behind an approved gate",
        gates: &[("Approved", 60), ("Undecided", 1), ("Trailing", 1_440)],
        undecided: 1,
    },
];

/// The rows the skip exit is asserted on: the failed gate is the LAST step of the workflow
/// in each, so the skip runs the workflow out of steps, with a different number of gates
/// approved before it.
const SKIP_ROWS: &[Row] = &[
    Row {
        case: "the only step, at the shortest window the member allows",
        gates: &[("OnlyGate", 1)],
        undecided: 0,
    },
    Row {
        case: "the last of two steps, behind an approved gate",
        gates: &[("Approved", 60), ("Undecided", 1)],
        undecided: 1,
    },
    Row {
        case: "the last of three steps, at a day-long window",
        gates: &[("First", 60), ("Second", 60), ("Undecided", 1_440)],
        undecided: 2,
    },
];

/// Call `CancelPlanExecution` with the comment an operator ending a switch gives.
async fn cancel(emulator: &Emulator, plan_arn: &str, execution_id: &str) -> (u16, Value) {
    emulator
        .call(
            "CancelPlanExecution",
            &json!({
                "planArn": plan_arn,
                "executionId": execution_id,
                "comment": "the operator ended the switch",
            }),
        )
        .await
}

/// Assert that `paused` is an execution that has NOT ended: the premise every row's exit is
/// read against.
fn assert_not_ended(case: &str, paused: &Value) {
    assert_eq!(
        paused["executionState"],
        json!("pausedByFailedStep"),
        "case {case:?}: expected the execution paused on its failed step, got {}",
        paused["executionState"]
    );
    assert!(
        paused.get("endTime").is_none_or(Value::is_null),
        "case {case:?}: an execution that has not ended reports no endTime, got {}",
        paused["endTime"]
    );
}

/// Assert that `ended` is reported by the `state` selection and by no longer by the paused
/// one, and that the plan it held is free to run again.
async fn assert_ended_as(
    emulator: &Emulator,
    case: &str,
    plan_arn: &str,
    execution_id: &str,
    state: &str,
) {
    let ended = get_execution(emulator, case, plan_arn, execution_id).await;
    assert_eq!(
        ended["executionState"],
        json!(state),
        "case {case:?}: expected the execution ended as {state}, got {}",
        ended["executionState"]
    );
    assert!(
        ended.get("endTime").is_some_and(|end| !end.is_null()),
        "case {case:?}: an execution that has ended reports an endTime, got {ended}"
    );

    let selected = listed_in_state(emulator, case, plan_arn, state).await;
    assert_eq!(
        selected,
        vec![execution_id.to_string()],
        "case {case:?}: expected the ended execution listed under {state}, got {selected:?}"
    );
    let was_listed = listed_in_state(emulator, case, plan_arn, "pausedByFailedStep").await;
    assert!(
        was_listed.is_empty(),
        "case {case:?}: the execution no longer stands on its failed step, got {was_listed:?}"
    );

    // An ended execution holds its plan no longer, whichever way it ended: the plan runs
    // again, and the run it starts is one of its own.
    let next = start_execution(emulator, case, plan_arn, TARGET_REGION).await;
    assert_ne!(
        next, execution_id,
        "case {case:?}: the plan's next execution should be a new one, got {execution_id:?} back"
    );
}

/// The operator's cancel ends a paused execution as `canceled`, stopping every step it had
/// still to get through while the step that failed keeps the outcome of its own.
#[tokio::test]
async fn canceling_a_paused_execution_ends_it_as_canceled() {
    for (index, row) in CANCEL_ROWS.iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let (plan_arn, execution_id, paused) = paused_on_an_undecided_gate(
            &emulator,
            case,
            &format!("cancel-{index}"),
            row.gates,
            row.undecided,
            TARGET_REGION,
        )
        .await;
        assert_not_ended(case, &paused);

        let (status, body) = cancel(&emulator, &plan_arn, &execution_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CancelPlanExecution on a paused execution expected 200, got {status} \
             with {body}"
        );

        // A step that reached an outcome of its own keeps it — the gate that failed, and
        // the gates that were approved; every step the workflow had still to get through is
        // stopped from outside itself.
        let expected: Vec<String> = row
            .gates
            .iter()
            .enumerate()
            .map(|(position, _)| {
                match position.cmp(&row.undecided) {
                    std::cmp::Ordering::Less => "completed",
                    std::cmp::Ordering::Equal => "failed",
                    std::cmp::Ordering::Greater => "canceled",
                }
                .to_string()
            })
            .collect();
        let after = get_execution(&emulator, case, &plan_arn, &execution_id).await;
        let reported = step_statuses(&after);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the step states {expected:?}, got {reported:?}"
        );

        // The cancel is what ended it, and it is the last thing on the timeline.
        let timeline = events_of(&emulator, case, &plan_arn, &execution_id).await;
        let last = timeline.last().cloned().unwrap_or(Value::Null);
        assert_eq!(
            last["type"],
            json!("executionCanceled"),
            "case {case:?}: expected the cancel to close the timeline, got {timeline:?}"
        );
        assert_eq!(
            last["description"],
            json!("the operator ended the switch"),
            "case {case:?}: expected the comment the request carried on the event, got {last}"
        );

        assert_ended_as(&emulator, case, &plan_arn, &execution_id, "canceled").await;
    }
}

/// Taking the failed step out of the execution's way runs the workflow on, and a workflow
/// that runs out of steps with one of them skipped ends `completedWithExceptions`.
#[tokio::test]
async fn skipping_the_failed_last_step_ends_the_execution_with_exceptions() {
    for (index, row) in SKIP_ROWS.iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let (plan_arn, execution_id, paused) = paused_on_an_undecided_gate(
            &emulator,
            case,
            &format!("skipped-{index}"),
            row.gates,
            row.undecided,
            TARGET_REGION,
        )
        .await;
        assert_not_ended(case, &paused);
        let failed_step = row.gates[row.undecided].0;

        let (status, body) =
            update_step(&emulator, &plan_arn, &execution_id, failed_step, "skip").await;
        assert_eq!(
            status, 200,
            "case {case:?}: skipping the failed {failed_step} expected 200, got {status} with \
             {body}"
        );

        let ended = poll_until_state(
            &emulator,
            case,
            &plan_arn,
            &execution_id,
            &["completedWithExceptions"],
        )
        .await;
        // The skipped step is the exception the ending reports: every gate before it did
        // what it was there for, and that one did not.
        let expected: Vec<String> = row
            .gates
            .iter()
            .enumerate()
            .map(|(position, _)| {
                if position == row.undecided {
                    "skipped".to_string()
                } else {
                    "completed".to_string()
                }
            })
            .collect();
        let reported = step_statuses(&ended);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the step states {expected:?}, got {reported:?}"
        );
        let types = event_types(&emulator, case, &plan_arn, &execution_id).await;
        assert!(
            types.contains(&"stepSkipped".to_string()),
            "case {case:?}: expected the skip on the timeline, got {types:?}"
        );

        assert_ended_as(
            &emulator,
            case,
            &plan_arn,
            &execution_id,
            "completedWithExceptions",
        )
        .await;
    }
}
