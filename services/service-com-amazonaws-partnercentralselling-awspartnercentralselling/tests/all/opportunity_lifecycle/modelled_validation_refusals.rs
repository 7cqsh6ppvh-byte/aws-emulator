// SPDX-License-Identifier: CC0-1.0

//! A request that breaks a modelled input constraint is refused as the error shape the
//! model declares for it, filled in full.
//!
//! The rule under test, over the wire harness of the suite this module hangs off: a
//! violation of a modelled input constraint answers HTTP 400 `ValidationException` whose
//! body carries
//!
//! * `Reason` = `REQUEST_VALIDATION_FAILED` (the request's own form was rejected),
//! * one `ErrorList` entry per violated member — the `ValidationExceptionErrorCode` for
//!   the constraint class, the member as the validation report spells it (lowerCamel,
//!   dotted through a nested shape), and the clause stating the value and the requirement
//!   it failed —
//! * and a `Message` that is those entries joined as `<Code> <FieldName>:<Message>`.
//!
//! Each test is a TABLE over that class: the rows differ in operation, in which
//! constraint was broken (`@required`, `@length` on a string and on a list, `@range`,
//! `@pattern`, an enumerated value set), in how far past the bound the value is, in
//! whether the member is nested, and in how many members one request breaks. The
//! recorded refusals this suite was written for are rows of it, not its subject.

use serde_json::{json, Value};
use service_com_amazonaws_partnercentralselling_awspartnercentralselling::ops::types::VALIDATION_EXCEPTION_ERROR_CODE_VALUES;
use smithy_server_runtime::MultiServiceRouter;

use super::{call, emulator, Call};

/// The `ValidationExceptionReason` every modelled-constraint refusal carries.
const REQUEST_VALIDATION_FAILED: &str = "REQUEST_VALIDATION_FAILED";

/// One `ErrorList` entry, as the three members the model declares on it:
/// `(Code, FieldName, Message)`.
type Entry = (String, String, String);

/// The entries one refusal reports, in the order the body lists them.
fn entries(case: &str, answer: &Call) -> Vec<Entry> {
    assert_eq!(
        answer.body.get("Reason").and_then(Value::as_str),
        Some(REQUEST_VALIDATION_FAILED),
        "case {case}: expected the request-validation reason, got {}",
        answer.body
    );
    let listed = answer
        .body
        .get("ErrorList")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case}: expected an ErrorList, got {}", answer.body));
    listed
        .iter()
        .map(|entry| {
            let member = |name: &str| {
                entry
                    .get(name)
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("case {case}: expected a {name} on every entry, got {entry}")
                    })
                    .to_string()
            };
            let code = member("Code");
            assert!(
                VALIDATION_EXCEPTION_ERROR_CODE_VALUES.contains(&code.as_str()),
                "case {case}: {code:?} is not a modelled ValidationExceptionErrorCode, got {entry}"
            );
            (code, member("FieldName"), member("Message"))
        })
        .collect()
}

/// Call `operation` and read the refusal it answers with.
async fn refusal(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Call {
    let answered = call(router, operation, body).await;
    answered.expect_error(case, 400, "ValidationException");
    answered
}

/// The summary a refusal of one member reports: `<Code> <FieldName>:<Message>`.
fn summary((code, field_name, message): &Entry) -> String {
    format!("{code} {field_name}:{message}")
}

/// `count` well-formed opportunity identifiers, for a filter list whose own
/// element-count bound is what a case is about.
fn identifiers(count: usize) -> Vec<String> {
    (1..=count).map(|n| format!("O{n}")).collect()
}

#[tokio::test]
async fn one_violated_member_is_one_coded_error_list_entry() {
    let router = emulator();
    // One past the `TaskName` maximum, and far past it: the clause quotes whatever the
    // caller sent, so the bound is what decides the refusal and not the length.
    let one_past = "t".repeat(129);
    let far_past = "t".repeat(200);
    // The filter list's own bound is 20 elements, so 21 is one past it.
    let past_the_element_count = identifiers(21);

    let cases: Vec<(&str, &str, Value, Entry)> = vec![
        (
            "a required member the request omits",
            "StartEngagementByAcceptingInvitationTask",
            json!({ "Catalog": "AWS", "ClientToken": "token-required-1" }),
            (
                "REQUIRED_FIELD_MISSING".to_string(),
                "identifier".to_string(),
                "Value null at 'identifier' failed to satisfy constraint: Member must not be null"
                    .to_string(),
            ),
        ),
        (
            "the same member omitted from another operation",
            "AcceptEngagementInvitation",
            json!({ "Catalog": "AWS" }),
            (
                "REQUIRED_FIELD_MISSING".to_string(),
                "identifier".to_string(),
                "Value null at 'identifier' failed to satisfy constraint: Member must not be null"
                    .to_string(),
            ),
        ),
        (
            "a differently named required member",
            "StartProspectingFromEngagementTask",
            json!({
                "Catalog": "AWS",
                "Identifiers": ["eng-0123456789abcd"],
                "ClientToken": "token-required-2"
            }),
            (
                "REQUIRED_FIELD_MISSING".to_string(),
                "taskName".to_string(),
                "Value null at 'taskName' failed to satisfy constraint: Member must not be null"
                    .to_string(),
            ),
        ),
        (
            "a string one character past its length maximum",
            "StartProspectingFromEngagementTask",
            json!({
                "Catalog": "AWS",
                "Identifiers": ["eng-0123456789abcd"],
                "TaskName": one_past,
                "ClientToken": "token-length-1"
            }),
            (
                "TOO_MANY_VALUES".to_string(),
                "taskName".to_string(),
                format!(
                    "Value '{one_past}' at 'taskName' failed to satisfy constraint: Member must \
                     have length less than or equal to 128"
                ),
            ),
        ),
        (
            "a string far past its length maximum",
            "StartProspectingFromEngagementTask",
            json!({
                "Catalog": "AWS",
                "Identifiers": ["eng-0123456789abcd"],
                "TaskName": far_past,
                "ClientToken": "token-length-2"
            }),
            (
                "TOO_MANY_VALUES".to_string(),
                "taskName".to_string(),
                format!(
                    "Value '{far_past}' at 'taskName' failed to satisfy constraint: Member must \
                     have length less than or equal to 128"
                ),
            ),
        ),
        (
            "a string below its length minimum",
            "StartProspectingFromEngagementTask",
            json!({
                "Catalog": "AWS",
                "Identifiers": ["eng-0123456789abcd"],
                "TaskName": "",
                "ClientToken": "token-length-3"
            }),
            (
                "NOT_ENOUGH_VALUES".to_string(),
                "taskName".to_string(),
                "Value '' at 'taskName' failed to satisfy constraint: Member must have length \
                 greater than or equal to 1"
                    .to_string(),
            ),
        ),
        (
            "an integer one past its range maximum",
            "ListOpportunities",
            json!({ "Catalog": "AWS", "MaxResults": 101 }),
            (
                "INVALID_VALUE".to_string(),
                "maxResults".to_string(),
                "Value '101' at 'maxResults' failed to satisfy constraint: Member must have value \
                 less than or equal to 100"
                    .to_string(),
            ),
        ),
        (
            "an integer far past its range maximum",
            "ListOpportunities",
            json!({ "Catalog": "AWS", "MaxResults": 100_000 }),
            (
                "INVALID_VALUE".to_string(),
                "maxResults".to_string(),
                "Value '100000' at 'maxResults' failed to satisfy constraint: Member must have \
                 value less than or equal to 100"
                    .to_string(),
            ),
        ),
        (
            "an integer below its range minimum",
            "ListOpportunities",
            json!({ "Catalog": "AWS", "MaxResults": 0 }),
            (
                "INVALID_VALUE".to_string(),
                "maxResults".to_string(),
                "Value '0' at 'maxResults' failed to satisfy constraint: Member must have value \
                 greater than or equal to 1"
                    .to_string(),
            ),
        ),
        (
            "the same range on another operation's page size",
            "ListProspectingFromEngagementTasks",
            json!({ "Catalog": "AWS", "MaxResults": 101 }),
            (
                "INVALID_VALUE".to_string(),
                "maxResults".to_string(),
                "Value '101' at 'maxResults' failed to satisfy constraint: Member must have value \
                 less than or equal to 100"
                    .to_string(),
            ),
        ),
        (
            "that page size below its minimum",
            "ListProspectingFromEngagementTasks",
            json!({ "Catalog": "AWS", "MaxResults": 0 }),
            (
                "INVALID_VALUE".to_string(),
                "maxResults".to_string(),
                "Value '0' at 'maxResults' failed to satisfy constraint: Member must have value \
                 greater than or equal to 1"
                    .to_string(),
            ),
        ),
        (
            "a string outside its pattern",
            "GetOpportunity",
            json!({ "Catalog": "AWS", "Identifier": "opp-9081726354" }),
            (
                "INVALID_STRING_FORMAT".to_string(),
                "identifier".to_string(),
                "Value 'opp-9081726354' at 'identifier' failed to satisfy constraint: Member must \
                 satisfy regular expression pattern: O[0-9]{1,19}"
                    .to_string(),
            ),
        ),
        (
            "an empty collection below the number of elements it requires",
            "StartEngagementByAcceptingInvitationTask",
            json!({
                "Catalog": "AWS",
                "ClientToken": "token-tags-1",
                "Identifier": "engi-0123456789abc",
                "Tags": []
            }),
            (
                "NOT_ENOUGH_VALUES".to_string(),
                "tags".to_string(),
                "Value '[]' at 'tags' failed to satisfy constraint: Member must have length \
                 greater than or equal to 1"
                    .to_string(),
            ),
        ),
        (
            "a list past the number of elements it admits",
            "ListOpportunities",
            json!({ "Catalog": "AWS", "Identifier": past_the_element_count }),
            (
                "TOO_MANY_VALUES".to_string(),
                "identifier".to_string(),
                format!(
                    "Value '[{}]' at 'identifier' failed to satisfy constraint: Member must have \
                     length less than or equal to 20",
                    identifiers(21).join(", ")
                ),
            ),
        ),
    ];

    for (case, operation, body, expected) in cases {
        let answered = refusal(&router, case, operation, &body).await;
        assert_eq!(
            entries(case, &answered),
            vec![expected.clone()],
            "case {case}: unexpected ErrorList in {}",
            answered.body
        );
        assert_eq!(
            answered.body.get("Message").and_then(Value::as_str),
            Some(summary(&expected).as_str()),
            "case {case}: expected the entry joined into the summary, got {}",
            answered.body
        );
    }
}

#[tokio::test]
async fn a_member_of_a_nested_shape_is_named_by_its_dotted_path() {
    let router = emulator();
    let case = "an enumerated value set broken inside a nested structure";
    let answered = refusal(
        &router,
        case,
        "ListOpportunities",
        &json!({
            "Catalog": "AWS",
            "Sort": { "SortBy": "CreatedDate", "SortOrder": "SIDEWAYS" }
        }),
    )
    .await;
    let reported = entries(case, &answered);
    let [(code, field_name, message)] = reported.as_slice() else {
        panic!("case {case}: expected one entry, got {reported:?}");
    };
    assert_eq!(
        (code.as_str(), field_name.as_str()),
        ("INVALID_ENUM_VALUE", "sort.sortOrder"),
        "case {case}: expected the nested member named by its dotted path, got {}",
        answered.body
    );
    assert!(
        message.starts_with("Value 'SIDEWAYS' at 'sort.sortOrder' failed to satisfy constraint: ")
            && message.contains("ASCENDING")
            && message.contains("DESCENDING"),
        "case {case}: expected the clause to state the value and the value set, got {message:?}"
    );
}

#[tokio::test]
async fn every_violated_member_of_one_request_earns_its_own_entry() {
    let router = emulator();
    let case = "two members of one request outside their constraints";
    let too_long = "t".repeat(129);
    let answered = refusal(
        &router,
        case,
        "StartProspectingFromEngagementTask",
        &json!({
            "Catalog": "AWS",
            "Identifiers": ["eng-0123456789abcd"],
            "TaskName": too_long,
            "ClientToken": ""
        }),
    )
    .await;
    let reported = entries(case, &answered);
    let mut named: Vec<(&str, &str)> = reported
        .iter()
        .map(|(code, field_name, _)| (code.as_str(), field_name.as_str()))
        .collect();
    named.sort_unstable();
    assert_eq!(
        named,
        vec![
            ("INVALID_STRING_FORMAT", "clientToken"),
            ("TOO_MANY_VALUES", "taskName"),
        ],
        "case {case}: expected one coded entry per violated member, got {}",
        answered.body
    );
    let message = answered
        .body
        .get("Message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    for entry in &reported {
        assert!(
            message.contains(&summary(entry)),
            "case {case}: expected the summary to carry {:?}, got {message:?}",
            summary(entry)
        );
    }
}

#[tokio::test]
async fn a_constraint_broken_by_a_lists_elements_is_stated_at_the_list_member() {
    let router = emulator();
    // `EngagementIdentifier` declares one constraint, its `@pattern`
    // (`smithy_query(query="shape",shape="EngagementIdentifier")`), so that is the whole
    // element set a clause at the list member states.
    let element_set =
        "Member must satisfy constraint: [Member must satisfy regular expression pattern: \
         eng-[0-9a-z]{14}]";
    let cases: Vec<(&str, Vec<&str>)> = vec![
        ("one element outside the element pattern", vec!["eng-short"]),
        (
            "two elements outside it: one list, one member, one entry",
            vec!["eng-short", "ENG-0123456789ABCD"],
        ),
        (
            "one offending element beside an accepted one",
            vec!["eng-0123456789abcd", "eng-short"],
        ),
    ];

    for (case, identifiers) in cases {
        let answered = refusal(
            &router,
            case,
            "StartProspectingFromEngagementTask",
            &json!({
                "Catalog": "AWS",
                "Identifiers": identifiers,
                "TaskName": "prospecting",
                "ClientToken": format!("token-{case}")
            }),
        )
        .await;
        let reported = entries(case, &answered);
        let [(code, field_name, message)] = reported.as_slice() else {
            panic!("case {case}: expected the list to state one entry, got {reported:?}");
        };
        assert_eq!(
            (code.as_str(), field_name.as_str(), message.as_str()),
            (
                "INVALID_VALUE",
                "identifiers",
                format!(
                    "Value '[{}]' at 'identifiers' failed to satisfy constraint: {element_set}",
                    identifiers.join(", ")
                )
                .as_str()
            ),
            "case {case}: expected the clause stated at the list member, got {}",
            answered.body
        );
    }
}

#[tokio::test]
async fn a_value_inside_its_modelled_constraint_is_not_refused() {
    let router = emulator();
    // The published bounds themselves, and a value the pattern admits: each is accepted,
    // so what the refusals above answer is the constraint and not the operation.
    let at_the_maximum = "t".repeat(128);
    let cases: Vec<(&str, &str, Value)> = vec![
        (
            "a page size at the minimum",
            "ListOpportunities",
            json!({ "Catalog": "AWS", "MaxResults": 1 }),
        ),
        (
            "a page size at the maximum",
            "ListOpportunities",
            json!({ "Catalog": "AWS", "MaxResults": 100 }),
        ),
        (
            "a list at the number of elements it admits",
            "ListOpportunities",
            json!({ "Catalog": "AWS", "Identifier": identifiers(20) }),
        ),
        (
            "a sort order inside its value set",
            "ListOpportunities",
            json!({
                "Catalog": "AWS",
                "Sort": { "SortBy": "CreatedDate", "SortOrder": "ASCENDING" }
            }),
        ),
        (
            "a task name at its length maximum",
            "StartProspectingFromEngagementTask",
            json!({
                "Catalog": "AWS",
                "Identifiers": ["eng-0123456789abcd"],
                "TaskName": at_the_maximum,
                "ClientToken": "token-accepted-1"
            }),
        ),
    ];

    for (case, operation, body) in cases {
        let answered = call(&router, operation, &body).await;
        assert_ne!(
            answered.error_code(),
            "ValidationException",
            "case {case}: a request inside every modelled constraint must not be refused as \
             invalid, got HTTP {} with body {}",
            answered.status,
            answered.body
        );
    }
}
