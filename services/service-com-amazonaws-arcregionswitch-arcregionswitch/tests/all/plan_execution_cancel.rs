// SPDX-License-Identifier: CC0-1.0

//! `CancelPlanExecution`: stopping one in-progress plan execution.
//!
//! The rules under test, each asserted over a SET of inputs rather than one recorded case:
//!
//! 1. **Cancelling stops the execution and prevents any further step from being
//!    processed.** Whatever the execution stood on, it reports `canceled` with an end time,
//!    and every step it had still to get through reports `canceled` too — the one it stood
//!    on and the ones queued behind it alike. A step that had already finished keeps what
//!    it reached, and a step the clock never reached is timestamped with neither a start nor
//!    an end, because nothing performed it.
//! 2. **A canceled execution no longer holds its plan.** The plan can be executed again
//!    and deleted, exactly as every other way an execution ends leaves it.
//! 3. **An execution that has already ended has no further step to prevent.** The model
//!    declares no state error for this operation, so the call is admitted and changes
//!    nothing: the state, the end time and the step states a reader sees are the ones the
//!    execution had already settled on.
//! 4. **A plan or an execution this emulator does not hold is refused.** Either is
//!    `ResourceNotFoundException` (HTTP 404) with the message built from the ARN or the id
//!    the REQUEST carried, and the refused call changes nothing.
//! 5. **The cancel is on the execution's timeline**, as an `executionCanceled` event naming
//!    the step the execution stood on and carrying the comment the request gave, and the
//!    canceled execution is what the listings report from then on.
//!
//! Every case drives the emulator through the same `MultiServiceRouter::dispatch` the
//! router serves on a socket, so what these tests observe is what an SDK observes:
//! `awsJson1_0`, `POST /`, `X-Amz-Target: ArcRegionSwitch.<Operation>`.

use serde_json::{json, Value};

use crate::switch_support::{
    approval_step, error_code, error_message, events_of, get_execution, plan_with_steps,
    poll_until_state, start_execution, unperformable_step, Emulator, ACCOUNT,
};

/// The Region the executions below are started in.
const TARGET_REGION: &str = "us-west-2";

/// The `ExecutionState` a canceled execution reports, from the model's `ExecutionState`
/// enum.
const CANCELED: &str = "canceled";

/// The `StepStatus` values this suite expects, from the model's `StepStatus` enum
/// (`smithy_query(query="shape", shape="StepStatus",
/// model_path="services/service-com-amazonaws-arcregionswitch-arcregionswitch/smithy-model/com-amazonaws-arcregionswitch-arcregionswitch.json")`:
/// `notStarted | running | failed | completed | canceled | skipped | pendingApproval`).
const STEP_CANCELED: &str = "canceled";
const STEP_COMPLETED: &str = "completed";
const STEP_NOT_STARTED: &str = "notStarted";

/// Call `CancelPlanExecution`, with the optional `comment` the request may carry.
async fn cancel(
    emulator: &Emulator,
    plan_arn: &str,
    execution_id: &str,
    comment: Option<&str>,
) -> (u16, Value) {
    let mut request = json!({"planArn": plan_arn, "executionId": execution_id});
    if let Some(comment) = comment {
        request["comment"] = json!(comment);
    }
    emulator.call("CancelPlanExecution", &request).await
}

/// The `(name, status)` of every step `GetPlanExecution` reports, in workflow order.
fn step_statuses(execution: &Value) -> Vec<(String, String)> {
    execution["stepStates"]
        .as_array()
        .map(|steps| {
            steps
                .iter()
                .map(|step| {
                    (
                        step["name"].as_str().unwrap_or_default().to_string(),
                        step["status"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Whether each step `GetPlanExecution` reports carries a `startTime`, in workflow order.
fn steps_with_a_start_time(execution: &Value) -> Vec<bool> {
    execution["stepStates"]
        .as_array()
        .map(|steps| {
            steps
                .iter()
                .map(|step| step.get("startTime").is_some())
                .collect()
        })
        .unwrap_or_default()
}

/// Where the execution stands when the cancel reaches it.
#[derive(Clone, Copy, Debug)]
enum Standing {
    /// Straight after the start: the clock has not reached the first step.
    JustStarted,
    /// The clock stopped at the first manual-approval step.
    WaitingOnApproval,
    /// The first approval was given, so the clock moved on to the next step.
    PastTheFirstApproval,
    /// A `pause` stopped the execution while it waited on an approval.
    Paused,
}

/// Put a fresh plan's execution into `standing` and answer the plan ARN and the execution
/// id.
async fn standing(
    emulator: &Emulator,
    case: &str,
    plan_name: &str,
    steps: Vec<Value>,
    standing: Standing,
) -> (String, String) {
    let plan_arn = plan_with_steps(emulator, case, plan_name, steps).await;
    let execution_id = start_execution(emulator, case, &plan_arn, TARGET_REGION).await;
    match standing {
        Standing::JustStarted => {}
        Standing::WaitingOnApproval => {
            poll_until_state(
                emulator,
                case,
                &plan_arn,
                &execution_id,
                &["pendingManualApproval"],
            )
            .await;
        }
        Standing::PastTheFirstApproval => {
            let waiting = poll_until_state(
                emulator,
                case,
                &plan_arn,
                &execution_id,
                &["pendingManualApproval"],
            )
            .await;
            let step = step_statuses(&waiting)
                .into_iter()
                .find(|(_, status)| status == "pendingApproval")
                .map(|(name, _)| name)
                .unwrap_or_default();
            let (status, decided) = emulator
                .call(
                    "ApprovePlanExecutionStep",
                    &json!({
                        "planArn": plan_arn,
                        "executionId": execution_id,
                        "stepName": step,
                        "approval": "approve",
                    }),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the approval that sets the case up expected 200, got {status} \
                 with {decided}"
            );
            poll_until_state(
                emulator,
                case,
                &plan_arn,
                &execution_id,
                &["pendingManualApproval"],
            )
            .await;
        }
        Standing::Paused => {
            poll_until_state(
                emulator,
                case,
                &plan_arn,
                &execution_id,
                &["pendingManualApproval"],
            )
            .await;
            let (status, paused) = emulator
                .call(
                    "UpdatePlanExecution",
                    &json!({
                        "planArn": plan_arn,
                        "executionId": execution_id,
                        "action": "pause",
                    }),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the pause that sets the case up expected 200, got {status} with \
                 {paused}"
            );
        }
    }
    (plan_arn, execution_id)
}

/// One row of the cancel table.
struct Cancellation {
    case: &'static str,
    /// The names of the manual-approval steps the plan's workflow runs.
    steps: &'static [&'static str],
    standing: Standing,
    /// The `StepStatus` every step reports once the cancel is applied, in workflow order.
    statuses: &'static [&'static str],
    /// The comment the request carries, when it carries one.
    comment: Option<&'static str>,
}

/// RULE 1: cancelling stops the execution and prevents any further step from being
/// processed — the step it stood on and the ones queued behind it all report `canceled`,
/// while a step that had already finished keeps what it reached.
#[tokio::test]
async fn canceling_an_execution_stops_it_and_every_step_it_had_left() {
    // The rows differ along what the rule generalises over: where the execution stands,
    // how many steps the workflow has, how many of them the clock had reached, and whether
    // the request carries a comment.
    let cases = [
        Cancellation {
            case: "an execution the clock has not moved yet",
            steps: &["Gate"],
            standing: Standing::JustStarted,
            statuses: &[STEP_CANCELED],
            comment: None,
        },
        Cancellation {
            case: "an execution waiting on an approval",
            steps: &["FirstGate"],
            standing: Standing::WaitingOnApproval,
            statuses: &[STEP_CANCELED],
            comment: Some("the switch is off"),
        },
        Cancellation {
            case: "the step queued behind the one it waits on",
            steps: &["FirstGate", "SecondGate"],
            standing: Standing::WaitingOnApproval,
            statuses: &[STEP_CANCELED, STEP_CANCELED],
            comment: None,
        },
        Cancellation {
            case: "every step queued behind the one it waits on",
            steps: &["FirstGate", "SecondGate", "ThirdGate"],
            standing: Standing::WaitingOnApproval,
            statuses: &[STEP_CANCELED, STEP_CANCELED, STEP_CANCELED],
            comment: Some("stop the rollout"),
        },
        Cancellation {
            case: "a step that already finished keeps what it reached",
            steps: &["FirstGate", "SecondGate"],
            standing: Standing::PastTheFirstApproval,
            statuses: &[STEP_COMPLETED, STEP_CANCELED],
            comment: None,
        },
        Cancellation {
            case: "a paused execution",
            steps: &["FirstGate", "SecondGate"],
            standing: Standing::Paused,
            statuses: &[STEP_CANCELED, STEP_CANCELED],
            comment: Some("abandoned while paused"),
        },
    ];

    for Cancellation {
        case,
        steps,
        standing: where_it_stands,
        statuses,
        comment,
    } in cases
    {
        let emulator = Emulator::new();
        let (plan_arn, execution_id) = standing(
            &emulator,
            case,
            "cancels",
            steps.iter().map(|name| approval_step(name)).collect(),
            where_it_stands,
        )
        .await;

        // What the cancel found, so the timestamp invariant below is read against the
        // steps the clock really had reached rather than against a guess.
        let before = get_execution(&emulator, case, &plan_arn, &execution_id).await;
        let unreached: Vec<bool> = step_statuses(&before)
            .iter()
            .map(|(_, status)| status == STEP_NOT_STARTED)
            .collect();

        let (status, body) = cancel(&emulator, &plan_arn, &execution_id, comment).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CancelPlanExecution expected 200, got {status} with {body}"
        );
        assert!(
            body.get("__type").is_none(),
            "case {case:?}: CancelPlanExecution should answer the empty response, got {body}"
        );

        let after = get_execution(&emulator, case, &plan_arn, &execution_id).await;
        assert_eq!(
            after["executionState"],
            json!(CANCELED),
            "case {case:?}: expected executionState {CANCELED}, got {}",
            after["executionState"]
        );
        assert!(
            after.get("endTime").is_some(),
            "case {case:?}: a canceled execution has ended, so it reports an endTime, got {after}"
        );

        let reported = step_statuses(&after);
        let expected: Vec<(String, String)> = steps
            .iter()
            .zip(statuses.iter())
            .map(|(name, status)| ((*name).to_string(), (*status).to_string()))
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the step states {expected:?}, got {reported:?}"
        );

        // A step the clock never reached was never performed, so the cancel timestamps it
        // with neither a start nor an end; one it HAD reached keeps the start it recorded
        // and is given the instant the cancel stopped it. That holds whatever the clock had
        // done by then, so it is asserted on every row.
        for step in after["stepStates"].as_array().unwrap_or(&Vec::new()) {
            if step["status"].as_str() != Some(STEP_CANCELED) {
                continue;
            }
            assert_eq!(
                step.get("startTime").is_some(),
                step.get("endTime").is_some(),
                "case {case:?}: a canceled step reports a start and an end together, or \
                 neither, got {step}"
            );
        }
        // Where the execution stands somewhere the clock owes nothing from, which steps it
        // had reached is settled, so the whole pattern is asserted exactly.
        if !matches!(where_it_stands, Standing::JustStarted) {
            let starts = steps_with_a_start_time(&after);
            let expected_starts: Vec<bool> = unreached.iter().map(|never| !never).collect();
            assert_eq!(
                starts, expected_starts,
                "case {case:?}: expected a startTime only on the steps the clock had reached \
                 ({expected_starts:?}), got {starts:?}"
            );
        }

        if let Some(comment) = comment {
            assert_eq!(
                after["comment"],
                json!(comment),
                "case {case:?}: expected the comment the request carried, got {}",
                after["comment"]
            );
        }
    }
}

/// RULE 2: a canceled execution no longer holds its plan — the plan can be executed again,
/// and deleted.
#[tokio::test]
async fn a_canceled_execution_releases_its_plan() {
    // The rows differ along where the execution stood when the cancel reached it.
    let cases = [
        ("a cancel from pending", Standing::JustStarted),
        ("a cancel from an approval", Standing::WaitingOnApproval),
        ("a cancel from a pause", Standing::Paused),
    ];

    for (case, where_it_stands) in cases {
        let emulator = Emulator::new();
        let (plan_arn, execution_id) = standing(
            &emulator,
            case,
            "releases",
            vec![approval_step("Gate")],
            where_it_stands,
        )
        .await;
        let (status, body) = cancel(&emulator, &plan_arn, &execution_id, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CancelPlanExecution expected 200, got {status} with {body}"
        );

        // The plan is free: it can run again.
        let next = start_execution(&emulator, case, &plan_arn, TARGET_REGION).await;
        assert_ne!(
            next, execution_id,
            "case {case:?}: the plan's next execution should be one of its own, got the canceled \
             execution id {execution_id:?} back"
        );
        let running = get_execution(&emulator, case, &plan_arn, &next).await;
        assert_ne!(
            running["executionState"],
            json!(CANCELED),
            "case {case:?}: the execution started after the cancel should be running, got {running}"
        );

        // And once that one is canceled too, the plan is deletable.
        let (status, body) = cancel(&emulator, &plan_arn, &next, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: cancelling the second execution expected 200, got {status} with {body}"
        );
        let (status, deleted) = emulator.call("DeletePlan", &json!({"arn": plan_arn})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeletePlan after the cancel expected 200, got {status} with {deleted}"
        );
    }
}

/// RULE 3: an execution that has already ended has no further step to prevent, so the call
/// is admitted and changes nothing.
#[tokio::test]
async fn canceling_an_execution_that_already_ended_changes_nothing() {
    // The rows differ along HOW the execution ended: by this very operation, by running
    // out of steps, and by a step this emulator cannot perform.
    let cases: [(&str, Vec<Value>, &str, bool); 3] = [
        (
            "an execution this operation already canceled",
            vec![approval_step("Gate")],
            CANCELED,
            true,
        ),
        ("a completed execution", Vec::new(), "completed", false),
        (
            "a failed execution",
            vec![unperformable_step("Flip")],
            "failed",
            false,
        ),
    ];

    for (case, steps, ended_as, cancel_first) in cases {
        let emulator = Emulator::new();
        let plan_arn = plan_with_steps(&emulator, case, "settled", steps).await;
        let execution_id = start_execution(&emulator, case, &plan_arn, TARGET_REGION).await;
        if cancel_first {
            let (status, body) =
                cancel(&emulator, &plan_arn, &execution_id, Some("the first")).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the first cancel expected 200, got {status} with {body}"
            );
        } else {
            poll_until_state(&emulator, case, &plan_arn, &execution_id, &[ended_as]).await;
        }

        let before = get_execution(&emulator, case, &plan_arn, &execution_id).await;
        assert_eq!(
            before["executionState"],
            json!(ended_as),
            "case {case:?}: the case ends an execution as {ended_as}, got {}",
            before["executionState"]
        );

        let (status, body) = cancel(&emulator, &plan_arn, &execution_id, Some("again")).await;
        assert_eq!(
            status, 200,
            "case {case:?}: cancelling a settled execution expected 200, got {status} with {body}"
        );
        assert!(
            body.get("__type").is_none(),
            "case {case:?}: expected the empty response, got {body}"
        );

        let after = get_execution(&emulator, case, &plan_arn, &execution_id).await;
        for member in ["executionState", "endTime", "updatedAt", "comment"] {
            assert_eq!(
                after[member], before[member],
                "case {case:?}: the settled execution's {member} should be untouched, it was {} \
                 and is now {}",
                before[member], after[member]
            );
        }
        assert_eq!(
            step_statuses(&after),
            step_statuses(&before),
            "case {case:?}: the settled execution's step states should be untouched, they were \
             {:?} and are now {:?}",
            step_statuses(&before),
            step_statuses(&after)
        );
    }
}

/// RULE 4: a plan or an execution this emulator does not hold is `ResourceNotFoundException`
/// (HTTP 404), with the message built from what the REQUEST carried, and the refused call
/// changes nothing.
#[tokio::test]
async fn a_plan_or_an_execution_this_emulator_does_not_hold_is_refused() {
    let emulator = Emulator::new();
    let case = "the plan the cases address";
    let plan_arn = plan_with_steps(&emulator, case, "refusals", vec![approval_step("Gate")]).await;
    let execution_id = start_execution(&emulator, case, &plan_arn, TARGET_REGION).await;

    // A plan ARN this emulator never minted, spelled as `PlanArn`'s pattern requires.
    let absent_plan = format!("arn:aws:arc-region-switch::{ACCOUNT}:plan/never-created:abc123");
    // Execution ids this plan never issued: another well-formed one, and a value of a
    // different form altogether, since `ExecutionId` is a plain string.
    let other_execution = format!("{TARGET_REGION}/ffffffffffffffff");

    // (case, the plan ARN the request carries, the execution id it carries, the message)
    let cases = [
        (
            "a plan this emulator does not hold",
            absent_plan.clone(),
            execution_id.clone(),
            format!("Plan not found for ARN: {absent_plan}"),
        ),
        (
            "an execution id of the right form the plan never issued",
            plan_arn.clone(),
            other_execution.clone(),
            format!("Execution not found: {other_execution}"),
        ),
        (
            "an execution id of another form altogether",
            plan_arn.clone(),
            "not-an-execution-id".to_string(),
            "Execution not found: not-an-execution-id".to_string(),
        ),
    ];

    for (case, asked_plan, asked_execution, message) in cases {
        let (status, refused) = cancel(&emulator, &asked_plan, &asked_execution, None).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected HTTP 404, got {status} with {refused}"
        );
        let code = error_code(&refused);
        assert_eq!(
            code, "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {code:?} with {refused}"
        );
        let reported = error_message(&refused);
        assert_eq!(
            reported, message,
            "case {case:?}: expected the message {message:?}, got {reported:?}"
        );
    }

    // Nothing the refusals touched: the plan's own execution is still the one it was, and
    // the plan has no execution it never started.
    let live = get_execution(&emulator, case, &plan_arn, &execution_id).await;
    assert_ne!(
        live["executionState"],
        json!(CANCELED),
        "case {case:?}: a refused cancel should leave the plan's execution running, got {live}"
    );
    let (status, page) = emulator
        .call("ListPlanExecutions", &json!({"planArn": plan_arn}))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListPlanExecutions expected 200, got {status} with {page}"
    );
    let listed: Vec<String> = page["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item["executionId"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        listed,
        vec![execution_id.clone()],
        "case {case:?}: expected only the execution the plan started, got {listed:?}"
    );
}

/// RULE 5: the cancel is on the execution's timeline, and the canceled execution is what
/// the listings report from then on.
#[tokio::test]
async fn the_cancel_is_recorded_and_reported() {
    // The rows differ along where the execution stood, which decides whether the event
    // names a step, and whether the request carried a comment.
    let cases = [
        (
            "canceled while waiting on an approval",
            Standing::WaitingOnApproval,
            Some("the operator says no"),
        ),
        (
            "canceled before the clock reached a step",
            Standing::JustStarted,
            None,
        ),
    ];

    for (case, where_it_stands, comment) in cases {
        let emulator = Emulator::new();
        let (plan_arn, execution_id) = standing(
            &emulator,
            case,
            "timeline",
            vec![approval_step("Gate")],
            where_it_stands,
        )
        .await;
        // The step the execution STOOD on is the one the event names: whichever step was
        // waiting for a decision when the cancel arrived, and none when the clock had not
        // reached one.
        let before = get_execution(&emulator, case, &plan_arn, &execution_id).await;
        let stood_on = step_statuses(&before)
            .into_iter()
            .find(|(_, status)| status == "pendingApproval")
            .map(|(name, _)| name);

        let (status, body) = cancel(&emulator, &plan_arn, &execution_id, comment).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CancelPlanExecution expected 200, got {status} with {body}"
        );

        let timeline = events_of(&emulator, case, &plan_arn, &execution_id).await;
        let last = timeline.last().cloned().unwrap_or(Value::Null);
        assert_eq!(
            last["type"],
            json!("executionCanceled"),
            "case {case:?}: expected the cancel to close the timeline, got {timeline:?}"
        );
        assert_eq!(
            last["stepName"].as_str(),
            stood_on.as_deref(),
            "case {case:?}: expected the event to name {stood_on:?} as the step the execution \
             stood on, got {}",
            last["stepName"]
        );
        assert_eq!(
            last["description"].as_str(),
            comment,
            "case {case:?}: expected the comment the request carried as the event's \
             description, got {}",
            last["description"]
        );

        // The listing reports the canceled execution, and selects it by that state.
        for (filter, listed) in [(CANCELED, true), ("pending", false)] {
            let (status, page) = emulator
                .call(
                    "ListPlanExecutions",
                    &json!({"planArn": plan_arn, "state": filter}),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: ListPlanExecutions expected 200, got {status} with {page}"
            );
            let ids: Vec<String> = page["items"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .map(|item| item["executionId"].as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                ids.contains(&execution_id),
                listed,
                "case {case:?}: ListPlanExecutions(state={filter:?}) should {} the canceled \
                 execution, got {ids:?}",
                if listed { "report" } else { "not report" }
            );
        }
    }
}
