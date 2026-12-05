// SPDX-License-Identifier: CC0-1.0

//! WHICH quantity the 4 KB environment budget is measured on, and the number the refusal
//! past it reports.
//!
//! RULE: a function's environment is held to one published budget of 4 KB, measured on ONE
//! quantity — the byte length of the compact JSON object the variables serialize to,
//! `{"NAME":"VALUE","NAME":"VALUE"}`, with every byte a JSON string escapes counted as the
//! two it is rendered as — and that same number is what the refusal past the budget reports:
//! `Lambda was unable to configure your environment variables because the environment
//! variables you have provided exceeded the 4KB limit. Measured size: <n> bytes`. The budget
//! is INCLUSIVE: a set measuring exactly 4096 bytes is accepted and reads back whole, and one
//! measuring 4097 is refused. `Environment$Variables` carries no modelled `@length`
//! (`smithy_query(query="shape",shape="EnvironmentVariables")`), so this is the service's own
//! budget, and every operation that accepts an `Environment` applies it, so one set of
//! variables is never judged two ways.
//!
//! What makes the convention observable is the PUNCTUATION: counting the names and values
//! alone, or a `NAME=VALUE` block, or a `{NAME=VALUE, NAME=VALUE}` map rendering, each adds a
//! different number of bytes per variable, so a row of several variables tells them apart and
//! a row whose value has to be escaped tells the serialized string apart from its characters.
//! The rows therefore span what the rule generalises over — how MANY variables a set holds
//! (one, two, three, five), how long a name is against its value, whether a value carries
//! bytes JSON escapes, and the size class around the budget (exactly at it, one byte past it,
//! a handful past it, far past it) — each driven through BOTH operations that accept an
//! `Environment`, and each asserting the exact number reported rather than that some number
//! was. Every size a row expects is computed here, from the row's own variables, by a
//! rendering spelled out in this file ([`compact_json_bytes`]) rather than taken from the
//! service, and every row checks the rival conventions would have answered something else.
//!
//! This is the MEASURE's own suite: `tests/all/control_plane_request_rules.rs` and
//! `tests/all/aws_refusal_wording_and_region_isolation.rs` each carry a boundary row of one
//! variable and a far-over row of two, as part of a wider rule, and neither varies the set's
//! shape. What is new here is the shape: the variable COUNT, a name against its value, and a
//! value the rendering has to escape — the three places the counting conventions part company.
//!
//! Only names and values of ASCII are used: a non-ASCII name is outside the map's key shape
//! (`tests/all/environment_variable_name_shape.rs`), and how a non-ASCII VALUE is counted is
//! not a question these rows answer.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_update_due, package_bytes, router_on, zip_file, Answer, ROLE,
};

/// Where `CreateFunction` is bound, and the configuration operations under it.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// AWS's published quota for all of a function's environment variables combined, which its
/// own refusal for a set past it states as `4KB`
/// (<https://docs.aws.amazon.com/lambda/latest/dg/configuration-envvars.html>).
const QUOTA: usize = 4 * 1024;

/// The error code a set past the budget is refused under, as the model declares it for both
/// operations that accept an `Environment`.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The function every row's update leg writes to, so a refused write can be shown to have
/// left the variables it already held alone.
const PROBE: &str = "env-budget-probe";

/// The bytes a JSON object adds around its entries: the opening and the closing brace.
const BRACES: usize = 2;

/// The bytes a JSON object adds around ONE entry: the two quotes of its name, the two of its
/// value, and the colon between them.
const QUOTES_AND_COLON: usize = 5;

/// One seed per variable-set SHAPE the rule has to hold over. Each row's LAST value is padded
/// to whatever size the case under test wants ([`measuring`]), so the shape is what the row
/// contributes and the size is what the case does.
type Shape = (&'static str, &'static [(&'static str, &'static str)]);

/// See [`Shape`]. Every name is inside the map's modelled key shape — a letter followed by
/// letters, digits or underscores.
const SHAPES: &[Shape] = &[
    ("one variable", &[("BULK", "")]),
    ("two variables", &[("ALPHA", "a"), ("BETA", "")]),
    ("three variables", &[("ALPHA", "a"), ("BETA", "bb"), ("GAMMA", "")]),
    (
        "five variables",
        &[("A1", "a"), ("B2", "b"), ("C3", "c"), ("D4", "d"), ("E5", "")],
    ),
    (
        "a name far longer than its value",
        &[("A_VERY_LONG_VARIABLE_NAME_FOR_A_SHORT_VALUE", "")],
    ),
    (
        // A quote, a backslash, a newline and a tab: each one byte of the value and two
        // bytes of the string it serializes to.
        "a value JSON has to escape",
        &[("QUOTED", "he said \"hi\"\tover a \\ and a\n")],
    ),
    (
        "an escaped value beside a plain one",
        &[("QUOTED", "a \"quoted\" value"), ("PLAIN", "")],
    ),
];

/// The size classes past the budget a refusal is reported for: the first byte over it, a
/// handful over, and far over.
const OVER_SIZES: &[usize] = &[QUOTA + 1, QUOTA + 7, 5_000, 2 * QUOTA];

/// The fixed opening both environment sentences share.
const OPENING: &str = "Lambda was unable to configure your environment variables because the \
                       environment variables you have provided";

/// How many bytes `text` occupies INSIDE a JSON string: every byte the encoding escapes costs
/// the two (or six) bytes of its escape rather than its own.
///
/// Spelled out here rather than taken from a serializer, so a row states the convention it
/// expects: `"`, `\` and the four whitespace controls with a short escape render as two bytes,
/// any other control under `U+0020` as the six of `\u00XX`, and every other character as
/// itself — `U+007F` among them, which JSON carries unescaped.
fn escaped_bytes(text: &str) -> usize {
    text.chars()
        .map(|character| match character {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            control if control < ' ' => 6,
            other => other.len_utf8(),
        })
        .sum()
}

/// How many bytes the variables `entries` measure against [`QUOTA`]: the length of the one
/// string they serialize to, which is the compact JSON object of names and values —
/// `{"NAME":"VALUE","NAME":"VALUE"}`.
///
/// The two braces, plus per entry its escaped name, its escaped value, the four quotes around
/// the two and the colon between them, plus one comma between entries.
fn compact_json_bytes(entries: &[(String, String)]) -> usize {
    let content: usize = entries
        .iter()
        .map(|(name, value)| escaped_bytes(name) + escaped_bytes(value) + QUOTES_AND_COLON)
        .sum();
    content + entries.len().saturating_sub(1) + BRACES
}

/// `shape`'s variables with its last value padded until the set measures exactly `target`
/// bytes ([`compact_json_bytes`]). The padding is `v`s, which JSON escapes nothing of, so each
/// one adds exactly the byte it is.
fn measuring(shape: &[(&str, &str)], target: usize) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = shape
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect();
    let measured = compact_json_bytes(&entries);
    assert!(
        target >= measured,
        "a case asked for {target} bytes from a shape already measuring {measured}"
    );
    let padding = target - measured;
    entries
        .last_mut()
        .expect("a shape carries at least one variable")
        .1
        .push_str(&"v".repeat(padding));
    entries
}

/// The sizes the counting conventions this rule has to be told apart from would have
/// answered for `entries`: the names and values alone, a `NAME=VALUE` block, one
/// `NAME=VALUE` line per variable, and the `{NAME=VALUE, NAME=VALUE}` map rendering. None of
/// them escapes anything, so each is counted on the bytes of the names and values themselves.
fn rival_sizes(entries: &[(String, String)]) -> Vec<(String, usize)> {
    let count = entries.len();
    let bare: usize = entries
        .iter()
        .map(|(name, value)| name.len() + value.len())
        .sum();
    vec![
        ("the names and values alone".to_string(), bare),
        ("a NAME=VALUE block".to_string(), bare + count),
        ("a NAME=VALUE line per variable".to_string(), bare + 2 * count),
        (
            "a {NAME=VALUE, NAME=VALUE} map rendering".to_string(),
            bare + 3 * count,
        ),
    ]
}

/// The variables `entries` as the `Environment$Variables` map of a request body.
fn variables_document(entries: &[(String, String)]) -> Value {
    Value::Object(
        entries
            .iter()
            .map(|(name, value)| (name.clone(), Value::String(value.clone())))
            .collect(),
    )
}

/// The body of an answer as text, for an assertion that has to show what came back.
fn text(answer: &Answer) -> String {
    String::from_utf8_lossy(&answer.body).to_string()
}

/// The `message` member of a refusal, as this service spells it.
fn message(answer: &Answer) -> String {
    answer
        .string("message")
        .or_else(|| answer.string("Message"))
        .unwrap_or_default()
}

/// What a set measuring `measured` bytes is refused with.
fn refusal(measured: usize) -> String {
    format!("{OPENING} exceeded the 4KB limit. Measured size: {measured} bytes")
}

/// `CreateFunction` for a function of `name` carrying `entries` as its environment.
async fn create_with(
    router: &MultiServiceRouter,
    name: &str,
    entries: &[(String, String)],
) -> Answer {
    create_function(
        router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": { "ZipFile": zip_file(&package_bytes(64)) },
            "Environment": { "Variables": variables_document(entries) },
        }),
    )
    .await
}

/// `UpdateFunctionConfiguration` installing `entries` on the function `name`.
async fn update_with(
    router: &MultiServiceRouter,
    name: &str,
    entries: &[(String, String)],
) -> Answer {
    json_call(
        router,
        "PUT",
        &format!("{FUNCTIONS_URI}/{name}/configuration"),
        &json!({ "Environment": { "Variables": variables_document(entries) } }),
    )
    .await
}

/// The `Environment.Variables` map a read of the function `name` reports.
async fn read_variables(router: &MultiServiceRouter, name: &str) -> Value {
    let read = json_call(
        router,
        "GET",
        &format!("{FUNCTIONS_URI}/{name}/configuration"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        read.status,
        200,
        "expected 200 from GetFunctionConfiguration for {name}, got {} {}",
        read.status,
        text(&read)
    );
    read.json()
        .pointer("/Environment/Variables")
        .cloned()
        .unwrap_or(Value::Null)
}

/// The emulator with one function to update, holding no environment yet.
async fn given_probe() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let created = create_function(
        &router,
        &json!({
            "FunctionName": PROBE,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": { "ZipFile": zip_file(&package_bytes(64)) },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "the function the rows update must be created, got {} {}",
        created.status,
        text(&created)
    );
    make_update_due(&engine);
    (router, engine)
}

/// The budget is measured on the compact JSON rendering of the variables and is inclusive at
/// the quota: a set rendering to exactly 4096 bytes is stored whole, and its twin one byte
/// longer is refused with that measured size — over every set shape, on both operations.
#[tokio::test]
async fn the_environment_budget_is_inclusive_at_the_quota_and_refuses_one_byte_past_it() {
    let (router, engine) = given_probe().await;

    for (index, (case, shape)) in SHAPES.iter().enumerate() {
        let at_budget = measuring(shape, QUOTA);
        let expected = variables_document(&at_budget);

        // A set rendering to exactly the quota is created, and every byte of it reads back.
        let created_name = format!("env-budget-at-{index}");
        let created = create_with(&router, &created_name, &at_budget).await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: a set measuring exactly {QUOTA} bytes must be created, got {} {}",
            created.status,
            text(&created)
        );
        let held = read_variables(&router, &created_name).await;
        assert_eq!(
            held, expected,
            "case {case:?}: expected the created function to hold the whole set, got {held}"
        );

        // The same set on the operation that REPLACES an environment, which applies the same
        // budget.
        make_update_due(&engine);
        let updated = update_with(&router, PROBE, &at_budget).await;
        assert_eq!(
            updated.status,
            200,
            "case {case:?}: a set measuring exactly {QUOTA} bytes must be applied, got {} {}",
            updated.status,
            text(&updated)
        );
        make_update_due(&engine);
        let held = read_variables(&router, PROBE).await;
        assert_eq!(
            held, expected,
            "case {case:?}: expected the updated function to hold the whole set, got {held}"
        );

        // Its twin, one byte longer, is refused — and the refusal reports that one byte over.
        let over_budget = measuring(shape, QUOTA + 1);
        let wanted = refusal(QUOTA + 1);
        let refused_name = format!("env-budget-over-{index}");
        let refused_create = create_with(&router, &refused_name, &over_budget).await;
        make_update_due(&engine);
        let refused_update = update_with(&router, PROBE, &over_budget).await;
        for (operation, answer) in [
            ("CreateFunction", refused_create),
            ("UpdateFunctionConfiguration", refused_update),
        ] {
            assert_eq!(
                (answer.status, answer.error_code(), message(&answer)),
                (400, INVALID_PARAMETER.to_string(), wanted.clone()),
                "case {case:?} on {operation}: expected 400 {INVALID_PARAMETER} {wanted:?}, \
                 got {} {}",
                answer.status,
                text(&answer)
            );
        }

        // The refused create stored no function at all...
        let read = json_call(
            &router,
            "GET",
            &format!("{FUNCTIONS_URI}/{refused_name}/configuration"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            read.status,
            404,
            "case {case:?}: a refused create must store no function, got {} {}",
            read.status,
            text(&read)
        );
        // ...and the refused update left the function the variables it already held.
        let held = read_variables(&router, PROBE).await;
        assert_eq!(
            held, expected,
            "case {case:?}: a refused update must leave the stored variables alone, got {held}"
        );
    }
}

/// The number the refusal reports is the size of the variables' compact JSON rendering,
/// computed from the request — over every set shape and every size class past the budget, on
/// both operations, and never the size one of the rival counting conventions would give.
#[tokio::test]
async fn the_refusal_reports_the_compact_json_size_of_the_variables() {
    let (router, engine) = given_probe().await;

    for (shape_index, (case, shape)) in SHAPES.iter().enumerate() {
        for (size_index, size) in OVER_SIZES.iter().enumerate() {
            let entries = measuring(shape, *size);
            // The row is only worth asserting if the conventions disagree on it, so each
            // rival is shown to give another number before the service is asked. It holds by
            // construction — the rendering adds six bytes per variable and a brace pair,
            // where no rival adds more than three — and is stated so a row added later that
            // does NOT discriminate fails here rather than passing under either convention.
            for (convention, rival) in rival_sizes(&entries) {
                assert_ne!(
                    *size, rival,
                    "case {case:?} at {size} bytes: the row cannot tell the rendering apart \
                     from {convention}, which also measures {rival}"
                );
            }
            let wanted = refusal(*size);
            let created = create_with(
                &router,
                &format!("env-measure-{shape_index}-{size_index}"),
                &entries,
            )
            .await;
            make_update_due(&engine);
            let updated = update_with(&router, PROBE, &entries).await;
            for (operation, answer) in [
                ("CreateFunction", created),
                ("UpdateFunctionConfiguration", updated),
            ] {
                assert_eq!(
                    (answer.status, answer.error_code(), message(&answer)),
                    (400, INVALID_PARAMETER.to_string(), wanted.clone()),
                    "case {case:?} at {size} bytes on {operation}: expected 400 \
                     {INVALID_PARAMETER} {wanted:?}, got {} {}",
                    answer.status,
                    text(&answer)
                );
            }
        }
    }
}
