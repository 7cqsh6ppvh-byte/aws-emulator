// SPDX-License-Identifier: CC0-1.0

//! One `RespondDecisionTaskCompleted` call whose decision list pairs a decision that
//! CANNOT be applied with a workflow-closing decision.
//!
//! The rule every case here asserts: a workflow-closing decision
//! (`CompleteWorkflowExecution`, `FailWorkflowExecution`, `CancelWorkflowExecution`,
//! `ContinueAsNewWorkflowExecution`) is refused with `UNHANDLED_DECISION` whenever, at
//! the moment it is applied, the run's history holds an event the decider that sent it
//! has not acted on — which includes the `*Failed` event a decision EARLIER in the same
//! list recorded, since that event was written by this very call and the decider cannot
//! have taken it into account ("This could happen if there is an unhandled decision task
//! pending in the workflow execution", `smithy_query(query="doc",shape="Decision")`).
//! The close then records its own `*Failed` event after the earlier failure, the run
//! stays `OPEN`, and the service hands the unhandled events to a fresh decision task.
//! A list whose earlier decisions all succeed leaves the close alone: it is applied and
//! the run closes.
//!
//! The rows vary what the rule generalises over: which kind of decision fails first
//! (an unknown timer, an unknown activity task, an activity type the domain does not
//! hold, an unknown external run to signal or to cancel, a workflow type no child can be
//! started from, an id already in use by a decision of the same list), how many decisions
//! precede the close, and which of the four closing decisions follows — plus the control
//! rows where nothing failed.

use serde_json::{json, Value};
use service_com_amazonaws_swf_simpleworkflowservice::ops::types::{
    CANCEL_WORKFLOW_EXECUTION_FAILED_CAUSE_VALUES, COMPLETE_WORKFLOW_EXECUTION_FAILED_CAUSE_VALUES,
    CONTINUE_AS_NEW_WORKFLOW_EXECUTION_FAILED_CAUSE_VALUES,
    FAIL_WORKFLOW_EXECUTION_FAILED_CAUSE_VALUES,
};

use super::{
    describe, event_of_type, event_types, modelled_event_type, poll, poll_token, respond, seed,
    start, DECIDER_LIST,
};
use crate::workflow_execution_lifecycle::{i64_at, string_at, whole_history, Emulator};

/// The modelled cause a decision the decider has not caught up with is refused with, from
/// every closing decision's own `*FailedCause` enumeration
/// (`smithy_query(query="shape",shape="CompleteWorkflowExecutionFailedCause")` and its
/// three siblings).
const UNHANDLED_DECISION: &str = "UNHANDLED_DECISION";

/// How long a timer a row starts waits before firing: long enough that no case sees it
/// fire, so the only unhandled event in a history is the one the row put there.
const LONG_TIMER: &str = "3600";

/// One workflow-closing decision: what it is called, the attributes member its own type
/// names, the attributes it carries, the `*Failed` event it records when it cannot be
/// applied, that event's attributes member, the modelled catalogue that event's `cause`
/// comes from, and the terminal event the run records when the close IS applied.
struct Close {
    decision_type: &'static str,
    member: &'static str,
    attributes: Value,
    failed_event: &'static str,
    failed_member: &'static str,
    causes: &'static [&'static str],
    terminal_event: &'static str,
}

/// Every workflow-closing decision the model declares, each with the `*Failed` event and
/// cause catalogue the `Decision` doc pairs with it.
fn closes() -> Vec<Close> {
    vec![
        Close {
            decision_type: "CompleteWorkflowExecution",
            member: "completeWorkflowExecutionDecisionAttributes",
            attributes: json!({ "result": "all done" }),
            failed_event: "CompleteWorkflowExecutionFailed",
            failed_member: "completeWorkflowExecutionFailedEventAttributes",
            causes: COMPLETE_WORKFLOW_EXECUTION_FAILED_CAUSE_VALUES,
            terminal_event: "WorkflowExecutionCompleted",
        },
        Close {
            decision_type: "FailWorkflowExecution",
            member: "failWorkflowExecutionDecisionAttributes",
            attributes: json!({ "reason": "giving up", "details": "bad timer" }),
            failed_event: "FailWorkflowExecutionFailed",
            failed_member: "failWorkflowExecutionFailedEventAttributes",
            causes: FAIL_WORKFLOW_EXECUTION_FAILED_CAUSE_VALUES,
            terminal_event: "WorkflowExecutionFailed",
        },
        Close {
            decision_type: "CancelWorkflowExecution",
            member: "cancelWorkflowExecutionDecisionAttributes",
            attributes: json!({ "details": "bad-timer" }),
            failed_event: "CancelWorkflowExecutionFailed",
            failed_member: "cancelWorkflowExecutionFailedEventAttributes",
            causes: CANCEL_WORKFLOW_EXECUTION_FAILED_CAUSE_VALUES,
            terminal_event: "WorkflowExecutionCanceled",
        },
        Close {
            decision_type: "ContinueAsNewWorkflowExecution",
            member: "continueAsNewWorkflowExecutionDecisionAttributes",
            attributes: json!({ "input": "{\"generation\":2}" }),
            failed_event: "ContinueAsNewWorkflowExecutionFailed",
            failed_member: "continueAsNewWorkflowExecutionFailedEventAttributes",
            causes: CONTINUE_AS_NEW_WORKFLOW_EXECUTION_FAILED_CAUSE_VALUES,
            terminal_event: "WorkflowExecutionContinuedAsNew",
        },
    ]
}

/// The closing decision as the wire carries it: `decisionType` plus the one attributes
/// member its type names.
fn close_decision(close: &Close) -> Value {
    let mut decision = serde_json::Map::new();
    decision.insert("decisionType".to_string(), json!(close.decision_type));
    decision.insert(close.member.to_string(), close.attributes.clone());
    Value::Object(decision)
}

/// One set of decisions placed BEFORE the close, and the `*Failed` event the last of
/// them records.
struct Prefix {
    case: &'static str,
    decisions: Vec<Value>,
    /// The `*Failed` event the prefix records, or `None` when every decision in it is
    /// applied as asked.
    failed_event: Option<&'static str>,
}

/// A decision of each kind that cannot be applied to a freshly started run, plus one
/// two-decision prefix whose SECOND decision fails on what its first one did — so the
/// walk is shown to re-read the run after every decision, not only after the first.
fn failing_prefixes() -> Vec<Prefix> {
    vec![
        Prefix {
            case: "cancel a timer that was never started",
            decisions: vec![json!({
                "decisionType": "CancelTimer",
                "cancelTimerDecisionAttributes": { "timerId": "never-started" },
            })],
            failed_event: Some("CancelTimerFailed"),
        },
        Prefix {
            case: "cancel an activity task that was never scheduled",
            decisions: vec![json!({
                "decisionType": "RequestCancelActivityTask",
                "requestCancelActivityTaskDecisionAttributes": {
                    "activityId": "never-scheduled",
                },
            })],
            failed_event: Some("RequestCancelActivityTaskFailed"),
        },
        Prefix {
            case: "schedule a task of an activity type the domain does not hold",
            decisions: vec![json!({
                "decisionType": "ScheduleActivityTask",
                "scheduleActivityTaskDecisionAttributes": {
                    "activityId": "task-1",
                    "activityType": { "name": "nowhere-registered", "version": "9.9" },
                    "taskList": { "name": "workers" },
                },
            })],
            failed_event: Some("ScheduleActivityTaskFailed"),
        },
        Prefix {
            case: "signal a run the domain does not hold",
            decisions: vec![json!({
                "decisionType": "SignalExternalWorkflowExecution",
                "signalExternalWorkflowExecutionDecisionAttributes": {
                    "workflowId": "no-such-run",
                    "signalName": "ping",
                },
            })],
            failed_event: Some("SignalExternalWorkflowExecutionFailed"),
        },
        Prefix {
            case: "request cancellation of a run the domain does not hold",
            decisions: vec![json!({
                "decisionType": "RequestCancelExternalWorkflowExecution",
                "requestCancelExternalWorkflowExecutionDecisionAttributes": {
                    "workflowId": "no-such-run",
                },
            })],
            failed_event: Some("RequestCancelExternalWorkflowExecutionFailed"),
        },
        Prefix {
            case: "start a child of a workflow type the domain does not hold",
            decisions: vec![json!({
                "decisionType": "StartChildWorkflowExecution",
                "startChildWorkflowExecutionDecisionAttributes": {
                    "workflowId": "orphan",
                    "workflowType": { "name": "nowhere-registered", "version": "9.9" },
                },
            })],
            failed_event: Some("StartChildWorkflowExecutionFailed"),
        },
        Prefix {
            case: "start two timers under one id, so the second decision fails on the first",
            decisions: vec![
                json!({
                    "decisionType": "StartTimer",
                    "startTimerDecisionAttributes": {
                        "timerId": "shared",
                        "startToFireTimeout": LONG_TIMER,
                    },
                }),
                json!({
                    "decisionType": "StartTimer",
                    "startTimerDecisionAttributes": {
                        "timerId": "shared",
                        "startToFireTimeout": LONG_TIMER,
                    },
                }),
            ],
            failed_event: Some("StartTimerFailed"),
        },
    ]
}

/// Prefixes every decision of which IS applied: the close that follows them has nothing
/// unhandled in front of it.
fn applied_prefixes() -> Vec<Prefix> {
    vec![
        Prefix {
            case: "nothing before the close",
            decisions: vec![],
            failed_event: None,
        },
        Prefix {
            case: "a marker before the close",
            decisions: vec![json!({
                "decisionType": "RecordMarker",
                "recordMarkerDecisionAttributes": { "markerName": "checkpoint" },
            })],
            failed_event: None,
        },
        Prefix {
            case: "a marker and a timer before the close",
            decisions: vec![
                json!({
                    "decisionType": "RecordMarker",
                    "recordMarkerDecisionAttributes": {
                        "markerName": "checkpoint",
                        "details": "half way",
                    },
                }),
                json!({
                    "decisionType": "StartTimer",
                    "startTimerDecisionAttributes": {
                        "timerId": "later",
                        "startToFireTimeout": LONG_TIMER,
                    },
                }),
            ],
            failed_event: None,
        },
    ]
}

/// The `eventId` of the one event of `event_type` in a run's history.
async fn event_id_of(
    emulator: &Emulator,
    case: &str,
    domain: &str,
    workflow_id: &str,
    run_id: &str,
    event_type: &str,
) -> i64 {
    let event = event_of_type(emulator, case, domain, workflow_id, run_id, event_type).await;
    i64_at(&event, "/eventId")
}

#[tokio::test]
async fn a_closing_decision_after_a_failed_one_in_the_same_list_is_unhandled() {
    for (prefix_index, prefix) in failing_prefixes().iter().enumerate() {
        let failed_event = prefix
            .failed_event
            .expect("every row of this table records a failure");
        modelled_event_type(prefix.case, failed_event);

        for (close_index, close) in closes().iter().enumerate() {
            let case = format!("{} then {}", prefix.case, close.decision_type);
            modelled_event_type(&case, close.failed_event);
            modelled_event_type(&case, close.terminal_event);

            // One emulator per case: a run left open with a decision task of its own
            // waiting on the shared task list would otherwise be what the next case
            // polls.
            let emulator = Emulator::new();
            let domain = &format!("unhandled-{prefix_index}-{close_index}");
            seed(&emulator, domain).await;
            let workflow_id = format!("batch-{prefix_index}-{close_index}");
            let run_id = start(&emulator, &case, domain, &workflow_id, json!({})).await;
            let first_task = poll(&emulator, &case, domain, DECIDER_LIST).await;
            let first_started = i64_at(&first_task, "/startedEventId");
            let token = string_at(&first_task, "/taskToken");

            // ONE call carrying the prefix and then the close.
            let mut decisions = prefix.decisions.clone();
            decisions.push(close_decision(close));
            respond(
                &emulator,
                &case,
                &token,
                Value::Array(decisions),
                json!({}),
            )
            .await;

            let seen = event_types(&emulator, domain, &workflow_id, &run_id).await;
            let position = |event_type: &str| seen.iter().position(|seen| seen == event_type);
            let failure_at = position(failed_event);
            let close_failure_at = position(close.failed_event);
            assert!(
                failure_at.is_some() && close_failure_at.is_some() && failure_at < close_failure_at,
                "case {case:?}: the failed decision is recorded first and the close is then \
                 refused, expected {failed_event} before {}, got {seen:?}",
                close.failed_event
            );
            assert!(
                !seen.iter().any(|event| event == close.terminal_event),
                "case {case:?}: a refused close records no {}, got {seen:?}",
                close.terminal_event
            );

            // Both failures name THIS call's own completion event, "the ID of the
            // DecisionTaskCompleted event corresponding to the decision task that
            // resulted in the ... decision".
            let completed_event_id =
                event_id_of(&emulator, &case, domain, &workflow_id, &run_id, "DecisionTaskCompleted")
                    .await;
            let close_failure =
                event_of_type(&emulator, &case, domain, &workflow_id, &run_id, close.failed_event)
                    .await;
            assert_eq!(
                i64_at(
                    &close_failure,
                    &format!("/{}/decisionTaskCompletedEventId", close.failed_member),
                ),
                completed_event_id,
                "case {case:?}: the refusal names the completion that carried the decision, \
                 got {close_failure:?}"
            );
            let cause = string_at(&close_failure, &format!("/{}/cause", close.failed_member));
            assert_eq!(
                (cause.as_str(), close.causes.contains(&cause.as_str())),
                (UNHANDLED_DECISION, true),
                "case {case:?}: a close taken over an unhandled failure is refused with a \
                 modelled {UNHANDLED_DECISION}, got {close_failure:?}"
            );

            // The run is still the decider's to finish, and the events it has not handled
            // are carried by a decision task of their own.
            let described = describe(&emulator, &case, domain, &workflow_id, &run_id).await;
            assert_eq!(
                (
                    string_at(&described, "/executionInfo/executionStatus"),
                    i64_at(&described, "/openCounts/openDecisionTasks"),
                ),
                ("OPEN".to_string(), 1),
                "case {case:?}: the run stays open with one decision task to come, \
                 got {described:?}"
            );

            let next_task = poll(&emulator, &case, domain, DECIDER_LIST).await;
            assert_eq!(
                i64_at(&next_task, "/previousStartedEventId"),
                first_started,
                "case {case:?}: the new task follows the one whose decisions failed, \
                 got {next_task:?}"
            );
            let carried: Vec<String> = next_task
                .pointer("/events")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("case {case:?}: no events in {next_task:?}"))
                .iter()
                .map(|event| string_at(event, "/eventType"))
                .collect();
            assert!(
                carried.iter().any(|event| event == failed_event)
                    && carried.iter().any(|event| event == close.failed_event),
                "case {case:?}: the new decision task carries both failures, got {carried:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_closing_decision_after_decisions_that_were_applied_closes_the_run() {
    for (prefix_index, prefix) in applied_prefixes().iter().enumerate() {
        for (close_index, close) in closes().iter().enumerate() {
            let case = format!("{} then {}", prefix.case, close.decision_type);
            // One emulator per case: `ContinueAsNewWorkflowExecution` leaves a run of the
            // next generation with a decision task of its own on the shared task list.
            let emulator = Emulator::new();
            let domain = &format!("applied-{prefix_index}-{close_index}");
            seed(&emulator, domain).await;
            let workflow_id = format!("applied-{prefix_index}-{close_index}");
            let run_id = start(&emulator, &case, domain, &workflow_id, json!({})).await;
            let token = poll_token(&emulator, &case, domain, DECIDER_LIST).await;

            let mut decisions = prefix.decisions.clone();
            decisions.push(close_decision(close));
            respond(
                &emulator,
                &case,
                &token,
                Value::Array(decisions),
                json!({}),
            )
            .await;

            let seen = event_types(&emulator, domain, &workflow_id, &run_id).await;
            assert_eq!(
                (
                    seen.iter()
                        .filter(|event| *event == close.terminal_event)
                        .count(),
                    seen.iter()
                        .filter(|event| *event == close.failed_event)
                        .count(),
                ),
                (1, 0),
                "case {case:?}: with nothing unhandled in front of it the close is applied, \
                 got {seen:?}"
            );
            let described = describe(&emulator, &case, domain, &workflow_id, &run_id).await;
            assert_eq!(
                string_at(&described, "/executionInfo/executionStatus"),
                "CLOSED",
                "case {case:?}: the applied close closed the run, got {described:?}"
            );

            // Nothing of the prefix was lost: a run that closes still holds the events its
            // applied decisions recorded.
            let history = whole_history(&emulator, domain, &workflow_id, &run_id).await;
            assert_eq!(
                history.len(),
                seen.len(),
                "case {case:?}: the history read back is the one asserted on, got {history:?}"
            );
        }
    }
}
