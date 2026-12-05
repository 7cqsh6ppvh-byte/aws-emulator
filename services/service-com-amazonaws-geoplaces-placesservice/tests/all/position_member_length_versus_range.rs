// SPDX-License-Identifier: CC0-1.0

//! The TWO rules a caller-supplied `Position` member can break, told apart.
//!
//! Every `Position` in this model (`AutocompleteRequest$BiasPosition`,
//! `ReverseGeocodeRequest$QueryPosition`, `SearchNearbyRequest$QueryPosition`,
//! `FilterCircle$Center`, …) is a list of `Double` with `@length 2..2`, documented
//! as "World Geodetic System (WGS 84) format: [longitude, latitude]". Those are two
//! independent rules, so a refusal has to state the one the request actually broke:
//!
//! * a list that is not two doubles long breaks the modelled `@length 2..2` and is
//!   told the LENGTH rule;
//! * a two-double list whose longitude leaves [-180, 180], whose latitude leaves
//!   [-90, 90], or which is not finite, satisfies that length and breaks the
//!   COORDINATE rule, so it is told that one instead.
//!
//! The two sentences therefore differ, and a client can tell the two failures
//! apart. Each test is a TABLE whose rows differ along what the rule generalises
//! over: the member the position arrived on, the operation it arrived at, the
//! length of the list (below and above the modelled one), which coordinate of the
//! pair leaves its range and in which direction, and how far out it is — with each
//! published bound of the range itself, being a coordinate, answered.

use serde_json::{json, Value};

use crate::places_catalog::{assert_success, text, Call, Emulator};

/// The error code every refusal this service serves carries
/// (`ValidationException`, `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The exact size `Position` pins (`@length min 2 max 2`).
const POSITION_LENGTH: i64 = 2;

/// `ValidationException$Message`, bound to the JSON member `message`.
fn message(call: &Call) -> String {
    text(&call.json(), "message")
}

/// `ValidationException$FieldList` names, in the order the response serves them.
fn field_names(call: &Call) -> Vec<String> {
    call.json()
        .get("fieldList")
        .and_then(Value::as_array)
        .map(|fields| fields.iter().map(|field| text(field, "name")).collect())
        .unwrap_or_default()
}

/// The sentence the service words the modelled `@length 2..2` with, for a list that
/// is too SHORT and for one that is too long.
fn length_rule(member: &str, bound: &str) -> String {
    format!("'{member}' must have a length of at {bound} {POSITION_LENGTH}")
}

/// The sentence the service words the WGS 84 coordinate rule with: the member at
/// fault followed by the range each of its two doubles had to be in.
fn coordinate_rule(member: &str) -> String {
    format!(
        "'{member}' must be in World Geodetic System (WGS 84) format: longitude \
         within [-180, 180] and latitude within [-90, 90]"
    )
}

/// Every request member a caller-supplied `Position` arrives on, at every operation
/// that reads one, carrying `pair` as that position: `(member, path, body)`.
///
/// `QueryText` and a `Radius` are present wherever the operation requires them, so
/// each row is outside the contract on the position alone.
fn position_requests(pair: &Value) -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "BiasPosition",
            "/v2/autocomplete",
            json!({"QueryText": "Pari", "BiasPosition": pair}),
        ),
        (
            "BiasPosition",
            "/v2/suggest",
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
            "QueryPosition",
            "/v2/reverse-geocode",
            json!({"QueryPosition": pair}),
        ),
        (
            "QueryPosition",
            "/v2/search-nearby",
            json!({"QueryPosition": pair, "QueryRadius": 1000}),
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
            "/v2/suggest",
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
    ]
}

/// Assert one refusal: HTTP 400, the modelled error code, `expected` as the whole
/// message, and the member at fault named in the `FieldList`.
fn assert_refused_with(case: &str, call: &Call, member: &str, expected: &str) {
    assert_eq!(
        call.status,
        400,
        "case {case}: a position outside the contract is client input the service \
         refuses, got {} with {}",
        call.status,
        String::from_utf8_lossy(&call.body)
    );
    assert_eq!(
        call.error_code(),
        VALIDATION_EXCEPTION,
        "case {case}: expected the modelled ValidationException, got {:?}",
        call.error_code()
    );
    assert_eq!(
        message(call),
        expected,
        "case {case}: expected the message {expected:?}, got {:?}",
        message(call)
    );
    assert_eq!(
        field_names(call),
        vec![member.to_string()],
        "case {case}: expected the field list to name {member}, got {:?}",
        field_names(call)
    );
}

/// A `Position` member that is not two doubles long breaks the modelled
/// `@length 2..2` and is told THAT rule, worded by the bound it broke.
///
/// The rows differ along the length of the list — empty and one double below the
/// modelled size, three and six above it — and along the member and operation it
/// arrived on.
#[tokio::test]
async fn a_position_of_the_wrong_length_is_told_the_length_rule() {
    let emulator = Emulator::new();
    for (case, pair, bound) in [
        ("no-doubles", json!([]), "least"),
        ("one-double", json!([-122.3493]), "least"),
        ("three-doubles", json!([-122.3493, 47.6205, 10.0]), "most"),
        (
            "six-doubles",
            json!([-122.3493, 47.6205, 10.0, 11.0, 12.0, 13.0]),
            "most",
        ),
    ] {
        for (member, path, body) in position_requests(&pair) {
            let case = format!("{case}-{member}-{}", path.trim_start_matches("/v2/"));
            let call = emulator.post(path, &body).await;
            assert_refused_with(&case, &call, member, &length_rule(member, bound));
        }
    }
}

/// A `Position` member of the modelled length whose doubles are no coordinate is
/// told the COORDINATE rule — a DIFFERENT sentence from either length one, so the
/// two failures are distinguishable and neither names a rule the request kept.
///
/// The rows differ along which double leaves its range, the direction it leaves it
/// in, and how far out it is: one step past each published bound of longitude and
/// of latitude, a whole turn out, and the non-finite spellings a JSON double
/// carries on the wire.
#[tokio::test]
async fn a_position_of_the_modelled_length_outside_the_range_is_told_the_coordinate_rule() {
    let emulator = Emulator::new();
    for (case, pair) in [
        ("longitude-past-east", json!([180.000_001, 10.0])),
        ("longitude-past-west", json!([-180.000_001, 10.0])),
        ("latitude-past-north", json!([10.0, 90.000_001])),
        ("latitude-past-south", json!([10.0, -90.000_001])),
        ("longitude-a-whole-turn-out", json!([1.0e9, 10.0])),
        ("both-far-out", json!([-500.0, -500.0])),
        ("not-a-number", json!(["NaN", 10.0])),
        ("infinite-latitude", json!([10.0, "Infinity"])),
    ] {
        for (member, path, body) in position_requests(&pair) {
            let case = format!("{case}-{member}-{}", path.trim_start_matches("/v2/"));
            let call = emulator.post(path, &body).await;
            let expected = coordinate_rule(member);
            assert_refused_with(&case, &call, member, &expected);
            for bound in ["least", "most"] {
                assert_ne!(
                    expected,
                    length_rule(member, bound),
                    "case {case}: the coordinate rule must not read as the length \
                     rule a {POSITION_LENGTH}-element list kept, got {expected:?}"
                );
            }
        }
    }
}

/// A `Position` member of the modelled length whose doubles ARE coordinates is
/// answered, including each published bound of the range itself, so the two
/// refusals above are those rules and nothing wider.
#[tokio::test]
async fn a_position_of_two_real_coordinates_is_answered() {
    let emulator = Emulator::new();
    for (case, pair) in [
        ("at-the-western-and-southern-bounds", json!([-180.0, -90.0])),
        ("at-the-eastern-and-northern-bounds", json!([180.0, 90.0])),
        ("at-the-null-island-origin", json!([0.0, 0.0])),
        ("over-a-seeded-place", json!([-122.3493, 47.6205])),
    ] {
        for (member, path, body) in position_requests(&pair) {
            let case = format!("{case}-{member}-{}", path.trim_start_matches("/v2/"));
            let call = emulator.post(path, &body).await;
            assert_success(&case, &call);
        }
    }
}
