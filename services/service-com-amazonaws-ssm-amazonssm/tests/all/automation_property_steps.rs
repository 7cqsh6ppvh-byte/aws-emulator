// SPDX-License-Identifier: CC0-1.0

//! The two Automation step actions that read ONE property of ONE resource, end to end: the
//! `aws:assertAwsResourceProperty` step that asserts it and the
//! `aws:waitForAwsResourceProperty` step that waits for it.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body — and the property each
//! step reads is read through the API the step names, over the emulator's own in-process
//! callback, so what a step asserts is state a client really stored.
//!
//! The rules under test:
//!
//! * an `aws:assertAwsResourceProperty` step CALLS the `Service`/`Api` it names with the
//!   step's other inputs as that API's parameters, reads the value at its
//!   `PropertySelector`, and succeeds when that value is among its `DesiredValues` — and
//!   FAILS, with the property mismatch Systems Manager words and the verification details
//!   that go with it, when it is not;
//! * an `aws:waitForAwsResourceProperty` step reads the same way but WAITS: the execution
//!   stays `InProgress` and the steps after it `Pending` until the property is at a desired
//!   value, and it reaches `Success` once a client has put it there;
//! * a step whose call the API REFUSES fails at the invocation of that call: the refusal the
//!   called service worded is what its `FailureMessage` carries and what its
//!   `FailureDetails` report under `VerificationErrorMessage`.
//!
//! An automation is `Pending` until the service picks it up, so the cases move the clock to
//! that instant through the service's own state (`automation_step_actions::pick_up`) rather
//! than sleeping for it, and then read the execution until it has come to rest.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_step_actions::{at_rest, pick_up, runbook, started, step, text};
use crate::parameter_store::{call, router_with_engine};

/// The parameter every case below reads the property of.
const GATE_PARAMETER: &str = "/property/gate";

/// Store `value` in `name`, asserting the write succeeded.
async fn put(router: &MultiServiceRouter, name: &str, value: &str) {
    let (status, stored) = call(
        router,
        "PutParameter",
        &json!({"Name": name, "Value": value, "Type": "String", "Overwrite": true}),
    )
    .await;
    assert_eq!(
        status, 200,
        "the parameter {name} must be stored first, got {status} with {stored:?}"
    );
}

/// Read one execution back.
async fn read(router: &MultiServiceRouter, case: &str, execution_id: &str) -> Value {
    let (status, response) = call(
        router,
        "GetAutomationExecution",
        &json!({"AutomationExecutionId": execution_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetAutomationExecution, got {status} with \
         {response:?}"
    );
    response["AutomationExecution"].clone()
}

/// A runbook of one property step named `action`, followed by a step that runs after it.
fn property_runbook(action: &str, inputs: Value) -> Value {
    json!({
        "schemaVersion": "0.3",
        "mainSteps": [
            {"name": "confirm", "action": action, "inputs": inputs},
            {"name": "after", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}},
        ],
    })
}

/// A document name for one row of a table ([`CreateDocument`]'s `Name` pattern).
fn document_name(prefix: &str, case: &str) -> String {
    let case: String = case
        .chars()
        .map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '-' })
        .collect();
    format!("{prefix}-{case}")
}

/// One row of the assertion table: the step's inputs, the value the gate holds when it runs,
/// and what the execution must come to.
struct AssertRow {
    case: &'static str,
    /// The value stored in [`GATE_PARAMETER`] before the automation starts.
    held: &'static str,
    /// The step's inputs beside `Service` and `Api`.
    inputs: Value,
    /// The status the execution must end at.
    status: &'static str,
    /// The `FailureMessage` the failing step must carry, when it fails.
    failure: Option<String>,
}

/// An `aws:assertAwsResourceProperty` step succeeds when the property it reads is at one of
/// its `DesiredValues`, and fails with the mismatch when it is not.
#[tokio::test]
async fn an_assert_property_step_decides_on_the_property_it_reads() {
    let (router, engine) = router_with_engine();

    // Systems Manager wraps what the action came to in its own sentence, so the mismatch
    // keeps its own full stop inside that wrapping.
    let mismatch = |held: &str, desired: &str| {
        Some(format!(
            "Step fails when it is Execute/Cancelling action. Property value '{held}' from the \
             API output is not in the desired values. Desired values: [{desired}].. Please refer \
             to Automation Service Troubleshooting Guide for more diagnosis details."
        ))
    };

    // One row per axis the rule generalises over: how many desired values there are, which
    // of them the held value matches, whether it matches at all, which member of the answer
    // the selector names, and a call the API refuses.
    let rows = vec![
        AssertRow {
            case: "the one value the step desires",
            held: "ready",
            inputs: json!({
                "Name": GATE_PARAMETER,
                "PropertySelector": "$.Parameter.Value",
                "DesiredValues": ["ready"],
            }),
            status: "Success",
            failure: None,
        },
        AssertRow {
            case: "the last of several values the step desires",
            held: "ready",
            inputs: json!({
                "Name": GATE_PARAMETER,
                "PropertySelector": "$.Parameter.Value",
                "DesiredValues": ["starting", "waiting", "ready"],
            }),
            status: "Success",
            failure: None,
        },
        AssertRow {
            case: "another member of the same answer",
            held: "ready",
            inputs: json!({
                "Name": GATE_PARAMETER,
                "PropertySelector": "$.Parameter.Type",
                "DesiredValues": ["String"],
            }),
            status: "Success",
            failure: None,
        },
        AssertRow {
            case: "a value outside the one the step desires",
            held: "observed-blue",
            inputs: json!({
                "Name": GATE_PARAMETER,
                "PropertySelector": "$.Parameter.Value",
                "DesiredValues": ["wanted-green"],
            }),
            status: "Failed",
            failure: mismatch("observed-blue", "'wanted-green'"),
        },
        AssertRow {
            case: "a value outside several the step desires",
            held: "observed-blue",
            inputs: json!({
                "Name": GATE_PARAMETER,
                "PropertySelector": "$.Parameter.Value",
                "DesiredValues": ["wanted-green", "wanted-red"],
            }),
            status: "Failed",
            failure: mismatch("observed-blue", "'wanted-green', 'wanted-red'"),
        },
        AssertRow {
            case: "a selector the answer holds no value at",
            held: "ready",
            inputs: json!({
                "Name": GATE_PARAMETER,
                "PropertySelector": "$.Parameter.Absent",
                "DesiredValues": ["ready"],
            }),
            status: "Failed",
            failure: None,
        },
        AssertRow {
            case: "a call the API refuses",
            held: "ready",
            inputs: json!({
                "Name": "/property/absent",
                "PropertySelector": "$.Parameter.Value",
                "DesiredValues": ["ready"],
            }),
            status: "Failed",
            failure: Some(
                "Step fails when it is Execute/Cancelling action. An error occurred \
                 (ParameterNotFound) when calling the GetParameter operation: . Please refer to \
                 Automation Service Troubleshooting Guide for more diagnosis details."
                    .to_string(),
            ),
        },
    ];

    for AssertRow {
        case,
        held,
        inputs,
        status: expected,
        failure,
    } in rows
    {
        put(&router, GATE_PARAMETER, held).await;
        let name = document_name("Assert", case);
        let mut step_inputs = inputs.as_object().cloned().unwrap_or_default();
        step_inputs.insert("Service".to_string(), json!("ssm"));
        step_inputs.insert("Api".to_string(), json!("GetParameter"));
        runbook(
            &router,
            &name,
            &property_runbook("aws:assertAwsResourceProperty", Value::Object(step_inputs)),
        )
        .await;
        let id = started(&router, case, &json!({"DocumentName": name})).await;
        pick_up(&engine);
        let execution = at_rest(&router, case, &id).await;

        assert_eq!(
            text(&execution, "AutomationExecutionStatus"),
            expected,
            "case {case:?}: expected the execution to end {expected}, got {execution}"
        );
        let confirm = step(&execution, "confirm");
        assert_eq!(
            text(&confirm, "StepStatus"),
            expected,
            "case {case:?}: expected the assertion step to end {expected}, got {confirm}"
        );
        if let Some(failure) = failure {
            assert_eq!(
                text(&confirm, "FailureMessage"),
                failure,
                "case {case:?}: expected the step to report the mismatch Systems Manager words, \
                 got {confirm}"
            );
            assert_eq!(
                confirm["FailureDetails"],
                json!({
                    "FailureStage": "Invocation",
                    "FailureType": "Verification",
                    "Details": {"VerificationErrorMessage": [failure
                        .trim_start_matches("Step fails when it is Execute/Cancelling action. ")
                        .trim_end_matches(
                            ". Please refer to Automation Service Troubleshooting Guide for more \
                             diagnosis details."
                        )]},
                }),
                "case {case:?}: expected the verification details of a refused step, got {confirm}"
            );
        }
    }
}

/// An `aws:waitForAwsResourceProperty` step holds the execution `InProgress` until the
/// property it reads is at one of its `DesiredValues`, and the steps after it stay `Pending`
/// meanwhile.
#[tokio::test]
async fn a_wait_for_property_step_holds_the_execution_until_the_property_matches() {
    let (router, engine) = router_with_engine();
    put(&router, GATE_PARAMETER, "closed").await;

    let name = "WaitForProperty";
    runbook(
        &router,
        name,
        &property_runbook(
            "aws:waitForAwsResourceProperty",
            json!({
                "Service": "ssm",
                "Api": "GetParameter",
                "Name": GATE_PARAMETER,
                "PropertySelector": "$.Parameter.Value",
                "DesiredValues": ["open"],
            }),
        ),
    )
    .await;
    let case = "a wait released by a later write";
    let id = started(&router, case, &json!({"DocumentName": name})).await;
    pick_up(&engine);

    // The property is not at a desired value, so the wait holds: the execution is running,
    // the wait step is running, and nothing after it has started.
    let waiting = read(&router, case, &id).await;
    assert_eq!(
        (
            text(&waiting, "AutomationExecutionStatus"),
            text(&step(&waiting, "confirm"), "StepStatus"),
            text(&step(&waiting, "after"), "StepStatus"),
        ),
        (
            "InProgress".to_string(),
            "InProgress".to_string(),
            "Pending".to_string()
        ),
        "case {case:?}: expected the wait to hold the execution, got {waiting}"
    );
    // Reading again changes nothing: the wait is a read of the property, not a count.
    let still_waiting = read(&router, case, &id).await;
    assert_eq!(
        text(&still_waiting, "AutomationExecutionStatus"),
        "InProgress",
        "case {case:?}: expected a second read to leave the wait where it was, got \
         {still_waiting}"
    );

    // A client puts the property at a desired value, and the wait is released.
    put(&router, GATE_PARAMETER, "open").await;
    let released = at_rest(&router, case, &id).await;
    assert_eq!(
        (
            text(&released, "AutomationExecutionStatus"),
            text(&step(&released, "confirm"), "StepStatus"),
            text(&step(&released, "after"), "StepStatus"),
        ),
        (
            "Success".to_string(),
            "Success".to_string(),
            "Success".to_string()
        ),
        "case {case:?}: expected the released wait to reach Success, got {released}"
    );
}

/// A wait whose property is ALREADY at a desired value does not hold at all: the one read it
/// makes decides it.
#[tokio::test]
async fn a_wait_for_property_step_already_satisfied_runs_straight_through() {
    let (router, engine) = router_with_engine();

    // (case, the value the gate holds, the values the step waits for)
    let rows = vec![
        ("the one desired value", "open", json!(["open"])),
        ("one of several desired values", "open", json!(["half", "open"])),
    ];

    for (case, held, desired) in rows {
        put(&router, GATE_PARAMETER, held).await;
        let name = document_name("WaitSatisfied", case);
        runbook(
            &router,
            &name,
            &property_runbook(
                "aws:waitForAwsResourceProperty",
                json!({
                    "Service": "ssm",
                    "Api": "GetParameter",
                    "Name": GATE_PARAMETER,
                    "PropertySelector": "$.Parameter.Value",
                    "DesiredValues": desired,
                }),
            ),
        )
        .await;
        let id = started(&router, case, &json!({"DocumentName": name})).await;
        pick_up(&engine);
        let execution = at_rest(&router, case, &id).await;

        assert_eq!(
            text(&execution, "AutomationExecutionStatus"),
            "Success",
            "case {case:?}: expected the satisfied wait to reach Success, got {execution}"
        );
    }
}
