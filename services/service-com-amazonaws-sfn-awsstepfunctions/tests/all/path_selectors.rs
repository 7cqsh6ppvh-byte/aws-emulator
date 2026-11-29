// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SELECTORS a `*Path` member of the Amazon States Language may
//! be written with, driven over this service's own wire protocol.
//!
//! The rule under test: a field that takes a PATH takes a JSONPath, which may select many
//! nodes — the WILDCARD names every member of the value it is applied to, and a FILTER
//! names the members whose own comparison holds — and the value such a field is given is
//! the LIST of the nodes the path selected, in document order, a path that matched none
//! selecting the list of no nodes. A field that takes a REFERENCE PATH takes "a Path with
//! syntax limited so that it can identify only a single node", so a selector over the
//! members of a value is no reference path and the state that wrote one fails.
//!
//! The rows span what the rule generalises over: which field the path is written in
//! (`InputPath`, `OutputPath`, a payload template's `"<name>.$"`), which selector it
//! carries and in which form (`[*]`, `.*`, `[?(…)]`, `[?…]`), what the comparison is
//! (each of the six operators), what it is against (a string, a number, a flag, null),
//! how many nodes match (none, one, several) and what follows the selector (nothing, a
//! member of each selected node).

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::asl::RESULT_PATH_ERROR;

use crate::state_machine_lifecycle::{
    create_machine, describe_execution, start_execution, Emulator,
};

/// How long a row waits for its execution to leave `RUNNING`: generous, because what is
/// asserted is the OUTCOME rather than how fast the host reached it.
const PATIENCE: Duration = Duration::from_secs(30);

/// The document every row's path is evaluated against: a list of entries with a member of
/// each kind a comparison is written against, and one member outside that list.
const INPUT: &str = r#"{
    "items": [
        { "key": "a", "size": 1, "live": true, "note": null },
        { "key": "b", "size": 2, "live": false, "note": "second" },
        { "key": "c", "size": 3, "live": true, "note": "third" }
    ],
    "only": { "one": "value" }
}"#;

/// Poll one execution until it has left `RUNNING`, and report what it ended as.
async fn settled(emulator: &Emulator, execution_arn: &str, case: &str) -> Value {
    let began = Instant::now();
    loop {
        let described = describe_execution(emulator, execution_arn).await;
        if described.get("status").and_then(Value::as_str) != Some("RUNNING") {
            return described;
        }
        assert!(
            began.elapsed() < PATIENCE,
            "case {case:?}: expected a terminal status within {PATIENCE:?}, got {described:?}"
        );
        ::tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Run `definition` on [`INPUT`] and report the document it put out, requiring the
/// execution to have SUCCEEDED.
async fn put_out(emulator: &Emulator, named: &str, definition: &str, case: &str) -> Value {
    let machine = create_machine(emulator, named, definition).await;
    let execution = start_execution(emulator, &machine, "only", INPUT).await;
    let described = settled(emulator, &execution, case).await;
    assert_eq!(
        described.get("status").and_then(Value::as_str),
        Some("SUCCEEDED"),
        "case {case:?}: expected SUCCEEDED, got {described:?}"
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

/// One state machine whose single `Pass` state puts out what `path` selected, through the
/// field `field`.
fn selecting(field: &str, path: &str) -> String {
    json!({
        "StartAt": "Select",
        "States": {
            "Select": { "Type": "Pass", field: path, "End": true },
        },
    })
    .to_string()
}

/// A path carrying a WILDCARD or a FILTER selects the LIST of the nodes it names, which is
/// the value the field it is written in is given.
///
/// The rows differ along the selector and its form, the comparison and the literal it is
/// against, how many nodes match, and what follows the selector.
#[tokio::test]
async fn a_path_that_selects_many_nodes_is_given_the_list_it_selected() {
    // (case, the path, the list it selects)
    let rows: &[(&str, &str, Value)] = &[
        (
            "the wildcard subscript over a list",
            "$.items[*].key",
            json!(["a", "b", "c"]),
        ),
        (
            "the wildcard subscript over a list, with nothing after it",
            "$.items[*].size",
            json!([1, 2, 3]),
        ),
        (
            "the wildcard in the dot form, over one object's members",
            "$.only.*",
            json!(["value"]),
        ),
        (
            "a filter on a member's text, in the parenthesised form",
            "$.items[?(@.key == 'b')].size",
            json!([2]),
        ),
        (
            "the same filter written without the parentheses",
            "$.items[?@.key == 'b'].size",
            json!([2]),
        ),
        (
            "a filter whose literal is in double quotes",
            "$.items[?(@.key == \"c\")].key",
            json!(["c"]),
        ),
        (
            "a filter on a member's text that is not the one named",
            "$.items[?(@.key != 'a')].key",
            json!(["b", "c"]),
        ),
        (
            "a filter on a number, greater than",
            "$.items[?(@.size > 1)].key",
            json!(["b", "c"]),
        ),
        (
            "a filter on a number, at most",
            "$.items[?(@.size <= 2)].key",
            json!(["a", "b"]),
        ),
        (
            "a filter on a number, less than",
            "$.items[?(@.size < 2)].key",
            json!(["a"]),
        ),
        (
            "a filter on a number, at least",
            "$.items[?(@.size >= 3)].key",
            json!(["c"]),
        ),
        (
            "a filter on a flag",
            "$.items[?(@.live == true)].key",
            json!(["a", "c"]),
        ),
        (
            "a filter on a member carrying null",
            "$.items[?(@.note == null)].key",
            json!(["a"]),
        ),
        (
            "a filter the entries match in a bracketed member name",
            "$.items[?(@['key'] == 'a')].size",
            json!([1]),
        ),
        (
            "a filter nothing matches selects the list of no nodes",
            "$.items[?(@.key == 'absent')].key",
            json!([]),
        ),
        (
            "a filter selecting the whole entry",
            "$.items[?(@.size == 3)]",
            json!([{ "key": "c", "size": 3, "live": true, "note": "third" }]),
        ),
    ];

    let emulator = Emulator::new();
    for (index, (case, path, expected)) in rows.iter().enumerate() {
        // The same path through each of the two fields that take one: what a path
        // SELECTS is the path's own, so the field it is written in cannot change it.
        for (field, named) in [("InputPath", "input"), ("OutputPath", "output")] {
            let definition = selecting(field, path);
            let output = put_out(
                &emulator,
                &format!("path-{named}-{index}"),
                &definition,
                case,
            )
            .await;
            assert_eq!(
                output, *expected,
                "case {case:?} through {field}: expected {expected}, got {output}"
            );
        }
        // And through a payload template's own field, where the list is the value that
        // member is built with.
        let definition = json!({
            "StartAt": "Select",
            "States": {
                "Select": {
                    "Type": "Pass",
                    "Parameters": { "selected.$": path },
                    "End": true,
                },
            },
        })
        .to_string();
        let output = put_out(
            &emulator,
            &format!("path-parameters-{index}"),
            &definition,
            case,
        )
        .await;
        assert_eq!(
            output,
            json!({ "selected": expected }),
            "case {case:?} through a payload template: expected {expected}, got {output}"
        );
    }
}

/// A path of single-node segments alone still selects the ONE node it names, so a
/// reference path is read exactly as it was.
///
/// The rows differ along the segment forms: a member, a bracketed member, an index, and
/// the whole document.
#[tokio::test]
async fn a_path_of_single_node_segments_selects_the_one_node_it_names() {
    // (case, the path, the node it selects)
    let rows: &[(&str, &str, Value)] = &[
        ("a member", "$.only", json!({ "one": "value" })),
        ("a member of a member", "$.only.one", json!("value")),
        ("a bracketed member", "$['only']['one']", json!("value")),
        (
            "an index of a list",
            "$.items[1].key",
            json!("b"),
        ),
        ("the whole document", "$.items[2].size", json!(3)),
    ];

    let emulator = Emulator::new();
    for (index, (case, path, expected)) in rows.iter().enumerate() {
        let definition = selecting("InputPath", path);
        let output = put_out(&emulator, &format!("single-{index}"), &definition, case).await;
        assert_eq!(
            output, *expected,
            "case {case:?}: expected {expected}, got {output}"
        );
    }
}

/// A `ResultPath` is a REFERENCE path — "a Path with syntax limited so that it can
/// identify only a single node" — so a selector over the members of a value names no place
/// to put a result and the state fails with the language's own error for it.
///
/// The rows differ along the selector and the form it is written in.
#[tokio::test]
async fn a_selector_over_many_nodes_is_no_reference_path() {
    // (case, the ResultPath)
    let rows: &[(&str, &str)] = &[
        ("the wildcard subscript", "$.items[*]"),
        ("the wildcard in the dot form", "$.items.*"),
        ("a filter", "$.items[?(@.key == 'a')]"),
    ];

    let emulator = Emulator::new();
    for (index, (case, path)) in rows.iter().enumerate() {
        let definition = json!({
            "StartAt": "Place",
            "States": {
                "Place": {
                    "Type": "Pass",
                    "Result": { "placed": true },
                    "ResultPath": path,
                    "End": true,
                },
            },
        })
        .to_string();
        let machine = create_machine(&emulator, &format!("result-path-{index}"), &definition).await;
        let execution = start_execution(&emulator, &machine, "only", INPUT).await;
        let described = settled(&emulator, &execution, case).await;
        assert_eq!(
            (
                described.get("status").and_then(Value::as_str),
                described.get("error").and_then(Value::as_str),
            ),
            (Some("FAILED"), Some(RESULT_PATH_ERROR)),
            "case {case:?}: expected the reference-path failure, got {described:?}"
        );
        assert!(
            described
                .get("cause")
                .and_then(Value::as_str)
                .is_some_and(|cause| cause.contains(path)),
            "case {case:?}: the cause names the path that was written, got {described:?}"
        );
    }
}

/// A filter this service does not follow is refused rather than evaluated, so a definition
/// cannot ask one state to walk the document again per entry.
///
/// The rows differ along what the expression asks for: a comparison between two paths, a
/// conjunction of comparisons, a function, a comparison against nothing at all, and an
/// expression that is no comparison.
#[tokio::test]
async fn a_filter_this_service_does_not_follow_is_refused() {
    // (case, the path)
    let rows: &[(&str, &str)] = &[
        (
            "a comparison between two members of the entry",
            "$.items[?(@.key == @.note)]",
        ),
        (
            "a conjunction of comparisons",
            "$.items[?(@.size > 1 && @.live == true)]",
        ),
        ("a function over the entry", "$.items[?(length(@.key) == 1)]"),
        ("a comparison against nothing", "$.items[?(@.key ==)]"),
        ("an expression that compares nothing", "$.items[?(@.key)]"),
        (
            "a comparison that reads something other than the entry",
            "$.items[?($.only == 'value')]",
        ),
        (
            "a filter nested inside a filter's own comparison",
            "$.items[?(@.items[?(@.key == 'a')] == 'a')]",
        ),
        (
            "a comparison that reads a selector over the entry's members",
            "$.items[?(@.* == 'a')]",
        ),
    ];

    let emulator = Emulator::new();
    for (index, (case, path)) in rows.iter().enumerate() {
        let definition = selecting("InputPath", path);
        let machine = create_machine(&emulator, &format!("filter-{index}"), &definition).await;
        let execution = start_execution(&emulator, &machine, "only", INPUT).await;
        let described = settled(&emulator, &execution, case).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("FAILED"),
            "case {case:?}: expected the filter to be refused, got {described:?}"
        );
        assert!(
            described
                .get("cause")
                .and_then(Value::as_str)
                .is_some_and(|cause| cause.contains(path)),
            "case {case:?}: the cause names the path that was written, got {described:?}"
        );
    }
}
