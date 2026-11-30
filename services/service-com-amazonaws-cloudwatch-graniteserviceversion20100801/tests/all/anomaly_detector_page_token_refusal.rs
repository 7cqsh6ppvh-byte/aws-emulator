// SPDX-License-Identifier: CC0-1.0

//! What `DescribeAnomalyDetectors` answers a `NextToken` it cannot resume from.
//!
//! The rule under test: **a paginated read refuses a token it did not mint with the
//! `InvalidNextToken` its model declares, and the sentence is that OPERATION's own fixed text
//! with the call's own values in it** — for this listing, the token the request sent and the
//! account the listing was evaluated under.
//!
//! "The next token specified is invalid." (`InvalidNextToken`, `errorKind` client, `httpError`
//! 400, `awsQueryError` code `InvalidNextToken`) is the class this listing declares
//! (`smithy_query(query="operation",operation="DescribeAnomalyDetectors")`, which also carries
//! `@paginated` with `inputToken`/`outputToken` `NextToken`). The sentences the reads of this
//! service state that one class with differ per operation, so the second test below asserts
//! this listing's beside a sibling's rather than assuming one wording for all of them.
//!
//! The rows differ along HOW the value misses being a token this listing minted — a word, a
//! padded blob, a cursor of another listing's form — and along the token a caller legitimately
//! holds: the one this listing itself issued, which is served.

use serde_json::json;

use crate::harness::{build_router, call, error_code, error_message, ok};

/// The namespace the models below watch.
const NAMESPACE: &str = "Custom/Detectors";

/// The class a bad continuation token is refused under, as the JSON wire names the shape.
const INVALID_NEXT_TOKEN: &str = "InvalidNextToken";

/// The sentence this listing refuses such a token with: the token as the request spelled it and
/// the account the listing was evaluated under.
fn expected_message(token: &str) -> String {
    format!(
        "nextToken = {token}, accountId = {}.",
        ::emulator_server::emulator_account_id()
    )
}

/// Create the single-metric model watching `metric`.
async fn given_detector(router: &smithy_server_runtime::MultiServiceRouter, metric: &str) {
    ok(
        router,
        "PutAnomalyDetector",
        &json!({"SingleMetricAnomalyDetector": {
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Stat": "Average",
        }}),
    )
    .await;
}

#[tokio::test]
async fn a_next_token_this_listing_did_not_mint_names_itself_and_the_account_in_the_refusal() {
    let router = build_router();
    given_detector(&router, "Latency").await;
    given_detector(&router, "Errors").await;

    // Rows differ along the FORM of the value: a word, a padded base64 blob, a hex blob, a
    // sentence with spaces, and a cursor whose own encoding this listing does not mint.
    let tokens = [
        ("a word that is no blob at all", "not-a-real-pagination-token=="),
        ("a padded base64 blob", "YWJjZGVmZ2hpamtsbW5vcA=="),
        ("an odd number of hex symbols", "6d6574726"),
        ("a sentence", "give me the next page please"),
        ("a token-looking cursor of another form", "eyJsYXN0IjoibGF0ZW5jeSJ9"),
    ];

    for (case, token) in tokens {
        let (status, body) = call(
            &router,
            "DescribeAnomalyDetectors",
            &json!({"NextToken": token}),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, INVALID_NEXT_TOKEN),
            "case {case:?}: expected HTTP 400 {INVALID_NEXT_TOKEN}, got {status} with {body}"
        );
        let message = error_message(&body);
        let expected = expected_message(token);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }

    // The token this listing DOES mint is served, and the page it resumes carries the rest of
    // the listing: the refusal above is about the value, not about the member being read.
    let first = ok(
        &router,
        "DescribeAnomalyDetectors",
        &json!({"MaxResults": 1}),
    )
    .await;
    let token = first["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a page short of the listing must carry a token, got {first}"))
        .to_string();
    let resumed = ok(
        &router,
        "DescribeAnomalyDetectors",
        &json!({"NextToken": token}),
    )
    .await;
    let resumed_count = resumed["AnomalyDetectors"]
        .as_array()
        .map_or(0, Vec::len);
    assert_eq!(
        resumed_count, 1,
        "the minted token must resume the listing, got {resumed}"
    );

    // And an EMPTY token is no token: it asks for the first page, which is served.
    let served = ok(
        &router,
        "DescribeAnomalyDetectors",
        &json!({"NextToken": ""}),
    )
    .await;
    let served_count = served["AnomalyDetectors"].as_array().map_or(0, Vec::len);
    assert_eq!(
        served_count, 2,
        "an empty token asks for the first page, got {served}"
    );
}

#[tokio::test]
async fn each_read_states_the_invalid_token_class_in_its_own_words() {
    let router = build_router();
    // The same bogus token against two reads that declare the same class: the sentence belongs
    // to the OPERATION, so the two differ, and neither is the other's.
    let token = "not-a-real-pagination-token==";

    let (status, body) = call(
        &router,
        "DescribeAnomalyDetectors",
        &json!({"NextToken": token}),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, INVALID_NEXT_TOKEN),
        "the anomaly-detector listing refuses the token, got {status} with {body}"
    );
    assert_eq!(
        error_message(&body),
        expected_message(token),
        "expected this listing's own sentence, got {body}"
    );

    let (status, body) = call(
        &router,
        "DescribeAlarmHistory",
        &json!({"NextToken": token}),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, INVALID_NEXT_TOKEN),
        "the alarm history listing refuses the token too, got {status} with {body}"
    );
    assert_eq!(
        error_message(&body),
        format!("Invalid NextToken : {token}"),
        "expected the alarm history listing's own sentence, got {body}"
    );
}
