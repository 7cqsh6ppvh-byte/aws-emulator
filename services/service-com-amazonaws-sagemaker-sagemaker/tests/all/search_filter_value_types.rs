// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for how `Search` reads a filter's `Value` and a property's own
//! value TYPE, and for how it refuses a `NextToken` it did not issue.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, on the
//! harness `inference_deployment_lifecycle` declares.
//!
//! The RULES under test, each asserted over a TABLE of inputs rather than one call:
//!
//! * a filter on a property the record's shape declares as a TIMESTAMP carries a `Value`
//!   that names an instant — "For timestamp properties, `Value` must be an ISO 8601
//!   date-time string of the following format: `YYYY-mm-dd'T'HH:MM:SS`" (`Filter$Value`) —
//!   and one that names none is refused with HTTP 400 `ValidationException` before any
//!   resource is read, rather than answered with the resources the rest of the expression
//!   selects;
//! * a value comparison reads the SCALAR the property carries, including where the modelled
//!   value is a union of scalar alternatives and the document renders it as one tagged
//!   member (a trial component's `Parameters.<key>`, which is a
//!   `TrialComponentParameterValue` of `StringValue` or `NumberValue`);
//! * a `NextToken` `Search` issued resumes the one result set it was issued for, and one it
//!   never issued is refused with HTTP 400 `ValidationException` in `Search`'s own wording,
//!   which is not the wording this service's paginated LISTINGS refuse the same fact with.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::{error_code, message, str_field, Emulator};

/// `Search` for `resource`, with `extra` supplying the rest of the request.
async fn search(emulator: &Emulator, resource: &str, extra: Value) -> (u16, Value) {
    let mut body = json!({ "Resource": resource });
    for (member, value) in extra.as_object().expect("a JSON object of extra members") {
        body[member] = value.clone();
    }
    emulator.call("Search", &body).await
}

/// The `Results` of one answer, as the list it is.
fn results(answered: &Value) -> Vec<Value> {
    answered
        .get("Results")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("expected a Results list, got {answered}"))
}

/// The `TrialComponentName` of every record of one answer, as a set: these rules are about
/// WHICH components a comparison selects, not the order they come back in.
fn component_names(answered: &Value) -> BTreeSet<String> {
    results(answered)
        .iter()
        .map(|record| {
            let component = record
                .get("TrialComponent")
                .unwrap_or_else(|| panic!("expected a TrialComponent record, got {record}"));
            str_field(component, "TrialComponentName")
        })
        .collect()
}

/// The `ExperimentName` of every record of one answer, in the order answered.
fn experiment_names(answered: &Value) -> Vec<String> {
    results(answered)
        .iter()
        .map(|record| {
            let experiment = record
                .get("Experiment")
                .unwrap_or_else(|| panic!("expected an Experiment record, got {record}"));
            str_field(experiment, "ExperimentName")
        })
        .collect()
}

/// RULE: a filter on a timestamp-typed property carries a `Value` that names an instant, and
/// one that names none is refused `ValidationException` with the property's own name,
/// leaving the rest of the expression unevaluated.
#[tokio::test]
async fn a_timestamp_filter_value_that_names_no_instant_is_refused() {
    let emulator = Emulator::new();
    emulator
        .ok(
            "CreateExperiment",
            &json!({
                "ExperimentName": "window-probe",
                "Tags": [{ "Key": "probe-window", "Value": "open" }],
            }),
        )
        .await;
    emulator
        .ok(
            "CreateTrialComponent",
            &json!({ "TrialComponentName": "window-probe-component" }),
        )
        .await;

    /// What a case expects: the refusal's message, or how many records are answered.
    enum Expect {
        Refused(&'static str),
        Answered(usize),
    }

    // The timestamp-typed properties are the ones the record shapes declare as such
    // (`smithy_query(query="shape",shape="Experiment")` answers `CreationTime` and
    // `LastModifiedTime` as timestamps; `TrialComponent` adds `StartTime` and `EndTime`).
    // Rows differ along the resource, the timestamp property, the operator, the form of the
    // value (prose, an out-of-range date, the documented spelling, the zone-qualified one,
    // the epoch seconds the document carries) and along whether the property is a timestamp
    // at all.
    let rows: Vec<(&str, &str, Value, Expect)> = vec![
        (
            "prose where an instant belongs",
            "Experiment",
            json!({ "Filters": [
                { "Name": "Tags.probe-window", "Operator": "Equals", "Value": "open" },
                { "Name": "CreationTime", "Operator": "GreaterThan", "Value": "last-tuesday" },
            ] }),
            Expect::Refused("CreationTime cannot be parsed into a Date value."),
        ),
        (
            "a date-shaped value outside the calendar",
            "Experiment",
            json!({ "Filters": [
                {
                    "Name": "LastModifiedTime",
                    "Operator": "LessThanOrEqualTo",
                    "Value": "2026-13-45T99:00:00",
                },
            ] }),
            Expect::Refused("LastModifiedTime cannot be parsed into a Date value."),
        ),
        (
            "prose on a timestamp property compared for equality",
            "Experiment",
            json!({ "Filters": [
                { "Name": "CreationTime", "Operator": "Equals", "Value": "whenever" },
            ] }),
            Expect::Refused("CreationTime cannot be parsed into a Date value."),
        ),
        (
            "prose on a timestamp property of another record shape",
            "ExperimentTrialComponent",
            json!({ "Filters": [
                { "Name": "StartTime", "Operator": "LessThan", "Value": "whenever" },
            ] }),
            Expect::Refused("StartTime cannot be parsed into a Date value."),
        ),
        (
            // The nested property's own filters are validated the same way.
            "prose inside a nested filter",
            "ExperimentTrialComponent",
            json!({ "NestedFilters": [{
                "NestedPropertyName": "Parameters",
                "Filters": [
                    { "Name": "EndTime", "Operator": "GreaterThan", "Value": "whenever" },
                ],
            }] }),
            Expect::Refused("EndTime cannot be parsed into a Date value."),
        ),
        (
            "the documented spelling",
            "Experiment",
            json!({ "Filters": [
                { "Name": "CreationTime", "Operator": "GreaterThan", "Value": "2000-01-01T00:00:00" },
            ] }),
            Expect::Answered(1),
        ),
        (
            "the zone-qualified spelling",
            "Experiment",
            json!({ "Filters": [
                {
                    "Name": "CreationTime",
                    "Operator": "GreaterThanOrEqualTo",
                    "Value": "2000-01-01T00:00:00Z",
                },
            ] }),
            Expect::Answered(1),
        ),
        (
            "a well-formed bound that selects nothing",
            "Experiment",
            json!({ "Filters": [
                { "Name": "CreationTime", "Operator": "GreaterThan", "Value": "2100-01-01T00:00:00" },
            ] }),
            Expect::Answered(0),
        ),
        (
            // A timestamp is a number of seconds in the rendered document, which is the
            // other spelling the comparison reads, so it is a value that names an instant.
            "the epoch seconds the document carries",
            "Experiment",
            json!({ "Filters": [
                { "Name": "CreationTime", "Operator": "GreaterThan", "Value": "0" },
            ] }),
            Expect::Answered(1),
        ),
        (
            // `Exists` and `NotExists` "need no Value", so there is none to parse.
            "an existence operator on a timestamp property",
            "Experiment",
            json!({ "Filters": [{ "Name": "CreationTime", "Operator": "Exists" }] }),
            Expect::Answered(1),
        ),
        (
            // The rule is about TIMESTAMP properties: a text property's value is text.
            "prose on a text property",
            "Experiment",
            json!({ "Filters": [
                { "Name": "ExperimentName", "Operator": "Contains", "Value": "last-tuesday" },
            ] }),
            Expect::Answered(0),
        ),
        (
            "prose on a tag",
            "Experiment",
            json!({ "Filters": [
                { "Name": "Tags.probe-window", "Operator": "Equals", "Value": "last-tuesday" },
            ] }),
            Expect::Answered(0),
        ),
    ];

    for (case, resource, expression, expected) in rows {
        let (status, answered) =
            search(&emulator, resource, json!({ "SearchExpression": expression })).await;
        match expected {
            Expect::Refused(expected_message) => {
                assert_eq!(
                    (status, error_code(&answered).as_str(), message(&answered).as_str()),
                    (400, "ValidationException", expected_message),
                    "case {case:?}: expected 400 ValidationException {expected_message:?}, got \
                     {status} with {answered}"
                );
            }
            Expect::Answered(count) => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a value that names an instant is searched, got {status} with \
                     {answered}"
                );
                assert_eq!(
                    results(&answered).len(),
                    count,
                    "case {case:?}: expected {count} record(s), got {answered}"
                );
            }
        }
    }
}

/// RULE: a value comparison reads the scalar the property carries, including where that
/// value is rendered as one tagged member of a union of scalar alternatives — a trial
/// component's `Parameters.<key>` — so a numeric parameter answers the relational operators
/// and a string one answers the text operators.
#[tokio::test]
async fn a_tagged_scalar_property_compares_as_the_scalar_it_carries() {
    let emulator = Emulator::new();
    /// The tag every component of this case carries, so the search selects this batch.
    const BATCH: &str = "rate-bounds";
    const RATED_LOW: &str = "rate-component-low";
    const RATED_MID: &str = "rate-component-mid";
    const RATED_HIGH: &str = "rate-component-high";
    const UNRATED: &str = "rate-component-unrated";
    const STAGED: &str = "rate-component-staged";

    for (name, parameters) in [
        (RATED_LOW, json!({ "rate": { "NumberValue": 1.5 } })),
        (RATED_MID, json!({ "rate": { "NumberValue": 2.5 } })),
        (RATED_HIGH, json!({ "rate": { "NumberValue": 3.5 } })),
        (UNRATED, json!({})),
        (STAGED, json!({ "stage": { "StringValue": "pilot" } })),
    ] {
        emulator
            .ok(
                "CreateTrialComponent",
                &json!({
                    "TrialComponentName": name,
                    "Parameters": parameters,
                    "Tags": [{ "Key": "batch", "Value": BATCH }],
                }),
            )
            .await;
    }
    // Round trip: the parameter is stored as the modelled union, which is what the
    // comparison below reads through.
    let described = emulator
        .ok(
            "DescribeTrialComponent",
            &json!({ "TrialComponentName": RATED_MID }),
        )
        .await;
    assert_eq!(
        described.get("Parameters"),
        Some(&json!({ "rate": { "NumberValue": 2.5 } })),
        "case \"round trip\": the component holds the parameter it was created with, got \
         {described}"
    );

    /// One expected set of component names.
    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    // Rows differ along the property (a numeric parameter, a string one), the operator and
    // the bound, and span the inclusive and exclusive forms plus both existence operators.
    let rows: Vec<(&str, Value, BTreeSet<String>)> = vec![
        (
            "a numeric parameter exists",
            json!({ "Name": "Parameters.rate", "Operator": "Exists" }),
            set(&[RATED_LOW, RATED_MID, RATED_HIGH]),
        ),
        (
            "a numeric parameter does not exist",
            json!({ "Name": "Parameters.rate", "Operator": "NotExists" }),
            set(&[UNRATED, STAGED]),
        ),
        (
            "equal to the bound",
            json!({ "Name": "Parameters.rate", "Operator": "Equals", "Value": "2.5" }),
            set(&[RATED_MID]),
        ),
        (
            "not equal to the bound",
            json!({ "Name": "Parameters.rate", "Operator": "NotEquals", "Value": "2.5" }),
            set(&[RATED_LOW, RATED_HIGH]),
        ),
        (
            "strictly above the bound",
            json!({ "Name": "Parameters.rate", "Operator": "GreaterThan", "Value": "2.5" }),
            set(&[RATED_HIGH]),
        ),
        (
            "at or above the bound",
            json!({
                "Name": "Parameters.rate",
                "Operator": "GreaterThanOrEqualTo",
                "Value": "2.5",
            }),
            set(&[RATED_MID, RATED_HIGH]),
        ),
        (
            "strictly below the bound",
            json!({ "Name": "Parameters.rate", "Operator": "LessThan", "Value": "2.5" }),
            set(&[RATED_LOW]),
        ),
        (
            "at or below the bound",
            json!({ "Name": "Parameters.rate", "Operator": "LessThanOrEqualTo", "Value": "2.5" }),
            set(&[RATED_LOW, RATED_MID]),
        ),
        (
            "above a bound every rated component clears",
            json!({ "Name": "Parameters.rate", "Operator": "GreaterThan", "Value": "0" }),
            set(&[RATED_LOW, RATED_MID, RATED_HIGH]),
        ),
        (
            "above a bound no rated component clears",
            json!({ "Name": "Parameters.rate", "Operator": "GreaterThan", "Value": "4" }),
            BTreeSet::new(),
        ),
        (
            "an integer bound against decimal values",
            json!({ "Name": "Parameters.rate", "Operator": "LessThan", "Value": "2" }),
            set(&[RATED_LOW]),
        ),
        (
            "a string parameter equal to its value",
            json!({ "Name": "Parameters.stage", "Operator": "Equals", "Value": "pilot" }),
            set(&[STAGED]),
        ),
        (
            "a string parameter containing a substring",
            json!({ "Name": "Parameters.stage", "Operator": "Contains", "Value": "ilo" }),
            set(&[STAGED]),
        ),
        (
            // "Not supported for text properties": a string parameter has no ordering, so
            // the comparison selects nothing rather than ordering the text.
            "an ordering operator on a string parameter",
            json!({ "Name": "Parameters.stage", "Operator": "GreaterThan", "Value": "a" }),
            BTreeSet::new(),
        ),
        (
            "a numeric bound written as prose",
            json!({ "Name": "Parameters.rate", "Operator": "GreaterThan", "Value": "two" }),
            BTreeSet::new(),
        ),
    ];

    for (case, filter, expected) in rows {
        let (status, answered) = search(
            &emulator,
            "ExperimentTrialComponent",
            json!({ "SearchExpression": { "Filters": [
                { "Name": "Tags.batch", "Operator": "Equals", "Value": BATCH },
                filter,
            ] } }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the comparison is searched, got {status} with {answered}"
        );
        let actual = component_names(&answered);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the components {expected:?}, got {actual:?}"
        );
    }
}

/// RULE: a `NextToken` `Search` issued resumes the result set it was issued for, and one it
/// never issued is refused `ValidationException` in `Search`'s own wording — not the wording
/// this service's paginated listings refuse the same fact with.
#[tokio::test]
async fn a_next_token_search_never_issued_is_refused_in_its_own_wording() {
    let emulator = Emulator::new();
    let created = ["token-alpha", "token-beta", "token-gamma"];
    for name in created {
        emulator
            .ok("CreateExperiment", &json!({ "ExperimentName": name }))
            .await;
    }
    // Another result set, of another resource type, so one of the rows below can present a
    // token this service really issued for a set other than the one it is presented to.
    for name in ["token-component-one", "token-component-two"] {
        emulator
            .ok("CreateTrialComponent", &json!({ "TrialComponentName": name }))
            .await;
    }

    // The tokens this result set DOES issue walk it exactly once.
    let mut walked: Vec<String> = Vec::new();
    let mut next: Option<String> = None;
    loop {
        let mut request = json!({ "MaxResults": 1, "SortBy": "ExperimentName" });
        if let Some(token) = &next {
            request["NextToken"] = json!(token);
        }
        let (status, answered) = search(&emulator, "Experiment", request).await;
        assert_eq!(
            status, 200,
            "case \"walk\": a token this search issued resumes it, got {status} with {answered}"
        );
        walked.extend(experiment_names(&answered));
        next = answered
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if next.is_none() {
            break;
        }
    }
    walked.sort();
    assert_eq!(
        walked,
        created.iter().map(|name| (*name).to_string()).collect::<Vec<String>>(),
        "case \"walk\": the issued tokens report every experiment exactly once, got {walked:?}"
    );

    // Rows differ along the form of the token presented: one that is not of this service's
    // token encoding at all, one that is but names a resource no page boundary of this set
    // holds, and one issued for ANOTHER result set.
    let (_, other_set) = search(
        &emulator,
        "ExperimentTrialComponent",
        json!({ "MaxResults": 1 }),
    )
    .await;
    let foreign = other_set
        .get("NextToken")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("the other result set issues a token of its own, got {other_set}")
        })
        .to_string();
    let rows: Vec<(&str, String)> = vec![
        (
            "a token of no encoding this service mints",
            "c2ltMnJlYWwtZm9yZ2VkLXRva2Vu".to_string(),
        ),
        (
            "a well-formed token naming no boundary of this set",
            hex::encode("an-experiment-nobody-created".as_bytes()),
        ),
        ("a token issued for another result set", foreign),
    ];
    for (case, token) in rows {
        let (status, answered) = search(
            &emulator,
            "Experiment",
            json!({ "MaxResults": 1, "NextToken": token }),
        )
        .await;
        assert_eq!(
            (status, error_code(&answered).as_str(), message(&answered).as_str()),
            (400, "ValidationException", "Invalid or Expired NextToken"),
            "case {case:?}: expected Search's own refusal, got {status} with {answered}"
        );
    }

    // The same fact on a paginated LISTING is refused in that surface's own wording, which
    // is a different sentence: the wording belongs to the operation that answers it.
    let (status, listed) = emulator
        .call(
            "ListModels",
            &json!({ "NextToken": "c2ltMnJlYWwtZm9yZ2VkLXRva2Vu" }),
        )
        .await;
    assert_eq!(
        (status, error_code(&listed).as_str(), message(&listed).as_str()),
        (400, "ValidationException", "Invalid or expired next token"),
        "case \"a listing's own wording\": expected the listings' sentence, got {status} with \
         {listed}"
    );
}
