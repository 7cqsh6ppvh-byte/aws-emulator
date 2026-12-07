// SPDX-License-Identifier: CC0-1.0

//! The value one iteration of an `aws:loop` step runs for, end to end: how a step INSIDE the
//! loop reads it, and what the loop and the execution come to when an iteration fails or
//! leaves the loop.
//!
//! RULE: an `aws:loop` step binds the value of the iteration it is running under its OWN
//! name — `{{ <loop step>.CurrentIteratorValue }}` — for every step of its body, so an inner
//! step's inputs resolve to that iteration's item; the binding belongs to the loop step, so a
//! step inside nested loops resolves one such reference per enclosing loop and a step outside
//! every loop resolves none.
//!
//! What that makes observable, and what the rows below assert beside it: an inner step runs
//! once per item with that item's own inputs, so an inner `aws:executeScript` that raises only
//! for one item is `Failed` for THAT iteration alone — carrying the script's own exception
//! text — while the other iterations are `Success`, and with `onFailure` `Continue` the loop
//! step and the execution still end `Success`; an inner `aws:executeAwsApi` applies its own
//! side effect once per item; and an inner `aws:branch` that jumps to a step OUTSIDE the loop
//! leaves the loop step `Exited` with the items after the jump never processed.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body — and reads the execution
//! back through `GetAutomationExecution`, so what is asserted is what a client sees. The side
//! effects an inner API step makes are read back through Parameter Store's own operations.
//!
//! An automation is `Pending` until the service picks it up, so the cases move the clock to
//! that instant through the service's own state (`automation_step_actions::pick_up`) rather
//! than sleeping for it, and then read the execution until it has come to rest.

use serde_json::{json, Value};

use crate::automation_step_actions::{at_rest, pick_up, runbook, started, step, text};
use crate::parameter_store::{call, router_with_engine};

/// The reference a step inside a loop reads the item its iteration is running for by, under
/// the loop step `loop_step`'s own name (the `aws:loop` action reference).
fn iterator_value(loop_step: &str) -> String {
    format!("{{{{ {loop_step}.CurrentIteratorValue }}}}")
}

/// `(step name, iteration, iterator value, step status)` for every step execution a loop
/// materialised, in the order the read reports them.
fn iterations(execution: &Value) -> Vec<(String, i64, String, String)> {
    execution["StepExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|step| !step["ParentStepDetails"].is_null())
        .map(|step| {
            let parent = step["ParentStepDetails"].clone();
            (
                text(&step, "StepName"),
                parent["Iteration"].as_i64().unwrap_or_default(),
                parent["IteratorValue"].as_str().unwrap_or_default().to_string(),
                text(&step, "StepStatus"),
            )
        })
        .collect()
}

/// The `FailureMessage` of the step execution of `name` at `iteration`, or the empty string
/// when it carries none.
fn failure_message(execution: &Value, name: &str, iteration: i64) -> String {
    execution["StepExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|step| {
            text(step, "StepName") == name
                && step["ParentStepDetails"]["Iteration"].as_i64() == Some(iteration)
        })
        .map(|step| step["FailureMessage"].as_str().unwrap_or_default().to_string())
        .unwrap_or_default()
}

/// A document name for one row: the case with everything a document name may not carry
/// replaced (`CreateDocument`'s `Name` pattern, `^[a-zA-Z0-9_\-.]{3,128}$`).
fn document_name(prefix: &str, case: &str) -> String {
    let case: String = case
        .chars()
        .map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '-' })
        .collect();
    format!("{prefix}-{case}")
}

/// A script that answers the item it was handed, and raises for the one item `refused` names.
///
/// The text it raises with is the script's OWN, which is what the failing iteration's
/// `FailureMessage` has to carry.
fn refusing_script(refused: &str) -> String {
    format!(
        "def entry(events, context):\n    \
             item = events['item']\n    \
             if item == {refused:?}:\n        \
                 raise Exception('item ' + item + ' is refused')\n    \
             return {{'item': item}}\n"
    )
}

/// The text the script above raises for the item it refuses.
fn refusal_text(item: &str) -> String {
    format!("item {item} is refused")
}

/// One row of the per-iteration table: the items the loop iterates over, the item its inner
/// script refuses, and what each iteration must then come to.
struct ScriptRow {
    case: &'static str,
    items: Vec<&'static str>,
    refused: &'static str,
    /// `(iteration, iterator value, step status)` for each iteration, in order.
    expected: Vec<(i64, &'static str, &'static str)>,
}

/// RULE: each iteration runs the body with ITS OWN item, so only the iteration whose item the
/// script refuses is `Failed`, and the loop step and the run still reach `Success`.
///
/// The rows differ along how many items the loop iterates over and which of them is refused —
/// the first, a middle one and the last — rather than the one runbook a recorded unit ran.
#[tokio::test]
async fn each_iteration_runs_the_body_with_its_own_item() {
    let (router, engine) = router_with_engine();

    let rows = vec![
        ScriptRow {
            case: "three items, the middle one refused",
            items: vec!["alpha", "beta", "gamma"],
            refused: "beta",
            expected: vec![
                (1, "alpha", "Success"),
                (2, "beta", "Failed"),
                (3, "gamma", "Success"),
            ],
        },
        ScriptRow {
            case: "the first item refused",
            items: vec!["alpha", "beta"],
            refused: "alpha",
            expected: vec![(1, "alpha", "Failed"), (2, "beta", "Success")],
        },
        ScriptRow {
            case: "the last item refused",
            items: vec!["one", "two", "three", "four"],
            refused: "four",
            expected: vec![
                (1, "one", "Success"),
                (2, "two", "Success"),
                (3, "three", "Success"),
                (4, "four", "Failed"),
            ],
        },
        ScriptRow {
            case: "one item, refused by nothing",
            items: vec!["only"],
            refused: "no-item-of-this-loop",
            expected: vec![(1, "only", "Success")],
        },
    ];

    for ScriptRow {
        case,
        items,
        refused,
        expected,
    } in rows
    {
        let name = document_name("LoopItem", case);
        let content = json!({
            "schemaVersion": "0.3",
            "mainSteps": [
                {
                    "name": "each",
                    "action": "aws:loop",
                    "inputs": {
                        "Iterators": items,
                        "Steps": [{
                            "name": "handle",
                            "action": "aws:executeScript",
                            "onFailure": "Continue",
                            "inputs": {
                                "Runtime": "python3.11",
                                "Handler": "entry",
                                "Script": refusing_script(refused),
                                "InputPayload": {"item": iterator_value("each")},
                            },
                        }],
                    },
                },
                {"name": "after", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}},
            ],
        });
        runbook(&router, &name, &content).await;
        let id = started(&router, case, &json!({"DocumentName": name})).await;
        pick_up(&engine);
        let execution = at_rest(&router, case, &id).await;

        let expected: Vec<(String, i64, String, String)> = expected
            .iter()
            .map(|(iteration, value, status)| {
                (
                    "handle".to_string(),
                    *iteration,
                    (*value).to_string(),
                    (*status).to_string(),
                )
            })
            .collect();
        let reported = iterations(&execution);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the iterations {expected:?}, got {reported:?}"
        );
        // The failing iteration — where there is one — carries the script's OWN text.
        if let Some((iteration, item, _)) = expected
            .iter()
            .find(|(_, _, _, status)| status == "Failed")
            .map(|(_, iteration, item, status)| (*iteration, item.clone(), status.clone()))
        {
            let says = failure_message(&execution, "handle", iteration);
            let expected_text = refusal_text(&item);
            assert!(
                says.contains(&expected_text),
                "case {case:?}: expected iteration {iteration}'s failure to carry \
                 {expected_text:?}, got {says:?}"
            );
        }
        // A failure the runbook continues past is that iteration's alone: the loop step, the
        // step after it and the execution are all `Success`.
        let statuses = (
            text(&step(&execution, "each"), "StepStatus"),
            text(&step(&execution, "after"), "StepStatus"),
            text(&execution, "AutomationExecutionStatus"),
        );
        assert_eq!(
            statuses,
            (
                "Success".to_string(),
                "Success".to_string(),
                "Success".to_string()
            ),
            "case {case:?}: expected the loop, the step after it and the run to succeed, got \
             {statuses:?} in {execution}"
        );
    }
}

/// Every parameter Parameter Store holds under `/loop/`, by name.
async fn written(router: &smithy_server_runtime::MultiServiceRouter, prefix: &str) -> Vec<String> {
    let (status, response) = call(
        router,
        "GetParametersByPath",
        &json!({"Path": prefix, "Recursive": true}),
    )
    .await;
    assert_eq!(
        status, 200,
        "the parameters a loop wrote must be readable, got {status} with {response}"
    );
    let mut names: Vec<String> = response["Parameters"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|parameter| text(parameter, "Name"))
        .collect();
    names.sort();
    names
}

/// RULE: an inner `aws:executeAwsApi` step applies ITS OWN iteration's side effect, and an
/// inner `aws:branch` that jumps outside the loop leaves the loop step `Exited` with the
/// items after the jump never processed.
///
/// The rows differ along which item the inner branch jumps out on — none of them, the first,
/// a middle one — so the row that jumps on no item is the positive control for the rows that
/// do.
#[tokio::test]
async fn a_loop_writes_one_side_effect_per_item_and_reports_exited_when_it_is_left() {
    // (case, the item the inner branch leaves the loop on, the loop step's own status, the
    // items the loop must have written)
    let rows: Vec<(&str, &str, &str, Vec<&str>)> = vec![
        (
            "a loop no item leaves early",
            "none-of-them",
            "Success",
            vec!["alpha", "beta", "gamma"],
        ),
        (
            "a loop left on its middle item",
            "beta",
            "Exited",
            vec!["alpha", "beta"],
        ),
        (
            "a loop left on its first item",
            "alpha",
            "Exited",
            vec!["alpha"],
        ),
    ];

    for (case, leave_after, expected_loop, expected_written) in rows {
        // One emulator per row, so what the row's own loop wrote is all that is held.
        let (router, engine) = router_with_engine();
        let name = document_name("LoopVisit", case);
        let prefix = "/loop";
        let content = json!({
            "schemaVersion": "0.3",
            "parameters": {"LeaveAfter": {"type": "String", "default": leave_after}},
            "mainSteps": [
                {
                    "name": "visit",
                    "action": "aws:loop",
                    "inputs": {
                        "Iterators": ["alpha", "beta", "gamma"],
                        "Steps": [
                            {
                                "name": "write",
                                "action": "aws:executeAwsApi",
                                "inputs": {
                                    "Service": "ssm",
                                    "Api": "PutParameter",
                                    "Name": format!("{prefix}/{}", iterator_value("visit")),
                                    "Value": iterator_value("visit"),
                                    "Type": "String",
                                    "Overwrite": true,
                                },
                            },
                            {
                                "name": "maybe",
                                "action": "aws:branch",
                                "inputs": {
                                    "Choices": [{
                                        "NextStep": "wrapup",
                                        "Variable": iterator_value("visit"),
                                        "StringEquals": "{{ LeaveAfter }}",
                                    }],
                                },
                            },
                        ],
                    },
                },
                {"name": "wrapup", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}},
            ],
        });
        runbook(&router, &name, &content).await;
        let id = started(&router, case, &json!({"DocumentName": name})).await;
        pick_up(&engine);
        let execution = at_rest(&router, case, &id).await;

        let statuses = (
            text(&execution, "AutomationExecutionStatus"),
            text(&step(&execution, "visit"), "StepStatus"),
            text(&step(&execution, "wrapup"), "StepStatus"),
        );
        assert_eq!(
            statuses,
            (
                "Success".to_string(),
                expected_loop.to_string(),
                "Success".to_string()
            ),
            "case {case:?}: expected the run, the loop and the step after it to report \
             {expected_loop:?}, got {statuses:?} in {execution}"
        );
        let expected_written: Vec<String> = expected_written
            .iter()
            .map(|item| format!("{prefix}/{item}"))
            .collect();
        let held = written(&router, prefix).await;
        assert_eq!(
            held, expected_written,
            "case {case:?}: expected one parameter per item the loop visited \
             ({expected_written:?}), got {held:?}"
        );
    }
}

/// RULE, the binding's scope: nested loops each bind the item of their own iteration under
/// their own name, and a step OUTSIDE every loop resolves no such reference at all — the
/// reference then fails the step that carries it, as any unresolvable reference does.
#[tokio::test]
async fn each_loop_binds_its_own_item_and_a_step_outside_every_loop_binds_none() {
    let (router, engine) = router_with_engine();

    // A loop inside a loop, whose inner body writes a parameter named from BOTH items, and a
    // step after the loops that reads the outer loop's item from outside it.
    let case = "an inner loop inside an outer one";
    let content = json!({
        "schemaVersion": "0.3",
        "mainSteps": [
            {
                "name": "outer",
                "action": "aws:loop",
                "inputs": {
                    "Iterators": ["a", "b"],
                    "Steps": [{
                        "name": "inner",
                        "action": "aws:loop",
                        "inputs": {
                            "Iterators": ["1", "2"],
                            "Steps": [{
                                "name": "write",
                                "action": "aws:executeAwsApi",
                                "inputs": {
                                    "Service": "ssm",
                                    "Api": "PutParameter",
                                    "Name": format!(
                                        "/nested/{}{}",
                                        iterator_value("outer"),
                                        iterator_value("inner"),
                                    ),
                                    "Value": iterator_value("inner"),
                                    "Type": "String",
                                    "Overwrite": true,
                                },
                            }],
                        },
                    }],
                },
            },
        ],
    });
    runbook(&router, "LoopNested", &content).await;
    let id = started(&router, case, &json!({"DocumentName": "LoopNested"})).await;
    pick_up(&engine);
    let execution = at_rest(&router, case, &id).await;
    assert_eq!(
        text(&execution, "AutomationExecutionStatus"),
        "Success",
        "case {case:?}: expected the nested loops to run to Success, got {execution}"
    );
    let held = written(&router, "/nested").await;
    let expected: Vec<String> = ["a1", "a2", "b1", "b2"]
        .iter()
        .map(|pair| format!("/nested/{pair}"))
        .collect();
    assert_eq!(
        held, expected,
        "case {case:?}: expected one parameter per pair of items ({expected:?}), got {held:?}"
    );

    // The other direction: the same reference in a step the loop does not run is a reference
    // to nothing, so it fails that step rather than resolving to an item of some iteration.
    let case = "the reference read from outside the loop";
    let content = json!({
        "schemaVersion": "0.3",
        "mainSteps": [
            {
                "name": "cycle",
                "action": "aws:loop",
                "inputs": {
                    "Iterators": ["alpha"],
                    "Steps": [{
                        "name": "tick",
                        "action": "aws:sleep",
                        "inputs": {"Duration": "PT0S"},
                    }],
                },
            },
            {
                "name": "outside",
                "action": "aws:executeAwsApi",
                "inputs": {
                    "Service": "ssm",
                    "Api": "PutParameter",
                    "Name": "/outside/item",
                    "Value": iterator_value("cycle"),
                    "Type": "String",
                },
            },
        ],
    });
    runbook(&router, "LoopOutside", &content).await;
    let id = started(&router, case, &json!({"DocumentName": "LoopOutside"})).await;
    pick_up(&engine);
    let execution = at_rest(&router, case, &id).await;
    let outside = step(&execution, "outside");
    assert_eq!(
        text(&outside, "StepStatus"),
        "Failed",
        "case {case:?}: expected the step outside the loop to resolve no item, got {execution}"
    );
    assert!(
        written(&router, "/outside").await.is_empty(),
        "case {case:?}: a step that resolved no item must have written nothing"
    );
}
