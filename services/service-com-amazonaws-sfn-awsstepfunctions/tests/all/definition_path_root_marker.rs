// SPDX-License-Identifier: CC0-1.0

//! The ROOT MARKER of every value the Amazon States Language reads as a PATH, judged
//! where the definition is SUBMITTED.
//!
//! RULE: a path is written from the data it selects in — "a Path is a string, beginning
//! with `$`", and a path beginning `$$` is evaluated against the context object — so a
//! value at a member the language READS a path at (the `*Path` family of a state, of a
//! catcher and of a `Choice` rule's comparators, and the `Variable` a rule names the
//! value it tests with) that begins at neither selects nothing for ANY execution's data.
//! It is a defect of the language's schema, refused `InvalidDefinition` (HTTP 400) with
//! the schema code, the one fixed sentence such a value is worded with and the JSON path
//! of the field that carries it. WHICH sentence is what the language declares that
//! member as: the two members that take a whole document are worded as the PATH they
//! take (`Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Value must be a
//! valid JSONPath. at /States/<state>/InputPath'`), and every other member names ONE
//! value and is worded as the reference path it is (`'SCHEMA_VALIDATION_FAILED: Value is
//! not a Reference Path: Reference path didn't start with '$' at
//! /States/<state>/ItemsPath'`). Neither sentence quotes the submitted value.
//!
//! The rows span what the rule generalises over: WHICH member carries the path (thirteen
//! of the family, across five state types, plus a rule's `Variable` and a comparator's
//! own `*Path`), WHERE that member sits (a state of the machine, a `Catch` catcher, a
//! `Choice` rule, a state nested in a `Map` processor and in a `Parallel` branch), and
//! the FORM of the value (a bare member name, a dotted path with no root, a relative
//! `@`, a bracketed selector with no root, text that names an intrinsic where none is
//! read, the empty string). The controls are the values such a member MAY carry: the
//! root itself, a path into the data, a path into the context object, a path that reads a
//! variable, the member absent, the member `null` where the language discards through it,
//! and an intrinsic invocation at the two members that read one.
//!
//! Driven end to end over this service's own wire protocol through the production router,
//! and asked of both operations that judge a submitted definition —
//! `CreateStateMachine`, which must refuse it, and `ValidateStateMachineDefinition`,
//! which must report the same subject at the same place.
//!
//! The harness (`Emulator`, `error_code`, `string`, `ROLE_ARN`) is the one
//! `state_machine_lifecycle` builds and the validation readers are
//! `definition_validation`'s; `tests/all/main.rs` picks this file up, so each is reached
//! through `crate::<suite>`.

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::asl::{
    NOT_A_JSONPATH_MESSAGE, NOT_A_REFERENCE_PATH_MESSAGE, REFERENCE_PATH_ROOT_DIAGNOSIS,
    SCHEMA_VALIDATION_FAILED,
};
use service_com_amazonaws_sfn_awsstepfunctions::state::{
    INVALID_STATE_MACHINE_DEFINITION, VALIDATION_RESULT_FAIL, VALIDATION_RESULT_OK,
};

use crate::definition_validation::{diagnostics, result_of, validate};
use crate::state_machine_lifecycle::{error_code, string, Emulator, ROLE_ARN};

/// The sentence the service states for a value that is no path at `member`: what the
/// language declares that member as decides it — the two members that take a whole
/// document are worded as the PATH they take, and every other member names one value and
/// is worded as the reference path it is.
fn sentence(member: &str) -> String {
    match member {
        "InputPath" | "OutputPath" => NOT_A_JSONPATH_MESSAGE.to_string(),
        _ => format!("{NOT_A_REFERENCE_PATH_MESSAGE}: {REFERENCE_PATH_ROOT_DIAGNOSIS}"),
    }
}

/// The whole message a refusal of such a value states: the service's envelope over the
/// one subject the broken schema earns, at `location`.
fn refusal(member: &str, location: &str) -> String {
    format!(
        "{INVALID_STATE_MACHINE_DEFINITION}: \
         '{SCHEMA_VALIDATION_FAILED}: {} at {location}'",
        sentence(member)
    )
}

/// What `CreateStateMachine` answers for `definition`: the status, the error code and the
/// message.
async fn created(emulator: &Emulator, name: &str, definition: &Value) -> (u16, String, String) {
    let body = json!({
        "name": name,
        "definition": definition.to_string(),
        "roleArn": ROLE_ARN,
    });
    let (status, answered) = emulator.call("CreateStateMachine", &body).await;
    let message = match status {
        200 => String::new(),
        _ => string(&answered, "message"),
    };
    (status, error_code(&answered), message)
}

/// A definition whose single state, declared as `Where`, is `state`.
fn one_state(state: Value) -> Value {
    json!({ "StartAt": "Where", "States": { "Where": state } })
}

/// Every FORM of text that is no path, each row differing from the others along what
/// puts it outside the one shape a path has, and whether the two members that also read
/// an INTRINSIC invocation are held to it.
///
/// Source: the language's own definition of a Path ("a string, beginning with `$`") and
/// of the context object's paths (`$$`), which are the two openings a path has; nothing
/// else opens one. A text that names an intrinsic is no path either, but `ErrorPath` and
/// `CausePath` read one as readily as a path, so that row is asked of the other members.
fn not_paths() -> Vec<(&'static str, Value, bool)> {
    vec![
        ("a bare member name", json!("items"), true),
        ("a dotted path with no root", json!("a.b"), true),
        ("a path relative to the entry", json!("@.items"), true),
        ("a bracketed selector with no root", json!("['items']"), true),
        ("an index with no root", json!("[0]"), true),
        ("a JSON pointer into the data", json!("/items/0"), true),
        ("text that names an intrinsic", json!("States.Array(1)"), false),
        ("the empty string", json!(""), true),
        ("a path with the marker in the middle", json!("items.$.id"), true),
    ]
}

/// Every member of the family, the state type that declares it, and the rest of that
/// state's own members — so each row is a definition the member under test is the ONLY
/// problem of.
///
/// Source: the members the language declares per state type
/// (`smithy_query` carries no definition schema, so this is the language's own
/// "States" reference, mirrored by this service's closed field sets): a `Pass`'s
/// `InputPath`/`OutputPath`/`ResultPath`, a `Wait`'s `SecondsPath`/`TimestampPath`, a
/// `Fail`'s `ErrorPath`/`CausePath`, a `Task`'s `HeartbeatSecondsPath` and
/// `TimeoutSecondsPath`, and a `Map`'s `ItemsPath`, `MaxConcurrencyPath`,
/// `ToleratedFailureCountPath` and `ToleratedFailurePercentagePath`.
fn path_members() -> Vec<(&'static str, Value)> {
    let processor = json!({
        "StartAt": "Item",
        "States": { "Item": { "Type": "Pass", "End": true } },
    });
    vec![
        ("InputPath", json!({ "Type": "Pass", "End": true })),
        ("OutputPath", json!({ "Type": "Pass", "End": true })),
        ("ResultPath", json!({ "Type": "Pass", "Result": 1, "End": true })),
        ("SecondsPath", json!({ "Type": "Wait", "End": true })),
        ("TimestampPath", json!({ "Type": "Wait", "End": true })),
        ("ErrorPath", json!({ "Type": "Fail" })),
        ("CausePath", json!({ "Type": "Fail", "Error": "Boom" })),
        (
            "HeartbeatSecondsPath",
            json!({
                "Type": "Task",
                "Resource": "arn:aws:states:::aws-sdk:s3:listBuckets",
                "End": true,
            }),
        ),
        (
            "TimeoutSecondsPath",
            json!({
                "Type": "Task",
                "Resource": "arn:aws:states:::aws-sdk:s3:listBuckets",
                "End": true,
            }),
        ),
        (
            "ItemsPath",
            json!({ "Type": "Map", "ItemProcessor": processor.clone(), "End": true }),
        ),
        (
            "MaxConcurrencyPath",
            json!({ "Type": "Map", "ItemProcessor": processor.clone(), "End": true }),
        ),
        (
            "ToleratedFailureCountPath",
            json!({ "Type": "Map", "ItemProcessor": processor.clone(), "End": true }),
        ),
        (
            "ToleratedFailurePercentagePath",
            json!({ "Type": "Map", "ItemProcessor": processor, "End": true }),
        ),
    ]
}

/// `state` with `member` set to `value`.
fn carrying(state: &Value, member: &str, value: &Value) -> Value {
    let Value::Object(mut members) = state.clone() else {
        panic!("every row's state is an object, got {state:?}")
    };
    members.insert(member.to_string(), value.clone());
    Value::Object(members)
}

/// Every member of the path family is refused when its value is no path, with the schema
/// code, the fixed sentence and the field's own path — whichever member it is and
/// whatever form the value took.
#[tokio::test]
async fn a_path_member_that_does_not_begin_at_the_data_breaks_the_schema() {
    /// The two members the language reads an intrinsic invocation at, which the row that
    /// writes one is not asked of.
    const READS_AN_INTRINSIC: [&str; 2] = ["CausePath", "ErrorPath"];

    let emulator = Emulator::new();
    let mut index = 0usize;
    for (member, state) in path_members() {
        let expected = refusal(member, &format!("/States/Where/{member}"));
        for (case, written, every_member) in not_paths() {
            if !every_member && READS_AN_INTRINSIC.contains(&member) {
                continue;
            }
            index += 1;
            let definition = one_state(carrying(&state, member, &written));
            let (status, code, message) =
                created(&emulator, &format!("no-root-{index}"), &definition).await;
            assert_eq!(
                (status, code.as_str()),
                (400, "InvalidDefinition"),
                "case {member} with {case:?}: expected 400 InvalidDefinition, got {status} \
                 {code} with {message:?}"
            );
            assert_eq!(
                message, expected,
                "case {member} with {case:?}: expected the message {expected:?}, got \
                 {message:?}"
            );
        }
    }
}

/// And the values such a member MAY carry are accepted: the rule is about the opening of
/// a path and about nothing else.
///
/// The rows differ along the form the value takes (the root itself, a member of the
/// data, a path into the context object, a path that reads a variable, a bracketed
/// segment, the member left out, the member `null` where the language discards through
/// it) and along the member they are written at.
#[tokio::test]
async fn a_value_the_member_may_carry_is_accepted() {
    // (case, the member, the state, the value or `None` for the member left out)
    let rows: Vec<(&str, &str, Value, Option<Value>)> = vec![
        (
            "the root itself",
            "InputPath",
            json!({ "Type": "Pass", "End": true }),
            Some(json!("$")),
        ),
        (
            "a member of the state's data",
            "OutputPath",
            json!({ "Type": "Pass", "End": true }),
            Some(json!("$.only")),
        ),
        (
            "a path into the context object",
            "InputPath",
            json!({ "Type": "Pass", "End": true }),
            Some(json!("$$.Execution.Id")),
        ),
        (
            "a bracketed segment",
            "ItemsPath",
            json!({
                "Type": "Map",
                "ItemProcessor": {
                    "StartAt": "Item",
                    "States": { "Item": { "Type": "Pass", "End": true } },
                },
                "End": true,
            }),
            Some(json!("$['items']")),
        ),
        (
            "a path that reads a variable a preceding state assigned",
            "InputPath",
            json!({ "Type": "Pass", "End": true }),
            Some(json!("$kept.id")),
        ),
        (
            "the member left out",
            "InputPath",
            json!({ "Type": "Pass", "End": true }),
            None,
        ),
        (
            "the member null, which discards the result",
            "ResultPath",
            json!({ "Type": "Pass", "Result": 1, "End": true }),
            Some(json!(null)),
        ),
        (
            "the member null, which hands the state no input",
            "InputPath",
            json!({ "Type": "Pass", "End": true }),
            Some(json!(null)),
        ),
        (
            // "ErrorPath and CausePath can be a reference path or an intrinsic
            // function", so an invocation is a value those two may carry.
            "an intrinsic invocation at a Fail state's CausePath",
            "CausePath",
            json!({ "Type": "Fail", "Error": "Boom" }),
            Some(json!("States.Format('why: {}', $.reason)")),
        ),
        (
            "an intrinsic invocation at a Fail state's ErrorPath",
            "ErrorPath",
            json!({ "Type": "Fail" }),
            Some(json!("States.Format('{}', $.name)")),
        ),
    ];

    let emulator = Emulator::new();
    for (index, (case, member, state, written)) in rows.iter().enumerate() {
        let state = match written {
            Some(value) => carrying(state, member, value),
            None => state.clone(),
        };
        // The one state is reached from a state that ASSIGNS the variable a row may
        // read, so a path naming one is no undefined read.
        let definition = json!({
            "StartAt": "Keep",
            "States": {
                "Keep": {
                    "Type": "Pass",
                    "Assign": { "kept": { "id": 1 } },
                    "Next": "Where",
                },
                "Where": state,
            },
        });
        let (status, code, message) =
            created(&emulator, &format!("rooted-{index}"), &definition).await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (200, "<no __type>", ""),
            "case {case:?} at {member}: expected the definition to be created, got {status} \
             {code} with {message:?}"
        );
    }
}

/// WHERE the member sits is the only part of the subject that varies, and
/// `ValidateStateMachineDefinition` reports the same subject at the same place as the
/// create refuses it with.
///
/// The rows differ along the position of the field: a state of the machine itself, a
/// `Catch` catcher's own `ResultPath`, a `Choice` rule's `Variable`, a comparator's own
/// `*Path`, a state nested in a `Map`'s item processor, and a state nested in a
/// `Parallel` branch.
#[tokio::test]
async fn the_place_of_the_field_is_the_only_variable_part() {
    let bad = "items";
    let nested = json!({ "Type": "Pass", "InputPath": bad, "End": true });

    // (case, the definition, the place the subject must be placed at)
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "a state of the machine itself",
            one_state(json!({ "Type": "Pass", "InputPath": bad, "End": true })),
            "/States/Where/InputPath".to_string(),
        ),
        (
            "a catcher's own ResultPath",
            one_state(json!({
                "Type": "Task",
                "Resource": "arn:aws:states:::aws-sdk:s3:listBuckets",
                "Catch": [{
                    "ErrorEquals": ["States.ALL"],
                    "ResultPath": bad,
                    "Next": "Where",
                }],
                "End": true,
            })),
            "/States/Where/Catch[0]/ResultPath".to_string(),
        ),
        (
            "a Choice rule's Variable",
            json!({
                "StartAt": "Where",
                "States": {
                    "Where": {
                        "Type": "Choice",
                        "Choices": [{ "Variable": bad, "IsPresent": true, "Next": "End" }],
                        "Default": "End",
                    },
                    "End": { "Type": "Succeed" },
                },
            }),
            "/States/Where/Choices[0]/Variable".to_string(),
        ),
        (
            "a Choice rule comparator that reads its operand from a path",
            json!({
                "StartAt": "Where",
                "States": {
                    "Where": {
                        "Type": "Choice",
                        "Choices": [{
                            "Variable": "$.size",
                            "NumericEqualsPath": bad,
                            "Next": "End",
                        }],
                        "Default": "End",
                    },
                    "End": { "Type": "Succeed" },
                },
            }),
            "/States/Where/Choices[0]/NumericEqualsPath".to_string(),
        ),
        (
            "a state of a Map's item processor",
            one_state(json!({
                "Type": "Map",
                "ItemProcessor": {
                    "StartAt": "Item",
                    "States": { "Item": nested.clone() },
                },
                "End": true,
            })),
            "/States/Where/ItemProcessor/States/Item/InputPath".to_string(),
        ),
        (
            "an ItemBatcher's own path member",
            one_state(json!({
                "Type": "Map",
                "ItemProcessor": {
                    "StartAt": "Item",
                    "States": { "Item": { "Type": "Pass", "End": true } },
                },
                "ItemBatcher": { "MaxItemsPerBatchPath": bad },
                "End": true,
            })),
            "/States/Where/ItemBatcher/MaxItemsPerBatchPath".to_string(),
        ),
        (
            "a state of a Parallel branch",
            one_state(json!({
                "Type": "Parallel",
                "Branches": [{
                    "StartAt": "Leg",
                    "States": { "Leg": nested },
                }],
                "End": true,
            })),
            "/States/Where/Branches[0]/States/Leg/InputPath".to_string(),
        ),
    ];

    let emulator = Emulator::new();
    for (index, (case, definition, location)) in rows.iter().enumerate() {
        // The member the place names, which is what decides the sentence it earns.
        let member = location
            .rsplit_once('/')
            .map(|(_, member)| member)
            .unwrap_or_else(|| panic!("case {case:?}: {location} names a member"));
        let expected = refusal(member, location);
        let (status, code, message) =
            created(&emulator, &format!("placed-{index}"), definition).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidDefinition"),
            "case {case:?}: expected 400 InvalidDefinition, got {status} {code} with {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?}"
        );

        // And the operation that judges a definition without creating one says the same
        // thing in its own shape: the definition FAILS verification, with a diagnostic
        // under the schema code at that very place.
        let validated = validate(
            &emulator,
            case,
            &json!({ "definition": definition.to_string() }),
        )
        .await;
        assert_eq!(
            result_of(&validated),
            VALIDATION_RESULT_FAIL,
            "case {case:?}: expected {VALIDATION_RESULT_FAIL}, got {validated:?}"
        );
        let reported: Vec<(String, String, String)> = diagnostics(&validated)
            .iter()
            .map(|diagnostic| {
                (
                    string(diagnostic, "code"),
                    string(diagnostic, "location"),
                    string(diagnostic, "message"),
                )
            })
            .collect();
        assert!(
            reported.contains(&(
                SCHEMA_VALIDATION_FAILED.to_string(),
                location.clone(),
                sentence(member),
            )),
            "case {case:?}: expected the subject at {location}, got {reported:?}"
        );
    }
}

/// A definition every path of which is written from the data verifies, so the rule
/// refuses nothing a client may write: the control for the table above, over the same
/// positions.
#[tokio::test]
async fn a_definition_whose_paths_are_all_rooted_verifies() {
    let emulator = Emulator::new();
    let definition = json!({
        "StartAt": "Where",
        "States": {
            "Where": {
                "Type": "Map",
                "ItemsPath": "$.items",
                "MaxConcurrencyPath": "$.at_once",
                "ItemProcessor": {
                    "StartAt": "Item",
                    "States": {
                        "Item": {
                            "Type": "Choice",
                            "Choices": [{
                                "Variable": "$.size",
                                "NumericEqualsPath": "$.want",
                                "Next": "Done",
                            }],
                            "Default": "Done",
                        },
                        "Done": { "Type": "Pass", "OutputPath": "$$.State.Name", "End": true },
                    },
                },
                "ResultPath": "$.placed",
                "End": true,
            },
        },
    });
    let validated = validate(
        &emulator,
        "every path rooted",
        &json!({ "definition": definition.to_string() }),
    )
    .await;
    assert_eq!(
        (result_of(&validated), diagnostics(&validated).len()),
        (VALIDATION_RESULT_OK, 0),
        "expected a clean verification, got {validated:?}"
    );
}
