// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the MEMBER ORDER the JSONata cast `$string` writes a document in,
//! driven over this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! RULE: `$string` writes a JSON object's members in the order the document it is applied
//! to carries them — the same order in the compact one-argument form and in the
//! prettified two-argument form, which differ only in the whitespace between the members:
//! the compact form carries none, and the prettified form opens one line per member and
//! indents it two spaces per level of nesting.
//!
//! Why it is a rule and not a preference: the cast is how a workflow turns structured data
//! into the payload of a downstream call, so a client that compares, signs or hashes that
//! text reads the document it handed in — and the two forms of one cast cannot disagree
//! about what that document is.
//!
//! The rows differ along what the rule generalises over: the order the members are written
//! in relative to their names (reversed, mixed, already sorted), how many there are (none,
//! one, several), how deeply they nest (a document inside a document, a document inside an
//! array), the types of the values and HOW the expression reaches the document (through the
//! reserved `$states.input`, through the context item, and through a variable a state
//! before it assigned).
//!
//! Where one document writes the SAME member names in two DIFFERENT orders, the names an
//! object carries no longer decide one order: the second test pins what the service does
//! then — one order, by name, and the same text twice.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `settled_execution`) is
//! the one `state_machine_lifecycle` builds; `tests/all/main.rs` picks this file up, so
//! each is reached through `crate::<suite>`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{
    create_machine, settled_execution, start_execution, Emulator,
};

/// The two members every row's `Output` carries: the compact cast of the document the row
/// names, and the prettified cast of that same document.
const COMPACT: &str = "compact";
const PRETTY: &str = "pretty";

/// A JSONata definition whose one `Pass` state casts `expression` both ways.
///
/// `assigns` is what a state BEFORE it `Assign`s, for the row that reaches its document
/// through a variable: a state's assignments are in scope for the states after it, so the
/// cast is written in a state of its own.
fn casting(expression: &str, assigns: Option<Value>) -> String {
    let cast = json!({
        "Type": "Pass",
        "Output": {
            PRETTY: format!("{{% $string({expression}, true) %}}"),
            COMPACT: format!("{{% $string({expression}) %}}"),
        },
        "End": true,
    });
    let machine = match assigns {
        None => json!({ "StartAt": "Cast", "States": { "Cast": cast } }),
        Some(assigns) => json!({
            "StartAt": "Keep",
            "States": {
                "Keep": { "Type": "Pass", "Assign": assigns, "Next": "Cast" },
                "Cast": cast,
            },
        }),
    };
    let mut definition = machine;
    definition
        .as_object_mut()
        .expect("the definition is an object")
        .insert("QueryLanguage".to_string(), json!("JSONata"));
    definition.to_string()
}

/// The output of a settled execution, as the document it carries.
fn output_of(described: &Value) -> Value {
    described
        .get("output")
        .and_then(Value::as_str)
        .map(|text| serde_json::from_str(text).expect("the output is JSON"))
        .unwrap_or(Value::Null)
}

/// One row: the document the execution is started with, the expression the cast is
/// applied to, what the state assigns first, and the document the cast must write — which
/// is a part of the input document, so the expected text is derived from the row's own
/// document rather than written out.
struct Row {
    case: &'static str,
    input: Value,
    expression: &'static str,
    assigns: Option<Value>,
    /// The RFC 6901 pointer that reads the document the cast is applied to out of
    /// `input`; the empty pointer is the whole document.
    cast: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "members written in the reverse of their sorted order",
            input: json!({ "doc": { "sku": "A-17", "qty": 3, "tags": ["x", "y"] } }),
            expression: "$states.input.doc",
            assigns: None,
            cast: "/doc",
        },
        Row {
            case: "members already written in their sorted order",
            input: json!({ "doc": { "alpha": 1, "beta": 2, "gamma": 3 } }),
            expression: "$states.input.doc",
            assigns: None,
            cast: "/doc",
        },
        Row {
            case: "one member only",
            input: json!({ "doc": { "sku": "A-17" } }),
            expression: "$states.input.doc",
            assigns: None,
            cast: "/doc",
        },
        Row {
            case: "no members at all",
            input: json!({ "doc": {} }),
            expression: "$states.input.doc",
            assigns: None,
            cast: "/doc",
        },
        Row {
            case: "a document nested inside a document, each in its own order",
            input: json!({
                "doc": {
                    "zone": "eu",
                    "inner": { "second": 2, "first": 1 },
                    "any": null,
                    "empty": [],
                }
            }),
            expression: "$states.input.doc",
            assigns: None,
            cast: "/doc",
        },
        Row {
            case: "documents inside an array",
            input: json!({ "doc": { "rows": [{ "z": true, "a": false }, { "n": 1.5 }] } }),
            expression: "$states.input.doc",
            assigns: None,
            cast: "/doc",
        },
        Row {
            case: "the whole input document, reached through the reserved term",
            input: json!({ "second": 2, "first": 1, "third": [3] }),
            expression: "$states.input",
            assigns: None,
            cast: "",
        },
        Row {
            case: "the whole input document, reached through the context item",
            input: json!({ "zulu": 1, "alpha": 2 }),
            expression: "$",
            assigns: None,
            cast: "",
        },
        Row {
            case: "a document a state before it assigned to a variable",
            input: json!({ "doc": { "later": 2, "earlier": 1 } }),
            expression: "$kept",
            assigns: Some(json!({ "kept": "{% $states.input.doc %}" })),
            cast: "/doc",
        },
    ]
}

/// Both forms of `$string` write the document's members in the order the document carries
/// them, and differ only in the whitespace between them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_cast_of_a_document_keeps_the_member_order_the_document_carries() {
    let emulator = Emulator::new();
    let rows = rows();
    // Every row's execution is started before any is read: each settles on the clock the
    // service owes it, so the rows settle together rather than one after another.
    let mut started = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let definition = casting(row.expression, row.assigns.clone());
        let machine = create_machine(&emulator, &format!("cast-order-{index}"), &definition).await;
        let input = row.input.to_string();
        started.push(start_execution(&emulator, &machine, "only", &input).await);
    }

    for (row, execution) in rows.iter().zip(started) {
        let case = row.case;
        let described = settled_execution(&emulator, case, &execution).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: expected the cast to evaluate, got {described:?}"
        );
        let produced = output_of(&described);
        // The document the cast was applied to, read out of the row's own input: the
        // text the cast must write is that document's text, so the two cannot drift.
        let document = row
            .input
            .pointer(row.cast)
            .unwrap_or_else(|| panic!("case {case:?}: the row names a document of its input"));
        let compact = document.to_string();
        let pretty = serde_json::to_string_pretty(document)
            .unwrap_or_else(|why| panic!("case {case:?}: the document renders: {why}"));
        let actual_compact = produced.get(COMPACT).and_then(Value::as_str);
        assert_eq!(
            actual_compact,
            Some(compact.as_str()),
            "case {case:?}: expected the compact cast {compact:?}, got {actual_compact:?}"
        );
        let actual_pretty = produced.get(PRETTY).and_then(Value::as_str);
        assert_eq!(
            actual_pretty,
            Some(pretty.as_str()),
            "case {case:?}: expected the prettified cast {pretty:?}, got {actual_pretty:?}"
        );
        // And the two forms are the same text once the whitespace between the members is
        // taken out of the prettified one, whatever the row's document is.
        let flattened: String = actual_pretty
            .unwrap_or_default()
            .split('\n')
            .map(str::trim_start)
            .collect::<Vec<&str>>()
            .join("")
            .replace("\": ", "\":");
        assert_eq!(
            flattened, compact,
            "case {case:?}: expected the two forms to write one text, got {flattened:?} and \
             {compact:?}"
        );
    }
}

/// Where ONE document writes the same member names in two different orders, the cast
/// writes both of those objects in one order — by name — and writes it the same way
/// twice.
///
/// The member names an object carries are the most of an identity the value handed to the
/// cast has: the engine hands a function a VALUE and no path, so two objects carrying one
/// name set cannot be told apart by it. What the service must not do is answer the
/// engine's own order for them, which is a hash order and differs between two reads of one
/// document; what it does instead is pinned here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_name_set_written_in_two_orders_is_cast_by_name() {
    let emulator = Emulator::new();
    let definition = casting("$states.input.rows", None);
    let machine = create_machine(&emulator, "cast-order-by-name", &definition).await;
    // The two objects of `rows` carry the same names in opposite orders.
    let input = json!({ "rows": [{ "sku": "a", "qty": 1 }, { "qty": 2, "sku": "b" }] });
    let case = "one name set written in two orders";
    // Twice, because what is asserted is that the text does not depend on a hash order:
    // two runs over the same document write the same bytes.
    let mut produced = Vec::new();
    for attempt in 0..2 {
        let execution =
            start_execution(&emulator, &machine, &format!("run-{attempt}"), &input.to_string())
                .await;
        let described = settled_execution(&emulator, case, &execution).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: expected the cast to evaluate, got {described:?}"
        );
        produced.push(output_of(&described));
    }
    // By NAME inside each object of the array, and the array keeps its own order.
    let expected = r#"[{"qty":1,"sku":"a"},{"qty":2,"sku":"b"}]"#;
    for (attempt, output) in produced.iter().enumerate() {
        let actual = output.get(COMPACT).and_then(Value::as_str);
        assert_eq!(
            actual,
            Some(expected),
            "case {case:?} run {attempt}: expected {expected:?}, got {actual:?}"
        );
    }
}
