// SPDX-License-Identifier: CC0-1.0

//! How an Automation start words the refusal of an execution input the runbook declares no
//! parameter of.
//!
//! RULE: a `StartAutomationExecution` that names an execution input the resolved runbook
//! declares no parameter of is refused `InvalidAutomationExecutionParametersException` with
//! `Undefined execution inputs: [<the names>].` — fixed text around the names the REQUEST
//! supplied, listed as a set. An execution input is named three ways, and the sentence is the
//! same for each: through the start's own `Parameters`, as the `TargetParameterName` its
//! `Targets` are bound to, and as a key of its `TargetMaps`. Nothing of the runbook is in the
//! sentence: it is about the inputs the caller named.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body — and every runbook a row
//! starts was created through `CreateDocument` in the same suite, so the declaration the
//! inputs are judged against is persisted content.
//!
//! The rows differ along what the rule generalises over: which member named the undeclared
//! input, how many inputs are undeclared, how many parameters the runbook declares, and the
//! spelling of the name — and the last rows are the other direction, where every input the
//! start names IS declared and the start is served.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, error_code, error_message, router};

/// The error class Automation refuses a parameter fault with
/// (`smithy_query(query="operation", operation="StartAutomationExecution")`:
/// `InvalidAutomationExecutionParametersException`, HTTP 400).
const PARAMETER_REFUSAL: &str = "InvalidAutomationExecutionParametersException";

/// How that refusal is worded for inputs the runbook declares no parameter of: fixed text
/// around the names the request named, in the order the sentence lists them.
fn undefined_inputs(names: &[&str]) -> String {
    format!("Undefined execution inputs: [{}].", names.join(", "))
}

/// Create an Automation runbook of `name` declaring `parameters`, whose one step waits out no
/// span at all, asserting the create succeeded.
async fn runbook(router: &MultiServiceRouter, name: &str, parameters: Value) {
    let content = json!({
        "schemaVersion": "0.3",
        "parameters": parameters,
        "mainSteps": [{
            "name": "only",
            "action": "aws:sleep",
            "inputs": { "Duration": "PT0S" },
        }],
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

/// The parameters every runbook of this suite declares: one with a default, so a start that
/// names none of its own is otherwise complete.
fn declared() -> Value {
    json!({
        "Pause": { "type": "String", "default": "PT0S" },
        "Mode": { "type": "String", "default": "Auto" },
    })
}

/// One row: the start's body beside its own runbook, and the names the refusal must list —
/// or `None` where the start names only inputs the runbook declares and is served.
struct Row {
    case: &'static str,
    body: Value,
    undefined: Option<Vec<&'static str>>,
}

/// RULE: the refusal lists exactly the inputs the runbook declares no parameter of, whichever
/// member named them.
#[tokio::test]
async fn an_input_the_runbook_does_not_declare_is_listed_in_the_refusal() {
    let router = router();
    runbook(&router, "DeclaringTwo", declared()).await;

    let rows = vec![
        Row {
            case: "a parameter the runbook does not declare",
            body: json!({"DocumentName": "DeclaringTwo", "Parameters": {"Interval": ["PT1S"]}}),
            undefined: Some(vec!["Interval"]),
        },
        Row {
            case: "two parameters it does not declare, listed together",
            body: json!({
                "DocumentName": "DeclaringTwo",
                "Parameters": {"Interval": ["PT1S"], "Zone": ["us-west-2a"]},
            }),
            // The sentence lists a SET, so both are in it; the order is the one the inputs
            // are read in.
            undefined: Some(vec!["Interval", "Zone"]),
        },
        Row {
            case: "one undeclared input beside one the runbook does declare",
            body: json!({
                "DocumentName": "DeclaringTwo",
                "Parameters": {"Pause": ["PT1S"], "Interval": ["PT1S"]},
            }),
            undefined: Some(vec!["Interval"]),
        },
        Row {
            case: "the target parameter a rate-controlled start binds its targets to",
            body: json!({
                "DocumentName": "DeclaringTwo",
                "TargetParameterName": "Interval",
                "Targets": [{"Key": "ParameterValues", "Values": ["PT1S"]}],
                "MaxConcurrency": "1",
                "MaxErrors": "0",
            }),
            undefined: Some(vec!["Interval"]),
        },
        Row {
            case: "a key of the target maps the start carries",
            body: json!({
                "DocumentName": "DeclaringTwo",
                "TargetMaps": [{"Interval": ["PT1S"]}],
            }),
            undefined: Some(vec!["Interval"]),
        },
        Row {
            case: "a name carrying the separators a parameter name may hold",
            body: json!({
                "DocumentName": "DeclaringTwo",
                "Parameters": {"S3_Bucket-Name.v2": ["a-bucket"]},
            }),
            undefined: Some(vec!["S3_Bucket-Name.v2"]),
        },
        Row {
            case: "a name that differs from a declared one only in case",
            body: json!({"DocumentName": "DeclaringTwo", "Parameters": {"pause": ["PT1S"]}}),
            undefined: Some(vec!["pause"]),
        },
        Row {
            case: "every input declared: the start's own parameters",
            body: json!({
                "DocumentName": "DeclaringTwo",
                "Parameters": {"Pause": ["PT1S"], "Mode": ["Auto"]},
            }),
            undefined: None,
        },
        Row {
            case: "every input declared: a rate-controlled start binding a declared one",
            body: json!({
                "DocumentName": "DeclaringTwo",
                "TargetParameterName": "Pause",
                "Targets": [{"Key": "ParameterValues", "Values": ["PT0S"]}],
                "MaxConcurrency": "1",
                "MaxErrors": "0",
            }),
            undefined: None,
        },
        Row {
            case: "every input declared: a target map keyed by a declared one",
            body: json!({
                "DocumentName": "DeclaringTwo",
                "TargetMaps": [{"Pause": ["PT0S"]}],
            }),
            undefined: None,
        },
    ];

    for Row {
        case,
        body,
        undefined,
    } in rows
    {
        let (status, response) = call(&router, "StartAutomationExecution", &body).await;
        let Some(undefined) = undefined else {
            assert_eq!(
                status, 200,
                "case {case:?}: a start naming only declared inputs is served, got {status} \
                 with {response}"
            );
            continue;
        };
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, PARAMETER_REFUSAL),
            "case {case:?}: expected the parameter refusal, got {status} with {response}"
        );
        let expected = undefined_inputs(&undefined);
        let stated = error_message(&response);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE, over another runbook: the sentence names the inputs and nothing of the document, so
/// a runbook that declares NO parameter at all refuses the same way.
#[tokio::test]
async fn the_sentence_names_the_inputs_and_nothing_of_the_runbook() {
    let router = router();
    runbook(&router, "DeclaringNone", json!({})).await;

    // (case, the start's body, the names the refusal lists)
    let rows: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "a runbook that declares no parameter at all",
            json!({"DocumentName": "DeclaringNone", "Parameters": {"Anything": ["a-value"]}}),
            vec!["Anything"],
        ),
        (
            "the same runbook, rate-controlled",
            json!({
                "DocumentName": "DeclaringNone",
                "TargetParameterName": "Anything",
                "Targets": [{"Key": "ParameterValues", "Values": ["a-value"]}],
            }),
            vec!["Anything"],
        ),
    ];

    for (case, body, names) in rows {
        let (status, response) = call(&router, "StartAutomationExecution", &body).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, PARAMETER_REFUSAL),
            "case {case:?}: expected the parameter refusal, got {status} with {response}"
        );
        let expected = undefined_inputs(&names);
        let stated = error_message(&response);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
        assert!(
            !stated.contains("DeclaringNone"),
            "case {case:?}: the sentence names no document, got {stated:?}"
        );
    }
}
