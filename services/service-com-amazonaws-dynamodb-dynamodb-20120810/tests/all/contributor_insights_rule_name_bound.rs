// SPDX-License-Identifier: CC0-1.0

//! The NAMES of the Contributor Insights rules a resource's insights are reported under:
//! `DescribeContributorInsights$ContributorInsightsRuleList`.
//!
//! RULE: every name that member reports is a `ContributorInsightsRule`, whose modelled pattern
//! (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#ContributorInsightsRule")` gives
//! `^[A-Za-z0-9][A-Za-z0-9\-\_\.]{0,126}[A-Za-z0-9]$`) admits at most 128 characters — while a
//! table name and an index name are each up to 255 on their own (their own modelled patterns)
//! — so the name a rule spells its resource under is SHORTENED: each of the table and index
//! segments carries the first [`MAX_SEGMENT`] characters of that name, which keeps every
//! composed name inside the bound the member declares whatever the resource is called.
//!
//! The rows are a TABLE spanning what the rule generalises over: the LENGTH of the names being
//! composed (short, exactly the longest the model admits, and one in between), and WHICH
//! resource the insights were enabled on (the table itself, and a global secondary index,
//! whose name adds a second segment). The epoch-millis suffix a name ends with is the instant
//! the enable minted it and is not asserted: it is a per-run value.
//!
//! CloudWatch is mounted beside DynamoDB over ONE shared engine, because the rules this
//! feature IS live in that service's own insight-rule store — the same assembly `core/router`
//! performs.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{describe_when_active, emulator_with_cloudwatch, insights_when, ok};

/// The prefix every rule name is minted under, read from the crate that mints them rather than
/// written out here.
use service_com_amazonaws_dynamodb_dynamodb_20120810::state::contributor_insights as insights;

/// The longest a name a rule spells its resource under is, in characters, read from the crate
/// that composes those names rather than copied here: the recorded names carry the first 40
/// characters of a 255-character index name, and two such segments plus the prefix, the kind
/// and the epoch-millis suffix stay inside the 128 the member's pattern admits.
const MAX_SEGMENT: usize = insights::MAX_RULE_NAME_SEGMENT_CHARS;

/// The longest a rule name may be, from `ContributorInsightsRule`'s pattern: one leading
/// character, at most 126 in the middle and one trailing character.
const MAX_RULE_NAME_CHARS: usize = 128;

/// The longest a table or index name may be (`smithy_query(query="shape",
/// shape="com.amazonaws.dynamodb#TableName")` and `IndexName`: `@length` 3..255).
const MAX_RESOURCE_NAME_CHARS: usize = 255;

/// Whether `name` satisfies `ContributorInsightsRule`'s own pattern, checked here rather than
/// through a regex engine: the first and last characters are alphanumeric, nothing is longer
/// than [`MAX_RULE_NAME_CHARS`], and every character between them is one the pattern's class
/// admits (`[A-Za-z0-9\-\_\.]`).
fn matches_rule_pattern(name: &str) -> bool {
    let characters: Vec<char> = name.chars().collect();
    let admitted = |held: &char| held.is_ascii_alphanumeric() || "-_.".contains(*held);
    characters.len() >= 2
        && characters.len() <= MAX_RULE_NAME_CHARS
        && characters[0].is_ascii_alphanumeric()
        && characters[characters.len() - 1].is_ascii_alphanumeric()
        && characters.iter().all(admitted)
}

/// The first [`MAX_SEGMENT`] characters of `name`: the segment a rule name spells a resource
/// under, taken from the crate's own shortening so the expectation cannot drift from it.
fn segment(name: &str) -> String {
    insights::rule_name_segment(name)
}

/// Create one on-demand table keyed by `Part`/`Sort`, with the global secondary index `index`
/// on `Gpk` beside it, and wait it out to `ACTIVE`.
async fn create_table(router: &MultiServiceRouter, case: &str, name: &str, index: &str) {
    ok(
        router,
        "CreateTable",
        json!({
            "TableName": name,
            "BillingMode": "PAY_PER_REQUEST",
            "KeySchema": [
                {"AttributeName": "Part", "KeyType": "HASH"},
                {"AttributeName": "Sort", "KeyType": "RANGE"},
            ],
            "AttributeDefinitions": [
                {"AttributeName": "Part", "AttributeType": "S"},
                {"AttributeName": "Sort", "AttributeType": "S"},
                {"AttributeName": "Gpk", "AttributeType": "S"},
            ],
            "GlobalSecondaryIndexes": [{
                "IndexName": index,
                "KeySchema": [{"AttributeName": "Gpk", "KeyType": "HASH"}],
                "Projection": {"ProjectionType": "KEYS_ONLY"},
            }],
        }),
    )
    .await;
    describe_when_active(router, case, name).await;
}

/// Enable contributor insights on `table` — on the index `index` inside it, where one is named
/// — and answer the rule names `DescribeContributorInsights` reports once the enable has
/// settled.
async fn enabled_rule_names(
    router: &MultiServiceRouter,
    case: &str,
    table: &str,
    index: Option<&str>,
) -> Vec<String> {
    let mut request = json!({"TableName": table, "ContributorInsightsAction": "ENABLE"});
    if let Some(index) = index {
        request["IndexName"] = json!(index);
    }
    ok(router, "UpdateContributorInsights", request).await;
    let described = insights_when(router, case, table, index, "ENABLED").await;
    let names: Vec<String> = described["ContributorInsightsRuleList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|name| name.as_str().map(ToString::to_string))
        .collect();
    assert!(
        !names.is_empty(),
        "case {case:?}: an enabled resource reports the rules it minted, got {described}"
    );
    names
}

#[tokio::test]
async fn every_reported_rule_name_satisfies_the_member_s_own_pattern() {
    let router = emulator_with_cloudwatch();

    // The rows differ along the LENGTH of the names composed into a rule name and along the
    // resource the insights were enabled on: the longest table and index names the model
    // admits are the case the bound is about, and the short ones are what a name that needs no
    // shortening looks like.
    let longest_table = "T".repeat(MAX_RESOURCE_NAME_CHARS);
    let longest_index = format!("i{}", "x".repeat(MAX_RESOURCE_NAME_CHARS - 1));
    let middling_index = format!("m{}", "y".repeat(MAX_SEGMENT));
    for (case, table, index) in [
        ("short names", "InsightNames".to_string(), "by-g".to_string()),
        (
            "the longest index name the model admits",
            "InsightLongIndex".to_string(),
            longest_index.clone(),
        ),
        (
            "the longest table name the model admits",
            longest_table.clone(),
            "by-g".to_string(),
        ),
        (
            "an index name one character past the segment",
            "InsightMiddling".to_string(),
            middling_index.clone(),
        ),
    ] {
        create_table(&router, case, &table, &index).await;

        // Both halves of the feature: the table's own rules, and the index's, whose name adds
        // a second segment to compose.
        for (resource, named) in [("the table", None), ("the index", Some(index.as_str()))] {
            let case = format!("{case}: {resource}");
            let names = enabled_rule_names(&router, &case, &table, named).await;
            let expected_prefix = match named {
                Some(index) => format!("{}-{}-", segment(&table), segment(index)),
                None => format!("{}-", segment(&table)),
            };
            for name in &names {
                assert!(
                    matches_rule_pattern(name),
                    "case {case:?}: expected a name of at most {MAX_RULE_NAME_CHARS} characters \
                     matching ContributorInsightsRule, got {name:?} of {} characters",
                    name.chars().count()
                );
                // The composition the name states: the prefix, the kind, the resource's
                // shortened name(s) and the instant the enable minted it.
                let rest = name
                    .strip_prefix(&format!("{}-", insights::RULE_NAME_PREFIX))
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: expected the feature's prefix, got {name:?}")
                    });
                let (kind, tail) = rest
                    .split_once('-')
                    .unwrap_or_else(|| panic!("case {case:?}: expected a kind, got {name:?}"));
                assert!(
                    !kind.is_empty(),
                    "case {case:?}: expected a non-empty rule kind, got {name:?}"
                );
                let suffix = tail.strip_prefix(&expected_prefix).unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected the resource spelled as {expected_prefix:?}, \
                         got {name:?}"
                    )
                });
                assert!(
                    !suffix.is_empty() && suffix.chars().all(char::is_numeric),
                    "case {case:?}: expected the minting instant to close the name, got \
                     {suffix:?} in {name:?}"
                );
            }
        }
    }
}
