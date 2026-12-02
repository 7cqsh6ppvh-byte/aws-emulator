// SPDX-License-Identifier: CC0-1.0

//! The clause a parameter DESCRIBE states for a filter VALUE outside the band its element
//! shape holds one to: ONE clause at the VALUES member that holds the elements, naming the
//! whole band a value has to satisfy, rather than one at the offending element naming the one
//! bound it broke.
//!
//! That grouping is how this service states a constraint its collection's ELEMENTS broke
//! wherever a filter carries values, so the rows below span what it generalises over: which of
//! the two filter members carried the list (the `ParameterFilters` of the current filter and
//! the deprecated `Filters`), which bound of the band the value broke (the floor and the
//! ceiling), and which position in the list the offending value sits at.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — so the sentence asserted here is the one a client reads.

use serde_json::{json, Value};

use crate::parameter_store::{call, error_code, error_message, router};

/// The band `ParameterStringFilterValue` and `ParametersFilterValue` each hold a filter value
/// to (`smithy_query(query="shape", shape="ParameterStringFilterValueList")` and
/// `smithy_query(query="shape", shape="ParametersFilterValueList")`: both members target a
/// value shape of `length 1..1024`), written out here rather than read from the crate so the
/// bounds themselves are what the assertions check.
const MIN_FILTER_VALUE: usize = 1;

/// See [`MIN_FILTER_VALUE`].
const MAX_FILTER_VALUE: usize = 1024;

/// The requirement a clause states at the VALUES member for a constraint its elements broke:
/// the element shape's whole band, the ceiling before the floor.
fn element_band() -> String {
    format!(
        "Member must satisfy constraint: [Member must have length less than or equal to \
         {MAX_FILTER_VALUE}, Member must have length greater than or equal to \
         {MIN_FILTER_VALUE}]"
    )
}

/// RULE: a filter value outside the band is ONE clause at the member that holds the values,
/// naming the whole band.
#[tokio::test]
async fn a_filter_value_outside_its_band_is_stated_at_the_values_member() {
    let router = router();
    let too_long = "v".repeat(MAX_FILTER_VALUE + 1);

    // (case, the request, the member the clause is stated at)
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "a value short of the floor, in the current filter",
            json!({ "ParameterFilters": [{ "Key": "Name", "Values": [""] }] }),
            "parameterFilters.1.member.values",
        ),
        (
            "a value past the ceiling, in the current filter",
            json!({ "ParameterFilters": [{ "Key": "Name", "Values": [&too_long] }] }),
            "parameterFilters.1.member.values",
        ),
        (
            "the same, at the SECOND value of the list",
            json!({
                "ParameterFilters": [{ "Key": "Name", "Values": ["/held", &too_long] }],
            }),
            "parameterFilters.1.member.values",
        ),
        (
            "the same, in the SECOND filter of the list",
            json!({
                "ParameterFilters": [
                    { "Key": "Type", "Values": ["String"] },
                    { "Key": "Name", "Values": [""] },
                ],
            }),
            "parameterFilters.2.member.values",
        ),
        (
            "a value short of the floor, in the deprecated filter",
            json!({ "Filters": [{ "Key": "Name", "Values": [""] }] }),
            "filters.1.member.values",
        ),
        (
            "a value past the ceiling, in the deprecated filter",
            json!({ "Filters": [{ "Key": "Name", "Values": [&too_long] }] }),
            "filters.1.member.values",
        ),
    ];

    for (case, body, member) in rows {
        let (status, response) = call(&router, "DescribeParameters", &body).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        let stated = error_message(&response);
        let expected_tail = format!("at '{member}' failed to satisfy constraint: {}", element_band());
        assert!(
            stated.starts_with("1 validation error detected: Value ")
                && stated.ends_with(&expected_tail),
            "case {case:?}: expected one clause ending {expected_tail:?}, got {stated:?}"
        );
    }

    // A value AT either published bound is inside the band, so the read is served.
    for (case, value) in [
        ("a value at the floor", "v".repeat(MIN_FILTER_VALUE)),
        ("a value at the ceiling", "v".repeat(MAX_FILTER_VALUE)),
    ] {
        let (status, response) = call(
            &router,
            "DescribeParameters",
            &json!({ "ParameterFilters": [{ "Key": "Name", "Values": [value] }] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a value inside the band is served, got {status} {response}"
        );
    }
}
