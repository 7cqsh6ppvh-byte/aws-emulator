// SPDX-License-Identifier: CC0-1.0

//! Which filter types a search refusal ADVERTISES, and what that list is not.
//!
//! The rule, over the whole class rather than over the one request a report cited: the
//! bracketed value set an enum clause carries is the set the SERVICE advertises for that
//! enumerated member — fixed text of the refusal, carrying nothing of the request — and that
//! set is a proper SUBSET of the enum shape's membership wherever the shape declares values
//! the surface does not advertise. For the search surface's `filters[].filterType`
//! (`SearchFilterList` of `SearchFilter`, which both `SearchListings` and `SearchFacets`
//! carry) that set is nine of the fifteen `SearchFilterType` values the model declares.
//!
//! Two halves, because a clause that lists fewer values than the model declares must not be
//! read as a narrower service:
//!
//! 1. every refusal of an unmodelled `filterType` lists exactly those nine, in one order,
//!    whatever the operation, the position of the offending entry, the length of the list or
//!    the value that was rejected;
//! 2. every filter type the model declares — the six the clause omits included — is still
//!    accepted and still filters, so the advertised list is the refusal's words and not an
//!    acceptance list.
//!
//! Every request goes through the `MultiServiceRouter`, so the protocol, the routing table
//! and the framework's input walk are all exercised end to end.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_marketplacediscovery_awsmarketplacediscovery::ops::types::{
    SEARCH_FACET_TYPE_VALUES, SEARCH_FILTER_TYPE_VALUES,
};

use crate::catalog_drilldown::{call, ok, router};
use crate::validation_message_rules::refused;

/// The filter types a search refusal advertises, in the order it lists them.
///
/// Source: the recorded `SearchListings` refusal of an unmodelled `filterType`, whose
/// accepted-value list is these nine; the model's own `SearchFilterType`
/// (`smithy_query(query="shape",shape="SearchFilterType")`, mirrored by
/// `ops::types::SEARCH_FILTER_TYPE_VALUES`) declares fifteen values and in another order.
const ADVERTISED: &[&str] = &[
    "MAX_AVERAGE_CUSTOMER_RATING",
    "FULFILLMENT_OPTION_TYPE",
    "MIN_AVERAGE_CUSTOMER_RATING",
    "PRICING_MODEL",
    "NUMBER_OF_PRODUCTS",
    "DEPLOYED_ON_AWS",
    "PUBLISHER",
    "PRICING_UNIT",
    "CATEGORY",
];

/// A filter entry, spelled once: a `filterValues` inside the member's own `@length` and
/// `@pattern`, so the only constraint a row can break is the one it is about.
fn filter(filter_type: &str, value: &str) -> Value {
    json!({ "filterType": filter_type, "filterValues": [value] })
}

/// The bracketed value set an enum clause listed, split back into its values.
fn listed(message: &str) -> Vec<&str> {
    let opening = "Member must satisfy enum value set: [";
    message
        .split_once(opening)
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(set, _)| set.split(", ").collect())
        .unwrap_or_default()
}

/// Rule 1's rows: the operation carrying the filters, the request, the offending value and
/// the member path the clause names. They differ in the search operation, in the position of
/// the offending entry (first, second, third), in the length of the list, in the other
/// members the request sets, and in the KIND of value rejected — an invented name, the
/// lower-cased spelling of a value that IS advertised, a value of this service's other
/// filter enum, a facet type that is not a filter type, and a value of an unrelated enum.
#[allow(clippy::type_complexity)]
fn refusal_rows() -> Vec<(&'static str, &'static str, Value, &'static str, &'static str)> {
    vec![
        (
            "SearchListings, an invented filter type, the only entry",
            "searchListings",
            json!({ "maxResults": 5, "filters": [filter("NOT_A_REAL_FILTER_TYPE", "x")] }),
            "NOT_A_REAL_FILTER_TYPE",
            "filters.1.member.filterType",
        ),
        (
            "SearchListings, the lower-cased spelling of an advertised type, second of two",
            "searchListings",
            json!({
                "filters": [filter("PUBLISHER", "aws-publisher"), filter("category", "security")],
            }),
            "category",
            "filters.2.member.filterType",
        ),
        (
            "SearchListings, a value of the other filter enum, third of three",
            "searchListings",
            json!({
                "maxResults": 100,
                "searchText": "data",
                "filters": [
                    filter("CATEGORY", "security"),
                    filter("PRICING_MODEL", "CONTRACT"),
                    filter("PURCHASE_OPTION_TYPE", "OFFER"),
                ],
            }),
            "PURCHASE_OPTION_TYPE",
            "filters.3.member.filterType",
        ),
        (
            "SearchFacets, a facet type that is not a filter type, the only entry",
            "searchFacets",
            json!({ "filters": [filter("AVERAGE_CUSTOMER_RATING", "4.0")] }),
            "AVERAGE_CUSTOMER_RATING",
            "filters.1.member.filterType",
        ),
        (
            "SearchFacets, a value of an unrelated enum, second of two, with a locale set",
            "searchFacets",
            json!({
                "locale": "en_US",
                "filters": [filter("CATEGORY", "security"), filter("TRUST_CENTER_SOURCE", "x")],
            }),
            "TRUST_CENTER_SOURCE",
            "filters.2.member.filterType",
        ),
        (
            "SearchFacets, the type spelled without its separators, the only entry",
            "searchFacets",
            json!({
                "searchText": "analytics",
                "filters": [filter("MAXAVERAGECUSTOMERRATING", "5.0")],
            }),
            "MAXAVERAGECUSTOMERRATING",
            "filters.1.member.filterType",
        ),
    ]
}

/// Rule 1: the clause advertises those nine filter types and no others, in that order.
#[tokio::test]
async fn a_search_filter_type_refusal_advertises_the_filter_types_the_surface_takes() {
    let router = router();
    for (case, operation, input, rejected, path) in refusal_rows() {
        let message = refused(&router, case, operation, &input).await;
        let expected = format!(
            "1 validation error detected: Value '{rejected}' at '{path}' failed to satisfy \
             constraint: Member must satisfy enum value set: [{}]",
            ADVERTISED.join(", ")
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert_eq!(
            listed(&message),
            ADVERTISED.to_vec(),
            "case {case:?}: expected the advertised set, got {message:?}"
        );
    }
}

/// Rule 1 again, from the other side: the values the model declares and the clause does NOT
/// advertise are absent from every one of those refusals.
#[tokio::test]
async fn a_refusal_advertises_none_of_the_values_the_surface_does_not_take() {
    let router = router();
    let unadvertised: Vec<&str> = SEARCH_FILTER_TYPE_VALUES
        .iter()
        .copied()
        .filter(|value| !ADVERTISED.contains(value))
        .collect();
    assert_eq!(
        unadvertised.len(),
        SEARCH_FILTER_TYPE_VALUES.len() - ADVERTISED.len(),
        "case SearchFilterType: every advertised value must be one the model declares, \
         got {ADVERTISED:?} against {SEARCH_FILTER_TYPE_VALUES:?}"
    );
    for (case, operation, input, _, _) in refusal_rows() {
        let message = refused(&router, case, operation, &input).await;
        let set = listed(&message);
        for value in &unadvertised {
            assert!(
                !set.contains(value),
                "case {case:?}: {value:?} is not advertised by this surface, got {message:?}"
            );
        }
    }
}

/// Rule 2: every filter type the model declares is accepted by both search operations,
/// including each of the six the clause does not advertise — the advertised list is the
/// refusal's fixed text, not a narrowing of what the service takes.
#[tokio::test]
async fn every_modelled_filter_type_is_accepted_whether_or_not_it_is_advertised() {
    let router = router();
    for filter_type in SEARCH_FILTER_TYPE_VALUES {
        // A value of the shape each filter takes: a rating for the two range filters, a
        // count for `NUMBER_OF_PRODUCTS`, and an identifier-shaped term for the rest — what
        // a row pins is that the filter TYPE is taken, not what it selects.
        let value = match *filter_type {
            "MIN_AVERAGE_CUSTOMER_RATING" | "MAX_AVERAGE_CUSTOMER_RATING" => "3.0",
            "NUMBER_OF_PRODUCTS" => "1",
            _ => "no-such-value",
        };
        for operation in ["searchListings", "searchFacets"] {
            let mut input = json!({ "filters": [filter(filter_type, value)] });
            if operation == "searchListings" {
                input["maxResults"] = json!(100);
            }
            let (status, body) = call(&router, operation, &input).await;
            assert_eq!(
                status, 200,
                "case {operation} {filter_type}={value}: a modelled filter type must be \
                 accepted whether or not a refusal advertises it, got {status} with {body}"
            );
        }
    }
}

/// Rule 2's teeth: a filter type the clause omits still SELECTS. Rows are the unadvertised
/// term filters whose values the catalog itself supplies, so each is driven with a value a
/// listing really carries and must narrow the result set to a non-empty subset of the
/// catalog.
#[tokio::test]
async fn a_filter_type_the_clause_omits_still_selects_listings() {
    let router = router();
    let whole = ok(&router, "searchListings", &json!({ "maxResults": 100 })).await;
    let total = count(&whole, "totalResults");
    assert!(
        total > 1,
        "case the whole catalog: the seeded catalog must hold more than one listing, got {whole}"
    );

    for (filter_type, value) in catalog_values(&router).await {
        let case = format!("{filter_type}={value}");
        let page = ok(
            &router,
            "searchListings",
            &json!({ "maxResults": 100, "filters": [filter(&filter_type, &value)] }),
        )
        .await;
        let selected = count(&page, "totalResults");
        assert!(
            selected >= 1 && selected <= total,
            "case {case}: an unadvertised filter type must select between 1 and {total} \
             listings, got {selected}"
        );
    }
}

/// A `(filterType, filterValue)` row for each unadvertised filter type the catalog itself
/// supplies values for, so no value is written by hand: `SearchFacets` reports, per facet
/// type, the values a filter of that type selects on. A filter type the model declares no
/// facet type for (`SEARCH_FACET_TYPE_VALUES`) has no such value to read and is left to the
/// acceptance rows above.
async fn catalog_values(router: &MultiServiceRouter) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = Vec::new();
    for filter_type in SEARCH_FILTER_TYPE_VALUES
        .iter()
        .filter(|value| !ADVERTISED.contains(value) && SEARCH_FACET_TYPE_VALUES.contains(value))
    {
        let facets = ok(
            router,
            "searchFacets",
            &json!({ "facetTypes": [filter_type] }),
        )
        .await;
        let values = facets
            .get("listingFacets")
            .and_then(|map| map.get(filter_type))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if let Some(value) = values.first().and_then(|facet| facet.get("value")) {
            if let Some(value) = value.as_str() {
                rows.push(((*filter_type).to_string(), value.to_string()));
            }
        }
    }
    assert!(
        !rows.is_empty(),
        "case the unadvertised filter types: the catalog must supply a value for at least \
         one of them, or this suite asserts nothing"
    );
    rows
}

/// A non-negative count a search reports.
fn count(body: &Value, member: &str) -> u64 {
    body.get(member).and_then(Value::as_u64).unwrap_or_default()
}
