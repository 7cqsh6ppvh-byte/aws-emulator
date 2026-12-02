// SPDX-License-Identifier: CC0-1.0

//! The decisions of a completed decision task that the DECIDER's own IAM policies do not
//! allow, end to end over this service's wire.
//!
//! The rule: "if an IAM policy grants permission to use `RespondDecisionTaskCompleted`, it
//! can express permissions for the list of decisions in the `decisions` parameter. Each of
//! the decisions has one or more parameters, much like a regular API call … you can express
//! permissions on decisions as if they were actual API calls"
//! (`smithy_query(query="doc",shape="RespondDecisionTaskCompleted")`). So each decision is
//! authorized on its own, under the pseudo-action `swf:<decisionType>` against the domain
//! the run lives in, and one the decider may not take is NOT applied: the run's history
//! records that decision's own `*Failed` event with `cause=OPERATION_NOT_PERMITTED` — "if
//! `cause` is set to `OPERATION_NOT_PERMITTED`, the decision failed because it lacked
//! sufficient permissions" — naming the `DecisionTaskCompleted` event of the call that
//! carried it. The call itself is still answered 200: the divergence lives in the history.
//!
//! It is a module of the `RespondDecisionTaskCompleted` suite because that is the operation
//! whose decision list it drives, and it uses the same harness — here with the IAM and STS
//! services mounted beside this one ([`Emulator::with_identity_services`]), so the documents
//! this service decides on are the ones `CreateRole` + `PutRolePolicy` wrote and the
//! principal is the session `AssumeRole` minted.
//!
//! The rows span what the rule generalises over: which decision type was returned — one
//! whose failure names a marker, one that names a timer, one that names an activity task and
//! one that closes the run — and whether the decider's policy allows that pseudo-action at
//! all. The operation-level half of the same rule (every API action, and the condition keys
//! that narrow a grant) is pinned across services by
//! `core/router/tests/all/swf_identity_authorization.rs`, which needs IAM and STS beside
//! several operations of this service at once.

use serde_json::{json, Value};

use super::super::workflow_execution_lifecycle::{
    error_code, full_defaults, seeded, string_at, xml_element, Emulator, REGION,
};

/// The workflow type the run in this module is started with.
const WORKFLOW_TYPE: (&str, &str) = ("unpermitted-wf", "1.0");

/// The activity type the `ScheduleActivityTask` row names.
const ACTIVITY_TYPE: (&str, &str) = ("unpermitted-activity", "1.0");

/// The task list the run's decision tasks wait in.
const DECIDER_LIST: &str = "unpermitted-deciders";

/// The modelled cause of a decision that lacked permission — the only value
/// `RecordMarkerFailedCause` holds, and one of every other decision's own `*FailedCause`
/// (`smithy_query(query="shape",shape="RecordMarkerFailedCause")`).
const OPERATION_NOT_PERMITTED: &str = "OPERATION_NOT_PERMITTED";

/// The ARN of the domain the decisions below are authorized against, as this service's own
/// builder spells it.
fn domain_resource(domain: &str) -> String {
    service_com_amazonaws_swf_simpleworkflowservice::state::domain_arn(REGION, domain)
}

/// A policy document allowing each of `actions` on `resource`, and nothing else.
fn allow_each(actions: &[String], resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": resource }],
    })
    .to_string()
}

/// The IAM action an operation — or a decision's pseudo-action — of this service publishes.
fn action_of(name: &str) -> String {
    format!("swf:{name}")
}

/// Create an IAM role carrying `policy`, assume it through STS, and answer the session's
/// access key id — the credential a decider below signs with.
async fn decider_key(emulator: &Emulator, role_name: &str, policy: &str) -> String {
    let account = engine::emulator_account_id();
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": format!("arn:aws:iam::{account}:root") },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    emulator
        .query(
            "iam",
            "2010-05-08",
            "CreateRole",
            &[
                ("RoleName", role_name.to_string()),
                ("AssumeRolePolicyDocument", trust),
            ],
        )
        .await;
    emulator
        .query(
            "iam",
            "2010-05-08",
            "PutRolePolicy",
            &[
                ("RoleName", role_name.to_string()),
                ("PolicyName", "inline".to_string()),
                ("PolicyDocument", policy.to_string()),
            ],
        )
        .await;
    let assumed = emulator
        .query(
            "sts",
            "2011-06-15",
            "AssumeRole",
            &[
                (
                    "RoleArn",
                    format!("arn:aws:iam::{account}:role/{role_name}"),
                ),
                ("RoleSessionName", "decider".to_string()),
            ],
        )
        .await;
    xml_element(&assumed, "AccessKeyId")
}

/// Poll the run's decision task as `access_key_id` and answer the `taskToken` it was handed.
async fn poll_as(emulator: &Emulator, case: &str, access_key_id: &str, domain: &str) -> String {
    let (status, body) = emulator
        .call_as(
            access_key_id,
            "PollForDecisionTask",
            &json!({ "domain": domain, "taskList": { "name": DECIDER_LIST } }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the decider's own poll must be served, got {status} with {body:?}"
    );
    let token = string_at(&body, "/taskToken");
    assert!(
        !token.is_empty(),
        "case {case:?}: a decision task must be waiting, got {body:?}"
    );
    token
}

/// The whole stored history of the run, read back as the account itself.
async fn history(
    emulator: &Emulator,
    case: &str,
    domain: &str,
    workflow_id: &str,
    run_id: &str,
) -> Vec<Value> {
    let body = emulator
        .ok(
            case,
            "GetWorkflowExecutionHistory",
            &json!({
                "domain": domain,
                "execution": { "workflowId": workflow_id, "runId": run_id },
            }),
        )
        .await;
    body["events"].as_array().cloned().unwrap_or_default()
}

/// The `eventType`s of `events`, in the order the history holds them.
fn types_of(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|event| {
            event["eventType"]
                .as_str()
                .unwrap_or("<no eventType>")
                .to_string()
        })
        .collect()
}

/// The `HistoryEvent` member a `*Failed` event carries its attributes in: the event type's
/// own name with a lowercase first letter, as every attributes member of that shape is named.
fn attributes_member(event_type: &str) -> String {
    let mut characters = event_type.chars();
    let first = characters.next().unwrap_or_default().to_ascii_lowercase();
    format!("{first}{}EventAttributes", characters.as_str())
}

#[tokio::test]
async fn an_unpermitted_decision_records_its_failed_event_instead_of_being_applied() {
    let emulator = Emulator::with_identity_services();
    let domain = "unpermitted-decisions";
    let workflow_id = "unpermitted-run";
    seeded(
        &emulator,
        domain,
        domain,
        WORKFLOW_TYPE,
        full_defaults(DECIDER_LIST, "TERMINATE"),
    )
    .await;
    emulator
        .ok(
            domain,
            "RegisterActivityType",
            &json!({
                "domain": domain,
                "name": ACTIVITY_TYPE.0,
                "version": ACTIVITY_TYPE.1,
                "defaultTaskList": { "name": "unpermitted-workers" },
                "defaultTaskScheduleToStartTimeout": "60",
                "defaultTaskScheduleToCloseTimeout": "600",
                "defaultTaskStartToCloseTimeout": "300",
            }),
        )
        .await;
    let started = emulator
        .ok(
            domain,
            "StartWorkflowExecution",
            &json!({
                "domain": domain,
                "workflowId": workflow_id,
                "workflowType": { "name": WORKFLOW_TYPE.0, "version": WORKFLOW_TYPE.1 },
            }),
        )
        .await;
    let run_id = string_at(&started, "/runId");

    // The decider of the recorded case: allowed to take a decision task and to answer it,
    // and nothing else — so every decision it returns is one its policy does not allow.
    let resource = domain_resource(domain);
    let withheld = decider_key(
        &emulator,
        "unpermitted-decider",
        &allow_each(
            &[
                action_of("PollForDecisionTask"),
                action_of("RespondDecisionTaskCompleted"),
            ],
            &resource,
        ),
    )
    .await;
    // The same principal, asking for an action its policy does not carry: the gate in front
    // of the handlers refuses it, which is what makes the rows below a test of the DECISION
    // pseudo-action rather than of the caller resolution.
    let (status, refused) = emulator
        .call_as(&withheld, "DescribeDomain", &json!({ "name": domain }))
        .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "AccessDeniedException"),
        "the decider's policy carries no swf:DescribeDomain, got {status} with {refused:?}"
    );

    // One row per decision type whose modelled `*FailedCause` carries
    // `OPERATION_NOT_PERMITTED`: the decision, the event it must record instead, and the
    // event it must NOT have recorded.
    let rows: Vec<(&str, Value, &str, &str)> = vec![
        (
            "a marker",
            json!({
                "decisionType": "RecordMarker",
                "recordMarkerDecisionAttributes": { "markerName": "withheld-marker" },
            }),
            "RecordMarkerFailed",
            "MarkerRecorded",
        ),
        (
            "a timer",
            json!({
                "decisionType": "StartTimer",
                "startTimerDecisionAttributes": {
                    "timerId": "withheld-timer",
                    "startToFireTimeout": "600",
                },
            }),
            "StartTimerFailed",
            "TimerStarted",
        ),
        (
            "an activity task",
            json!({
                "decisionType": "ScheduleActivityTask",
                "scheduleActivityTaskDecisionAttributes": {
                    "activityId": "withheld-activity",
                    "activityType": { "name": ACTIVITY_TYPE.0, "version": ACTIVITY_TYPE.1 },
                },
            }),
            "ScheduleActivityTaskFailed",
            "ActivityTaskScheduled",
        ),
        (
            "a closing decision",
            json!({
                "decisionType": "CompleteWorkflowExecution",
                "completeWorkflowExecutionDecisionAttributes": {},
            }),
            "CompleteWorkflowExecutionFailed",
            "WorkflowExecutionCompleted",
        ),
    ];

    for (case, decision, failed_event, applied_event) in &rows {
        let token = poll_as(&emulator, case, &withheld, domain).await;
        let (status, answered) = emulator
            .call_as(
                &withheld,
                "RespondDecisionTaskCompleted",
                &json!({ "taskToken": token, "decisions": [decision] }),
            )
            .await;
        assert_eq!(
            (status, &answered),
            (200, &json!({})),
            "case {case:?}: the call itself answers the modelled empty body — the refusal is \
             in the history"
        );

        let events = history(&emulator, case, domain, workflow_id, &run_id).await;
        let types = types_of(&events);
        let completed_event_id = events
            .iter()
            .filter(|event| event["eventType"] == json!("DecisionTaskCompleted"))
            .filter_map(|event| event["eventId"].as_i64())
            .next_back()
            .unwrap_or_else(|| panic!("case {case:?}: the completion must be recorded"));
        let failed: Vec<&Value> = events
            .iter()
            .filter(|event| event["eventType"] == json!(*failed_event))
            .collect();
        assert_eq!(
            failed.len(),
            1,
            "case {case:?}: expected exactly one {failed_event}, got {types:?}"
        );
        let attributes = &failed[0][attributes_member(failed_event)];
        assert_eq!(
            attributes["cause"],
            json!(OPERATION_NOT_PERMITTED),
            "case {case:?}: expected the modelled cause of a decision lacking permission, got \
             {attributes}"
        );
        assert_eq!(
            attributes["decisionTaskCompletedEventId"].as_i64(),
            Some(completed_event_id),
            "case {case:?}: the failure must name the DecisionTaskCompleted event of its own \
             call, got {attributes}"
        );
        assert!(
            !types.contains(&(*applied_event).to_string()),
            "case {case:?}: an unpermitted decision must not be applied, got {types:?}"
        );
    }

    // The decision's own parameters travel on the failure, so a decider can tell WHICH
    // decision was refused.
    let events = history(
        &emulator,
        "the marker's failure",
        domain,
        workflow_id,
        &run_id,
    )
    .await;
    let marker_failed = events
        .iter()
        .find(|event| event["eventType"] == json!("RecordMarkerFailed"))
        .expect("the marker's failure is recorded");
    assert_eq!(
        marker_failed["recordMarkerFailedEventAttributes"]["markerName"],
        json!("withheld-marker"),
        "the failure must name the decision's own markerName, got {marker_failed}"
    );
    let timer_failed = events
        .iter()
        .find(|event| event["eventType"] == json!("StartTimerFailed"))
        .expect("the timer's failure is recorded");
    assert_eq!(
        timer_failed["startTimerFailedEventAttributes"]["timerId"],
        json!("withheld-timer"),
        "the failure must name the decision's own timerId, got {timer_failed}"
    );

    // The run is still OPEN: the closing decision was refused rather than applied.
    let described = emulator
        .ok(
            "the run after the refusals",
            "DescribeWorkflowExecution",
            &json!({
                "domain": domain,
                "execution": { "workflowId": workflow_id, "runId": &run_id },
            }),
        )
        .await;
    assert_eq!(
        described["executionInfo"]["executionStatus"],
        json!("OPEN"),
        "an unpermitted closing decision leaves the run open, got {described}"
    );

    // The SAME decision from a decider whose policy DOES allow that pseudo-action is
    // applied: the marker is recorded, and no further failure is.
    let permitted = decider_key(
        &emulator,
        "permitted-decider",
        &allow_each(
            &[
                action_of("PollForDecisionTask"),
                action_of("RespondDecisionTaskCompleted"),
                action_of("RecordMarker"),
            ],
            &resource,
        ),
    )
    .await;
    let token = poll_as(&emulator, "a permitted marker", &permitted, domain).await;
    let (status, answered) = emulator
        .call_as(
            &permitted,
            "RespondDecisionTaskCompleted",
            &json!({
                "taskToken": token,
                "decisions": [{
                    "decisionType": "RecordMarker",
                    "recordMarkerDecisionAttributes": { "markerName": "permitted-marker" },
                }],
            }),
        )
        .await;
    assert_eq!(
        (status, &answered),
        (200, &json!({})),
        "the permitted decider's own answer must be served"
    );
    let types = types_of(
        &history(
            &emulator,
            "a permitted marker",
            domain,
            workflow_id,
            &run_id,
        )
        .await,
    );
    assert!(
        types.contains(&"MarkerRecorded".to_string()),
        "a permitted decision must be applied, got {types:?}"
    );
    assert_eq!(
        types
            .iter()
            .filter(|event_type| *event_type == "RecordMarkerFailed")
            .count(),
        1,
        "the permitted marker records no further failure, got {types:?}"
    );
}
