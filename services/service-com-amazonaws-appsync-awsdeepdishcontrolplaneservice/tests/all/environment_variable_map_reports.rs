// SPDX-License-Identifier: CC0-1.0

//! The REPORT `PutGraphqlApiEnvironmentVariables` refuses a malformed environmental-variable
//! map with, end to end over HTTP.
//!
//! Two rules, each asserted over a TABLE rather than over the one map that exposed it:
//!
//! 1. a KEY that is not an `EnvironmentVariableKey` (`@length` 2..64, `@pattern`
//!    `^[A-Za-z]+\w*$`) is refused with the modelled `BadRequestException` (400) carrying
//!    ONE clause at the map MEMBER — the map the request carried, quoted, and the key
//!    shape's WHOLE declared constraint set — rather than a sentence of this emulator's own
//!    naming one rejected key;
//! 2. a VALUE outside `EnvironmentVariableValue`'s declared `@length` (0..512) is refused
//!    the same way: one clause at the map MEMBER, quoting the map and listing the VALUE
//!    shape's whole declared set, rather than a clause addressed to the entry
//!    (`environmentVariables.<KEY>`) that broke it.
//!
//! Both halves of each rule are asserted: a refused write leaves the API's stored list
//! exactly as it was, and a map every key and value of which is inside the declared bounds —
//! each published bound included — is served and round-trips through
//! `GetGraphqlApiEnvironmentVariables`.
//!
//! The rows differ along WHICH part of the shape the value breaks (each length bound, the
//! leading-letter rule and the alphabet), how many entries the map holds, whether the
//! offending entry sits before or after well-formed ones, and how far past the bound it is.
//! The map a clause quotes is quoted in the order the request wrote its entries, which is
//! what the rows that send an offending entry first and last assert.
//!
//! The harness (`call`, `router`, `Answer`) is the error-contract suite's.

use serde_json::{json, Value};

use crate::error_contract::{call, router, Answer};

/// `EnvironmentVariableKey`'s declared bounds and expression. Source:
/// `smithy_query(query="shape", shape="EnvironmentVariableKey")` — `@length` 2..64 and
/// `@pattern` `^[A-Za-z]+\w*$`.
const KEY_MIN_LEN: usize = 2;
const KEY_MAX_LEN: usize = 64;
const KEY_PATTERN: &str = r"^[A-Za-z]+\w*$";

/// `EnvironmentVariableValue`'s declared bounds. Source:
/// `smithy_query(query="shape", shape="EnvironmentVariableValue")` — `@length` 0..512.
const VALUE_MIN_LEN: usize = 0;
const VALUE_MAX_LEN: usize = 512;

/// The error the operation models for a request that is not well formed, and its status.
/// Source: `smithy_query(query="operation", operation="PutGraphqlApiEnvironmentVariables")`.
const BAD_REQUEST: &str = "BadRequestException";
const BAD_REQUEST_STATUS: u16 = 400;

/// Create one GraphQL API and answer its id.
async fn api(router: &smithy_server_runtime::MultiServiceRouter) -> String {
    let answer = call(
        router,
        "POST",
        "/v1/apis",
        Some(json!({"name": "Api_environment_reports", "authenticationType": "API_KEY"})),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"fixture\": expected CreateGraphqlApi 200, got {answer:?}"
    );
    answer.body["graphqlApi"]["apiId"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// `PutGraphqlApiEnvironmentVariables` for `pairs`.
async fn put(
    router: &smithy_server_runtime::MultiServiceRouter,
    api_id: &str,
    pairs: &[(String, String)],
) -> Answer {
    let variables: Value = pairs
        .iter()
        .map(|(key, value)| (key.clone(), Value::String(value.clone())))
        .collect::<serde_json::Map<String, Value>>()
        .into();
    call(
        router,
        "PUT",
        &format!("/v1/apis/{api_id}/environmentVariables"),
        Some(json!({"environmentVariables": variables})),
    )
    .await
}

/// `GetGraphqlApiEnvironmentVariables` for the API.
async fn stored(router: &smithy_server_runtime::MultiServiceRouter, api_id: &str) -> Value {
    let answer = call(
        router,
        "GET",
        &format!("/v1/apis/{api_id}/environmentVariables"),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"the stored list\": expected GetGraphqlApiEnvironmentVariables 200, got {answer:?}"
    );
    answer.body["environmentVariables"].clone()
}

/// `pairs` as a clause quotes the map: `{<key>=<value>, …}` in the order the request wrote
/// its entries, which is the order these rows send them in.
fn quoted(pairs: &[(String, String)]) -> String {
    let entries: Vec<String> = pairs
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    format!("{{{}}}", entries.join(", "))
}

/// The report a map whose KEYS broke the key shape is refused with.
fn key_report(pairs: &[(String, String)]) -> String {
    format!(
        "1 validation error detected: Value '{}' at 'environmentVariables' failed to satisfy \
         constraint: Map keys must satisfy constraint: [Member must have length less than or \
         equal to {KEY_MAX_LEN}, Member must have length greater than or equal to {KEY_MIN_LEN}, \
         Member must satisfy regular expression pattern: {KEY_PATTERN}]",
        quoted(pairs)
    )
}

/// The report a map one of whose VALUES broke the value shape is refused with.
fn value_report(pairs: &[(String, String)]) -> String {
    format!(
        "1 validation error detected: Value '{}' at 'environmentVariables' failed to satisfy \
         constraint: Map value must satisfy constraint: [Member must have length less than or \
         equal to {VALUE_MAX_LEN}, Member must have length greater than or equal to \
         {VALUE_MIN_LEN}]",
        quoted(pairs)
    )
}

/// `pairs` as owned strings.
fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// One row of a table: what it exercises, and the map the request carries, in the order it
/// is sent.
type Row<'a> = (&'a str, Vec<(String, String)>);

/// RULE 1: a key outside the key shape the model declares is refused with the map-key report,
/// and the write stores nothing.
#[tokio::test]
async fn a_key_outside_the_declared_key_shape_is_refused_with_the_map_key_report() {
    let router = router();
    let api_id = api(&router).await;
    let over_long = "K".repeat(KEY_MAX_LEN + 1);
    let far_over = "K".repeat(KEY_MAX_LEN * 3);

    let rows: Vec<Row<'_>> = vec![
        ("a key beginning with a digit", pairs(&[("9LIVES", "nine")])),
        (
            "a key under the length minimum",
            pairs(&[("Q", "one-character")]),
        ),
        (
            "a key one character past the length maximum",
            pairs(&[(over_long.as_str(), "over")]),
        ),
        (
            "a key far past the length maximum",
            pairs(&[(far_over.as_str(), "far")]),
        ),
        (
            "a hyphenated key, outside the alphabet",
            pairs(&[("STAGE-LABEL", "beta")]),
        ),
        (
            "a key beginning with an underscore",
            pairs(&[("_HIDDEN", "yes")]),
        ),
        (
            "an offending key written last, beside well-formed ones",
            pairs(&[("GOOD", "yes"), ("ALSO_Good9", "yes"), ("1_BAD", "no")]),
        ),
        (
            "an offending key written first, beside well-formed ones",
            pairs(&[("1_BAD", "no"), ("GOOD", "yes")]),
        ),
    ];

    for (case, submitted) in &rows {
        let answer = put(&router, &api_id, submitted).await;
        assert_eq!(
            (answer.status, answer.error_type.as_str()),
            (BAD_REQUEST_STATUS, BAD_REQUEST),
            "case {case:?}: expected the modelled refusal, got {answer:?}"
        );
        let expected = key_report(submitted);
        assert_eq!(
            answer.message, expected,
            "case {case:?}: expected the map-key report {expected:?}, got {answer:?}"
        );
        assert_eq!(
            stored(&router, &api_id).await,
            json!({}),
            "case {case:?}: expected the refused write to store nothing"
        );
    }
}

/// RULE 2: a value outside the value shape's declared length is refused with the map-value
/// report, stated at the map member rather than at the entry that broke it.
#[tokio::test]
async fn a_value_outside_the_declared_length_is_refused_with_the_map_value_report() {
    let router = router();
    let api_id = api(&router).await;
    let one_past = "v".repeat(VALUE_MAX_LEN + 1);
    let far_past = "v".repeat(VALUE_MAX_LEN * 2);

    let rows: Vec<Row<'_>> = vec![
        (
            "a value one character past the maximum",
            pairs(&[("LONG_VALUE", one_past.as_str())]),
        ),
        (
            "a value far past the maximum",
            pairs(&[("FAR_VALUE", far_past.as_str())]),
        ),
        (
            "an offending value beside a well-formed one",
            pairs(&[("AAA", "short"), ("BBB", one_past.as_str())]),
        ),
        (
            "an offending value sent before a well-formed one",
            pairs(&[("ZZZ", one_past.as_str()), ("AAA", "short")]),
        ),
    ];

    for (case, submitted) in &rows {
        let answer = put(&router, &api_id, submitted).await;
        assert_eq!(
            (answer.status, answer.error_type.as_str()),
            (BAD_REQUEST_STATUS, BAD_REQUEST),
            "case {case:?}: expected the modelled refusal, got {}",
            answer.status
        );
        let expected = value_report(submitted);
        assert_eq!(
            answer.message, expected,
            "case {case:?}: expected the map-value report"
        );
        assert_eq!(
            stored(&router, &api_id).await,
            json!({}),
            "case {case:?}: expected the refused write to store nothing"
        );
    }
}

/// Both rules' other half: a map inside the declared bounds — each published bound
/// included — is served and round-trips through the reader.
#[tokio::test]
async fn a_map_inside_the_declared_bounds_round_trips() {
    let router = router();
    let api_id = api(&router).await;
    let longest_key = format!("A{}", "b".repeat(KEY_MAX_LEN - 1));
    let longest_value = "v".repeat(VALUE_MAX_LEN);

    let rows: Vec<Row<'_>> = vec![
        ("the empty map", Vec::new()),
        (
            "a key at the length minimum, with an empty value",
            pairs(&[("Ab", "")]),
        ),
        (
            "a key and a value at their length maxima",
            pairs(&[(longest_key.as_str(), longest_value.as_str())]),
        ),
        (
            "keys holding digits and underscores after the first letter",
            pairs(&[("A_1", "one"), ("zZ9_", "two"), ("Stage", "beta")]),
        ),
    ];

    for (case, submitted) in &rows {
        let answer = put(&router, &api_id, submitted).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the write to be served, got {}",
            answer.status
        );
        let expected: Value = submitted
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect::<serde_json::Map<String, Value>>()
            .into();
        assert_eq!(
            answer.body["environmentVariables"], expected,
            "case {case:?}: expected the write to answer the list it stored"
        );
        assert_eq!(
            stored(&router, &api_id).await,
            expected,
            "case {case:?}: expected the reader to serve the list the write stored"
        );
    }
}
