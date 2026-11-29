// SPDX-License-Identifier: CC0-1.0

//! The SHAPE an environment variable's NAME has to be inside, and what a request naming one
//! outside it is answered with.
//!
//! RULE: `EnvironmentVariables` is a map whose key shape carries
//! `@pattern("^[a-zA-Z]([a-zA-Z0-9_])+$")`
//! (`smithy_query(query="shape",shape="EnvironmentVariableName")`), and the request walk ahead
//! of a handler never judges a map's key against its key shape — so every operation that
//! accepts an `Environment` applies it itself, and a request whose map carries a name outside
//! that pattern is refused the way the walk refuses a value outside a declared shape: HTTP 400
//! `ValidationException` over one clause about the MAP member, listing the requirement a key of
//! it has and quoting no value (both the key and the value shape of that map are `@sensitive`,
//! so the map has no rendering a refusal may repeat back):
//!
//! ```text
//! 1 validation error detected: Value at 'environment.variables' failed to satisfy \
//! constraint: Map keys must satisfy constraint: \
//! [Member must satisfy regular expression pattern: [a-zA-Z]([a-zA-Z0-9_])+]
//! ```
//!
//! The refusal is instead of the environment and not beside it: a function whose update was
//! refused reports the variables it already held, and one whose create was refused does not
//! exist.
//!
//! The rows span what the pattern generalises over — each character class it admits, each
//! position it admits one in, the shortest admitted name, and each way a name falls outside it
//! (a leading digit, a leading underscore, punctuation, a space, a single character, a
//! non-ASCII letter) — and every row is driven through BOTH operations that accept an
//! `Environment`, with the name the recorded divergence carried one row among them rather than
//! the case under test.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_update_due, package_bytes, router_on, zip_file, Answer, ROLE,
};

/// Where `CreateFunction` is bound, and the configuration operations under it.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The error code the request-shape refusal carries, which is the one the framework's own
/// constraint walk answers with.
const VALIDATION: &str = "ValidationException";

/// The whole sentence a map carrying a name outside the shape is refused with. Written out
/// here rather than imported from the crate, so a wrong value there fails a row.
const REFUSAL: &str = "1 validation error detected: Value at 'environment.variables' failed to \
                       satisfy constraint: Map keys must satisfy constraint: [Member must \
                       satisfy regular expression pattern: [a-zA-Z]([a-zA-Z0-9_])+]";

/// The variables the function holds before any row runs, so a refused row can be shown to
/// have left them alone.
const HELD_NAME: &str = "OLD_TABLE_NAME";

/// See [`HELD_NAME`].
const HELD_VALUE: &str = "orders-2024";

/// The names the shape ADMITS, one per character class and position the pattern allows.
const ADMITTED: &[(&str, &str)] = &[
    ("upper-case letters", "TABLE"),
    ("lower-case letters", "table"),
    ("letters and digits", "TABLE2"),
    ("underscores inside", "NEW_TABLE_NAME"),
    ("a digit in every position but the first", "A1B2"),
    ("the shortest name the pattern admits", "AB"),
];

/// The names the shape REFUSES, one per way a name can fall outside the pattern.
const REFUSED: &[(&str, &str)] = &[
    ("a hyphen", "OLD-TABLE-NAME"),
    ("a dot", "old.table"),
    ("a space", "OLD TABLE"),
    ("a leading digit", "1TABLE"),
    ("a leading underscore", "_TABLE"),
    ("a single letter, one short of the pattern", "A"),
    ("a non-ASCII letter", "TABLÉ"),
    ("a percent sign", "RATE%"),
];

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

/// An `Environment` member carrying the one variable `name` = `value`.
fn environment(name: &str, value: &str) -> Value {
    json!({ "Variables": { name: value } })
}

/// `CreateFunction` for a function of `name` carrying `environment`.
async fn create_with(
    router: &MultiServiceRouter,
    name: &str,
    environment: &Value,
) -> Answer {
    create_function(
        router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": { "ZipFile": zip_file(&package_bytes(64)) },
            "Environment": environment.clone(),
        }),
    )
    .await
}

/// `UpdateFunctionConfiguration` installing `environment` on the function `name`.
async fn update_with(
    router: &MultiServiceRouter,
    name: &str,
    environment: &Value,
) -> Answer {
    json_call(
        router,
        "PUT",
        &format!("{FUNCTIONS_URI}/{name}/configuration"),
        &json!({ "Environment": environment.clone() }),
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

/// The emulator, with one function already holding [`HELD_NAME`] so a refused update can be
/// shown to have changed nothing.
async fn given_function(name: &str) -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let answer = create_with(&router, name, &environment(HELD_NAME, HELD_VALUE)).await;
    assert_eq!(
        answer.status,
        201,
        "the function the rows update must be created, got {} {}",
        answer.status,
        text(&answer)
    );
    make_update_due(&engine);
    (router, engine)
}

#[tokio::test]
async fn a_variable_name_outside_the_modelled_shape_is_refused_on_both_write_paths() {
    let (router, engine) = given_function("env-name-probe").await;

    for (index, (case, name)) in REFUSED.iter().enumerate() {
        // The call that CREATES the environment...
        let function = format!("env-name-create-{index}");
        let created = create_with(&router, &function, &environment(name, "x")).await;
        assert_eq!(
            (created.status, created.error_code(), message(&created)),
            (400, VALIDATION.to_string(), REFUSAL.to_string()),
            "case {case:?}: expected 400 {VALIDATION} {REFUSAL:?} from CreateFunction, got {} {}",
            created.status,
            text(&created)
        );
        // ...stored no function at all.
        let read = json_call(
            &router,
            "GET",
            &format!("{FUNCTIONS_URI}/{function}/configuration"),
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

        // ...and the call that REPLACES one on a function that exists.
        make_update_due(&engine);
        let updated = update_with(&router, "env-name-probe", &environment(name, "x")).await;
        assert_eq!(
            (updated.status, updated.error_code(), message(&updated)),
            (400, VALIDATION.to_string(), REFUSAL.to_string()),
            "case {case:?}: expected 400 {VALIDATION} {REFUSAL:?} from \
             UpdateFunctionConfiguration, got {} {}",
            updated.status,
            text(&updated)
        );
        // The refusal is instead of the environment: the function holds what it held.
        let held = read_variables(&router, "env-name-probe").await;
        assert_eq!(
            held,
            json!({ HELD_NAME: HELD_VALUE }),
            "case {case:?}: a refused update must leave the stored variables alone, got {held}"
        );
    }
}

#[tokio::test]
async fn a_variable_name_inside_the_modelled_shape_is_stored_and_reads_back() {
    let (router, engine) = given_function("env-name-served").await;

    for (index, (case, name)) in ADMITTED.iter().enumerate() {
        // The update REPLACES the variables with the ones it names, so the read reports this
        // row's name alone.
        make_update_due(&engine);
        let value = format!("value-{index}");
        let updated = update_with(&router, "env-name-served", &environment(name, &value)).await;
        assert_eq!(
            updated.status,
            200,
            "case {case:?}: expected 200 from UpdateFunctionConfiguration, got {} {}",
            updated.status,
            text(&updated)
        );
        make_update_due(&engine);
        let held = read_variables(&router, "env-name-served").await;
        assert_eq!(
            held,
            json!({ (*name): value }),
            "case {case:?}: expected the update's own variables to read back, got {held}"
        );

        // And the same name on a create of its own, which judges it by the same shape.
        let function = format!("env-name-created-{index}");
        let created = create_with(&router, &function, &environment(name, &value)).await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: expected 201 from CreateFunction, got {} {}",
            created.status,
            text(&created)
        );
        let held = read_variables(&router, &function).await;
        assert_eq!(
            held,
            json!({ (*name): value }),
            "case {case:?}: expected the created function to hold that variable, got {held}"
        );
    }
}
