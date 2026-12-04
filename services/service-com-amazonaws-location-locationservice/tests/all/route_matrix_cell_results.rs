// SPDX-License-Identifier: CC0-1.0

//! What ONE cell of a `CalculateRouteMatrix` answer reports: either both of its
//! measurements, or the error naming the end of its pair that was not found on the
//! route network — never both, and never neither.
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine: the matrix is calculated through
//! the route calculator resource an earlier request PERSISTED.
//!
//! The tables span the classes the rules generalise over: which end of a pair the
//! network does not cover, how many such positions a request lists and where in its
//! lists they sit, the shape of the matrix, every documented data provider, and — for
//! what a calculated cell reports — the length of the route and the travel mode that
//! covers it. The request in the issue report (one departure and two destinations,
//! the second of them off the network) is one row of the first table.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, emulator};

/// Positions well inside mapped land, where a data provider's road network has
/// coverage: downtown Vancouver and Seattle, Frankfurt, and a point in the Libyan
/// Sahara.
const VANCOUVER: [f64; 2] = [-123.115, 49.285];
const SEATTLE: [f64; 2] = [-122.339, 47.615];
const FRANKFURT: [f64; 2] = [8.6821, 50.1109];
const SAHARA: [f64; 2] = [23.5, 24.5];

/// Positions in international waters, which lie in no mapped territory and so on no
/// provider's road network: the mid North Pacific, the mid North Atlantic, the middle
/// of the Mediterranean and the Southern Ocean.
const PACIFIC: [f64; 2] = [-140.0, 40.0];
const ATLANTIC: [f64; 2] = [-40.0, 40.0];
const MEDITERRANEAN: [f64; 2] = [17.0, 35.0];
const SOUTHERN_OCEAN: [f64; 2] = [0.0, -60.0];

/// The `RouteMatrixErrorCode` values the model declares, written out here rather than
/// read from the crate (`smithy_query(query="shape",shape="RouteMatrixErrorCode")`):
/// a cell's `Error.Code` has to be one of them.
const ROUTE_MATRIX_ERROR_CODES: &[&str] = &[
    "RouteNotFound",
    "RouteTooLong",
    "PositionsNotFound",
    "DestinationPositionNotFound",
    "DeparturePositionNotFound",
    "OtherValidationError",
];

/// The code for a pair whose DESTINATION was not found on the route network:
/// "The destination position was not found on the route network."
const DESTINATION_NOT_FOUND: &str = "DestinationPositionNotFound";

/// The code for a pair whose DEPARTURE was not found: "The departure position was not
/// found on the route network."
const DEPARTURE_NOT_FOUND: &str = "DeparturePositionNotFound";

/// The code for a pair with NEITHER end on the network: "One or more of the input
/// positions were not found on the route network."
const POSITIONS_NOT_FOUND: &str = "PositionsNotFound";

/// Every documented data provider a route calculator can be created with
/// (`CalculateRouteMatrixSummary$DataSource`: "Esri", "Grab", "Here"). Whether a
/// position is on the route network does not depend on which of them the calculator
/// sources, so every case is asked of all three.
const DATA_SOURCES: &[&str] = &["Esri", "Grab", "Here"];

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

/// The matrix a calculator answers for one pair of position lists.
async fn matrix(
    router: &MultiServiceRouter,
    calculator: &str,
    departures: &[[f64; 2]],
    destinations: &[[f64; 2]],
    travel_mode: Option<&str>,
) -> Value {
    let mut body = json!({
        "DeparturePositions": departures.iter().map(|p| p.to_vec()).collect::<Vec<_>>(),
        "DestinationPositions": destinations.iter().map(|p| p.to_vec()).collect::<Vec<_>>(),
    });
    if let Some(travel_mode) = travel_mode {
        body["TravelMode"] = json!(travel_mode);
    }
    let served = call(
        router,
        "POST",
        &format!("/routes/v0/calculators/{calculator}/calculate/route-matrix"),
        Some(body),
    )
    .await;
    // A position the network does not cover is reported inside the matrix, so the
    // request itself still succeeds.
    assert_eq!(
        served.status, 200,
        "case {calculator:?}: the matrix must be served, got {} {:?}",
        served.status, served.body
    );
    served.json()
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
fn number(case: &str, cell: &Value, member: &str) -> f64 {
    cell.get(member)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?}: {member} must be a number in {cell}"))
}

/// A summary member as an integer.
fn summary_count(case: &str, served: &Value, member: &str) -> i64 {
    served
        .get("Summary")
        .and_then(|summary| summary.get(member))
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {case:?}: Summary.{member} must be an integer: {served}"))
}

/// Assert one cell is a CALCULATED route: both measurements, inside the range the
/// model admits, and no error.
fn assert_calculated(case: &str, cell: &Value) {
    assert!(
        cell.get("Error").is_none(),
        "case {case:?}: a calculated route carries no Error, got {cell}"
    );
    for member in ["Distance", "DurationSeconds"] {
        let value = number(case, cell, member);
        assert!(
            value >= 0.0,
            "case {case:?}: {member} is @range(min: 0), got {value}"
        );
    }
}

/// Assert one cell is an ERROR result: the expected code, no `Message` beside it, and
/// neither measurement — a client that branches on `Error` before reading `Distance`
/// must not find a distance for travel that cannot be made.
fn assert_error_cell(case: &str, cell: &Value, code: &str) {
    let error = cell
        .get("Error")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the cell must carry an Error: {cell}"));
    assert_eq!(
        error.get("Code").and_then(Value::as_str),
        Some(code),
        "case {case:?}: expected Error.Code {code:?}, got {error}"
    );
    assert!(
        ROUTE_MATRIX_ERROR_CODES.contains(&code),
        "case {case:?}: {code:?} must be one of the modelled RouteMatrixErrorCode values"
    );
    assert_eq!(
        error.get("Message"), None,
        "case {case:?}: the error states the code and no message of its own, got {error}"
    );
    for member in ["Distance", "DurationSeconds"] {
        assert_eq!(
            cell.get(member),
            None,
            "case {case:?}: an error result reports no {member}, got {cell}"
        );
    }
}

/// Which cells of a matrix are errors, and with which code: one row per departure
/// position, one entry per destination, `None` where the route is calculated.
type ExpectedCells = &'static [&'static [Option<&'static str>]];

/// The cases: each a pair of position lists and the code every cell of the resulting
/// matrix must report. The rows differ along which end of a pair is off the network,
/// how many off-network positions the request lists and where in its lists they sit,
/// and the shape of the matrix.
#[allow(clippy::type_complexity)]
const CASES: &[(&str, &[[f64; 2]], &[[f64; 2]], ExpectedCells)] = &[
    (
        "one departure, the second destination off the network",
        &[VANCOUVER],
        &[SEATTLE, PACIFIC],
        &[&[None, Some(DESTINATION_NOT_FOUND)]],
    ),
    (
        "the first destination off the network",
        &[VANCOUVER],
        &[PACIFIC, SEATTLE],
        &[&[Some(DESTINATION_NOT_FOUND), None]],
    ),
    (
        "the first departure off the network",
        &[ATLANTIC, FRANKFURT],
        &[SAHARA],
        &[&[Some(DEPARTURE_NOT_FOUND)], &[None]],
    ),
    (
        "a departure off the network in the middle of the list",
        &[VANCOUVER, PACIFIC, SEATTLE],
        &[SEATTLE],
        &[&[None], &[Some(DEPARTURE_NOT_FOUND)], &[None]],
    ),
    (
        "neither end of the pair on the network",
        &[ATLANTIC],
        &[MEDITERRANEAN],
        &[&[Some(POSITIONS_NOT_FOUND)]],
    ),
    (
        "a mixed matrix",
        &[VANCOUVER, PACIFIC],
        &[SEATTLE, ATLANTIC],
        &[
            &[None, Some(DESTINATION_NOT_FOUND)],
            &[Some(DEPARTURE_NOT_FOUND), Some(POSITIONS_NOT_FOUND)],
        ],
    ),
    (
        "every position on the network",
        &[VANCOUVER, FRANKFURT],
        &[SEATTLE, SAHARA],
        &[&[None, None], &[None, None]],
    ),
    (
        "no position on the network",
        &[PACIFIC, ATLANTIC],
        &[MEDITERRANEAN, SOUTHERN_OCEAN],
        &[
            &[Some(POSITIONS_NOT_FOUND), Some(POSITIONS_NOT_FOUND)],
            &[Some(POSITIONS_NOT_FOUND), Some(POSITIONS_NOT_FOUND)],
        ],
    ),
];

#[tokio::test]
async fn a_cell_whose_position_is_not_on_the_route_network_reports_that_error_instead_of_measurements(
) {
    for data_source in DATA_SOURCES {
        let router = emulator();
        create_calculator(&router, "cells", data_source).await;

        for (name, departures, destinations, expected) in CASES {
            let case = format!("{name} through {data_source}");
            let served = matrix(&router, "cells", departures, destinations, None).await;

            let mut errors = 0_i64;
            for (row, expected_row) in expected.iter().enumerate() {
                for (column, code) in expected_row.iter().enumerate() {
                    let case = format!("{case} at [{row}][{column}]");
                    let cell = cell(&served, row, column);
                    match code {
                        Some(code) => {
                            assert_error_cell(&case, &cell, code);
                            errors += 1;
                        }
                        None => assert_calculated(&case, &cell),
                    }
                }
            }

            // "The count of error results in the route matrix. If this number is 0,
            // all routes were calculated successfully."
            assert_eq!(
                summary_count(&case, &served, "ErrorCount"),
                errors,
                "case {case:?}: ErrorCount must count the cells that carry an error, got {served}"
            );
            // Every pair is still answered, error or not: "Equal to the number of
            // DeparturePositions multiplied by the number of DestinationPositions."
            assert_eq!(
                summary_count(&case, &served, "RouteCount"),
                (departures.len() * destinations.len()) as i64,
                "case {case:?}: RouteCount must be the number of cells, got {served}"
            );
        }
    }
}

/// The same position, as a departure and as a destination, is answered the same way:
/// coverage is a property of the position and not of the role it plays in a pair.
#[tokio::test]
async fn coverage_does_not_depend_on_which_end_of_the_pair_a_position_is() {
    let router = emulator();
    create_calculator(&router, "ends", "Here").await;

    for (case, off_network) in [
        ("the Pacific", PACIFIC),
        ("the Atlantic", ATLANTIC),
        ("the Mediterranean", MEDITERRANEAN),
        ("the Southern Ocean", SOUTHERN_OCEAN),
    ] {
        let as_destination = matrix(&router, "ends", &[SEATTLE], &[off_network], None).await;
        assert_error_cell(
            &format!("{case} as a destination"),
            &cell(&as_destination, 0, 0),
            DESTINATION_NOT_FOUND,
        );

        let as_departure = matrix(&router, "ends", &[off_network], &[SEATTLE], None).await;
        assert_error_cell(
            &format!("{case} as a departure"),
            &cell(&as_departure, 0, 0),
            DEPARTURE_NOT_FOUND,
        );
    }
}

// ---------------------------------------------------------------------------
// What a calculated cell reports
// ---------------------------------------------------------------------------

/// Seconds in one hour, for reading a cell's `Distance` against the duration beside
/// it as a speed.
const SECONDS_PER_HOUR: f64 = 3_600.0;

/// Each modelled travel mode with the TOP speed the service travels it at, in km/h,
/// and the provider a route of that mode can be calculated through: the speeds are
/// the emulator's own model, written out here so a change to them fails this suite
/// instead of moving with it, and the provider restriction is the one the `TravelMode`
/// doc states ("Bicycle or Motorcycle are only valid when using Grab as a data
/// provider", "Truck is not available for Grab").
const MODE_TOP_SPEEDS_KPH: &[(&str, f64, &str)] = &[
    ("Car", 60.0, "Here"),
    ("Truck", 45.0, "Here"),
    ("Walking", 5.0, "Here"),
    ("Bicycle", 16.0, "Grab"),
    ("Motorcycle", 50.0, "Grab"),
];

/// The pairs a route is measured over, differing along the length of the route: a few
/// hundred metres of one downtown, a metropolitan hop, and a long haul between
/// continents. Both ends of each pair are on the route network.
const MEASURED_PAIRS: &[(&str, [f64; 2], [f64; 2])] = &[
    ("a few hundred metres", VANCOUVER, [-123.112, 49.287]),
    ("a metropolitan hop", VANCOUVER, SEATTLE),
    ("a long haul", SEATTLE, FRANKFURT),
];

/// A calculated cell's travel time is the time the ROADS between the two positions
/// take, reported in whole seconds.
///
/// The roads of a network run longer than the straight line between their ends and a
/// journey spends its first and last stretch on local streets, so the speed a cell's
/// two members imply is below the mode's top speed — and not unboundedly below it,
/// because the detour is a factor and not a free choice. Both are asserted through the
/// `Distance` the same cell reports, so the two members are read against each other
/// rather than against a figure copied from one answer.
#[tokio::test]
async fn a_calculated_cell_reports_the_time_its_roads_take_in_whole_seconds() {
    for (travel_mode, top_speed_kph, data_source) in MODE_TOP_SPEEDS_KPH {
        let router = emulator();
        create_calculator(&router, "measured", data_source).await;

        for (name, from, to) in MEASURED_PAIRS {
            let case = format!("{name} by {travel_mode}");
            let served = matrix(&router, "measured", &[*from], &[*to], Some(travel_mode)).await;
            let cell = cell(&served, 0, 0);
            assert_calculated(&case, &cell);

            let distance_km = number(&case, &cell, "Distance");
            let duration = number(&case, &cell, "DurationSeconds");
            assert_eq!(
                duration.fract(),
                0.0,
                "case {case:?}: a travel time is a whole number of seconds, got {duration}"
            );
            assert!(
                duration > 0.0,
                "case {case:?}: a route of some length takes some time, got {duration}"
            );

            // The speed the pair of members implies, in km/h: the ground the cell
            // reports covered, divided by the time it reports taking.
            let implied_kph = distance_km / (duration / SECONDS_PER_HOUR);
            assert!(
                implied_kph < *top_speed_kph,
                "case {case:?}: the roads detour and start on local streets, so the speed \
                 between the two places ({implied_kph} km/h) must be below the mode's top \
                 speed {top_speed_kph} km/h"
            );
            assert!(
                implied_kph > top_speed_kph / 2.0,
                "case {case:?}: the detour is bounded, so the speed between the two places \
                 ({implied_kph} km/h) must stay above half the mode's top speed \
                 {top_speed_kph} km/h"
            );
            assert!(
                distance_km > 0.0,
                "case {case:?}: two different places are a route of some length, got {distance_km}"
            );
        }
    }
}

/// One cost model times every route of a travel mode: a journey spends a fixed
/// stretch at either end on the local streets and the rest of its length on the
/// through network, so a longer route takes longer than a shorter one and averages at
/// least its speed — never less.
///
/// The rows are the same pairs ordered by length, so the property is asserted over
/// the lengths the rule generalises over rather than at one of them.
#[tokio::test]
async fn a_longer_route_takes_longer_and_averages_at_least_a_shorter_ones_speed() {
    let router = emulator();
    create_calculator(&router, "cost-model", "Here").await;

    for travel_mode in ["Car", "Truck", "Walking"] {
        let mut measured: Vec<(&str, f64, f64)> = Vec::new();
        for (name, from, to) in MEASURED_PAIRS {
            let case = format!("{name} by {travel_mode}");
            let served = matrix(&router, "cost-model", &[*from], &[*to], Some(travel_mode)).await;
            let cell = cell(&served, 0, 0);
            let distance_km = number(&case, &cell, "Distance");
            let duration = number(&case, &cell, "DurationSeconds");
            measured.push((name, distance_km, duration));
        }
        for window in measured.windows(2) {
            let [(shorter, short_km, short_duration), (longer, long_km, long_duration)] =
                [window[0], window[1]];
            assert!(
                long_duration > short_duration,
                "case {travel_mode:?}: {longer} must take longer than {shorter}, got \
                 {long_duration} and {short_duration} seconds"
            );
            // A duration is reported in whole seconds, so the speed a short route
            // implies is only known to the half second it was rounded by: the slowest
            // speed the shorter route can be travelling at is what the longer one has
            // to reach.
            let short_kph_at_slowest = short_km / ((short_duration + 0.5) / SECONDS_PER_HOUR);
            let long_kph = long_km / (long_duration / SECONDS_PER_HOUR);
            assert!(
                long_kph >= short_kph_at_slowest,
                "case {travel_mode:?}: {longer} averages {long_kph} km/h, which is below \
                 {shorter}'s {short_kph_at_slowest} km/h"
            );
        }
    }
}
