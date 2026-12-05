// SPDX-License-Identifier: CC0-1.0

//! The ARGUMENT rules of the Amazon States Language's intrinsic functions, driven end to
//! end over this service's own wire protocol.
//!
//! The rules under test, one table each:
//!
//! 1. every intrinsic whose arguments are what it computes FROM has a FIXED arity, so a
//!    call made with any other number of arguments fails the execution with
//!    `States.Runtime`, naming the invocation and the function — and the two argument
//!    rules the service states a REASON for state it after that sentence (`States.UUID`,
//!    which computes nothing from an argument and so takes any number of them, is
//!    `tests/all/intrinsic_uuid_arguments.rs`);
//! 2. `States.MathAdd` reads each argument as the integer nearest it and holds both the
//!    arguments and the sum to the 32-bit signed range;
//! 3. `States.ArrayRange` truncates its three arguments to integers;
//! 4. `States.ArrayUnique` removes duplicates by STRUCTURAL equality, so two objects
//!    that differ only in the order their members are written are one element;
//! 5. `States.Hash` hashes the serialized form of whatever JSON value its data argument
//!    carries;
//! 6. `States.StringToJson` parses any JSON document, a bare scalar included, and reads
//!    a document with no value in it as the absence of one;
//! 7. a definition's intrinsic invocations are judged where the definition is
//!    SUBMITTED for the two rules that hold whatever the data turns out to be: how many
//!    functions one field nests, and the forms an argument is written in.
//!
//! The harness (`Emulator`, `create_machine`, `settled_execution`, `start_execution`) is
//! `state_machine_lifecycle`'s; `tests/all/main.rs` picks this file up, so it is reached
//! through `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::asl::MAX_INTRINSIC_NESTING;

use crate::state_machine_lifecycle::{
    create_machine, error_code, settled_execution, start_execution, string, Emulator, ROLE_ARN,
};

/// The state every definition here evaluates its invocation in.
const STATE: &str = "A";

/// A one-state definition whose `Pass` state builds `out` from `invocation`.
fn one_member_definition(invocation: &str) -> String {
    json!({
        "StartAt": STATE,
        "States": {
            STATE: {
                "Type": "Pass",
                "Parameters": { "out.$": invocation },
                "End": true,
            },
        },
    })
    .to_string()
}

/// Start one execution per row and return each row's settled `DescribeExecution`.
///
/// Every row is started first and waited for afterwards, so the outcomes the clock owes
/// them become due together; each wait is for the CONDITION the execution leaving
/// `RUNNING` is, under the harness's own generous deadline.
async fn settled_rows(emulator: &Emulator, prefix: &str, rows: &[(String, String)]) -> Vec<Value> {
    let mut started = Vec::with_capacity(rows.len());
    for (index, (definition, input)) in rows.iter().enumerate() {
        let machine = create_machine(emulator, &format!("{prefix}-{index}"), definition).await;
        started.push(start_execution(emulator, &machine, "only", input).await);
    }
    let mut settled = Vec::with_capacity(started.len());
    for (index, execution) in started.iter().enumerate() {
        settled.push(settled_execution(emulator, &format!("{prefix}-{index}"), execution).await);
    }
    settled
}

/// The `output` document of an execution that must have SUCCEEDED.
fn succeeded_output(case: &str, described: &Value) -> Value {
    assert_eq!(
        described.get("status").and_then(Value::as_str),
        Some("SUCCEEDED"),
        "case {case:?}: expected SUCCEEDED, got {described:?}"
    );
    described
        .get("output")
        .and_then(Value::as_str)
        .map(|text| serde_json::from_str(text).expect("the output is JSON"))
        .unwrap_or_else(|| panic!("case {case:?}: expected an output in {described:?}"))
}

/// Assert that an execution FAILED with the ASL runtime error, carrying a cause that
/// names the state, the invocation as the definition wrote it, and then `detail`.
fn failed_naming(case: &str, described: &Value, invocation: &str, detail: &str) {
    assert_eq!(
        (
            described.get("status").and_then(Value::as_str),
            described.get("error").and_then(Value::as_str),
        ),
        (Some("FAILED"), Some("States.Runtime")),
        "case {case:?}: expected FAILED with States.Runtime, got {described:?}"
    );
    let cause = described.get("cause").and_then(Value::as_str).unwrap_or("");
    let opening = format!("An error occurred while executing the state '{STATE}' (entered at the \
                           event id #");
    let closing = format!(
        "There was an error while evaluating the intrinsic function: {invocation}. {detail}"
    );
    assert!(
        cause.starts_with(&opening) && cause.ends_with(&closing),
        "case {case:?}: expected a cause opening {opening:?} and ending {closing:?}, got \
         {cause:?}"
    );
}

/// The document every row of the arity table reads its arguments from, so that every
/// path in an invocation selects a value and the only thing wrong with a row is the
/// NUMBER of arguments it passes.
fn arity_input() -> String {
    json!({
        "items": [1, 2, 3],
        "at": 1,
        "text": "abc",
        "line": "a|b",
        "doc": "{\"k\":1}",
        "encoded": "YWJj",
        "n": 7,
        "seed": 3,
        "a": { "x": 1 },
        "b": { "y": 2 },
    })
    .to_string()
}

// ---------------------------------------------------------------------------
// Rule 1: the arity of each intrinsic, and the reasons stated for two of them
// ---------------------------------------------------------------------------

/// An intrinsic whose arguments are what it computes FROM takes a fixed number of them,
/// so a call made with another number is refused when the state evaluates it rather than
/// applied to the arguments that happen to be there.
///
/// The rows span every intrinsic that has a fixed arity, each probed with too FEW
/// arguments and with too MANY, plus `States.Format`, which takes one argument per `{}`
/// occurrence in its template. The functions that take ANY number of arguments have no
/// count to break: `States.Array`'s counts are served by the test below, and
/// `States.UUID`'s are `tests/all/intrinsic_uuid_arguments.rs`. The arity of each is the
/// one its documented
/// signature is written with (`States.ArrayGetItem(array, index)`,
/// `States.MathRandom(start, end[, seed])`). The sentence naming the function is the
/// whole of what a wrong count is reported with, except for the two rules the service
/// follows it with the reason for, whose clauses are its own fixed text.
#[tokio::test]
async fn an_intrinsic_called_with_the_wrong_number_of_arguments_fails_the_execution() {
    /// The clause the service states for `States.JsonToString`'s single argument.
    const ONE_ARGUMENT: &str = "only a single argument is allowed.";
    /// The clause it states for `States.Format`'s one argument per placeholder.
    const PER_PLACEHOLDER: &str = "number of arguments do not match the occurrences of {}.";

    // (case, the invocation, the detail the cause must end with)
    let refused: Vec<(&str, &str, String)> = vec![
        (
            "ArrayGetItem with one argument",
            "States.ArrayGetItem($.items)",
            "Invalid arguments in States.ArrayGetItem".to_string(),
        ),
        (
            "ArrayGetItem with three arguments",
            "States.ArrayGetItem($.items, $.at, 1)",
            "Invalid arguments in States.ArrayGetItem".to_string(),
        ),
        (
            "ArrayContains with one argument",
            "States.ArrayContains($.items)",
            "Invalid arguments in States.ArrayContains".to_string(),
        ),
        (
            "ArrayContains with three arguments",
            "States.ArrayContains($.items, 1, 2)",
            "Invalid arguments in States.ArrayContains".to_string(),
        ),
        (
            "ArrayPartition with one argument",
            "States.ArrayPartition($.items)",
            "Invalid arguments in States.ArrayPartition".to_string(),
        ),
        (
            "ArrayPartition with three arguments",
            "States.ArrayPartition($.items, 2, 3)",
            "Invalid arguments in States.ArrayPartition".to_string(),
        ),
        (
            "StringSplit with one argument",
            "States.StringSplit($.line)",
            "Invalid arguments in States.StringSplit".to_string(),
        ),
        (
            "StringSplit with three arguments",
            "States.StringSplit($.line, '|', '|')",
            "Invalid arguments in States.StringSplit".to_string(),
        ),
        (
            "MathAdd with one argument",
            "States.MathAdd(1)",
            "Invalid arguments in States.MathAdd".to_string(),
        ),
        (
            "MathAdd with three arguments",
            "States.MathAdd(1, 2, 3)",
            "Invalid arguments in States.MathAdd".to_string(),
        ),
        (
            "Hash with one argument",
            "States.Hash($.text)",
            "Invalid arguments in States.Hash".to_string(),
        ),
        (
            "Hash with three arguments",
            "States.Hash($.text, 'SHA-256', 'extra')",
            "Invalid arguments in States.Hash".to_string(),
        ),
        (
            "ArrayRange with two arguments",
            "States.ArrayRange(1, 5)",
            "Invalid arguments in States.ArrayRange".to_string(),
        ),
        (
            "ArrayRange with four arguments",
            "States.ArrayRange(1, 5, 1, 1)",
            "Invalid arguments in States.ArrayRange".to_string(),
        ),
        (
            "JsonMerge with two arguments",
            "States.JsonMerge($.a, $.b)",
            "Invalid arguments in States.JsonMerge".to_string(),
        ),
        (
            "JsonMerge with four arguments",
            "States.JsonMerge($.a, $.b, false, 1)",
            "Invalid arguments in States.JsonMerge".to_string(),
        ),
        (
            "MathRandom with one argument",
            "States.MathRandom(1)",
            "Invalid arguments in States.MathRandom".to_string(),
        ),
        (
            "MathRandom with four arguments",
            "States.MathRandom(10, 11, $.seed, 5)",
            "Invalid arguments in States.MathRandom".to_string(),
        ),
        (
            "MathRandom over a range that holds no value",
            "States.MathRandom(5, 5)",
            "Invalid arguments in States.MathRandom".to_string(),
        ),
        (
            "ArrayLength with two arguments",
            "States.ArrayLength($.items, 1)",
            "Invalid arguments in States.ArrayLength".to_string(),
        ),
        (
            "ArrayUnique with two arguments",
            "States.ArrayUnique($.items, 1)",
            "Invalid arguments in States.ArrayUnique".to_string(),
        ),
        (
            "Base64Encode with no argument at all",
            "States.Base64Encode()",
            "Invalid arguments in States.Base64Encode".to_string(),
        ),
        (
            "Base64Encode with two arguments",
            "States.Base64Encode($.text, $.text)",
            "Invalid arguments in States.Base64Encode".to_string(),
        ),
        (
            "Base64Decode with two arguments",
            "States.Base64Decode($.encoded, 1)",
            "Invalid arguments in States.Base64Decode".to_string(),
        ),
        (
            "StringToJson with two arguments",
            "States.StringToJson($.doc, $.doc)",
            "Invalid arguments in States.StringToJson".to_string(),
        ),
        (
            "JsonToString with two arguments",
            "States.JsonToString($.items, 1)",
            format!("Invalid arguments in States.JsonToString: {ONE_ARGUMENT}"),
        ),
        (
            "Format with no argument at all",
            "States.Format()",
            format!("Invalid arguments in States.Format: {PER_PLACEHOLDER}"),
        ),
        (
            "Format with fewer arguments than placeholders",
            "States.Format('{} {}', $.text)",
            format!("Invalid arguments in States.Format: {PER_PLACEHOLDER}"),
        ),
        (
            "Format with more arguments than placeholders",
            "States.Format('{}', $.text, $.text)",
            format!("Invalid arguments in States.Format: {PER_PLACEHOLDER}"),
        ),
        (
            "Format over a template that is not a string",
            "States.Format($.n, $.text)",
            format!("Invalid arguments in States.Format: {PER_PLACEHOLDER}"),
        ),
    ];

    let emulator = Emulator::new();
    let rows: Vec<(String, String)> = refused
        .iter()
        .map(|(_, invocation, _)| (one_member_definition(invocation), arity_input()))
        .collect();
    let settled = settled_rows(&emulator, "arity", &rows).await;
    for ((case, invocation, detail), described) in refused.iter().zip(settled) {
        failed_naming(case, &described, invocation, detail);
    }
}

/// The counts each function DOES take are served, so the rule above is about the argument
/// count and not about the functions being called at all.
#[tokio::test]
async fn the_argument_counts_each_intrinsic_takes_are_served() {
    // (case, the invocation, the value it must build)
    let served: Vec<(&str, &str, Value)> = vec![
        (
            "Array over no argument at all",
            "States.Array()",
            json!([]),
        ),
        (
            "Array over one argument",
            "States.Array($.n)",
            json!([7]),
        ),
        (
            "Array over four arguments",
            "States.Array($.n, 2, 'three', true)",
            json!([7, 2, "three", true]),
        ),
        (
            "Format over a template with no placeholder",
            "States.Format('plain')",
            json!("plain"),
        ),
        (
            "Format over one placeholder",
            "States.Format('{}', $.n)",
            json!("7"),
        ),
        (
            "MathRandom with the optional seed",
            "States.MathRandom(4, 5, $.seed)",
            json!(4),
        ),
        (
            "ArrayGetItem with the two arguments it takes",
            "States.ArrayGetItem($.items, $.at)",
            json!(2),
        ),
        (
            "ArrayRange with the three arguments it takes",
            "States.ArrayRange(1, 3, 1)",
            json!([1, 2, 3]),
        ),
    ];

    let emulator = Emulator::new();
    let rows: Vec<(String, String)> = served
        .iter()
        .map(|(_, invocation, _)| (one_member_definition(invocation), arity_input()))
        .collect();
    let settled = settled_rows(&emulator, "served", &rows).await;
    for ((case, _, built), described) in served.iter().zip(settled) {
        let output = succeeded_output(case, &described);
        assert_eq!(
            output,
            json!({ "out": built }),
            "case {case:?}: expected {built}, got {output}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 2: States.MathAdd
// ---------------------------------------------------------------------------

/// `States.MathAdd` reads each argument as the integer nearest it and holds both the
/// arguments and the sum to the range of a 32-bit signed integer.
///
/// The rows vary along the sign and the size of the fraction an argument carries, and
/// probe the range at each of its published bounds (accepted) and one step past each
/// (refused), from the argument side as well as from the sum's.
#[tokio::test]
async fn states_math_add_rounds_its_arguments_and_holds_them_to_the_int32_range() {
    // The range `States.MathAdd` works in: the 32-bit signed integers.
    let top = i64::from(i32::MAX);
    let bottom = i64::from(i32::MIN);

    // (case, the invocation, the sum, or None where the execution must fail)
    let cases: Vec<(String, String, Option<i64>)> = vec![
        (
            "whole arguments add as they are".to_string(),
            "States.MathAdd($.n, 3)".to_string(),
            Some(10),
        ),
        (
            "a fraction above the half step rounds up".to_string(),
            "States.MathAdd(2.6, 1)".to_string(),
            Some(4),
        ),
        (
            "a fraction below the half step rounds down".to_string(),
            "States.MathAdd(2.4, 1)".to_string(),
            Some(3),
        ),
        (
            "a negative fraction rounds to the nearest integer too".to_string(),
            "States.MathAdd(-2.6, -1)".to_string(),
            Some(-4),
        ),
        (
            "both arguments fractional".to_string(),
            "States.MathAdd(2.4, 3.4)".to_string(),
            Some(5),
        ),
        (
            format!("a sum of exactly {top}"),
            format!("States.MathAdd({}, 1)", top - 1),
            Some(top),
        ),
        (
            format!("a sum one past {top}"),
            format!("States.MathAdd({top}, 1)"),
            None,
        ),
        (
            format!("a sum of exactly {bottom}"),
            format!("States.MathAdd({}, -1)", bottom + 1),
            Some(bottom),
        ),
        (
            format!("a sum one past {bottom}"),
            format!("States.MathAdd({bottom}, -1)"),
            None,
        ),
        (
            "an argument one past the top of the range".to_string(),
            format!("States.MathAdd({}, 1)", top + 1),
            None,
        ),
        (
            "an argument one past the bottom of the range".to_string(),
            format!("States.MathAdd({}, 1)", bottom - 1),
            None,
        ),
    ];

    let emulator = Emulator::new();
    let rows: Vec<(String, String)> = cases
        .iter()
        .map(|(_, invocation, _)| (one_member_definition(invocation), arity_input()))
        .collect();
    let settled = settled_rows(&emulator, "add", &rows).await;
    for ((case, invocation, expected), described) in cases.iter().zip(settled) {
        match expected {
            Some(sum) => {
                let output = succeeded_output(case, &described);
                assert_eq!(
                    output,
                    json!({ "out": sum }),
                    "case {case:?}: expected the sum {sum}, got {output}"
                );
            }
            None => failed_naming(
                case,
                &described,
                invocation,
                "Invalid arguments in States.MathAdd",
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 3: States.ArrayRange
// ---------------------------------------------------------------------------

/// `States.ArrayRange` truncates its start, end and step to integers, so the array it
/// builds carries whole numbers whatever figures the arguments held.
///
/// The rows vary along WHICH argument carries the fraction, along the sign of the step,
/// and along a step whose own truncation leaves no step at all.
#[tokio::test]
async fn states_array_range_truncates_its_arguments_to_integers() {
    // (case, the invocation, the array it must build, or None where it must fail)
    let cases: Vec<(&str, &str, Option<Value>)> = vec![
        (
            "a fractional start",
            "States.ArrayRange(1.2, 4, 1)",
            Some(json!([1, 2, 3, 4])),
        ),
        (
            "a fractional end",
            "States.ArrayRange(1, 4.9, 1)",
            Some(json!([1, 2, 3, 4])),
        ),
        (
            "a fractional step",
            "States.ArrayRange(1, 5, 2.7)",
            Some(json!([1, 3, 5])),
        ),
        (
            "every argument fractional",
            "States.ArrayRange(1.9, 4.9, 1.9)",
            Some(json!([1, 2, 3, 4])),
        ),
        (
            "whole arguments are left as they are",
            "States.ArrayRange(1, 3, 1)",
            Some(json!([1, 2, 3])),
        ),
        (
            "a fractional descending range",
            "States.ArrayRange(5.9, 1.1, -2.5)",
            Some(json!([5, 3, 1])),
        ),
        (
            "a step that truncates to no step at all",
            "States.ArrayRange(1, 5, 0.5)",
            None,
        ),
    ];

    let emulator = Emulator::new();
    let rows: Vec<(String, String)> = cases
        .iter()
        .map(|(_, invocation, _)| (one_member_definition(invocation), "{}".to_string()))
        .collect();
    let settled = settled_rows(&emulator, "range", &rows).await;
    for ((case, invocation, expected), described) in cases.iter().zip(settled) {
        match expected {
            Some(built) => {
                let output = succeeded_output(case, &described);
                assert_eq!(
                    output,
                    json!({ "out": built }),
                    "case {case:?}: expected {built}, got {output}"
                );
            }
            None => failed_naming(
                case,
                &described,
                invocation,
                "Invalid arguments in States.ArrayRange",
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 4: States.ArrayUnique
// ---------------------------------------------------------------------------

/// `States.ArrayUnique` removes duplicates by STRUCTURAL equality: a JSON object is the
/// same value whatever order its members are written in, so two such objects are one
/// element, and the first of them is the one the result keeps.
///
/// The rows vary along where the equal values sit (at the top level, nested inside an
/// object, inside an array), along the element types (objects, arrays, strings, numbers,
/// flags, null), along the element count (none, one, many) and along the script the
/// strings are written in.
#[tokio::test]
async fn states_array_unique_compares_its_elements_structurally() {
    // (case, the items, the elements the result must carry)
    let cases: Vec<(&str, Value, Value)> = vec![
        (
            "objects differing only in the order of their members",
            json!([{ "a": 1, "b": [2] }, { "b": [2], "a": 1 }, [1, 2], [2, 1], [1, 2]]),
            json!([{ "a": 1, "b": [2] }, [1, 2], [2, 1]]),
        ),
        (
            "the member order of a NESTED object",
            json!([{ "o": { "x": 1, "y": 2 } }, { "o": { "y": 2, "x": 1 } }]),
            json!([{ "o": { "x": 1, "y": 2 } }]),
        ),
        (
            "objects inside an array element",
            json!([[{ "x": 1, "y": 2 }], [{ "y": 2, "x": 1 }]]),
            json!([[{ "x": 1, "y": 2 }]]),
        ),
        ("no element at all", json!([]), json!([])),
        ("one element", json!([{ "a": 1 }]), json!([{ "a": 1 }])),
        (
            "elements of mixed types",
            json!(["1", 1, true, null, "1", 1, true, null]),
            json!(["1", 1, true, null]),
        ),
        (
            "strings outside the Latin script",
            json!(["\u{65e5}\u{672c}", "\u{65e5}\u{672c}", "\u{672c}"]),
            json!(["\u{65e5}\u{672c}", "\u{672c}"]),
        ),
    ];

    let emulator = Emulator::new();
    let rows: Vec<(String, String)> = cases
        .iter()
        .map(|(_, items, _)| {
            (
                one_member_definition("States.ArrayUnique($.items)"),
                json!({ "items": items }).to_string(),
            )
        })
        .collect();
    let settled = settled_rows(&emulator, "unique", &rows).await;
    for ((case, _, unique), described) in cases.iter().zip(settled) {
        let output = succeeded_output(case, &described);
        assert_eq!(
            output,
            json!({ "out": unique }),
            "case {case:?}: expected the elements {unique}, got {output}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 5: States.Hash
// ---------------------------------------------------------------------------

/// `States.Hash` hashes the SERIALIZED form of whatever JSON value its data argument
/// carries, so a number, a flag, an array or an object has a digest exactly as a string
/// does; a JSON null carries no value, so there is nothing to hash.
///
/// The rows span every JSON value class. Each expected digest is computed in the test
/// from the text that value serializes as, so the assertion is about WHICH text was
/// hashed rather than about the digest of one recorded input.
#[tokio::test]
async fn states_hash_hashes_the_serialized_form_of_any_json_value() {
    // (case, the data the document carries, the text whose digest is expected)
    let cases: Vec<(&str, Value, &str)> = vec![
        ("a string is hashed as its characters", json!("abc"), "abc"),
        ("a whole number", json!(42), "42"),
        ("a fractional number", json!(1.5), "1.5"),
        ("a flag", json!(true), "true"),
        ("an array", json!([1, 2]), "[1,2]"),
        ("an object", json!({ "k": 1 }), "{\"k\":1}"),
        ("the empty string", json!(""), ""),
    ];

    let emulator = Emulator::new();
    let mut rows: Vec<(String, String)> = cases
        .iter()
        .map(|(_, data, _)| {
            (
                one_member_definition("States.Hash($.data, 'SHA-256')"),
                json!({ "data": data }).to_string(),
            )
        })
        .collect();
    // And the one value there is nothing to hash of.
    rows.push((
        one_member_definition("States.Hash($.data, 'SHA-256')"),
        json!({ "data": Value::Null }).to_string(),
    ));

    let settled = settled_rows(&emulator, "hash", &rows).await;
    for ((case, _, hashed), described) in cases.iter().zip(&settled) {
        let digest = {
            use sha2::Digest as _;
            hex::encode(sha2::Sha256::digest(hashed.as_bytes()))
        };
        let output = succeeded_output(case, described);
        assert_eq!(
            output,
            json!({ "out": digest }),
            "case {case:?}: expected the digest of {hashed:?} ({digest}), got {output}"
        );
    }
    failed_naming(
        "a data argument that carries no value",
        &settled[cases.len()],
        "States.Hash($.data, 'SHA-256')",
        "Invalid arguments in States.Hash",
    );
}

// ---------------------------------------------------------------------------
// Rule 6: States.StringToJson
// ---------------------------------------------------------------------------

/// `States.StringToJson` parses any JSON document its argument holds — a bare scalar as
/// much as an object — and reads a document with no value in it as the absence of one
/// rather than as a parse that failed.
///
/// The rows span the JSON value classes a document may be, the script its strings are
/// written in, and the two documents that carry no value at all (no text, and nothing
/// but whitespace), with one text that is not a document to keep the rule about
/// documents that parse.
#[tokio::test]
async fn states_string_to_json_parses_every_document_and_reads_an_empty_one_as_no_value() {
    // (case, the document text, the value it must parse to)
    let cases: Vec<(&str, &str, Value)> = vec![
        ("an object", r#"{"k":1}"#, json!({ "k": 1 })),
        ("an array", "[1,2]", json!([1, 2])),
        ("a bare whole number", "42", json!(42)),
        ("a bare fractional number", "1.5", json!(1.5)),
        ("a bare string", "\"hi\"", json!("hi")),
        ("a bare flag", "false", json!(false)),
        ("a bare null", "null", Value::Null),
        (
            "a document outside the Latin script",
            "{\"k\":\"\u{65e5}\u{672c}\"}",
            json!({ "k": "\u{65e5}\u{672c}" }),
        ),
        ("a document of no text at all", "", Value::Null),
        ("a document of nothing but whitespace", "  \n ", Value::Null),
    ];

    let emulator = Emulator::new();
    let mut rows: Vec<(String, String)> = cases
        .iter()
        .map(|(_, text, _)| {
            (
                one_member_definition("States.StringToJson($.text)"),
                json!({ "text": text }).to_string(),
            )
        })
        .collect();
    // A text that is not a document still fails, so the rule above is about documents
    // the language's reader can read and not about accepting anything.
    rows.push((
        one_member_definition("States.StringToJson($.text)"),
        json!({ "text": "{not json" }).to_string(),
    ));

    let settled = settled_rows(&emulator, "stj", &rows).await;
    for ((case, _, parsed), described) in cases.iter().zip(&settled) {
        let output = succeeded_output(case, described);
        assert_eq!(
            output,
            json!({ "out": parsed }),
            "case {case:?}: expected {parsed}, got {output}"
        );
    }
    let described = &settled[cases.len()];
    assert_eq!(
        (
            described.get("status").and_then(Value::as_str),
            described.get("error").and_then(Value::as_str),
        ),
        (Some("FAILED"), Some("States.Runtime")),
        "case \"a text that is not a document\": expected FAILED with States.Runtime, got \
         {described:?}"
    );
    let cause = described.get("cause").and_then(Value::as_str).unwrap_or("");
    assert!(
        cause.contains("Cannot convert String to Json in States.StringToJson"),
        "case \"a text that is not a document\": expected the cause to name the conversion, got \
         {cause:?}"
    );
}

// ---------------------------------------------------------------------------
// Rule 7: what a DEFINITION's intrinsic invocations may be
// ---------------------------------------------------------------------------

/// What `CreateStateMachine` answers for `definition`: the status, the error code and
/// the message.
async fn created(emulator: &Emulator, name: &str, definition: &str) -> (u16, String, String) {
    let (status, answered) = emulator
        .call(
            "CreateStateMachine",
            &json!({ "name": name, "definition": definition, "roleArn": ROLE_ARN }),
        )
        .await;
    let message = match status {
        200 => String::new(),
        _ => string(&answered, "message"),
    };
    (status, error_code(&answered), message)
}

/// A chain of `functions` nested `States.Array` invocations around the literal `1`.
fn nested_chain(functions: usize) -> String {
    format!(
        "{}1{}",
        "States.Array(".repeat(functions),
        ")".repeat(functions)
    )
}

/// An intrinsic invocation a definition may carry nests at most the ten functions the
/// language admits in one field, and writes every argument as a path, a quoted string, a
/// scalar literal or another invocation — so a field breaking either rule is refused
/// where the definition is SUBMITTED, naming the field that holds it.
///
/// The rows probe the nesting at the published limit (accepted) and one function past it
/// (refused), and vary the inadmissible argument along its class (an object literal, an
/// array literal), along its position in the argument list, along the function it is
/// passed to, and along how deep in a chain of invocations it is written.
#[tokio::test]
async fn an_invocation_a_definition_may_not_carry_is_refused_where_it_is_submitted() {
    /// The code every defect of the language's own schema is reported under.
    const SCHEMA_VALIDATION_FAILED: &str = "SCHEMA_VALIDATION_FAILED";

    // (case, the invocation the field holds)
    let refused: Vec<(String, String)> = vec![
        (
            format!("a chain of {} nested functions", MAX_INTRINSIC_NESTING + 1),
            nested_chain(MAX_INTRINSIC_NESTING + 1),
        ),
        (
            "a chain nested far past the limit".to_string(),
            nested_chain(MAX_INTRINSIC_NESTING * 2),
        ),
        (
            "an object literal as the only argument".to_string(),
            "States.Array({\"a\":1})".to_string(),
        ),
        (
            "an object literal of several members".to_string(),
            "States.Array({\"a\":1, \"b\":2})".to_string(),
        ),
        (
            "an array literal as an argument".to_string(),
            "States.Array([1,2])".to_string(),
        ),
        (
            "an object literal as a LATER argument".to_string(),
            "States.Format('{}', {\"a\":1})".to_string(),
        ),
        (
            "an object literal passed to a nested invocation".to_string(),
            "States.Array(States.ArrayLength({\"a\":1}))".to_string(),
        ),
        (
            "an empty object literal".to_string(),
            "States.ArrayLength({})".to_string(),
        ),
    ];

    // And what such a field MAY hold: the chain at the limit, and each argument form.
    let served: Vec<(String, String)> = vec![
        (
            format!("a chain of exactly {MAX_INTRINSIC_NESTING} nested functions"),
            nested_chain(MAX_INTRINSIC_NESTING),
        ),
        ("one function".to_string(), nested_chain(1)),
        (
            "arguments of every admitted form".to_string(),
            "States.Array($.items, 'x', 1, true, null, States.ArrayLength($.items))".to_string(),
        ),
        (
            "a quoted string that carries a brace".to_string(),
            r"States.Array('{not a literal}')".to_string(),
        ),
        ("a path".to_string(), "$.items".to_string()),
    ];

    let emulator = Emulator::new();
    let expected = format!(
        "{SCHEMA_VALIDATION_FAILED}: The value for the field 'out.$' must be a valid JSONPath or \
         a valid intrinsic function call at /States/{STATE}/Parameters"
    );
    for (index, (case, invocation)) in refused.iter().enumerate() {
        let (status, code, message) = created(
            &emulator,
            &format!("refused-{index}"),
            &one_member_definition(invocation),
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidDefinition"),
            "case {case:?}: expected 400 InvalidDefinition, got {status} {code} with {message:?}"
        );
        assert!(
            message.contains(&expected),
            "case {case:?}: expected a refusal stating {expected:?}, got {message:?}"
        );
    }
    for (index, (case, invocation)) in served.iter().enumerate() {
        let (status, code, message) = created(
            &emulator,
            &format!("served-{index}"),
            &one_member_definition(invocation),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {code} with {message:?}"
        );
    }
}
