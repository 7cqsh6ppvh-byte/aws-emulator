// SPDX-License-Identifier: CC0-1.0

//! The `aws:loop` step, end to end: the steps one iteration runs, what decides whether
//! another one runs, and what a step inside the loop that leaves it does to the loop.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body — and reads the execution
//! back through `GetAutomationExecution`, so what is asserted is what a client sees.
//!
//! The rules under test:
//!
//! * a loop runs the steps its `Steps` declares ONCE PER ITERATION — once per value of its
//!   `Iterators`, or for as long as its `LoopCondition` holds — and never more than its
//!   `MaxIterations`; each materialised step reports the loop step as its
//!   `ParentStepDetails`, with the repetition it ran for;
//! * a failure the runbook continues past inside a loop is not the automation's, so the
//!   execution still reaches `Success`, and a step inside the loop that sends the walk
//!   OUTSIDE it leaves the loop step `Exited`;
//! * a runbook declaring an `aws:loop` whose `MaxIterations` is outside the published range
//!   is refused when the document is created, so a loop the service would not run is never
//!   stored.
//!
//! An automation is `Pending` until the service picks it up, so the cases move the clock to
//! that instant through the service's own state (`automation_step_actions::pick_up`) rather
//! than sleeping for it, and then read the execution until it has come to rest.

use serde_json::{json, Value};

use crate::automation_step_actions::{at_rest, pick_up, runbook, started, step, text};
use crate::parameter_store::{call, error_code, error_message, router_with_engine};

/// The step executions a loop materialised, in the order the report carries them: the ones
/// that report a parent step.
fn iterations(execution: &Value) -> Vec<Value> {
    execution["StepExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|step| !step["ParentStepDetails"].is_null())
        .collect()
}

/// `(step name, iteration, iterator value)` for each step a loop materialised.
fn parentage(execution: &Value) -> Vec<(String, i64, String)> {
    iterations(execution)
        .into_iter()
        .map(|step| {
            let parent = step["ParentStepDetails"].clone();
            (
                text(&step, "StepName"),
                parent["Iteration"].as_i64().unwrap_or_default(),
                parent["IteratorValue"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// A runbook whose one top-level step is a loop over `body`, with the loop inputs `inputs`
/// declares beside its `Steps`.
fn loop_runbook(inputs: Value, body: Value) -> Value {
    let mut loop_inputs = inputs.as_object().cloned().unwrap_or_default();
    loop_inputs.insert("Steps".to_string(), body);
    json!({
        "schemaVersion": "0.3",
        "mainSteps": [{
            "name": "cycle",
            "action": "aws:loop",
            "inputs": Value::Object(loop_inputs),
        }],
    })
}

/// One body step that does nothing but take an instant: an `aws:sleep` of no span at all.
fn tick(name: &str) -> Value {
    json!({"name": name, "action": "aws:sleep", "inputs": {"Duration": "PT0S"}})
}

/// One row of the iteration table: the loop's inputs beside its `Steps`, the body it runs,
/// and the `(step, iteration, iterator value)` triples the report must carry.
struct LoopRow {
    case: &'static str,
    inputs: Value,
    body: Value,
    expected: Vec<(&'static str, i64, &'static str)>,
}

/// A loop runs its body once per iteration, and reports each materialised step under the
/// loop step it ran inside.
#[tokio::test]
async fn a_loop_runs_its_body_once_per_iteration() {
    let (router, engine) = router_with_engine();

    // One row per axis the rule generalises over: how many values the loop iterates over,
    // how many steps one iteration runs, what bounds the count (the values, the maximum,
    // the condition), and a loop that runs no iteration at all.
    let rows = vec![
        LoopRow {
            case: "one value",
            inputs: json!({"Iterators": ["alpha"]}),
            body: json!([tick("inner")]),
            expected: vec![("inner", 1, "alpha")],
        },
        LoopRow {
            case: "several values",
            inputs: json!({"Iterators": ["alpha", "beta", "gamma"]}),
            body: json!([tick("inner")]),
            expected: vec![
                ("inner", 1, "alpha"),
                ("inner", 2, "beta"),
                ("inner", 3, "gamma"),
            ],
        },
        LoopRow {
            case: "several steps per iteration",
            inputs: json!({"Iterators": ["alpha", "beta"]}),
            body: json!([tick("first"), tick("second")]),
            expected: vec![
                ("first", 1, "alpha"),
                ("second", 1, "alpha"),
                ("first", 2, "beta"),
                ("second", 2, "beta"),
            ],
        },
        LoopRow {
            case: "more values than MaxIterations admits",
            inputs: json!({"Iterators": ["alpha", "beta", "gamma"], "MaxIterations": 2}),
            body: json!([tick("inner")]),
            expected: vec![("inner", 1, "alpha"), ("inner", 2, "beta")],
        },
        LoopRow {
            case: "MaxIterations at the published maximum",
            inputs: json!({"Iterators": ["alpha"], "MaxIterations": 100}),
            body: json!([tick("inner")]),
            expected: vec![("inner", 1, "alpha")],
        },
        LoopRow {
            case: "no value to iterate over",
            inputs: json!({"Iterators": []}),
            body: json!([tick("inner")]),
            expected: vec![],
        },
        LoopRow {
            case: "a condition that holds for one iteration",
            inputs: json!({
                "LoopCondition": {"Variable": "{{ Keep }}", "StringEquals": "once"},
                "MaxIterations": 1,
            }),
            body: json!([tick("inner")]),
            expected: vec![("inner", 1, "")],
        },
        LoopRow {
            case: "a condition that never holds",
            inputs: json!({
                "LoopCondition": {"Variable": "{{ Keep }}", "StringEquals": "never"},
                "MaxIterations": 5,
            }),
            body: json!([tick("inner")]),
            expected: vec![],
        },
    ];

    for LoopRow {
        case,
        inputs,
        body,
        expected,
    } in rows
    {
        let name = format!(
            "Loop-{}",
            case.chars()
                .map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '-' })
                .collect::<String>()
        );
        let mut content = loop_runbook(inputs, body);
        content["parameters"] = json!({"Keep": {"type": "String", "default": "once"}});
        runbook(&router, &name, &content).await;
        let id = started(&router, case, &json!({"DocumentName": name})).await;
        pick_up(&engine);
        let execution = at_rest(&router, case, &id).await;

        assert_eq!(
            text(&execution, "AutomationExecutionStatus"),
            "Success",
            "case {case:?}: expected the loop to run to Success, got {execution}"
        );
        let expected: Vec<(String, i64, String)> = expected
            .into_iter()
            .map(|(step, iteration, value)| {
                (step.to_string(), iteration, value.to_string())
            })
            .collect();
        assert_eq!(
            parentage(&execution),
            expected,
            "case {case:?}: expected the iterations the loop declares, got {execution}"
        );
        let cycle = step(&execution, "cycle");
        assert_eq!(
            text(&cycle, "StepStatus"),
            "Success",
            "case {case:?}: expected the loop step itself to end Success, got {cycle}"
        );
    }
}

/// A failure inside a loop is a failure of that step: the loop keeps iterating and what the
/// automation does is what the failing step's own flow members say.
#[tokio::test]
async fn a_failure_inside_a_loop_is_that_steps_own_failure() {
    let (router, engine) = router_with_engine();

    // (case, the flow members the failing body step declares, the execution's status, the
    // loop step's own status, the status the step AFTER the loop comes to, the body steps the
    // loop materialised and the status each came to)
    let rows = vec![
        (
            "a body step the runbook continues past",
            json!({"onFailure": "Continue"}),
            "Success",
            "Success",
            "Success",
            vec![
                ("read", 1, "Failed"),
                ("after", 1, "Success"),
                ("read", 2, "Failed"),
                ("after", 2, "Success"),
            ],
        ),
        (
            "a body step the runbook continues past that it also calls critical",
            json!({"onFailure": "Continue", "isCritical": true}),
            "Failed",
            "Success",
            "Success",
            vec![
                ("read", 1, "Failed"),
                ("after", 1, "Success"),
                ("read", 2, "Failed"),
                ("after", 2, "Success"),
            ],
        ),
        (
            "a body step nothing continues past",
            json!({}),
            "Failed",
            "Exited",
            "Pending",
            vec![("read", 1, "Failed"), ("after", 1, "Pending")],
        ),
    ];

    for (case, flow, expected, expected_loop, expected_after, expected_body) in rows {
        let name = format!(
            "LoopFailure-{}",
            case.chars()
                .map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '-' })
                .collect::<String>()
        );
        // The body's first step fails: it calls an API on a parameter no client stored.
        let mut failing = json!({
            "name": "read",
            "action": "aws:executeAwsApi",
            "inputs": {"Service": "ssm", "Api": "GetParameter", "Name": "/loop/absent"},
        });
        for (member, value) in flow.as_object().cloned().unwrap_or_default() {
            failing[member] = value;
        }
        let mut content = loop_runbook(
            json!({"Iterators": ["alpha", "beta"]}),
            json!([failing, tick("after")]),
        );
        // One step of the runbook's own after the loop, so what the loop did to the walk is
        // visible.
        content["mainSteps"]
            .as_array_mut()
            .expect("the runbook declares a list of steps")
            .push(tick("done"));
        runbook(&router, &name, &content).await;
        let id = started(&router, case, &json!({"DocumentName": name})).await;
        pick_up(&engine);
        let execution = at_rest(&router, case, &id).await;

        assert_eq!(
            text(&execution, "AutomationExecutionStatus"),
            expected,
            "case {case:?}: expected the execution to end {expected}, got {execution}"
        );
        let expected_body: Vec<(String, i64, String)> = expected_body
            .into_iter()
            .map(|(step, iteration, status)| (step.to_string(), iteration, status.to_string()))
            .collect();
        assert_eq!(
            iterations(&execution)
                .into_iter()
                .map(|step| {
                    (
                        text(&step, "StepName"),
                        step["ParentStepDetails"]["Iteration"].as_i64().unwrap_or_default(),
                        text(&step, "StepStatus"),
                    )
                })
                .collect::<Vec<(String, i64, String)>>(),
            expected_body,
            "case {case:?}: expected the iterations the loop ran, got {execution}"
        );
        assert_eq!(
            text(&step(&execution, "cycle"), "StepStatus"),
            expected_loop,
            "case {case:?}: expected the loop step to report {expected_loop}, got {execution}"
        );
        assert_eq!(
            text(&step(&execution, "done"), "StepStatus"),
            expected_after,
            "case {case:?}: expected the step after the loop to report {expected_after}, got \
             {execution}"
        );
    }
}

/// A step inside a loop that sends the walk OUTSIDE it leaves the loop step `Exited`, and a
/// loop nothing leaves early ends `Success`.
#[tokio::test]
async fn a_loop_a_step_inside_it_leaves_reports_exited() {
    let (router, engine) = router_with_engine();

    // (case, the value the inner branch decides on, the loop step's own status, the status
    // the step after the loop must carry)
    let rows = vec![
        ("a branch that jumps out of the loop", "leave", "Exited", "Success"),
        ("a branch that stays in the loop", "stay", "Success", "Success"),
    ];

    for (case, decision, expected_loop, expected_after) in rows {
        let name = format!(
            "LoopExit-{}",
            case.chars()
                .map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '-' })
                .collect::<String>()
        );
        let mut content = json!({
            "schemaVersion": "0.3",
            "parameters": {"Decide": {"type": "String", "default": decision}},
            "mainSteps": [
                {
                    "name": "cycle",
                    "action": "aws:loop",
                    "inputs": {
                        "Iterators": ["alpha", "beta"],
                        "Steps": [
                            {
                                "name": "decide",
                                "action": "aws:branch",
                                "inputs": {
                                    "Choices": [{
                                        "NextStep": "done",
                                        "Variable": "{{ Decide }}",
                                        "StringEquals": "leave",
                                    }],
                                },
                            },
                        ],
                    },
                },
                {"name": "done", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}},
            ],
        });
        content["description"] = json!(case);
        runbook(&router, &name, &content).await;
        let id = started(&router, case, &json!({"DocumentName": name})).await;
        pick_up(&engine);
        let execution = at_rest(&router, case, &id).await;

        assert_eq!(
            text(&execution, "AutomationExecutionStatus"),
            "Success",
            "case {case:?}: expected the execution to reach Success, got {execution}"
        );
        let cycle = step(&execution, "cycle");
        assert_eq!(
            text(&cycle, "StepStatus"),
            expected_loop,
            "case {case:?}: expected the loop step to report {expected_loop}, got {cycle}"
        );
        let after = step(&execution, "done");
        assert_eq!(
            text(&after, "StepStatus"),
            expected_after,
            "case {case:?}: expected the step after the loop to report {expected_after}, got \
             {after}"
        );
    }
}

/// A runbook whose `aws:loop` declares a `MaxIterations` outside the published range is
/// refused when the document is created; one inside it is stored.
#[tokio::test]
async fn a_loop_whose_max_iterations_is_out_of_range_is_refused_at_creation() {
    let (router, _engine) = router_with_engine();

    // The published range is 1..=100 (the `aws:loop` input reference), so the rows are both
    // bounds, one value past each of them, and a value that is no count at all.
    let rows: Vec<(&str, Value, bool)> = vec![
        ("the lowest value the range admits", json!(1), true),
        ("the highest value the range admits", json!(100), true),
        ("one below the range", json!(0), false),
        ("one above the range", json!(101), false),
        ("far above the range", json!(1000), false),
        ("a count written as text", json!("50"), true),
        ("no count at all", json!("many"), false),
    ];

    for (case, declared, admitted) in rows {
        let name = format!(
            "LoopCap-{}",
            case.chars()
                .map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '-' })
                .collect::<String>()
        );
        let content = loop_runbook(
            json!({"Iterators": ["alpha"], "MaxIterations": declared.clone()}),
            json!([tick("inner")]),
        );
        let (status, body) = call(
            &router,
            "CreateDocument",
            &json!({
                "Name": name,
                "DocumentType": "Automation",
                "Content": content.to_string(),
            }),
        )
        .await;
        if admitted {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the runbook to be created, got {status} with {body}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&body)),
            (400, "InvalidDocumentContent".to_string()),
            "case {case:?}: expected the create to be refused as invalid content, got {status} \
             with {body}"
        );
        let provided = match &declared {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        assert_eq!(
            error_message(&body),
            format!(
                "In step cycle, the 'MaxIterations' input must be at least 1 and not greater \
                 than 100. Provided value was {provided}."
            ),
            "case {case:?}: expected the refusal to name the step and the value it was given, \
             got {body}"
        );
    }
}
