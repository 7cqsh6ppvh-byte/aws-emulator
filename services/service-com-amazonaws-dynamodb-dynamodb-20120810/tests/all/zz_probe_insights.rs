// SPDX-License-Identifier: CC0-1.0

//! A probe of ONE precedence: what a key access insights request carrying an out-of-bounds
//! `IndexName` BESIDE another defect is refused with.
//!
//! The rule `crate::arn_and_index_name_refusal_sentences` owns — the two key access insights
//! operations refuse an `IndexName` outside the bounds the model declares on it with one
//! sentence covering both ends of it — is about the member the request addresses the INDEX
//! by, which is read before the rest of the request is. So that sentence is the whole
//! message whatever else the same request got wrong: a missing action, a value outside an
//! enumerated member's set, a table this endpoint holds none of. This suite is the one place
//! the sentence is driven over those combinations, so a change that let another defect speak
//! first fails here rather than silently re-wording the refusal a client reads.

use serde_json::{json, Value};

use crate::emulator::{call, emulator, error_code, message};
use crate::table_items::create_active_table;

/// The table the rows that name one address.
const TABLE: &str = "InsightsPrecedence";

/// The sentence the surface states for an `IndexName` outside its bounds
/// (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#IndexName")` gives `@length`
/// 3..255).
const INDEX_NAME_BOUNDS: &str =
    "IndexName must be at least 3 characters long and at most 255 characters long";

#[tokio::test]
async fn the_index_name_sentence_is_stated_whatever_else_the_same_request_got_wrong() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    // Every row carries an `IndexName` outside the bounds, and differs in the OTHER defect
    // it carries beside it.
    let long = "g".repeat(256);
    let cases: Vec<(&str, &str, Value)> = vec![
        (
            "nothing else wrong",
            "UpdateContributorInsights",
            json!({"TableName": TABLE, "IndexName": &long,
                   "ContributorInsightsAction": "ENABLE"}),
        ),
        (
            "no action at all",
            "UpdateContributorInsights",
            json!({"TableName": TABLE, "IndexName": &long}),
        ),
        (
            "an action outside its set",
            "UpdateContributorInsights",
            json!({"TableName": TABLE, "IndexName": &long,
                   "ContributorInsightsAction": "TOGGLE"}),
        ),
        (
            "a mode outside its set",
            "UpdateContributorInsights",
            json!({"TableName": TABLE, "IndexName": &long,
                   "ContributorInsightsAction": "ENABLE", "ContributorInsightsMode": "EVERY_KEY"}),
        ),
        (
            "a table this endpoint holds none of",
            "UpdateContributorInsights",
            json!({"TableName": "NeverCreated", "IndexName": &long,
                   "ContributorInsightsAction": "DISABLE"}),
        ),
        (
            "no table named at all",
            "DescribeContributorInsights",
            json!({"IndexName": &long}),
        ),
        (
            "a table name outside its own bound",
            "DescribeContributorInsights",
            json!({"TableName": "t".repeat(2000), "IndexName": &long}),
        ),
    ];

    for (case, operation, body) in cases {
        let (status, answered) = call(&router, operation, body).await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "ValidationException"),
            "case {case:?} ({operation}): expected 400 ValidationException, got {status} with \
             {answered}"
        );
        assert_eq!(
            message(&answered),
            INDEX_NAME_BOUNDS,
            "case {case:?} ({operation}): expected {INDEX_NAME_BOUNDS:?}, got {:?}",
            message(&answered)
        );
    }
}
