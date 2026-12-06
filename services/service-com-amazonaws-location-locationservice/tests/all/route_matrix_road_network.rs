// SPDX-License-Identifier: CC0-1.0

//! What a `CalculateRouteMatrix` cell MEASURES: the roads the route travels and the time
//! travelling them takes.
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine: the matrix is calculated through the
//! route calculator resource an earlier request PERSISTED.
//!
//! A route is travel along the roads of a network that carries no diagonal, so neither of
//! a cell's measurements is a function of the straight line between the pair: the ground
//! covered is the length of the runs the route travels, and the time is each run's length
//! at the posted speed of the road it runs on — held down to the travel mode's own top
//! speed where the mode cannot keep up — plus what the run gives up at the junctions it
//! crosses. The suites below assert that over a SET of pairs: the rows differ along the
//! way the journey heads (along one axis, both axes), how far it runs (a few blocks to a
//! quarter of the globe), where on the globe it runs, and which mode travels it.
//!
//! Two independent checks carry most of the weight, neither of them the service's own
//! arithmetic: the great-circle arc between the pair, computed here from the mean radius,
//! which the roads can never be shorter than and (bar a bounded detour) never far longer
//! than; and a pair of journeys of the SAME arc that head different ways, which any
//! duration read off that arc alone would have to report alike.

use std::f64::consts::PI;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, emulator};

/// The mean Earth radius a great-circle arc is measured on, in kilometres: the IUGG mean
/// radius R₁ = 6371.0088 km. Written out here rather than read from the crate so a change
/// to the figure the service measures with fails these tests instead of moving with them.
const MEAN_EARTH_RADIUS_KM: f64 = 6_371.008_8;

/// Seconds in one hour, for reading a cell's `Distance` against the duration beside it as
/// a speed.
const SECONDS_PER_HOUR: f64 = 3_600.0;

/// The fastest any road of this emulator's network is posted at, in km/h: the through
/// class (`src/state/road_graph.rs`). No cell can report ground covered quicker than
/// this, whichever mode asked for it.
const FASTEST_POSTED_KPH: f64 = 90.0;

/// Each modelled travel mode with the TOP speed the service travels it at, in km/h, and a
/// provider that calculates a route of that mode (the `TravelMode` doc: "Bicycle or
/// Motorcycle are only valid when using Grab as a data provider", "Truck is not available
/// for Grab"). The speeds are the emulator's own model, written out here so a change to
/// them fails this suite instead of moving with it.
const MODES: &[(&str, f64, &str)] = &[
    ("Car", 60.0, "Here"),
    ("Truck", 45.0, "Here"),
    ("Walking", 5.0, "Here"),
    ("Bicycle", 16.0, "Grab"),
    ("Motorcycle", 50.0, "Grab"),
];

/// The great-circle arc between two WGS 84 positions, in kilometres: the straight line
/// across the globe, computed from the radius and the angles rather than from the
/// service's own code.
fn arc_km(from: [f64; 2], to: [f64; 2]) -> f64 {
    let (from_latitude, to_latitude) = (from[1] * PI / 180.0, to[1] * PI / 180.0);
    let delta_latitude = to_latitude - from_latitude;
    let delta_longitude = (to[0] - from[0]) * PI / 180.0;
    let haversine = (delta_latitude / 2.0).sin().powi(2)
        + from_latitude.cos() * to_latitude.cos() * (delta_longitude / 2.0).sin().powi(2);
    2.0 * MEAN_EARTH_RADIUS_KM * haversine.sqrt().clamp(0.0, 1.0).asin()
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

/// The one cell a calculator answers for one pair, as the JSON it was served as.
async fn measured_cell(
    router: &MultiServiceRouter,
    case: &str,
    calculator: &str,
    from: [f64; 2],
    to: [f64; 2],
    travel_mode: &str,
) -> Value {
    let body = json!({
        "DeparturePositions": [from.to_vec()],
        "DestinationPositions": [to.to_vec()],
        "TravelMode": travel_mode,
    });
    let served = call(
        router,
        "POST",
        &format!("/routes/v0/calculators/{calculator}/calculate/route-matrix"),
        Some(body),
    )
    .await;
    assert_eq!(
        served.status, 200,
        "case {case:?}: the matrix must be served, got {} {:?}",
        served.status, served.body
    );
    let cell = served
        .json()
        .get("RouteMatrix")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(Value::as_array)
        .and_then(|cells| cells.first())
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the matrix must hold a cell: {}", served.body));
    assert!(
        cell.get("Error").is_none(),
        "case {case:?}: both ends are on the route network, so the cell is measured: {cell}"
    );
    cell
}

/// One cell's member as a number.
fn number(case: &str, cell: &Value, member: &str) -> f64 {
    cell.get(member)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?}: {member} must be a number in {cell}"))
}

/// The pairs a route is measured over. The rows differ along what the rule generalises
/// over: the way the journey heads (due east, due north, both axes at once), how far it
/// runs (a few blocks, a town hop, a long haul, a quarter of the globe), and where on the
/// globe it runs — every end on mapped land the route network covers, so each row is a
/// measured cell rather than an error one.
///
/// `both_axes` is whether the journey spans both axes of the grid: the network carries no
/// diagonal, so such a journey travels strictly further than the line between its ends,
/// while one along a single axis runs along that line.
const PAIRS: &[(&str, [f64; 2], [f64; 2], bool)] = &[
    ("a few blocks east", [23.511, 24.011], [23.519, 24.011], false),
    ("a few blocks north", [23.511, 24.011], [23.511, 24.019], false),
    ("a few blocks across", [23.511, 24.011], [23.519, 24.019], true),
    ("a town hop", [-123.8157, 46.9754], [-123.889, 46.981], true),
    ("a city crossing", [8.6821, 50.1109], [8.75, 50.15], true),
    ("due north for a degree", [23.511, 24.011], [23.511, 25.011], false),
    ("due east for a degree", [23.511, 24.011], [24.511, 24.011], false),
    ("a long haul", [-123.115, 49.285], [-122.339, 47.615], true),
    ("a quarter of the globe", [20.0, 0.0], [110.0, 0.0], false),
    ("near the equator, across it", [23.5, -1.0], [24.5, 1.0], true),
    (
        "across the antimeridian",
        [179.011, -45.011],
        [-179.011, -45.011],
        false,
    ),
];

/// How far past the line between the pair the roads of the network may run, as a
/// multiple of it plus a margin: a staircase of two runs is at most the longer way round
/// a right-angled triangle, a run along a parallel is longer than the arc its ends
/// subtend, and a way that leaves the corridor to reach a through road detours at most one
/// spacing of that network at either end.
///
/// It is the ceiling the one-sided checks below do not give: a journey measured the wrong
/// way round the globe, or on a road model that detoured without bound, would pass
/// "longer than the line" and fail here.
const LONGEST_ROADS: (f64, f64) = (2.0, 30.0);

/// Both of a cell's measurements are the ROADS the route travels: the ground covered is
/// never shorter than the line between the pair — and is strictly longer wherever the
/// journey spans both axes of a network that carries no diagonal — and the time taken is
/// never quicker than those roads or that mode allow, reported as the whole number of
/// seconds a travel time is counted in.
#[tokio::test]
async fn every_measured_cell_is_a_road_length_and_the_time_those_roads_take() {
    for (travel_mode, top_speed_kph, data_source) in MODES {
        let router = emulator();
        create_calculator(&router, "roads", data_source).await;

        for (name, from, to, both_axes) in PAIRS {
            let case = format!("{name} by {travel_mode}");
            let cell = measured_cell(&router, &case, "roads", *from, *to, travel_mode).await;
            let distance_km = number(&case, &cell, "Distance");
            let duration = number(&case, &cell, "DurationSeconds");
            let line_km = arc_km(*from, *to);

            // A travel time is a whole number of seconds, and it goes on the wire as the
            // whole number it is rather than as a double with an empty fractional part.
            assert!(
                cell.get("DurationSeconds").is_some_and(Value::is_i64),
                "case {case:?}: a travel time is carried as the whole number of seconds it \
                 is, got {cell}"
            );
            assert_eq!(
                duration.fract(),
                0.0,
                "case {case:?}: expected whole seconds, got {duration}"
            );

            assert!(
                distance_km >= line_km,
                "case {case:?}: the roads cannot be shorter than the {line_km} km line \
                 between the pair, got {distance_km} km"
            );
            if *both_axes {
                assert!(
                    distance_km > line_km * 1.000_01,
                    "case {case:?}: the network carries no diagonal, so a journey across \
                     both axes must run longer than the {line_km} km line, got \
                     {distance_km} km"
                );
            }
            let (factor, margin_km) = LONGEST_ROADS;
            let longest_km = line_km * factor + margin_km;
            assert!(
                distance_km <= longest_km,
                "case {case:?}: the roads between a pair {line_km} km apart cannot run \
                 past {longest_km} km, got {distance_km} km"
            );

            // The pace the two members imply: the ground the cell reports covered,
            // divided by the time it reports taking. No road of the network is posted
            // above FASTEST_POSTED_KPH and no mode travels above its own top speed, so
            // the pace is under both — and strictly under them, because a route gives way
            // at the junctions it crosses.
            let implied_kph = distance_km / (duration / SECONDS_PER_HOUR);
            for (limit, what) in [
                (*top_speed_kph, "this mode's top speed"),
                (FASTEST_POSTED_KPH, "the fastest road of the network"),
            ] {
                assert!(
                    implied_kph < limit,
                    "case {case:?}: {implied_kph} km/h is not under {what} ({limit} km/h)"
                );
            }
            // And the time the straight line would take at the mode's top speed is not an
            // answer this service can give: the roads are longer and are given way along.
            let straight_line_seconds = line_km / top_speed_kph * SECONDS_PER_HOUR;
            assert!(
                duration > straight_line_seconds,
                "case {case:?}: expected longer than the straight line's \
                 {straight_line_seconds} s, got {duration}"
            );
        }
    }
}

/// Two journeys of the SAME length as the crow flies, one along a single axis and one
/// across both: the one across both travels further and takes longer, because the roads
/// it has to take run further.
///
/// This is what tells a measurement read off the road network apart from one computed
/// from the arc between the pair: a function of that arc alone has to answer the two
/// alike. The pairs are built on the equator, where a degree of longitude and a degree of
/// latitude are the same ground, so the two arcs agree without either being the
/// service's own arithmetic.
#[tokio::test]
async fn two_pairs_the_same_distance_apart_are_timed_by_the_roads_each_one_takes() {
    let router = emulator();
    create_calculator(&router, "orientation", "Here").await;

    // 0.2° due east, and the same arc headed north-east: 0.2 / sqrt(2) on each axis.
    let base = [20.011, 0.011];
    let along_one_axis = [base[0] + 0.2, base[1]];
    let across_both = [base[0] + 0.141_421_356, base[1] + 0.141_421_356];
    let (east, diagonal) = (arc_km(base, along_one_axis), arc_km(base, across_both));
    assert!(
        (east - diagonal).abs() / east < 1e-4,
        "the two pairs must be the same distance apart as the crow flies, got {east} km and \
         {diagonal} km"
    );

    for travel_mode in ["Car", "Walking"] {
        let straight = measured_cell(
            &router,
            &format!("{travel_mode} along one axis"),
            "orientation",
            base,
            along_one_axis,
            travel_mode,
        )
        .await;
        let bent = measured_cell(
            &router,
            &format!("{travel_mode} across both axes"),
            "orientation",
            base,
            across_both,
            travel_mode,
        )
        .await;
        for member in ["Distance", "DurationSeconds"] {
            let along = number("along one axis", &straight, member);
            let across = number("across both axes", &bent, member);
            assert!(
                across > along,
                "case {travel_mode:?}/{member}: the journey across both axes takes the \
                 roads the grid carries, so its {member} must exceed the single axis' \
                 {along}, got {across}"
            );
        }
    }
}

/// What paces a journey is the ROAD it travels, not the mode alone: two modes whose top
/// speeds straddle a street's posted speed are timed alike across a town, where the
/// street holds them both, and apart over a journey long enough to join the through
/// network, where the quicker mode's own top speed is what holds it.
#[tokio::test]
async fn the_road_a_journey_travels_paces_it_and_not_the_travel_mode_alone() {
    let router = emulator();
    // `Grab` so that both `Car` and `Motorcycle` are calculated through one calculator.
    create_calculator(&router, "pace", "Grab").await;

    // Both ends sit on streets of the grid; the first pair spans a few blocks on either
    // axis, which cannot reach an access point of the through network, and the second
    // spans a whole degree of latitude, which can.
    for (case, from, to, same_duration) in [
        (
            "across a town",
            [23.511, 24.011],
            [23.519, 24.019],
            true,
        ),
        (
            "between towns",
            [23.511, 24.011],
            [23.511, 25.011],
            false,
        ),
    ] {
        let mut measured: Vec<(&str, f64, f64)> = Vec::new();
        for travel_mode in ["Car", "Motorcycle"] {
            let cell = measured_cell(
                &router,
                &format!("{case} by {travel_mode}"),
                "pace",
                from,
                to,
                travel_mode,
            )
            .await;
            measured.push((
                travel_mode,
                number(case, &cell, "Distance"),
                number(case, &cell, "DurationSeconds"),
            ));
        }
        let [(quicker_mode, quicker_km, quicker), (slower_mode, slower_km, slower)] =
            [measured[0], measured[1]];
        assert_eq!(
            quicker == slower,
            same_duration,
            "case {case:?}: expected {quicker_mode} and {slower_mode} to be timed \
             {} ({quicker} s and {slower} s)",
            if same_duration { "alike" } else { "apart" }
        );
        if !same_duration {
            assert!(
                quicker < slower,
                "case {case:?}: {quicker_mode} tops out above {slower_mode}, so it must be \
                 the quicker of the two, got {quicker} s and {slower} s"
            );
        }
        assert!(
            (quicker_km - slower_km).abs() / quicker_km.max(1.0) < 1e-9,
            "case {case:?}: both modes travel the same roads here, so the ground covered \
             must agree, got {quicker_km} km and {slower_km} km"
        );
    }
}
