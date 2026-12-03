// SPDX-License-Identifier: CC0-1.0

//! The DEEP SCAN (`..`) of a JSONPath a `*Path` member is written with, driven over this
//! service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! The rule under test: a field that takes a PATH takes a JSONPath, whose segments may
//! select MANY nodes — the descendant step applies the selector written after it to the
//! value it is applied to and to every value nested inside it — and the value such a field
//! is given is the LIST of the nodes selected, in document order. A field that takes a
//! REFERENCE PATH ("a Path with syntax limited so that it can identify only a single
//! node") takes no such step, so a definition writing one there is refused where it is
//! submitted (`crate::path_selectors` asserts that half).
//!
//! The rows span what the rule generalises over: which field carries the path
//! (`InputPath`, `OutputPath`, a payload template's `"<name>.$"` inside `Parameters` and
//! inside `ResultSelector`), what the step is followed by (a member name, a bracketed
//! member name, the wildcard, a filter), at which DEPTH the matching values sit (the root's
//! own member, one nested level, several), and how many match (none, one, several).
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `settled_execution`) is
//! the one `state_machine_lifecycle` builds; `tests/all/main.rs` is this binary's crate
//! root, so it is reached through `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{
    create_machine, settled_execution, start_execution, Emulator,
};

/// The document every row's path is evaluated against: the same member name at three
/// depths, carrying entries a filter selects among.
const INPUT: &str = r#"{
    "interests": [
        { "category": "home", "name": "garden" },
        { "category": "work", "name": "ledger" }
    ],
    "people": {
        "ada": {
            "interests": [
                { "category": "home", "name": "pantry" },
                { "category": "sport", "name": "rowing" }
            ]
        },
        "bob": { "interests": [] }
    }
}"#;

/// A definition whose one `Pass` state carries `members`, so what the state puts out is
/// what the row's path selected.
fn one_pass(members: Value) -> String {
    let mut state = json!({ "Type": "Pass", "End": true });
    for (member, value) in members.as_object().expect("the row's state members") {
        state[member] = value.clone();
    }
    json!({ "StartAt": "P", "States": { "P": state } }).to_string()
}

/// A definition whose one `Parallel` state runs `branches` — each a machine whose one
/// `Pass` state puts out the literal it carries — and carries `members` beside them, so
/// what the state puts out is what the row's `ResultSelector` selected from the LIST of
/// branch results.
fn one_parallel(branch_results: &[Value], members: Value) -> String {
    let branches: Vec<Value> = branch_results
        .iter()
        .enumerate()
        .map(|(index, result)| {
            json!({
                "StartAt": format!("B{index}"),
                "States": {
                    format!("B{index}"): { "Type": "Pass", "Result": result, "End": true },
                },
            })
        })
        .collect();
    let mut state = json!({ "Type": "Parallel", "Branches": branches, "End": true });
    for (member, value) in members.as_object().expect("the row's state members") {
        state[member] = value.clone();
    }
    json!({ "StartAt": "P", "States": { "P": state } }).to_string()
}

/// Run `definition` on [`INPUT`] and report the document it put out, requiring the
/// execution to have SUCCEEDED.
async fn put_out(emulator: &Emulator, named: &str, case: &str, definition: &str) -> Value {
    let machine = create_machine(emulator, named, definition).await;
    let execution = start_execution(emulator, &machine, "only", INPUT).await;
    let described = settled_execution(emulator, case, &execution).await;
    assert_eq!(
        described.get("status").and_then(Value::as_str),
        Some("SUCCEEDED"),
        "case {case:?}: expected the path to be evaluated, got {described:?}"
    );
    described
        .get("output")
        .and_then(Value::as_str)
        .map(|text| {
            serde_json::from_str(text)
                .unwrap_or_else(|error| panic!("case {case:?}: the output is JSON: {error}"))
        })
        .unwrap_or_else(|| panic!("case {case:?}: expected an output in {described:?}"))
}

/// A path carrying the deep scan selects the nodes it names at every depth, in document
/// order.
#[tokio::test]
async fn a_deep_scan_selects_the_nodes_it_names_at_every_depth() {
    let emulator = Emulator::new();

    // (case, the InputPath, the document the state must put out)
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "the step followed by a member name",
            "$..interests",
            json!([
                [
                    { "category": "home", "name": "garden" },
                    { "category": "work", "name": "ledger" }
                ],
                [
                    { "category": "home", "name": "pantry" },
                    { "category": "sport", "name": "rowing" }
                ],
                []
            ]),
        ),
        (
            "the step followed by a bracketed member name",
            "$..['interests']",
            json!([
                [
                    { "category": "home", "name": "garden" },
                    { "category": "work", "name": "ledger" }
                ],
                [
                    { "category": "home", "name": "pantry" },
                    { "category": "sport", "name": "rowing" }
                ],
                []
            ]),
        ),
        (
            "the step and a filter over what it found",
            "$..interests[?(@.category=='home')]",
            json!([
                { "category": "home", "name": "garden" },
                { "category": "home", "name": "pantry" }
            ]),
        ),
        (
            "the step and a filter nothing matches",
            "$..interests[?(@.category=='space')]",
            json!([]),
        ),
        (
            "the step and an index of what it found",
            "$..interests[0]",
            json!([
                { "category": "home", "name": "garden" },
                { "category": "home", "name": "pantry" }
            ]),
        ),
        (
            "the step followed by a member no depth carries",
            "$..hobbies",
            json!([]),
        ),
        (
            "a member of the root, then the step",
            "$.people..interests",
            json!([
                [
                    { "category": "home", "name": "pantry" },
                    { "category": "sport", "name": "rowing" }
                ],
                []
            ]),
        ),
    ];

    for (index, (case, path, expected)) in rows.into_iter().enumerate() {
        let definition = one_pass(json!({ "InputPath": path }));
        let output = put_out(&emulator, &format!("deep-scan-{index}"), case, &definition).await;
        assert_eq!(
            output, expected,
            "case {case:?}: expected {expected}, got {output}"
        );
    }
}

/// The same step in the other fields that take a PATH: an `OutputPath`, and a payload
/// template's `"<name>.$"` in `Parameters` and in a `ResultSelector`.
#[tokio::test]
async fn every_field_that_takes_a_path_evaluates_the_deep_scan() {
    let emulator = Emulator::new();
    let homes = json!([
        { "category": "home", "name": "garden" },
        { "category": "home", "name": "pantry" }
    ]);

    // (case, the definition, the document the state must put out)
    let rows: Vec<(&str, String, Value)> = vec![
        (
            "an OutputPath",
            one_pass(json!({ "OutputPath": "$..interests[?(@.category=='home')]" })),
            homes.clone(),
        ),
        (
            "a payload template's member",
            one_pass(json!({
                "Parameters": { "homes.$": "$..interests[?(@.category=='home')]" },
            })),
            json!({ "homes": homes }),
        ),
        (
            // A `ResultSelector` is applied to the state's own RESULT, which for a
            // `Parallel` state is the LIST of what its branches put out: the wildcard
            // applied twice flattens that list, exactly as it does over a state's input.
            "a ResultSelector flattening a Parallel state's results",
            one_parallel(
                &[json!([1, 2]), json!([3])],
                json!({ "ResultSelector": { "flat.$": "$[*][*]" } }),
            ),
            json!({ "flat": [1, 2, 3] }),
        ),
        (
            "a ResultSelector carrying the deep scan",
            one_parallel(
                &[json!({ "n": 1 }), json!({ "c": { "n": 2 } })],
                json!({ "ResultSelector": { "ns.$": "$..n" } }),
            ),
            json!({ "ns": [1, 2] }),
        ),
    ];

    for (index, (case, definition, expected)) in rows.into_iter().enumerate() {
        let output = put_out(&emulator, &format!("path-field-{index}"), case, &definition).await;
        assert_eq!(
            output, expected,
            "case {case:?}: expected {expected}, got {output}"
        );
    }
}
