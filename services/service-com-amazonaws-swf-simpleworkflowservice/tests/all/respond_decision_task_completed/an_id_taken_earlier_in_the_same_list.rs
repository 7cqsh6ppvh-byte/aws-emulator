// SPDX-License-Identifier: CC0-1.0

//! One `RespondDecisionTaskCompleted` call whose decision list takes the SAME id twice
//! for new work of the run.
//!
//! The rule every case here asserts: a decision that gives the run work to wait on takes
//! an id for that work — an activity task's `activityId`, a timer's `timerId`, a Lambda
//! task's `id` — and a later decision of the same list naming an id an earlier decision
//! of that list already took is refused with that decision's own "already in use" cause
//! (`ACTIVITY_ID_ALREADY_IN_USE`, `TIMER_ID_ALREADY_IN_USE`, `ID_ALREADY_IN_USE`) instead
//! of being applied, whatever became of the work the id was taken for in the meantime: a
//! decider composes one list from ONE history, so two pieces of work under one id in a
//! single list leave the results of both impossible to tell apart. A decision naming an
//! id nothing took is applied as asked.
//!
//! The rows vary what the rule generalises over: which kind of work the id names, whether
//! the work the id was taken for is still in flight when the duplicate is applied (the
//! list cancels it, or its own invocation already failed), how many decisions separate the
//! two uses of the id, and the control rows whose later decisions all name free ids.

use serde_json::{json, Value};
use service_com_amazonaws_swf_simpleworkflowservice::ops::types::{
    SCHEDULE_ACTIVITY_TASK_FAILED_CAUSE_VALUES, SCHEDULE_LAMBDA_FUNCTION_FAILED_CAUSE_VALUES,
    START_TIMER_FAILED_CAUSE_VALUES,
};

use super::{
    activity_defaults, describe, event_types, poll_token, register_activity_type, respond, seed,
    start, ACTIVITY_TYPE, DECIDER_LIST,
};
use crate::workflow_execution_lifecycle::{i64_at, string_at, whole_history, Emulator};

/// The id both of a row's first two work-giving decisions take.
const TAKEN_ID: &str = "taken-id";

/// The id the row's last work-giving decision takes, which nothing else in the list did.
const FREE_ID: &str = "free-id";

/// One decision list that takes an id twice, and what the run's history must hold
/// afterwards.
struct Row {
    case: &'static str,
    /// Whether the run is started with a `lambdaRole`, so a Lambda task it schedules has
    /// a role to assume and stays in flight past the decision that scheduled it.
    lambda_role: bool,
    /// Whether the row's domain registers [`ACTIVITY_TYPE`], which its activity tasks are
    /// scheduled of.
    register_activity: bool,
    decisions: Vec<Value>,
    /// The event a decision that TOOK the id recorded, and the ids it carries in order —
    /// one per decision of the list that was applied.
    scheduled_event: &'static str,
    scheduled_member: &'static str,
    scheduled_ids: Vec<&'static str>,
    /// The `*Failed` event a refused decision of this kind records — the one event type a
    /// control row must hold NONE of, and a refusing row exactly one of.
    failure_event: &'static str,
    /// What the refused duplicate's failure must carry, or `None` for a control row,
    /// where no decision was refused.
    refusal: Option<Refusal>,
}

/// The refusal one row expects: where the `*Failed` event's attributes live, the modelled
/// catalogue its `cause` is one of, and that cause.
struct Refusal {
    member: &'static str,
    causes: &'static [&'static str],
    cause: &'static str,
}

/// A `ScheduleLambdaFunction` decision taking `id` for the one function name this suite
/// schedules.
fn schedule_lambda(id: &str) -> Value {
    json!({
        "decisionType": "ScheduleLambdaFunction",
        "scheduleLambdaFunctionDecisionAttributes": { "id": id, "name": "summarise" },
    })
}

/// A `StartTimer` decision taking `timer_id`, with a delay long enough that the timer
/// cannot fire while the case reads the history back.
fn start_timer(timer_id: &str) -> Value {
    json!({
        "decisionType": "StartTimer",
        "startTimerDecisionAttributes": {
            "timerId": timer_id,
            "startToFireTimeout": "3600",
        },
    })
}

/// A `CancelTimer` decision releasing `timer_id`.
fn cancel_timer(timer_id: &str) -> Value {
    json!({
        "decisionType": "CancelTimer",
        "cancelTimerDecisionAttributes": { "timerId": timer_id },
    })
}

/// A `ScheduleActivityTask` decision taking `activity_id` for this suite's activity type,
/// every other value coming from the type's registered defaults.
fn schedule_activity(activity_id: &str) -> Value {
    json!({
        "decisionType": "ScheduleActivityTask",
        "scheduleActivityTaskDecisionAttributes": {
            "activityId": activity_id,
            "activityType": { "name": ACTIVITY_TYPE.0, "version": ACTIVITY_TYPE.1 },
        },
    })
}

/// A `RequestCancelActivityTask` decision releasing `activity_id`: a task no worker has
/// been handed is cancelled outright, so the id's work is out of flight before the
/// duplicate below is applied.
fn cancel_activity(activity_id: &str) -> Value {
    json!({
        "decisionType": "RequestCancelActivityTask",
        "requestCancelActivityTaskDecisionAttributes": { "activityId": activity_id },
    })
}

/// A `RecordMarker` decision, which takes no id and gives the run no work: the filler
/// that separates the two uses of one id in a row.
fn record_marker(name: &str) -> Value {
    json!({
        "decisionType": "RecordMarker",
        "recordMarkerDecisionAttributes": { "markerName": name },
    })
}

fn rows() -> Vec<Row> {
    vec![
        // The run carries no `lambdaRole`, so the task the first decision scheduled has no
        // role to assume and its own start failure is recorded before the duplicate is
        // applied: the id is taken all the same.
        Row {
            case: "a Lambda id reused after the first task could not start",
            lambda_role: false,
            register_activity: false,
            decisions: vec![
                schedule_lambda(TAKEN_ID),
                schedule_lambda(TAKEN_ID),
                schedule_lambda(FREE_ID),
            ],
            scheduled_event: "LambdaFunctionScheduled",
            scheduled_member: "lambdaFunctionScheduledEventAttributes",
            scheduled_ids: vec![TAKEN_ID, FREE_ID],
            failure_event: "ScheduleLambdaFunctionFailed",
            refusal: Some(Refusal {
                member: "scheduleLambdaFunctionFailedEventAttributes",
                causes: SCHEDULE_LAMBDA_FUNCTION_FAILED_CAUSE_VALUES,
                cause: "ID_ALREADY_IN_USE",
            }),
        },
        // Two markers between the two uses: the claim lasts for the whole list, not just
        // for the decision after it.
        Row {
            case: "a Lambda id reused two decisions later",
            lambda_role: true,
            register_activity: false,
            decisions: vec![
                schedule_lambda(TAKEN_ID),
                record_marker("first"),
                record_marker("second"),
                schedule_lambda(TAKEN_ID),
                schedule_lambda(FREE_ID),
            ],
            scheduled_event: "LambdaFunctionScheduled",
            scheduled_member: "lambdaFunctionScheduledEventAttributes",
            scheduled_ids: vec![TAKEN_ID, FREE_ID],
            failure_event: "ScheduleLambdaFunctionFailed",
            refusal: Some(Refusal {
                member: "scheduleLambdaFunctionFailedEventAttributes",
                causes: SCHEDULE_LAMBDA_FUNCTION_FAILED_CAUSE_VALUES,
                cause: "ID_ALREADY_IN_USE",
            }),
        },
        // The same list cancels the timer before starting one under its id again.
        Row {
            case: "a timer id reused after the same list cancelled the timer",
            lambda_role: false,
            register_activity: false,
            decisions: vec![
                start_timer(TAKEN_ID),
                cancel_timer(TAKEN_ID),
                start_timer(TAKEN_ID),
                start_timer(FREE_ID),
            ],
            scheduled_event: "TimerStarted",
            scheduled_member: "timerStartedEventAttributes",
            scheduled_ids: vec![TAKEN_ID, FREE_ID],
            failure_event: "StartTimerFailed",
            refusal: Some(Refusal {
                member: "startTimerFailedEventAttributes",
                causes: START_TIMER_FAILED_CAUSE_VALUES,
                cause: "TIMER_ID_ALREADY_IN_USE",
            }),
        },
        // The same list cancels the activity task — nobody was handed it, so it is
        // cancelled outright — before scheduling one under its id again.
        Row {
            case: "an activity id reused after the same list cancelled the task",
            lambda_role: false,
            register_activity: true,
            decisions: vec![
                schedule_activity(TAKEN_ID),
                cancel_activity(TAKEN_ID),
                schedule_activity(TAKEN_ID),
                schedule_activity(FREE_ID),
            ],
            scheduled_event: "ActivityTaskScheduled",
            scheduled_member: "activityTaskScheduledEventAttributes",
            scheduled_ids: vec![TAKEN_ID, FREE_ID],
            failure_event: "ScheduleActivityTaskFailed",
            refusal: Some(Refusal {
                member: "scheduleActivityTaskFailedEventAttributes",
                causes: SCHEDULE_ACTIVITY_TASK_FAILED_CAUSE_VALUES,
                cause: "ACTIVITY_ID_ALREADY_IN_USE",
            }),
        },
        // The control rows: every work-giving decision names an id of its own, so the
        // whole list is applied.
        Row {
            case: "three Lambda tasks under three ids",
            lambda_role: false,
            register_activity: false,
            decisions: vec![
                schedule_lambda(TAKEN_ID),
                schedule_lambda(FREE_ID),
                schedule_lambda("third-id"),
            ],
            scheduled_event: "LambdaFunctionScheduled",
            scheduled_member: "lambdaFunctionScheduledEventAttributes",
            scheduled_ids: vec![TAKEN_ID, FREE_ID, "third-id"],
            failure_event: "ScheduleLambdaFunctionFailed",
            refusal: None,
        },
        Row {
            case: "two timers under two ids, one of them cancelled",
            lambda_role: false,
            register_activity: false,
            decisions: vec![
                start_timer(TAKEN_ID),
                cancel_timer(TAKEN_ID),
                start_timer(FREE_ID),
            ],
            scheduled_event: "TimerStarted",
            scheduled_member: "timerStartedEventAttributes",
            scheduled_ids: vec![TAKEN_ID, FREE_ID],
            failure_event: "StartTimerFailed",
            refusal: None,
        },
    ]
}

/// The `id` each event of `event_type` carries, in the order the history holds them. The
/// member is `id` for a Lambda task, `timerId` for a timer and `activityId` for an
/// activity task, which is why the pointer comes from the row.
fn ids_of(events: &[Value], event_type: &str, member: &str, id_member: &str) -> Vec<String> {
    events
        .iter()
        .filter(|event| string_at(event, "/eventType") == event_type)
        .map(|event| string_at(event, &format!("/{member}/{id_member}")))
        .collect()
}

/// Which member of a scheduling event's attributes carries the id that event's decision
/// took.
fn id_member(scheduled_event: &str) -> &'static str {
    match scheduled_event {
        "LambdaFunctionScheduled" => "id",
        "TimerStarted" => "timerId",
        "ActivityTaskScheduled" => "activityId",
        other => panic!("no id member is known for {other:?}"),
    }
}

#[tokio::test]
async fn an_id_an_earlier_decision_of_the_same_list_took_is_already_in_use() {
    for (index, row) in rows().iter().enumerate() {
        let emulator = Emulator::new();
        let domain = format!("taken-ids-{index}");
        seed(&emulator, &domain).await;
        if row.register_activity {
            register_activity_type(
                &emulator,
                row.case,
                &domain,
                ACTIVITY_TYPE,
                activity_defaults(&format!("{domain}-activities")),
            )
            .await;
        }
        let workflow_id = format!("run-{index}");
        let extra = if row.lambda_role {
            json!({ "lambdaRole": format!("arn:aws:iam::123456789012:role/{domain}") })
        } else {
            json!({})
        };
        let run_id = start(&emulator, row.case, &domain, &workflow_id, extra).await;
        let token = poll_token(&emulator, row.case, &domain, DECIDER_LIST).await;
        respond(
            &emulator,
            row.case,
            &token,
            Value::Array(row.decisions.clone()),
            json!({}),
        )
        .await;

        let events = whole_history(&emulator, &domain, &workflow_id, &run_id).await;
        let taken = ids_of(
            &events,
            row.scheduled_event,
            row.scheduled_member,
            id_member(row.scheduled_event),
        );
        assert_eq!(
            taken, row.scheduled_ids,
            "case {:?}: expected work scheduled under the ids {:?}, got {taken:?} in {:?}",
            row.case,
            row.scheduled_ids,
            event_types(&emulator, &domain, &workflow_id, &run_id).await
        );

        let completed_event_id = events
            .iter()
            .find(|event| string_at(event, "/eventType") == "DecisionTaskCompleted")
            .map(|event| i64_at(event, "/eventId"))
            .unwrap_or_else(|| panic!("case {:?}: no DecisionTaskCompleted event", row.case));
        match &row.refusal {
            Some(refusal) => {
                let failures: Vec<&Value> = events
                    .iter()
                    .filter(|event| string_at(event, "/eventType") == row.failure_event)
                    .collect();
                assert_eq!(
                    failures.len(),
                    1,
                    "case {:?}: exactly the one duplicate decision is refused, got {:?}",
                    row.case,
                    event_types(&emulator, &domain, &workflow_id, &run_id).await
                );
                let failure = failures[0];
                let cause = string_at(failure, &format!("/{}/cause", refusal.member));
                assert_eq!(
                    (cause.as_str(), refusal.causes.contains(&cause.as_str())),
                    (refusal.cause, true),
                    "case {:?}: the refusal carries the modelled {:?} cause, got {failure:?}",
                    row.case,
                    refusal.cause
                );
                assert_eq!(
                    string_at(
                        failure,
                        &format!("/{}/{}", refusal.member, id_member(row.scheduled_event)),
                    ),
                    TAKEN_ID,
                    "case {:?}: the refusal names the id the decision asked for, got {failure:?}",
                    row.case
                );
                assert_eq!(
                    i64_at(
                        failure,
                        &format!("/{}/decisionTaskCompletedEventId", refusal.member),
                    ),
                    completed_event_id,
                    "case {:?}: the refusal names the completion that carried the decision, \
                     got {failure:?}",
                    row.case
                );
            }
            None => {
                let seen = event_types(&emulator, &domain, &workflow_id, &run_id).await;
                assert!(
                    !seen.iter().any(|event| event == row.failure_event),
                    "case {:?}: a list whose ids are all free records no {}, got {seen:?}",
                    row.case,
                    row.failure_event
                );
            }
        }

        // A refused decision leaves the run the decider's to finish.
        let described = describe(&emulator, row.case, &domain, &workflow_id, &run_id).await;
        assert_eq!(
            string_at(&described, "/executionInfo/executionStatus"),
            "OPEN",
            "case {:?}: the run stays open, got {described:?}",
            row.case
        );
    }
}
