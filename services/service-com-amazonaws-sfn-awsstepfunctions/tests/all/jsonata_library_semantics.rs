// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what the JSONata LIBRARY computes inside a JSONata-mode state,
//! driven over this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! The rules under test:
//!
//! 1. every function of the language's library computes what the LANGUAGE defines for
//!    it — the notations a numeric cast reads, the rounding strategy, the order a string
//!    comparison gives, the position a fold hands its reducer, the edges of a substring
//!    — whatever the engine underneath this service binds that name to;
//! 2. a call whose arguments a function's SIGNATURE does not admit fails the execution
//!    `States.QueryEvaluationError`, and the cause names the function in double quotes
//!    and the argument position the reading of the signature stopped at;
//! 3. a field that carries a literal DOCUMENT has that document's own members
//!    evaluated, so a `Map` state whose `Items` is written out element by element
//!    iterates the values its elements produce;
//! 4. the cause of a query-evaluation failure names the state it happened in and the
//!    event that state was entered at, for EVERY field of the state and whether the
//!    execution ends on it or the state's own `Catch` takes it over.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `settled_execution`)
//! is the one `state_machine_lifecycle` builds; `tests/all/main.rs` picks this file up,
//! so each is reached through `crate::<suite>`. Every wait below is for the CONDITION an
//! execution has left `RUNNING`, through that one reader, rather than for a span.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{
    create_machine, settled_execution, start_execution, Emulator,
};

/// The ASL error name an expression that could not be evaluated fails under.
const QUERY_EVALUATION_ERROR: &str = "States.QueryEvaluationError";

/// The id of the history event the FIRST state of a definition is entered at: the events
/// are numbered from one, and an execution opens with its own `ExecutionStarted`.
const ENTERED_AT: i64 = 2;

/// The document every row below reads, which carries one value per kind a row needs.
fn input() -> Value {
    json!({
        "words": ["A", "Z", "a", "ab", "z", "é", "ｚ", "😀"],
        "glyphs": ["😀", "中", "ß", "é"],
        "word": "word",
        "text": "3.7",
        "nums": [1, 2],
        "n": 7,
        "flag": true,
        "doc": { "sku": "A-17" },
        "nested": { "tags": ["x", "y"] },
        "three": 3
    })
}

/// A one-state JSONata definition whose `Output` is `output`.
fn producing(output: Value) -> String {
    json!({
        "QueryLanguage": "JSONata",
        "StartAt": "Q",
        "States": { "Q": { "Type": "Pass", "Output": output, "End": true } },
    })
    .to_string()
}

/// The output of a settled execution, as the document it carries.
fn output_of(described: &Value) -> Value {
    described
        .get("output")
        .and_then(Value::as_str)
        .map(|text| serde_json::from_str(text).expect("the output is JSON"))
        .unwrap_or(Value::Null)
}

/// The whole cause this service reports for the expression `expression`, written in the
/// field `field` of the state `state`, that threw `account` during evaluation.
fn threw(state: &str, expression: &str, field: &str, account: &str) -> String {
    format!(
        "An error occurred while executing the state '{state}' (entered at the event id \
         #{ENTERED_AT}). The JSONata expression '{expression}' specified for the field \
         '{field}' threw an error during evaluation. {account}"
    )
}

/// Every function of the library computes what the language defines for it.
///
/// Rows vary along the reading each one is defined by: the notation a cast reads, the
/// strategy a rounding uses, the order a comparison gives, the position a fold hands its
/// reducer, the edge of a range a selection asks for, the name a classification answers,
/// and the text a cast writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_jsonata_library_computes_what_the_language_defines() {
    // (case, the expression the Output is, the value it must produce)
    let rows: Vec<(&str, &str, Value)> = vec![
        ("a hexadecimal cast", "$number('0x12')", json!(18)),
        // The language's own integer parse detects the hexadecimal opening and no
        // other, so an octal form is read as the zero it begins with.
        ("an octal cast", "$number('0o12')", json!(0)),
        ("a binary cast", "$number('0b101')", json!(0)),
        // The language has ONE zero, written as the whole number it is.
        ("a negative zero cast", "$number('-0')", json!(0)),
        ("a decimal cast", "$number('1.25')", json!(1.25)),
        ("a half taken to the even number below", "$round(2.5)", json!(2)),
        ("a half taken to the even number above", "$round(3.5)", json!(4)),
        ("a negative half", "$round(-2.5)", json!(-2)),
        ("a quarter below a half", "$round(1.25)", json!(1)),
        ("two decimal places", "$round(1.2345, 2)", json!(1.23)),
        (
            // The comparison is over UTF-16 code units, so the surrogate pair orders
            // before the full-width letter.
            "a sort over the astral planes",
            "$sort($states.input.words)",
            json!(["A", "Z", "a", "ab", "z", "é", "😀", "ｚ"]),
        ),
        ("an empty array sorted", "$sort([])", json!([])),
        ("a single value sorted", "$sort([7])", json!([7])),
        (
            "the position a fold hands its reducer",
            "$reduce([10, 20, 30], function($a, $b, $i) { $a + $i })",
            json!(13),
        ),
        (
            "a fold given an initial value",
            "$reduce([10, 20, 30], function($a, $b, $i) { $a + $i }, 0)",
            json!(3),
        ),
        (
            "a fold over strings",
            "$reduce($states.input.glyphs, function($a, $b) { $a & $b })",
            json!("😀中ßé"),
        ),
        (
            "a substring starting past the end",
            "$substring($states.input.word, 10)",
            json!(""),
        ),
        (
            "a substring whose length runs past the end",
            "$substring($states.input.word, 2, 99)",
            json!("rd"),
        ),
        (
            "a substring counted in characters outside the basic plane",
            "$substring('😀中ßé', 1, 2)",
            json!("中ß"),
        ),
        (
            "a substring counted from the end",
            "$substring($states.input.word, -2)",
            json!("rd"),
        ),
        (
            "the classification of a value the document does not hold",
            "$type($states.input.nowhere)",
            json!("undefined"),
        ),
        (
            "the classification of an array",
            "$type($states.input.words)",
            json!("array"),
        ),
        (
            "the classification of a function",
            "$type($uppercase)",
            json!("function"),
        ),
        ("the count of an array", "$count($states.input.nums)", json!(2)),
        (
            "a prettified document",
            "$string($states.input.doc, true)",
            json!("{\n  \"sku\": \"A-17\"\n}"),
        ),
        (
            "a prettified document holding an array",
            "$string($states.input.nested, true)",
            json!("{\n  \"tags\": [\n    \"x\",\n    \"y\"\n  ]\n}"),
        ),
        (
            "a document cast with no prettifying asked for",
            "$string($states.input.doc)",
            json!("{\"sku\":\"A-17\"}"),
        ),
        (
            "every occurrence replaced",
            "$replace($states.input.word, 'o', 'ii')",
            json!("wiird"),
        ),
        (
            "as many occurrences as the call allows",
            "$replace('abcabc', 'b', 'X', 1)",
            json!("aXcabc"),
        ),
    ];

    let emulator = Emulator::new();
    let text = input().to_string();
    // Every row's execution is started before any is read: each settles on the clock the
    // service owes it, so the rows settle together rather than one after another.
    let mut started = Vec::with_capacity(rows.len());
    for (index, (_, expression, _)) in rows.iter().enumerate() {
        let definition = producing(json!(format!("{{% {expression} %}}")));
        let machine = create_machine(&emulator, &format!("library-{index}"), &definition).await;
        started.push(start_execution(&emulator, &machine, "only", &text).await);
    }

    for ((case, expression, expected), execution) in rows.iter().zip(started) {
        let described = settled_execution(&emulator, case, &execution).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: expected {expression} to evaluate, got {described:?}"
        );
        let produced = output_of(&described);
        assert_eq!(
            &produced, expected,
            "case {case:?}: expected {expected}, got {produced}"
        );
    }
}

/// A call whose arguments a function's signature does not admit fails the execution, and
/// the cause names the function in double quotes and the argument position the reading of
/// the signature stopped at.
///
/// Rows vary along the function, the code the refusal carries and which argument the
/// position names — including one whose first argument is of the wrong kind for a
/// parameter the signature lets a call leave out, where the position names a LATER
/// argument.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_a_signature_does_not_admit_fails_with_the_languages_own_account() {
    // (case, the expression the Output is, the account the cause ends with)
    let rows: Vec<(&str, &str, &str)> = vec![
        (
            "a string function handed a number",
            "$uppercase($states.input.n)",
            "T0410: Argument 1 of function \"uppercase\" does not match function signature",
        ),
        (
            "a numeric function handed a string",
            "$round($states.input.text)",
            "T0410: Argument 1 of function \"round\" does not match function signature",
        ),
        (
            "a numeric function handed an array of one value",
            "$round($states.input.nums)",
            "T0410: Argument 1 of function \"round\" does not match function signature",
        ),
        (
            "a comparator that is not a function",
            "$sort($states.input.words, $states.input.text)",
            "T0410: Argument 2 of function \"sort\" does not match function signature",
        ),
        (
            "a reducer that is not a function",
            "$reduce($states.input.nums, $states.input.text)",
            "T0410: Argument 2 of function \"reduce\" does not match function signature",
        ),
        (
            "an argument the signature declares no parameter for",
            "$count($states.input.nums, 2)",
            "T0410: Argument 2 of function \"count\" does not match function signature",
        ),
        (
            "a probe handed a second argument",
            "$exists($states.input.n, 2)",
            "T0410: Argument 2 of function \"exists\" does not match function signature",
        ),
        (
            // The string parameter is one a call may leave out, so the call is read as
            // leaving it out and the mismatch lands on the third argument.
            "a substring whose string parameter is read as left out",
            "$substring($states.input.n, 0, $states.input.text)",
            "T0410: Argument 3 of function \"substring\" does not match function signature",
        ),
        (
            "a cast of a document",
            "$number($states.input.doc)",
            "T0410: Argument 1 of function \"number\" does not match function signature",
        ),
        (
            "a cast of a text no notation spells",
            "$number('0b123')",
            "D3030: Unable to cast value to a number: \"0b123\"",
        ),
        (
            "an array whose members are of another kind",
            "$join($states.input.nums, '/')",
            "T0412: Argument 1 of function \"join\" must be an array of \"strings\"",
        ),
        (
            // No parameter of this signature takes a boolean, so the reading stops at
            // that argument. A replacement the reading can place onto the trailing
            // count parameter instead leaves the call with the context item for its
            // subject, which is `jsonata_context_item_subject`'s rule.
            "a replacement of a kind no parameter takes",
            "$replace($states.input.word, 'o', $states.input.flag)",
            "T0410: Argument 3 of function \"replace\" does not match function signature",
        ),
        (
            "a single-argument sort over values it does not order",
            "$sort([1, 'a'])",
            "D3070: The single argument form of the sort function can only be applied to an \
             array of strings or an array of numbers. Use the second argument to specify a \
             comparison function",
        ),
    ];

    let emulator = Emulator::new();
    let text = input().to_string();
    let mut started = Vec::with_capacity(rows.len());
    for (index, (_, expression, _)) in rows.iter().enumerate() {
        let definition = producing(json!(format!("{{% {expression} %}}")));
        let machine = create_machine(&emulator, &format!("signature-{index}"), &definition).await;
        started.push(start_execution(&emulator, &machine, "only", &text).await);
    }

    for ((case, expression, account), execution) in rows.iter().zip(started) {
        let described = settled_execution(&emulator, case, &execution).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("FAILED"),
            "case {case:?}: expected the refused call to fail the execution, got {described:?}"
        );
        assert_eq!(
            described.get("error").and_then(Value::as_str),
            Some(QUERY_EVALUATION_ERROR),
            "case {case:?}: expected {QUERY_EVALUATION_ERROR}, got {described:?}"
        );
        let expected = threw("Q", expression, "Output", account);
        assert_eq!(
            described.get("cause").and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?}: expected cause {expected:?}, got {:?}",
            described.get("cause")
        );
    }
}

/// A field that carries a literal DOCUMENT has that document's own members evaluated, so
/// a `Map` state whose `Items` is written out element by element iterates the values its
/// elements produce.
///
/// Rows vary along what the elements are — a literal, an expression over nothing, an
/// expression reading the state's input — and along whether the array is written out or
/// produced by one expression, which is the control.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_literal_items_array_iterates_the_values_its_elements_produce() {
    // (case, the `Items` the Map declares, the items it must iterate)
    let rows: Vec<(&str, Value, Value)> = vec![
        (
            "an array written out element by element",
            json!([1, "{% 1 + 1 %}", "{% $states.input.three %}"]),
            json!([1, 2, 3]),
        ),
        (
            "an array of literals only",
            json!(["a", "b"]),
            json!(["a", "b"]),
        ),
        (
            "an array whose element builds a document",
            json!([{ "n": "{% $states.input.three %}" }]),
            json!([{ "n": 3 }]),
        ),
        (
            "one expression producing the whole array",
            json!("{% [1, 2, $states.input.three] %}"),
            json!([1, 2, 3]),
        ),
    ];

    let emulator = Emulator::new();
    let text = input().to_string();
    let mut started = Vec::with_capacity(rows.len());
    for (index, (_, items, _)) in rows.iter().enumerate() {
        let definition = json!({
            "QueryLanguage": "JSONata",
            "StartAt": "Each",
            "States": {
                "Each": {
                    "Type": "Map",
                    "Items": items,
                    "ItemProcessor": {
                        "StartAt": "P",
                        "States": {
                            "P": { "Type": "Pass", "Output": "{% $states.input %}", "End": true }
                        }
                    },
                    "End": true,
                }
            },
        })
        .to_string();
        let machine = create_machine(&emulator, &format!("items-{index}"), &definition).await;
        started.push(start_execution(&emulator, &machine, "only", &text).await);
    }

    for ((case, _, expected), execution) in rows.iter().zip(started) {
        let described = settled_execution(&emulator, case, &execution).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: expected the Map to iterate its items, got {described:?}"
        );
        let produced = output_of(&described);
        assert_eq!(
            &produced, expected,
            "case {case:?}: expected the items {expected}, got {produced}"
        );
    }
}

/// The cause of a query-evaluation failure names the state it happened in and the event
/// that state was entered at, for EVERY field of the state — and the error output a
/// `Catch` handler is handed carries the same bytes the execution's own cause would.
///
/// Rows vary along the field the failing expression is written in, which is the
/// dimension the rule generalises over: a `Task`'s own `TimeoutSeconds` and its
/// `Arguments`, each read BEFORE the state's work and so each catchable. The state's
/// `Output` is the same rule on the path where the execution ENDS on the failure, which
/// the table above pins.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_caught_query_evaluation_failure_names_the_state_it_happened_in() {
    // (case, the members the failing Task carries, the field the cause must name, the
    //  expression it must quote)
    let rows: Vec<(&str, Value, &str, &str)> = vec![
        (
            "a Task's own TimeoutSeconds",
            json!({ "TimeoutSeconds": "{% $number($states.input.text) %}" }),
            "TimeoutSeconds",
            "$number($states.input.text)",
        ),
        (
            "a Task's Arguments member",
            json!({ "Arguments": { "Name": "{% $uppercase($states.input.n) %}" } }),
            "Arguments/Name",
            "$uppercase($states.input.n)",
        ),
    ];

    let emulator = Emulator::new();
    // The one input every row reads: a text no numeric cast reads, and a number no
    // string function takes.
    let text = json!({ "text": "soon", "n": 7 }).to_string();
    let mut started = Vec::with_capacity(rows.len());
    for (index, (_, members, _, _)) in rows.iter().enumerate() {
        let mut state = json!({
            "Type": "Task",
            "Resource": "arn:aws:states:::aws-sdk:sts:getCallerIdentity",
            // `$states.errorOutput` is in scope in the CATCHER's own `Output`, which is
            // where the handler reads the cause the state failed with.
            "Catch": [{
                "ErrorEquals": [QUERY_EVALUATION_ERROR],
                "Output": { "caught": "{% $states.errorOutput.Cause %}" },
                "Next": "Handled",
            }],
            "End": true,
        });
        for (member, value) in members.as_object().expect("the members are an object") {
            state[member] = value.clone();
        }
        let definition = json!({
            "QueryLanguage": "JSONata",
            "StartAt": "WhoAmI",
            "States": {
                "WhoAmI": state,
                "Handled": { "Type": "Pass", "End": true },
            },
        })
        .to_string();
        let machine = create_machine(&emulator, &format!("caught-{index}"), &definition).await;
        started.push(start_execution(&emulator, &machine, "only", &text).await);
    }

    for ((case, _, field, expression), execution) in rows.iter().zip(started) {
        let described = settled_execution(&emulator, case, &execution).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: expected the catcher to take the failure over, got {described:?}"
        );
        let caught = output_of(&described)
            .get("caught")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default();
        let opening = format!(
            "An error occurred while executing the state 'WhoAmI' (entered at the event id \
             #{ENTERED_AT}). The JSONata expression '{expression}' specified for the field \
             '{field}' threw an error during evaluation."
        );
        assert!(
            caught.starts_with(&opening),
            "case {case:?}: expected the caught cause to open {opening:?}, got {caught:?}"
        );
    }
}
