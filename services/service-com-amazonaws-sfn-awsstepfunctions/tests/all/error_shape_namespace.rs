// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the FORM a refused request of this service names its error
//! SHAPE in — the `__type` discriminator of the awsJson error envelope — and for the
//! member that envelope states the refusal's text in, driven over this service's own
//! wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`, so what is asserted is what a signed AWS SDK request reads
//! off the refusal.
//!
//! The rule: **an error shape THIS SERVICE'S OWN MODEL declares is named in `__type`
//! by its fully qualified shape id in AWS's SWF service model namespace, and the
//! refusal's text travels under the member that shape declares for it (`message`).**
//! Step Functions is served by AWS's SWF code base, and every awsJson recording of a
//! refusal of this API names the shape that way; the namespace is not part of the
//! shape's NAME — every SDK resolves the shape from the text after the `#` — but it is
//! what this wire carries, and a client reading the whole value sees it.
//!
//! The rows below differ along the error SHAPE and along the operation that raised it
//! (a read and a write, a resource that is absent and an input that is wrong), which
//! is what the rule generalises over: the recorded `ExecutionAlreadyExists` is one row
//! of it. Each row's expectation is re-derived from the model, which is where the
//! shape is declared, so a row naming a shape this model does not declare as an error
//! fails here.
//!
//! The harness (`Emulator`, `create_machine`, `MODEL`) is the one the sibling suites
//! already build; `tests/all/main.rs` is this binary's crate root, so it is reached
//! through `crate::`.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_sfn_awsstepfunctions::service::wire::{
    CLIENT_ERROR_STATUS, SWF_SERVICE_MODEL_NAMESPACE,
};

use crate::error_messages::MODEL;
use crate::state_machine_lifecycle::{
    create_machine, Emulator, ACCOUNT, HELLO_DEFINITION, REGION, ROLE_ARN,
};

/// RECORDED: the namespace every awsJson recording of a refusal of this API names the
/// error shape in — `$.__type: 'com.amazonaws.swf.service.v2.model#InvalidArn'`,
/// `…#InvalidDefinition`, `…#InvalidToken`, `…#StateMachineDoesNotExist`,
/// `…#ValidationException`, `…#ExecutionAlreadyExists`.
///
/// Spelled literally here, so a reworded constant fails in this suite.
const RECORDED_NAMESPACE: &str = "com.amazonaws.swf.service.v2.model";

/// The member an error envelope of this service states its text in, which is the
/// member every error shape of this model declares
/// (`smithy_query(query="shape", shape="ExecutionAlreadyExists")`: the single member
/// `message`).
const MESSAGE_MEMBER: &str = "message";

/// The other spelling of that member, which this wire never uses: a client reading the
/// documented one would find nothing if a refusal travelled under this.
const OTHER_MESSAGE_SPELLING: &str = "Message";

/// A definition that is not valid ASL: no state is named by `StartAt`.
const DANGLING_DEFINITION: &str =
    r#"{"StartAt":"Missing","States":{"Hello":{"Type":"Pass","End":true}}}"#;

/// The shape id this model declares `shape` under, which must be declared as an ERROR.
///
/// Read off the model itself (`crate::error_messages::MODEL`, the one copy this test
/// binary embeds), so the rows below name shapes this service really declares rather
/// than a list written here.
fn declared_error_shape_id(shape: &str) -> String {
    let model: Value = serde_json::from_str(MODEL).expect("the Smithy model parses as JSON");
    let shape_id = format!("com.amazonaws.sfn#{shape}");
    let traits = model
        .get("shapes")
        .and_then(|shapes| shapes.get(&shape_id))
        .and_then(|declared| declared.get("traits"))
        .unwrap_or_else(|| panic!("the model declares {shape_id} with traits"));
    assert!(
        traits.get("smithy.api#error").is_some(),
        "case {shape:?}: expected {shape_id} to be declared an error, got {traits:?}"
    );
    shape_id
}

/// The ARN of a state machine in the region every request here signs for.
fn state_machine_arn(name: &str) -> String {
    format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:{name}")
}

/// The ARN of one execution of a state machine, in that same region.
fn execution_arn(state_machine: &str, execution: &str) -> String {
    format!("arn:aws:states:{REGION}:{ACCOUNT}:execution:{state_machine}:{execution}")
}

/// Every refusal of an error shape this model declares names that shape in `__type` by
/// its shape id in the SWF service model namespace, and states its text under
/// `message`.
#[tokio::test]
async fn a_modelled_refusal_names_its_shape_id_in_the_swf_service_model_namespace() {
    assert_eq!(
        SWF_SERVICE_MODEL_NAMESPACE, RECORDED_NAMESPACE,
        "expected the recorded namespace {RECORDED_NAMESPACE:?}, got \
         {SWF_SERVICE_MODEL_NAMESPACE:?}"
    );

    let emulator = Emulator::new();
    let machine = create_machine(&emulator, "shape-rule", HELLO_DEFINITION).await;

    // One execution really started, so the row about a name already taken is about a
    // name this store holds rather than about an absent state machine.
    emulator
        .ok(
            "StartExecution",
            &json!({ "stateMachineArn": &machine, "name": "taken", "input": r#"{"a":1}"# }),
        )
        .await;

    let absent_machine = state_machine_arn("never-created");
    let absent_execution = execution_arn("shape-rule", "never-started");
    let activity = format!("arn:aws:states:{REGION}:{ACCOUNT}:activity:never-created");
    let labelled = format!("{machine}/mapStateLabel");

    // (case, operation, request body, the error shape the refusal names)
    let cases: Vec<(&str, &str, Value, &str)> = vec![
        (
            "a name already taken, under a different input",
            "StartExecution",
            json!({ "stateMachineArn": &machine, "name": "taken", "input": r#"{"a":2}"# }),
            "ExecutionAlreadyExists",
        ),
        (
            "a name carrying a character the name rule forbids",
            "StartExecution",
            json!({ "stateMachineArn": &machine, "name": "two words" }),
            "InvalidName",
        ),
        (
            "input that is not a JSON document",
            "StartExecution",
            json!({ "stateMachineArn": &machine, "name": "bad-input", "input": "{" }),
            "InvalidExecutionInput",
        ),
        (
            "a qualified ARN naming a Distributed Map state",
            "StartExecution",
            json!({ "stateMachineArn": &labelled, "name": "labelled" }),
            "ValidationException",
        ),
        (
            "a state machine that was never created",
            "DescribeStateMachine",
            json!({ "stateMachineArn": &absent_machine }),
            "StateMachineDoesNotExist",
        ),
        (
            "an execution that was never started",
            "DescribeExecution",
            json!({ "executionArn": &absent_execution }),
            "ExecutionDoesNotExist",
        ),
        (
            "text that is not an ARN",
            "DescribeMapRun",
            json!({ "mapRunArn": "not-an-arn" }),
            "InvalidArn",
        ),
        (
            "an activity the store holds nothing under",
            "TagResource",
            json!({
                "resourceArn": &activity,
                "tags": [{ "key": "team", "value": "orders" }],
            }),
            "ResourceNotFound",
        ),
        (
            "a definition whose StartAt names no state",
            "CreateStateMachine",
            json!({
                "name": "dangling",
                "definition": DANGLING_DEFINITION,
                "roleArn": ROLE_ARN,
            }),
            "InvalidDefinition",
        ),
    ];

    let mut named = BTreeSet::new();
    for (case, operation, body, shape) in &cases {
        let (status, refusal) = emulator.call(operation, body).await;
        assert_eq!(
            status, CLIENT_ERROR_STATUS,
            "case {case:?}: expected HTTP {CLIENT_ERROR_STATUS}, got {status} with {refusal}"
        );
        // The shape id the MODEL declares, in the namespace this wire names it in.
        let declared = declared_error_shape_id(shape);
        let expected = format!("{RECORDED_NAMESPACE}#{shape}");
        assert_eq!(
            refusal.get("__type").and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?}: expected the shape {declared} named as {expected:?}, got {refusal}"
        );
        let text = refusal.get(MESSAGE_MEMBER).and_then(Value::as_str);
        assert!(
            text.is_some_and(|text| !text.is_empty()),
            "case {case:?}: expected the refusal's text under {MESSAGE_MEMBER:?}, got {refusal}"
        );
        assert!(
            refusal.get(OTHER_MESSAGE_SPELLING).is_none(),
            "case {case:?}: expected no {OTHER_MESSAGE_SPELLING:?} member beside \
             {MESSAGE_MEMBER:?}, got {refusal}"
        );
        named.insert((*shape).to_string());
    }

    // The table really did span the shapes the rule generalises over, so no row above
    // passed because every refusal of this service names one shape.
    assert_eq!(
        named.len(),
        cases.len(),
        "expected one row per error shape, got {named:?}"
    );
}

/// A refusal the FRAMEWORK renders from a shape this model declares nowhere — the
/// synthetic shape a boundary constraint refusal carries, which no Smithy model holds —
/// is named as it was rendered: the namespace states where a shape is DECLARED, so a
/// shape that is not of this model is not re-labelled as one.
#[tokio::test]
async fn a_shape_this_model_does_not_declare_keeps_the_name_it_was_rendered_with() {
    let emulator = Emulator::new();
    let machine = create_machine(&emulator, "boundary-rule", HELLO_DEFINITION).await;

    // (case, operation, request body) — each outside a MODELLED bound, so the
    // centralized walk refuses it before any handler runs.
    let cases: Vec<(&str, &str, Value)> = vec![
        (
            "an execution name past its modelled length",
            "StartExecution",
            json!({ "stateMachineArn": &machine, "name": "n".repeat(81) }),
        ),
        (
            "an absent required member",
            "DescribeExecution",
            json!({}),
        ),
    ];

    for (case, operation, body) in &cases {
        let (status, refusal) = emulator.call(operation, body).await;
        assert_eq!(
            status, CLIENT_ERROR_STATUS,
            "case {case:?}: expected HTTP {CLIENT_ERROR_STATUS}, got {status} with {refusal}"
        );
        let named = refusal
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            !named.is_empty() && !named.contains('#'),
            "case {case:?}: expected the shape named as it was rendered, got {refusal}"
        );
    }
}
