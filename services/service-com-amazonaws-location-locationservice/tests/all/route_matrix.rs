// SPDX-License-Identifier: CC0-1.0

//! `CalculateRouteMatrix` end to end over the wire.
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine: the matrix is calculated through
//! the route calculator resource an earlier request PERSISTED, not through anything a
//! handler echoed back.
//!
//! The tables span the classes the rules generalise over — the shape of the matrix
//! (how many departure and destination positions a request lists), the journeys whose
//! road length is known analytically, both measurement systems, every modelled travel
//! mode against every documented data provider, and each way a request can be
//! refused. The request in the issue report (a matrix asked of a calculator that was
//! deleted) is one row of the refusal table.
//!
//! A route is travel ALONG ROADS, and the network those roads belong to carries no
//! diagonal (`src/state/road_graph.rs`), so a journey along ONE axis is measured by the
//! arc it runs along and one that spans both axes is measured by the sum of its two
//! runs. Both are computed here from the radius and the angles, never from the service's
//! own arithmetic.

use std::f64::consts::PI;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, emulator, wire_time, Answer};

/// The mean Earth radius a great-circle arc is measured on, in kilometres: the IUGG
/// mean radius R₁ = 6371.0088 km. Written out here rather than read from the crate so
/// a change to the figure the service measures with fails these tests instead of
/// moving with them.
const MEAN_EARTH_RADIUS_KM: f64 = 6_371.008_8;

/// Kilometres in one international mile (1609.344 m, exact by definition), the mile a
/// `Miles` distance is stated in.
const KM_PER_MILE: f64 = 1.609344;

/// The length in kilometres of a great-circle arc spanning `degrees` of central
/// angle: the length of a run of road that runs along a meridian, computed from the
/// radius and the angle rather than from the service's own code.
fn arc_km(degrees: f64) -> f64 {
    MEAN_EARTH_RADIUS_KM * degrees * PI / 180.0
}

/// The length in kilometres of a run along the parallel at `latitude` spanning
/// `degrees` of longitude: the parallel's own arc, which closes up away from the
/// equator by the cosine of the latitude it runs at.
fn parallel_km(latitude: f64, degrees: f64) -> f64 {
    arc_km(degrees) * latitude.to_radians().cos()
}

/// How closely a reported distance has to match the arc computed here: a thousandth
/// of a percent, which is far tighter than any difference a wrong formula would
/// produce and loose enough for the two roundings to differ.
const TOLERANCE: f64 = 1e-5;

/// Assert two distances or durations agree to [`TOLERANCE`], relative to the larger.
fn assert_close(case: &str, actual: f64, expected: f64) {
    let scale = actual.abs().max(expected.abs()).max(1.0);
    assert!(
        (actual - expected).abs() / scale <= TOLERANCE,
        "case {case:?}: expected {expected}, got {actual}"
    );
}

async fn create_calculator(router: &MultiServiceRouter, name: &str, data_source: &str) {
    let created = call(
        router,
        "POST",
        "/routes/v0/calculators",
        Some(json!({ "CalculatorName": name, "DataSource": data_source })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {name:?}/{data_source:?}: the calculator must be created, got {} {:?}",
        created.status, created.body
    );
}

async fn calculate(router: &MultiServiceRouter, calculator: &str, body: Value) -> Answer {
    call(
        router,
        "POST",
        &format!("/routes/v0/calculators/{calculator}/calculate/route-matrix"),
        Some(body),
    )
    .await
}

/// One cell of a served matrix.
fn cell(served: &Value, row: usize, column: usize) -> Value {
    served
        .get("RouteMatrix")
        .and_then(Value::as_array)
        .and_then(|rows| rows.get(row))
        .and_then(Value::as_array)
        .and_then(|cells| cells.get(column))
        .cloned()
        .unwrap_or_else(|| panic!("the matrix must hold a cell at [{row}][{column}]: {served}"))
}

/// One cell's member as a number.
fn number(cell: &Value, member: &str) -> f64 {
    cell.get(member)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("{member} must be a number in {cell}"))
}

/// The members a request must state to ask for a matrix at all.
fn positions(departures: &[[f64; 2]], destinations: &[[f64; 2]]) -> Value {
    json!({
        "DeparturePositions": departures.iter().map(|p| p.to_vec()).collect::<Vec<_>>(),
        "DestinationPositions": destinations.iter().map(|p| p.to_vec()).collect::<Vec<_>>(),
    })
}

// ---------------------------------------------------------------------------
// The shape of the matrix
// ---------------------------------------------------------------------------

/// The matrix shapes a request can ask for: the rows differ along the counts the rule
/// generalises over, including both ends of the `PositionList` the model admits
/// (`len 1..350`) at the small end and a rectangular matrix in both orientations.
const MATRIX_SHAPES: &[(usize, usize)] = &[(1, 1), (1, 4), (4, 1), (2, 3), (3, 2), (7, 11)];

/// A spread of positions inside ONE landmass, `count` of them, each a different
/// place: a box of the Sahara (16°E to 28°E, 19°N to 26°N) that holds no sea, so
/// every position of the list is one the route network covers and every pair of them
/// is a route that can be calculated. The two axes are walked with strides that do
/// not divide their spans, so no two positions of one list coincide and all of them
/// stay inside the box however many are asked for.
fn spread(count: usize, seed: f64) -> Vec<[f64; 2]> {
    (0..count)
        .map(|index| {
            let step = index as f64;
            [
                16.0 + (seed * 0.37 + step * 0.031) % 12.0,
                19.0 + (seed * 0.53 + step * 0.017) % 7.0,
            ]
        })
        .collect()
}

#[tokio::test]
async fn the_matrix_has_one_row_per_departure_and_one_cell_per_destination() {
    let router = emulator();
    create_calculator(&router, "shapes", "Here").await;

    for (departures, destinations) in MATRIX_SHAPES {
        let case = format!("{departures}x{destinations}");
        let from = spread(*departures, 1.0);
        let to = spread(*destinations, 3.0);
        let served = calculate(&router, "shapes", positions(&from, &to)).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: the matrix must be served, got {} {:?}",
            served.status, served.body
        );
        let served = served.json();

        let rows = served
            .get("RouteMatrix")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: RouteMatrix must be a list: {served}"));
        assert_eq!(
            rows.len(),
            *departures,
            "case {case:?}: expected one row per departure position, got {}",
            rows.len()
        );
        for (index, row) in rows.iter().enumerate() {
            let cells = row.as_array().unwrap_or_else(|| {
                panic!("case {case:?}: row {index} must be a list of entries: {served}")
            });
            assert_eq!(
                cells.len(),
                *destinations,
                "case {case:?}: row {index} must hold one entry per destination position, got {}",
                cells.len()
            );
        }

        let summary = served
            .get("Summary")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: Summary must be present: {served}"));
        assert_eq!(
            summary.get("RouteCount").and_then(Value::as_i64),
            Some((departures * destinations) as i64),
            "case {case:?}: RouteCount must be the number of cells, got {summary}"
        );
        assert_eq!(
            summary.get("ErrorCount").and_then(Value::as_i64),
            Some(0),
            "case {case:?}: every position is on the route network, so every route was calculated and ErrorCount must be 0, got {summary}"
        );
        assert_eq!(
            summary.get("DataSource").and_then(Value::as_str),
            Some("Here"),
            "case {case:?}: the summary must report the calculator's stored provider, got {summary}"
        );
        // `CalculateRouteMatrixRequest$DistanceUnit` doc: "Default Value: Kilometers".
        assert_eq!(
            summary.get("DistanceUnit").and_then(Value::as_str),
            Some("Kilometers"),
            "case {case:?}: an unstated DistanceUnit defaults to Kilometers, got {summary}"
        );
    }
}

#[tokio::test]
async fn each_cell_is_the_route_from_its_row_to_its_column() {
    let router = emulator();
    create_calculator(&router, "ordered", "Esri").await;

    // Two departures and two destinations: the documented ordering is "routes from A
    // to X, A to Y, B to X, and B to Y (in that order)", so the cell at [i][j] is the
    // route from departure i to destination j and nothing else. All four lie on the
    // 25°E meridian, which runs over land from the Congo basin to the Egyptian
    // desert, so every cell is a route the network can calculate.
    let from = [[25.0, 0.0], [25.0, 10.0]];
    let to = [[25.0, 1.0], [25.0, 30.0]];
    let served = calculate(&router, "ordered", positions(&from, &to)).await;
    assert_eq!(
        served.status, 200,
        "the matrix must be served, got {} {:?}",
        served.status, served.body
    );
    let served = served.json();

    // Each pair's central angle is a difference of latitudes on one meridian, so the
    // arc of every cell is known without the service's own code.
    for (row, column, degrees) in [
        (0usize, 0usize, 1.0f64),
        (0, 1, 30.0),
        (1, 0, 9.0),
        (1, 1, 20.0),
    ] {
        let case = format!("[{row}][{column}]");
        let entry = cell(&served, row, column);
        assert_close(&case, number(&entry, "Distance"), arc_km(degrees));
        assert!(
            entry.get("Error").is_none(),
            "case {case:?}: a calculated route carries no Error, got {entry}"
        );
    }
}

#[tokio::test]
async fn a_route_to_the_same_position_is_zero_and_the_matrix_is_symmetric() {
    let router = emulator();
    create_calculator(&router, "invariants", "Here").await;

    let places = [[-123.115, 49.285], [-122.339, 47.615], [8.6821, 50.1109]];
    let served = calculate(&router, "invariants", positions(&places, &places)).await;
    assert_eq!(
        served.status, 200,
        "the matrix must be served, got {} {:?}",
        served.status, served.body
    );
    let served = served.json();

    for row in 0..places.len() {
        let diagonal = cell(&served, row, row);
        assert_close(&format!("[{row}][{row}] distance"), number(&diagonal, "Distance"), 0.0);
        assert_close(
            &format!("[{row}][{row}] duration"),
            number(&diagonal, "DurationSeconds"),
            0.0,
        );
    }

    // The great-circle arc does not depend on which end a route starts from, so the
    // matrix of one list against itself is symmetric.
    for row in 0..places.len() {
        for column in 0..places.len() {
            let case = format!("[{row}][{column}] vs [{column}][{row}]");
            let there = number(&cell(&served, row, column), "Distance");
            let back = number(&cell(&served, column, row), "Distance");
            assert_close(&case, back, there);
            if row != column {
                assert!(
                    there > 0.0,
                    "case {case:?}: two different places are a route of some length, got {there}"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Units and travel modes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_same_route_is_stated_in_the_unit_the_request_asked_for() {
    let router = emulator();
    create_calculator(&router, "units", "Here").await;

    // One journey per row, each with a road length known analytically: a degree of
    // latitude and a degree of longitude at the small end, a fifth of a great circle
    // along a meridian, a quarter of one along the equator, and two antipodal positions.
    // The first four run along ONE axis, so the roads that carry them run along the arc
    // itself; the antipodal pair spans both axes, so its roads are a run along a
    // parallel plus a run along a meridian — the network carries no diagonal. Both ends
    // of every row are on land the network covers — the Sahara and the Egyptian desert
    // on the 25°E meridian, the Congo basin on the equator, Borneo 90° east of it, and
    // Beijing with its antipode in the Argentine interior — so each row is a route that
    // is measured rather than a cell that reports an error.
    let rows: &[(&str, [f64; 2], [f64; 2], f64)] = &[
        ("one degree of latitude", [25.0, 20.0], [25.0, 21.0], arc_km(1.0)),
        (
            "one degree of longitude",
            [20.0, 0.0],
            [21.0, 0.0],
            parallel_km(0.0, 1.0),
        ),
        ("a fifth of a great circle", [25.0, 5.0], [25.0, 25.0], arc_km(20.0)),
        (
            "a quarter of a great circle",
            [20.0, 0.0],
            [110.0, 0.0],
            parallel_km(0.0, 90.0),
        ),
        (
            "antipodal",
            [116.4, 39.9],
            [-63.6, -39.9],
            parallel_km(39.9, 180.0) + arc_km(79.8),
        ),
    ];

    for (case, from, to, expected_km) in rows {
        for (unit, km_per_unit) in [("Kilometers", 1.0), ("Miles", KM_PER_MILE)] {
            let case = format!("{case} in {unit}");
            let mut body = positions(&[*from], &[*to]);
            body["DistanceUnit"] = json!(unit);
            let served = calculate(&router, "units", body).await;
            assert_eq!(
                served.status, 200,
                "case {case:?}: the matrix must be served, got {} {:?}",
                served.status, served.body
            );
            let served = served.json();
            assert_eq!(
                served
                    .get("Summary")
                    .and_then(|summary| summary.get("DistanceUnit"))
                    .and_then(Value::as_str),
                Some(unit),
                "case {case:?}: the summary must report the unit the request asked for, got {served}"
            );
            assert_close(
                &case,
                number(&cell(&served, 0, 0), "Distance"),
                expected_km / km_per_unit,
            );
        }
    }
}

/// Every modelled travel mode, with the calculator a route of it can be calculated
/// through and the one it cannot: the restriction the `TravelMode` doc states
/// ("Bicycle or Motorcycle are only valid when using Grab as a data provider", "Truck
/// is not available for Grab"), written out rather than read from the crate.
const MODE_AVAILABILITY: &[(&str, &[&str], &[&str])] = &[
    ("Car", &["Esri", "Grab", "Here"], &[]),
    ("Walking", &["Esri", "Grab", "Here"], &[]),
    ("Truck", &["Esri", "Here"], &["Grab"]),
    ("Bicycle", &["Grab"], &["Esri", "Here"]),
    ("Motorcycle", &["Grab"], &["Esri", "Here"]),
];

#[tokio::test]
async fn a_travel_mode_is_calculated_only_through_a_provider_that_has_it() {
    for (travel_mode, available, unavailable) in MODE_AVAILABILITY {
        for data_source in available.iter() {
            let router = emulator();
            create_calculator(&router, "modes", data_source).await;
            let mut body = positions(&[[25.0, 20.0]], &[[25.0, 21.0]]);
            body["TravelMode"] = json!(travel_mode);
            let served = calculate(&router, "modes", body).await;
            assert_eq!(
                served.status, 200,
                "case {data_source:?}/{travel_mode:?}: the route must be calculated, got {} {:?}",
                served.status, served.body
            );
            assert!(
                number(&cell(&served.json(), 0, 0), "DurationSeconds") > 0.0,
                "case {data_source:?}/{travel_mode:?}: a route of some length takes some time, got {:?}",
                served.body
            );
        }
        for data_source in unavailable.iter() {
            let router = emulator();
            create_calculator(&router, "modes", data_source).await;
            let mut body = positions(&[[25.0, 20.0]], &[[25.0, 21.0]]);
            body["TravelMode"] = json!(travel_mode);
            let refused = calculate(&router, "modes", body).await;
            let allowed: Vec<&str> = MODE_AVAILABILITY
                .iter()
                .filter(|(_, available, _)| available.contains(data_source))
                .map(|(mode, _, _)| *mode)
                .collect();
            // The modes the enum lists, in its own order, filtered to that provider.
            let expected = format!(
                "'TravelMode' must be one of {} when the route calculator's data provider is {data_source}.",
                enum_order(&allowed).join(", ")
            );
            assert_field_refusal(
                &format!("{data_source}/{travel_mode}"),
                &refused,
                "TravelMode",
                &expected,
            );
        }
    }
}

/// The modes of `allowed`, in the order the model's `TravelMode` enum lists them
/// (`smithy_query shape=TravelMode`).
fn enum_order(allowed: &[&str]) -> Vec<&'static str> {
    ["Bicycle", "Car", "Motorcycle", "Truck", "Walking"]
        .into_iter()
        .filter(|mode| allowed.contains(mode))
        .collect()
}

#[tokio::test]
async fn a_slower_travel_mode_takes_longer_over_the_same_route() {
    let router = emulator();
    create_calculator(&router, "timing", "Here").await;

    let from = [[-123.115, 49.285]];
    let to = [[-122.339, 47.615]];
    // Ordered fastest first: the duration a caller observes orders the modes the same
    // way whatever the route, because the route's length is the same for all of them.
    let mut previous: Option<(&str, f64, f64)> = None;
    for travel_mode in ["Car", "Truck", "Walking"] {
        let mut body = positions(&from, &to);
        body["TravelMode"] = json!(travel_mode);
        let served = calculate(&router, "timing", body).await;
        assert_eq!(
            served.status, 200,
            "case {travel_mode:?}: the route must be calculated, got {} {:?}",
            served.status, served.body
        );
        let entry = cell(&served.json(), 0, 0);
        let duration = number(&entry, "DurationSeconds");
        let distance = number(&entry, "Distance");
        if let Some((faster, quicker, length)) = previous {
            assert!(
                duration > quicker,
                "case {travel_mode:?}: expected longer than {faster:?}'s {quicker}, got {duration}"
            );
            assert_close(&format!("{travel_mode} length"), distance, length);
        }
        previous = Some((travel_mode, duration, distance));
    }
}

// ---------------------------------------------------------------------------
// Snapped positions
// ---------------------------------------------------------------------------

#[tokio::test]
async fn only_an_esri_calculator_reports_the_positions_it_calculated_from() {
    // `SnappedDeparturePositions` doc: "For Esri route calculator resources, this
    // returns the list of departure/origin positions used for calculation of the
    // RouteMatrix" — so the two members are reported for that provider and absent for
    // the others.
    for data_source in ["Esri", "Grab", "Here"] {
        let router = emulator();
        create_calculator(&router, "snapped", data_source).await;
        let from = [[2.3522, 48.8566], [13.405, 52.52]];
        let to = [[-0.1276, 51.5072]];
        let served = calculate(&router, "snapped", positions(&from, &to)).await;
        assert_eq!(
            served.status, 200,
            "case {data_source:?}: the matrix must be served, got {} {:?}",
            served.status, served.body
        );
        let served = served.json();
        let departures = served.get("SnappedDeparturePositions").cloned();
        let destinations = served.get("SnappedDestinationPositions").cloned();
        if data_source == "Esri" {
            assert_eq!(
                departures,
                Some(json!([[2.3522, 48.8566], [13.405, 52.52]])),
                "case {data_source:?}: expected the departure positions the matrix was calculated from, got {served}"
            );
            assert_eq!(
                destinations,
                Some(json!([[-0.1276, 51.5072]])),
                "case {data_source:?}: expected the destination positions the matrix was calculated from, got {served}"
            );
        } else {
            assert_eq!(
                (departures, destinations),
                (None, None),
                "case {data_source:?}: only an Esri calculator reports snapped positions, got {served}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

/// Assert one refused request: the status and code the model declares for a bad
/// member, the sentence, and the `FieldList` entry naming the member it concerns.
fn assert_field_refusal(case: &str, refused: &Answer, member: &str, sentence: &str) {
    assert_eq!(
        refused.status, 400,
        "case {case:?}: expected a 400 refusal, got {} {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code(),
        "ValidationException",
        "case {case:?}: expected error code ValidationException, got {:?} ({:?})",
        refused.error_code(),
        refused.body
    );
    assert_eq!(
        refused.message(),
        sentence,
        "case {case:?}: expected message {sentence:?}, got {:?}",
        refused.message()
    );
    let body = refused.json();
    assert_eq!(
        body.get("reason").and_then(Value::as_str),
        Some("FieldValidationFailed"),
        "case {case:?}: expected reason FieldValidationFailed, got {body}"
    );
    assert_eq!(
        body.get("fieldList")
            .and_then(Value::as_array)
            .map(|entries| entries
                .iter()
                .map(|entry| (
                    entry.get("name").and_then(Value::as_str).unwrap_or_default(),
                    entry
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                ))
                .collect::<Vec<_>>()),
        Some(vec![(member, sentence)]),
        "case {case:?}: fieldList must name the offending member and repeat the sentence, got {body}"
    );
}

#[tokio::test]
async fn a_matrix_asked_of_a_calculator_the_account_does_not_hold_is_not_found() {
    let router = emulator();
    create_calculator(&router, "Exists", "Esri").await;

    // The calculator that was deleted is the case the issue report names; the others
    // satisfy `^[-._\w]+$` but were never created, including case variants of the one
    // that was, so the lookup is by exact name.
    let deleted = call(&router, "DELETE", "/routes/v0/calculators/Gone", None).await;
    assert_eq!(
        deleted.status, 404,
        "deleting a calculator that never existed must be 404, got {} {:?}",
        deleted.status, deleted.body
    );
    create_calculator(&router, "Gone", "Esri").await;
    let deleted = call(&router, "DELETE", "/routes/v0/calculators/Gone", None).await;
    assert_eq!(
        deleted.status, 200,
        "the calculator must be deleted, got {} {:?}",
        deleted.status, deleted.body
    );

    for name in ["Gone", "exists", "EXISTS", "Exists.2", "never-created"] {
        let refused = calculate(
            &router,
            name,
            positions(&[[0.0, 0.0]], &[[1.0, 1.0]]),
        )
        .await;
        assert_eq!(
            refused.status, 404,
            "case {name:?}: an unknown calculator must be 404, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ResourceNotFoundException",
            "case {name:?}: expected ResourceNotFoundException, got {:?} ({:?})",
            refused.error_code(),
            refused.body
        );
        let expected = format!("Route calculator not found: {name}.");
        assert_eq!(
            refused.message(),
            expected,
            "case {name:?}: expected message {expected:?}, got {:?}",
            refused.message()
        );
    }

    // The calculator that does exist still serves a matrix, so the refusals above are
    // about the name and not about the operation.
    let served = calculate(&router, "Exists", positions(&[[0.0, 0.0]], &[[1.0, 1.0]])).await;
    assert_eq!(
        served.status, 200,
        "the calculator that exists must still serve a matrix, got {} {:?}",
        served.status, served.body
    );
}

/// Every way a position can fall outside the WGS 84 domain, and the sentence each
/// axis is refused with: the bounds are the domain's own (`±180` for longitude, `±90`
/// for latitude), as the `DeparturePositions` doc states ("Valid Values: [-180 to
/// 180,-90 to 90]").
const OUTSIDE_THE_DOMAIN: &[(f64, f64, &str)] = &[
    (180.000_001, 0.0, "longitude must be between -180 and 180 degrees"),
    (-180.000_001, 0.0, "longitude must be between -180 and 180 degrees"),
    (0.0, 90.000_001, "latitude must be between -90 and 90 degrees"),
    (0.0, -90.000_001, "latitude must be between -90 and 90 degrees"),
    (1_000.0, 0.0, "longitude must be between -180 and 180 degrees"),
    (0.0, 1_000.0, "latitude must be between -90 and 90 degrees"),
];

#[tokio::test]
async fn a_position_outside_the_wgs84_domain_is_refused_and_the_bounds_themselves_are_not() {
    let router = emulator();
    create_calculator(&router, "domain", "Here").await;

    for (longitude, latitude, sentence) in OUTSIDE_THE_DOMAIN {
        // The same value is refused wherever it is listed: as the second departure
        // position, and as the first destination position.
        let departures = calculate(
            &router,
            "domain",
            positions(&[[0.0, 0.0], [*longitude, *latitude]], &[[1.0, 1.0]]),
        )
        .await;
        assert_field_refusal(
            &format!("DeparturePositions[1] = [{longitude}, {latitude}]"),
            &departures,
            "DeparturePositions",
            sentence,
        );

        let destinations = calculate(
            &router,
            "domain",
            positions(&[[0.0, 0.0]], &[[*longitude, *latitude], [1.0, 1.0]]),
        )
        .await;
        assert_field_refusal(
            &format!("DestinationPositions[0] = [{longitude}, {latitude}]"),
            &destinations,
            "DestinationPositions",
            sentence,
        );
    }

    // Each published bound itself is inside the domain, so a position on it is served.
    for position in [
        [180.0, 90.0],
        [-180.0, -90.0],
        [180.0, -90.0],
        [-180.0, 90.0],
    ] {
        let served = calculate(&router, "domain", positions(&[position], &[[0.0, 0.0]])).await;
        assert_eq!(
            served.status, 200,
            "case {position:?}: a position on the domain's bound must be served, got {} {:?}",
            served.status, served.body
        );
    }
}

#[tokio::test]
async fn a_request_may_state_its_time_of_departure_only_once_and_only_ahead_of_the_clock() {
    let router = emulator();
    create_calculator(&router, "departure", "Here").await;

    // "You can't specify both DepartureTime and DepartNow in a single request."
    // Either value of `DepartNow` states a time of departure, so either one pairs
    // with `DepartureTime` into the same refusal.
    for depart_now in [true, false] {
        let mut body = positions(&[[0.0, 0.0]], &[[1.0, 1.0]]);
        body["DepartureTime"] = wire_time("2999-01-01T00:00:00Z");
        body["DepartNow"] = json!(depart_now);
        let refused = calculate(&router, "departure", body).await;
        assert_eq!(
            refused.status, 400,
            "case DepartNow={depart_now}: expected a 400 refusal, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ValidationException",
            "case DepartNow={depart_now}: expected ValidationException, got {:?} ({:?})",
            refused.error_code(),
            refused.body
        );
        assert_eq!(
            refused.message(),
            "'DepartureTime' and 'DepartNow' must not both be specified.",
            "case DepartNow={depart_now}: expected the sentence to state the pair, got {:?}",
            refused.message()
        );
    }

    // "Setting a departure time in the past returns a 400 ValidationException error."
    for past in [
        "1970-01-01T00:00:00Z",
        "2020-07-02T12:15:20Z",
        "2024-12-31T23:59:59Z",
    ] {
        let mut body = positions(&[[0.0, 0.0]], &[[1.0, 1.0]]);
        body["DepartureTime"] = wire_time(past);
        let refused = calculate(&router, "departure", body).await;
        assert_field_refusal(
            past,
            &refused,
            "DepartureTime",
            "'DepartureTime' must not be in the past.",
        );
    }

    // A departure time still ahead of the clock is served, and so is each member on
    // its own.
    let mut ahead = positions(&[[0.0, 0.0]], &[[1.0, 1.0]]);
    ahead["DepartureTime"] = wire_time("2999-01-01T00:00:00Z");
    for (case, body) in [
        ("DepartureTime ahead of the clock", ahead),
        (
            "DepartNow alone",
            {
                let mut body = positions(&[[0.0, 0.0]], &[[1.0, 1.0]]);
                body["DepartNow"] = json!(true);
                body
            },
        ),
        (
            "neither member",
            positions(&[[0.0, 0.0]], &[[1.0, 1.0]]),
        ),
    ] {
        let served = calculate(&router, "departure", body).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: the matrix must be served, got {} {:?}",
            served.status, served.body
        );
    }
}

#[tokio::test]
async fn route_preferences_are_refused_for_a_mode_they_do_not_belong_to() {
    let router = emulator();
    // `Here` so that `Truck` is available and the refusal is about the options
    // member rather than about the provider.
    create_calculator(&router, "options", "Here").await;

    let preferences = json!({ "AvoidFerries": true, "AvoidTolls": true });
    // Each options member, the one mode it belongs to, and the modes it does not:
    // "Requirements: TravelMode must be specified as Car" / "as Truck".
    let rows: &[(&str, &str, &[&str])] = &[
        ("CarModeOptions", "Car", &["Truck", "Walking"]),
        ("TruckModeOptions", "Truck", &["Car", "Walking"]),
    ];

    for (member, belongs_to, others) in rows {
        for travel_mode in others.iter() {
            let mut body = positions(&[[0.0, 0.0]], &[[1.0, 1.0]]);
            body[*member] = preferences.clone();
            body["TravelMode"] = json!(travel_mode);
            let refused = calculate(&router, "options", body).await;
            let expected =
                format!("'{member}' is only valid when 'TravelMode' has value {belongs_to}.");
            assert_field_refusal(
                &format!("{member} with TravelMode {travel_mode}"),
                &refused,
                member,
                &expected,
            );
        }

        // With the mode it belongs to, named or left to the default where that is the
        // same mode, the request is served.
        let mut body = positions(&[[0.0, 0.0]], &[[1.0, 1.0]]);
        body[*member] = preferences.clone();
        body["TravelMode"] = json!(belongs_to);
        let served = calculate(&router, "options", body).await;
        assert_eq!(
            served.status, 200,
            "case {member:?} with TravelMode {belongs_to:?}: the matrix must be served, got {} {:?}",
            served.status, served.body
        );
    }
}

#[tokio::test]
async fn a_position_list_past_the_api_maximum_is_refused_and_the_maximum_itself_is_not() {
    let router = emulator();
    create_calculator(&router, "bounded", "Here").await;

    // The API's own maximum per list, written out here rather than read from the
    // crate: the source is the `DeparturePositions`/`DestinationPositions` members'
    // `@length(min: 1, max: 350)`.
    const MAX_POSITIONS: usize = 350;
    let one = [[0.0, 0.0]];

    // The maximum itself is served, and the full matrix it asks for is reported.
    let at_the_maximum = calculate(
        &router,
        "bounded",
        positions(&spread(MAX_POSITIONS, 0.25), &one),
    )
    .await;
    assert_eq!(
        at_the_maximum.status, 200,
        "case {MAX_POSITIONS}: a list at the maximum must be served, got {} {:?}",
        at_the_maximum.status, at_the_maximum.body
    );
    assert_eq!(
        at_the_maximum
            .json()
            .get("Summary")
            .and_then(|summary| summary.get("RouteCount"))
            .and_then(Value::as_i64),
        Some(MAX_POSITIONS as i64),
        "case {MAX_POSITIONS}: expected one cell per departure position, got {:?}",
        at_the_maximum.body
    );

    // One past it is refused, in either list, and so is a list far past it: the work
    // one request can ask for is never the caller's to choose.
    for over in [MAX_POSITIONS + 1, MAX_POSITIONS * 4] {
        let sentence = format!("'DeparturePositions' must have length at most {MAX_POSITIONS}");
        let departures = calculate(&router, "bounded", positions(&spread(over, 0.5), &one)).await;
        assert_field_refusal(
            &format!("{over} departure positions"),
            &departures,
            "DeparturePositions",
            &sentence,
        );

        let sentence = format!("'DestinationPositions' must have length at most {MAX_POSITIONS}");
        let destinations = calculate(&router, "bounded", positions(&one, &spread(over, 0.5))).await;
        assert_field_refusal(
            &format!("{over} destination positions"),
            &destinations,
            "DestinationPositions",
            &sentence,
        );
    }
}

// ---------------------------------------------------------------------------
// The calculation reports, and changes nothing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn calculating_a_matrix_does_not_change_what_a_later_caller_sees() {
    let router = emulator();
    create_calculator(&router, "stable", "Esri").await;
    let described = call(&router, "GET", "/routes/v0/calculators/stable", None).await;
    let before = described.json();

    let body = || positions(&[[0.0, 0.0], [10.0, 10.0]], &[[1.0, 1.0], [-5.0, 20.0]]);
    let first = calculate(&router, "stable", body()).await;
    assert_eq!(
        first.status, 200,
        "the matrix must be served, got {} {:?}",
        first.status, first.body
    );
    let first = first.json();

    for round in 1..=3 {
        let again = calculate(&router, "stable", body()).await;
        assert_eq!(
            again.status, 200,
            "round {round}: the matrix must keep being served, got {} {:?}",
            again.status, again.body
        );
        assert_eq!(
            again.json(),
            first,
            "round {round}: the same request must answer the same matrix, got {:?}",
            again.body
        );
    }

    let after = call(&router, "GET", "/routes/v0/calculators/stable", None).await;
    assert_eq!(
        after.json(),
        before,
        "calculating a matrix must leave the calculator resource untouched, got {:?}",
        after.body
    );
}
