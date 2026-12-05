// SPDX-License-Identifier: CC0-1.0

//! The COORDINATE contract every caller-supplied coordinate member is held to.
//!
//! Each coordinate this model carries is documented in World Geodetic System
//! (WGS 84) degrees — a `Position` as `[longitude, latitude]`
//! (`FilterCircle$Center`), a `BoundingBox` as the two corners `[{westward lng},
//! {southern lat}, {eastward lng}, {northern lat}]` (`AutocompleteFilter$BoundingBox`)
//! — so a longitude outside [-180, 180], a latitude outside [-90, 90] or a
//! non-finite double is no coordinate: the request is refused with the modelled
//! `ValidationException` (HTTP 400) instead of being answered over an area that
//! means nothing.
//!
//! The rows differ along what the rule generalises over: the MEMBER the coordinate
//! arrived on (`BiasPosition`, `QueryPosition`, `Filter.Circle.Center`,
//! `Filter.BoundingBox`), the OPERATION it arrived at, which coordinate of the
//! member is out of range (either corner of a box, longitude or latitude), and the
//! direction and distance it left the range by — each published bound itself,
//! being a coordinate, is answered.

use serde_json::{json, Value};

use crate::places_catalog::{assert_success, Call, Emulator, WORLD_BOX};

/// The error code every refusal this service serves carries
/// (`ValidationException`, `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// `ValidationException$Message`, bound to the JSON member `message`.
fn message(call: &Call) -> String {
    crate::places_catalog::text(&call.json(), "message")
}

/// `ValidationException$FieldList` names, in the order the response serves them.
fn field_names(call: &Call) -> Vec<String> {
    call.json()
        .get("fieldList")
        .and_then(Value::as_array)
        .map(|fields| {
            fields
                .iter()
                .map(|field| crate::places_catalog::text(field, "name"))
                .collect()
        })
        .unwrap_or_default()
}

/// The sentence this service words the coordinate rule with for `member`: the
/// single-quoted member at fault followed by the range it had to be in.
fn coordinate_rule(member: &str) -> String {
    format!(
        "'{member}' must be in World Geodetic System (WGS 84) format: longitude \
         within [-180, 180] and latitude within [-90, 90]"
    )
}

/// A `QueryPosition` inside the range, for the operations that require one and are
/// here to be refused on a different member.
const SEATTLE: [f64; 2] = [-122.3493, 47.6205];

/// Assert one refusal: HTTP 400, the modelled error code, the rule stated for the
/// member at fault, and that member named in the `FieldList`.
fn assert_refused_on(case: &str, call: &Call, member: &str) {
    assert_eq!(
        call.status,
        400,
        "case {case}: a coordinate outside the WGS 84 range is client input the \
         service refuses, got {} with {}",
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
        coordinate_rule(member),
        "case {case}: expected the coordinate rule stated for {member}, got {:?}",
        message(call)
    );
    assert_eq!(
        field_names(call),
        vec![member.to_string()],
        "case {case}: expected the field list to name {member}, got {:?}",
        field_names(call)
    );
}

/// Every operation a `Filter.BoundingBox` can arrive at, with `area` as its search
/// area: `(case, path, body)`.
fn box_requests(area: &Value) -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "autocomplete",
            "/v2/autocomplete",
            json!({"QueryText": "Pari", "Filter": {"BoundingBox": area}}),
        ),
        (
            "suggest",
            "/v2/suggest",
            json!({"QueryText": "Pari", "Filter": {"BoundingBox": area}}),
        ),
        (
            "search-text",
            "/v2/search-text",
            json!({"QueryText": "Paris", "Filter": {"BoundingBox": area}}),
        ),
        (
            "search-nearby",
            "/v2/search-nearby",
            json!({
                "QueryPosition": SEATTLE,
                "Filter": {"BoundingBox": area},
            }),
        ),
    ]
}

/// A `Filter.BoundingBox` whose corners are not WGS 84 coordinates is refused,
/// whichever operation it arrives at — the same contract a `BiasPosition` or a
/// filter circle's centre is held to — rather than answered over the whole catalog.
///
/// The rows differ along WHICH of the box's four doubles leaves the range and by
/// how far: one past each published bound of longitude and latitude, in the
/// `[west, south]` corner and in the `[east, north]` corner, and absurdly far out.
#[tokio::test]
async fn a_bounding_box_corner_outside_the_wgs84_range_is_refused() {
    let emulator = Emulator::new();
    // `[west, south, east, north]`, one double out of range per row.
    for (case, area) in [
        ("west-past-the-antimeridian", [-180.000_001_f64, -10.0, 10.0, 10.0]),
        ("east-past-the-antimeridian", [-10.0, -10.0, 180.000_001, 10.0]),
        ("south-past-the-pole", [-10.0, -90.000_001, 10.0, 10.0]),
        ("north-past-the-pole", [-10.0, -10.0, 10.0, 90.000_001]),
        ("far-out-in-every-double", [-500.0, -500.0, 500.0, 500.0]),
        ("longitudes-a-whole-turn-out", [1.0e9, 0.0, 1.000_000_001e9, 1.0]),
    ] {
        for (operation, path, body) in box_requests(&json!(area)) {
            let case = format!("{case}-{operation}");
            let call = emulator.post(path, &body).await;
            assert_refused_on(&case, &call, "Filter.BoundingBox");
        }
    }
}

/// A box whose corners ARE coordinates is answered, including each published bound
/// itself and a box that crosses the antimeridian (west east of east), so the
/// refusals above are the range and nothing wider.
#[tokio::test]
async fn a_bounding_box_of_real_coordinates_is_answered() {
    let emulator = Emulator::new();
    for (case, area) in [
        ("the-whole-world", WORLD_BOX),
        ("at-the-western-and-southern-bounds", [-180.0, -90.0, 0.0, 0.0]),
        ("at-the-eastern-and-northern-bounds", [0.0, 0.0, 180.0, 90.0]),
        ("across-the-antimeridian", [170.0, -10.0, -170.0, 10.0]),
        ("a-degenerate-point-box", [2.3522, 48.8566, 2.3522, 48.8566]),
    ] {
        for (operation, path, body) in box_requests(&json!(area)) {
            let case = format!("{case}-{operation}");
            let call = emulator.post(path, &body).await;
            assert_success(&case, &call);
        }
    }
}

/// A `Filter.BoundingBox` that is not four doubles long breaks the modelled
/// `@length 4..4` and is still told THAT rule: the coordinate rule above is about
/// the values, so it does not swallow the length one.
#[tokio::test]
async fn a_bounding_box_of_the_wrong_length_is_told_the_length_rule() {
    let emulator = Emulator::new();
    for (case, area, expected) in [
        (
            "three-doubles",
            json!([-10.0, -10.0, 10.0]),
            "'Filter.BoundingBox' must have a length of at least 4",
        ),
        (
            "five-doubles",
            json!([-10.0, -10.0, 10.0, 10.0, 10.0]),
            "'Filter.BoundingBox' must have a length of at most 4",
        ),
    ] {
        for (operation, path, body) in box_requests(&area) {
            let case = format!("{case}-{operation}");
            let call = emulator.post(path, &body).await;
            assert_eq!(
                call.status,
                400,
                "case {case}: expected HTTP 400, got {} with {}",
                call.status,
                String::from_utf8_lossy(&call.body)
            );
            assert_eq!(
                message(&call),
                expected,
                "case {case}: expected the length rule {expected:?}, got {:?}",
                message(&call)
            );
        }
    }
}

/// A `Filter.BoundingBox` whose doubles are NON-FINITE — the `NaN` / `Infinity`
/// spellings a JSON double carries on the wire — names no area either: it is
/// refused rather than answered with the empty result an incomparable coordinate
/// would silently produce.
#[tokio::test]
async fn a_bounding_box_of_non_finite_doubles_is_refused() {
    let emulator = Emulator::new();
    for (case, area) in [
        ("all-nan", json!(["NaN", "NaN", "NaN", "NaN"])),
        (
            "infinite-corners",
            json!(["-Infinity", "-Infinity", "Infinity", "Infinity"]),
        ),
        ("one-nan-corner", json!([-10.0, -10.0, "NaN", 10.0])),
    ] {
        for (operation, path, body) in box_requests(&area) {
            let case = format!("{case}-{operation}");
            let call = emulator.post(path, &body).await;
            assert_refused_on(&case, &call, "Filter.BoundingBox");
        }
    }
}

/// A `Position` member outside the range is told the COORDINATE rule too, not the
/// length rule its list satisfied: one contract, one sentence, whichever member a
/// coordinate arrives on.
#[tokio::test]
async fn a_position_member_outside_the_range_is_told_the_coordinate_rule() {
    let emulator = Emulator::new();
    for (case, pair) in [
        ("longitude-past-east", [180.000_001_f64, 10.0]),
        ("latitude-past-north", [10.0, 90.000_001]),
        ("far-out", [-500.0, -500.0]),
    ] {
        let rows: Vec<(&str, &str, Value)> = vec![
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
        ];
        for (member, path, body) in rows {
            let case = format!("{case}-{member}-{}", path.trim_start_matches("/v2/"));
            let call = emulator.post(path, &body).await;
            assert_refused_on(&case, &call, member);
        }
    }
}
