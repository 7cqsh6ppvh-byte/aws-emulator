// SPDX-License-Identifier: CC0-1.0

//! What a run is told about the work it asked ANOTHER run to do, and how it is asked to
//! act on it.
//!
//! The rule every case here asserts: when the service reports back to a run what became
//! of a request that run made to another one — the child workflow execution it asked for
//! started, or could not be started at all, the cancellation it requested was delivered,
//! the child it was waiting on closed — that report is an event the decider cannot have
//! acted on, because the service and not the decision recorded it, so the run is given a
//! decision task carrying it. A `StartChildWorkflowExecution` decision only "requests
//! that a child workflow execution be started"; whether the run it asked for exists is
//! the service's own answer, which is why the answer — either way — makes the parent
//! decidable again.
//!
//! The rows vary what the rule generalises over: whether the child could be started at
//! all (a registered type, a type the domain never registered, a `workflowId` already
//! running), which task list the child's own decision tasks wait on, and whether the
//! parent's cancellation decision names the child's `runId` or only its `workflowId`.

use serde_json::{json, Value};
use service_com_amazonaws_swf_simpleworkflowservice::ops::types::{
    CLOSE_STATUS_VALUES, START_CHILD_WORKFLOW_EXECUTION_FAILED_CAUSE_VALUES,
};

use super::{
    describe, event_of_type, event_types, modelled_event_type, poll, poll_token, respond, seed,
    start, DECIDER_LIST, WORKFLOW_TYPE,
};
use crate::workflow_execution_lifecycle::{i64_at, string_at, whole_history, Emulator};

/// The task list the parent runs of this suite are started on, so a decision task of a
/// parent is told apart from one of its child.
const PARENT_LIST: &str = "parent-deciders";

/// The task list a child of this suite waits for its own decider on, where a row names
/// one.
const CHILD_LIST: &str = "child-deciders";

/// One `StartChildWorkflowExecution` decision, and the event the service answers it with.
struct ChildStart {
    case: &'static str,
    /// The `workflowType` the decision names: the registered one, or a type the domain
    /// holds no registration of.
    workflow_type: (&'static str, &'static str),
    /// The `workflowId` the child would run under.
    workflow_id: &'static str,
    /// The task list the decision asks the child's decision tasks to wait on, when it
    /// names one at all.
    task_list: Option<&'static str>,
    /// Whether a run under `workflow_id` is started before the decision is taken, which
    /// is the collision `WORKFLOW_ALREADY_RUNNING` names.
    occupy_workflow_id: bool,
    /// The event the service records for this decision, which the parent's next decision
    /// task must carry.
    reported_event: &'static str,
    /// The modelled `cause` the report carries, for a decision the service could not
    /// start a run from.
    cause: Option<&'static str>,
}

fn child_starts() -> Vec<ChildStart> {
    vec![
        ChildStart {
            case: "a child of the registered type on a list of its own",
            workflow_type: WORKFLOW_TYPE,
            workflow_id: "child",
            task_list: Some(CHILD_LIST),
            occupy_workflow_id: false,
            reported_event: "ChildWorkflowExecutionStarted",
            cause: None,
        },
        ChildStart {
            case: "a child of the registered type on the workflow type's default list",
            workflow_type: WORKFLOW_TYPE,
            workflow_id: "child-on-the-parents-list",
            task_list: None,
            occupy_workflow_id: false,
            reported_event: "ChildWorkflowExecutionStarted",
            cause: None,
        },
        ChildStart {
            case: "a child of a type the domain never registered",
            workflow_type: ("never-registered", "9.9"),
            workflow_id: "child-of-a-phantom-type",
            task_list: Some(CHILD_LIST),
            occupy_workflow_id: false,
            reported_event: "StartChildWorkflowExecutionFailed",
            cause: Some("WORKFLOW_TYPE_DOES_NOT_EXIST"),
        },
        ChildStart {
            case: "a child whose workflowId is already running",
            workflow_type: WORKFLOW_TYPE,
            workflow_id: "already-running",
            task_list: Some(CHILD_LIST),
            occupy_workflow_id: true,
            reported_event: "StartChildWorkflowExecutionFailed",
            cause: Some("WORKFLOW_ALREADY_RUNNING"),
        },
    ]
}

/// The `control` every child-starting decision of this suite carries, so the report the
/// parent reads back is matched to the decision that asked for it.
const CONTROL: &str = "child-attempt";

/// The decision one row takes.
fn child_decision(row: &ChildStart) -> Value {
    let mut attributes = json!({
        "workflowType": { "name": row.workflow_type.0, "version": row.workflow_type.1 },
        "workflowId": row.workflow_id,
        "control": CONTROL,
    });
    if let Some(task_list) = row.task_list {
        attributes
            .as_object_mut()
            .expect("the attributes are an object")
            .insert("taskList".to_string(), json!({ "name": task_list }));
    }
    json!([{
        "decisionType": "StartChildWorkflowExecution",
        "startChildWorkflowExecutionDecisionAttributes": attributes,
    }])
}

/// The `eventType`s of the events one decision task was handed.
fn carried(task: &Value, case: &str) -> Vec<String> {
    task.pointer("/events")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: no events in {task:?}"))
        .iter()
        .map(|event| string_at(event, "/eventType"))
        .collect()
}

#[tokio::test]
async fn the_service_answer_to_a_child_start_reaches_the_parents_next_decision_task() {
    for (index, row) in child_starts().iter().enumerate() {
        modelled_event_type(row.case, row.reported_event);
        let emulator = Emulator::new();
        let domain = format!("child-reports-{index}");
        seed(&emulator, &domain).await;
        let parent_id = format!("parent-{index}");
        let parent = start(
            &emulator,
            row.case,
            &domain,
            &parent_id,
            json!({ "taskList": { "name": PARENT_LIST } }),
        )
        .await;
        if row.occupy_workflow_id {
            start(&emulator, row.case, &domain, row.workflow_id, json!({})).await;
        }
        let first = poll(&emulator, row.case, &domain, PARENT_LIST).await;
        let first_started = i64_at(&first, "/startedEventId");
        respond(
            &emulator,
            row.case,
            &string_at(&first, "/taskToken"),
            child_decision(row),
            json!({}),
        )
        .await;

        // The report is an event of the parent's own history, whichever way it went.
        let reported = event_of_type(
            &emulator,
            row.case,
            &domain,
            &parent_id,
            &parent,
            row.reported_event,
        )
        .await;
        if let Some(expected) = row.cause {
            // The attributes of an event live under the member named for its own event
            // type, lower-camel-cased and suffixed `EventAttributes`.
            let attributes = format!(
                "/{}{}EventAttributes",
                row.reported_event[..1].to_lowercase(),
                &row.reported_event[1..]
            );
            let cause = string_at(&reported, &format!("{attributes}/cause"));
            assert_eq!(
                (
                    cause.as_str(),
                    START_CHILD_WORKFLOW_EXECUTION_FAILED_CAUSE_VALUES
                        .contains(&cause.as_str()),
                ),
                (expected, true),
                "case {:?}: the report carries the modelled {expected:?} cause, got {reported:?}",
                row.case
            );
            assert_eq!(
                (
                    string_at(&reported, &format!("{attributes}/workflowId")),
                    string_at(&reported, &format!("{attributes}/control")),
                ),
                (row.workflow_id.to_string(), CONTROL.to_string()),
                "case {:?}: the report names the child the decision asked for, got {reported:?}",
                row.case
            );
            let seen = event_types(&emulator, &domain, &parent_id, &parent).await;
            assert!(
                !seen
                    .iter()
                    .any(|event| event == "ChildWorkflowExecutionStarted"),
                "case {:?}: no child started, so nothing reports one, got {seen:?}",
                row.case
            );
        }

        // Whichever way it went, the parent is asked to decide again, and the task it is
        // handed carries the report.
        let described = describe(&emulator, row.case, &domain, &parent_id, &parent).await;
        assert_eq!(
            (
                string_at(&described, "/executionInfo/executionStatus"),
                i64_at(&described, "/openCounts/openDecisionTasks"),
                i64_at(&described, "/openCounts/openChildWorkflowExecutions"),
            ),
            (
                "OPEN".to_string(),
                1,
                i64::from(row.cause.is_none()),
            ),
            "case {:?}: the parent stays open with one decision task to come, got {described:?}",
            row.case
        );
        let next = poll(&emulator, row.case, &domain, PARENT_LIST).await;
        assert_eq!(
            i64_at(&next, "/previousStartedEventId"),
            first_started,
            "case {:?}: the new task follows the one that asked for the child, got {next:?}",
            row.case
        );
        let events = carried(&next, row.case);
        assert!(
            events.iter().any(|event| event == row.reported_event),
            "case {:?}: the new decision task carries the {} report, got {events:?}",
            row.case,
            row.reported_event
        );
    }
}

/// One cancellation a parent addresses to its running child.
struct CancelCase {
    case: &'static str,
    /// Whether the decision names the child's `runId` as well as its `workflowId`; with
    /// no `runId` the decision addresses the one open run of that id.
    name_run_id: bool,
    /// The `details` the child's own `CancelWorkflowExecution` decision carries, which the
    /// parent reads back from the report.
    details: Option<&'static str>,
}

fn cancel_cases() -> Vec<CancelCase> {
    vec![
        CancelCase {
            case: "the decision names the child's runId and the child cancels with details",
            name_run_id: true,
            details: Some("winding down"),
        },
        CancelCase {
            case: "the decision names only the child's workflowId and the child cancels \
                   with no details",
            name_run_id: false,
            details: None,
        },
    ]
}

#[tokio::test]
async fn a_cancellation_a_parent_requests_reaches_the_child_and_is_reported_back() {
    for (index, row) in cancel_cases().iter().enumerate() {
        let emulator = Emulator::new();
        let domain = format!("child-cancel-{index}");
        seed(&emulator, &domain).await;
        let parent_id = format!("parent-{index}");
        let parent = start(
            &emulator,
            row.case,
            &domain,
            &parent_id,
            json!({ "taskList": { "name": PARENT_LIST } }),
        )
        .await;
        let token = poll_token(&emulator, row.case, &domain, PARENT_LIST).await;
        respond(
            &emulator,
            row.case,
            &token,
            json!([{
                "decisionType": "StartChildWorkflowExecution",
                "startChildWorkflowExecutionDecisionAttributes": {
                    "workflowType": { "name": WORKFLOW_TYPE.0, "version": WORKFLOW_TYPE.1 },
                    "workflowId": "child",
                    "taskList": { "name": CHILD_LIST },
                },
            }]),
            json!({}),
        )
        .await;
        let started = event_of_type(
            &emulator,
            row.case,
            &domain,
            &parent_id,
            &parent,
            "ChildWorkflowExecutionStarted",
        )
        .await;
        let child = string_at(
            &started,
            "/childWorkflowExecutionStartedEventAttributes/workflowExecution/runId",
        );

        // The child's start got the parent a decision task of its own, which is the one
        // the cancellation is decided in.
        let mut target = json!({ "workflowId": "child" });
        if row.name_run_id {
            target
                .as_object_mut()
                .expect("the attributes are an object")
                .insert("runId".to_string(), json!(child.clone()));
        }
        let token = poll_token(&emulator, row.case, &domain, PARENT_LIST).await;
        respond(
            &emulator,
            row.case,
            &token,
            json!([{
                "decisionType": "RequestCancelExternalWorkflowExecution",
                "requestCancelExternalWorkflowExecutionDecisionAttributes": target,
            }]),
            json!({}),
        )
        .await;

        // The child learns it was asked to cancel, while it is still open to decide on
        // it; the parent is told the request was delivered.
        let child_described = describe(&emulator, row.case, &domain, "child", &child).await;
        assert_eq!(
            (
                child_described
                    .pointer("/executionInfo/cancelRequested")
                    .and_then(Value::as_bool),
                string_at(&child_described, "/executionInfo/executionStatus"),
            ),
            (Some(true), "OPEN".to_string()),
            "case {:?}: the child is open with a cancellation requested, got {child_described:?}",
            row.case
        );
        let requested = event_of_type(
            &emulator,
            row.case,
            &domain,
            "child",
            &child,
            "WorkflowExecutionCancelRequested",
        )
        .await;
        assert_eq!(
            (
                string_at(
                    &requested,
                    "/workflowExecutionCancelRequestedEventAttributes/externalWorkflowExecution\
                     /workflowId"
                ),
                string_at(
                    &requested,
                    "/workflowExecutionCancelRequestedEventAttributes/externalWorkflowExecution\
                     /runId"
                ),
            ),
            (parent_id.clone(), parent.clone()),
            "case {:?}: the child is told which run asked, got {requested:?}",
            row.case
        );
        let delivered = event_of_type(
            &emulator,
            row.case,
            &domain,
            &parent_id,
            &parent,
            "ExternalWorkflowExecutionCancelRequested",
        )
        .await;
        assert_eq!(
            string_at(
                &delivered,
                "/externalWorkflowExecutionCancelRequestedEventAttributes/workflowExecution/runId"
            ),
            child,
            "case {:?}: the parent is told the request reached the child, got {delivered:?}",
            row.case
        );

        // The child's own decider answers the request, and what became of the child is an
        // event of the PARENT's history.
        let child_token = poll_token(&emulator, row.case, &domain, CHILD_LIST).await;
        let mut cancel_attributes = json!({});
        if let Some(details) = row.details {
            cancel_attributes
                .as_object_mut()
                .expect("the attributes are an object")
                .insert("details".to_string(), json!(details));
        }
        respond(
            &emulator,
            row.case,
            &child_token,
            json!([{
                "decisionType": "CancelWorkflowExecution",
                "cancelWorkflowExecutionDecisionAttributes": cancel_attributes,
            }]),
            json!({}),
        )
        .await;

        let child_described = describe(&emulator, row.case, &domain, "child", &child).await;
        let close_status = string_at(&child_described, "/executionInfo/closeStatus");
        assert_eq!(
            (
                string_at(&child_described, "/executionInfo/executionStatus"),
                close_status.as_str(),
                CLOSE_STATUS_VALUES.contains(&close_status.as_str()),
            ),
            ("CLOSED".to_string(), "CANCELED", true),
            "case {:?}: the child closed as cancelled, got {child_described:?}",
            row.case
        );

        let reported = event_of_type(
            &emulator,
            row.case,
            &domain,
            &parent_id,
            &parent,
            "ChildWorkflowExecutionCanceled",
        )
        .await;
        let member = "/childWorkflowExecutionCanceledEventAttributes";
        assert_eq!(
            (
                string_at(&reported, &format!("{member}/workflowExecution/workflowId")),
                string_at(&reported, &format!("{member}/workflowExecution/runId")),
                string_at(&reported, &format!("{member}/workflowType/name")),
                string_at(&reported, &format!("{member}/workflowType/version")),
                reported
                    .pointer(&format!("{member}/details"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            ),
            (
                "child".to_string(),
                child.clone(),
                WORKFLOW_TYPE.0.to_string(),
                WORKFLOW_TYPE.1.to_string(),
                row.details.map(str::to_string),
            ),
            "case {:?}: the parent is told its child cancelled, got {reported:?}",
            row.case
        );
        // The report names the child's two start events as the parent recorded them.
        let initiated = event_of_type(
            &emulator,
            row.case,
            &domain,
            &parent_id,
            &parent,
            "StartChildWorkflowExecutionInitiated",
        )
        .await;
        assert_eq!(
            (
                i64_at(&reported, &format!("{member}/initiatedEventId")),
                i64_at(&reported, &format!("{member}/startedEventId")),
            ),
            (
                i64_at(&initiated, "/eventId"),
                i64_at(&started, "/eventId"),
            ),
            "case {:?}: the report names the child's start events, got {reported:?}",
            row.case
        );

        let described = describe(&emulator, row.case, &domain, &parent_id, &parent).await;
        assert_eq!(
            (
                string_at(&described, "/executionInfo/executionStatus"),
                i64_at(&described, "/openCounts/openChildWorkflowExecutions"),
            ),
            ("OPEN".to_string(), 0),
            "case {:?}: the parent is open with no child in flight, got {described:?}",
            row.case
        );
        // Exactly one report, and exactly one delivery: a cancellation is requested once.
        let seen = whole_history(&emulator, &domain, &parent_id, &parent).await;
        let count = |event_type: &str| {
            seen.iter()
                .filter(|event| string_at(event, "/eventType") == event_type)
                .count()
        };
        assert_eq!(
            (
                count("ExternalWorkflowExecutionCancelRequested"),
                count("ChildWorkflowExecutionCanceled"),
            ),
            (1, 1),
            "case {:?}: the parent records each report once, got {:?}",
            row.case,
            event_types(&emulator, &domain, &parent_id, &parent).await
        );
    }
}

/// The suite's own constant is one of the task lists a seeded run can wait on, and the
/// parent list is not the seeded default — so a poll on one never answers for the other.
#[test]
fn the_parent_and_child_lists_are_not_the_seeded_default() {
    assert!(
        PARENT_LIST != DECIDER_LIST && CHILD_LIST != DECIDER_LIST,
        "the parent and child lists must differ from the seeded default {DECIDER_LIST:?}"
    );
}
