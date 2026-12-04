// SPDX-License-Identifier: CC0-1.0

//! One `RespondDecisionTaskCompleted` call whose decision list batches a workflow-closing
//! decision with a decision that gives the run new work to wait on.
//!
//! The rule every case here asserts: a decision list that both closes the run
//! (`CompleteWorkflowExecution`, `FailWorkflowExecution`, `CancelWorkflowExecution`,
//! `ContinueAsNewWorkflowExecution` — "a workflow execution may be closed by the decider
//! by returning one of the following decisions",
//! `smithy_query(query="doc",shape="Decision")`) and schedules new work in it
//! (`ScheduleActivityTask`, `ScheduleLambdaFunction`, `StartTimer`,
//! `StartChildWorkflowExecution` — the decisions whose own doc entries schedule a task,
//! start a timer or start a child run) is refused WHOLE and synchronously: HTTP 400
//! `ValidationException`, message `Specified decision is incompatible with close decision: `
//! followed by the `decisionType` of the first such work-scheduling decision of the list.
//! Nothing of the batch is applied — no event is appended, the run stays `OPEN`, and the
//! decision task the call addressed is left outstanding, so its own token still completes
//! it afterwards. Decisions that only annotate the history, or cancel work the run already
//! has, are compatible with a close and are applied as they were.
//!
//! The rows vary what the rule generalises over: which work-scheduling decision is batched,
//! which of the four closing decisions it is batched with, where each sits in the list,
//! how many decisions the list carries, and whether the scheduling decision would itself
//! have been applied or have failed — plus the control rows where the pairing is compatible,
//! or where there is no close at all, and the call is applied.
//!
//! A module of the `RespondDecisionTaskCompleted` suite rather than a second suite beside
//! it, for the reason its siblings are: it drives this operation's decision list through
//! the same harness and the same seeding helpers.

use serde_json::{json, Value};
use service_com_amazonaws_swf_simpleworkflowservice::ops::types::DECISION_TYPE_VALUES;

use super::{
    activity_defaults, describe, event_types, poll_token, register_activity_type, respond, seed,
    start, ACTIVITY_TYPE, DECIDER_LIST, WORKFLOW_TYPE,
};
use crate::workflow_execution_lifecycle::{error_code, i64_at, string_at, Emulator};

/// The task list the `ScheduleActivityTask` rows would schedule their tasks on.
const WORKER_LIST: &str = "workers";

/// How long a `StartTimer` row's timer would wait: long enough that no case could see it
/// fire.
const LONG_TIMER: &str = "3600";

/// One decision as the wire carries it: its `decisionType` and the one attributes member
/// that type names.
struct DecisionRow {
    decision_type: &'static str,
    member: &'static str,
    attributes: Value,
}

impl DecisionRow {
    /// The decision as `decisions` carries it, with its `decisionType` checked against the
    /// model's own catalogue so a typo in a row fails loudly.
    fn decision(&self) -> Value {
        assert!(
            DECISION_TYPE_VALUES.contains(&self.decision_type),
            "case {:?}: {:?} is not one of the modelled DecisionType values",
            self.decision_type,
            self.decision_type
        );
        json!({
            "decisionType": self.decision_type,
            self.member: self.attributes.clone(),
        })
    }
}

/// Every decision that gives the run new work to wait on, each naming a target the seeded
/// domain DOES hold, so no row's refusal could be mistaken for the decision failing.
fn work_scheduling() -> Vec<DecisionRow> {
    vec![
        DecisionRow {
            decision_type: "ScheduleActivityTask",
            member: "scheduleActivityTaskDecisionAttributes",
            attributes: json!({
                "activityId": "work-1",
                "activityType": { "name": ACTIVITY_TYPE.0, "version": ACTIVITY_TYPE.1 },
                "taskList": { "name": WORKER_LIST },
            }),
        },
        DecisionRow {
            decision_type: "ScheduleLambdaFunction",
            member: "scheduleLambdaFunctionDecisionAttributes",
            attributes: json!({ "id": "lam-1", "name": "summer" }),
        },
        DecisionRow {
            decision_type: "StartTimer",
            member: "startTimerDecisionAttributes",
            attributes: json!({ "timerId": "later", "startToFireTimeout": LONG_TIMER }),
        },
        DecisionRow {
            decision_type: "StartChildWorkflowExecution",
            member: "startChildWorkflowExecutionDecisionAttributes",
            attributes: json!({
                "workflowId": "child-1",
                "workflowType": { "name": WORKFLOW_TYPE.0, "version": WORKFLOW_TYPE.1 },
            }),
        },
    ]
}

/// Every decision that closes the run it is taken on.
fn closes() -> Vec<DecisionRow> {
    vec![
        DecisionRow {
            decision_type: "CompleteWorkflowExecution",
            member: "completeWorkflowExecutionDecisionAttributes",
            attributes: json!({ "result": "closed-after-schedule" }),
        },
        DecisionRow {
            decision_type: "FailWorkflowExecution",
            member: "failWorkflowExecutionDecisionAttributes",
            attributes: json!({ "reason": "giving up", "details": "work outstanding" }),
        },
        DecisionRow {
            decision_type: "CancelWorkflowExecution",
            member: "cancelWorkflowExecutionDecisionAttributes",
            attributes: json!({ "details": "cancelled" }),
        },
        DecisionRow {
            decision_type: "ContinueAsNewWorkflowExecution",
            member: "continueAsNewWorkflowExecutionDecisionAttributes",
            attributes: json!({ "input": "{\"generation\":2}" }),
        },
    ]
}

/// The decisions that annotate the history or cancel work the run already has: none of
/// them gives the run new work, so each is compatible with a close.
fn compatible_with_a_close() -> Vec<DecisionRow> {
    vec![
        DecisionRow {
            decision_type: "RecordMarker",
            member: "recordMarkerDecisionAttributes",
            attributes: json!({ "markerName": "checkpoint" }),
        },
        DecisionRow {
            decision_type: "CancelTimer",
            member: "cancelTimerDecisionAttributes",
            attributes: json!({ "timerId": "never-started" }),
        },
        DecisionRow {
            decision_type: "RequestCancelActivityTask",
            member: "requestCancelActivityTaskDecisionAttributes",
            attributes: json!({ "activityId": "never-scheduled" }),
        },
        DecisionRow {
            decision_type: "SignalExternalWorkflowExecution",
            member: "signalExternalWorkflowExecutionDecisionAttributes",
            attributes: json!({ "workflowId": "no-such-run", "signalName": "ping" }),
        },
        DecisionRow {
            decision_type: "RequestCancelExternalWorkflowExecution",
            member: "requestCancelExternalWorkflowExecutionDecisionAttributes",
            attributes: json!({ "workflowId": "no-such-run" }),
        },
    ]
}

/// One run of the seeded domain with one outstanding decision task, and the token that
/// addresses it.
struct Run {
    emulator: Emulator,
    domain: String,
    workflow_id: String,
    run_id: String,
    token: String,
}

/// Stand up a fresh emulator holding one started run whose first decision task has been
/// handed out — one per case, so a run another case left open is never what this one polls.
async fn one_run_with_a_task(case: &str, label: &str) -> Run {
    let emulator = Emulator::new();
    let domain = format!("close-batch-{label}");
    seed(&emulator, &domain).await;
    register_activity_type(
        &emulator,
        case,
        &domain,
        ACTIVITY_TYPE,
        activity_defaults(WORKER_LIST),
    )
    .await;
    let workflow_id = format!("run-{label}");
    let run_id = start(&emulator, case, &domain, &workflow_id, json!({})).await;
    let token = poll_token(&emulator, case, &domain, DECIDER_LIST).await;
    Run {
        emulator,
        domain,
        workflow_id,
        run_id,
        token,
    }
}

/// Complete `run`'s decision task with `decisions`, requiring the synchronous refusal that
/// names `offender`, and return nothing: everything the refusal did NOT do is asserted by
/// the caller off the run's own state.
async fn refused_as_incompatible(run: &Run, case: &str, decisions: Vec<Value>, offender: &str) {
    let expected = format!("Specified decision is incompatible with close decision: {offender}");
    let (status, parsed) = run
        .emulator
        .call(
            "RespondDecisionTaskCompleted",
            &json!({ "taskToken": run.token, "decisions": Value::Array(decisions) }),
        )
        .await;
    let message = parsed
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string();
    assert_eq!(
        (status, error_code(&parsed), message),
        (400, "ValidationException".to_string(), expected.clone()),
        "case {case:?}: expected 400 ValidationException {expected:?}, got {status} \
         with {parsed:?}"
    );
}

/// Assert that nothing of a refused batch reached the run: its history is exactly the three
/// events a started-and-polled run holds, it is still `OPEN`, and its decision task is
/// still outstanding.
async fn nothing_was_applied(run: &Run, case: &str) {
    let seen = event_types(&run.emulator, &run.domain, &run.workflow_id, &run.run_id).await;
    assert_eq!(
        seen,
        vec![
            "WorkflowExecutionStarted".to_string(),
            "DecisionTaskScheduled".to_string(),
            "DecisionTaskStarted".to_string(),
        ],
        "case {case:?}: a refused batch appends no event, got {seen:?}"
    );
    let described = describe(
        &run.emulator,
        case,
        &run.domain,
        &run.workflow_id,
        &run.run_id,
    )
    .await;
    assert_eq!(
        (
            string_at(&described, "/executionInfo/executionStatus"),
            i64_at(&described, "/openCounts/openDecisionTasks"),
            i64_at(&described, "/openCounts/openActivityTasks"),
            i64_at(&described, "/openCounts/openTimers"),
            i64_at(&described, "/openCounts/openChildWorkflowExecutions"),
        ),
        ("OPEN".to_string(), 1, 0, 0, 0),
        "case {case:?}: the refused call leaves the run open with its decision task \
         outstanding and no new work, got {described:?}"
    );
}

#[tokio::test]
async fn a_close_batched_with_a_work_scheduling_decision_is_refused_whole() {
    for (work_index, work) in work_scheduling().iter().enumerate() {
        for (close_index, close) in closes().iter().enumerate() {
            let case = format!("{} with {}", work.decision_type, close.decision_type);
            let run = one_run_with_a_task(&case, &format!("{work_index}-{close_index}")).await;
            refused_as_incompatible(
                &run,
                &case,
                vec![work.decision(), close.decision()],
                work.decision_type,
            )
            .await;
            nothing_was_applied(&run, &case).await;
        }
    }
}

/// Where the two decisions sit in the list, and how many decisions surround them: one list
/// each, built from the first work-scheduling row and the first close.
struct OrderRow {
    case: &'static str,
    /// The list, as a function of the work-scheduling and closing decisions.
    decisions: fn(&DecisionRow, &DecisionRow) -> Vec<Value>,
    /// The `decisionType` the refusal must name.
    offender: &'static str,
}

fn order_rows() -> Vec<OrderRow> {
    vec![
        OrderRow {
            case: "the close comes first",
            decisions: |work, close| vec![close.decision(), work.decision()],
            offender: "StartTimer",
        },
        OrderRow {
            case: "the close is between two work-scheduling decisions",
            decisions: |work, close| {
                vec![
                    work.decision(),
                    close.decision(),
                    json!({
                        "decisionType": "ScheduleActivityTask",
                        "scheduleActivityTaskDecisionAttributes": {
                            "activityId": "work-2",
                            "activityType": {
                                "name": ACTIVITY_TYPE.0,
                                "version": ACTIVITY_TYPE.1,
                            },
                            "taskList": { "name": WORKER_LIST },
                        },
                    }),
                ]
            },
            // The FIRST work-scheduling decision of the list, in the order the decider
            // sent them.
            offender: "StartTimer",
        },
        OrderRow {
            case: "a marker and a cancellation around the incompatible pair",
            decisions: |work, close| {
                vec![
                    json!({
                        "decisionType": "RecordMarker",
                        "recordMarkerDecisionAttributes": { "markerName": "checkpoint" },
                    }),
                    work.decision(),
                    json!({
                        "decisionType": "CancelTimer",
                        "cancelTimerDecisionAttributes": { "timerId": "never-started" },
                    }),
                    close.decision(),
                ]
            },
            offender: "StartTimer",
        },
        OrderRow {
            case: "a scheduling decision that could not have been applied either",
            decisions: |_work, close| {
                vec![
                    json!({
                        "decisionType": "ScheduleActivityTask",
                        "scheduleActivityTaskDecisionAttributes": {
                            "activityId": "work-3",
                            "activityType": { "name": "nowhere-registered", "version": "9.9" },
                            "taskList": { "name": WORKER_LIST },
                        },
                    }),
                    close.decision(),
                ]
            },
            // The refusal is taken from the request alone, before any decision is applied,
            // so a decision that would have failed is named the same way.
            offender: "ScheduleActivityTask",
        },
    ]
}

#[tokio::test]
async fn the_refusal_names_the_first_work_scheduling_decision_wherever_it_sits() {
    let work = work_scheduling()
        .into_iter()
        .find(|row| row.decision_type == "StartTimer")
        .expect("StartTimer is one of the work-scheduling rows");
    let close = closes()
        .into_iter()
        .find(|row| row.decision_type == "CompleteWorkflowExecution")
        .expect("CompleteWorkflowExecution is one of the closing rows");

    for (index, row) in order_rows().iter().enumerate() {
        let run = one_run_with_a_task(row.case, &format!("order-{index}")).await;
        refused_as_incompatible(
            &run,
            row.case,
            (row.decisions)(&work, &close),
            row.offender,
        )
        .await;
        nothing_was_applied(&run, row.case).await;
    }
}

#[tokio::test]
async fn the_refused_decision_task_is_still_the_deciders_to_complete() {
    let case = "the schedule sent alone on the refused call's own token";
    let run = one_run_with_a_task(case, "token-survives").await;
    let schedule = json!({
        "decisionType": "ScheduleActivityTask",
        "scheduleActivityTaskDecisionAttributes": {
            "activityId": "work-4",
            "activityType": { "name": "nowhere-registered", "version": "9.9" },
            "taskList": { "name": WORKER_LIST },
        },
    });
    let close = json!({
        "decisionType": "CompleteWorkflowExecution",
        "completeWorkflowExecutionDecisionAttributes": { "result": "closed-after-schedule" },
    });
    refused_as_incompatible(
        &run,
        case,
        vec![schedule.clone(), close],
        "ScheduleActivityTask",
    )
    .await;
    nothing_was_applied(&run, case).await;

    // The refused call neither completed the task nor released its token, so the SAME
    // token still completes it — and the decision it carried, sent on its own, is applied.
    respond(
        &run.emulator,
        case,
        &run.token,
        json!([schedule]),
        json!({}),
    )
    .await;
    let seen = event_types(&run.emulator, &run.domain, &run.workflow_id, &run.run_id).await;
    assert!(
        seen.contains(&"DecisionTaskCompleted".to_string())
            && seen.contains(&"ScheduleActivityTaskFailed".to_string())
            && !seen.contains(&"ActivityTaskScheduled".to_string()),
        "case {case:?}: the second call completes the task and the lone schedule fails on \
         the unregistered type, got {seen:?}"
    );
}

#[tokio::test]
async fn a_close_batched_with_a_compatible_decision_is_applied() {
    for (index, compatible) in compatible_with_a_close().iter().enumerate() {
        for (close_index, close) in closes().iter().enumerate() {
            let case = format!("{} with {}", compatible.decision_type, close.decision_type);
            let run =
                one_run_with_a_task(&case, &format!("compatible-{index}-{close_index}")).await;
            respond(
                &run.emulator,
                &case,
                &run.token,
                json!([compatible.decision(), close.decision()]),
                json!({}),
            )
            .await;
            let seen = event_types(&run.emulator, &run.domain, &run.workflow_id, &run.run_id).await;
            assert!(
                seen.contains(&"DecisionTaskCompleted".to_string()),
                "case {case:?}: a close batched with a decision that schedules no work is \
                 applied, got {seen:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_work_scheduling_decision_with_no_close_in_the_list_is_applied() {
    for (index, work) in work_scheduling().iter().enumerate() {
        let case = format!("{} alone", work.decision_type);
        let run = one_run_with_a_task(&case, &format!("alone-{index}")).await;
        respond(
            &run.emulator,
            &case,
            &run.token,
            json!([work.decision()]),
            json!({ "executionContext": "scheduling only" }),
        )
        .await;
        let seen = event_types(&run.emulator, &run.domain, &run.workflow_id, &run.run_id).await;
        assert!(
            seen.contains(&"DecisionTaskCompleted".to_string()),
            "case {case:?}: with no close in the list the decision is applied, got {seen:?}"
        );
    }
}
