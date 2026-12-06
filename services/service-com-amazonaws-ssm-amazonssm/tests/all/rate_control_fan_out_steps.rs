// SPDX-License-Identifier: CC0-1.0

//! What a RATE-CONTROLLED automation reports as its own step executions.
//!
//! The rule under test, asserted over a TABLE of starts rather than the one a recording
//! happened to make: an automation started with `Targets` and a `TargetParameterName` runs
//! one child execution per resolved target value, so the PARENT's `StepExecutions` are the
//! fan-out rather than the runbook's steps — one entry per resolved target, whose `Action` is
//! the Automation action that runs a secondary automation (`aws:executeAutomation`, inside
//! `StepExecution$Action`'s `^aws:[a-zA-Z]{3,40}$`), whose `StepName` is the target's own
//! value, and whose `Inputs` ("fully-resolved values passed into the step before execution")
//! are the target parameter bound to that value. The runbook's own steps are reported by each
//! CHILD, which is what walks them.
//!
//! The rows differ along what the rule generalises over: how many targets the start resolves,
//! how the targets resolve (a value list and a registered node), how many of them run at once
//! (`MaxConcurrency`), and what the target parameter is called.
//!
//! The service owes a started automation one transition a span after the start
//! (`automation::PICKUP_DELAY`); the cases that look past it move the clock through the
//! service's own state ([`pick_up`]) and then read until the walk settles, rather than
//! waiting for a span to pass.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! and an `awsJson1_1` body through the multi-service router.

use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::{
    ComAmazonawsSsmAmazonssmState, ManagedNodeRecord, RESOURCE_TYPE_EC2_INSTANCE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, router_with_engine, REGION};

/// The Automation action that runs a secondary automation, which is the action a
/// rate-controlled parent's fan-out steps perform. From the Systems Manager Automation action
/// reference.
const EXECUTE_AUTOMATION: &str = "aws:executeAutomation";

/// How many reads a case makes before giving up on the walk settling: the parent releases its
/// children in batches of `MaxConcurrency`, and each read materialises what the clock owes at
/// that instant, so a case reads until the parent is terminal rather than waiting for a span.
const READS_UNTIL_SETTLED: usize = 12;

/// An EC2 node id a case registers so a target criterion other than a value list resolves to
/// it (the modelled `InstanceId` pattern admits an 8-character suffix).
const EC2_NODE: &str = "i-0abc1234";

/// A string member of a response body.
fn text(body: &Value, member: &str) -> String {
    body[member].as_str().unwrap_or("<unset>").to_string()
}

/// Create an Automation runbook of `name` declaring the parameter `parameter`, asserting it
/// succeeded.
async fn runbook(router: &MultiServiceRouter, name: &str, parameter: &str) {
    let content = json!({
        "schemaVersion": "0.3",
        "description": "two steps, walked once per target",
        "parameters": {parameter: {"type": "String"}},
        "mainSteps": [
            {"name": "first", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}},
            {"name": "second", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}, "isEnd": true},
        ],
    });
    let (status, created) = call(
        router,
        "CreateDocument",
        &json!({
            "Name": name,
            "DocumentType": "Automation",
            "Content": content.to_string(),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the runbook {name} must be created first, got {status} with {created}"
    );
}

/// Start an automation, asserting it succeeded, and answering the execution id it minted.
async fn started(router: &MultiServiceRouter, case: &str, body: &Value) -> String {
    let (status, response) = call(router, "StartAutomationExecution", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {response}"
    );
    text(&response, "AutomationExecutionId")
}

/// Read one execution back, asserting the read succeeded.
async fn read(router: &MultiServiceRouter, case: &str, execution_id: &str) -> Value {
    let (status, response) = call(
        router,
        "GetAutomationExecution",
        &json!({"AutomationExecutionId": execution_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {response}"
    );
    response["AutomationExecution"].clone()
}

/// Let the clock reach the pickup every execution of the Region is waiting for.
///
/// ONE fixed instant, well before anything this suite starts: every execution a call moves is
/// moved to the SAME instant, so the order a report ordered by start time reads the released
/// children in is their own order and not an artefact of how fast the host ran.
fn pick_up(engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
    let mut store = state.lock();
    for ((held, _), execution) in store.automation_executions.iter_mut() {
        if held == REGION && execution.runnable_at.is_some() {
            execution.runnable_at = Some(SystemTime::UNIX_EPOCH);
        }
    }
}

/// The ids of the children one parent started, in the order the store holds them.
fn children_of(engine: &Arc<engine::InMemoryEngine>, parent_id: &str) -> Vec<String> {
    engine
        .state::<ComAmazonawsSsmAmazonssmState>()
        .lock()
        .automation_execution(REGION, parent_id)
        .map(|parent| parent.children.clone())
        .unwrap_or_default()
}

/// Each step of an execution as `(name, action)`, in the order the read reports them.
fn named_steps(execution: &Value) -> Vec<(String, String)> {
    execution["StepExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|step| (text(step, "StepName"), text(step, "Action")))
        .collect()
}

/// One row of the table: a rate-controlled start, and the target values it resolves to.
struct Row {
    case: &'static str,
    /// The name of the runbook parameter the targets are bound to.
    parameter: &'static str,
    /// The start's `Targets`.
    targets: Value,
    /// How many targets run at once.
    concurrency: &'static str,
    /// The values the targets resolve to, in order.
    values: Vec<&'static str>,
}

/// RULE: a rate-controlled parent reports ONE fan-out step per resolved target —
/// `aws:executeAutomation`, named by the target's value, carrying the target parameter bound
/// to that value — and the runbook's own steps are reported by the children.
#[tokio::test]
async fn a_rate_controlled_parent_reports_one_fan_out_step_per_target() {
    let (router, engine) = router_with_engine();
    runbook(&router, "PerTarget", "Node").await;
    runbook(&router, "OtherName", "RateControlledTargetValue").await;
    // A criterion that is not a value list, so the rule is not keyed to how the targets were
    // spelled: a registered node resolves to its own id.
    assert!(
        engine
            .state::<ComAmazonawsSsmAmazonssmState>()
            .lock()
            .insert_managed_node(
                REGION,
                ManagedNodeRecord::registering(
                    EC2_NODE,
                    RESOURCE_TYPE_EC2_INSTANCE,
                    SystemTime::UNIX_EPOCH
                )
            ),
        "a seeded node must carry the node id it is stored under"
    );

    let rows = vec![
        Row {
            case: "one target value",
            parameter: "Node",
            targets: json!([{"Key": "ParameterValues", "Values": ["alpha"]}]),
            concurrency: "1",
            values: vec!["alpha"],
        },
        Row {
            case: "three target values, all at once",
            parameter: "Node",
            targets: json!([{"Key": "ParameterValues", "Values": ["a", "b", "c"]}]),
            concurrency: "3",
            values: vec!["a", "b", "c"],
        },
        Row {
            case: "three target values, one at a time",
            parameter: "Node",
            targets: json!([{"Key": "ParameterValues", "Values": ["d", "e", "f"]}]),
            concurrency: "1",
            values: vec!["d", "e", "f"],
        },
        Row {
            case: "a target parameter of another name",
            parameter: "RateControlledTargetValue",
            targets: json!([{"Key": "ParameterValues", "Values": ["only"]}]),
            concurrency: "1",
            values: vec!["only"],
        },
        Row {
            case: "a registered node rather than a value list",
            parameter: "Node",
            targets: json!([{"Key": "InstanceIds", "Values": [EC2_NODE]}]),
            concurrency: "1",
            values: vec![EC2_NODE],
        },
    ];

    for row in rows {
        let Row {
            case,
            parameter,
            targets,
            concurrency,
            values,
        } = row;
        let document = if parameter == "Node" {
            "PerTarget"
        } else {
            "OtherName"
        };
        let parent_id = started(
            &router,
            case,
            &json!({
                "DocumentName": document,
                "TargetParameterName": parameter,
                "MaxConcurrency": concurrency,
                "Targets": targets,
            }),
        )
        .await;

        // Straight after the start, before the service picks anything up: the fan-out, one
        // step per resolved target, in the order the targets resolved.
        let parent = read(&router, case, &parent_id).await;
        assert_eq!(
            named_steps(&parent),
            values
                .iter()
                .map(|value| ((*value).to_string(), EXECUTE_AUTOMATION.to_string()))
                .collect::<Vec<(String, String)>>(),
            "case {case:?}: expected one {EXECUTE_AUTOMATION} step named after each target, \
             got {parent}"
        );
        // "Fully-resolved values passed into the step before execution": the target
        // parameter bound to that step's own target value, and nothing else.
        assert_eq!(
            parent["StepExecutions"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|step| step["Inputs"].clone())
                .collect::<Vec<Value>>(),
            values
                .iter()
                .map(|value| json!({parameter: value}))
                .collect::<Vec<Value>>(),
            "case {case:?}: expected each fan-out step to carry its resolved target \
             parameter, got {parent}"
        );

        // Then let the clock reach every pickup and read until the walk settles: each
        // fan-out step reports where the child it invoked got to.
        pick_up(&engine);
        let mut parent = read(&router, case, &parent_id).await;
        for _ in 0..READS_UNTIL_SETTLED {
            if text(&parent, "AutomationExecutionStatus") == "Success" {
                break;
            }
            pick_up(&engine);
            parent = read(&router, case, &parent_id).await;
        }
        assert_eq!(
            text(&parent, "AutomationExecutionStatus"),
            "Success",
            "case {case:?}: expected every child to succeed, got {parent}"
        );
        assert_eq!(
            parent["StepExecutions"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|step| (text(step, "StepName"), text(step, "StepStatus")))
                .collect::<Vec<(String, String)>>(),
            values
                .iter()
                .map(|value| ((*value).to_string(), "Success".to_string()))
                .collect::<Vec<(String, String)>>(),
            "case {case:?}: expected each fan-out step to report where its child got to, \
             got {parent}"
        );

        // The runbook's own steps are the CHILDREN's: one child per target, each walking the
        // two steps the runbook declares.
        let children = children_of(&engine, &parent_id);
        assert_eq!(
            children.len(),
            values.len(),
            "case {case:?}: expected one child per resolved target, got {children:?}"
        );
        for child_id in &children {
            let child = read(&router, case, child_id).await;
            assert_eq!(
                named_steps(&child),
                vec![
                    ("first".to_string(), "aws:sleep".to_string()),
                    ("second".to_string(), "aws:sleep".to_string()),
                ],
                "case {case:?}: expected the child to report the runbook's own steps, got \
                 {child}"
            );
            assert!(
                values.contains(&text(&child, "Target").as_str()),
                "case {case:?}: expected the child to run for one of the targets, got {child}"
            );
        }

        // The step report and the execution read agree about the parent's steps.
        let (status, report) = call(
            &router,
            "DescribeAutomationStepExecutions",
            &json!({"AutomationExecutionId": parent_id}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeAutomationStepExecutions, got \
             {status} with {report}"
        );
        assert_eq!(
            named_steps(&report),
            named_steps(&parent),
            "case {case:?}: expected both reads to report the same steps, got {report}"
        );
    }
}

/// RULE, the negative control: an automation that resolves NO target is not rate-controlled,
/// so it walks the runbook itself and reports the runbook's own steps.
///
/// The rows differ along how a start can carry no targets at all and along the parameter it
/// supplies instead, so the fan-out is keyed to the rate control rather than to the runbook.
#[tokio::test]
async fn an_automation_with_no_targets_reports_the_runbooks_own_steps() {
    let (router, engine) = router_with_engine();
    runbook(&router, "PerTarget", "Node").await;

    let rows: Vec<(&str, Value)> = vec![
        (
            "a start that names no target member at all",
            json!({"DocumentName": "PerTarget", "Parameters": {"Node": ["one"]}}),
        ),
        (
            "a start that names its parameter through a target map",
            json!({"DocumentName": "PerTarget", "TargetMaps": [{"Node": ["one"]}]}),
        ),
    ];

    for (case, body) in rows {
        let id = started(&router, case, &body).await;
        pick_up(&engine);
        let execution = read(&router, case, &id).await;
        assert_eq!(
            named_steps(&execution),
            vec![
                ("first".to_string(), "aws:sleep".to_string()),
                ("second".to_string(), "aws:sleep".to_string()),
            ],
            "case {case:?}: expected the runbook's own steps, got {execution}"
        );
        assert!(
            children_of(&engine, &id).is_empty(),
            "case {case:?}: expected an execution that fanned out over nothing to have \
             started no child"
        );
    }
}
