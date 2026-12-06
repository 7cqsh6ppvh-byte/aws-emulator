// SPDX-License-Identifier: CC0-1.0

//! A `QueryRadius` bounds the distance a ReverseGeocode result REPORTS, so it can
//! only ever ADD results to the ones a reverse geocode of the same position
//! answers with when no radius is asked for.
//!
//! "The maximum distance in meters from the QueryPosition from which a result will
//! be returned" (`ReverseGeocodeRequest$QueryRadius`) is a bound on the one
//! distance the caller can see: the `Distance` the result carries, which is zero
//! for a result whose own `MapView` encloses the queried position. A place that is
//! zero metres from the position is therefore inside every radius in the modeled
//! range, so no radius may drop it.
//!
//! Each test is a TABLE whose rows differ along what the rule generalises over:
//! the queried position (four continents, both hemispheres, inside and outside
//! the catalog's coverage) and the radius asked for (the published minimum of the
//! modeled range, two values in between, and its published maximum).

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::places_catalog::{distance, items, text, Emulator};

/// The path ReverseGeocode is bound to (`@http(POST /v2/reverse-geocode)`).
const REVERSE_GEOCODE: &str = "/v2/reverse-geocode";

/// Radii inside the modeled `QueryRadius` range (`DistanceMeters`,
/// `range 1..21000000`), ASCENDING: its published minimum, three values in
/// between — one of them the radius the issue was filed with — and its published
/// maximum.
const RADII: [i64; 5] = [1, 50, 1_000, 100_000, 21_000_000];

/// Positions to reverse geocode: city centres the catalog covers at several
/// granularities, rural points between places, and open water the catalog holds no
/// place data for.
const POSITIONS: [(&str, [f64; 2]); 7] = [
    ("space-needle", [-122.349_3, 47.620_5]),
    ("seattle-downtown", [-122.330_062, 47.603_832]),
    ("washington-dc", [-77.036_560, 38.897_957]),
    ("paris", [2.352_222, 48.856_613]),
    ("crimea", [33.859_39, 45.714_2]),
    ("rural-kansas", [-100.000_0, 38.500_0]),
    ("south-pacific", [-140.0, -30.0]),
];

/// The result items of one reverse geocode, with a radius when `radius` names one.
async fn reverse_geocode(
    emulator: &Emulator,
    case: &str,
    query: [f64; 2],
    radius: Option<i64>,
) -> Vec<Value> {
    let mut request = json!({"QueryPosition": [query[0], query[1]], "MaxResults": 100});
    if let Some(radius) = radius {
        request["QueryRadius"] = json!(radius);
    }
    let body = emulator.post_ok(case, REVERSE_GEOCODE, &request).await;
    items(&body)
}

/// The `PlaceId`s of a set of items.
fn ids(returned: &[Value]) -> BTreeSet<String> {
    returned.iter().map(|item| text(item, "PlaceId")).collect()
}

/// The `Distance` reported for one `PlaceId`, or `None` when it is absent.
fn reported(returned: &[Value], place_id: &str) -> Option<i64> {
    returned
        .iter()
        .find(|item| text(item, "PlaceId") == place_id)
        .map(distance)
}

/// A `QueryRadius` never removes a result the same query answers with when no
/// radius is asked for: those results are zero metres away by the metric the
/// response reports, so they are inside every radius — and they come back at the
/// same `Distance` of zero.
#[tokio::test]
async fn a_radius_keeps_every_result_a_radiusless_query_returns() {
    let emulator = Emulator::new();
    // Positions whose unbounded answer is non-empty, so the table cannot pass by
    // never reaching the rule.
    let mut covered = 0_usize;
    for (case, query) in POSITIONS {
        let unbounded = reverse_geocode(&emulator, case, query, None).await;
        if !unbounded.is_empty() {
            covered += 1;
        }
        for item in &unbounded {
            assert_eq!(
                distance(item),
                0,
                "case {case}: a result of a query with no radius covers the position, \
                 so it is zero metres away; got {} for {:?}",
                distance(item),
                text(item, "Title")
            );
        }
        for radius in RADII {
            let case = format!("{case}-radius-{radius}");
            let bounded = reverse_geocode(&emulator, &case, query, Some(radius)).await;
            let bounded_ids = ids(&bounded);
            for item in &unbounded {
                let place_id = text(item, "PlaceId");
                assert!(
                    bounded_ids.contains(&place_id),
                    "case {case}: this result is zero metres from the queried \
                     position, so a radius of {radius} must keep it; got {:?}",
                    bounded_ids
                );
                assert_eq!(
                    reported(&bounded, &place_id),
                    Some(0),
                    "case {case}: the result must report the same zero distance under \
                     a radius, got {:?} for {:?}",
                    reported(&bounded, &place_id),
                    text(item, "Title")
                );
            }
        }
    }
    assert!(
        covered >= 3,
        "case table: the rows must reach positions the catalog covers, or the table \
         never tests the rule; got {covered}"
    );
}

/// Every result a bounded query returns reports a `Distance` within the radius
/// asked for — the bound is applied to the number the response carries.
#[tokio::test]
async fn every_bounded_result_reports_a_distance_inside_the_radius() {
    let emulator = Emulator::new();
    for (case, query) in POSITIONS {
        for radius in RADII {
            let case = format!("{case}-radius-{radius}");
            for item in reverse_geocode(&emulator, &case, query, Some(radius)).await {
                assert!(
                    distance(&item) <= radius,
                    "case {case}: a result outside the radius must not be reported; \
                     got {} m for {:?}",
                    distance(&item),
                    text(&item, "Title")
                );
            }
        }
    }
}

/// Widening the radius only ADDS results: the answers of one position grow with
/// the bound, because the bound is a bound on the reported distance and nothing
/// else selects.
#[tokio::test]
async fn a_wider_radius_only_adds_results() {
    let emulator = Emulator::new();
    for (case, query) in POSITIONS {
        let mut previous: Option<(i64, BTreeSet<String>)> = None;
        for radius in RADII {
            let case = format!("{case}-radius-{radius}");
            let returned = reverse_geocode(&emulator, &case, query, Some(radius)).await;
            let returned_ids = ids(&returned);
            if let Some((narrower, narrower_ids)) = &previous {
                assert!(
                    narrower_ids.is_subset(&returned_ids),
                    "case {case}: a radius of {radius} must keep everything a radius \
                     of {narrower} returned; {narrower_ids:?} is not inside \
                     {returned_ids:?}"
                );
            }
            previous = Some((radius, returned_ids));
        }
    }
}
