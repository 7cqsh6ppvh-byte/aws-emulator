// SPDX-License-Identifier: CC0-1.0

//! Which of a `Position` member's two contracts a refusal states.
//!
//! Every `Position` this model carries is two doubles (`@length 2..2`) documented
//! as being "in World Geodetic System (WGS 84) format: [longitude, latitude]"
//! (`FilterCircle$Center`), so a pair has TWO independent ways to be wrong, and the
//! refusal names the one the request broke:
//!
//! * a list that is not two doubles long breaks the modelled `@length`, and is told
//!   THAT, with the bound it crossed;
//! * a two-double list outside the WGS 84 range — or a non-finite one — satisfies
//!   that `@length` and breaks the coordinate contract, and is told the RANGE it
//!   had to be in.
//!
//! The range rule itself is driven over out-of-range coordinates in
//! `coordinate_member_range`; these suites cover the dimensions that separate the
//! two contracts — a non-finite pair, a pair AT each published bound, and a list of
//! the wrong length — over every `(member, operation)` pair a position arrives on.

use serde_json::{json, Value};

use crate::places_catalog::{assert_member_refusal, assert_success, coordinate_rule, Emulator};

/// Every `(member, operation)` pair a `Position` can arrive on, each as a request
/// whose only questionable value is that position: `(member, path, body)`.
///
/// `QueryPosition` is `@required` on ReverseGeocode and SearchNearby;
/// `BiasPosition` is optional on Autocomplete, Geocode, SearchText and Suggest;
/// `Filter.Circle.Center` is `@required` inside the `FilterCircle` that
/// Autocomplete, SearchText and Suggest declare (SearchNearby's and Geocode's
/// filters declare no circle).
fn position_requests(pair: &Value) -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "QueryPosition",
            "/v2/reverse-geocode",
            json!({"QueryPosition": pair}),
        ),
        (
            "QueryPosition",
            "/v2/search-nearby",
            json!({"QueryPosition": pair}),
        ),
        (
            "BiasPosition",
            "/v2/autocomplete",
            json!({"QueryText": "Pari", "BiasPosition": pair}),
        ),
        (
            "BiasPosition",
            "/v2/geocode",
            json!({"QueryText": "Paris", "BiasPosition": pair}),
        ),
        (
            "BiasPosition",
            "/v2/search-text",
            json!({"QueryText": "Paris", "BiasPosition": pair}),
        ),
        (
            "BiasPosition",
            "/v2/suggest",
            json!({"QueryText": "Pari", "BiasPosition": pair}),
        ),
        (
            "Filter.Circle.Center",
            "/v2/autocomplete",
            json!({
                "QueryText": "Pari",
                "Filter": {"Circle": {"Center": pair, "Radius": 1000}},
            }),
        ),
        (
            "Filter.Circle.Center",
            "/v2/search-text",
            json!({
                "QueryText": "Paris",
                "Filter": {"Circle": {"Center": pair, "Radius": 1000}},
            }),
        ),
        (
            "Filter.Circle.Center",
            "/v2/suggest",
            json!({
                "QueryText": "Pari",
                "Filter": {"Circle": {"Center": pair, "Radius": 1000}},
            }),
        ),
    ]
}

/// The operation a request went to, for naming a case.
fn operation_of(path: &str) -> &str {
    path.trim_start_matches("/v2/")
}

/// A pair of NON-FINITE doubles — the `NaN` / `Infinity` spellings a JSON double
/// carries on the wire — is no coordinate either: it satisfies the modelled
/// `@length 2..2` and earns the RANGE rule, rather than an answer ranked by a
/// distance nothing can compare.
#[tokio::test]
async fn a_non_finite_position_is_refused_with_the_coordinate_rule() {
    let emulator = Emulator::new();
    for (case, pair) in [
        ("both-not-a-number", json!(["NaN", "NaN"])),
        ("positive-infinity", json!(["Infinity", "Infinity"])),
        ("negative-infinity", json!(["-Infinity", "-Infinity"])),
        ("a-finite-longitude-and-nan-latitude", json!([10.0, "NaN"])),
        (
            "an-infinite-longitude-and-finite-latitude",
            json!(["Infinity", 10.0]),
        ),
    ] {
        for (member, path, body) in position_requests(&pair) {
            let case = format!("{case}-{member}-{}", operation_of(path));
            let call = emulator.post(path, &body).await;
            assert_member_refusal(&case, &call, member, &coordinate_rule(member));
        }
    }
}

/// A pair INSIDE the range is answered, each published bound of longitude and
/// latitude included, so the coordinate refusals are the WGS 84 range and nothing
/// wider.
#[tokio::test]
async fn a_position_at_a_published_bound_is_answered() {
    let emulator = Emulator::new();
    for (case, pair) in [
        ("the-null-island-origin", [0.0_f64, 0.0]),
        ("at-the-western-and-southern-bounds", [-180.0, -90.0]),
        ("at-the-eastern-and-northern-bounds", [180.0, 90.0]),
        ("just-inside-the-eastern-bound", [179.999_999, 0.0]),
        ("a-seeded-place-position", [-122.3493, 47.6205]),
    ] {
        for (member, path, body) in position_requests(&json!(pair)) {
            let case = format!("{case}-{member}-{}", operation_of(path));
            let call = emulator.post(path, &body).await;
            assert_success(&case, &call);
        }
    }
}

/// A `Position` that is NOT two doubles long breaks the modelled `@length 2..2` and
/// is told THAT rule, with the bound it crossed, in the message and in its
/// `FieldList` entry: the coordinate rule is about the values of a well-formed
/// pair, so it does not swallow the length one.
#[tokio::test]
async fn a_position_of_the_wrong_length_is_told_the_length_rule() {
    let emulator = Emulator::new();
    for (case, pair, rule) in [
        (
            "one-double",
            json!([-122.3493]),
            "must have a length of at least 2",
        ),
        ("empty", json!([]), "must have a length of at least 2"),
        (
            "three-doubles",
            json!([-122.3493, 47.6205, 10.0]),
            "must have a length of at most 2",
        ),
    ] {
        for (member, path, body) in position_requests(&pair) {
            let case = format!("{case}-{member}-{}", operation_of(path));
            let call = emulator.post(path, &body).await;
            assert_member_refusal(&case, &call, member, &format!("'{member}' {rule}"));
        }
    }
}
