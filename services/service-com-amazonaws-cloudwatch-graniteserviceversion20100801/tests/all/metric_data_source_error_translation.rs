// SPDX-License-Identifier: CC0-1.0

//! What a `GetMetricData` result says when the Lambda DATA SOURCE a `LAMBDA()` call names
//! answers with the documented `Error` object instead of data.
//!
//! Driven end to end over the wire through the real `MultiServiceRouter` with CloudWatch and AWS
//! Lambda on one engine, so what is asserted is what a client sees on the result of the query
//! that called the RUNNING connector.
//!
//! The RULE asserted: a connector error is TRANSLATED into one of the modelled `StatusCode`
//! values — the one the error's `Code` names, else `InternalError` for a fault code of the
//! connector's own — and the result reports that status with no datapoints and TWO messages: the
//! connector's own `(Code, Value)` pair relayed verbatim, and CloudWatch's own note
//! `{Code: 'Lambda', Value: "The Lambda function returned StatusCode '<status>'"}` naming the
//! status it translated the error into.
//!
//! The rows differ along what the rule generalises over: the FORM of the code the connector
//! reported (a fault code of its own, a code naming each of the modelled statuses, the same name
//! in another case) and the text it reported beside it.

use serde_json::{json, Value};

use crate::lambda_alarm_actions::{emulator_with_lambda, until_active};
use crate::metric_data_source_queries::{
    base_time, create_connector, grant_data_source, messages_of, read, result_of, timestamps_of,
};

/// The `Code` of the note CloudWatch itself adds beside a relayed connector error.
const NOTE_CODE: &str = "Lambda";

/// The `(Code, Value)` pairs one result's `Messages` carry, sorted — the response may list a
/// result's messages in any order, so the account is compared as a SET.
fn sorted_pairs(messages: &[Value]) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = messages
        .iter()
        .map(|message| {
            (
                message
                    .get("Code")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                message
                    .get("Value")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect();
    pairs.sort();
    pairs
}

/// RULE: a connector error becomes the status its code names (else `InternalError`), with no
/// datapoints, the connector's own pair relayed and CloudWatch's own note about the translation.
///
/// The status names the rows exercise are the values of the service's own `StatusCode` enum
/// [Complete, InternalError, PartialData, Forbidden] (`MetricDataResult$StatusCode`), each
/// covered below, beside codes that name none of them.
#[tokio::test]
async fn a_connector_error_is_reported_as_the_status_it_translates_to_and_a_note() {
    let case = "a connector answering with an Error object";
    let emulator = emulator_with_lambda();
    let base = base_time();
    let function = "error-translating-connector";
    create_connector(&emulator, case, function).await;
    grant_data_source(&emulator, case, function, None).await;
    until_active(&emulator, case, function).await;

    for (case, code, token, expected_status) in [
        (
            "a fault code of the connector's own",
            "UpstreamStoreUnreachable",
            "store-a",
            "InternalError",
        ),
        (
            "a fault code of the connector's own, written in another form",
            "Store.Unreachable",
            "store-b",
            "InternalError",
        ),
        (
            "a code naming the forbidden status",
            "Forbidden",
            "store-c",
            "Forbidden",
        ),
        (
            "the forbidden status name spelled in lower case",
            "forbidden",
            "store-d",
            "Forbidden",
        ),
        (
            "a code naming the partial-data status",
            "PartialData",
            "store-e",
            "PartialData",
        ),
        (
            "a code naming the internal-error status itself",
            "InternalError",
            "store-f",
            "InternalError",
        ),
        (
            // `Complete` is no account of a failure, so an error carrying it is a fault code
            // like any other.
            "a code naming the complete status",
            "Complete",
            "store-g",
            "InternalError",
        ),
    ] {
        let (status, body) = read(
            &emulator,
            base,
            json!([
                {
                    "Id": "healthy",
                    "Expression": format!("LAMBDA('{function}', 'series')"),
                    "Period": 60,
                },
                {
                    "Id": "broken",
                    "Expression": format!("LAMBDA('{function}', 'error', '{code}', '{token}')"),
                    "Period": 60,
                },
            ]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {body}"
        );

        let (_label, found_status, values) = result_of(&body, "broken");
        assert_eq!(
            found_status, expected_status,
            "case {case:?}: expected the status {expected_status:?}, got {found_status:?} in \
             {body}"
        );
        assert!(
            values.is_empty(),
            "case {case:?}: expected no values for a connector that answered an error, got \
             {values:?} in {body}"
        );
        let timestamps = timestamps_of(&body, "broken");
        assert!(
            timestamps.is_empty(),
            "case {case:?}: expected no time stamps for a connector that answered an error, got \
             {timestamps:?} in {body}"
        );

        let found = sorted_pairs(&messages_of(&body, "broken"));
        let mut expected = vec![
            (code.to_string(), format!("store {token} did not answer")),
            (
                NOTE_CODE.to_string(),
                format!("The Lambda function returned StatusCode '{expected_status}'"),
            ),
        ];
        expected.sort();
        assert_eq!(
            found, expected,
            "case {case:?}: expected the messages {expected:?}, got {found:?} in {body}"
        );

        // The sibling query on the same connector in the same request is unaffected: one
        // result's translated error is an account of THAT result.
        let (_label, healthy_status, healthy_values) = result_of(&body, "healthy");
        assert_eq!(
            healthy_status, "Complete",
            "case {case:?}: expected the sibling query's status Complete, got \
             {healthy_status:?} in {body}"
        );
        assert_eq!(
            healthy_values,
            vec![1.0, 2.0],
            "case {case:?}: expected the sibling query's series [1.0, 2.0], got \
             {healthy_values:?} in {body}"
        );
    }
}
