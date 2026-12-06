// SPDX-License-Identifier: CC0-1.0

//! Which query language the states of a SUB-WORKFLOW are written in.
//!
//! The rule under test: a state's effective query language is the one its own
//! `QueryLanguage` member names, else the one the TOP-LEVEL definition names (JSONPath
//! where neither does). `QueryLanguage` on a state overrides the state machine's
//! language for that state ALONE, so the states of a sub-workflow that state declares —
//! a `Map` state's `ItemProcessor` or `Iterator`, a `Parallel` state's `Branches` — take
//! the state machine's language and never the enclosing state's, and the data-flow
//! members each language declares are judged per state against that language.
//!
//! The rows span what the rule generalises over: the member the sub-workflow is declared
//! at, which JSONPath-only data-flow member the inner state carries, and WHICH level
//! declares JSONata (the enclosing state, the sub-workflow object, the inner state, the
//! definition itself) — the last being what tells the accepted definitions from the
//! refused ones.
//!
//! The refusals are pinned to their text too: a member the language does not declare at
//! the position it was written at is refused as the field it is, in the one sentence this
//! service states such a field by, located at the object that carries it.
//!
//! Driven end to end over this service's own wire protocol through the production
//! router. The harness (`Emulator`, `create_machine`, `start_execution`,
//! `settled_execution`, `error_code`, `string`, `ROLE_ARN`) is the one
//! `state_machine_lifecycle` builds and the validation readers are
//! `definition_validation`'s; `tests/all/main.rs` picks this file up, so each is reached
//! through `crate::<suite>`.

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::{
    INVALID_STATE_MACHINE_DEFINITION, VALIDATION_RESULT_FAIL, VALIDATION_RESULT_OK,
};

use crate::definition_validation::{members, result_of, validate};
use crate::state_machine_lifecycle::{
    create_machine, error_code, settled_execution, start_execution, string, Emulator, ROLE_ARN,
};

/// The diagnostic code every schema problem of a definition is reported under.
const SCHEMA_VALIDATION_FAILED: &str = "SCHEMA_VALIDATION_FAILED";

/// What a schema diagnostic says about a field the language does not declare where it
/// was written: RECORDED text, the one sentence this service states such a field by
/// (`Field 'Retry' is not supported at /` for a definition carrying a state's member).
fn field_not_supported(field: &str) -> String {
    format!("Field '{field}' is not supported")
}

/// The whole refusal `CreateStateMachine` answers one such diagnostic with.
fn refusal(detail: &str, location: &str) -> String {
    format!(
        "{INVALID_STATE_MACHINE_DEFINITION}: '{SCHEMA_VALIDATION_FAILED}: {detail} at {location}'"
    )
}

/// The JSONPath-only data-flow members an inner `Pass` state is given, one per row,
/// paired with the value that member takes.
///
/// Read off the members the JSONPath half of the Amazon States Language declares on a
/// `Pass` state (`smithy_query` carries no ASL schema: the catalogue is the language's
/// "Pass" state fields, as `state_fields` lists them) — the `*Path` family, the
/// `Parameters` payload template and the static `Result`. `ResultPath` and `Parameters`
/// are the two the issue cited; the others are the rest of the class.
fn jsonpath_members() -> Vec<(&'static str, Value)> {
    vec![
        ("ResultPath", json!("$.copy")),
        ("Parameters", json!({ "a.$": "$.s", "b.$": "$.s" })),
        ("InputPath", json!("$")),
        ("OutputPath", json!("$")),
        ("Result", json!({ "fixed": true })),
    ]
}

/// A `Pass` state carrying `member`, which continues nowhere: the one state of a
/// sub-workflow.
fn inner_pass(member: &str, value: Value) -> Value {
    let mut state = json!({ "Type": "Pass", "End": true });
    state[member] = value;
    state
}

/// A sub-workflow declaring the one state `state` under the name `Fill`, with `extra`
/// members merged into the state machine object it is.
fn sub_workflow(state: Value, extra: Value) -> Value {
    let mut machine = json!({ "StartAt": "Fill", "States": { "Fill": state } });
    if let Value::Object(members) = extra {
        for (member, value) in members {
            machine[member] = value;
        }
    }
    machine
}

/// A definition whose one `Map` state declares the sub-workflow `workflow` at `member`
/// (`ItemProcessor` or `Iterator`), written in the query language `state_language` where
/// that is given, under the definition-level language `definition_language`.
fn map_definition(
    member: &str,
    workflow: Value,
    state_language: Option<&str>,
    definition_language: Option<&str>,
) -> Value {
    let mut state = json!({ "Type": "Map", "End": true });
    state[member] = workflow;
    match state_language {
        // A JSONata `Map` iterates the array its own `Items` holds and puts out what its
        // `Output` builds, which is how that language spells both.
        Some("JSONata") => {
            state["QueryLanguage"] = json!("JSONata");
            state["Items"] = json!("{% $states.input.items %}");
            state["Output"] = json!({ "seen": "{% $states.result %}" });
        }
        Some(named) => state["QueryLanguage"] = json!(named),
        None => {}
    }
    if definition_language.is_none() && state_language != Some("JSONata") {
        // A JSONPath `Map` reads its array from the state's input.
        state["ItemsPath"] = json!("$.items");
    }
    let mut definition = json!({ "StartAt": "Expand", "States": { "Expand": state } });
    if let Some(named) = definition_language {
        definition["QueryLanguage"] = json!(named);
    }
    definition
}

/// A definition whose one `Parallel` state runs the one branch `branch`, written in the
/// query language `state_language` where that is given.
fn parallel_definition(branch: Value, state_language: Option<&str>) -> Value {
    let mut state = json!({ "Type": "Parallel", "Branches": [branch], "End": true });
    if let Some(named) = state_language {
        state["QueryLanguage"] = json!(named);
        if named == "JSONata" {
            state["Output"] = json!({ "seen": "{% $states.result %}" });
        }
    }
    json!({ "StartAt": "Expand", "States": { "Expand": state } })
}

/// One row: what makes it different, the definition, and — for a definition the service
/// refuses — the sentence and the location of the ONE diagnostic it carries.
struct Row {
    case: String,
    definition: Value,
    refused: Option<(String, String)>,
}

/// The rows: a sub-workflow's state keeping each JSONPath-only member while the state
/// that declares the sub-workflow is JSONata (served), crossed with every level that
/// DOES decide an inner state's language (refused).
fn rows() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for (member, value) in jsonpath_members() {
        // ---- the enclosing state alone is JSONata: its sub-workflow is not re-languaged
        for workflow_member in ["ItemProcessor", "Iterator"] {
            rows.push(Row {
                case: format!("a JSONata Map state's {workflow_member} state keeps {member}"),
                definition: map_definition(
                    workflow_member,
                    sub_workflow(
                        inner_pass(member, value.clone()),
                        json!({ "ProcessorConfig": { "Mode": "INLINE" } }),
                    ),
                    Some("JSONata"),
                    None,
                ),
                refused: None,
            });
        }
        rows.push(Row {
            case: format!("a JSONata Parallel state's branch state keeps {member}"),
            definition: parallel_definition(
                sub_workflow(inner_pass(member, value.clone()), json!({})),
                Some("JSONata"),
            ),
            refused: None,
        });
        // ---- the control: no level names JSONata at all
        rows.push(Row {
            case: format!("a JSONPath Map state's ItemProcessor state carries {member}"),
            definition: map_definition(
                "ItemProcessor",
                sub_workflow(
                    inner_pass(member, value.clone()),
                    json!({ "ProcessorConfig": { "Mode": "INLINE" } }),
                ),
                None,
                None,
            ),
            refused: None,
        });
        // ---- the inner state's OWN declaration decides its own language
        rows.push(Row {
            case: format!("a JSONata ItemProcessor state of its own carrying {member}"),
            definition: map_definition(
                "ItemProcessor",
                sub_workflow(
                    {
                        let mut state = inner_pass(member, value.clone());
                        state["QueryLanguage"] = json!("JSONata");
                        state
                    },
                    json!({ "ProcessorConfig": { "Mode": "INLINE" } }),
                ),
                None,
                None,
            ),
            refused: Some((
                field_not_supported(member),
                "/States/Expand/ItemProcessor/States/Fill".to_string(),
            )),
        });
        // ---- the sub-workflow OBJECT's declaration reaches the states it declares
        rows.push(Row {
            case: format!("a JSONata ItemProcessor whose state carries {member}"),
            definition: map_definition(
                "ItemProcessor",
                sub_workflow(
                    inner_pass(member, value.clone()),
                    json!({
                        "QueryLanguage": "JSONata",
                        "ProcessorConfig": { "Mode": "INLINE" },
                    }),
                ),
                None,
                None,
            ),
            refused: Some((
                field_not_supported(member),
                "/States/Expand/ItemProcessor/States/Fill".to_string(),
            )),
        });
        // ---- and the DEFINITION's, which is what a sub-workflow's states fall back to
        rows.push(Row {
            case: format!("a JSONata definition whose ItemProcessor state carries {member}"),
            definition: map_definition(
                "ItemProcessor",
                sub_workflow(
                    inner_pass(member, value.clone()),
                    json!({ "ProcessorConfig": { "Mode": "INLINE" } }),
                ),
                None,
                Some("JSONata"),
            ),
            refused: Some((
                field_not_supported(member),
                "/States/Expand/ItemProcessor/States/Fill".to_string(),
            )),
        });
    }
    rows
}

/// A state of a sub-workflow is judged in the query language its own member names, else
/// the one the DEFINITION names: the `QueryLanguage` of the state that declares the
/// sub-workflow decides nothing about the states inside it.
#[tokio::test]
async fn a_sub_workflows_states_take_the_definitions_query_language() {
    let emulator = Emulator::new();

    for (index, Row { case, definition, refused }) in rows().iter().enumerate() {
        let body = json!({ "definition": definition.to_string() });
        let reported = validate(&emulator, case, &body).await;
        let expected = match refused {
            Some(_) => VALIDATION_RESULT_FAIL,
            None => VALIDATION_RESULT_OK,
        };
        assert_eq!(
            result_of(&reported),
            expected,
            "case {case:?}: expected the validation to report {expected}, got {reported:?}"
        );
        if let Some((detail, location)) = refused {
            assert_eq!(
                (
                    members(&reported, "code"),
                    members(&reported, "message"),
                    members(&reported, "location"),
                ),
                (
                    vec![SCHEMA_VALIDATION_FAILED.to_string()],
                    vec![detail.clone()],
                    vec![location.clone()],
                ),
                "case {case:?}: expected one {SCHEMA_VALIDATION_FAILED} diagnostic {detail:?} at \
                 {location:?}, got {reported:?}"
            );
        }

        // What the validation reports and what a create does with the SAME definition
        // cannot disagree, so every row is submitted as well.
        let (status, answered) = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": format!("nested-language-{index}"),
                    "definition": definition.to_string(),
                    "roleArn": ROLE_ARN,
                }),
            )
            .await;
        match refused {
            None => assert_eq!(
                status, 200,
                "case {case:?}: expected the create to be served, got {status} with {answered:?}"
            ),
            Some((detail, location)) => {
                assert_eq!(
                    (status, error_code(&answered), string(&answered, "message")),
                    (
                        400,
                        "InvalidDefinition".to_string(),
                        refusal(detail, location)
                    ),
                    "case {case:?}: expected the create to be refused for {detail:?} at \
                     {location:?}, got {status} with {answered:?}"
                );
            }
        }
    }
}

/// And the state RUNS in that language: a JSONPath state of the sub-workflow a JSONata
/// `Map` state declares applies its own `ResultPath` to each item, and the `Map` state's
/// own JSONata `Output` is evaluated over what those items produced.
#[tokio::test]
async fn an_inner_jsonpath_state_runs_its_own_data_flow() {
    let emulator = Emulator::new();

    let definition = json!({
        "StartAt": "Expand",
        "States": {
            "Expand": {
                "Type": "Map",
                "QueryLanguage": "JSONata",
                "Items": "{% $states.input.items %}",
                "ItemProcessor": {
                    "ProcessorConfig": { "Mode": "INLINE" },
                    "StartAt": "Fill",
                    "States": {
                        "Fill": { "Type": "Pass", "ResultPath": "$.copy", "End": true },
                    },
                },
                "Output": { "filled": "{% $states.result %}" },
                "End": true,
            },
        },
    });
    let arn = create_machine(&emulator, "nested-language-run", &definition.to_string()).await;
    let execution = start_execution(
        &emulator,
        &arn,
        "nested-language-run",
        &json!({ "items": [{ "s": "one" }, { "s": "two" }] }).to_string(),
    )
    .await;
    let settled = settled_execution(&emulator, "an inner JSONPath state", &execution).await;
    assert_eq!(
        settled.get("status").and_then(Value::as_str),
        Some("SUCCEEDED"),
        "expected the execution to succeed, got {settled:?}"
    );
    let output: Value = serde_json::from_str(&string(&settled, "output"))
        .expect("the execution output is JSON");
    assert_eq!(
        output,
        json!({
            "filled": [
                { "s": "one", "copy": { "s": "one" } },
                { "s": "two", "copy": { "s": "two" } },
            ],
        }),
        "expected each item's own ResultPath applied under the Map state's JSONata Output, \
         got {output:?}"
    );
}
