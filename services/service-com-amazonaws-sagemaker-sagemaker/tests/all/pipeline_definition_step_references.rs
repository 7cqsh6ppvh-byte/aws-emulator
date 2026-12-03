// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for how `CreatePipeline` reads the STEP a `DependsOn` entry
//! names.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, via the
//! harness `inference_deployment_lifecycle` declares.
//!
//! The RULE under test: a `DependsOn` entry identifies another step of the same
//! definition, and the schema gives two forms for that — the step's own NAME, and a step
//! REFERENCE object naming the step under `Step` and the condition the edge fires on under
//! `Trigger`. Both name the SAME step, so the definition compiler resolves the edge the
//! same way for both, and every diagnosis it then states (the target's kind, a dangling
//! target, a self-dependency, a cycle) is about the step the entry named rather than about
//! the form it was written in. `pipeline_definition_diagnosis` pins those diagnoses
//! themselves; this suite pins that the edge resolves whichever way the entry names its
//! step.

use serde_json::{json, Value};

use super::inference_deployment_lifecycle::{error_code, message, Emulator};
use super::pipeline_lifecycle::{condition_step, create_body, definition, step, token};

/// A `Fail` step named `name` — the step kind that ENDS a run, so nothing may wait on it.
fn fail_step(name: &str) -> Value {
    json!({
        "Name": name,
        "Type": "Fail",
        "Arguments": { "ErrorMessage": format!("{name} stopped the pipeline") },
    })
}

/// `declaration` with `depends_on` written as its `DependsOn`, whatever form the entries
/// take.
fn depending_on(mut declaration: Value, depends_on: Value) -> Value {
    declaration["DependsOn"] = depends_on;
    declaration
}

/// The step `name` as a `DependsOn` entry naming it by REFERENCE: the object form, naming
/// the step under `Step` and the condition the edge fires on under `Trigger`.
fn by_reference(name: &str) -> Value {
    json!({ "Step": name, "Trigger": "Failed" })
}

/// The same reference with no `Trigger`: the step is named by the one member that names it.
fn by_step_alone(name: &str) -> Value {
    json!({ "Step": name })
}

/// RULE: an edge resolves to the step the entry names, whether the entry is that step's
/// name or its declaration — so the diagnosis is the one that step's KIND and position
/// earn, not one about the entry's form.
#[tokio::test]
async fn a_dependency_resolves_whichever_way_the_entry_names_its_step() {
    let emulator = Emulator::new();

    // Rows differ along the ENTRY FORM (the step's name, a reference naming it, a
    // reference with no trigger) and along the defect the resolved edge earns: a target
    // nothing can wait on (a fail step, a condition step), a target no step declares, the
    // waiting step itself, and a cycle.
    let cases: Vec<(&str, Value, String)> = vec![
        (
            "fail-step-named-by-name",
            json!([fail_step("Halt"), depending_on(step("Mop", &[]), json!(["Halt"]))]),
            "Step: Mop can not depends on FailStep: Halt".to_string(),
        ),
        (
            "fail-step-named-by-reference",
            json!([
                fail_step("Halt"),
                depending_on(step("Mop", &[]), json!([by_reference("Halt")])),
            ]),
            "Step: Mop can not depends on FailStep: Halt".to_string(),
        ),
        (
            "fail-step-named-by-a-reference-carrying-no-trigger",
            json!([
                fail_step("Halt"),
                depending_on(step("Mop", &[]), json!([by_step_alone("Halt")])),
            ]),
            "Step: Mop can not depends on FailStep: Halt".to_string(),
        ),
        (
            "fail-step-named-by-reference-beside-a-name",
            json!([
                step("Lead", &[]),
                fail_step("Halt"),
                depending_on(
                    step("Mop", &[]),
                    json!(["Lead", by_reference("Halt")]),
                ),
            ]),
            "Step: Mop can not depends on FailStep: Halt".to_string(),
        ),
        (
            "condition-step-named-by-reference",
            json!([
                condition_step("Gate", json!([step("Branch", &[])]), json!([])),
                depending_on(step("Mop", &[]), json!([by_reference("Gate")])),
            ]),
            "Step: Mop can not depends on ConditionStep: Gate".to_string(),
        ),
        (
            "unknown-step-named-by-reference",
            json!([depending_on(
                step("Mop", &[]),
                json!([by_reference("NeverDeclared")]),
            )]),
            "Step: Mop depends on unknown Step: NeverDeclared".to_string(),
        ),
        (
            "self-dependency-named-by-reference",
            json!([depending_on(
                step("Loop", &[]),
                json!([by_reference("Loop")]),
            )]),
            "Step: Loop can not depend on itself.".to_string(),
        ),
        (
            "cycle-named-by-reference",
            json!([
                depending_on(step("Ping", &[]), json!([by_reference("Pong")])),
                depending_on(step("Pong", &[]), json!([by_reference("Ping")])),
            ]),
            "Detected cycle in the DAG.".to_string(),
        ),
        (
            // A reference that names no step: the grammar needs the one property that
            // names it, so the definition is refused as one the compiler cannot READ.
            "a-reference-naming-no-step",
            json!([depending_on(step("Mop", &[]), json!([{ "Trigger": "Failed" }]))]),
            "Unable to parse pipeline definition. Cannot parse object, missing required \
             property 'Step'."
                .to_string(),
        ),
        (
            "an-entry-that-is-no-reference-at-all",
            json!([depending_on(step("Mop", &[]), json!([7]))]),
            "step Mop declares a DependsOn entry that names no step".to_string(),
        ),
        (
            // The condition the edge fires on is one of four, so one outside them is read
            // back to the caller beside the set it had to come from.
            "a-reference-triggering-on-nothing-the-form-names",
            json!([
                step("Lead", &[]),
                depending_on(
                    step("Mop", &[]),
                    json!([{ "Step": "Lead", "Trigger": "Sometimes" }]),
                ),
            ]),
            "Unable to parse pipeline definition. Invalid Trigger value: 'Sometimes'. \
             Valid values are: Completed, Failed, Stopped, Any."
                .to_string(),
        ),
        (
            "a-reference-triggering-on-a-value-that-is-no-condition",
            json!([
                step("Lead", &[]),
                depending_on(step("Mop", &[]), json!([{ "Step": "Lead", "Trigger": 7 }])),
            ]),
            "Unable to parse pipeline definition. Invalid Trigger value: '7'. Valid \
             values are: Completed, Failed, Stopped, Any."
                .to_string(),
        ),
        (
            // A reference carrying a property the form does not have is a PARSE failure,
            // before any rule about the graph: the definition is never read as one.
            "a-reference-carrying-an-unknown-property",
            json!([
                fail_step("Halt"),
                depending_on(
                    step("Mop", &[]),
                    json!([{ "Step": "Halt", "TriggerCondition": "Failed" }]),
                ),
            ]),
            "Unable to parse pipeline definition. Cannot parse object, unknown property \
             'TriggerCondition'. Allowed properties are: Step, Trigger."
                .to_string(),
        ),
        (
            "a-reference-naming-the-step-under-another-property",
            json!([
                step("Lead", &[]),
                depending_on(step("Mop", &[]), json!([{ "Name": "Lead" }])),
            ]),
            "Unable to parse pipeline definition. Cannot parse object, unknown property \
             'Name'. Allowed properties are: Step, Trigger."
                .to_string(),
        ),
    ];

    for (case, steps, expected) in cases {
        let (status, body) = emulator
            .call(
                "CreatePipeline",
                &create_body(case, &definition(steps), &token(case)),
            )
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case}: expected 400 ValidationException, got {status} {body:?}"
        );
        assert_eq!(
            message(&body),
            expected,
            "case {case}: expected the diagnosis {expected:?}, got {body:?}"
        );
        // The definition was compiled, not stored: nothing is readable under the name.
        let (status, body) = emulator
            .call("DescribePipeline", &json!({ "PipelineName": case }))
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ResourceNotFound"),
            "case {case}: a refused create must persist nothing, got {status} {body:?}"
        );
    }
}

/// RULE: an edge whose target CAN complete resolves and the definition is accepted —
/// again whichever way the entry names that target, so the two forms differ in nothing but
/// the writing.
#[tokio::test]
async fn an_edge_onto_a_step_that_completes_is_accepted_in_either_form() {
    let emulator = Emulator::new();

    // Rows differ along the entry form, the number of entries and the graph's shape.
    let accepted: Vec<(&str, Value)> = vec![
        (
            "one-entry-by-name",
            json!([step("Lead", &[]), depending_on(step("Mop", &[]), json!(["Lead"]))]),
        ),
        (
            "one-entry-by-reference",
            json!([
                step("Lead", &[]),
                depending_on(step("Mop", &[]), json!([by_reference("Lead")])),
            ]),
        ),
        (
            "both-forms-in-one-list",
            json!([
                step("Lead", &[]),
                step("Second", &[]),
                depending_on(
                    step("Mop", &[]),
                    json!(["Lead", by_reference("Second")]),
                ),
            ]),
        ),
        (
            "a-chain-written-by-reference",
            json!([
                step("Head", &[]),
                depending_on(step("Middle", &[]), json!([by_reference("Head")])),
                depending_on(step("Tail", &[]), json!([by_step_alone("Middle")])),
            ]),
        ),
    ];

    // Every condition the reference form names is accepted, so the refusal above is about
    // the value and not about carrying a trigger at all.
    let triggers: Vec<(&str, Value)> = ["Completed", "Failed", "Stopped", "Any"]
        .into_iter()
        .map(|trigger| {
            (
                trigger,
                json!([
                    step("Lead", &[]),
                    depending_on(
                        step("Mop", &[]),
                        json!([{ "Step": "Lead", "Trigger": trigger }]),
                    ),
                ]),
            )
        })
        .collect();
    let accepted: Vec<(&str, Value)> = accepted.into_iter().chain(triggers).collect();

    for (case, steps) in accepted {
        let (status, body) = emulator
            .call(
                "CreatePipeline",
                &create_body(case, &definition(steps), &token(case)),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case}: an edge onto a step that completes resolves, got {status} {body:?}"
        );
        // Round trip: the pipeline the accepted definition created is readable.
        let (status, read) = emulator
            .call("DescribePipeline", &json!({ "PipelineName": case }))
            .await;
        assert_eq!(
            status, 200,
            "case {case}: the accepted pipeline must be readable, got {status} {read:?}"
        );
        assert_eq!(
            read.get("PipelineName").and_then(Value::as_str),
            Some(case),
            "case {case}: the reader answers the created pipeline, got {read:?}"
        );
    }
}
