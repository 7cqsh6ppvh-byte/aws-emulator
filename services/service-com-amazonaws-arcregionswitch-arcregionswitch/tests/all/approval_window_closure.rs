// SPDX-License-Identifier: CC0-1.0

//! What the END of a manual-approval window does to the step and to the execution, and
//! the operator path out of it.
//!
//! The rules under test, each asserted over a SET of inputs rather than one recorded case:
//!
//! 1. **An approval window that closes undecided is the STEP's negative outcome, not the
//!    plan execution's.** The step reports `failed`, the execution stops ON it at
//!    `pausedByFailedStep` — which is not an ending, so it reports no `endTime`, keeps
//!    holding its plan, is listed by `ListPlanExecutions(state="pausedByFailedStep")` and
//!    no longer by `ListPlanExecutions(state="pendingManualApproval")` — and its timeline
//!    carries a `stepFailed` and a `stepPausedByError` event and nothing that succeeded.
//! 2. **A paused execution stays open to the operator.** `UpdatePlanExecutionStep`'s
//!    `skip` on the failed step moves it to `skipped` and the clock reaches the next step;
//!    a step the clock has NOT reached is nothing to skip yet and is refused
//!    `ValidationException` without changing anything. An execution that runs out of steps
//!    with a step of it skipped reports `completedWithExceptions`.
//! 3. **An execution lookup that misses names the bare execution id.** Every operation
//!    that resolves an `executionId` answers `ResourceNotFoundException` (HTTP 404) with
//!    the service's fixed text and ONE variable part — the id after the `<region>/` prefix
//!    of the id the REQUEST carried, with neither the Region nor the plan in it.
//!
//! Every case drives the emulator through the same `MultiServiceRouter::dispatch` the
//! router serves on a socket, so what these tests observe is what an SDK observes:
//! `awsJson1_0`, `POST /`, `X-Amz-Target: ArcRegionSwitch.<Operation>`.

use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_arcregionswitch_arcregionswitch::state;

use crate::switch_support::{
    approval_step_with_window, error_code, error_message, events_of, get_execution,
    plan_with_steps, poll_until_state, start_execution, ACCOUNT, Emulator,
};

/// The Region every plan below covers beside the one it is executed in.
const TARGET_REGION: &str = "us-west-2";

/// How far past the end of a window a case settles the store: enough that the window has
/// certainly closed, and not a duration anything waits for — [`Emulator::settle_ahead`]
/// applies what the clock WOULD owe at a later instant rather than sleeping to it.
const PAST_THE_WINDOW: Duration = Duration::from_secs(120);

/// One row of the approval-window table: the gates the workflow runs, in order, with the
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

/// The rows differ along what the rule generalises over: the window's length across the
/// member's published range (its minimum, its default, a day), how many steps the workflow
/// runs, and where in that list the undecided gate sits.
const ROWS: &[Row] = &[
    Row {
        case: "the only step, at the shortest window the member allows",
        gates: &[("OnlyGate", 1)],
        undecided: 0,
    },
    Row {
        case: "the first of two steps, with a step behind it the clock never reaches",
        gates: &[("FirstGate", 1), ("SecondGate", 60)],
        undecided: 0,
    },
    Row {
        case: "the only step, at the member's default window",
        gates: &[("DefaultGate", 60)],
        undecided: 0,
    },
    Row {
        case: "the second step, behind a gate that was approved, at a day-long window",
        gates: &[("Approved", 60), ("Undecided", 1_440)],
        undecided: 1,
    },
];

/// The steps of a row, as `CreatePlan` takes them.
fn steps_of(row: &Row) -> Vec<Value> {
    row.gates
        .iter()
        .map(|(name, minutes)| approval_step_with_window(name, *minutes))
        .collect()
}

/// Decide one step of one execution.
async fn decide(
    emulator: &Emulator,
    plan_arn: &str,
    execution_id: &str,
    step_name: &str,
    approval: &str,
) -> (u16, Value) {
    emulator
        .call(
            "ApprovePlanExecutionStep",
            &json!({
                "planArn": plan_arn,
                "executionId": execution_id,
                "stepName": step_name,
                "approval": approval,
            }),
        )
        .await
}

/// Ask `UpdatePlanExecutionStep` for one action on one step.
async fn update_step(
    emulator: &Emulator,
    plan_arn: &str,
    execution_id: &str,
    step_name: &str,
    action: &str,
) -> (u16, Value) {
    emulator
        .call(
            "UpdatePlanExecutionStep",
            &json!({
                "planArn": plan_arn,
                "executionId": execution_id,
                "stepName": step_name,
                "actionToTake": action,
                "comment": "driven by the operator runbook",
            }),
        )
        .await
}

/// The `status` of every step of an execution, in the order reported.
fn step_statuses(execution: &Value) -> Vec<String> {
    execution["stepStates"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|step| step["status"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The `type` of every event on an execution's timeline, oldest first.
async fn event_types(
    emulator: &Emulator,
    case: &str,
    plan_arn: &str,
    execution_id: &str,
) -> Vec<String> {
    events_of(emulator, case, plan_arn, execution_id)
        .await
        .iter()
        .map(|event| event["type"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The `executionId` of every execution of `plan_arn` the given `state` selects.
async fn listed_in_state(
    emulator: &Emulator,
    case: &str,
    plan_arn: &str,
    state: &str,
) -> Vec<String> {
    let (status, page) = emulator
        .call(
            "ListPlanExecutions",
            &json!({"planArn": plan_arn, "state": state}),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListPlanExecutions(state={state:?}) expected 200, got {status} with \
         {page}"
    );
    page["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| item["executionId"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The execution `plan_arn` is ongoing, as `ListPlans` reports it.
async fn ongoing_execution(emulator: &Emulator, case: &str, plan_arn: &str) -> Value {
    let (status, page) = emulator.call("ListPlans", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListPlans expected 200, got {status} with {page}"
    );
    page["plans"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .find(|plan| plan["arn"] == json!(plan_arn))
        .map(|plan| plan["activePlanExecution"].clone())
        .unwrap_or(Value::Null)
}

/// Drive one row to the instant after its undecided gate's window has closed, and answer
/// the plan ARN, the execution id and the execution as read then.
async fn paused_on_the_undecided_gate(
    emulator: &Emulator,
    row: &Row,
    plan_name: &str,
) -> (String, String, Value) {
    let case = row.case;
    let plan_arn = plan_with_steps(emulator, case, plan_name, steps_of(row)).await;
    let execution_id = start_execution(emulator, case, &plan_arn, TARGET_REGION).await;

    // Approve every gate before the one the case leaves undecided, so the row's failing
    // step is reached the way a real run reaches it.
    for (name, _) in &row.gates[..row.undecided] {
        poll_until_state(
            emulator,
            case,
            &plan_arn,
            &execution_id,
            &["pendingManualApproval"],
        )
        .await;
        let (status, body) = decide(emulator, &plan_arn, &execution_id, name, "approve").await;
        assert_eq!(
            status, 200,
            "case {case:?}: approving {name} expected 200, got {status} with {body}"
        );
    }
    let waiting = poll_until_state(
        emulator,
        case,
        &plan_arn,
        &execution_id,
        &["pendingManualApproval"],
    )
    .await;
    assert_eq!(
        step_statuses(&waiting).get(row.undecided).map(String::as_str),
        Some("pendingApproval"),
        "case {case:?}: expected the gate waiting for a decision, got {}",
        waiting["stepStates"]
    );

    // Nobody decides it, and its window closes.
    let window = Duration::from_secs(u64::from(row.gates[row.undecided].1) * 60);
    emulator.settle_ahead(window + PAST_THE_WINDOW);
    let paused = poll_until_state(
        emulator,
        case,
        &plan_arn,
        &execution_id,
        &["pausedByFailedStep"],
    )
    .await;
    (plan_arn, execution_id, paused)
}

/// RULE 1: the window closing undecided fails the STEP and pauses the execution on it.
#[tokio::test]
async fn an_undecided_approval_window_fails_the_step_and_pauses_the_execution() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let (plan_arn, execution_id, paused) =
            paused_on_the_undecided_gate(&emulator, row, &format!("window-{index}")).await;

        // The step reached its own negative outcome; a step before it keeps what it came
        // to, and one behind it is still a step the clock has not reached.
        let expected: Vec<String> = row
            .gates
            .iter()
            .enumerate()
            .map(|(position, _)| {
                match position.cmp(&row.undecided) {
                    std::cmp::Ordering::Less => "completed",
                    std::cmp::Ordering::Equal => "failed",
                    std::cmp::Ordering::Greater => "notStarted",
                }
                .to_string()
            })
            .collect();
        let reported = step_statuses(&paused);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the step states {expected:?}, got {reported:?}"
        );
        assert_eq!(
            paused["executionState"],
            json!("pausedByFailedStep"),
            "case {case:?}: expected pausedByFailedStep, got {}",
            paused["executionState"]
        );

        // It has not ended: no endTime, the plan still held, and the clock owes it nothing
        // however far it runs on.
        assert!(
            paused.get("endTime").is_none_or(Value::is_null),
            "case {case:?}: an execution that has not ended reports no endTime, got {}",
            paused["endTime"]
        );
        let ongoing = ongoing_execution(&emulator, case, &plan_arn).await;
        assert_eq!(
            ongoing,
            json!(execution_id),
            "case {case:?}: expected the paused execution to still hold its plan, got {ongoing}"
        );
        emulator.settle_ahead(PAST_THE_WINDOW * 10);
        let later = get_execution(&emulator, case, &plan_arn, &execution_id).await;
        assert_eq!(
            later["executionState"],
            json!("pausedByFailedStep"),
            "case {case:?}: a paused execution waits for a call, not for the clock, got {}",
            later["executionState"]
        );

        // The timeline says the step failed and that the failure is what paused the
        // execution, and claims nothing succeeded.
        let types = event_types(&emulator, case, &plan_arn, &execution_id).await;
        let failed = types.iter().position(|event| event == "stepFailed");
        let pausedby = types.iter().position(|event| event == "stepPausedByError");
        assert!(
            failed.is_some() && pausedby.is_some() && failed < pausedby,
            "case {case:?}: expected a stepFailed then a stepPausedByError event, got {types:?}"
        );
        assert!(
            !types.contains(&"executionSucceeded".to_string()),
            "case {case:?}: nothing succeeded, so no executionSucceeded event, got {types:?}"
        );
        let reason = events_of(&emulator, case, &plan_arn, &execution_id)
            .await
            .iter()
            .find(|event| event["type"] == json!("stepFailed"))
            .map(|event| event["error"].clone())
            .unwrap_or(Value::Null);
        assert_eq!(
            reason,
            json!(state::APPROVAL_TIMEOUT_REASON),
            "case {case:?}: expected the undecided-approval reason on the stepFailed event, got \
             {reason}"
        );

        // And the state selection follows the execution: it is listed where it stands now
        // and not where it stood.
        let now_listed = listed_in_state(&emulator, case, &plan_arn, "pausedByFailedStep").await;
        assert_eq!(
            now_listed,
            vec![execution_id.clone()],
            "case {case:?}: expected the paused execution listed under pausedByFailedStep, got \
             {now_listed:?}"
        );
        let was_listed = listed_in_state(&emulator, case, &plan_arn, "pendingManualApproval").await;
        assert!(
            was_listed.is_empty(),
            "case {case:?}: the execution is no longer waiting for an approval, got \
             {was_listed:?}"
        );
    }
}

/// RULE 2: the operator can skip the failed step and the switch carries on, while a step
/// the clock has not reached is nothing to skip yet.
#[tokio::test]
async fn skipping_the_failed_step_carries_the_execution_on() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let (plan_arn, execution_id, paused) =
            paused_on_the_undecided_gate(&emulator, row, &format!("skip-{index}")).await;
        let failed_step = row.gates[row.undecided].0;

        // A step behind the failed one has not started, so there is nothing to take out of
        // the way yet — and the refusal changes nothing.
        for (not_started, _) in &row.gates[row.undecided + 1..] {
            let (status, body) =
                update_step(&emulator, &plan_arn, &execution_id, not_started, "skip").await;
            assert_eq!(
                status, 400,
                "case {case:?}: skipping the not-started {not_started} expected 400, got {status} \
                 with {body}"
            );
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {case:?}: skipping {not_started} expected ValidationException, got {body}"
            );
            assert_eq!(
                error_message(&body),
                "Wait for the step to start before skipping",
                "case {case:?}: skipping {not_started} expected the wait-for-the-step refusal, \
                 got {body}"
            );
            let unchanged = get_execution(&emulator, case, &plan_arn, &execution_id).await;
            assert_eq!(
                step_statuses(&unchanged),
                step_statuses(&paused),
                "case {case:?}: the refused skip changed the steps: expected {}, got {}",
                paused["stepStates"],
                unchanged["stepStates"]
            );
        }

        // The failed step IS one to take out of the way: it reports `skipped`, and the
        // clock reaches whatever comes after it.
        let (status, body) =
            update_step(&emulator, &plan_arn, &execution_id, failed_step, "skip").await;
        assert_eq!(
            status, 200,
            "case {case:?}: skipping the failed {failed_step} expected 200, got {status} with \
             {body}"
        );
        let behind = &row.gates[row.undecided + 1..];
        let expected_state = if behind.is_empty() {
            // The workflow ran out of steps with one of them skipped.
            "completedWithExceptions"
        } else {
            "pendingManualApproval"
        };
        let carried_on = poll_until_state(
            &emulator,
            case,
            &plan_arn,
            &execution_id,
            &[expected_state],
        )
        .await;
        assert_eq!(
            step_statuses(&carried_on)
                .get(row.undecided)
                .map(String::as_str),
            Some("skipped"),
            "case {case:?}: expected the skipped step to report skipped, got {}",
            carried_on["stepStates"]
        );
        let types = event_types(&emulator, case, &plan_arn, &execution_id).await;
        assert!(
            types.contains(&"stepSkipped".to_string()),
            "case {case:?}: expected the skip on the timeline, got {types:?}"
        );

        if behind.is_empty() {
            assert!(
                carried_on
                    .get("endTime")
                    .is_some_and(|end| !end.is_null()),
                "case {case:?}: an execution that has ended reports an endTime, got {carried_on}"
            );
            continue;
        }

        // The next gate is the one the execution now waits on, and approving every gate
        // left runs the workflow out of steps — with the skip still an exception.
        assert_eq!(
            step_statuses(&carried_on)
                .get(row.undecided + 1)
                .map(String::as_str),
            Some("pendingApproval"),
            "case {case:?}: expected the next gate waiting for a decision, got {}",
            carried_on["stepStates"]
        );
        for (name, _) in behind {
            poll_until_state(
                &emulator,
                case,
                &plan_arn,
                &execution_id,
                &["pendingManualApproval"],
            )
            .await;
            let (status, body) = decide(&emulator, &plan_arn, &execution_id, name, "approve").await;
            assert_eq!(
                status, 200,
                "case {case:?}: approving {name} expected 200, got {status} with {body}"
            );
        }
        let ended = poll_until_state(
            &emulator,
            case,
            &plan_arn,
            &execution_id,
            &["completedWithExceptions", "completed"],
        )
        .await;
        assert_eq!(
            ended["executionState"],
            json!("completedWithExceptions"),
            "case {case:?}: a workflow that ran out of steps with one skipped completes with \
             exceptions, got {}",
            ended["executionState"]
        );
    }
}

/// The operations that resolve an `executionId`, each with the request that addresses one.
/// Every operation of this service that takes an `executionId` is here, so the rule is
/// asserted wherever it holds rather than on the one operation the symptom was seen on.
fn lookups(plan_arn: &str, execution_id: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "GetPlanExecution",
            json!({"planArn": plan_arn, "executionId": execution_id}),
        ),
        (
            "ListPlanExecutionEvents",
            json!({"planArn": plan_arn, "executionId": execution_id}),
        ),
        (
            "UpdatePlanExecution",
            json!({"planArn": plan_arn, "executionId": execution_id, "action": "pause"}),
        ),
        (
            "UpdatePlanExecutionStep",
            json!({
                "planArn": plan_arn,
                "executionId": execution_id,
                "stepName": "OnlyGate",
                "actionToTake": "skip",
                "comment": "",
            }),
        ),
    ]
}

/// RULE 3: an execution id the addressed plan never issued is the modelled not-found, and
/// the message names the BARE id — the part after the `<region>/` prefix — and nothing
/// else.
#[tokio::test]
async fn an_execution_id_the_plan_never_issued_names_only_that_id() {
    let case = "an execution id this plan never issued";
    let emulator = Emulator::new();
    let plan_arn = plan_with_steps(
        &emulator,
        case,
        "unissued",
        vec![approval_step_with_window("OnlyGate", 60)],
    )
    .await;
    let issued = start_execution(&emulator, case, &plan_arn, TARGET_REGION).await;

    // The rows are well-formed `ExecutionId`s — `<region>/<16 hex digits>`, the form
    // `RecoveryExecutionId`'s pattern spells — that this plan never issued: a different
    // Region's, all-f, all-zero, and one differing from the issued id in its last digit.
    let issued_bare = issued
        .split_once('/')
        .map(|(_, id)| id.to_string())
        .unwrap_or_default();
    let mut nearly = issued_bare.clone();
    nearly.pop();
    nearly.push(if issued_bare.ends_with('0') { '1' } else { '0' });
    let unissued = [
        "eu-west-1/0123456789abcdef".to_string(),
        format!("{TARGET_REGION}/ffffffffffffffff"),
        format!("{TARGET_REGION}/0000000000000000"),
        format!("{TARGET_REGION}/{nearly}"),
    ];

    for execution_id in &unissued {
        assert_ne!(
            execution_id, &issued,
            "case {case:?}: the case must not name the execution the plan did issue"
        );
        let bare = execution_id.split_once('/').map(|(_, id)| id).unwrap_or_default();
        for (operation, request) in lookups(&plan_arn, execution_id) {
            let (status, body) = emulator.call(operation, &request).await;
            assert_eq!(
                status, 404,
                "case {execution_id:?}: {operation} expected 404, got {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "ResourceNotFoundException",
                "case {execution_id:?}: {operation} expected ResourceNotFoundException, got {body}"
            );
            assert_eq!(
                error_message(&body),
                format!("Execution not found for execution: {bare}"),
                "case {execution_id:?}: {operation} expected the message to name only the bare \
                 id, got {body}"
            );
            assert!(
                !error_message(&body).contains(&plan_arn)
                    && !error_message(&body).contains(execution_id),
                "case {execution_id:?}: {operation} named the plan or the region-prefixed id, \
                 got {body}"
            );
        }
    }

    // A refused read adds no execution: the plan is ongoing the one it really issued, and
    // that one is still readable.
    let listed = listed_in_state(&emulator, case, &plan_arn, "pendingManualApproval").await;
    let all = listed_in_state(&emulator, case, &plan_arn, "pending").await;
    assert!(
        listed.iter().chain(all.iter()).all(|id| id == &issued),
        "case {case:?}: expected only the issued execution, got {listed:?} and {all:?}"
    );
    let got = get_execution(&emulator, case, &plan_arn, &issued).await;
    assert_eq!(
        got["executionId"],
        json!(issued),
        "case {case:?}: the issued execution is still the one that reads back, got {got}"
    );

    // The same miss on a plan this emulator holds no record of is the PLAN's not-found
    // instead, for the operations that resolve the plan before the execution: the two
    // refusals stay distinct.
    let absent_plan = format!("arn:aws:arc-region-switch::{ACCOUNT}:plan/absent:aaaaaa");
    for (operation, request) in lookups(&absent_plan, &unissued[0])
        .into_iter()
        .filter(|(operation, _)| operation.starts_with("UpdatePlanExecution"))
    {
        let (status, body) = emulator.call(operation, &request).await;
        assert_eq!(
            status, 404,
            "case \"an absent plan\": {operation} expected 404, got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("Plan not found for ARN: {absent_plan}"),
            "case \"an absent plan\": {operation} expected the plan-not-found message, got {body}"
        );
    }
}
