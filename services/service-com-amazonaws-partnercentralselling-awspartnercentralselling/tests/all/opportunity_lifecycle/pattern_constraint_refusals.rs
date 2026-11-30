// SPDX-License-Identifier: CC0-1.0

//! A request carrying a string outside a modelled `@pattern` is refused as the modelled
//! `ValidationException`, whichever operation it was sent to.
//!
//! The rule under test, over the wire harness of the suite this module hangs off: a value
//! that does not match the `@pattern` its member's target shape declares answers HTTP 400
//! `ValidationException` whose body carries
//!
//! * `Reason` = `REQUEST_VALIDATION_FAILED`,
//! * one `ErrorList` entry for the violated member — `Code` `INVALID_STRING_FORMAT`, the
//!   member spelled lowerCamel, and the clause `Value '<value>' at '<fieldName>' failed to
//!   satisfy constraint: Member must satisfy regular expression pattern: <pattern>` with
//!   the pattern's `^`/`$` anchors stripped —
//! * and a `Message` that is that entry rendered as `<Code> <FieldName>:<Message>`.
//!
//! The table below is a row per operation AND per way a value can miss a pattern (wrong
//! prefix, wrong case, one character past a bounded repetition, an empty repetition, a
//! leading zero, one character past a character-class bound), including operations whose
//! handler is still a stub — the refusal is owed before any handler runs. Every pattern an
//! expectation states is the one the model declares for that member
//! (`smithy_query(query="operation",operation="<Op>")`).

use serde_json::{json, Value};

use super::{call, Call};

/// The `ValidationExceptionReason` a request refused for its own form carries.
const REQUEST_VALIDATION_FAILED: &str = "REQUEST_VALIDATION_FAILED";

/// The `ValidationExceptionErrorCode` a `@pattern` violation carries.
const INVALID_STRING_FORMAT: &str = "INVALID_STRING_FORMAT";

/// The clause a `@pattern` violation of `value` at `field_name` states, for the member's
/// `@pattern` with its anchors stripped.
fn clause(value: &str, field_name: &str, pattern: &str) -> String {
    format!(
        "Value '{value}' at '{field_name}' failed to satisfy constraint: Member must satisfy \
         regular expression pattern: {pattern}"
    )
}

/// Assert `answer` is the modelled refusal of `field_name`, stating `clause`.
fn expect_pattern_refusal(case: &str, answer: &Call, field_name: &str, clause: &str) {
    answer.expect_error(case, 400, "ValidationException");
    assert_eq!(
        answer.body.get("Reason").and_then(Value::as_str),
        Some(REQUEST_VALIDATION_FAILED),
        "case {case}: expected the request-validation reason, got {:?}",
        answer.body
    );
    let listed = answer
        .body
        .get("ErrorList")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        listed,
        vec![json!({
            "Code": INVALID_STRING_FORMAT,
            "FieldName": field_name,
            "Message": clause,
        })],
        "case {case}: expected one coded entry for the violated member, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.body.get("Message").and_then(Value::as_str),
        Some(format!("{INVALID_STRING_FORMAT} {field_name}:{clause}").as_str()),
        "case {case}: expected the entry joined into the summary, got {:?}",
        answer.body
    );
}

/// A well-formed submission, so a refusal is about the member the case is varying.
fn aws_submission() -> Value {
    json!({ "InvolvementType": "Co-Sell", "Visibility": "Full" })
}

#[tokio::test]
async fn a_value_outside_its_pattern_is_one_coded_entry_whichever_operation_was_called() {
    let router = super::emulator();
    // `^O[0-9]{1,19}$` admits at most 19 digits, so 20 is one past it.
    let past_the_digits = format!("O{}", "1".repeat(20));
    // `^[\u0020-\u007E\u00A0-\uD7FF\uE000-\uFFFD]{1,80}$` admits at most 80 characters.
    let past_the_rejection_reason = "r".repeat(81);

    let cases: Vec<(&str, &str, Value, &str, String, &str)> = vec![
        (
            "an opportunity identifier with the wrong prefix",
            "StartEngagementFromOpportunityTask",
            json!({
                "Catalog": "AWS",
                "ClientToken": "token-pattern-1",
                "Identifier": "opp-9081726354",
                "AwsSubmission": aws_submission(),
            }),
            "identifier",
            "opp-9081726354".to_string(),
            "O[0-9]{1,19}",
        ),
        (
            "an opportunity identifier one digit past its repetition bound",
            "StartEngagementFromOpportunityTask",
            json!({
                "Catalog": "AWS",
                "ClientToken": "token-pattern-2",
                "Identifier": past_the_digits.clone(),
                "AwsSubmission": aws_submission(),
            }),
            "identifier",
            past_the_digits.clone(),
            "O[0-9]{1,19}",
        ),
        (
            "the same pattern on another operation's own member name",
            "AssociateOpportunity",
            json!({
                "Catalog": "AWS",
                "OpportunityIdentifier": past_the_digits.clone(),
                "RelatedEntityType": "Solutions",
                "RelatedEntityIdentifier": "S-0001",
            }),
            "opportunityIdentifier",
            past_the_digits.clone(),
            "O[0-9]{1,19}",
        ),
        (
            "an opportunity identifier whose prefix is the wrong case",
            "GetAwsOpportunitySummary",
            json!({ "Catalog": "AWS", "RelatedOpportunityIdentifier": "o1234567" }),
            "relatedOpportunityIdentifier",
            "o1234567".to_string(),
            "O[0-9]{1,19}",
        ),
        (
            "a prospecting task identifier one character short of its suffix",
            "GetProspectingFromEngagementTask",
            json!({ "Catalog": "AWS", "TaskIdentifier": "task-7h2k9d4m1q8w3" }),
            "taskIdentifier",
            "task-7h2k9d4m1q8w3".to_string(),
            "task-[0-9a-z]{14}",
        ),
        (
            "a prospecting task identifier whose suffix is upper case",
            "GetProspectingFromEngagementTask",
            json!({ "Catalog": "AWS", "TaskIdentifier": "task-7H2K9D4M1Q8W3A" }),
            "taskIdentifier",
            "task-7H2K9D4M1Q8W3A".to_string(),
            "task-[0-9a-z]{14}",
        ),
        (
            "a snapshot job identifier whose suffix is upper case",
            "StopResourceSnapshotJob",
            json!({ "Catalog": "AWS", "ResourceSnapshotJobIdentifier": "job-4N6B8V2C5X7Z9" }),
            "resourceSnapshotJobIdentifier",
            "job-4N6B8V2C5X7Z9".to_string(),
            "job-[0-9a-z]{13}",
        ),
        (
            "a snapshot job identifier one character past its suffix",
            "GetResourceSnapshotJob",
            json!({ "Catalog": "AWS", "ResourceSnapshotJobIdentifier": "job-4n6b8v2c5x7z9q" }),
            "resourceSnapshotJobIdentifier",
            "job-4n6b8v2c5x7z9q".to_string(),
            "job-[0-9a-z]{13}",
        ),
        (
            "a snapshot job identifier with the wrong prefix",
            "DeleteResourceSnapshotJob",
            json!({ "Catalog": "AWS", "ResourceSnapshotJobIdentifier": "rsj-4n6b8v2c5x7z9" }),
            "resourceSnapshotJobIdentifier",
            "rsj-4n6b8v2c5x7z9".to_string(),
            "job-[0-9a-z]{13}",
        ),
        (
            "a snapshot job identifier with an empty suffix",
            "StartResourceSnapshotJob",
            json!({ "Catalog": "AWS", "ResourceSnapshotJobIdentifier": "job-" }),
            "resourceSnapshotJobIdentifier",
            "job-".to_string(),
            "job-[0-9a-z]{13}",
        ),
        (
            "a context identifier of zero",
            "StartOpportunityFromEngagementTask",
            json!({
                "Catalog": "AWS",
                "ClientToken": "token-pattern-3",
                "Identifier": "eng-0123456789abcd",
                "ContextIdentifier": "0",
            }),
            "contextIdentifier",
            "0".to_string(),
            "[1-9][0-9]*",
        ),
        (
            "a context identifier with a leading zero",
            "StartOpportunityFromEngagementTask",
            json!({
                "Catalog": "AWS",
                "ClientToken": "token-pattern-4",
                "Identifier": "eng-0123456789abcd",
                "ContextIdentifier": "007",
            }),
            "contextIdentifier",
            "007".to_string(),
            "[1-9][0-9]*",
        ),
        (
            "a rejection reason one character past its repetition bound",
            "RejectEngagementInvitation",
            json!({
                "Catalog": "AWS",
                "Identifier": "engi-0123456789abc",
                "RejectionReason": past_the_rejection_reason.clone(),
            }),
            "rejectionReason",
            past_the_rejection_reason.clone(),
            r"[\u0020-\u007E\u00A0-\uD7FF\uE000-\uFFFD]{1,80}",
        ),
        (
            "a rejection reason carrying a character outside its classes",
            "RejectEngagementInvitation",
            json!({
                "Catalog": "AWS",
                "Identifier": "engi-0123456789abc",
                "RejectionReason": "line one\nline two",
            }),
            "rejectionReason",
            "line one\nline two".to_string(),
            r"[\u0020-\u007E\u00A0-\uD7FF\uE000-\uFFFD]{1,80}",
        ),
        (
            "a catalog outside its own pattern, on an operation the identifier satisfies",
            "GetResourceSnapshotJob",
            json!({
                "Catalog": "AWS1",
                "ResourceSnapshotJobIdentifier": "job-4n6b8v2c5x7z9",
            }),
            "catalog",
            "AWS1".to_string(),
            "[a-zA-Z]+",
        ),
    ];

    for (case, operation, body, field_name, value, pattern) in cases {
        let answered = call(&router, operation, &body).await;
        expect_pattern_refusal(case, &answered, field_name, &clause(&value, field_name, pattern));
    }
}

#[tokio::test]
async fn a_value_the_pattern_admits_is_not_refused_as_invalid() {
    let router = super::emulator();
    // The published bounds of `^O[0-9]{1,19}$`: one digit and nineteen digits.
    let one_digit = "O1".to_string();
    let nineteen_digits = format!("O{}", "1".repeat(19));
    let eighty_characters = "r".repeat(80);

    let cases: Vec<(&str, &str, Value)> = vec![
        (
            "an opportunity identifier at the bottom of its repetition bound",
            "GetAwsOpportunitySummary",
            json!({ "Catalog": "AWS", "RelatedOpportunityIdentifier": one_digit }),
        ),
        (
            "an opportunity identifier at the top of its repetition bound",
            "GetAwsOpportunitySummary",
            json!({ "Catalog": "AWS", "RelatedOpportunityIdentifier": nineteen_digits }),
        ),
        (
            "a snapshot job identifier the pattern admits",
            "GetResourceSnapshotJob",
            json!({ "Catalog": "AWS", "ResourceSnapshotJobIdentifier": "job-4n6b8v2c5x7z9" }),
        ),
        (
            "a prospecting task identifier the pattern admits",
            "GetProspectingFromEngagementTask",
            json!({ "Catalog": "AWS", "TaskIdentifier": "task-7h2k9d4m1q8w3a" }),
        ),
        (
            "a context identifier the pattern admits",
            "StartOpportunityFromEngagementTask",
            json!({
                "Catalog": "AWS",
                "ClientToken": "token-accepted-1",
                "Identifier": "eng-0123456789abcd",
                "ContextIdentifier": "10",
            }),
        ),
        (
            "a rejection reason at the top of its repetition bound",
            "RejectEngagementInvitation",
            json!({
                "Catalog": "AWS",
                "Identifier": "engi-0123456789abc",
                "RejectionReason": eighty_characters,
            }),
        ),
    ];

    for (case, operation, body) in cases {
        let answered = call(&router, operation, &body).await;
        assert_ne!(
            answered.error_code(),
            "ValidationException",
            "case {case}: a value the modelled pattern admits must not be refused as invalid, \
             got HTTP {} with body {}",
            answered.status,
            answered.body
        );
    }
}
