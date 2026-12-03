// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for WHICH OPERATOR a `Search` filter may use on a property.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.Search`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, via the
//! harness `inference_deployment_lifecycle` declares.
//!
//! The RULE under test: `Contains` and `In` are "Only supported for text properties"
//! (`smithy_query(query="doc",shape="Filter",member="Operator")`), so a filter using one of
//! them on a property whose indexed type is NOT text is refused HTTP 400
//! `ValidationException` naming the operator, the property, that property's type and the
//! operators the type does admit — before the index is consulted, rather than answered with
//! the resources that happen to match the rest of the expression.
//!
//! The other direction the same doc states — the relational operators are "Not supported for
//! text properties" — is not an admission rule: a recorded `Search` answers `GreaterThan` on
//! a text property 200, so text simply has no ordering for the comparison to hold on
//! (`tests/all/search_resources.rs` pins that answer).

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::{error_code, message, Emulator};

/// The operators every indexed type but TEXT admits, in the order a refusal lists them.
const ORDERED_OPERATORS: &str =
    "Equals, NotEquals, LessThan, LessThanOrEqualTo, GreaterThan, GreaterThanOrEqualTo, \
     Exists, NotExists";

/// The sentence a filter whose operator the property's type does not admit is refused with.
fn unsupported(operator: &str, property: &str, indexed_type: &str, supported: &str) -> String {
    format!(
        "Operation {operator} is unsupported for {property} property of type {indexed_type}. \
         Supported Operations are [{supported}]."
    )
}

/// `Search` for `resource` with `expression`, answered as `(status, body)`.
async fn search(emulator: &Emulator, resource: &str, expression: Value) -> (u16, Value) {
    emulator
        .call(
            "Search",
            &json!({ "Resource": resource, "SearchExpression": expression }),
        )
        .await
}

/// RULE: an operator the property's indexed type does not admit is refused, naming that
/// type and the operators it admits; one the type admits is searched.
#[tokio::test]
async fn an_operator_the_property_type_does_not_admit_is_refused() {
    let emulator = Emulator::new();
    emulator
        .ok("CreateExperiment", &json!({ "ExperimentName": "admission-probe" }))
        .await;

    /// What a case expects: the refusal's message, or that the search was answered.
    enum Expect {
        Refused(String),
        Answered,
    }

    // The property types the record shapes declare
    // (`smithy_query(query="shape",shape="Experiment")`: `ExperimentName` and `DisplayName`
    // are strings, `CreationTime` and `LastModifiedTime` timestamps, `Tags` a list;
    // `smithy_query(query="shape",shape="TrainingJob")` adds `TrainingTimeInSeconds`, an
    // integer, and `EnableNetworkIsolation`, a Boolean). Rows differ along the property's
    // TYPE, the operator, the resource whose record declares the property, where in the
    // expression the filter sits, and whether the type admits the operator at all.
    let rows: Vec<(&str, &str, Value, Expect)> = vec![
        (
            "a substring operator on a timestamp property",
            "Experiment",
            json!({ "Filters": [
                { "Name": "CreationTime", "Operator": "Contains", "Value": "2026" },
            ] }),
            Expect::Refused(unsupported(
                "Contains",
                "CreationTime",
                "DATETIME",
                ORDERED_OPERATORS,
            )),
        ),
        (
            "a comma-delimited operator on a timestamp property",
            "Experiment",
            json!({ "Filters": [
                { "Name": "LastModifiedTime", "Operator": "In", "Value": "2026,2027" },
            ] }),
            Expect::Refused(unsupported(
                "In",
                "LastModifiedTime",
                "DATETIME",
                ORDERED_OPERATORS,
            )),
        ),
        (
            "a substring operator on a numeric property",
            "TrainingJob",
            json!({ "Filters": [
                { "Name": "TrainingTimeInSeconds", "Operator": "Contains", "Value": "12" },
            ] }),
            Expect::Refused(unsupported(
                "Contains",
                "TrainingTimeInSeconds",
                "NUMBER",
                ORDERED_OPERATORS,
            )),
        ),
        (
            "a substring operator on a Boolean property",
            "TrainingJob",
            json!({ "Filters": [
                { "Name": "EnableNetworkIsolation", "Operator": "Contains", "Value": "tru" },
            ] }),
            Expect::Refused(unsupported(
                "Contains",
                "EnableNetworkIsolation",
                "BOOLEAN",
                ORDERED_OPERATORS,
            )),
        ),
        (
            "an ordering operator on a text property",
            "Experiment",
            json!({ "Filters": [
                { "Name": "ExperimentName", "Operator": "GreaterThan", "Value": "a" },
            ] }),
            Expect::Answered,
        ),
        (
            "an ordering operator on another text property",
            "Experiment",
            json!({ "Filters": [
                { "Name": "DisplayName", "Operator": "LessThanOrEqualTo", "Value": "z" },
            ] }),
            Expect::Answered,
        ),
        (
            "an ordering operator on a text property of another record shape",
            "TrainingJob",
            json!({ "Filters": [
                { "Name": "TrainingJobStatus", "Operator": "GreaterThanOrEqualTo", "Value": "C" },
            ] }),
            Expect::Answered,
        ),
        (
            // The rule holds wherever the filter sits: a nested filter's own filters are
            // weighed the same way.
            "a substring operator on a timestamp property inside a nested filter",
            "Experiment",
            json!({ "NestedFilters": [{
                "NestedPropertyName": "Tags",
                "Filters": [
                    { "Name": "CreationTime", "Operator": "Contains", "Value": "2026" },
                ],
            }] }),
            Expect::Refused(unsupported(
                "Contains",
                "CreationTime",
                "DATETIME",
                ORDERED_OPERATORS,
            )),
        ),
        (
            // ...and inside a sub-expression.
            "a substring operator on a timestamp property inside a sub-expression",
            "Experiment",
            json!({
                "Filters": [{ "Name": "ExperimentName", "Operator": "Exists" }],
                "SubExpressions": [{ "Filters": [
                    { "Name": "CreationTime", "Operator": "Contains", "Value": "2026" },
                ] }],
            }),
            Expect::Refused(unsupported(
                "Contains",
                "CreationTime",
                "DATETIME",
                ORDERED_OPERATORS,
            )),
        ),
        (
            "an ordering operator on a timestamp property",
            "Experiment",
            json!({ "Filters": [
                { "Name": "CreationTime", "Operator": "GreaterThan", "Value": "2000-01-01T00:00:00" },
            ] }),
            Expect::Answered,
        ),
        (
            "an equality operator on a text property",
            "Experiment",
            json!({ "Filters": [
                { "Name": "ExperimentName", "Operator": "Equals", "Value": "admission-probe" },
            ] }),
            Expect::Answered,
        ),
        (
            "a substring operator on a text property",
            "Experiment",
            json!({ "Filters": [
                { "Name": "ExperimentName", "Operator": "Contains", "Value": "probe" },
            ] }),
            Expect::Answered,
        ),
        (
            "an existence operator on a timestamp property",
            "Experiment",
            json!({ "Filters": [{ "Name": "CreationTime", "Operator": "Exists" }] }),
            Expect::Answered,
        ),
        (
            // A property whose type the model does not state — a tag addressed by key, and
            // a member inside a structure — admits every modelled operator: what such a
            // filter compares is a value nested inside the member it names.
            "a substring operator on a tag addressed by key",
            "Experiment",
            json!({ "Filters": [
                { "Name": "Tags.team", "Operator": "Contains", "Value": "resear" },
            ] }),
            Expect::Answered,
        ),
        (
            "an ordering operator on a member inside a structure",
            "TrainingJob",
            json!({ "Filters": [
                {
                    "Name": "ResourceConfig.InstanceCount",
                    "Operator": "GreaterThanOrEqualTo",
                    "Value": "1",
                },
            ] }),
            Expect::Answered,
        ),
    ];

    for (case, resource, expression, expected) in rows {
        let (status, answered) = search(&emulator, resource, expression).await;
        match expected {
            Expect::Refused(expected_message) => {
                assert_eq!(
                    (
                        status,
                        error_code(&answered).as_str(),
                        message(&answered).as_str()
                    ),
                    (400, "ValidationException", expected_message.as_str()),
                    "case {case:?}: expected 400 ValidationException \
                     {expected_message:?}, got {status} with {answered}"
                );
            }
            Expect::Answered => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: an admitted operator is searched, got {status} with \
                     {answered}"
                );
            }
        }
    }
}
