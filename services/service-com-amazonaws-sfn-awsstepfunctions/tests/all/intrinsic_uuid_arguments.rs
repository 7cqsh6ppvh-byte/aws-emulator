// SPDX-License-Identifier: CC0-1.0

//! What `States.UUID` does with the arguments a call of it carries, driven end to end
//! over this service's own wire protocol.
//!
//! The rule under test: `States.UUID` computes nothing FROM an argument, so its argument
//! list is not part of what makes a call one of it — a call carrying none, a reference
//! path, a context path, a literal, a nested invocation or several of them together
//! evaluates each argument like any other intrinsic's and then discards it, the state
//! completes and takes its `Next` transition, and the invocation answers a freshly drawn
//! version-4 identifier. Nothing an argument carries is readable in the value, so no two
//! evaluations — in one state's template, or across executions over the same input —
//! answer the same one.
//!
//! The rows differ along the FORM, the TYPE and the COUNT of the arguments a call
//! carries, which is what the rule generalises over; the counts the intrinsics that do
//! compute from their arguments take are `tests/all/intrinsic_argument_rules.rs`.
//!
//! The harness (`Emulator`, `create_machine`, `settled_execution`, `start_execution`) is
//! `state_machine_lifecycle`'s and the history reader is `execution_history`'s;
//! `tests/all/main.rs` picks this file up, so both are reached through `crate::`.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::execution_history::history;
use crate::state_machine_lifecycle::{
    create_machine, settled_execution, start_execution, Emulator,
};

/// The state that holds the invocation, and the state it transitions to.
const MINT: &str = "Mint";
/// See [`MINT`].
const AFTER: &str = "After";

/// How many executions each row is run as, so that a value is compared with the values
/// every OTHER evaluation of the same definition over the same input produced.
const RUNS_PER_ROW: usize = 2;

/// The document every row reads its arguments from, so that each path in an invocation
/// selects a value and the only thing a row varies is what it hands the function.
fn input() -> String {
    json!({ "seed": 7, "text": "abc", "items": [1, 2, 3], "nested": { "k": 1 } }).to_string()
}

/// A definition whose `Pass` state builds `v` from `invocation` and then transitions.
fn minting_definition(invocation: &str) -> String {
    json!({
        "StartAt": MINT,
        "States": {
            MINT: {
                "Type": "Pass",
                "Parameters": { "v.$": invocation },
                "Next": AFTER,
            },
            AFTER: { "Type": "Pass", "End": true },
        },
    })
    .to_string()
}

/// Whether `value` is rendered as the version-4 universally unique identifier
/// `States.UUID` answers with ("returns a version 4 universally unique identifier (v4
/// UUID)").
///
/// The form is RFC 4122 §4.4's, as the identifiers this service's own documentation
/// shows are written: five groups of 8-4-4-4-12 lowercase hexadecimal digits, the third
/// group opening with the version digit `4` and the fourth with one of the variant digits
/// `8`, `9`, `a` or `b`.
fn is_version_4_uuid(value: &str) -> bool {
    /// The digits of each group of the 8-4-4-4-12 form.
    const GROUPS: [usize; 5] = [8, 4, 4, 4, 12];
    let groups: Vec<&str> = value.split('-').collect();
    if groups.len() != GROUPS.len() {
        return false;
    }
    if !groups.iter().map(|group| group.len()).eq(GROUPS) {
        return false;
    }
    let lowercase_hex = groups
        .iter()
        .all(|group| group.bytes().all(|digit| digit.is_ascii_digit() || matches!(digit, b'a'..=b'f')));
    lowercase_hex
        && groups[2].starts_with('4')
        && groups[3].starts_with(['8', '9', 'a', 'b'])
}

/// The `output` document of an execution that must have SUCCEEDED carrying no failure.
fn succeeded_output(case: &str, described: &Value) -> Value {
    assert_eq!(
        (
            described.get("status").and_then(Value::as_str),
            described.get("error"),
            described.get("cause"),
        ),
        (Some("SUCCEEDED"), None, None),
        "case {case:?}: expected SUCCEEDED with no error or cause, got {described:?}"
    );
    let output = described
        .get("output")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an output in {described:?}"));
    serde_json::from_str(output)
        .unwrap_or_else(|error| panic!("case {case:?}: expected a JSON output, got {error}"))
}

/// The names of the states `execution` entered, in the order its history reports them.
async fn states_entered(emulator: &Emulator, execution: &str) -> Vec<String> {
    history(emulator, execution, json!({}))
        .await
        .iter()
        .filter_map(|event| event.pointer("/stateEnteredEventDetails/name"))
        .filter_map(|name| name.as_str().map(str::to_string))
        .collect()
}

/// Every form of argument list a call of `States.UUID` can carry evaluates: the state
/// completes, the execution reaches its end state, and the value the call answered is a
/// freshly drawn version-4 identifier that no other evaluation answered.
///
/// Each row is run [`RUNS_PER_ROW`] times over the SAME input, and every value from every
/// run of every row goes into one set: the argument decides nothing about the value, so
/// two runs of one definition cannot repeat a value any more than two different rows can.
#[tokio::test]
async fn states_uuid_evaluates_whatever_arguments_a_call_carries() {
    // (case, the invocation as a definition writes it)
    let rows: Vec<(&str, &str)> = vec![
        ("no argument at all", "States.UUID()"),
        ("a reference path to a number", "States.UUID($.seed)"),
        ("a reference path to a string", "States.UUID($.text)"),
        ("a reference path to an array", "States.UUID($.items)"),
        ("a reference path to an object", "States.UUID($.nested)"),
        ("a quoted string literal", "States.UUID('abc')"),
        ("an empty quoted string literal", "States.UUID('')"),
        ("a number literal", "States.UUID(1)"),
        ("a boolean literal", "States.UUID(true)"),
        ("a null literal", "States.UUID(null)"),
        ("a context-object path", "States.UUID($$.Execution.Name)"),
        (
            "a nested invocation",
            "States.UUID(States.Format('{}', $.seed))",
        ),
        (
            "three arguments of three forms",
            "States.UUID($.seed, 'two', 3)",
        ),
        (
            "the whole input document",
            "States.UUID($)",
        ),
    ];

    let emulator = Emulator::new();
    // Every execution is started first and waited for afterwards, so the outcomes the
    // clock owes them come due together; each wait is for the CONDITION of leaving
    // RUNNING, under the harness's own generous deadline.
    let mut started: Vec<(String, String)> = Vec::new();
    for (index, (case, invocation)) in rows.iter().enumerate() {
        let machine = create_machine(
            &emulator,
            &format!("uuid-arguments-{index}"),
            &minting_definition(invocation),
        )
        .await;
        for run in 0..RUNS_PER_ROW {
            let execution =
                start_execution(&emulator, &machine, &format!("run-{run}"), &input()).await;
            started.push(((*case).to_string(), execution));
        }
    }

    let mut minted: BTreeSet<String> = BTreeSet::new();
    for (case, execution) in &started {
        let described = settled_execution(&emulator, case, execution).await;
        let output = succeeded_output(case, &described);
        let value = output
            .get("v")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected a 'v' member in {output:?}"))
            .to_string();
        assert!(
            is_version_4_uuid(&value),
            "case {case:?}: expected a lowercase version-4 UUID, got {value:?}"
        );
        assert_eq!(
            states_entered(&emulator, execution).await,
            vec![MINT.to_string(), AFTER.to_string()],
            "case {case:?}: expected the minting state to complete and transition, got \
             {described:?}"
        );
        assert!(
            minted.insert(value.clone()),
            "case {case:?}: expected a value no other evaluation answered, got the repeated \
             {value:?}"
        );
    }
    assert_eq!(
        minted.len(),
        rows.len() * RUNS_PER_ROW,
        "expected one distinct identifier per evaluation, got {minted:?}"
    );
}

/// One state's template may hold several calls of `States.UUID` written in different
/// forms: every member is built, each from its own draw, and the state transitions.
///
/// The two runs are over the same input, so every one of the six values a run pair
/// produces is a value of its own: nothing in a call is a seed.
#[tokio::test]
async fn one_template_mints_a_value_per_call_however_each_is_written() {
    let definition = json!({
        "StartAt": MINT,
        "States": {
            MINT: {
                "Type": "Pass",
                "Parameters": {
                    "bare.$": "States.UUID()",
                    "pathArg.$": "States.UUID($.seed)",
                    "literalArg.$": "States.UUID('abc')",
                },
                "Next": AFTER,
            },
            AFTER: { "Type": "Pass", "End": true },
        },
    })
    .to_string();

    let emulator = Emulator::new();
    let machine = create_machine(&emulator, "uuid-arguments-together", &definition).await;
    let mut started = Vec::new();
    for run in 0..RUNS_PER_ROW {
        started.push(start_execution(&emulator, &machine, &format!("run-{run}"), &input()).await);
    }

    let mut minted: BTreeSet<String> = BTreeSet::new();
    for (run, execution) in started.iter().enumerate() {
        let case = format!("run {run}");
        let described = settled_execution(&emulator, &case, execution).await;
        let output = succeeded_output(&case, &described);
        let members = output
            .as_object()
            .unwrap_or_else(|| panic!("case {case:?}: expected an object output, got {output:?}"));
        assert_eq!(
            members.keys().cloned().collect::<BTreeSet<String>>(),
            ["bare", "literalArg", "pathArg"]
                .iter()
                .map(|name| (*name).to_string())
                .collect::<BTreeSet<String>>(),
            "case {case:?}: expected a member per call, got {output:?}"
        );
        for (member, value) in members {
            let value = value
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a string {member}, got {value}"));
            assert!(
                is_version_4_uuid(value),
                "case {case:?}: expected a lowercase version-4 UUID for {member}, got {value:?}"
            );
            assert!(
                minted.insert(value.to_string()),
                "case {case:?}: expected {member} to carry a value of its own, got the repeated \
                 {value:?}"
            );
        }
        assert_eq!(
            states_entered(&emulator, execution).await,
            vec![MINT.to_string(), AFTER.to_string()],
            "case {case:?}: expected both states to be entered, got {described:?}"
        );
    }
    assert_eq!(
        minted.len(),
        3 * RUNS_PER_ROW,
        "expected every evaluation across the runs to answer its own identifier, got {minted:?}"
    );
}
