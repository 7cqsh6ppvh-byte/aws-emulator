// SPDX-License-Identifier: CC0-1.0

//! What this service's refusals SAY, driven over the wire through the same
//! multi-service router the emulator boots.
//!
//! A refusal's `message` is part of its contract: a client branches on it, logs it and
//! re-prompts from it, so a sentence this emulator wrote itself is a defect even when the
//! status and the error code are right. Two layers produce one, and each has its own rule:
//!
//! 1. a condition a HANDLER checks (the root-operator arity of a `filter`, the number of
//!    match options, a `nextToken` the service did not issue) is stated as ONE fixed
//!    sentence for the whole condition: nothing of the request appears in it — not the
//!    value submitted, not the member or operator the caller chose, not the dotted path
//!    the value arrived at — so every input that breaks the rule reads the same. It holds
//!    for EVERY condition such a layer refuses rather than for the ones one report cited.
//!    WHICH sentence, and whether it is wrapped
//!    in the envelope this service's filter-shape layer states a condition in
//!    (`crate::state::stated_validation`), is a property of the operation that states it;
//!    an unissued `nextToken` is the condition two operations reach and state differently;
//! 2. a constraint the MODEL declares is refused in front of the handler and stated in the
//!    AWS validation envelope — one clause per failing member, with the value as
//!    submitted, the member's dotted path and the requirement — and a constraint broken by
//!    a LIST's elements is stated ONCE at the list member, with the whole list as the value
//!    and every constraint the element shape declares nested. A handler that re-checks such
//!    a constraint for itself — so its refusal stays that operation's own modelled error
//!    whatever the boundary does with the value — states the SAME message, down to the
//!    envelope, the clause and the value echo, and never wraps it in the envelope of rule 1:
//!    one condition cannot read two ways depending on which layer refused the request.
//!
//! Every assertion below is about those rules over a TABLE of inputs rather than one
//! recorded call: the rows differ along the arity, the operator set, the nesting depth, the
//! token, the match-option count, the member path, the constraint class and the number of
//! failing elements. Each refusal table carries its positive control, so a passing row
//! cannot mean "every request is refused".

use std::sync::Arc;

use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use smithy_server_runtime::{
    EmbeddedEmulator, MultiServiceRouter, Operation, OperationContext, Service,
};

use service_com_amazonaws_freetier_awsfreetierservice::ops::get_account_activity::{
    GetAccountActivity, GetAccountActivityErrorModeled,
};
use service_com_amazonaws_freetier_awsfreetierservice::ops::get_free_tier_usage::{
    GetFreeTierUsage, GetFreeTierUsageErrorModeled,
};
use service_com_amazonaws_freetier_awsfreetierservice::ops::types::{
    DimensionValues, Expression, GetAccountActivityInput, GetFreeTierUsageInput,
    ACCOUNT_PLAN_TYPE_VALUES, ACTIVITY_STATUS_VALUES, DIMENSION_VALUES, LANGUAGE_CODE_VALUES,
    MATCH_OPTION_VALUES,
};
use service_com_amazonaws_freetier_awsfreetierservice::scaffolded::Scaffolded;
use service_com_amazonaws_freetier_awsfreetierservice::state::{
    enum_element_refusal, enum_value_refusal, stated_validation,
    ComAmazonawsFreetierAwsfreetierserviceState, ACCOUNT_PLAN_TYPE_VALUE_SET,
    ACTIVITIES_INVALID_NEXT_TOKEN, ACTIVITY_STATUS_VALUE_SET, INVALID_NEXT_TOKEN,
    LANGUAGE_CODE_VALUE_SET, PAYMENT_INSTRUMENT_VET_FAILURE, PLAN_STATUS_ACTIVE,
    PLAN_STATUS_EXPIRED, PLAN_TYPE_FREE, PLAN_TYPE_PAID,
};
use service_com_amazonaws_freetier_awsfreetierservice::EmulatedService;

use crate::free_tier::{call, error_code, harness, ok, text, ACTIVITIES_PAGE_SIZE_CEILING};

/// The modelled `Value` constraints, from
/// `smithy_query(query="shape", shape="Values,Value")`: the list's member targets `Value`,
/// a string of 1..20 characters matching `^[ a-zA-Z0-9\-\:\.\_\/\,\$\(\)]*$`.
const MAX_VALUE_LENGTH: usize = 20;

/// The requirements a clause lists for one element of `Values`: every constraint that
/// member's element shape declares — the length maximum, the length minimum and the
/// pattern, which is stated without the anchors the model writes the whole-value match
/// with.
const VALUES_ELEMENT_CONSTRAINTS: &str = "Member must satisfy constraint: [Member must have \
     length less than or equal to 20, Member must have length greater than or equal to 1, \
     Member must satisfy regular expression pattern: \
     [ a-zA-Z0-9\\-\\:\\.\\_\\/\\,\\$\\(\\)]*]";

/// The `message` of an error body.
fn message(payload: &Value) -> String {
    payload["message"].as_str().unwrap_or_default().to_string()
}

/// Assert that one request is refused `400 ValidationException` and report its message.
///
/// Shared with the suites that assert ONE of these rules over a wider table (see
/// `tests/all/match_option_cardinality.rs`), so every suite reads a refusal's message the
/// same way.
pub(crate) async fn refusal_message(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> String {
    let (status, payload) = call(router, operation, body).await;
    assert_eq!(
        status, 400,
        "case {case}: expected HTTP 400 from {operation}, got {status} with {payload}"
    );
    assert_eq!(
        error_code(&payload),
        "ValidationException",
        "case {case}: expected a ValidationException from {operation}, got {payload}"
    );
    message(&payload)
}

/// One `Dimensions` comparison as a filter expression.
fn comparison(key: &str, values: &[&str], match_options: &[&str]) -> Value {
    json!({"Dimensions": {"Key": key, "Values": values, "MatchOptions": match_options}})
}

/// A well-formed single-root filter, for a positive control and as the other operand of a
/// filter that sets two roots.
fn one_root() -> Value {
    comparison("REGION", &["us-east-1"], &["EQUALS"])
}

/// RULE 1, the root-operator arity: an `Expression` that does not set exactly one of its
/// root operators is refused with ONE sentence, whichever operators it set and however
/// many — the rule is the same rule in every case, so the reason a client reads does not
/// vary with the request.
#[tokio::test]
async fn a_filter_that_does_not_set_one_root_operator_states_one_sentence() {
    let router = harness().0;
    let expected = "[Message = Only one root operator is allowed for each expression: And, Or, \
                    Not, Dimensions]";

    let branch = one_root();
    let other = comparison("REGION", &["us-west-2"], &["EQUALS"]);
    // What each root operator carries, so a row can set any subset of them.
    let roots: [(&str, Value); 4] = [
        ("Or", json!([other.clone()])),
        ("And", json!([branch.clone()])),
        ("Not", branch.clone()),
        (
            "Dimensions",
            json!({"Key": "SERVICE", "Values": ["AWSLambda"], "MatchOptions": ["EQUALS"]}),
        ),
    ];

    // Every subset of the four roots EXCEPT the four that set exactly one: the empty
    // expression and every pair, triple and the whole set.
    let mut rows: Vec<(String, Value)> = Vec::new();
    for mask in 0..16_u8 {
        let set: Vec<&(&str, Value)> = roots
            .iter()
            .enumerate()
            .filter(|(index, _)| mask & (1 << index) != 0)
            .map(|(_, root)| root)
            .collect();
        if set.len() == 1 {
            continue;
        }
        let mut filter = serde_json::Map::new();
        for (name, operand) in &set {
            filter.insert((*name).to_string(), operand.clone());
        }
        let names: Vec<&str> = set.iter().map(|(name, _)| *name).collect();
        rows.push((
            format!("a filter setting {names:?}"),
            Value::Object(filter),
        ));
    }
    assert_eq!(
        rows.len(),
        12,
        "case the arity table: expected every subset but the four single ones, got {}",
        rows.len()
    );

    for (case, filter) in rows {
        // The same expression at every position of the tree: the rule governs each
        // level, so a nested one is refused with the same sentence.
        let places: [(&str, Value); 4] = [
            ("at the root", filter.clone()),
            ("inside And", json!({"And": [filter.clone()]})),
            ("inside Or", json!({"Or": [branch.clone(), filter.clone()]})),
            ("inside Not", json!({"Not": {"Or": [filter.clone()]}})),
        ];
        for (place, nested) in places {
            let case = format!("{case} {place}");
            let actual = refusal_message(
                &router,
                &case,
                "GetFreeTierUsage",
                &json!({"maxResults": 10, "filter": nested}),
            )
            .await;
            assert_eq!(
                actual, expected,
                "case {case}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    // The positive control: each root operator ON ITS OWN is served.
    for (name, operand) in &roots {
        let filter = json!({ name.to_string(): operand.clone() });
        let answered = ok(
            &router,
            "GetFreeTierUsage",
            &json!({"maxResults": 10, "filter": filter}),
        )
        .await;
        assert!(
            answered["freeTierUsages"].is_array(),
            "case the single root operator {name}: expected a served page, got {answered}"
        );
    }
}

/// RULE 1, the match-option count: `MatchOptions` carries exactly one option
/// ("You can specify only one of these values in the array"), and every other count is
/// refused with ONE sentence that states neither the count submitted nor the options.
#[tokio::test]
async fn a_match_options_count_other_than_one_states_one_sentence() {
    let router = harness().0;
    let expected = "[Message = Exactly one match option must be provided]";

    // The rows differ along the count (none, two, three, all of them) and along WHICH
    // options are listed, including one option repeated.
    let rows: Vec<(String, Vec<&str>)> = vec![
        ("no option at all".to_string(), vec![]),
        ("two options".to_string(), vec!["EQUALS", "STARTS_WITH"]),
        (
            "two options, the other way round".to_string(),
            vec!["STARTS_WITH", "EQUALS"],
        ),
        (
            "one option repeated".to_string(),
            vec!["CONTAINS", "CONTAINS"],
        ),
        (
            "three options".to_string(),
            vec!["EQUALS", "CONTAINS", "ENDS_WITH"],
        ),
        (
            "every option the model declares".to_string(),
            MATCH_OPTION_VALUES.to_vec(),
        ),
    ];

    for (case, options) in rows {
        let filter = comparison("REGION", &["us-east-1"], &options);
        let actual = refusal_message(
            &router,
            &case,
            "GetFreeTierUsage",
            &json!({"maxResults": 10, "filter": filter}),
        )
        .await;
        assert_eq!(
            actual, expected,
            "case {case} ({options:?}): expected {expected:?}, got {actual:?}"
        );
    }

    // The positive control: exactly one option is served, for every option a text
    // dimension compares by (`GREATER_THAN_OR_EQUAL` compares magnitudes, so it is
    // driven on the one numeric dimension instead).
    for option in MATCH_OPTION_VALUES {
        let (key, value) = if *option == "GREATER_THAN_OR_EQUAL" {
            ("USAGE_PERCENTAGE", "0")
        } else {
            ("REGION", "us-east-1")
        };
        let filter = comparison(key, &[value], &[option]);
        let answered = ok(
            &router,
            "GetFreeTierUsage",
            &json!({"maxResults": 10, "filter": filter}),
        )
        .await;
        assert!(
            answered["freeTierUsages"].is_array(),
            "case the single match option {option}: expected a served page, got {answered}"
        );
    }
}

/// RULE 1, an unissued `nextToken`: each paginated operation refuses a token it did not
/// issue with ONE sentence of its own, which names neither the operation asked nor the
/// token sent — so every way of failing to be a token of that listing reads the same,
/// including a token the OTHER listing issued.
#[tokio::test]
async fn a_next_token_the_service_did_not_issue_states_one_sentence() {
    let router = harness().0;

    // A token each paginated operation really issued, so a row can send one operation's
    // token to the other.
    let usage_token = ok(&router, "GetFreeTierUsage", &json!({"maxResults": 1})).await
        ["nextToken"]
        .as_str()
        .expect("a page that leaves rows unreported issues a token")
        .to_string();
    let activities_token = ok(&router, "ListAccountActivities", &json!({"maxResults": 1})).await
        ["nextToken"]
        .as_str()
        .expect("a page that leaves rows unreported issues a token")
        .to_string();

    // The rows differ along what the token IS: prose, something that is not the encoding
    // at all, the encoding of another listing, and a prefix of a real token.
    let rows: Vec<(String, String)> = vec![
        (
            "a token that was never one".to_string(),
            "not-a-real-pagination-token".to_string(),
        ),
        ("a single character".to_string(), "x".to_string()),
        (
            "hex that decodes to something else".to_string(),
            ::hex::encode("ftv0:activities:0"),
        ),
        (
            "a position with no listing named".to_string(),
            ::hex::encode("12"),
        ),
        (
            "a prefix of a token this listing issued".to_string(),
            usage_token[..usage_token.len() - 2].to_string(),
        ),
    ];

    // Both paginated operations, each with the sentence IT states and with the token it
    // did NOT issue among the rows.
    let operations = [
        (
            "GetFreeTierUsage",
            activities_token.clone(),
            stated_validation(INVALID_NEXT_TOKEN),
        ),
        (
            "ListAccountActivities",
            usage_token.clone(),
            ACTIVITIES_INVALID_NEXT_TOKEN.to_string(),
        ),
    ];
    for (operation, foreign, expected) in &operations {
        for (case, token) in &rows {
            let case = format!("{operation} refusing {case}");
            let actual =
                refusal_message(&router, &case, operation, &json!({"nextToken": token})).await;
            assert_eq!(
                &actual, expected,
                "case {case} ({token:?}): expected {expected:?}, got {actual:?}"
            );
        }
        // The token of the OTHER listing, which is a token — just not this one's.
        let case = format!("{operation} refusing the other listing's token");
        let actual =
            refusal_message(&router, &case, operation, &json!({"nextToken": foreign})).await;
        assert_eq!(
            &actual, expected,
            "case {case}: expected {expected:?}, got {actual:?}"
        );
    }

    // The positive control: the token each operation issued resumes its own listing.
    let resumed = ok(
        &router,
        "GetFreeTierUsage",
        &json!({"maxResults": 1, "nextToken": usage_token}),
    )
    .await;
    assert!(
        resumed["freeTierUsages"].is_array(),
        "case a token this listing issued: expected the next page, got {resumed}"
    );
    let resumed = ok(
        &router,
        "ListAccountActivities",
        &json!({"maxResults": 1, "nextToken": activities_token}),
    )
    .await;
    assert!(
        resumed["activities"].is_array(),
        "case a token this listing issued: expected the next page, got {resumed}"
    );
}

/// RULE 2, a constraint broken by a LIST's elements: the clause is stated once at the LIST
/// member — never at an indexed element — with the value that member holds (the whole list
/// the caller sent, bracketed) and with EVERY constraint the element shape declares nested,
/// whichever one the request broke.
#[tokio::test]
async fn a_list_elements_constraint_failure_is_stated_at_the_list_member() {
    let router = harness().0;

    let overlong = "x".repeat(MAX_VALUE_LENGTH + 1);
    // The rows differ along the constraint class broken (the element pattern, its length
    // maximum, its length minimum), the number and position of the failing elements, and
    // the member PATH the list is reached at — the same `Values` list nested under a
    // logical operator is reported at its own path.
    let rows: Vec<(String, Value, Vec<String>, &str)> = vec![
        (
            "one element outside the element pattern".to_string(),
            comparison("SERVICE", &["Amazon!EC2"], &["CONTAINS"]),
            vec!["Amazon!EC2".to_string()],
            "filter.dimensions.values",
        ),
        (
            "a bad element after a good one".to_string(),
            comparison("SERVICE", &["AWSLambda", "Amazon!EC2"], &["EQUALS"]),
            vec!["AWSLambda".to_string(), "Amazon!EC2".to_string()],
            "filter.dimensions.values",
        ),
        (
            "an element one character past the length maximum".to_string(),
            comparison("SERVICE", &[&overlong], &["EQUALS"]),
            vec![overlong.clone()],
            "filter.dimensions.values",
        ),
        (
            "an element below the length minimum".to_string(),
            comparison("SERVICE", &[""], &["EQUALS"]),
            vec![String::new()],
            "filter.dimensions.values",
        ),
        (
            "two bad elements, each breaking a different constraint".to_string(),
            comparison("SERVICE", &["Amazon!EC2", &overlong], &["EQUALS"]),
            vec!["Amazon!EC2".to_string(), overlong.clone()],
            "filter.dimensions.values",
        ),
        (
            "the same list nested under And".to_string(),
            json!({"And": [comparison("SERVICE", &["Amazon!EC2"], &["CONTAINS"])]}),
            vec!["Amazon!EC2".to_string()],
            "filter.and.1.member.dimensions.values",
        ),
        (
            "the same list nested under Not inside Or".to_string(),
            json!({"Or": [{"Not": comparison("SERVICE", &["Amazon!EC2"], &["CONTAINS"])}]}),
            vec!["Amazon!EC2".to_string()],
            "filter.or.1.member.not.dimensions.values",
        ),
    ];

    for (case, filter, submitted, path) in rows {
        let expected = format!(
            "1 validation error detected: Value '[{}]' at '{path}' failed to satisfy \
             constraint: {VALUES_ELEMENT_CONSTRAINTS}",
            submitted.join(", ")
        );
        let actual = refusal_message(
            &router,
            &case,
            "GetFreeTierUsage",
            &json!({"maxResults": 10, "filter": filter}),
        )
        .await;
        assert_eq!(
            actual, expected,
            "case {case}: expected {expected:?}, got {actual:?}"
        );
    }

    // The positive control, at the published bound and one inside it: a value of exactly
    // the maximum length, and one of the minimum, are served.
    for value in [
        "x".repeat(MAX_VALUE_LENGTH),
        "x".to_string(),
        "Amazon-EC2".to_string(),
    ] {
        let filter = comparison("SERVICE", &[&value], &["CONTAINS"]);
        let answered = ok(
            &router,
            "GetFreeTierUsage",
            &json!({"maxResults": 10, "filter": filter}),
        )
        .await;
        assert!(
            answered["freeTierUsages"].is_array(),
            "case the well-formed value {value:?}: expected a served page, got {answered}"
        );
    }
}

/// The same rule on ANOTHER list member of another operation, whose element shape declares
/// a different constraint class: the clause is stated at `filterActivityStatuses` with the
/// whole list as the value and the element's value set nested.
///
/// The set is compared as a SET: which values it holds is the model's, while the order they
/// are listed in is the order that model declares them, and this suite reads the model
/// through a sorted object.
#[tokio::test]
async fn a_list_of_enumerated_elements_is_stated_at_the_list_member_too() {
    let router = harness().0;

    // The rows differ along the number of elements and the position of the bad one.
    let rows: Vec<(&str, Vec<&str>)> = vec![
        ("one value outside the set", vec!["ABANDONED"]),
        (
            "a bad value after a good one",
            vec!["COMPLETED", "ABANDONED"],
        ),
        (
            "a bad value between good ones",
            vec!["COMPLETED", "ABANDONED", "EXPIRING"],
        ),
        ("two bad values", vec!["ABANDONED", "FORGOTTEN"]),
    ];

    for (case, statuses) in rows {
        let actual = refusal_message(
            &router,
            case,
            "ListAccountActivities",
            &json!({"filterActivityStatuses": statuses}),
        )
        .await;
        let opening = format!(
            "1 validation error detected: Value '[{}]' at 'filterActivityStatuses' failed to \
             satisfy constraint: Member must satisfy constraint: [Member must satisfy enum \
             value set: [",
            statuses.join(", ")
        );
        let listed = actual
            .strip_prefix(&opening)
            .and_then(|rest| rest.strip_suffix("]]"))
            .unwrap_or_default();
        assert!(
            !listed.is_empty(),
            "case {case}: expected a clause opening {opening:?}, got {actual:?}"
        );
        let mut listed: Vec<&str> = listed.split(", ").collect();
        listed.sort_unstable();
        let mut declared: Vec<&str> = ACTIVITY_STATUS_VALUES.to_vec();
        declared.sort_unstable();
        assert_eq!(
            listed, declared,
            "case {case}: expected the value set the model declares, {declared:?}, got \
             {listed:?} in {actual:?}"
        );
    }

    // The positive control: every value the set declares is served.
    for status in ACTIVITY_STATUS_VALUES {
        let answered = ok(
            &router,
            "ListAccountActivities",
            &json!({"filterActivityStatuses": [status]}),
        )
        .await;
        assert!(
            answered["activities"].is_array(),
            "case the declared status {status}: expected a served page, got {answered}"
        );
    }
}

/// RULE 2 on a member that is NOT a list element: the clause states the value as
/// submitted, the member's dotted path and the one requirement it failed — a `@pattern`
/// without the anchors the model writes the whole-value match with, and a COLLECTION's own
/// `@length` with no value at all, because a list has no scalar rendering to quote.
#[tokio::test]
async fn a_members_own_constraint_is_stated_with_its_value_path_and_requirement() {
    let router = harness().0;

    let overlong_id = "0".repeat(33);
    // (case, operation, body, the message stated)
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a @pattern on a scalar member",
            "GetAccountActivity",
            json!({"activityId": "0000000000000000000000000000000-"}),
            "1 validation error detected: Value '0000000000000000000000000000000-' at \
             'activityId' failed to satisfy constraint: Member must satisfy regular \
             expression pattern: [a-zA-Z0-9]+"
                .to_string(),
        ),
        (
            "a @length maximum on a scalar member",
            "GetAccountActivity",
            json!({"activityId": overlong_id}),
            format!(
                "1 validation error detected: Value '{overlong_id}' at 'activityId' failed to \
                 satisfy constraint: Member must have length less than or equal to 32"
            ),
        ),
        (
            "a @length minimum on a scalar member",
            "GetAccountActivity",
            json!({"activityId": "short"}),
            "1 validation error detected: Value 'short' at 'activityId' failed to satisfy \
             constraint: Member must have length greater than or equal to 32"
                .to_string(),
        ),
        (
            "a @range minimum",
            "GetFreeTierUsage",
            json!({"maxResults": 0}),
            "1 validation error detected: Value '0' at 'maxResults' failed to satisfy \
             constraint: Member must have value greater than or equal to 1"
                .to_string(),
        ),
        (
            "a @range maximum",
            "ListAccountActivities",
            json!({"maxResults": 5000}),
            "1 validation error detected: Value '5000' at 'maxResults' failed to satisfy \
             constraint: Member must have value less than or equal to 1000"
                .to_string(),
        ),
        (
            "an absent @required member",
            "UpgradeAccountPlan",
            json!({}),
            "1 validation error detected: Value null at 'accountPlanType' failed to satisfy \
             constraint: Member must not be null"
                .to_string(),
        ),
        (
            "a value outside an enumerated member",
            "UpgradeAccountPlan",
            json!({"accountPlanType": "GOLD"}),
            format!(
                "1 validation error detected: Value 'GOLD' at 'accountPlanType' failed to \
                 satisfy constraint: Member must satisfy enum value set: [{}]",
                ACCOUNT_PLAN_TYPE_VALUE_SET.join(", ")
            ),
        ),
        (
            "a LIST's own @length, stated with no value",
            "GetFreeTierUsage",
            json!({"filter": {"Dimensions":
                {"Key": "SERVICE", "Values": [], "MatchOptions": ["EQUALS"]}}}),
            "1 validation error detected: Value at 'filter.dimensions.values' failed to \
             satisfy constraint: Member must have length greater than or equal to 1"
                .to_string(),
        ),
    ];

    for (case, operation, body, expected) in rows {
        let actual = refusal_message(&router, case, operation, &body).await;
        assert_eq!(
            actual, expected,
            "case {case}: expected {expected:?}, got {actual:?}"
        );
    }
}

/// The fewest values one comparison's `Values` list may hold, from the `@length` the model
/// declares on the list shape that member targets
/// (`smithy_query(query="shape",shape="Values")`: `"length": {"min": 1}`, carried on
/// `DimensionValues$Values`).
const MIN_VALUES_LENGTH: usize = 1;

/// Where one comparison can sit inside a `filter`, and the dotted path the walk reports
/// that comparison's `Values` member at from there.
///
/// A filter is a tree, so one member of it has as many paths as there are places a
/// comparison can sit, and the clause names the one the value really arrived at — the
/// paths [`positions`] drives every condition of this operation over, each continued to
/// the list member.
fn values_member_paths(offending: &Value) -> Vec<(&'static str, Value, &'static str)> {
    vec![
        (
            "at the root",
            offending.clone(),
            "filter.dimensions.values",
        ),
        (
            "inside And",
            json!({"And": [offending.clone()]}),
            "filter.and.1.member.dimensions.values",
        ),
        (
            "inside Or, after a well-formed branch",
            json!({"Or": [one_root(), offending.clone()]}),
            "filter.or.2.member.dimensions.values",
        ),
        (
            "inside Not",
            json!({"Not": offending.clone()}),
            "filter.not.dimensions.values",
        ),
        (
            "two levels down, inside Or inside And",
            json!({"And": [{"Or": [offending.clone()]}]}),
            "filter.and.1.member.or.1.member.dimensions.values",
        ),
    ]
}

/// RULE 2 for the `@length` a LIST member's own target declares: a comparison whose
/// `Values` holds nothing breaks [`MIN_VALUES_LENGTH`], a constraint the MODEL declares,
/// so it is refused in front of the handler by the boundary walk's own clause — the member
/// path the comparison was reached at, the requirement in the framework's words, and no
/// value quoted (rule 5) — and never by a sentence this operation words for itself in the
/// envelope of rule 1. One modelled requirement has one rendering in this service.
///
/// The rows differ along the dimension the comparison names (every value the model's
/// `Dimension` enum declares), along the position the comparison occupies in the
/// expression tree (the root and four nested places, a different member path each) and
/// along what the comparison would have compared BY — including option sets this
/// operation's own checks refuse, which the walk's refusal of the list precedes. The
/// positive control is the list at its published bound: one value, the fewest it may hold,
/// which is served.
#[tokio::test]
async fn an_empty_values_list_is_refused_by_the_clause_for_its_modelled_length() {
    let router = harness().0;

    // The clause for the list's own length, as rules 1, 2 and 5 state it.
    let stated_at = |path: &str| {
        format!(
            "1 validation error detected: Value at '{path}' failed to satisfy constraint: \
             Member must have length greater than or equal to {MIN_VALUES_LENGTH}"
        )
    };

    // How the envelope this service's OWN validation layer states a handler's condition in
    // opens, read off that layer rather than restated here.
    let own_envelope = stated_validation("probe");
    let own_envelope_opens = own_envelope
        .split_once("probe")
        .expect("the service's own envelope wraps the sentence it is handed")
        .0
        .to_string();

    // Every dimension the model declares, with the empty comparison at the root: which
    // dimension was named is no part of the requirement broken.
    for key in DIMENSION_VALUES {
        let case = format!("{key} compared against no value");
        let actual = refusal_message(
            &router,
            &case,
            "GetFreeTierUsage",
            &usage_request(comparison(key, &[], &[EQUALITY_OPTION])),
        )
        .await;
        let expected = stated_at("filter.dimensions.values");
        assert_eq!(
            actual, expected,
            "case {case}: expected {expected:?}, got {actual:?}"
        );
    }

    // Every position the comparison can occupy, each stated at its own member path.
    let offending = comparison("SERVICE", &[], &[EQUALITY_OPTION]);
    for (place, filter, path) in values_member_paths(&offending) {
        let case = format!("an empty Values {place}");
        let actual =
            refusal_message(&router, &case, "GetFreeTierUsage", &usage_request(filter)).await;
        let expected = stated_at(path);
        assert_eq!(
            actual, expected,
            "case {case}: expected {expected:?}, got {actual:?}"
        );
        assert!(
            !actual.contains(&own_envelope_opens),
            "case {case}: expected the boundary's clause unwrapped, but it carries this \
             service's own envelope opening {own_envelope_opens:?}: {actual:?}"
        );
    }

    // What the comparison would have compared BY: every option the model declares, none at
    // all, and several — the last two are counts this operation refuses for itself, and the
    // list's own modelled length is refused before either is reached.
    let mut option_sets: Vec<(String, Vec<&str>)> = MATCH_OPTION_VALUES
        .iter()
        .map(|option| (format!("compared by {option}"), vec![*option]))
        .collect();
    option_sets.push(("compared by no option".to_string(), Vec::new()));
    option_sets.push((
        "compared by two options".to_string(),
        vec![EQUALITY_OPTION, MAGNITUDE_OPTION],
    ));
    for (case, options) in option_sets {
        let case = format!("an empty Values {case}");
        let actual = refusal_message(
            &router,
            &case,
            "GetFreeTierUsage",
            &usage_request(comparison(NUMERIC_DIMENSION, &[], &options)),
        )
        .await;
        let expected = stated_at("filter.dimensions.values");
        assert_eq!(
            actual, expected,
            "case {case}: expected {expected:?}, got {actual:?}"
        );
    }

    // The positive control, at the published bound: the fewest values the list may hold is
    // served, for every dimension, compared by an option its values are comparable by.
    for key in DIMENSION_VALUES {
        let numeric = *key == NUMERIC_DIMENSION;
        let value = if numeric { "0" } else { "us-east-1" };
        let values = vec![value; MIN_VALUES_LENGTH];
        let answered = ok(
            &router,
            "GetFreeTierUsage",
            &usage_request(comparison(key, &values, &[EQUALITY_OPTION])),
        )
        .await;
        assert!(
            answered["freeTierUsages"].is_array(),
            "case {key} compared against {MIN_VALUES_LENGTH} value(s): expected a served \
             page, got {answered}"
        );
    }
}

/// The one `Dimension` whose value on a usage record is a number, so it is the one
/// compared by magnitude (`smithy_query(query="shape",shape="Dimension")` declares the
/// seven dimensions; `UsageRecord::dimension_value` answers which kind each takes).
const NUMERIC_DIMENSION: &str = "USAGE_PERCENTAGE";

/// The `MatchOption` that compares magnitudes rather than text
/// (`smithy_query(query="shape",shape="MatchOption")`).
const MAGNITUDE_OPTION: &str = "GREATER_THAN_OR_EQUAL";

/// The option a value of either kind is compared for equality by.
const EQUALITY_OPTION: &str = "EQUALS";

/// How the request spells the filter and the members of one comparison, as the model
/// declares them: a sentence this service's own validation layer states names none of
/// them, because where in the request a value arrived is no part of the condition the
/// sentence reports (the clause that DOES name a member path is the boundary walk's,
/// asserted by RULE 2 above).
const MEMBER_NAMES: [&str; 8] = [
    "filter",
    "Dimensions",
    "MatchOptions",
    "Values",
    "Key",
    "Or",
    "And",
    "Not",
];

/// The places one offending expression can sit in a `filter`: every condition below is
/// checked at every level of the tree, so each row is driven at each of them.
fn positions(offending: &Value) -> Vec<(&'static str, Value)> {
    vec![
        ("at the root", offending.clone()),
        ("inside And", json!({"And": [offending.clone()]})),
        (
            "inside Or, after a well-formed branch",
            json!({"Or": [one_root(), offending.clone()]}),
        ),
        ("inside Not", json!({"Not": offending.clone()})),
        (
            "two levels down, inside Or inside And",
            json!({"And": [{"Or": [offending.clone()]}]}),
        ),
    ]
}

/// One condition `GetFreeTierUsage` refuses for ITSELF, with the sentence a client reads
/// and the offending requests that reach it.
struct SelfWordedRefusal {
    /// What the condition is.
    case: &'static str,
    /// The whole `message`, the envelope included.
    expected: &'static str,
    /// One offending request each: its case, the request body, and the strings THIS
    /// request contributes that must not appear in what the client reads.
    rows: Vec<(String, Value, Vec<String>)>,
}

/// One `Dimensions` comparison as a request body.
fn usage_request(filter: Value) -> Value {
    json!({"maxResults": 10, "filter": filter})
}

/// Every condition this operation's own checks refuse on a well-modelled `filter`, each
/// over a table of offending requests.
///
/// Reachability: every value below satisfies the model, so the framework's constraint
/// walk passes the request to the handler — `Value` is 1..20 characters matching
/// `^[ a-zA-Z0-9\-\:\.\_\/\,\$\(\)]*$`, `Dimension` and `MatchOption` are the enums the
/// model declares, and `Expressions` declares no length of its own
/// (`smithy_query(query="shape",shape="DimensionValues,Values,Expression")`). The two
/// conditions the model DOES declare a constraint for — an empty `Values` list and a
/// value outside either enum — are refused in front of the handler and are asserted by
/// RULE 2 above instead.
fn self_worded_refusals() -> Vec<SelfWordedRefusal> {
    let text_dimensions: Vec<&str> = DIMENSION_VALUES
        .iter()
        .copied()
        .filter(|key| *key != NUMERIC_DIMENSION)
        .collect();
    let text_options: Vec<&str> = MATCH_OPTION_VALUES
        .iter()
        .copied()
        .filter(|option| *option != EQUALITY_OPTION && *option != MAGNITUDE_OPTION)
        .collect();
    assert!(
        text_dimensions.len() > 1 && !text_options.is_empty(),
        "case the model's own sets: expected several text dimensions and at least one \
         text-only option, got {text_dimensions:?} and {text_options:?}"
    );

    // The magnitude option asked of a dimension whose values are text. The sentence
    // names that option because every request breaking this condition submitted exactly
    // it — that is what the condition IS — while the dimension and the value the rows
    // vary are the request's, so neither appears.
    let mut magnitude_on_text = Vec::new();
    for key in &text_dimensions {
        for value in ["us-east-1", "AWSLambda"] {
            let offending = comparison(key, &[value], &[MAGNITUDE_OPTION]);
            for (place, filter) in positions(&offending) {
                magnitude_on_text.push((
                    format!("{key} against {value:?} {place}"),
                    usage_request(filter),
                    vec![(*key).to_string(), value.to_string()],
                ));
            }
        }
    }

    // A dimension whose values are numbers compared under an option that compares text.
    // The sentence names the two options the rule ADMITS; which of the text options was
    // asked is the input.
    let mut text_option_on_numbers = Vec::new();
    for option in &text_options {
        for values in [vec!["0"], vec!["50"], vec!["0", "100"]] {
            let offending = comparison(NUMERIC_DIMENSION, &values, &[option]);
            for (place, filter) in positions(&offending) {
                text_option_on_numbers.push((
                    format!("{NUMERIC_DIMENSION} {option} {values:?} {place}"),
                    usage_request(filter),
                    std::iter::once((*option).to_string())
                        .chain(values.iter().map(|value| (*value).to_string()))
                        .chain(std::iter::once(NUMERIC_DIMENSION.to_string()))
                        .collect(),
                ));
            }
        }
    }

    // A value that names no magnitude, on the dimension that compares magnitudes: the
    // rows differ along which value cannot be read, how it is spelled, how many values
    // sit beside it and which option compares them.
    let mut unreadable_magnitude = Vec::new();
    for values in [
        vec!["half"],
        vec!["1,5"],
        vec!["0x32"],
        vec![" "],
        vec!["NaN"],
        vec!["1e400"],
        vec!["fifty", "50"],
        vec!["0", "25", "nearly all"],
    ] {
        for option in [EQUALITY_OPTION, MAGNITUDE_OPTION] {
            let offending = comparison(NUMERIC_DIMENSION, &values, &[option]);
            for (place, filter) in positions(&offending) {
                unreadable_magnitude.push((
                    format!("{NUMERIC_DIMENSION} {option} {values:?} {place}"),
                    usage_request(filter),
                    values
                        .iter()
                        .map(|value| (*value).to_string())
                        .chain(std::iter::once(NUMERIC_DIMENSION.to_string()))
                        .collect(),
                ));
            }
        }
    }

    // A logical operator that lists no expression at all, which states no condition:
    // the rows differ along which operator holds the empty list and where it sits.
    let mut empty_operator = Vec::new();
    for (case, filter) in [
        ("Or at the root", json!({"Or": []})),
        ("And at the root", json!({"And": []})),
        ("Or inside And", json!({"And": [{"Or": []}]})),
        ("And inside Not", json!({"Not": {"And": []}})),
        (
            "And after a well-formed branch of Or",
            json!({"Or": [one_root(), {"And": []}]}),
        ),
        (
            "Or after a well-formed branch of And",
            json!({"And": [one_root(), {"Or": []}]}),
        ),
    ] {
        empty_operator.push((case.to_string(), usage_request(filter), Vec::new()));
    }

    vec![
        SelfWordedRefusal {
            case: "the magnitude option on a dimension whose values are text",
            expected: "[Message = GREATER_THAN_OR_EQUAL applies only to a dimension whose \
                       values are numbers]",
            rows: magnitude_on_text,
        },
        SelfWordedRefusal {
            case: "a text option on the dimension whose values are numbers",
            expected: "[Message = A dimension whose values are numbers must be compared with \
                       EQUALS or GREATER_THAN_OR_EQUAL]",
            rows: text_option_on_numbers,
        },
        SelfWordedRefusal {
            case: "a value naming no number where the dimension's values are numbers",
            expected: "[Message = Every value compared against a dimension whose values are \
                       numbers must be a number]",
            rows: unreadable_magnitude,
        },
        SelfWordedRefusal {
            case: "a logical operator listing no expression",
            expected: "[Message = A logical operator must list at least one expression]",
            rows: empty_operator,
        },
    ]
}

/// RULE 1 over EVERY condition this operation refuses for itself, not only the two whose
/// sentences were already pinned: each is stated as ONE fixed sentence in this service's
/// own validation envelope, identical for every request that breaks it, and carrying
/// nothing of that request — not the dimension, option or value submitted, and not the
/// member path the value arrived at.
#[tokio::test]
async fn every_condition_this_operation_refuses_itself_states_one_fixed_sentence() {
    let router = harness().0;

    for condition in self_worded_refusals() {
        let mut stated: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        assert!(
            condition.rows.len() > 3,
            "case {}: the table must span the condition, got {} rows",
            condition.case,
            condition.rows.len()
        );
        for (row, body, borrowed) in &condition.rows {
            let case = format!("{} \u{2014} {row}", condition.case);
            let actual = refusal_message(&router, &case, "GetFreeTierUsage", body).await;
            assert_eq!(
                actual, condition.expected,
                "case {case}: expected {:?}, got {actual:?}",
                condition.expected
            );
            for token in borrowed
                .iter()
                .map(String::as_str)
                .chain(MEMBER_NAMES.iter().copied())
            {
                // A value that is whitespace alone contributes no token to look for.
                if token.trim().is_empty() {
                    continue;
                }
                assert!(
                    !actual.contains(token),
                    "case {case}: expected a sentence carrying nothing of the request, but it \
                     names {token:?}: {actual:?}"
                );
            }
            stated.insert(actual);
        }
        let stated: Vec<String> = stated.into_iter().collect();
        assert_eq!(
            stated.len(),
            1,
            "case {}: expected one sentence for the whole condition, got {stated:?}",
            condition.case
        );
    }

    // The positive controls: the well-formed neighbour of each condition is served, so a
    // passing row above cannot mean "every filter is refused".
    for (case, filter) in [
        (
            "a dimension whose values are text, compared for equality",
            comparison("SERVICE", &["AWSLambda"], &[EQUALITY_OPTION]),
        ),
        (
            "a dimension whose values are text, compared by a text option",
            comparison("REGION", &["us-east"], &["STARTS_WITH"]),
        ),
        (
            "the numeric dimension compared for equality against a number",
            comparison(NUMERIC_DIMENSION, &["0"], &[EQUALITY_OPTION]),
        ),
        (
            "the numeric dimension compared by magnitude against a number",
            comparison(NUMERIC_DIMENSION, &["50"], &[MAGNITUDE_OPTION]),
        ),
        (
            "a logical operator listing one expression",
            json!({"And": [one_root()]}),
        ),
    ] {
        let answered = ok(&router, "GetFreeTierUsage", &usage_request(filter)).await;
        assert!(
            answered["freeTierUsages"].is_array(),
            "case {case}: expected a served page, got {answered}"
        );
    }
}

/// A filter nesting `levels` logical operators above one well-formed comparison. `shape`
/// says what each level is: `Not` over the expression, `And`/`Or` over a list holding it,
/// and anything else alternates the two, because the rule is about the DEPTH and not
/// about which operator sits at which level.
fn nested(levels: usize, shape: &str) -> Value {
    let mut filter = one_root();
    for level in 0..levels {
        filter = match (shape, level % 2 == 0) {
            ("Not", _) => json!({"Not": filter}),
            ("And", _) => json!({"And": [filter]}),
            ("Or", _) => json!({"Or": [filter]}),
            (_, true) => json!({"And": [filter]}),
            (_, false) => json!({"Not": filter}),
        };
    }
    filter
}

/// RULE 1 at the nesting bound this service enforces on a `filter`: an expression that
/// nests past it is refused with ONE sentence, whatever operators nested it and however
/// far past the bound it went — and the bound that sentence states is the bound the
/// service really enforces, which is the one number in it and the reason it states a
/// number at all (a bound a caller can read nowhere else, exactly as a clause for a
/// bound this service enforces on top of the model's states its ceiling).
#[tokio::test]
async fn an_expression_nesting_past_the_depth_bound_states_one_sentence() {
    let router = harness().0;
    let shapes = ["Not", "And", "Or", "alternating"];

    // Where the bound sits, FOUND by asking rather than written down, so the sentence is
    // checked against the depth the service really evaluates: the shallowest nesting it
    // refuses.
    let mut threshold = None;
    for levels in 1..=32 {
        let (status, _) = call(
            &router,
            "GetFreeTierUsage",
            &usage_request(nested(levels, "Not")),
        )
        .await;
        if status != 200 {
            threshold = Some(levels);
            break;
        }
    }
    let threshold = threshold.expect(
        "case the nesting bound: an expression nesting 32 levels must be refused, or this \
         service evaluates expressions without a bound",
    );
    assert!(
        threshold > 1,
        "case the nesting bound: a filter nesting one operator must be served, got a refusal \
         at {threshold} levels"
    );
    let expected = format!(
        "[Message = An expression must not nest more than {} levels]",
        threshold - 1
    );

    for shape in shapes {
        // Just past the bound, further past it, and far past it.
        for levels in [threshold, threshold + 1, threshold + 3, threshold + 6] {
            let case = format!("{levels} levels of {shape}");
            let actual = refusal_message(
                &router,
                &case,
                "GetFreeTierUsage",
                &usage_request(nested(levels, shape)),
            )
            .await;
            assert_eq!(
                actual, expected,
                "case {case}: expected {expected:?}, got {actual:?}"
            );
            // The depth SUBMITTED is the input; only the bound is part of the rule.
            let submitted = levels.to_string();
            assert!(
                !actual.contains(&submitted),
                "case {case}: expected a sentence carrying nothing of the request, but it \
                 names the depth submitted ({submitted}): {actual:?}"
            );
            for name in MEMBER_NAMES {
                assert!(
                    !actual.contains(name),
                    "case {case}: expected a sentence naming no member of the request, but it \
                     names {name:?}: {actual:?}"
                );
            }
        }

        // The positive control, at the bound the sentence states: an expression nesting
        // exactly that many levels is served, for every operator the rows nest with.
        let case = format!("{} levels of {shape}", threshold - 1);
        let answered = ok(
            &router,
            "GetFreeTierUsage",
            &usage_request(nested(threshold - 1, shape)),
        )
        .await;
        assert!(
            answered["freeTierUsages"].is_array(),
            "case {case}: expected a served page at the bound the refusal states, got {answered}"
        );
    }
}

/// RULE 1 on the condition another operation of this service refuses for itself and
/// decides from STATE rather than from the request: moving an account back onto the
/// one-off free plan whose window it no longer holds. One fixed sentence, the same for
/// every account state the condition holds for — so the plan the account holds and the
/// status that plan is in, which the rule does not distinguish between, are no part of
/// what a client branches on.
#[tokio::test]
async fn the_closed_free_window_refusal_states_one_sentence() {
    let expected = "[Message = The FREE plan is a one-off window this account no longer holds]";
    let day: i64 = 86_400;

    // The stored states the window is closed in: an account that left the free plan for
    // the paid one, and one whose window the clock has carried past its own instant.
    let rows: [(&str, &str, Option<i64>); 5] = [
        ("an account on the paid plan", PLAN_TYPE_PAID, None),
        (
            "an account on the paid plan carrying an instant of its own",
            PLAN_TYPE_PAID,
            Some(day),
        ),
        (
            "a free plan one second past its instant",
            PLAN_TYPE_FREE,
            Some(-1),
        ),
        (
            "a free plan expiring at this very instant",
            PLAN_TYPE_FREE,
            Some(0),
        ),
        (
            "a free plan years past its instant",
            PLAN_TYPE_FREE,
            Some(-3_650 * day),
        ),
    ];

    let mut stated: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (case, stored_type, offset) in rows {
        let (router, engine) = harness();
        {
            let state = engine.state::<ComAmazonawsFreetierAwsfreetierserviceState>();
            let mut store = state.lock();
            let now = DateTime::from(std::time::SystemTime::now()).secs();
            let plan = store.plan_mut(engine::emulator_account_id());
            plan.plan_type = stored_type.to_string();
            plan.plan_status = PLAN_STATUS_ACTIVE.to_string();
            plan.expiration_date = offset.map(|offset| DateTime::from_secs(now + offset));
        }

        let actual = refusal_message(
            &router,
            case,
            "UpgradeAccountPlan",
            &json!({"accountPlanType": PLAN_TYPE_FREE}),
        )
        .await;
        assert_eq!(
            actual, expected,
            "case {case}: expected {expected:?}, got {actual:?}"
        );
        // Neither the account's stored plan nor its status nor the member the plan was
        // asked at belongs in the sentence. That the sentence does not echo the plan
        // asked FOR is what the rows above show: every stored state reads alike.
        for token in [PLAN_TYPE_PAID, "accountPlanType", PLAN_STATUS_ACTIVE, "EXPIRED"] {
            assert!(
                !actual.contains(token),
                "case {case}: expected a sentence carrying nothing of the request or of the \
                 stored plan, but it names {token:?}: {actual:?}"
            );
        }
        stated.insert(actual);
    }

    let stated: Vec<String> = stated.into_iter().collect();
    assert_eq!(
        stated,
        vec![expected.to_string()],
        "case the whole table of closed windows: expected the one sentence {expected:?}, got \
         {stated:?}"
    );

    // The positive control: an account whose window IS open is moved onto the free plan.
    let (router, engine) = harness();
    {
        let state = engine.state::<ComAmazonawsFreetierAwsfreetierserviceState>();
        let mut store = state.lock();
        let now = DateTime::from(std::time::SystemTime::now()).secs();
        let plan = store.plan_mut(engine::emulator_account_id());
        plan.plan_type = PLAN_TYPE_FREE.to_string();
        plan.plan_status = PLAN_STATUS_ACTIVE.to_string();
        plan.expiration_date = Some(DateTime::from_secs(now + day));
    }
    let answered = ok(
        &router,
        "UpgradeAccountPlan",
        &json!({"accountPlanType": PLAN_TYPE_FREE}),
    )
    .await;
    assert_eq!(
        answered["accountPlanType"].as_str().unwrap_or_default(),
        PLAN_TYPE_FREE,
        "case an account whose window is open: expected the plan asked for, got {answered}"
    );
}

/// How the account's one-off free window came to be closed — the two ways a CLIENT can
/// close it, so a row reaches the refusal through this service's own operations rather
/// than through a store a test wrote.
enum WindowClosedBy {
    /// The account left the free plan for the paid one, after asking for the free plan
    /// `free_calls_first` times while its window was still open.
    LeavingForThePaidPlan { free_calls_first: usize },
    /// The clock carried the free window `seconds` past the instant the plan itself
    /// names.
    TheWindowElapsing { seconds: i64 },
}

/// Mount the service and close the account's one-off free window the way `how` says,
/// driving every plan write through `UpgradeAccountPlan` itself. Reports the router and
/// the plan the store then holds, as `GetAccountPlanState` reports it.
async fn window_closed(case: &str, how: &WindowClosedBy) -> (MultiServiceRouter, Value) {
    let (router, engine) = harness();
    let free = json!({"accountPlanType": PLAN_TYPE_FREE});

    match *how {
        WindowClosedBy::LeavingForThePaidPlan { free_calls_first } => {
            // The paid plan's own precondition is not what these rows are about (its
            // wording is pinned in `paid_plan_vetting.rs`), so the account carries a
            // vetted payment instrument and the move onto that plan is served.
            engine
                .state::<ComAmazonawsFreetierAwsfreetierserviceState>()
                .lock()
                .vet_payment_instrument(engine::emulator_account_id());
            for attempt in 1..=free_calls_first {
                let inside = ok(&router, "UpgradeAccountPlan", &free).await;
                assert_eq!(
                    text(&inside, "accountPlanType"),
                    PLAN_TYPE_FREE,
                    "case {case}: call {attempt} inside the open window must be served the \
                     free plan, got {inside}"
                );
            }
            let paid = ok(
                &router,
                "UpgradeAccountPlan",
                &json!({"accountPlanType": PLAN_TYPE_PAID}),
            )
            .await;
            assert_eq!(
                text(&paid, "accountPlanType"),
                PLAN_TYPE_PAID,
                "case {case}: the account must reach the paid plan over the wire, got {paid}"
            );
        }
        WindowClosedBy::TheWindowElapsing { seconds } => {
            let established = ok(&router, "UpgradeAccountPlan", &free).await;
            assert_eq!(
                text(&established, "accountPlanType"),
                PLAN_TYPE_FREE,
                "case {case}: the window has to be open before it can elapse, got \
                 {established}"
            );
            // What the clock does to a window that elapses: the instant the plan names
            // is now in the past.
            let state = engine.state::<ComAmazonawsFreetierAwsfreetierserviceState>();
            let mut store = state.lock();
            let now = DateTime::from(std::time::SystemTime::now()).secs();
            store.plan_mut(engine::emulator_account_id()).expiration_date =
                Some(DateTime::from_secs(now - seconds));
        }
    }

    let plan = ok(&router, "GetAccountPlanState", &json!({})).await;
    (router, plan)
}

/// RULE 1 on the same handler-checked condition, reached the way a CLIENT reaches it:
/// the one-off free window closed by this service's own operations and by the clock
/// rather than by a store a test wrote. However the window came to be closed — the
/// account left the free plan for the paid one, or the window's own instant passed — and
/// however often the refused call is repeated, the refusal states ONE sentence for the
/// whole condition, so the plan the store holds and the status it is in, which the rule
/// does not distinguish between, are no part of what a client branches on.
///
/// The rows differ along what the rule generalises over: which of the two ways closed
/// the window, how many served calls preceded it, and how far past its instant the
/// window is.
#[tokio::test]
async fn the_closed_free_window_reads_alike_however_the_window_was_closed() {
    const DAY: i64 = 86_400;
    // The sentence the handler states for this whole condition, in the envelope this
    // service states a handler-checked condition in (`state::stated_validation`).
    const FREE_WINDOW_CLOSED: &str = "The FREE plan is a one-off window this account no \
                                      longer holds";
    let expected = stated_validation(FREE_WINDOW_CLOSED);
    let request = json!({"accountPlanType": PLAN_TYPE_FREE});

    let rows: [(&str, WindowClosedBy); 5] = [
        (
            "an account that moved straight onto the paid plan",
            WindowClosedBy::LeavingForThePaidPlan {
                free_calls_first: 0,
            },
        ),
        (
            "an account that asked for its open free window three times, then left it",
            WindowClosedBy::LeavingForThePaidPlan {
                free_calls_first: 3,
            },
        ),
        (
            "a free window one second past its instant",
            WindowClosedBy::TheWindowElapsing { seconds: 1 },
        ),
        (
            "a free window a day past its instant",
            WindowClosedBy::TheWindowElapsing { seconds: DAY },
        ),
        (
            "a free window a decade past its instant",
            WindowClosedBy::TheWindowElapsing {
                seconds: 3_650 * DAY,
            },
        ),
    ];

    let mut stated: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut stored: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (case, how) in &rows {
        let (router, plan) = window_closed(case, how).await;
        stored.insert(format!(
            "{}/{}",
            text(&plan, "accountPlanType"),
            text(&plan, "accountPlanStatus")
        ));

        // Repeated, because the condition is the same condition every time it is
        // reached: a refusal that reworded itself on a retry is the same defect as one
        // that reworded itself per stored state.
        for attempt in 1..=3 {
            let actual = refusal_message(&router, case, "UpgradeAccountPlan", &request).await;
            assert_eq!(
                actual, expected,
                "case {case}, attempt {attempt}: expected {expected:?}, got {actual:?}"
            );
            // Neither the plan the store holds, nor the status it is in, nor the member
            // the plan was asked at, nor the account asking belongs in the sentence.
            for token in [
                PLAN_TYPE_PAID,
                PLAN_STATUS_ACTIVE,
                PLAN_STATUS_EXPIRED,
                "accountPlanType",
                engine::emulator_account_id(),
            ] {
                assert!(
                    !actual.contains(token),
                    "case {case}, attempt {attempt}: expected a sentence carrying nothing of \
                     the request or of the stored plan, but it names {token:?}: {actual:?}"
                );
            }
            stated.insert(actual);
        }
    }

    let stated: Vec<String> = stated.into_iter().collect();
    assert_eq!(
        stated,
        vec![expected.clone()],
        "case the whole table of closed windows: expected the one sentence {expected:?}, got \
         {stated:?}"
    );
    // That the rows really did reach the condition both ways: one half of it is an
    // account on the paid plan, the other a free plan the clock has expired, and the one
    // sentence above was stated for both.
    let reached: std::collections::BTreeSet<String> = [
        format!("{PLAN_TYPE_PAID}/{PLAN_STATUS_ACTIVE}"),
        format!("{PLAN_TYPE_FREE}/{PLAN_STATUS_EXPIRED}"),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        stored, reached,
        "case the whole table of closed windows: expected both ways of closing the window to \
         be reached over the wire ({reached:?}), got {stored:?}"
    );

    // The positive control, and the contrast: on an account whose window is still open
    // the free plan is served, and the handler's OTHER self-worded refusal — the paid
    // plan's unvetted payment instrument — answers its own fixed text, outside the
    // envelope above. Two conditions, two fixed sentences, neither varying with the
    // store.
    let (router, _engine) = harness();
    let served = ok(&router, "UpgradeAccountPlan", &request).await;
    assert_eq!(
        text(&served, "accountPlanType"),
        PLAN_TYPE_FREE,
        "case an account whose window is open: expected the plan asked for, got {served}"
    );
    let vetting = refusal_message(
        &router,
        "an account with no vetted payment instrument",
        "UpgradeAccountPlan",
        &json!({"accountPlanType": PLAN_TYPE_PAID}),
    )
    .await;
    assert_eq!(
        vetting, PAYMENT_INSTRUMENT_VET_FAILURE,
        "case an account with no vetted payment instrument: expected \
         {PAYMENT_INSTRUMENT_VET_FAILURE:?}, got {vetting:?}"
    );
    assert_ne!(
        vetting, expected,
        "case the two self-worded refusals of this operation: two conditions must not read \
         alike, got {vetting:?} for both"
    );
}

/// The member of `GetAccountActivityRequest` whose modelled constraints that operation
/// re-checks for itself, spelled as the request spells it
/// (`smithy_query(query="operation",operation="GetAccountActivity")`: `activityId`, a
/// required `ActivityId`).
const ACTIVITY_ID_MEMBER: &str = "activityId";

/// Request metadata a handler called directly is handed: the same signed `POST /` an SDK
/// sends this awsJson service, without the body the handler is given as a built input.
fn request_parts() -> http::request::Parts {
    let (parts, ()) = http::Request::builder()
        .method("POST")
        .uri("https://freetier.us-east-1.amazonaws.com/")
        .header("x-amz-target", "AWSFreeTierService.GetAccountActivity")
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEMULATOR/20260101/us-east-1/freetier/aws4_request, \
             SignedHeaders=host;x-amz-target, Signature=0000",
        )
        .body(())
        .expect("the request builds")
        .into_parts();
    parts
}

/// One activity read as the HANDLER answers it, called with a typed input so the refusal
/// the handler itself raises is observable — the boundary refuses such a request in FRONT
/// of `handle`, so this is the only place that refusal can be read.
async fn read_activity(
    engine: &Arc<engine::InMemoryEngine>,
    ctx: &OperationContext<'_>,
    activity_id: &str,
    language_code: Option<&str>,
) -> Result<
    service_com_amazonaws_freetier_awsfreetierservice::ops::types::GetAccountActivityOutput,
    Scaffolded<GetAccountActivityErrorModeled>,
> {
    GetAccountActivity::new(Arc::clone(engine))
        .handle(
            GetAccountActivityInput {
                activity_id: activity_id.to_string(),
                language_code: language_code.map(str::to_string),
            },
            ctx,
        )
        .await
}

/// RULE 2 where a HANDLER re-checks the constraint: the message it refuses with is the one
/// the boundary's own refusal of the same request carries — the same envelope, the same
/// clause, the same value echo — and it is never wrapped in the envelope rule 1's
/// conditions are stated in.
///
/// Asserted on BOTH legs of each row: the wire leg observes the boundary's refusal (the
/// constraint walk runs in front of `handle`), the typed leg the handler's own, and the
/// rule is that the two read alike. A handler that stated a sentence of its own would pass
/// every wire assertion in this file and still answer a second, drifting wording to
/// anything that reached it.
///
/// The rows differ along HOW the value misses the modelled `ActivityId`
/// (`smithy_query(query="shape",shape="ActivityId")`: `@length(32, 32)`,
/// `@pattern(^[a-zA-Z0-9]+$)`): the length on either side, far past the length, the
/// character class at and inside the length, a non-ASCII character, the empty string, and
/// one value breaking the length and the class at once — and along what else the request
/// carried, so the clause cannot depend on the rest of it. The positive controls are an id
/// the catalog holds, which is served, and a well-formed id it does not, which is a
/// not-found and not a validation refusal.
#[tokio::test]
async fn a_handlers_recheck_of_a_modelled_constraint_states_the_boundarys_message() {
    let (router, engine) = harness();
    let service = EmulatedService::new(Arc::clone(&engine));
    let parts = request_parts();
    let ctx = OperationContext::new(
        &parts,
        service.definition().identity(),
        EmbeddedEmulator::from_router(router.clone()),
    );

    // How the envelope this service's OWN validation layer states a condition in opens,
    // read off that layer rather than restated here. A clause the boundary's writer wrote
    // is never wrapped in it.
    let own_envelope = stated_validation("probe");
    let own_envelope_opens = own_envelope
        .split_once("probe")
        .expect("the service's own envelope wraps the sentence it is handed")
        .0
        .to_string();
    assert!(
        !own_envelope_opens.is_empty(),
        "case the service's own envelope: expected an opening before the sentence, got \
         {own_envelope:?}"
    );

    let held: Vec<String> = ok(
        &router,
        "ListAccountActivities",
        &json!({"maxResults": ACTIVITIES_PAGE_SIZE_CEILING}),
    )
    .await["activities"]
        .as_array()
        .expect("activities is a list")
        .iter()
        .map(|summary| text(summary, "activityId"))
        .collect();
    assert!(
        !held.is_empty(),
        "case the catalog: the account must hold activities for the controls to mean anything"
    );

    let malformed: Vec<(&str, String)> = vec![
        ("shorter than the length", "short".to_string()),
        ("one character short of the length", "0".repeat(31)),
        ("one character past the length", "0".repeat(33)),
        ("far past the length", "0".repeat(400)),
        (
            "an illegal character at the length",
            format!("{}-", "0".repeat(31)),
        ),
        (
            "an illegal character inside the length",
            format!("{}-{}", "0".repeat(17), "0".repeat(14)),
        ),
        (
            "a non-ASCII character at the length",
            format!("é{}", "0".repeat(31)),
        ),
        ("the empty string", String::new()),
        (
            "the length and the character class at once",
            "sho-t".to_string(),
        ),
    ];

    // Each malformed id alone, and beside the one other member this operation models, so
    // the clause cannot depend on the rest of the request.
    let also: [(&str, Option<&str>); 2] = [
        ("alone", None),
        (
            "with a languageCode the model declares",
            Some(LANGUAGE_CODE_VALUES[0]),
        ),
    ];

    for (row, activity_id) in &malformed {
        for (beside, language_code) in also {
            let case = format!("{row} {beside}");
            let mut body = json!({"activityId": activity_id});
            if let Some(code) = language_code {
                body["languageCode"] = json!(code);
            }
            let boundary = refusal_message(&router, &case, "GetAccountActivity", &body).await;

            let answered = read_activity(&engine, &ctx, activity_id, language_code).await;
            let stated = match answered {
                Err(Scaffolded::Modeled(GetAccountActivityErrorModeled::ValidationException(
                    refused,
                ))) => refused.message,
                other => panic!(
                    "case {case}: expected the handler's own modelled ValidationException, got \
                     {other:?}"
                ),
            };

            assert_eq!(
                stated, boundary,
                "case {case}: the handler's re-check must state the boundary's own message \
                 {boundary:?}, got {stated:?}"
            );
            // The AWS validation envelope of rule 1 — the clause count, then the clauses —
            // and not the envelope rule 1's own conditions are stated in.
            let (count, clauses) = stated.split_once(" validation error").unwrap_or_else(|| {
                panic!("case {case}: expected the AWS validation envelope, got {stated:?}")
            });
            let count: usize = count.parse().unwrap_or_else(|_| {
                panic!("case {case}: expected a clause count opening the envelope, got {stated:?}")
            });
            assert!(
                count >= 1,
                "case {case}: expected at least one clause, got {stated:?}"
            );
            assert!(
                !stated.starts_with(&own_envelope_opens),
                "case {case}: a clause written by the boundary's writer carries no second \
                 envelope, got {stated:?}"
            );
            // Rule 2's own halves: the member's path, and the value as submitted.
            assert!(
                clauses.contains(&format!(
                    "at '{ACTIVITY_ID_MEMBER}' failed to satisfy constraint: "
                )),
                "case {case}: expected a clause naming '{ACTIVITY_ID_MEMBER}' and its \
                 requirement, got {stated:?}"
            );
            assert!(
                clauses.contains(&format!("Value '{activity_id}'")),
                "case {case}: expected the value as submitted in the clause, got {stated:?}"
            );
        }
    }

    // The positive controls: every id the catalog holds is served by the same handler, and
    // a well-formed id it does not hold is the not-found condition rather than a refusal
    // of the id's form.
    for activity_id in &held {
        let served = read_activity(&engine, &ctx, activity_id, None)
            .await
            .unwrap_or_else(|refused| {
                panic!("case the held id {activity_id}: expected the stored row, got {refused:?}")
            });
        assert_eq!(
            served.activity_id, *activity_id,
            "case the held id {activity_id}: expected the row asked for, got {served:?}"
        );
    }

    let unheld = "0".repeat(32);
    assert!(
        !held.contains(&unheld),
        "case the unheld id {unheld}: the probe must be an id the catalog does not hold, which \
         holds {held:?}"
    );
    match read_activity(&engine, &ctx, &unheld, None).await {
        Err(Scaffolded::Restated {
            modeled: GetAccountActivityErrorModeled::ResourceNotFoundException(_),
            ..
        }) => {}
        other => panic!(
            "case the unheld id {unheld}: expected the modelled not-found, got {other:?}"
        ),
    }
}

/// A value of `length` characters that reads exactly like the rendering the constraint
/// walk writes for a COLLECTION it found too short or too long — digits, then ` items`
/// for a list or ` entries` for a map.
///
/// The digits carry leading zeros so they read as a count at every length, not only at
/// the few that fit an integer. Used to submit, as a SCALAR member's value, bytes that
/// imitate a collection's summary.
fn counting_value(length: usize, suffix: &str) -> String {
    let digits = length.saturating_sub(suffix.len());
    format!("{}1{suffix}", "0".repeat(digits.saturating_sub(1)))
}

/// The requirement the modelled `ActivityId` length states on each side
/// (`smithy_query(query="shape",shape="ActivityId")`: `@length(32, 32)`), in the
/// framework's words.
const BELOW_ID_LENGTH: &str = "Member must have length greater than or equal to 32";
const ABOVE_ID_LENGTH: &str = "Member must have length less than or equal to 32";

/// RULE 2 where the bytes a caller submitted READ like the rendering the walk writes for
/// a collection it found too short or too long: the clause form follows the member's
/// declared shape KIND, not the text of the echo, so a SCALAR member's clause states the
/// value as submitted — every clause of the refusal, so one member cannot be quoted by one
/// clause of a sentence and left value-less by another. Only a COLLECTION's own `@length`
/// states no value (rule 5), because a list and a map have no scalar rendering to quote.
///
/// Reachable on this service because `ActivityId` declares a `@length` MINIMUM of 32: a
/// value imitating a count is seven characters upward, so it breaks that minimum while
/// reading exactly like a list's summary. The rows differ along the rendering the value
/// imitates (a list's ` items`, a map's ` entries`), the number it names (none, one, many,
/// and one written with leading zeros), and which side of the length the value breaks —
/// the minimum, and the maximum a value of 33 characters carries past.
///
/// Asserted on BOTH legs, as the re-check rule above is: the wire leg observes the
/// boundary walk's refusal, the typed leg the handler's own re-check of the same member,
/// which goes through the same clause writer. The contrast is the one collection member a
/// request of this service can break the own `@length` of, whose clause states no value,
/// and the control is a well-formed id, which is answered as a lookup rather than refused.
#[tokio::test]
async fn a_scalar_whose_value_reads_like_a_collection_count_still_states_it() {
    let (router, engine) = harness();
    let service = EmulatedService::new(Arc::clone(&engine));
    let parts = request_parts();
    let ctx = OperationContext::new(
        &parts,
        service.definition().identity(),
        EmbeddedEmulator::from_router(router.clone()),
    );

    // (case, the id submitted, the length requirement it breaks)
    let rows: Vec<(&str, String, &str)> = vec![
        ("an empty list's count", "0 items".to_string(), BELOW_ID_LENGTH),
        ("a one-element list's count", "1 items".to_string(), BELOW_ID_LENGTH),
        ("a long list's count", "4096 items".to_string(), BELOW_ID_LENGTH),
        ("a map's entry count", "12 entries".to_string(), BELOW_ID_LENGTH),
        (
            "a list's count one character short of the length",
            counting_value(31, " items"),
            BELOW_ID_LENGTH,
        ),
        (
            "a map's count one character short of the length",
            counting_value(31, " entries"),
            BELOW_ID_LENGTH,
        ),
        (
            "a list's count one character past the length",
            counting_value(33, " items"),
            ABOVE_ID_LENGTH,
        ),
        (
            "a map's count far past the length",
            counting_value(64, " entries"),
            ABOVE_ID_LENGTH,
        ),
    ];

    for (case, activity_id, requirement) in &rows {
        let boundary = refusal_message(
            &router,
            case,
            "GetAccountActivity",
            &json!({"activityId": activity_id}),
        )
        .await;

        // Every clause of the sentence, read off the envelope of rule 1 rather than
        // assumed: the count it opens with has to match how many clauses follow it.
        let (count, rest) = boundary
            .split_once(" validation error")
            .unwrap_or_else(|| panic!("case {case}: expected the AWS envelope, got {boundary:?}"));
        let stated: Vec<&str> = rest
            .split_once("detected: ")
            .unwrap_or_else(|| panic!("case {case}: expected the AWS envelope, got {boundary:?}"))
            .1
            .split("; ")
            .collect();
        let count: usize = count.parse().unwrap_or_else(|_| {
            panic!("case {case}: expected a clause count opening the envelope, got {boundary:?}")
        });
        assert_eq!(
            stated.len(),
            count,
            "case {case}: expected the {count} clauses the envelope counts, got {stated:?}"
        );

        let opening =
            format!("Value '{activity_id}' at '{ACTIVITY_ID_MEMBER}' failed to satisfy constraint: ");
        for clause in &stated {
            assert!(
                clause.starts_with(&opening),
                "case {case}: every clause about a scalar member states the value as submitted, \
                 so each must open {opening:?}, got {clause:?} in {boundary:?}"
            );
        }
        assert!(
            stated.iter().any(|clause| clause.ends_with(requirement)),
            "case {case}: expected the length requirement {requirement:?} among the clauses, got \
             {boundary:?}"
        );

        // The typed leg: the handler's own re-check of the same member states the same
        // sentence, so the mis-reading cannot survive on the path the wire cannot reach.
        let answered = read_activity(&engine, &ctx, activity_id, None).await;
        let stated = match answered {
            Err(Scaffolded::Modeled(GetAccountActivityErrorModeled::ValidationException(
                refused,
            ))) => refused.message,
            other => panic!(
                "case {case}: expected the handler's own modelled ValidationException, got \
                 {other:?}"
            ),
        };
        assert_eq!(
            stated, boundary,
            "case {case}: the handler's re-check must state the boundary's own message \
             {boundary:?}, got {stated:?}"
        );
    }

    // The contrast: the one collection member a request can break the own `@length` of
    // states NO value, whatever a scalar beside it states.
    let collection = refusal_message(
        &router,
        "a collection's own @length",
        "GetFreeTierUsage",
        &json!({"filter": {"Dimensions":
            {"Key": "SERVICE", "Values": [], "MatchOptions": ["EQUALS"]}}}),
    )
    .await;
    assert!(
        collection.contains("Value at 'filter.dimensions.values' failed to satisfy constraint: "),
        "case a collection's own @length: expected a clause stating no value, got {collection:?}"
    );

    // The control: an id the model accepts is answered as a lookup, not refused for its
    // form, so the rows above cannot pass by refusing everything.
    let well_formed = "0".repeat(32);
    let (_status, payload) = call(
        &router,
        "GetAccountActivity",
        &json!({"activityId": well_formed}),
    )
    .await;
    assert_eq!(
        error_code(&payload),
        "ResourceNotFoundException",
        "case the well-formed id {well_formed}: expected the modelled not-found rather than a \
         refusal of the id's form, got {payload}"
    );
}

/// The `@length` maximum the model declares for the member every error shape of this
/// service carries its prose in: `ValidationException$message` is a `GenericString` of
/// `@length(0, 1024)`, and `ResourceNotFoundException$message`,
/// `AccessDeniedException$message`, `InternalServerException$message` and
/// `ThrottlingException$message` are that same shape
/// (`smithy_query(query="shape", shape="ValidationException,GenericString")`).
///
/// A string's `@length` counts characters, so a message within this many BYTES is within
/// the bound either way; both are asserted below.
const MESSAGE_MAX: usize = 1024;

/// What the clause of one row must state in place of the value the request carried.
#[derive(Debug)]
enum Quotes {
    /// The value fits the member carrying the message, so the clause quotes it whole.
    InFull(String),
    /// The value does not fit, so the clause states an elision of it that still names how
    /// many bytes were submitted.
    ByteCount(usize),
}

/// One row of the message-bound table: what distinguishes it, the operation called, the
/// request body, the member paths the refusal must still name, and what its clause quotes.
#[derive(Debug)]
struct BoundRow {
    case: &'static str,
    operation: &'static str,
    body: Value,
    members: &'static [&'static str],
    quotes: Quotes,
}

/// A list of `count` elements of `length` characters each, outside the `ActivityStatus`
/// value set, and the whole list as a clause stated at the list member renders it — the
/// elements comma-separated in brackets, the form `tests/all/enum_value_set_wording.rs`
/// writes out for the same clause.
fn oversized_statuses(count: usize, length: usize) -> (Value, usize) {
    let elements: Vec<String> = (0..count).map(|_| "Z".repeat(length)).collect();
    let rendered = format!("[{}]", elements.join(", "));
    (json!(elements), rendered.len())
}

/// RULE: no refusal of this service is sized by the VALUES a request carried. Every
/// `message` fits the member that has to carry it ([`MESSAGE_MAX`]); a value small enough
/// to fit is still quoted WHOLE, and one that is not is quoted as an elision naming how
/// many bytes were submitted, so a caller can still read back what it got wrong and how
/// much it sent.
///
/// The rows span what the rule generalises over: the operation and the member (a page
/// token, a status filter, an activity id, a plan type, a nested filter value), the
/// constraint class broken (a `@length`, a `@pattern`, a `@range`, an enum value set, a
/// list's element constraints), where the clause is stated (at the member itself, at the
/// LIST whose element failed, at a member nested two levels inside a filter), how far past
/// the bound the value sits (from well under it to 1 MiB, including one row at the member's
/// own published maximum and one past it), how many clauses the sentence joins (one, two
/// over one member, three over three), and whether the value is ASCII or multi-byte — so no
/// single input's shape decides the bound.
#[tokio::test]
async fn no_refusal_message_is_sized_by_the_request() {
    let router = harness().0;
    let (one_long_status, one_long_status_bytes) = oversized_statuses(1, 5_000);
    let (many_statuses, many_statuses_bytes) = oversized_statuses(20, 500);
    // The modelled `nextToken` bound, `@length(1, 8192)`
    // (`smithy_query(query="operation", operation="ListAccountActivities")`): one past the
    // maximum is the boundary's to refuse, and far past it is the same refusal.
    let token_past_maximum = "T".repeat(8_193);
    let token_far_past_maximum = "T".repeat(9_000);
    // `ActivityId` is `@length(32, 32)` with `@pattern ^[a-zA-Z0-9]+$`, so an id of
    // punctuation breaks both at once and one sentence joins two clauses over one member.
    let short_bad_id = "!".repeat(40);
    let multibyte_id = "é".repeat(500);
    let huge_id = "!".repeat(60_000);
    let huge_plan_type = "Z".repeat(1_024 * 1_024);
    let nested_value = "x".repeat(4_000);

    let rows: Vec<BoundRow> = vec![
        BoundRow {
            case: "a nextToken one character past its modelled maximum",
            operation: "ListAccountActivities",
            body: json!({"nextToken": token_past_maximum}),
            members: &["nextToken"],
            quotes: Quotes::ByteCount(token_past_maximum.len()),
        },
        BoundRow {
            case: "a nextToken far past its modelled maximum",
            operation: "ListAccountActivities",
            body: json!({"nextToken": token_far_past_maximum}),
            members: &["nextToken"],
            quotes: Quotes::ByteCount(token_far_past_maximum.len()),
        },
        BoundRow {
            case: "the same oversized token on the other paginated operation",
            operation: "GetFreeTierUsage",
            body: json!({"nextToken": token_far_past_maximum}),
            members: &["nextToken"],
            quotes: Quotes::ByteCount(token_far_past_maximum.len()),
        },
        BoundRow {
            case: "one filter status of 5 000 characters",
            operation: "ListAccountActivities",
            body: json!({"filterActivityStatuses": one_long_status}),
            members: &["filterActivityStatuses"],
            quotes: Quotes::ByteCount(one_long_status_bytes),
        },
        BoundRow {
            case: "twenty filter statuses of 500 characters each",
            operation: "ListAccountActivities",
            body: json!({"filterActivityStatuses": many_statuses}),
            members: &["filterActivityStatuses"],
            quotes: Quotes::ByteCount(many_statuses_bytes),
        },
        BoundRow {
            case: "a filter status that fits is quoted whole",
            operation: "ListAccountActivities",
            body: json!({"filterActivityStatuses": ["NOPE"]}),
            members: &["filterActivityStatuses"],
            quotes: Quotes::InFull("[NOPE]".to_string()),
        },
        BoundRow {
            case: "an activityId that fits is quoted whole, in both its clauses",
            operation: "GetAccountActivity",
            body: json!({"activityId": short_bad_id}),
            members: &["activityId"],
            quotes: Quotes::InFull(short_bad_id.clone()),
        },
        BoundRow {
            case: "an activityId of 500 multi-byte characters over two clauses",
            operation: "GetAccountActivity",
            body: json!({"activityId": multibyte_id}),
            members: &["activityId"],
            quotes: Quotes::ByteCount(multibyte_id.len()),
        },
        BoundRow {
            case: "an activityId of 60 000 characters",
            operation: "GetAccountActivity",
            body: json!({"activityId": huge_id}),
            members: &["activityId"],
            quotes: Quotes::ByteCount(huge_id.len()),
        },
        BoundRow {
            case: "an accountPlanType of 1 MiB",
            operation: "UpgradeAccountPlan",
            body: json!({"accountPlanType": huge_plan_type}),
            members: &["accountPlanType"],
            quotes: Quotes::ByteCount(huge_plan_type.len()),
        },
        BoundRow {
            case: "a filter value nested two levels inside an expression",
            operation: "GetFreeTierUsage",
            body: json!({
                "filter": {
                    "Dimensions": {
                        "Key": "SERVICE",
                        "Values": [nested_value],
                        "MatchOptions": ["EQUALS"],
                    }
                }
            }),
            members: &["filter.dimensions.values"],
            quotes: Quotes::ByteCount(nested_value.len() + 2),
        },
        BoundRow {
            case: "three members of one request broken at once",
            operation: "ListAccountActivities",
            body: json!({
                "nextToken": token_past_maximum,
                "filterActivityStatuses": one_long_status,
                "maxResults": 5_000,
            }),
            members: &["nextToken", "filterActivityStatuses", "maxResults"],
            quotes: Quotes::ByteCount(one_long_status_bytes),
        },
    ];

    for row in &rows {
        let message = refusal_message(&router, row.case, row.operation, &row.body).await;

        assert!(
            message.len() <= MESSAGE_MAX,
            "case {}: the message must fit the modelled @length(0, {MESSAGE_MAX}) of the \
             member that carries it, got {} bytes: {message:?}",
            row.case,
            message.len()
        );
        assert!(
            message.chars().count() <= MESSAGE_MAX,
            "case {}: the message must fit the modelled @length(0, {MESSAGE_MAX}), got {} \
             characters: {message:?}",
            row.case,
            message.chars().count()
        );
        // Held, not truncated to nothing: the sentence is still the AWS validation
        // envelope, and still names every member the request got wrong.
        assert!(
            message.contains(" validation error"),
            "case {}: expected the AWS validation envelope, got {message:?}",
            row.case
        );
        for member in row.members {
            assert!(
                message.contains(&format!("at '{member}' failed to satisfy constraint: ")),
                "case {}: expected a clause naming '{member}' and its requirement, got \
                 {message:?}",
                row.case
            );
        }
        match &row.quotes {
            Quotes::InFull(value) => assert!(
                message.contains(&format!("Value '{value}'")),
                "case {}: a value the member can carry is quoted whole, got {message:?}",
                row.case
            ),
            Quotes::ByteCount(submitted) => assert!(
                message.contains(&format!("{submitted} bytes]")),
                "case {}: an elided clause must name how much was sent ({submitted} bytes), \
                 got {message:?}",
                row.case
            ),
        }
    }

    // The positive control: a request that breaks no constraint is served, so a bounded
    // message cannot mean "every request is refused".
    let served = ok(&router, "ListAccountActivities", &json!({"maxResults": 1})).await;
    assert!(
        served["activities"].is_array(),
        "case the positive control: expected a served listing, got {served}"
    );
}

/// RULE, at the OTHER layer that produces a refusal: a clause a handler words for itself
/// ([`enum_value_refusal`], [`enum_element_refusal`]) is held to the same maximum, because
/// the bound belongs to the member the message is carried in and not to the layer that
/// wrote it.
///
/// The rows differ along the layer, the member, whether the value is a scalar or a list,
/// how many elements the list carries and how far past the bound the value sits — including
/// values that FIT, which must still be quoted whole.
#[test]
fn a_clause_the_handler_words_itself_is_held_to_the_same_maximum() {
    // (case, the message the handler layer states, what it must quote)
    let one_long: Vec<String> = vec!["Z".repeat(5_000)];
    let many: Vec<String> = (0..20).map(|_| "Z".repeat(500)).collect();
    let rows: Vec<(String, Option<String>, Quotes)> = vec![
        (
            "a plan type of 64 KiB".to_string(),
            enum_value_refusal(
                "accountPlanType",
                &"Z".repeat(64 * 1_024),
                ACCOUNT_PLAN_TYPE_VALUES,
            ),
            Quotes::ByteCount(64 * 1_024),
        ),
        (
            "a plan type that fits".to_string(),
            enum_value_refusal("accountPlanType", "NOPE", ACCOUNT_PLAN_TYPE_VALUES),
            Quotes::InFull("NOPE".to_string()),
        ),
        (
            "one status element of 5 000 characters".to_string(),
            enum_element_refusal("filterActivityStatuses", &one_long, ACTIVITY_STATUS_VALUES),
            Quotes::ByteCount(5_002),
        ),
        (
            "twenty status elements of 500 characters each".to_string(),
            enum_element_refusal("filterActivityStatuses", &many, ACTIVITY_STATUS_VALUES),
            Quotes::ByteCount(20 * 500 + 19 * 2 + 2),
        ),
        (
            "a status element that fits".to_string(),
            enum_element_refusal(
                "filterActivityStatuses",
                &["NOPE".to_string()],
                ACTIVITY_STATUS_VALUES,
            ),
            Quotes::InFull("[NOPE]".to_string()),
        ),
    ];

    for (case, stated, quotes) in rows {
        let message = stated
            .unwrap_or_else(|| panic!("case {case}: the handler layer must refuse the value"));
        assert!(
            message.len() <= MESSAGE_MAX && message.chars().count() <= MESSAGE_MAX,
            "case {case}: the message must fit the modelled @length(0, {MESSAGE_MAX}), got {} \
             bytes: {message:?}",
            message.len()
        );
        match &quotes {
            Quotes::InFull(value) => assert!(
                message.contains(&format!("Value '{value}'")),
                "case {case}: a value the member can carry is quoted whole, got {message:?}"
            ),
            Quotes::ByteCount(submitted) => assert!(
                message.contains(&format!("{submitted} bytes]")),
                "case {case}: an elided clause must name how much was sent ({submitted} \
                 bytes), got {message:?}"
            ),
        }
    }
}

/// The envelope of rule 1 over ONE violated constraint, up to the clause itself.
const ONE_VIOLATION_PREFIX: &str = "1 validation error detected: ";

/// What a clause puts between its subject and the member it is about.
const AT_MEMBER: &str = " at ";

/// What a clause puts between that member and the requirement it failed.
const CLAUSE_MARKER: &str = " failed to satisfy constraint: ";

/// The maximum either listing's page size may be by the MODEL
/// (`smithy_query(query="shape", shape="MaxResults")`: `@range(min: 1, max: 1000)`) — the
/// bound the framework's constraint walk enforces, above the ceiling the activity listing
/// serves.
const MODELLED_MAX_RESULTS: i32 = 1000;

/// The minimum of that same `@range`.
const MODELLED_MIN_RESULTS: i32 = 1;

/// Which bound refuses a row, and so which layer worded its clause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    /// A bound the SERVICE enforces for itself, which the constraint walk never sees.
    ServiceEnforced,
    /// A bound the MODEL declares, which that walk refuses in front of the handler.
    Modelled,
}

/// One row of the clause-form table: the request, which bound refuses it, and the three
/// parts its one clause states.
struct ClauseRow {
    case: String,
    bound: Bound,
    operation: &'static str,
    body: Value,
    /// The subject half of the clause — the bare one for a clause that quotes no value.
    subject: String,
    member: &'static str,
    requirement: String,
}

/// The spellings a clause's frame is made of, as one answer shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Frame {
    prefix: String,
    joiner: String,
    marker: String,
}

/// The ONE clause form, written here once and expected of both bounds.
fn one_clause_form(subject: &str, member: &str, requirement: &str) -> String {
    format!("{ONE_VIOLATION_PREFIX}{subject}{AT_MEMBER}'{member}'{CLAUSE_MARKER}{requirement}")
}

/// The frame `stated` put a clause's parts in, read off the ANSWER rather than spelled
/// here: what precedes the subject, what joins the subject to the quoted member, and what
/// joins that member to the requirement.
///
/// Each part has to sit exactly where the frame leaves room for it and nothing may trail
/// the requirement, so a message stating an extra word anywhere fails here rather than
/// being read as a longer separator.
fn clause_frame_of(
    case: &str,
    stated: &str,
    subject: &str,
    member: &str,
    requirement: &str,
) -> Frame {
    let (prefix, rest) = stated.split_once(subject).unwrap_or_else(|| {
        panic!("case {case}: expected the subject {subject:?} in the message, got {stated:?}")
    });
    let rest = rest.strip_suffix(requirement).unwrap_or_else(|| {
        panic!(
            "case {case}: expected the message to end in the requirement {requirement:?}, got \
             {stated:?}"
        )
    });
    let quoted = format!("'{member}'");
    let (joiner, marker) = rest.split_once(quoted.as_str()).unwrap_or_else(|| {
        panic!("case {case}: expected the member {quoted} in the message, got {stated:?}")
    });
    Frame {
        prefix: prefix.to_string(),
        joiner: joiner.to_string(),
        marker: marker.to_string(),
    }
}

/// The requirement the framework words a broken numeric maximum with.
fn at_most(bound: i32) -> String {
    format!("Member must have value less than or equal to {bound}")
}

/// The requirement the framework words a broken numeric minimum with.
fn at_least(bound: i32) -> String {
    format!("Member must have value greater than or equal to {bound}")
}

/// The requirement a value outside an enumerated type states, over the value set in the
/// order the SERVICE states that enum in.
fn outside_enum_requirement(value_set: &[&str]) -> String {
    format!(
        "Member must satisfy enum value set: [{}]",
        value_set.join(", ")
    )
}

/// The rows of that table: both bounds, each over several inputs.
fn clause_rows() -> Vec<ClauseRow> {
    let ceiling = ACTIVITIES_PAGE_SIZE_CEILING;
    let mut rows: Vec<ClauseRow> = Vec::new();

    // The SERVICE-enforced bound: the page size the activity listing serves. The sizes span
    // one past the ceiling, well past it and the modelled maximum; the second shape carries
    // every other member the listing models, so the clause cannot depend on the rest of the
    // request.
    for (shape, extra) in [
        ("alone", json!({})),
        (
            "beside the listing's other members",
            json!({
                "languageCode": LANGUAGE_CODE_VALUES[0],
                "filterActivityStatuses": [ACTIVITY_STATUS_VALUES[0]],
            }),
        ),
    ] {
        for size in [ceiling + 1, ceiling * 2, MODELLED_MAX_RESULTS] {
            let mut body = extra.clone();
            body["maxResults"] = json!(size);
            rows.push(ClauseRow {
                case: format!("the listing's own ceiling at maxResults {size} {shape}"),
                bound: Bound::ServiceEnforced,
                operation: "ListAccountActivities",
                body,
                // A service-enforced bound quotes no value, so its subject is the bare one.
                subject: "Value".to_string(),
                member: "maxResults",
                requirement: at_most(ceiling),
            });
        }
    }

    // The MODELLED bound of the same member, on the listing the ceiling belongs to and on
    // the OTHER listing that asks its page size through the same shape: the two bounds are
    // told apart by the value the clause quotes and by nothing else.
    for operation in ["ListAccountActivities", "GetFreeTierUsage"] {
        for (edge, size, requirement) in [
            (
                "above the modelled maximum",
                MODELLED_MAX_RESULTS + 1,
                at_most(MODELLED_MAX_RESULTS),
            ),
            (
                "below the modelled minimum",
                MODELLED_MIN_RESULTS - 1,
                at_least(MODELLED_MIN_RESULTS),
            ),
        ] {
            rows.push(ClauseRow {
                case: format!("{operation} maxResults {edge}"),
                bound: Bound::Modelled,
                operation,
                body: json!({"maxResults": size}),
                subject: format!("Value '{size}'"),
                member: "maxResults",
                requirement,
            });
        }
    }

    // The modelled bound again over an enumerated type rather than a number, carried by two
    // more members of two operations: the clause form is a property of the refusal and not
    // of the requirement class, the member or the operation.
    rows.push(ClauseRow {
        case: "a languageCode outside its enum".to_string(),
        bound: Bound::Modelled,
        operation: "ListAccountActivities",
        body: json!({"languageCode": "xx-XX"}),
        subject: "Value 'xx-XX'".to_string(),
        member: "languageCode",
        requirement: outside_enum_requirement(&LANGUAGE_CODE_VALUE_SET),
    });
    rows.push(ClauseRow {
        case: "an accountPlanType outside its enum".to_string(),
        bound: Bound::Modelled,
        operation: "UpgradeAccountPlan",
        body: json!({"accountPlanType": "GOLD"}),
        subject: "Value 'GOLD'".to_string(),
        member: "accountPlanType",
        requirement: outside_enum_requirement(&ACCOUNT_PLAN_TYPE_VALUE_SET),
    });
    rows
}

/// RULE: this service states ONE clause form — the AWS envelope over
/// `<subject> at '<member>' failed to satisfy constraint: <requirement>` — whichever layer
/// found the violation, so a bound the SERVICE enforces for itself reads exactly like a
/// bound the MODEL declares and differs only in the value it quotes (a service-enforced one
/// quotes none).
///
/// The rows drive both bounds over the wire: the page size `ListAccountActivities` serves
/// (a bound no model declares, so no boundary walk sees it) over sizes just past its
/// ceiling, well past it, at the modelled maximum and beside the listing's other members;
/// and the modelled bounds of the same member on both listings, above the maximum and below
/// the minimum, plus the value set of two enumerated types on two more operations.
///
/// The frame around the parts is DERIVED from each answer and the two bounds' frames are
/// then required to be equal, so a re-spelled clause on either path fails this test even if
/// each spelling reads plausibly on its own. Every row is held to [`MESSAGE_MAX`] too, the
/// bound that belongs to the member a refusal is carried in rather than to the layer that
/// worded it.
#[tokio::test]
async fn one_clause_form_states_a_service_enforced_bound_and_a_modelled_one() {
    let router = harness().0;
    const {
        assert!(
            ACTIVITIES_PAGE_SIZE_CEILING < MODELLED_MAX_RESULTS,
            "the listing's own ceiling must sit below the maximum the model declares"
        )
    };
    // The enum probes miss the value sets the MODEL declares, so those rows are refused by
    // the rule under test and not by a value the service happens to reject.
    assert!(
        !LANGUAGE_CODE_VALUES.contains(&"xx-XX"),
        "case xx-XX: the probe must not be a modelled LanguageCode, got \
         {LANGUAGE_CODE_VALUES:?}"
    );
    assert!(
        !ACCOUNT_PLAN_TYPE_VALUES.contains(&"GOLD"),
        "case GOLD: the probe must not be a modelled AccountPlanType, got \
         {ACCOUNT_PLAN_TYPE_VALUES:?}"
    );

    let served_before = ok(
        &router,
        "ListAccountActivities",
        &json!({"maxResults": ACTIVITIES_PAGE_SIZE_CEILING}),
    )
    .await;

    // The frame each bound stated, so the two can be compared against each other and not
    // only against the expectation.
    let expected_frame = Frame {
        prefix: ONE_VIOLATION_PREFIX.to_string(),
        joiner: AT_MEMBER.to_string(),
        marker: CLAUSE_MARKER.to_string(),
    };
    let mut stated_frames: Vec<(Bound, String, Frame)> = Vec::new();

    for row in &clause_rows() {
        let ClauseRow {
            case,
            bound,
            operation,
            body,
            subject,
            member,
            requirement,
        } = row;
        let stated = refusal_message(&router, case, operation, body).await;

        let expected = one_clause_form(subject, member, requirement);
        assert_eq!(
            stated, expected,
            "case {case}: expected {expected:?}, got {stated:?}"
        );

        let frame = clause_frame_of(case, &stated, subject, member, requirement);
        assert_eq!(
            frame, expected_frame,
            "case {case}: expected the clause frame {expected_frame:?}, got {frame:?} in \
             {stated:?}"
        );
        assert!(
            stated.len() <= MESSAGE_MAX && stated.chars().count() <= MESSAGE_MAX,
            "case {case}: the message must fit the modelled @length(0, {MESSAGE_MAX}), got {} \
             bytes: {stated:?}",
            stated.len()
        );
        stated_frames.push((*bound, case.clone(), frame));
    }

    // The rule itself: each bound stated exactly ONE frame over its rows, and it is the
    // same frame for both — a bound the service enforces is worded by the writer a modelled
    // one is worded by.
    for bound in [Bound::ServiceEnforced, Bound::Modelled] {
        let stated: Vec<(&String, &Frame)> = stated_frames
            .iter()
            .filter(|(seen, _, _)| *seen == bound)
            .map(|(_, case, frame)| (case, frame))
            .collect();
        let (first_case, first) = *stated
            .first()
            .unwrap_or_else(|| panic!("case {bound:?}: the table must hold a row for it"));
        for (case, frame) in &stated {
            assert_eq!(
                *frame, first,
                "case {case}: {bound:?} must state one clause frame, got {frame:?} beside \
                 {first:?} from {first_case}"
            );
        }
    }

    // The accepted side of the service-enforced bound, so the refused rows are not passing
    // merely because the listing refuses everything, and the refusals changed nothing a
    // later caller sees.
    for size in [
        MODELLED_MIN_RESULTS,
        ACTIVITIES_PAGE_SIZE_CEILING - 1,
        ACTIVITIES_PAGE_SIZE_CEILING,
    ] {
        let served = ok(
            &router,
            "ListAccountActivities",
            &json!({"maxResults": size}),
        )
        .await;
        assert!(
            served["activities"].is_array(),
            "case served maxResults {size}: expected a page, got {served}"
        );
    }
    let served_after = ok(
        &router,
        "ListAccountActivities",
        &json!({"maxResults": ACTIVITIES_PAGE_SIZE_CEILING}),
    )
    .await;
    assert_eq!(
        served_after, served_before,
        "case after the refusals: a refused request must leave the listing unchanged, got \
         {served_after} against {served_before}"
    );
}

/// One `Dimensions` comparison as the TYPED input a handler is handed, which is the only
/// way the handler's own re-check is reached: the boundary refuses such a request in FRONT
/// of `handle`.
fn typed_comparison(key: &str, values: &[&str], match_options: &[&str]) -> DimensionValues {
    DimensionValues {
        key: key.to_string(),
        values: values.iter().map(|value| (*value).to_string()).collect(),
        match_options: match_options
            .iter()
            .map(|option| (*option).to_string())
            .collect(),
    }
}

/// A `GetFreeTierUsage` input carrying `filter`, as a typed request of the page size the
/// wire rows above ask for.
fn typed_usage_request(filter: Expression) -> GetFreeTierUsageInput {
    GetFreeTierUsageInput {
        filter: Some(filter),
        max_results: 10,
        next_token: None,
    }
}

/// One comparison as the whole filter.
fn at_the_root(comparison: DimensionValues) -> Expression {
    Expression {
        dimensions: Some(comparison),
        ..Expression::default()
    }
}

/// The same comparison one level down, under `And`: the same member NAMES, reached at
/// another dotted path.
fn under_and(comparison: DimensionValues) -> Expression {
    Expression {
        and: Some(vec![at_the_root(comparison)]),
        ..Expression::default()
    }
}

/// `Dimension`'s value set in the order the MODEL declares its members in
/// (`smithy_query(query="shape",shape="Dimension")`), which is the order the schemas carry
/// and so the order a clause lists it in: this service publishes no other order for it. It
/// is pinned below to hold exactly the values the generated constant holds, so this can
/// only reorder that set.
const MODELLED_DIMENSIONS: [&str; 7] = [
    "SERVICE",
    "OPERATION",
    "USAGE_TYPE",
    "REGION",
    "FREE_TIER_TYPE",
    "DESCRIPTION",
    "USAGE_PERCENTAGE",
];

/// The same for `MatchOption` (`smithy_query(query="shape",shape="MatchOption")`).
const MODELLED_MATCH_OPTIONS: [&str; 5] = [
    "EQUALS",
    "STARTS_WITH",
    "ENDS_WITH",
    "CONTAINS",
    "GREATER_THAN_OR_EQUAL",
];

/// One enumerated type's value set as a clause lists it, after pinning that order to hold
/// exactly the values the generated constant holds.
fn listed_set(enumerated: &str, listed: &[&str], declared: &[&str]) -> String {
    let mut sorted_listed = listed.to_vec();
    sorted_listed.sort_unstable();
    let mut sorted_declared = declared.to_vec();
    sorted_declared.sort_unstable();
    assert_eq!(
        sorted_listed, sorted_declared,
        "case {enumerated}: the order a clause lists must hold exactly the values the model \
         declares, got {listed:?} against {declared:?}"
    );
    listed.join(", ")
}

/// RULE: every declared fact a clause states about a member — the shape KIND that decides
/// whether the clause quotes a value at all (rule 5), the element requirements it nests
/// (rule 4) and the enumerated value set it lists (rule 8) — is read off the member schemas
/// ONE resolution of the name the member's dotted path ends in yields, so the three
/// readings cannot answer one member name differently from each other.
///
/// Driven end to end through an operation per reading rather than off that resolution: the
/// kind reading and the element reading are observable in the boundary's refusal
/// (`GetFreeTierUsage`'s `values` and `matchOptions`, and `ListAccountActivities`'s
/// `filterActivityStatuses`, declared by another shape), while the value-set reading is
/// reached only by the handler's own re-check, which runs behind the boundary and so is
/// driven with a typed input.
///
/// The rows differ along the fact read, the member, the shape declaring it, the operation
/// carrying it and the dotted path it was reached at — a comparison nested under a logical
/// operator carries the same member names at a longer path — and each leg carries its
/// positive control, so a passing row cannot mean "every request is refused".
#[tokio::test]
async fn one_resolution_of_a_member_name_answers_every_fact_a_clause_states() {
    let (router, engine) = harness();

    let overlong = "x".repeat(MAX_VALUE_LENGTH + 1);
    // The value sets as a clause lists them: the order this SERVICE states each enum in
    // (`state::stated_enum_value_set`), which is the model's declaration order for the two
    // enums it publishes no order for.
    let match_options = listed_set("MatchOption", &MODELLED_MATCH_OPTIONS, MATCH_OPTION_VALUES);
    let dimensions = listed_set("Dimension", &MODELLED_DIMENSIONS, DIMENSION_VALUES);
    let statuses = listed_set(
        "ActivityStatus",
        &ACTIVITY_STATUS_VALUE_SET,
        ACTIVITY_STATUS_VALUES,
    );
    for probe in ["GOLD", "SERVICE_NAME", "Expiring"] {
        assert!(
            !MATCH_OPTION_VALUES.contains(&probe)
                && !DIMENSION_VALUES.contains(&probe)
                && !ACTIVITY_STATUS_VALUES.contains(&probe),
            "case {probe:?}: the probe must be a value no enum of this service declares"
        );
    }

    // (case, the operation, the request body, the whole message its refusal states)
    let wire: Vec<(&str, &str, Value, String)> = vec![
        (
            "the shape kind of `values`, from the list's own @length",
            "GetFreeTierUsage",
            usage_request(comparison("SERVICE", &[], &["EQUALS"])),
            "1 validation error detected: Value at 'filter.dimensions.values' failed to \
             satisfy constraint: Member must have length greater than or equal to 1"
                .to_string(),
        ),
        (
            "the shape kind of the same member, reached under And",
            "GetFreeTierUsage",
            usage_request(json!({"And": [comparison("SERVICE", &[], &["EQUALS"])]})),
            "1 validation error detected: Value at 'filter.and.1.member.dimensions.values' \
             failed to satisfy constraint: Member must have length greater than or equal to 1"
                .to_string(),
        ),
        (
            "the element requirements of `values`",
            "GetFreeTierUsage",
            usage_request(comparison("SERVICE", &[&overlong], &["EQUALS"])),
            format!(
                "1 validation error detected: Value '[{overlong}]' at \
                 'filter.dimensions.values' failed to satisfy constraint: \
                 {VALUES_ELEMENT_CONSTRAINTS}"
            ),
        ),
        (
            "the element value set of `matchOptions`",
            "GetFreeTierUsage",
            usage_request(comparison("SERVICE", &["AWSLambda"], &["GOLD"])),
            format!(
                "1 validation error detected: Value '[GOLD]' at 'filter.dimensions.matchOptions' \
                 failed to satisfy constraint: Member must satisfy constraint: [Member must \
                 satisfy enum value set: [{match_options}]]"
            ),
        ),
        (
            "the element value set of `filterActivityStatuses`, declared by another shape",
            "ListAccountActivities",
            json!({"filterActivityStatuses": ["Expiring"]}),
            format!(
                "1 validation error detected: Value '[Expiring]' at 'filterActivityStatuses' \
                 failed to satisfy constraint: Member must satisfy constraint: [Member must \
                 satisfy enum value set: [{statuses}]]"
            ),
        ),
    ];

    for (case, operation, body, expected) in &wire {
        let stated = refusal_message(&router, case, operation, body).await;
        assert_eq!(
            &stated, expected,
            "case {case}: expected {expected:?}, got {stated:?}"
        );
    }

    // (case, the typed input the handler is handed, the whole message it refuses with)
    let typed: Vec<(&str, GetFreeTierUsageInput, String)> = vec![
        (
            "the value set of `key`, from the handler's own re-check",
            typed_usage_request(at_the_root(typed_comparison(
                "SERVICE_NAME",
                &["AWSLambda"],
                &["EQUALS"],
            ))),
            format!(
                "1 validation error detected: Value 'SERVICE_NAME' at 'filter.dimensions.key' \
                 failed to satisfy constraint: Member must satisfy enum value set: \
                 [{dimensions}]"
            ),
        ),
        (
            "the value set of the same member, reached under And",
            typed_usage_request(under_and(typed_comparison(
                "SERVICE_NAME",
                &["AWSLambda"],
                &["EQUALS"],
            ))),
            format!(
                "1 validation error detected: Value 'SERVICE_NAME' at \
                 'filter.and.1.member.dimensions.key' failed to satisfy constraint: Member must \
                 satisfy enum value set: [{dimensions}]"
            ),
        ),
        (
            "the value set of `matchOptions`' elements, from the same re-check",
            typed_usage_request(at_the_root(typed_comparison(
                "SERVICE",
                &["AWSLambda"],
                &["GOLD"],
            ))),
            format!(
                "1 validation error detected: Value '[GOLD]' at 'filter.dimensions.matchOptions' \
                 failed to satisfy constraint: Member must satisfy constraint: [Member must \
                 satisfy enum value set: [{match_options}]]"
            ),
        ),
    ];

    // The handler is called directly, so the request metadata only stands in for the signed
    // `POST /` an SDK sends: this operation reads nothing from it.
    let service = EmulatedService::new(Arc::clone(&engine));
    let parts = request_parts();
    let ctx = OperationContext::new(
        &parts,
        service.definition().identity(),
        EmbeddedEmulator::from_router(router.clone()),
    );
    let usage = GetFreeTierUsage::new(Arc::clone(&engine));

    for (case, input, expected) in typed {
        let answered = usage.handle(input, &ctx).await;
        let stated = match answered {
            Err(Scaffolded::Modeled(GetFreeTierUsageErrorModeled::ValidationException(
                refused,
            ))) => refused.message,
            other => panic!(
                "case {case}: expected the handler's own modelled ValidationException, got \
                 {other:?}"
            ),
        };
        assert_eq!(
            stated, expected,
            "case {case}: expected {expected:?}, got {stated:?}"
        );
    }

    // The controls, on both legs: a comparison every one of these members satisfies is
    // served — over the wire, and by the handler's own re-check behind it — so no row above
    // passes merely because the request was refused.
    let served = ok(
        &router,
        "GetFreeTierUsage",
        &usage_request(comparison("SERVICE", &["AWSLambda"], &["EQUALS"])),
    )
    .await;
    assert!(
        served["freeTierUsages"].is_array(),
        "case the well-formed comparison over the wire: expected a served page, got {served}"
    );
    let served = ok(
        &router,
        "ListAccountActivities",
        &json!({"filterActivityStatuses": [ACTIVITY_STATUS_VALUE_SET[0]]}),
    )
    .await;
    assert!(
        served["activities"].is_array(),
        "case the declared status over the wire: expected a served page, got {served}"
    );
    let answered = usage
        .handle(
            typed_usage_request(at_the_root(typed_comparison(
                "SERVICE",
                &["AWSLambda"],
                &["EQUALS"],
            ))),
            &ctx,
        )
        .await;
    assert!(
        answered.is_ok(),
        "case the well-formed comparison as a typed input: expected the handler to serve it, \
         got {answered:?}"
    );
}
