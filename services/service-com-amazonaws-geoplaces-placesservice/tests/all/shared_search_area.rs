// SPDX-License-Identifier: CC0-1.0

//! The ONE way this service applies the search AREA a request names.
//!
//! `BiasPosition`, `Filter.BoundingBox` and `Filter.Circle` are modelled the same
//! way wherever they appear (`AutocompleteRequest$BiasPosition`,
//! `SuggestFilter$BoundingBox`, `SearchTextFilter$Circle`,
//! `SearchNearbyFilter$BoundingBox`, `GeocodeRequest$BiasPosition`), so every
//! operation that declares them applies them identically: a box keeps the matches
//! whose `Position` lies inside it, a circle keeps the matches within `Radius`
//! metres of `Center`, the reference POSITION a request names — a `BiasPosition`, a
//! circle's `Center`, a `QueryPosition` searched around — is the point each result's
//! `Distance` is measured from, and a coordinate that is no coordinate is refused
//! naming the member it arrived on.
//!
//! Each test is a TABLE whose rows differ along what the rule generalises over: the
//! OPERATION the area arrived at, which member of the group named it, the size and
//! placement of the area, and how the value breaks the coordinate contract — never
//! one recorded request's shape. Every expectation is derived from the catalog the
//! emulator serves and from what the same operation answers over an area that
//! excludes nothing, so no row asserts a figure typed out by hand.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::places_catalog::{distance, items, text, Call, Emulator, Place, WORLD_BOX};

/// The query every row drives: the catalog seeds several branches of this chain,
/// spread across a city, so an area really SELECTS among the matches instead of
/// admitting the single place a unique name matches.
const QUERY: &str = "STARBUCKS";

/// `SuggestResultItemType$Place`, the suggestion kind that carries a place.
const SUGGEST_ITEM_PLACE: &str = "Place";

/// The wire error code of the refusal every one of these operations models for a
/// bad request (`ValidationException`, `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The top of `FilterCircle$Radius` (`range 1..21000000`): a radius that reaches
/// every place on the planet from anywhere.
const RADIUS_MAX: i64 = 21_000_000;

/// One operation that applies the search area a request names, and how to drive and
/// read it.
#[derive(Clone, Copy)]
struct AreaOperation {
    /// The operation, as a case name spells it.
    name: &'static str,
    /// Its route, from this crate's `OPERATIONS.md`.
    path: &'static str,
    /// Suggest reports a place under `SuggestResultItem$Place`; the others report
    /// its members on the result item itself.
    nested_place: bool,
    /// The top of this operation's own modelled `MaxResults` range — Autocomplete's
    /// is `range 1..20`, its siblings' `range 1..100` — so every row asks for as
    /// much as its operation may report.
    max_results: i64,
    /// Whether the query is free-form `QueryText`. SearchNearby names no query: it
    /// searches around a `@required` `QueryPosition`.
    takes_query_text: bool,
}

/// Autocomplete, whose `MaxResults` ceiling is its own (`range 1..20`).
const AUTOCOMPLETE: AreaOperation = AreaOperation {
    name: "autocomplete",
    path: "/v2/autocomplete",
    nested_place: false,
    max_results: 20,
    takes_query_text: true,
};

const SUGGEST: AreaOperation = AreaOperation {
    name: "suggest",
    path: "/v2/suggest",
    nested_place: true,
    max_results: 100,
    takes_query_text: true,
};

const SEARCH_TEXT: AreaOperation = AreaOperation {
    name: "search-text",
    path: "/v2/search-text",
    nested_place: false,
    max_results: 100,
    takes_query_text: true,
};

const SEARCH_NEARBY: AreaOperation = AreaOperation {
    name: "search-nearby",
    path: "/v2/search-nearby",
    nested_place: false,
    max_results: 100,
    takes_query_text: false,
};

const GEOCODE: AreaOperation = AreaOperation {
    name: "geocode",
    path: "/v2/geocode",
    nested_place: false,
    max_results: 100,
    takes_query_text: true,
};

/// Every operation whose filter declares a `BoundingBox`.
const BOX_OPERATIONS: [AreaOperation; 4] = [AUTOCOMPLETE, SUGGEST, SEARCH_TEXT, SEARCH_NEARBY];

/// Every operation whose filter declares a `Circle`.
const CIRCLE_OPERATIONS: [AreaOperation; 3] = [AUTOCOMPLETE, SUGGEST, SEARCH_TEXT];

/// Every operation that declares a `BiasPosition`.
const BIAS_OPERATIONS: [AreaOperation; 4] = [AUTOCOMPLETE, SUGGEST, SEARCH_TEXT, GEOCODE];

/// The catalog records the query names, in catalog order; the first is where every
/// area below is anchored.
fn branches(emulator: &Emulator) -> Vec<Place> {
    let found: Vec<Place> = emulator
        .catalog()
        .into_iter()
        .filter(|place| place.name == QUERY)
        .collect();
    assert!(
        found.len() >= 3,
        "the catalog seeds several {QUERY} branches to select among, got {}",
        found.len()
    );
    found
}

/// `Filter.BoundingBox`, as a request names it.
fn box_area(area: [f64; 4]) -> Value {
    json!({"Filter": {"BoundingBox": area}})
}

/// `Filter.Circle`, as a request names it.
fn circle_area(center: [f64; 2], radius: i64) -> Value {
    json!({"Filter": {"Circle": {"Center": center, "Radius": radius}}})
}

/// `BiasPosition`, as a request names it.
fn bias_area(position: [f64; 2]) -> Value {
    json!({"BiasPosition": position})
}

/// A box a thousandth of a degree either side of `position`.
fn pinpoint(position: [f64; 2]) -> [f64; 4] {
    [
        position[0] - 0.001,
        position[1] - 0.001,
        position[0] + 0.001,
        position[1] + 0.001,
    ]
}

/// `position` moved one degree of longitude west, so an area anchored there has the
/// same shape somewhere the anchor is not.
fn one_degree_west(position: [f64; 2]) -> [f64; 2] {
    [position[0] - 1.0, position[1]]
}

/// Is `position` inside the `[west, south, east, north]` box? A box whose west lies
/// east of its east spans the antimeridian, so longitude wraps.
fn inside(area: [f64; 4], position: [f64; 2]) -> bool {
    let [west, south, east, north] = area;
    let longitude = if west <= east {
        position[0] >= west && position[0] <= east
    } else {
        position[0] >= west || position[0] <= east
    };
    longitude && position[1] >= south && position[1] <= north
}

/// The great-circle distance between two WGS 84 positions in metres, computed here
/// so a row's expectation does not come from the service under test. The mean Earth
/// radius is 6 371 008.8 m (the WGS 84 mean radius).
pub(crate) fn metres_between(from: [f64; 2], to: [f64; 2]) -> f64 {
    const MEAN_EARTH_RADIUS_M: f64 = 6_371_008.8;
    let (lon1, lat1) = (from[0].to_radians(), from[1].to_radians());
    let (lon2, lat2) = (to[0].to_radians(), to[1].to_radians());
    let half_lat = ((lat2 - lat1) / 2.0).sin();
    let half_lon = ((lon2 - lon1) / 2.0).sin();
    let chord = half_lat * half_lat + lat1.cos() * lat2.cos() * half_lon * half_lon;
    2.0 * MEAN_EARTH_RADIUS_M * chord.clamp(0.0, 1.0).sqrt().asin()
}

/// How far a reported `Distance` may sit from the metres computed here: the service
/// reports whole metres, so a boundary case may round either way.
const ROUNDING_M: f64 = 1.5;

/// The request body that asks `operation` for the query within `area`. SearchNearby
/// names no query: it searches around `origin`, the position the areas are anchored
/// on.
fn request(operation: &AreaOperation, origin: [f64; 2], area: &Value) -> Value {
    let mut body = json!({"MaxResults": operation.max_results});
    if operation.takes_query_text {
        body["QueryText"] = json!(QUERY);
    } else {
        body["QueryPosition"] = json!([origin[0], origin[1]]);
    }
    for (member, value) in area.as_object().into_iter().flatten() {
        body[member] = value.clone();
    }
    body
}

/// The places a response reports, as `(PlaceId, Distance)` in the order served.
fn reported(operation: &AreaOperation, body: &Value) -> Vec<(String, i64)> {
    items(body)
        .iter()
        .filter_map(|item| {
            let place = if operation.nested_place {
                if text(item, "SuggestResultItemType") != SUGGEST_ITEM_PLACE {
                    return None;
                }
                item.get("Place").cloned().unwrap_or(Value::Null)
            } else {
                item.clone()
            };
            Some((text(&place, "PlaceId"), distance(&place)))
        })
        .collect()
}

/// Drive one operation with one area and read the places it reports.
async fn places_for(
    emulator: &Emulator,
    case: &str,
    operation: &AreaOperation,
    origin: [f64; 2],
    area: &Value,
) -> Vec<(String, i64)> {
    let response = emulator
        .post_ok(case, operation.path, &request(operation, origin, area))
        .await;
    reported(operation, &response)
}

/// Every place `operation` answers the query with over an area that excludes
/// nothing, by `PlaceId` and `Position`: the set each narrower area is checked
/// against. A run at the operation's own `MaxResults` ceiling that fills it would
/// be truncated, and a truncated set cannot be subtracted from, so the assertion
/// says so.
async fn unbounded(
    emulator: &Emulator,
    operation: &AreaOperation,
    origin: [f64; 2],
    catalog: &BTreeMap<String, [f64; 2]>,
) -> BTreeMap<String, [f64; 2]> {
    let case = format!("everywhere-{}", operation.name);
    let served = places_for(emulator, &case, operation, origin, &box_area(WORLD_BOX)).await;
    assert!(
        (served.len() as i64) < operation.max_results,
        "case {case}: expected the unfiltered answer to fit under the MaxResults ceiling of \
         {}, got {} results",
        operation.max_results,
        served.len()
    );
    assert!(
        served.len() >= 3,
        "case {case}: expected several matches to select among, got {served:?}"
    );
    served
        .into_iter()
        .map(|(place_id, _)| {
            let position = catalog
                .get(&place_id)
                .copied()
                .unwrap_or_else(|| panic!("case {case}: {place_id} is not a catalog place"));
            (place_id, position)
        })
        .collect()
}

/// Every catalog place's `Position`, by the `PlaceId` the responses report it under.
fn catalog_positions(emulator: &Emulator) -> BTreeMap<String, [f64; 2]> {
    emulator
        .catalog()
        .into_iter()
        .map(|place| (place.place_id, place.position))
        .collect()
}

/// A `Filter.BoundingBox` keeps EXACTLY the matches whose `Position` lies inside
/// it, whichever operation names it.
///
/// Each row's expectation is the operation's own unfiltered answer, filtered by the
/// box here — so the rows differ along the operation and along the box (the whole
/// world, a box around one match, a box around another, the western half of the
/// matches, open water, a box across the antimeridian) and each one pins which
/// places the box admits, not merely that it admits some.
#[tokio::test]
async fn a_bounding_box_keeps_exactly_the_matches_inside_it() {
    let emulator = Emulator::new();
    let catalog = catalog_positions(&emulator);
    let branches = branches(&emulator);
    let origin = branches[0].position;

    for operation in BOX_OPERATIONS {
        let everywhere = unbounded(&emulator, &operation, origin, &catalog).await;
        // The western half of the longitudes the matches span, so the box cuts the
        // answer somewhere the catalog decides rather than somewhere hand-picked.
        let longitudes: Vec<f64> = everywhere.values().map(|position| position[0]).collect();
        let west = longitudes.iter().copied().fold(f64::MAX, f64::min);
        let east = longitudes.iter().copied().fold(f64::MIN, f64::max);
        let rows: [(&str, [f64; 4]); 6] = [
            ("the-whole-world", WORLD_BOX),
            ("around-the-first-match", pinpoint(branches[0].position)),
            ("around-the-second-match", pinpoint(branches[1].position)),
            (
                "the-western-half-of-the-matches",
                [west - 0.01, -90.0, (west + east) / 2.0, 90.0],
            ),
            ("open-water", [-40.0, -40.0, -30.0, -30.0]),
            ("across-the-antimeridian", [170.0, -10.0, -170.0, 10.0]),
        ];
        for (row, area) in rows {
            let case = format!("{row}-{}", operation.name);
            let expected: BTreeSet<String> = everywhere
                .iter()
                .filter(|(_, position)| inside(area, **position))
                .map(|(place_id, _)| place_id.clone())
                .collect();
            let served: BTreeSet<String> =
                places_for(&emulator, &case, &operation, origin, &box_area(area))
                    .await
                    .into_iter()
                    .map(|(place_id, _)| place_id)
                    .collect();
            assert_eq!(
                served, expected,
                "case {case}: expected the box {area:?} to keep exactly the matches inside it"
            );
        }
    }
}

/// A `Filter.Circle` keeps EXACTLY the matches within `Radius` metres of `Center`,
/// whichever operation names it.
///
/// The radii are read off the catalog itself — just over the distance of each of
/// the nearest matches — so each row cuts the answer at a different place, and a
/// circle anchored a degree away keeps none of what the same radius kept here.
#[tokio::test]
async fn a_filter_circle_keeps_exactly_the_matches_within_its_radius() {
    let emulator = Emulator::new();
    let catalog = catalog_positions(&emulator);
    let branches = branches(&emulator);
    let origin = branches[0].position;

    for operation in CIRCLE_OPERATIONS {
        let everywhere = unbounded(&emulator, &operation, origin, &catalog).await;
        let mut metres: Vec<f64> = everywhere
            .values()
            .map(|position| metres_between(origin, *position))
            .collect();
        metres.sort_by(f64::total_cmp);
        // A radius just over each of the nearest matches, the smallest radius the
        // model allows (`range 1..21000000`) and the largest.
        let mut radii: Vec<i64> = vec![1];
        for nearest in metres.iter().take(4) {
            radii.push((nearest.ceil() as i64 + 2).clamp(1, RADIUS_MAX));
        }
        radii.push(RADIUS_MAX);

        for radius in radii {
            let case = format!("radius-{radius}-{}", operation.name);
            let served: BTreeSet<String> =
                places_for(&emulator, &case, &operation, origin, &circle_area(origin, radius))
                    .await
                    .into_iter()
                    .map(|(place_id, _)| place_id)
                    .collect();
            for (place_id, position) in &everywhere {
                let metres = metres_between(origin, *position);
                // Outside the radius by more than the service's own rounding: the
                // circle must not keep it. Inside it by that much: it must.
                if metres > radius as f64 + ROUNDING_M {
                    assert!(
                        !served.contains(place_id),
                        "case {case}: {place_id} is {metres:.1} m from the centre, outside the \
                         radius, but was kept"
                    );
                } else if metres < radius as f64 - ROUNDING_M {
                    assert!(
                        served.contains(place_id),
                        "case {case}: {place_id} is {metres:.1} m from the centre, inside the \
                         radius, but was dropped"
                    );
                }
            }
        }

        // The same radius a degree away keeps the places there, not the places
        // here: the radius is measured from the centre the request named.
        let far = one_degree_west(origin);
        let case = format!("centred-a-degree-west-{}", operation.name);
        let served: BTreeSet<String> =
            places_for(&emulator, &case, &operation, origin, &circle_area(far, 5_000))
                .await
                .into_iter()
                .map(|(place_id, _)| place_id)
                .collect();
        for (place_id, position) in &everywhere {
            let expected = metres_between(far, *position) <= 5_000.0 - ROUNDING_M;
            if expected {
                assert!(
                    served.contains(place_id),
                    "case {case}: expected {place_id} near the moved centre to be kept"
                );
            } else if metres_between(far, *position) > 5_000.0 + ROUNDING_M {
                assert!(
                    !served.contains(place_id),
                    "case {case}: expected {place_id} far from the moved centre to be dropped"
                );
            }
        }
    }
}

/// `Distance` is measured from the `BiasPosition` the request named: the same
/// metres for the same place whichever operation reports it, the distance this test
/// computes for itself, and the modelled default of 0 when the request names no
/// bias.
///
/// The rows differ along the operation and along where the bias sits (absent, on one
/// of the matches, a degree of latitude north of it, a degree west of it).
#[tokio::test]
async fn the_bias_position_is_the_point_distance_is_measured_from() {
    let emulator = Emulator::new();
    let catalog = catalog_positions(&emulator);
    let branches = branches(&emulator);
    let origin = branches[0].position;
    let north = [origin[0], origin[1] + 1.0];

    // (row, the area the request names, the position `Distance` is then measured
    // from, or `None` for the modelled default of 0).
    let rows: [(&str, Value, Option<[f64; 2]>); 4] = [
        ("no-bias", json!({}), None),
        ("biased-on-a-match", bias_area(origin), Some(origin)),
        ("biased-a-degree-north", bias_area(north), Some(north)),
        (
            "biased-a-degree-west",
            bias_area(one_degree_west(origin)),
            Some(one_degree_west(origin)),
        ),
    ];
    for (row, area, bias) in rows {
        let mut per_operation: Vec<(&str, BTreeMap<String, i64>)> = Vec::new();
        for operation in BIAS_OPERATIONS {
            let case = format!("{row}-{}", operation.name);
            let served = places_for(&emulator, &case, &operation, origin, &area).await;
            for (place_id, reported) in &served {
                let position = catalog
                    .get(place_id)
                    .copied()
                    .unwrap_or_else(|| panic!("case {case}: {place_id} is not a catalog place"));
                let expected = bias.map_or(0.0, |bias| metres_between(bias, position));
                assert!(
                    (*reported as f64 - expected).abs() <= ROUNDING_M,
                    "case {case}: expected a Distance of {expected:.1} m for {place_id}, got \
                     {reported}"
                );
            }
            per_operation.push((operation.name, served.into_iter().collect()));
        }
        // The same bias and the same place: one distance, whichever operation
        // reported it.
        let mut compared = 0usize;
        for (left_name, left) in &per_operation {
            for (right_name, right) in &per_operation {
                if left_name == right_name {
                    continue;
                }
                for (place_id, metres) in left {
                    if let Some(other) = right.get(place_id) {
                        assert_eq!(
                            metres, other,
                            "case {row}: {left_name} and {right_name} disagree on the Distance \
                             of {place_id}: {metres} vs {other}"
                        );
                        compared += 1;
                    }
                }
            }
        }
        assert!(
            compared > 0,
            "case {row}: the operations reported no place in common, so nothing was compared"
        );
    }
}

/// One row of [`distance_is_measured_from_the_reference_position_the_request_names`]:
/// an area a request names, the position (if any) that area names as the point to
/// measure from, and the operations that declare the member it arrived on.
struct ReferenceRow {
    row: &'static str,
    area: Value,
    named: Option<[f64; 2]>,
    operations: &'static [AreaOperation],
}

/// The position a request's own members make the reference point for `Distance`:
/// the one the area named, or — for an operation that searches around a
/// `@required` `QueryPosition` and so always names one — that position.
fn reference_for(
    operation: &AreaOperation,
    named: Option<[f64; 2]>,
    origin: [f64; 2],
) -> Option<[f64; 2]> {
    named.or_else(|| (!operation.takes_query_text).then_some(origin))
}

/// `Distance` is measured from the reference POSITION the request named, whichever
/// member of the area group named it: a `BiasPosition`, or the `Center` of the
/// `Filter.Circle` the results must lie within. An area that names no position — a
/// bounding box, which is an area with no distinguished point, or no area at all —
/// leaves `Distance` at the modelled default of 0, except where the operation
/// searches around a `QueryPosition` of its own.
///
/// The rows differ along which member named the position, along where that position
/// sits (on one of the matches, a degree north, a degree west), along the size of
/// the circle that named it (the whole planet down to the smallest radius
/// `FilterCircle$Radius` allows), and along the operation that answered.
#[tokio::test]
async fn distance_is_measured_from_the_reference_position_the_request_names() {
    let emulator = Emulator::new();
    let catalog = catalog_positions(&emulator);
    let branches = branches(&emulator);
    let origin = branches[0].position;
    let north = [origin[0], origin[1] + 1.0];
    let west = one_degree_west(origin);

    let rows: Vec<ReferenceRow> = vec![
        ReferenceRow {
            row: "no-area-at-all",
            area: json!({}),
            named: None,
            operations: &BIAS_OPERATIONS,
        },
        ReferenceRow {
            row: "a-box-names-no-position",
            area: box_area(WORLD_BOX),
            named: None,
            operations: &BOX_OPERATIONS,
        },
        ReferenceRow {
            row: "a-pinpoint-box-names-no-position",
            area: box_area(pinpoint(origin)),
            named: None,
            operations: &BOX_OPERATIONS,
        },
        ReferenceRow {
            row: "biased-on-a-match",
            area: bias_area(origin),
            named: Some(origin),
            operations: &BIAS_OPERATIONS,
        },
        ReferenceRow {
            row: "biased-a-degree-north",
            area: bias_area(north),
            named: Some(north),
            operations: &BIAS_OPERATIONS,
        },
        ReferenceRow {
            row: "circle-on-a-match-reaching-the-planet",
            area: circle_area(origin, RADIUS_MAX),
            named: Some(origin),
            operations: &CIRCLE_OPERATIONS,
        },
        ReferenceRow {
            row: "circle-a-degree-north-reaching-the-planet",
            area: circle_area(north, RADIUS_MAX),
            named: Some(north),
            operations: &CIRCLE_OPERATIONS,
        },
        ReferenceRow {
            row: "circle-a-degree-west-reaching-the-planet",
            area: circle_area(west, RADIUS_MAX),
            named: Some(west),
            operations: &CIRCLE_OPERATIONS,
        },
        ReferenceRow {
            row: "circle-keeping-only-what-is-near",
            area: circle_area(origin, 5_000),
            named: Some(origin),
            operations: &CIRCLE_OPERATIONS,
        },
        ReferenceRow {
            // The smallest radius `FilterCircle$Radius` allows (`range 1..21000000`).
            row: "the-smallest-circle-the-model-allows",
            area: circle_area(origin, 1),
            named: Some(origin),
            operations: &CIRCLE_OPERATIONS,
        },
    ];

    for ReferenceRow {
        row,
        area,
        named,
        operations,
    } in rows
    {
        for operation in operations {
            let case = format!("{row}-{}", operation.name);
            let served = places_for(&emulator, &case, operation, origin, &area).await;
            let from = reference_for(operation, named, origin);
            for (place_id, reported) in &served {
                let position = catalog
                    .get(place_id)
                    .copied()
                    .unwrap_or_else(|| panic!("case {case}: {place_id} is not a catalog place"));
                let expected = from.map_or(0.0, |from| metres_between(from, position));
                assert!(
                    (*reported as f64 - expected).abs() <= ROUNDING_M,
                    "case {case}: expected a Distance of {expected:.1} m for {place_id} \
                     measured from {from:?}, got {reported}"
                );
            }
        }
    }
}

/// Two spellings of the same geographic intent report the same `Distance`:
/// `BiasPosition: C` and `Filter.Circle: {Center: C, Radius: r}` both name `C` as
/// the point to measure from, so every place both answers is the same metres away
/// in both answers — and the metres are measured, not left at the modelled default.
///
/// The rows differ along where the point sits (on one of the matches, a degree
/// north, a degree west) and along the operation that answered.
#[tokio::test]
async fn a_circle_centre_and_a_bias_on_the_same_point_report_the_same_distance() {
    let emulator = Emulator::new();
    let branches = branches(&emulator);
    let origin = branches[0].position;
    let rows: [(&str, [f64; 2]); 3] = [
        ("on-a-match", origin),
        ("a-degree-north", [origin[0], origin[1] + 1.0]),
        ("a-degree-west", one_degree_west(origin)),
    ];

    for (row, point) in rows {
        for operation in CIRCLE_OPERATIONS {
            let case = format!("{row}-{}", operation.name);
            // A radius that reaches everything, so the circle selects nothing out
            // and the two answers are over the same places.
            let circled: BTreeMap<String, i64> = places_for(
                &emulator,
                &format!("{case}-circle"),
                &operation,
                origin,
                &circle_area(point, RADIUS_MAX),
            )
            .await
            .into_iter()
            .collect();
            let biased: BTreeMap<String, i64> = places_for(
                &emulator,
                &format!("{case}-bias"),
                &operation,
                origin,
                &bias_area(point),
            )
            .await
            .into_iter()
            .collect();

            let mut compared = 0usize;
            for (place_id, metres) in &circled {
                let Some(other) = biased.get(place_id) else {
                    continue;
                };
                assert_eq!(
                    metres, other,
                    "case {case}: the circle centred on {point:?} and the bias on it \
                     disagree on the Distance of {place_id}: {metres} vs {other}"
                );
                compared += 1;
            }
            assert!(
                compared > 0,
                "case {case}: the two spellings reported no place in common, so nothing \
                 was compared"
            );
            assert!(
                circled.values().any(|metres| *metres > 0),
                "case {case}: expected measured metres from the circle's centre, got \
                 {circled:?}"
            );
        }
    }
}

/// One refusal, read off the wire: HTTP 400, the modelled error code, and the
/// `ValidationException`'s message and `FieldList` names.
fn refusal(case: &str, call: &Call) -> (String, Vec<String>) {
    assert_eq!(
        call.status,
        400,
        "case {case}: a coordinate that is no coordinate is refused, got {} with {}",
        call.status,
        String::from_utf8_lossy(&call.body)
    );
    assert_eq!(
        call.error_code(),
        VALIDATION_EXCEPTION,
        "case {case}: expected the modelled {VALIDATION_EXCEPTION}, got {:?}",
        call.error_code()
    );
    let body = call.json();
    let fields = body
        .get("fieldList")
        .and_then(Value::as_array)
        .map(|fields| fields.iter().map(|field| text(field, "name")).collect())
        .unwrap_or_default();
    (text(&body, "message"), fields)
}

/// A bad area earns the SAME refusal from every operation that declares it: one
/// message and one `FieldList`, naming the member the value arrived on.
///
/// The rows differ along the member (`BiasPosition`, `Filter.BoundingBox`,
/// `Filter.Circle.Center`), along how the value breaks the contract (a coordinate
/// outside the WGS 84 range, a non-finite one, a list of the wrong length), and
/// along the operations that declare the member.
#[tokio::test]
async fn the_same_bad_area_earns_the_same_refusal_from_every_operation() {
    let emulator = Emulator::new();
    let origin = branches(&emulator)[0].position;
    // (row, the member at fault, the area as the request names it, the operations
    // that declare it).
    let rows: Vec<(&str, &str, Value, &[AreaOperation])> = vec![
        (
            "bias-past-the-antimeridian",
            "BiasPosition",
            bias_area([180.000_001, 10.0]),
            &BIAS_OPERATIONS,
        ),
        (
            "bias-past-the-pole",
            "BiasPosition",
            bias_area([10.0, -90.000_001]),
            &BIAS_OPERATIONS,
        ),
        (
            "bias-of-one-coordinate",
            "BiasPosition",
            json!({"BiasPosition": [10.0]}),
            &BIAS_OPERATIONS,
        ),
        (
            "box-corner-past-the-pole",
            "Filter.BoundingBox",
            box_area([-10.0, -10.0, 10.0, 90.000_001]),
            &BOX_OPERATIONS,
        ),
        (
            "box-of-non-finite-doubles",
            "Filter.BoundingBox",
            json!({"Filter": {"BoundingBox": ["NaN", -10.0, 10.0, 10.0]}}),
            &BOX_OPERATIONS,
        ),
        (
            "box-of-three-doubles",
            "Filter.BoundingBox",
            json!({"Filter": {"BoundingBox": [-10.0, -10.0, 10.0]}}),
            &BOX_OPERATIONS,
        ),
        (
            "circle-centre-far-out",
            "Filter.Circle.Center",
            circle_area([-500.0, -500.0], 1_000),
            &CIRCLE_OPERATIONS,
        ),
        (
            "circle-centre-of-three-coordinates",
            "Filter.Circle.Center",
            json!({"Filter": {"Circle": {"Center": [1.0, 2.0, 3.0], "Radius": 1000}}}),
            &CIRCLE_OPERATIONS,
        ),
    ];

    for (row, member, area, operations) in rows {
        let mut answers: Vec<(&str, (String, Vec<String>))> = Vec::new();
        for operation in operations {
            let case = format!("{row}-{}", operation.name);
            let call = emulator
                .post(operation.path, &request(operation, origin, &area))
                .await;
            let (message, fields) = refusal(&case, &call);
            assert!(
                message.contains(member),
                "case {case}: expected the message to name {member}, got {message:?}"
            );
            assert_eq!(
                fields,
                vec![member.to_string()],
                "case {case}: expected the field list to name {member}, got {fields:?}"
            );
            answers.push((operation.name, (message, fields)));
        }
        let (first_name, first) = answers
            .first()
            .cloned()
            .expect("every row names at least one operation");
        for (name, answer) in &answers {
            assert_eq!(
                *answer, first,
                "case {row}: {name} and {first_name} word the same refusal differently: \
                 {answer:?} vs {first:?}"
            );
        }
    }
}
