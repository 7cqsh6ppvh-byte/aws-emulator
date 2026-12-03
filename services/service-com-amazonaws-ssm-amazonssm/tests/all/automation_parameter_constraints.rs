// SPDX-License-Identifier: CC0-1.0

//! What `StartAutomationExecution` refuses when a parameter value is not one the runbook
//! declares the parameter to take, and how it words that refusal.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body.
//!
//! The rule under test: a value supplied for a declared parameter has to be one that
//! parameter's own declaration admits, and the refusal
//! (`InvalidAutomationExecutionParametersException`) states WHICH value was refused — the
//! parameter, the value and the enumeration it is outside of for a parameter declaring
//! `allowedValues`, and the parameter and the type it declares for a value that is not of
//! that type. A value the declaration does admit is served.

use serde_json::{json, Value};

use crate::parameter_store::{call, error_code, error_message, router};

/// A document name for one row of a table ([`CreateDocument`]'s `Name` pattern).
fn document_name(prefix: &str, case: &str) -> String {
    let case: String = case
        .chars()
        .map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '-' })
        .collect();
    format!("{prefix}-{case}")
}

/// A runbook declaring `parameters`, whose one step waits out no span at all.
fn runbook_with(parameters: Value) -> Value {
    json!({
        "schemaVersion": "0.3",
        "parameters": parameters,
        "mainSteps": [{"name": "only", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}}],
    })
}

/// One row of the table: what the runbook declares, what the start supplies, and the refusal
/// it is answered with — or `None` for a value the declaration admits.
struct ConstraintRow {
    case: &'static str,
    declared: Value,
    supplied: Value,
    refused: Option<String>,
}

/// A parameter value outside what the runbook declares the parameter to take is refused, and
/// the refusal names the value and what the document accepts.
#[tokio::test]
async fn a_parameter_value_the_runbook_does_not_admit_is_refused() {
    let router = router();

    // One row per axis the rule generalises over: which kind of declaration the value is
    // outside of (the enumeration, the declared type), how many values the enumeration holds,
    // which type is declared, and a value the declaration admits.
    let rows = vec![
        ConstraintRow {
            case: "a value outside an enumeration of two",
            declared: json!({"env": {"type": "String", "allowedValues": ["dev", "prod"]}}),
            supplied: json!({"env": ["qa"]}),
            refused: Some(
                r#"Parameter "env" has value "qa" not found in [dev, prod]."#.to_string(),
            ),
        },
        ConstraintRow {
            case: "a value outside an enumeration of three",
            declared: json!({
                "tier": {"type": "String", "allowedValues": ["bronze", "silver", "gold"]},
            }),
            supplied: json!({"tier": ["platinum"]}),
            refused: Some(
                r#"Parameter "tier" has value "platinum" not found in [bronze, silver, gold]."#
                    .to_string(),
            ),
        },
        ConstraintRow {
            case: "a value the enumeration holds",
            declared: json!({"env": {"type": "String", "allowedValues": ["dev", "prod"]}}),
            supplied: json!({"env": ["prod"]}),
            refused: None,
        },
        ConstraintRow {
            case: "text where the runbook declares a whole number",
            declared: json!({"count": {"type": "Integer"}}),
            supplied: json!({"count": ["many"]}),
            refused: Some(
                "Parameter type error. The value supplied for count is not a valid Integer."
                    .to_string(),
            ),
        },
        ConstraintRow {
            case: "a whole number where the runbook declares one",
            declared: json!({"count": {"type": "Integer"}}),
            supplied: json!({"count": ["7"]}),
            refused: None,
        },
        ConstraintRow {
            case: "text where the runbook declares a boolean",
            declared: json!({"flag": {"type": "Boolean"}}),
            supplied: json!({"flag": ["yes"]}),
            refused: Some(
                "Parameter type error. The value supplied for flag is not a valid Boolean."
                    .to_string(),
            ),
        },
        ConstraintRow {
            case: "a boolean where the runbook declares one",
            declared: json!({"flag": {"type": "Boolean"}}),
            supplied: json!({"flag": ["true"]}),
            refused: None,
        },
        ConstraintRow {
            case: "text where the runbook declares a mapping",
            declared: json!({"mapping": {"type": "StringMap"}}),
            supplied: json!({"mapping": ["not-a-mapping"]}),
            refused: Some(
                "Parameter type error. The value supplied for mapping is not a valid StringMap."
                    .to_string(),
            ),
        },
        ConstraintRow {
            case: "a mapping where the runbook declares one",
            declared: json!({"mapping": {"type": "StringMap"}}),
            supplied: json!({"mapping": [r#"{"k":"v"}"#]}),
            refused: None,
        },
        ConstraintRow {
            case: "a list of text where the runbook declares a list of mappings",
            declared: json!({"rows": {"type": "MapList"}}),
            supplied: json!({"rows": [r#"["a","b"]"#]}),
            refused: Some(
                "Parameter type error. The value supplied for rows is not a valid MapList."
                    .to_string(),
            ),
        },
        ConstraintRow {
            case: "a list of mappings where the runbook declares one",
            declared: json!({"rows": {"type": "MapList"}}),
            supplied: json!({"rows": [r#"[{"k":"v"}]"#]}),
            refused: None,
        },
        ConstraintRow {
            case: "a value outside the enumeration of a parameter that also has a default",
            declared: json!({
                "env": {"type": "String", "default": "dev", "allowedValues": ["dev", "prod"]},
            }),
            supplied: json!({"env": ["qa"]}),
            refused: Some(
                r#"Parameter "env" has value "qa" not found in [dev, prod]."#.to_string(),
            ),
        },
    ];

    for ConstraintRow {
        case,
        declared,
        supplied,
        refused,
    } in rows
    {
        let name = document_name("Constraint", case);
        let (created, body) = call(
            &router,
            "CreateDocument",
            &json!({
                "Name": name,
                "DocumentType": "Automation",
                "Content": runbook_with(declared).to_string(),
            }),
        )
        .await;
        assert_eq!(
            created, 200,
            "case {case:?}: the runbook must be created first, got {created} with {body}"
        );
        let (status, response) = call(
            &router,
            "StartAutomationExecution",
            &json!({"DocumentName": name, "Parameters": supplied}),
        )
        .await;

        let Some(refused) = refused else {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the start to be served, got {status} with {response}"
            );
            continue;
        };
        assert_eq!(
            (
                status,
                error_code(&response),
                error_message(&response)
            ),
            (
                400,
                "InvalidAutomationExecutionParametersException".to_string(),
                refused.clone()
            ),
            "case {case:?}: expected the refusal {refused:?}, got {status} with {response}"
        );
    }
}
