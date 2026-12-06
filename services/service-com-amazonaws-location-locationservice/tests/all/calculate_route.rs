// SPDX-License-Identifier: CC0-1.0

//! `CalculateRoute` end to end over the wire.
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine: the route is calculated through the
//! route calculator resource an earlier request PERSISTED, not through anything a
//! handler echoed back.
//!
//! RULE: a route is the chain of STOPS a request lists — the departure position, the
//! waypoints in the order they are given, then the destination — travelled along the
//! roads the network carries between them. "The number of legs returned corresponds to
//! one fewer than the total number of positions in the request" (the `Leg` doc), a leg
//! is travelled in steps that are "subsections of a leg" (the `Step` doc), and every
//! measurement sums upward: a leg's is its steps' and
//! `CalculateRouteSummary$Distance`/`DurationSeconds` are "the sum of the distance
//! travelled between every stop" and "the sum of the travel time between every stop".
//!
//! The tables span what those rules generalise over — how many stops a request lists
//! (none, one, a few, and both sides of the documented maximum of 23), both measurement
//! systems, every modelled travel mode against every documented data provider, both
//! optimization modes, whether the leg geometry was asked for, and each way a request
//! can be refused. The recorded request this suite was written for — a route with the
//! 23 waypoints the API admits, and one with more — is two rows of the second test.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, emulator, wire_time, Answer};

/// A position well inside one mapped territory, which the road network therefore
/// reaches: Frankfurt am Main.
const DEPARTURE: [f64; 2] = [8.6821, 50.1109];

/// A second such position, far enough away that the route joins the through network.
const DESTINATION: [f64; 2] = [9.1000, 50.4000];

/// A position in international waters, which lies in no mapped territory, so no road
/// network reaches it: the mid North Pacific.
const AT_SEA: [f64; 2] = [-140.0, 40.0];

/// The maximum the `WaypointPositions` member declares (`@length(max: 23)`), which its
/// doc states as "an ordered list of up to 23 intermediate positions".
const MAX_WAYPOINTS: usize = 23;

/// How closely two sums of the same measurements have to agree: they are summed in a
/// different order on either side, so the last bits can differ.
const TOLERANCE: f64 = 1e-9;

/// `count` intermediate positions on a line inland from [`DEPARTURE`], each one a
/// kilometre or so from the last, so every stop of the route lies on mapped land.
///
/// The coordinates are whole hundredths of a degree, so each one is the double nearest a
/// short decimal and survives the round trip through the request body and back out in
/// the response unchanged — what a row asserts is then the position the service
/// calculated the route from, not a rendering of it.
fn waypoints(count: usize) -> Vec<[f64; 2]> {
    (1..=count)
        .map(|step| {
            let step = step as i32;
            [
                f64::from(868 + step) / 100.0,
                f64::from(5011 + step) / 100.0,
            ]
        })
        .collect()
}

/// The stops a route with `count` waypoints is travelled through, in travel order.
fn stops(count: usize) -> Vec<[f64; 2]> {
    let mut stops = vec![DEPARTURE];
    stops.extend(waypoints(count));
    stops.push(DESTINATION);
    stops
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

/// One `CalculateRoute` call against the calculator `calculator`.
async fn calculate(router: &MultiServiceRouter, calculator: &str, body: Value) -> Answer {
    call(
        router,
        "POST",
        &format!("/routes/v0/calculators/{calculator}/calculate/route"),
        Some(body),
    )
    .await
}

/// The members a request must state to ask for a route at all, plus the waypoints.
fn route_request(waypoint_count: usize) -> Value {
    let mut body = json!({
        "DeparturePosition": DEPARTURE.to_vec(),
        "DestinationPosition": DESTINATION.to_vec(),
    });
    if waypoint_count > 0 {
        body["WaypointPositions"] = json!(waypoints(waypoint_count)
            .iter()
            .map(|position| position.to_vec())
            .collect::<Vec<_>>());
    }
    body
}

/// A served route's legs.
fn legs(served: &Value) -> Vec<Value> {
    served
        .get("Legs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("a served route carries Legs: {served}"))
}

/// A served leg's steps.
fn steps(leg: &Value) -> Vec<Value> {
    leg.get("Steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("a served leg carries Steps: {leg}"))
}

/// One member of a served structure as a number.
fn number(case: &str, value: &Value, member: &str) -> f64 {
    value
        .get(member)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?}: {member} must be a number in {value}"))
}

/// One member of a served structure as a position.
fn position(case: &str, value: &Value, member: &str) -> Vec<f64> {
    value
        .get(member)
        .and_then(Value::as_array)
        .map(|values| values.iter().filter_map(Value::as_f64).collect::<Vec<_>>())
        .unwrap_or_else(|| panic!("case {case:?}: {member} must be a position in {value}"))
}

/// Assert two measurements agree to [`TOLERANCE`], relative to the larger.
fn assert_close(case: &str, member: &str, actual: f64, expected: f64) {
    let scale = actual.abs().max(expected.abs()).max(1.0);
    assert!(
        (actual - expected).abs() / scale <= TOLERANCE,
        "case {case:?}: expected {member} {expected}, got {actual}"
    );
}

/// Assert a travel time went on the wire as the whole number of seconds it is, which is
/// the number this service answers one with.
fn assert_whole_seconds(case: &str, value: &Value) {
    assert!(
        value.get("DurationSeconds").is_some_and(Value::is_i64),
        "case {case:?}: a travel time is a whole number of seconds on the wire, got {value}"
    );
}

// ---------------------------------------------------------------------------
// The shape of a route
// ---------------------------------------------------------------------------

/// RULE: one leg per consecutive pair of stops, each leg travelled in steps that run
/// from its start to its end, and every measurement summed upward from the steps.
#[tokio::test]
async fn a_route_is_one_leg_per_pair_of_stops_and_sums_upward() {
    let router = emulator();
    create_calculator(&router, "SummedRoute", "Here").await;

    // The rows differ along what the rule generalises over: how many stops the route
    // has (both ends of the waypoint list the model admits) and the system its
    // distances are stated in.
    for waypoint_count in [0usize, 1, 3, MAX_WAYPOINTS] {
        for unit in ["Kilometers", "Miles"] {
            let case = format!("{waypoint_count} waypoints in {unit}");
            let mut body = route_request(waypoint_count);
            body["DistanceUnit"] = json!(unit);
            let answer = calculate(&router, "SummedRoute", body).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: the route must be served, got {} {:?}",
                answer.status, answer.body
            );
            let served = answer.json();
            let stops = stops(waypoint_count);
            let legs = legs(&served);
            assert_eq!(
                legs.len(),
                stops.len() - 1,
                "case {case:?}: expected one leg fewer than the {} stops, got {}",
                stops.len(),
                legs.len()
            );

            let mut route_distance = 0.0;
            let mut route_duration = 0.0;
            for (index, leg) in legs.iter().enumerate() {
                let case = format!("{case}, leg {index}");
                assert_eq!(
                    position(&case, leg, "StartPosition"),
                    stops[index].to_vec(),
                    "case {case:?}: a leg departs from the stop before it"
                );
                assert_eq!(
                    position(&case, leg, "EndPosition"),
                    stops[index + 1].to_vec(),
                    "case {case:?}: a leg arrives at the stop after it"
                );
                assert_whole_seconds(&case, leg);

                let steps = steps(leg);
                assert!(
                    !steps.is_empty(),
                    "case {case:?}: a leg is travelled in at least one step, got {leg}"
                );
                let mut leg_distance = 0.0;
                let mut leg_duration = 0.0;
                for (step_index, step) in steps.iter().enumerate() {
                    let case = format!("{case}, step {step_index}");
                    assert_whole_seconds(&case, step);
                    let start = position(&case, step, "StartPosition");
                    let end = position(&case, step, "EndPosition");
                    let expected_start = if step_index == 0 {
                        position(&case, leg, "StartPosition")
                    } else {
                        position(&case, &steps[step_index - 1], "EndPosition")
                    };
                    assert_eq!(
                        start, expected_start,
                        "case {case:?}: a step starts where the step before it ended"
                    );
                    if step_index + 1 == steps.len() {
                        assert_eq!(
                            end,
                            position(&case, leg, "EndPosition"),
                            "case {case:?}: the last step ends where the leg does"
                        );
                    }
                    let distance = number(&case, step, "Distance");
                    let duration = number(&case, step, "DurationSeconds");
                    assert!(
                        distance >= 0.0 && duration >= 0.0,
                        "case {case:?}: both of a step's measurements are @range(min: 0), \
                         got {distance} and {duration}"
                    );
                    leg_distance += distance;
                    leg_duration += duration;
                }
                assert_close(&case, "Distance", number(&case, leg, "Distance"), leg_distance);
                assert_eq!(
                    number(&case, leg, "DurationSeconds"),
                    leg_duration,
                    "case {case:?}: a leg takes exactly as long as its steps"
                );
                route_distance += number(&case, leg, "Distance");
                route_duration += number(&case, leg, "DurationSeconds");
            }

            let summary = served
                .get("Summary")
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: a served route carries Summary"));
            assert_close(
                &case,
                "Summary.Distance",
                number(&case, &summary, "Distance"),
                route_distance,
            );
            assert_eq!(
                number(&case, &summary, "DurationSeconds"),
                route_duration,
                "case {case:?}: the route takes exactly as long as its legs"
            );
            assert_whole_seconds(&case, &summary);
            assert_eq!(
                summary.get("DataSource").and_then(Value::as_str),
                Some("Here"),
                "case {case:?}: the summary names the calculator's own provider, got {summary}"
            );
            assert_eq!(
                summary.get("DistanceUnit").and_then(Value::as_str),
                Some(unit),
                "case {case:?}: the summary states the unit asked for, got {summary}"
            );

            // The box surrounds the route: "[min x, min y, max x, max y]", the lower
            // southwest corner first.
            let box_corners = position(&case, &summary, "RouteBBox");
            assert_eq!(
                box_corners.len(),
                4,
                "case {case:?}: RouteBBox is four values, got {box_corners:?}"
            );
            let [west, south, east, north] = [
                box_corners[0],
                box_corners[1],
                box_corners[2],
                box_corners[3],
            ];
            assert!(
                west <= east && south <= north,
                "case {case:?}: RouteBBox names the southwest corner first, got {box_corners:?}"
            );
            for stop in &stops {
                assert!(
                    (west..=east).contains(&stop[0]) && (south..=north).contains(&stop[1]),
                    "case {case:?}: expected the stop {stop:?} inside RouteBBox {box_corners:?}"
                );
            }
        }
    }
}

/// RULE: the same route stated in either measurement system is the same ground — a mile
/// is longer than a kilometre, so the count is smaller — and how long it takes does not
/// depend on the unit its distances are reported in.
#[tokio::test]
async fn a_routes_distance_unit_states_the_same_route_in_either_system() {
    let router = emulator();
    create_calculator(&router, "UnitRoute", "Here").await;

    for waypoint_count in [0usize, 2] {
        let case = format!("{waypoint_count} waypoints");
        let mut measured = Vec::new();
        for unit in ["Kilometers", "Miles"] {
            let mut body = route_request(waypoint_count);
            body["DistanceUnit"] = json!(unit);
            let served = calculate(&router, "UnitRoute", body).await.json();
            let summary = served.get("Summary").cloned().unwrap_or(Value::Null);
            measured.push((
                number(&case, &summary, "Distance"),
                number(&case, &summary, "DurationSeconds"),
            ));
        }
        let [(metric, metric_seconds), (imperial, imperial_seconds)] = [measured[0], measured[1]];
        assert!(
            imperial < metric,
            "case {case:?}: a mile is longer than a kilometre, so the count must be \
             smaller: got {imperial} against {metric}"
        );
        assert_eq!(
            imperial_seconds, metric_seconds,
            "case {case:?}: the unit must not change how long the route takes"
        );
    }
}

// ---------------------------------------------------------------------------
// The waypoint list
// ---------------------------------------------------------------------------

/// RULE: a request may list up to 23 intermediate positions, and "specifying more than
/// 23 waypoints returns a 400 ValidationException error" (the `WaypointPositions` doc).
///
/// The rows span both sides of the bound — the one below it, the bound itself, the first
/// count past it and one well past it — so the limit is read at its published value
/// rather than anywhere near it.
#[tokio::test]
async fn a_route_lists_at_most_twenty_three_waypoints() {
    let router = emulator();
    create_calculator(&router, "WaypointRoute", "Here").await;

    for count in [MAX_WAYPOINTS - 1, MAX_WAYPOINTS] {
        let answer = calculate(&router, "WaypointRoute", route_request(count)).await;
        assert_eq!(
            answer.status, 200,
            "case \"{count} waypoints\": the API admits up to {MAX_WAYPOINTS}, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            legs(&answer.json()).len(),
            count + 1,
            "case \"{count} waypoints\": expected one leg per pair of stops, got {:?}",
            answer.body
        );
    }

    for count in [MAX_WAYPOINTS + 1, MAX_WAYPOINTS + 7] {
        let case = format!("{count} waypoints");
        let answer = calculate(&router, "WaypointRoute", route_request(count)).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: more than {MAX_WAYPOINTS} waypoints is refused, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?} ({:?})",
            answer.error_code(),
            answer.body
        );
        assert_eq!(
            answer.message(),
            format!("'WaypointPositions' must have length at most {MAX_WAYPOINTS}"),
            "case {case:?}: expected the bound stated about the member, got {:?}",
            answer.message()
        );
    }
}

// ---------------------------------------------------------------------------
// The path of a leg
// ---------------------------------------------------------------------------

/// RULE: `Leg$Geometry` is "the calculated route's path as a linestring geometry" whose
/// "first position is closest to the start position for the leg, and the last position
/// is the closest to the end position", and `Step$GeometryOffset` is that step's "start
/// position, or index, in a sequence of steps within the leg's line string geometry",
/// "included in the response for queries that set IncludeLegGeometry to True".
#[tokio::test]
async fn a_leg_carries_its_path_only_where_the_request_asked_for_it() {
    let router = emulator();
    create_calculator(&router, "GeometryRoute", "Here").await;

    for (case, asked, reported) in [
        ("the geometry asked for", Some(true), true),
        ("the geometry declined", Some(false), false),
        ("no preference at all", None, false),
    ] {
        let mut body = route_request(2);
        if let Some(asked) = asked {
            body["IncludeLegGeometry"] = json!(asked);
        }
        let answer = calculate(&router, "GeometryRoute", body).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the route must be served, got {} {:?}",
            answer.status, answer.body
        );
        for (index, leg) in legs(&answer.json()).iter().enumerate() {
            let case = format!("{case}, leg {index}");
            let steps = steps(leg);
            let geometry = leg.get("Geometry").and_then(|geometry| geometry.get("LineString"));
            if !reported {
                assert!(
                    leg.get("Geometry").is_none(),
                    "case {case:?}: a leg reports no geometry unasked for, got {leg}"
                );
                for step in &steps {
                    assert!(
                        step.get("GeometryOffset").is_none(),
                        "case {case:?}: a step offsets into no geometry, got {step}"
                    );
                }
                continue;
            }
            let line_string = geometry
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: expected a line string in {leg}"));
            assert_eq!(
                line_string.len(),
                steps.len() + 1,
                "case {case:?}: expected one more position than the leg's {} steps, got {}",
                steps.len(),
                line_string.len()
            );
            assert!(
                line_string.len() >= 2,
                "case {case:?}: a LineString is @length(min: 2), got {line_string:?}"
            );
            for position in &line_string {
                assert_eq!(
                    position.as_array().map(Vec::len),
                    Some(2),
                    "case {case:?}: every position is [longitude, latitude], got {position}"
                );
            }
            assert_eq!(
                line_string.first().and_then(Value::as_array).cloned(),
                leg.get("StartPosition").and_then(Value::as_array).cloned(),
                "case {case:?}: the path opens at the leg's start"
            );
            assert_eq!(
                line_string.last().and_then(Value::as_array).cloned(),
                leg.get("EndPosition").and_then(Value::as_array).cloned(),
                "case {case:?}: the path closes at the leg's end"
            );
            for (step_index, step) in steps.iter().enumerate() {
                assert_eq!(
                    step.get("GeometryOffset").and_then(Value::as_u64),
                    Some(step_index as u64),
                    "case {case:?}: step {step_index} must offset to its own start, got {step}"
                );
                assert_eq!(
                    step.get("StartPosition").and_then(Value::as_array).cloned(),
                    line_string[step_index].as_array().cloned(),
                    "case {case:?}: step {step_index} must start at that offset"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// What the route was calculated for
// ---------------------------------------------------------------------------

/// RULE: a route and a route matrix measure the SAME journey the same way, so the leg
/// between two positions reports what the matrix cell for that pair reports — over every
/// modelled travel mode the calculator's provider calculates and both measurement
/// systems.
#[tokio::test]
async fn a_leg_measures_what_the_matrix_measures_for_the_same_pair() {
    let router = emulator();
    create_calculator(&router, "AgreeingRoute", "Grab").await;

    for travel_mode in ["Bicycle", "Car", "Motorcycle", "Walking"] {
        for unit in ["Kilometers", "Miles"] {
            let case = format!("{travel_mode} in {unit}");
            let mut body = route_request(0);
            body["TravelMode"] = json!(travel_mode);
            body["DistanceUnit"] = json!(unit);
            let route = calculate(&router, "AgreeingRoute", body).await;
            assert_eq!(
                route.status, 200,
                "case {case:?}: the route must be served, got {} {:?}",
                route.status, route.body
            );
            let leg = legs(&route.json())
                .first()
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: a route of two stops is one leg"));

            let matrix = call(
                &router,
                "POST",
                "/routes/v0/calculators/AgreeingRoute/calculate/route-matrix",
                Some(json!({
                    "DeparturePositions": [DEPARTURE.to_vec()],
                    "DestinationPositions": [DESTINATION.to_vec()],
                    "TravelMode": travel_mode,
                    "DistanceUnit": unit,
                })),
            )
            .await;
            let cell = matrix
                .json()
                .pointer("/RouteMatrix/0/0")
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: expected a cell in {:?}", matrix.body));

            assert_close(
                &case,
                "Distance",
                number(&case, &leg, "Distance"),
                number(&case, &cell, "Distance"),
            );
            assert_eq!(
                number(&case, &leg, "DurationSeconds"),
                number(&case, &cell, "DurationSeconds"),
                "case {case:?}: the two operations must time the same journey alike"
            );
        }
    }
}

/// RULE: `OptimizeFor` "specifies the distance to optimize for when calculating a
/// route", so the route asked to be shortest covers no more ground than the one asked to
/// be fastest, the fastest takes no longer than the shortest, and a request that asks for
/// neither is answered with the fastest — "the best time of day to travel with the best
/// traffic conditions".
#[tokio::test]
async fn a_route_is_best_at_what_it_was_optimized_for() {
    let router = emulator();
    create_calculator(&router, "OptimizedRoute", "Here").await;

    let (fastest, fastest_seconds) =
        optimized(&router, "OptimizedRoute", Some("FastestRoute")).await;
    let (shortest, shortest_seconds) =
        optimized(&router, "OptimizedRoute", Some("ShortestRoute")).await;
    let (absent, absent_seconds) = optimized(&router, "OptimizedRoute", None).await;

    assert!(
        shortest <= fastest + TOLERANCE,
        "case \"ShortestRoute\": expected no more ground than the fastest route's \
         {fastest}, got {shortest}"
    );
    assert!(
        fastest_seconds <= shortest_seconds,
        "case \"FastestRoute\": expected no longer than the shortest route's \
         {shortest_seconds} s, got {fastest_seconds} s"
    );
    assert_eq!(
        (absent, absent_seconds),
        (fastest, fastest_seconds),
        "case \"no preference at all\": a request that asks for neither is answered with \
         the fastest route"
    );
}

/// The distance and the travel time of a route asked to optimize for `optimize_for`.
async fn optimized(
    router: &MultiServiceRouter,
    calculator: &str,
    optimize_for: Option<&str>,
) -> (f64, f64) {
    let case = format!("{optimize_for:?}");
    let mut body = route_request(1);
    if let Some(optimize_for) = optimize_for {
        body["OptimizeFor"] = json!(optimize_for);
    }
    let answer = calculate(router, calculator, body).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the route must be served, got {} {:?}",
        answer.status, answer.body
    );
    let summary = answer.json().get("Summary").cloned().unwrap_or(Value::Null);
    (
        number(&case, &summary, "Distance"),
        number(&case, &summary, "DurationSeconds"),
    )
}

// ---------------------------------------------------------------------------
// The ways a request is refused
// ---------------------------------------------------------------------------

/// One refused request: the calculator it addresses, what it sends, and the refusal it
/// earns.
struct RefusalCase {
    case: &'static str,
    calculator: &'static str,
    body: Value,
    status: u16,
    code: &'static str,
    message: String,
    /// The `fieldList` entry's name, or `None` for a rule about a pair of members where
    /// neither value is the one at fault.
    field: Option<&'static str>,
}

/// RULE: each refusal names the member at fault and states the rule it broke — the
/// calculator the account does not hold is not found, and every other row is a 400
/// `ValidationException` whose `fieldList` names where in the request the fault sits.
#[tokio::test]
async fn each_refusal_states_the_rule_the_request_broke() {
    let router = emulator();
    create_calculator(&router, "EsriRoute", "Esri").await;
    create_calculator(&router, "GrabRoute", "Grab").await;
    create_calculator(&router, "HereRoute", "Here").await;

    let with = |member: &str, value: Value| {
        let mut body = route_request(0);
        body[member] = value;
        body
    };

    let rows = vec![
        RefusalCase {
            case: "a calculator the account does not hold",
            calculator: "NeverCreated",
            body: route_request(0),
            status: 404,
            code: "ResourceNotFoundException",
            message: "Route calculator not found: NeverCreated.".to_string(),
            field: None,
        },
        RefusalCase {
            case: "a departure time stated twice",
            calculator: "HereRoute",
            body: {
                let mut body = route_request(0);
                body["DepartureTime"] = wire_time("2038-01-19T03:14:07Z");
                body["DepartNow"] = json!(true);
                body
            },
            status: 400,
            code: "ValidationException",
            message: "'DepartureTime' and 'DepartNow' must not both be specified.".to_string(),
            field: None,
        },
        RefusalCase {
            case: "car preferences on a truck route",
            calculator: "HereRoute",
            body: {
                let mut body = route_request(0);
                body["TravelMode"] = json!("Truck");
                body["CarModeOptions"] = json!({ "AvoidFerries": true });
                body
            },
            status: 400,
            code: "ValidationException",
            message: "'CarModeOptions' is only valid when 'TravelMode' has value Car."
                .to_string(),
            field: Some("CarModeOptions"),
        },
        RefusalCase {
            case: "truck preferences on the default travel mode",
            calculator: "HereRoute",
            body: with("TruckModeOptions", json!({ "AvoidTolls": true })),
            status: 400,
            code: "ValidationException",
            message: "'TruckModeOptions' is only valid when 'TravelMode' has value Truck."
                .to_string(),
            field: Some("TruckModeOptions"),
        },
        RefusalCase {
            case: "a travel mode the provider has no network for",
            calculator: "EsriRoute",
            body: with("TravelMode", json!("Bicycle")),
            status: 400,
            code: "ValidationException",
            message: "'TravelMode' must be one of Car, Truck, Walking when the route \
                      calculator's data provider is Esri."
                .to_string(),
            field: Some("TravelMode"),
        },
        RefusalCase {
            case: "the one travel mode that provider excludes",
            calculator: "GrabRoute",
            body: with("TravelMode", json!("Truck")),
            status: 400,
            code: "ValidationException",
            message: "'TravelMode' must be one of Bicycle, Car, Motorcycle, Walking when \
                      the route calculator's data provider is Grab."
                .to_string(),
            field: Some("TravelMode"),
        },
        RefusalCase {
            case: "a time of arrival that provider does not calculate to",
            calculator: "EsriRoute",
            body: with("ArrivalTime", wire_time("2038-01-19T03:14:07Z")),
            status: 400,
            code: "ValidationException",
            message: "'ArrivalTime' is not supported when the route calculator's data \
                      provider is Esri."
                .to_string(),
            field: Some("ArrivalTime"),
        },
        RefusalCase {
            case: "a departure longitude outside the domain",
            calculator: "HereRoute",
            body: with("DeparturePosition", json!([180.5, 50.0])),
            status: 400,
            code: "ValidationException",
            message: "longitude must be between -180 and 180 degrees".to_string(),
            field: Some("DeparturePosition"),
        },
        RefusalCase {
            case: "a destination latitude outside the domain",
            calculator: "HereRoute",
            body: with("DestinationPosition", json!([9.0, 90.5])),
            status: 400,
            code: "ValidationException",
            message: "latitude must be between -90 and 90 degrees".to_string(),
            field: Some("DestinationPosition"),
        },
        RefusalCase {
            case: "a waypoint outside the domain",
            calculator: "HereRoute",
            body: with("WaypointPositions", json!([[8.7, 50.2], [-180.5, 50.0]])),
            status: 400,
            code: "ValidationException",
            message: "longitude must be between -180 and 180 degrees".to_string(),
            field: Some("WaypointPositions"),
        },
        RefusalCase {
            case: "a departure the network does not reach",
            calculator: "HereRoute",
            body: with("DeparturePosition", json!(AT_SEA.to_vec())),
            status: 400,
            code: "ValidationException",
            message: "The departure position was not found on the route network.".to_string(),
            field: Some("DeparturePosition"),
        },
        RefusalCase {
            case: "a destination the network does not reach",
            calculator: "HereRoute",
            body: with("DestinationPosition", json!(AT_SEA.to_vec())),
            status: 400,
            code: "ValidationException",
            message: "The destination position was not found on the route network."
                .to_string(),
            field: Some("DestinationPosition"),
        },
        RefusalCase {
            case: "neither end on the network",
            calculator: "HereRoute",
            body: {
                let mut body = route_request(0);
                body["DeparturePosition"] = json!(AT_SEA.to_vec());
                body["DestinationPosition"] = json!([-40.0, 40.0]);
                body
            },
            status: 400,
            code: "ValidationException",
            message: "One or more of the input positions were not found on the route \
                      network."
                .to_string(),
            field: None,
        },
        RefusalCase {
            case: "a waypoint the network does not reach",
            calculator: "HereRoute",
            body: with("WaypointPositions", json!([AT_SEA.to_vec()])),
            status: 400,
            code: "ValidationException",
            message: "One or more of the input positions were not found on the route \
                      network."
                .to_string(),
            field: Some("WaypointPositions"),
        },
    ];

    for row in rows {
        let answer = calculate(&router, row.calculator, row.body.clone()).await;
        let case = row.case;
        assert_eq!(
            answer.status, row.status,
            "case {case:?}: expected HTTP {}, got {} {:?}",
            row.status, answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            row.code,
            "case {case:?}: expected {}, got {:?} ({:?})",
            row.code,
            answer.error_code(),
            answer.body
        );
        assert_eq!(
            answer.message(),
            row.message,
            "case {case:?}: expected message {:?}, got {:?}",
            row.message,
            answer.message()
        );
        if row.code != "ValidationException" {
            continue;
        }
        let body = answer.json();
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("FieldValidationFailed"),
            "case {case:?}: a refused field is reported under that reason, got {body}"
        );
        let named: Vec<(String, String)> = body
            .get("fieldList")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| {
                        (
                            entry
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            entry
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let expected: Vec<(String, String)> = row
            .field
            .map(|field| vec![(field.to_string(), row.message.clone())])
            .unwrap_or_default();
        assert_eq!(
            named, expected,
            "case {case:?}: expected fieldList {expected:?}, got {named:?}"
        );
    }

    // The calculators that do exist still serve a route, so every refusal above is
    // about the request and not about the operation.
    for calculator in ["EsriRoute", "GrabRoute", "HereRoute"] {
        let served = calculate(&router, calculator, route_request(1)).await;
        assert_eq!(
            served.status, 200,
            "case {calculator:?}: the calculator must still serve a route, got {} {:?}",
            served.status, served.body
        );
    }
}

/// RULE: a time of arrival IS calculated to by a provider whose documentation does not
/// exclude it, so the refusal above is about that one provider rather than about the
/// member.
#[tokio::test]
async fn a_time_of_arrival_is_calculated_to_by_the_providers_that_support_it() {
    let router = emulator();
    for (calculator, data_source) in [("ArrivalHere", "Here"), ("ArrivalGrab", "Grab")] {
        create_calculator(&router, calculator, data_source).await;
        let mut body = route_request(1);
        body["ArrivalTime"] = wire_time("2038-01-19T03:14:07Z");
        let served = calculate(&router, calculator, body).await;
        assert_eq!(
            served.status, 200,
            "case {data_source:?}: a time of arrival must be calculated to, got {} {:?}",
            served.status, served.body
        );
    }
}
