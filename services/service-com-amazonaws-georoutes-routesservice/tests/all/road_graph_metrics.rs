// SPDX-License-Identifier: CC0-1.0

//! What a route metric of this service IS: the length of a path the road network offers,
//! and the time travelling that path takes at the speeds of the roads it runs on.
//!
//! `RouteMatrixEntry.Distance`/`Duration` and `RouteSummary.Distance`/`Duration` are "the
//! total distance of travel for the route" and "the expected duration of travel"
//! (`smithy_query(query="shape",shape="RouteMatrixEntry")`); the model fixes no routing
//! algorithm, so what these suites pin is the rule a road answer follows, over a class of
//! requests rather than one recorded pair:
//!
//! * a route travels ALONG roads, and the roads of this network run north-south or
//!   east-west, so no route is shorter than the rectilinear journey between its endpoints
//!   — strictly longer than the straight line for any pair that is not axis-aligned;
//! * a route's duration is the sum of its stretches at the pace of the road each one runs
//!   on — its posted speed, held down to the travel mode's own top speed, less what is
//!   given up at the junctions it gives way at, one per block of travel at most — so the
//!   speed a journey implies is a pace of the network's roads, it is higher on the roads
//!   that are posted higher and lose less at a crossing, and a journey long enough to be
//!   worth reaching the fast classes for implies more of a speed than a short one that
//!   cannot.
//!
//! The tables span what the rule generalises over: separation (hundreds of metres to
//! hundreds of kilometres), bearing (east-west, north-south, diagonal), hemisphere, the
//! class of road travelled, the travel mode and the routing objective.
//!
//! The numbered roads are the network's through-road grid, joined and left where they meet
//! one another rather than wherever a street crosses them, so a third rule follows: whether
//! a journey can travel them is decided by its own LENGTH against the spacing of those
//! access points, not by how near one its endpoints happen to fall. A journey shorter than
//! that spacing is paced by the local streets, and the connections OptimizeWaypoints reports
//! are read off the same traversal as every other metric of this service.
use serde_json::{json, Value};

use crate::routing::{great_circle_m, int, position, post, routes_service, ISOLINES, MATRIX, OPTIMIZE, ROUTES};

/// The grid's road spacing in degrees, as `src/state.rs` holds it (`ROAD_SPACING_DEG`): a
/// submitted position is matched onto a road at most half of it away in each axis, which is
/// the only part of a reported distance that is not travel along the roads.
///
/// This module owns the copies of `src/state.rs`'s network parameters that the suites of this
/// target read, so a sibling suite reads them from here rather than keeping a second copy that
/// can drift from the source on its own.
pub(crate) const ROAD_SPACING_DEG: f64 = 0.000_5;

/// How far off the decimal coordinate grid a caller writes a position on the carriageways of
/// this network sit, in degrees, as `src/state.rs` holds it (`CARRIAGEWAY_OFFSET_DEG`): the
/// road at grid index `i` runs at `i * ROAD_SPACING_DEG + CARRIAGEWAY_OFFSET_DEG`, so a
/// coordinate written to four or five decimals is never a coordinate of a road and a
/// position is matched onto the carriageway nearest it rather than left where it was
/// written.
pub(crate) const CARRIAGEWAY_OFFSET_DEG: f64 = 0.000_164;

/// The coordinate the road at grid index `index` runs at (`road_coordinate` in
/// `src/state.rs`): the longitude of a road running north-south, the latitude of one
/// running east-west. The offset is a whole number of the network's own precision, so the
/// carriageway sits at a coordinate the geometry carries exactly and the arithmetic here is
/// rounded to it rather than left with its own residue.
pub(crate) fn road_line(index: i64) -> f64 {
    at_the_networks_precision(index as f64 * ROAD_SPACING_DEG + CARRIAGEWAY_OFFSET_DEG)
}

/// `coordinate` at the precision the network's geometry carries ([`POLYLINE_PRECISION`]).
pub(crate) fn at_the_networks_precision(coordinate: f64) -> f64 {
    let scale = 10_f64.powi(POLYLINE_PRECISION);
    (coordinate * scale).round() / scale
}

/// The grid index of the road nearest `coordinate`, i.e. the one a position there is matched
/// onto.
pub(crate) fn road_index(coordinate: f64) -> i64 {
    ((coordinate - CARRIAGEWAY_OFFSET_DEG) / ROAD_SPACING_DEG).round() as i64
}

/// `coordinate` moved ONTO the road of the network nearest it: the coordinate a position
/// matched onto that road reports.
pub(crate) fn on_a_road(coordinate: f64) -> f64 {
    road_line(road_index(coordinate))
}

/// `coordinate` moved to the point MIDWAY between the road nearest it and the next one: as
/// far from either as a position inside this network's coverage gets in that axis, so a
/// position there is matched onto the road of the other orientation.
pub(crate) fn between_roads(coordinate: f64) -> f64 {
    off_the_road_by(coordinate, 0.5)
}

/// `coordinate` moved `phase` of the grid's road spacing past the road nearest it: how far a
/// submitted coordinate lies from the carriageway it is matched onto is what decides how far
/// the match moves it, so a suite reading that distance spans it with a row per phase.
///
/// The result is written at the network's own precision, a decimal form a JSON request
/// carries and reads back without loss, so what the service receives is the coordinate the
/// row names.
pub(crate) fn off_the_road_by(coordinate: f64, phase: f64) -> f64 {
    at_the_networks_precision(on_a_road(coordinate) + phase * ROAD_SPACING_DEG)
}

/// Whether `coordinate` is the coordinate the GRID LINE of a road of the network runs at,
/// within the `POSITION_EPSILON` of `src/state.rs` below which two positions are the same
/// place.
///
/// A carriageway is pinned to that line at the junctions along it and bows off it in
/// between ([`CARRIAGEWAY_BOW_DEG`]), so this is the question to ask of a coordinate a
/// CALLER wrote; a coordinate READ OFF a carriageway is answered by
/// [`on_a_carriageway_line`].
pub(crate) fn on_a_road_line(coordinate: f64) -> bool {
    (coordinate - on_a_road(coordinate)).abs() <= 1e-7
}

/// How far off its grid line a carriageway of this network runs, in degrees, as
/// `src/state.rs` holds it (`CARRIAGEWAY_BOW_M`, a lane's width): a road is a surveyed curve
/// pinned to its grid line at every junction and bowing off it in between, so a coordinate
/// read off a carriageway lies within this of the line rather than exactly on it. In degrees
/// the bow is widest in longitude at the highest latitude these suites use (~49.5°, where a
/// degree of longitude is ~72 km), with the network's own precision on top.
pub(crate) const CARRIAGEWAY_BOW_DEG: f64 = 1.5 / 72_000.0 + 1e-6;

/// How far off its grid line a carriageway of this network runs, in metres, as
/// `src/state.rs` holds it (`CARRIAGEWAY_BOW_M`): the widest a point read off a carriageway
/// lies from the road's grid line, and so the widest a match can move a position that was
/// written on that line.
pub(crate) const CARRIAGEWAY_BOW_M: f64 = 1.5;

/// Whether `coordinate` is a coordinate of a CARRIAGEWAY of the network: the grid line of a
/// road of the network, give or take the bow that road runs with ([`CARRIAGEWAY_BOW_DEG`]).
/// A position READ OFF the network lies on a carriageway, so one of its two coordinates is
/// one of these.
pub(crate) fn on_a_carriageway_line(coordinate: f64) -> bool {
    (coordinate - on_a_road(coordinate)).abs() <= CARRIAGEWAY_BOW_DEG
}

/// Whether the step from `from` to `to` runs ALONG one road of the network: one of the two
/// coordinates holds to within the bow the carriageway runs with ([`CARRIAGEWAY_BOW_DEG`]),
/// while the other moves as far as the step travels. A step that cut across the block
/// between two roads would move both by the grid's own spacing.
pub(crate) fn runs_along_one_road(from: [f64; 2], to: [f64; 2]) -> bool {
    (0..2).any(|axis| (from[axis] - to[axis]).abs() <= CARRIAGEWAY_BOW_DEG)
}

/// Whether the step from `from` to `to` runs ALONG one road of the network, as a road-snap
/// answer PUBLISHES the two: [`runs_along_one_road`] widened by the grid the answer is
/// published on, which can move each of the two coordinates across the road by half a step.
pub(crate) fn runs_along_one_published_road(from: [f64; 2], to: [f64; 2]) -> bool {
    (0..2).any(|axis| {
        (from[axis] - to[axis]).abs() <= CARRIAGEWAY_BOW_DEG + PUBLISHED_SNAP_STEP_DEG
    })
}

/// Posted speeds of the classes of road the network carries, in km/h, as `src/state.rs`
/// holds them (`MOTORWAY_SPEED_KPH`, `TRUNK_SPEED_KPH`, `STREET_SPEED_KPH`,
/// `FOOTPATH_SPEED_KPH`).
const MOTORWAY_SPEED_KPH: f64 = 110.0;
const TRUNK_SPEED_KPH: f64 = 85.0;
pub(crate) const STREET_SPEED_KPH: f64 = 50.0;
const FOOTPATH_SPEED_KPH: f64 = 5.0;

/// Metres per second in one km/h.
pub(crate) const KPH_TO_MPS: f64 = 1_000.0 / 3_600.0;

/// Decimal digits of a coordinate a response carries, as `src/state.rs` holds it
/// (`POSITION_PRECISION`): this API expresses a `Position` to a ten-millionth of a degree.
pub(crate) const POSITION_PRECISION: i32 = 7;

/// Decimal digits of a coordinate the network's own geometry carries, as `src/state.rs`
/// holds it (`POLYLINE_PRECISION`): a point READ OFF the network — the place a submitted
/// position matched onto a road, a vertex of a road's shape — is carried to a millionth of a
/// degree, about a tenth of a metre.
pub(crate) const POLYLINE_PRECISION: i32 = 6;

/// Decimal digits a ROAD-SNAP match is PUBLISHED to, as `src/state.rs` holds it
/// (`SNAP_POSITION_PRECISION`): `SnapToRoads` reports each snapped trace point and each
/// vertex of its snapped geometry to a hundred-thousandth of a degree, a grid of its own and
/// coarser than the [`POSITION_PRECISION`] a routed place is reported on.
pub(crate) const SNAP_POSITION_PRECISION: i32 = 5;

/// Decimal places a match CONFIDENCE is published to, as `src/state.rs` holds it
/// (`SNAP_CONFIDENCE_PRECISION`): `SnapToRoads` reports a match score to a hundredth.
pub(crate) const SNAP_CONFIDENCE_PRECISION: i32 = 2;

/// One step of the grid a road-snap match is published on, in degrees.
pub(crate) const PUBLISHED_SNAP_STEP_DEG: f64 = 1e-5;

/// The widest, in degrees, a published coordinate lies from the point of the carriageway it
/// was read off: half a step of the grid it is published on.
pub(crate) const PUBLISHED_SNAP_SLACK_DEG: f64 = PUBLISHED_SNAP_STEP_DEG / 2.0;

/// One step of that grid in METRES, measured in latitude, where a degree is longest: the
/// widest two published coordinates of one place can differ by.
pub(crate) const PUBLISHED_SNAP_STEP_M: f64 = PUBLISHED_SNAP_STEP_DEG * METRES_PER_DEGREE_LAT;

/// The widest, in metres, a published position lies from the point of the carriageway it was
/// read off: half a step in each axis.
pub(crate) const PUBLISHED_SNAP_SLACK_M: f64 = PUBLISHED_SNAP_STEP_M / 2.0 * std::f64::consts::SQRT_2;

/// Whether `coordinate`, as a road-snap answer PUBLISHES it, is a coordinate of a CARRIAGEWAY
/// of the network: [`on_a_carriageway_line`] widened by the grid the answer is published on
/// ([`PUBLISHED_SNAP_SLACK_DEG`]), which is the most the publication can have moved it.
pub(crate) fn on_a_published_carriageway_line(coordinate: f64) -> bool {
    (coordinate - on_a_road(coordinate)).abs() <= CARRIAGEWAY_BOW_DEG + PUBLISHED_SNAP_SLACK_DEG
}

/// Whether `coordinate`, as a road-snap answer PUBLISHES it, is the GRID LINE of a road of
/// the network: [`on_a_road_line`] widened by that same grid. A junction of the network is
/// published as the nearest point of the grid to it, which is within half a step of the line.
pub(crate) fn on_a_published_road_line(coordinate: f64) -> bool {
    (coordinate - on_a_road(coordinate)).abs() <= PUBLISHED_SNAP_SLACK_DEG
}

/// Every [`FOOTPATH_EVERY`]th meridian road the numbered classes leave over is a footpath,
/// as `src/state.rs` holds it (`FOOTPATH_EVERY`): pedestrians only, so no vehicle of this
/// network is ever matched onto one.
pub(crate) const FOOTPATH_EVERY: i64 = 10;

/// Seconds given up at one at-grade junction of a road of each class, as `src/state.rs`
/// holds them (`MOTORWAY_JUNCTION_DELAY_S`, `TRUNK_JUNCTION_DELAY_S`,
/// `STREET_JUNCTION_DELAY_S`): a motorway's crossings are grade-separated, a trunk road has
/// priority at its own, and a local street gives way at every block. A pedestrian queues at
/// none of them.
const MOTORWAY_JUNCTION_DELAY_S: f64 = 0.0;
const TRUNK_JUNCTION_DELAY_S: f64 = 1.5;
const STREET_JUNCTION_DELAY_S: f64 = 6.0;

/// The top speed of `mode` itself, in km/h
/// (`ComAmazonawsGeoroutesRoutesserviceState::travel_mode_speeds` in `src/state.rs`): a
/// pedestrian walks at the footpath pace on any road, a scooter and an intermodal journey
/// are held to 45 km/h, a truck to 90 and a transit vehicle to 80, and a car keeps up with
/// any road of the network.
fn top_speed_kph(mode: &str) -> f64 {
    match mode {
        "Pedestrian" => FOOTPATH_SPEED_KPH,
        "Scooter" | "Intermodal" => 45.0,
        "Transit" => 80.0,
        "Truck" => 90.0,
        _ => MOTORWAY_SPEED_KPH,
    }
}

/// The pace, in metres per second, that travel of `mode` makes along a road posted at
/// `posted_kph` whose junctions cost `delay_s` each: its free-flow speed less what it gives
/// up at those junctions, which a run gives way at once per BLOCK of travel at most
/// ([`BLOCK_M`]). It is a property of the road and of the traveller, so it is the same pace
/// whichever way the run heads and wherever on the globe it runs.
pub(crate) fn pace_mps(posted_kph: f64, delay_s: f64, mode: &str) -> f64 {
    let free_flow = (posted_kph * KPH_TO_MPS).min(top_speed_kph(mode) * KPH_TO_MPS);
    BLOCK_M / (BLOCK_M / free_flow + delay_s)
}

/// Metres a traveller runs between the junctions it gives way at, as `src/state.rs` holds
/// it (`BLOCK_LENGTH_M`): the grid's spacing measured on the ground.
///
/// A degree of longitude is shorter than a degree of latitude everywhere but the equator, so
/// this is also the LONGEST a block of this grid is on the ground: a block of a road running
/// east-west is never longer than it.
pub(crate) const BLOCK_M: f64 = ROAD_SPACING_DEG * METRES_PER_DEGREE_LAT;

/// Vertices the network holds a carriageway's ALIGNMENT by per block of it, as `src/state.rs`
/// holds it (`CARRIAGEWAY_VERTICES_PER_BLOCK`): the junction at each end of the block and the
/// bends between them. A road IS the line through them, so this is the resolution of any
/// geometry this service reports for travel along a road.
pub(crate) const CARRIAGEWAY_VERTICES_PER_BLOCK: f64 = 4.0;

/// Most alignment vertices a line this service reports carries along ONE road, as
/// `src/state.rs` holds it (`MAX_SHAPE_POINTS`): a stretch carrying more of them than this is
/// reported on its JUNCTIONS instead, so the vertices of a reported line are bounded by the
/// network's own rule rather than by how far a request asked to travel.
pub(crate) const MAX_SHAPE_POINTS: usize = 32;

/// The slowest and the fastest pace, in metres per second, travel of `mode` can make on
/// this network at `latitude`.
///
/// A pedestrian may use the streets and the footpaths and queues at no junction, so it
/// walks at its own pace whatever road it is on; every other mode may use the streets and
/// the numbered roads, so its slowest pace is a street's — posted at
/// [`STREET_SPEED_KPH`] and giving way at every block — and its fastest a motorway's,
/// which loses nothing at a crossing.
fn speed_bounds_mps(mode: &str) -> (f64, f64) {
    let top = top_speed_kph(mode) * KPH_TO_MPS;
    if mode == "Pedestrian" {
        return (top, top);
    }
    (
        pace_mps(STREET_SPEED_KPH, STREET_JUNCTION_DELAY_S, mode),
        (MOTORWAY_SPEED_KPH * KPH_TO_MPS).min(top),
    )
}

/// The rectilinear journey between two positions, in metres: the north-south leg and the
/// east-west leg a traveller on a grid of meridian and parallel roads has to cover. It is
/// measured at the latitude where the east-west leg is SHORTEST, so it is a lower bound on
/// any staircase between the two positions however the route splits its legs up.
fn rectilinear_m(from: [f64; 2], to: [f64; 2]) -> f64 {
    let north_south = great_circle_m([from[0], from[1]], [from[0], to[1]]);
    let east_west = great_circle_m([from[0], from[1]], [to[0], from[1]])
        .min(great_circle_m([from[0], to[1]], [to[0], to[1]]));
    north_south + east_west
}

/// One pair per row, differing in separation, bearing and hemisphere. Every position is in
/// mapped territory and every pair is connected by road, so each is routed.
const PAIRS: [(&str, [f64; 2], [f64; 2]); 7] = [
    ("a few hundred metres east", [-123.1017, 49.2823], [-123.0963, 49.2823]),
    ("a kilometre north", [-123.1017, 49.2823], [-123.1017, 49.2913]),
    ("a few kilometres diagonally", [-123.1017, 49.2823], [-123.1431, 49.2487]),
    ("tens of kilometres diagonally", [-122.3321, 47.6062], [-122.1037, 47.3129]),
    ("hundreds of kilometres north to south", [-122.3321, 47.6062], [-122.6784, 45.5152]),
    ("hundreds of kilometres west to east", [-122.3321, 47.6062], [-119.8743, 47.4221]),
    ("a diagonal pair in the southern hemisphere", [151.2093, -33.8688], [150.8931, -34.0522]),
];

/// No cell of a matrix is shorter than the rectilinear journey between its pair, and the
/// speed it implies is a speed of the roads the traveller is allowed on: the two members
/// are one traversal of the graph, not two numbers.
#[tokio::test]
async fn every_cell_is_a_path_of_the_road_graph_and_the_time_it_takes_on_it() {
    let router = routes_service();
    let modes = ["Car", "Truck", "Scooter", "Pedestrian"];
    // The matching hops at the two ends are the only part of a reported distance that is
    // not travel along a road, and a match moves a position at most half the grid spacing
    // in each axis.
    let slack_m = 4.0 * ROAD_SPACING_DEG * 111_320.0;

    for mode in modes {
        for objective in ["FastestRoute", "ShortestRoute"] {
            for (pair, origin, destination) in PAIRS {
                let case = format!("{mode}, {objective}, {pair}");
                let cell = cell(&router, origin, destination, mode, objective, &case).await;
                let distance = int(&cell, "Distance", &case);
                let duration = int(&cell, "Duration", &case);
                let rectilinear = rectilinear_m(origin, destination);
                assert!(
                    distance as f64 + slack_m >= rectilinear,
                    "case {case:?}: the roads run north-south and east-west, so the route covers \
                     the {rectilinear:.0} m rectilinear journey at least, got {distance}"
                );
                assert!(
                    duration > 0,
                    "case {case:?}: travelling {distance} m takes time, got {duration}"
                );
                let implied = distance as f64 / duration as f64;
                let (slowest, fastest) = speed_bounds_mps(mode);
                assert!(
                    implied >= slowest - 0.5 && implied <= fastest + 0.5,
                    "case {case:?}: {distance} m in {duration} s implies {implied:.2} m/s, outside \
                     the {slowest:.2}..{fastest:.2} m/s the roads this mode may travel carry it at"
                );
            }
        }
    }
}

/// The hierarchy reaches the answer: for a mode that can travel a road faster than a local
/// street carries it, a journey long enough to be worth joining the fast classes for
/// implies more of a speed than a short one that spends its length on the local roads. For
/// a mode held slower than every road of the network, the mode's own top speed is what
/// every journey implies, however long it is.
#[tokio::test]
async fn a_journey_worth_taking_the_fast_roads_implies_more_of_a_speed_than_a_local_one() {
    let router = routes_service();

    for mode in ["Car", "Truck", "Scooter", "Pedestrian"] {
        let (slowest, top) = speed_bounds_mps(mode);
        let mut speeds: Vec<(&str, f64)> = Vec::new();
        for (pair, origin, destination) in [PAIRS[0], PAIRS[3], PAIRS[4]] {
            let case = format!("{mode}, {pair}");
            let cell = cell(&router, origin, destination, mode, "FastestRoute", &case).await;
            let (distance, duration) = (int(&cell, "Distance", &case), int(&cell, "Duration", &case));
            speeds.push((pair, distance as f64 / duration as f64));
        }
        if mode == "Pedestrian" {
            // Every road of the network is posted above a walker's own top speed and a
            // walker queues at no junction, so the mode is what paces any journey it
            // makes, whatever roads it travels.
            for (pair, speed) in &speeds {
                let case = format!("{mode}, {pair}");
                assert!(
                    (speed - top).abs() <= 0.2,
                    "case {case:?}: every road carries this mode at its own {top:.2} m/s, so that \
                     is the pace of any journey it makes, got {speed:.2} m/s"
                );
            }
            continue;
        }
        let (local_pair, local) = speeds[0];
        for (pair, speed) in &speeds[1..] {
            assert!(
                *speed > local,
                "case {mode:?}: {pair:?} travels the fast classes, so it must imply more of a \
                 speed than {local_pair:?}, got {speed:.2} m/s against {local:.2} m/s"
            );
        }
        // And a journey of hundreds of kilometres is not priced at a local-street pace,
        // which is the lowest pace any road this mode may use carries it at.
        let (long_pair, long) = speeds[speeds.len() - 1];
        assert!(
            long > slowest,
            "case {mode:?}: {long_pair:?} runs on the fast classes, so it must imply more than \
             the {slowest:.2} m/s a street carries travel at, got {long:.2} m/s"
        );
    }
}

/// The road travelled is what turns a distance into a duration: three runs of the same
/// length along a motorway, a trunk road and a street take times in the order of those
/// three roads' paces — each road's posted speed less what its own junctions cost — and the
/// same run on foot takes the footpath pace.
///
/// Each row is a run straight along one parallel road of the grid, taken as the shortest
/// route so that the path is that road: the parallel road nearest latitude 49.4 is at a
/// multiple of 400 grid steps, where the network puts a motorway, the one nearest 49.45 is at
/// a multiple of 100, where it puts a trunk road, and the one nearest 49.4505 is at neither,
/// so it carries a street (`class_of` in `src/state.rs`). Each run is driven along the
/// carriageway itself ([`on_a_road`]), which is not the round decimal the road is named by
/// here.
#[tokio::test]
async fn the_duration_of_a_run_is_its_length_at_the_pace_of_the_road_it_runs_on() {
    let router = routes_service();
    // name, the latitude the run follows, the speed the road is posted at, what one of its
    // junctions costs.
    let runs: [(&str, f64, f64, f64); 3] = [
        ("along a motorway", on_a_road(49.4), MOTORWAY_SPEED_KPH, MOTORWAY_JUNCTION_DELAY_S),
        ("along a trunk road", on_a_road(49.45), TRUNK_SPEED_KPH, TRUNK_JUNCTION_DELAY_S),
        ("along a street", on_a_road(49.4505), STREET_SPEED_KPH, STREET_JUNCTION_DELAY_S),
    ];
    // A longitude midway between two meridian roads, so the run's endpoints match onto the
    // parallel road they sit on rather than onto a meridian crossing it.
    let (west, east) = (between_roads(-123.097_23), between_roads(-123.067_23));

    let mut measured: Vec<(&str, i64, i64, f64)> = Vec::new();
    for (case, latitude, posted_kph, delay_s) in runs {
        let cell = cell(
            &router,
            [west, latitude],
            [east, latitude],
            "Car",
            "ShortestRoute",
            case,
        )
        .await;
        let (distance, duration) = (int(&cell, "Distance", case), int(&cell, "Duration", case));
        let implied = distance as f64 / duration as f64;
        let pace = pace_mps(posted_kph, delay_s, "Car");
        assert!(
            (implied - pace).abs() <= 1.0,
            "case {case:?}: a run along this road is travelled at the {pace:.2} m/s it carries \
             travel at — {posted_kph} km/h less {delay_s} s at each of its junctions — got \
             {distance} m in {duration} s, i.e. {implied:.2} m/s"
        );
        measured.push((case, distance, duration, implied));
    }

    // The three runs cover the same ground to within the scale of their own latitudes, so
    // what differs between them is the road.
    let shortest = measured.iter().map(|run| run.1).min().unwrap_or_default();
    let longest = measured.iter().map(|run| run.1).max().unwrap_or_default();
    assert!(
        (longest - shortest) <= 10,
        "the three runs must cover the same distance for the comparison to be about the road, \
         got {measured:?}"
    );
    for pair in measured.windows(2) {
        let ((quicker, _, quicker_duration, _), (slower, _, slower_duration, _)) = (pair[0], pair[1]);
        assert!(
            quicker_duration < slower_duration,
            "case {slower:?}: a road posted lower takes longer over the same ground than \
             {quicker:?}, got {slower_duration} s against {quicker_duration} s"
        );
    }

    // The travel mode holds the speed down where the mode is the slower of the two: on foot
    // the same run takes the footpath pace whatever the road is posted at.
    for (case, latitude, _, _) in runs {
        let case = &format!("{case} on foot");
        let cell = cell(
            &router,
            [west, latitude],
            [east, latitude],
            "Pedestrian",
            "ShortestRoute",
            case,
        )
        .await;
        let (distance, duration) = (int(&cell, "Distance", case), int(&cell, "Duration", case));
        let implied = distance as f64 / duration as f64;
        assert!(
            (implied - FOOTPATH_SPEED_KPH * KPH_TO_MPS).abs() <= 0.2,
            "case {case:?}: a walker covers the ground at walking pace whatever the road is \
             posted at, got {distance} m in {duration} s, i.e. {implied:.2} m/s"
        );
    }
}

/// One traversal serves every operation that reports a route metric: the matrix cell for a
/// pair and the direct route for that pair are the same path, so they report the same
/// distance and the same duration.
#[tokio::test]
async fn the_matrix_cell_and_the_direct_route_report_the_same_traversal() {
    let router = routes_service();

    for mode in ["Car", "Pedestrian"] {
        for (pair, origin, destination) in PAIRS {
            let case = format!("{mode}, {pair}");
            let cell = cell(&router, origin, destination, mode, "FastestRoute", &case).await;
            let (status, answer, _) = post(
                &router,
                ROUTES,
                &json!({
                    "Origin": origin,
                    "Destination": destination,
                    "TravelMode": mode,
                    "OptimizeRoutingFor": "FastestRoute",
                }),
            )
            .await;
            assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");
            let summary = &answer["Routes"][0]["Summary"];
            assert_eq!(
                (int(summary, "Distance", &case), int(summary, "Duration", &case)),
                (int(&cell, "Distance", &case), int(&cell, "Duration", &case)),
                "case {case:?}: the cell and the direct route are one traversal, got {summary:?} \
                 against {cell:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Reaching the numbered through-roads
// ---------------------------------------------------------------------------

/// How many grid roads apart the network's numbered through-roads sit, as `src/state.rs`
/// holds it (`TRUNK_EVERY`). It is also the spacing of the ACCESS POINTS travel joins and
/// leaves the numbered network at (`access_spacing_m` in `src/state/road_graph.rs`): a
/// numbered road is joined where it meets another of them, not wherever a street crosses it.
///
/// Every road at a multiple of it is numbered and controlled-access, so it is also what says
/// which roads carry no pedestrian (`class_of`/`allows_of` in `src/state.rs`).
pub(crate) const TRUNK_EVERY: i64 = 100;

/// Metres per degree of latitude, as `src/state.rs` holds it (`METRES_PER_DEGREE_LAT`).
pub(crate) const METRES_PER_DEGREE_LAT: f64 = 110_574.0;

/// The shortest journey near `latitude` that can join the numbered network at all: the
/// closer together of the two orientations' access points, because a journey shorter than
/// that has no way onto a through-road at either of its ends whichever way it runs. The
/// access points sit [`TRUNK_EVERY`] grid roads apart ALONG the road they are on, so the
/// ones on a road running east-west close up with the grid's lines of longitude.
pub(crate) fn shortest_journey_that_joins_a_through_road_m(latitude: f64) -> f64 {
    let along_a_parallel =
        TRUNK_EVERY as f64 * ROAD_SPACING_DEG * 111_320.0 * latitude.to_radians().cos().abs();
    let along_a_meridian = TRUNK_EVERY as f64 * ROAD_SPACING_DEG * METRES_PER_DEGREE_LAT;
    along_a_parallel.min(along_a_meridian)
}

/// The pace, in metres per second, that travel of `mode` makes along a LOCAL STREET: posted
/// at [`STREET_SPEED_KPH`] and giving way at a junction every block. Nothing confined to the
/// streets covers ground faster than this.
pub(crate) fn street_pace_mps(mode: &str) -> f64 {
    pace_mps(STREET_SPEED_KPH, STREET_JUNCTION_DELAY_S, mode)
}

/// Whether `position` sits on LOCAL STREETS in both axes rather than on one of the numbered
/// through-roads. A journey from an end that already sits on a numbered road travels it from
/// where it sits and needs no access point, so such a pair would not exercise the rule.
fn is_on_local_streets(position: [f64; 2]) -> bool {
    position
        .iter()
        .all(|coordinate| road_index(*coordinate) % TRUNK_EVERY != 0)
}

/// Journeys between positions on local streets, spanning fractions and multiples of the
/// spacing of the numbered network's access points, the bearing the journey runs on and both
/// hemispheres. Each is a pair the network routes; the expectation per row is derived from
/// the row's own separation rather than written down, so the table says only what the
/// journeys ARE.
const JOURNEYS: [(&str, [f64; 2], [f64; 2]); 10] = [
    ("a third of the access spacing, diagonally", [-122.3327, 47.60615], [-122.322096, 47.613349]),
    ("two thirds of it, diagonally", [-122.3327, 47.60615], [-122.311487, 47.620552]),
    ("just under it, diagonally", [-122.3327, 47.60615], [-122.299116, 47.628949]),
    ("half of it, due east", [-122.3327, 47.60615], [-122.307708, 47.60615]),
    ("half of it, due north", [-122.3327, 47.60615], [-122.3327, 47.623116]),
    ("half again, diagonally", [-122.3327, 47.60615], [-122.279667, 47.642153]),
    ("four times it, diagonally", [-122.3327, 47.60615], [-122.191277, 47.702158]),
    ("twelve times it, diagonally", [-122.3327, 47.60615], [-121.90843, 47.894173]),
    ("under half of it, southern hemisphere", [151.2071, -33.8679], [151.22124, -33.85608]),
    ("six times it, southern hemisphere", [151.2071, -33.8679], [151.419242, -33.690565]),
];

/// A journey too short to reach the numbered network is paced by the LOCAL STREETS it is
/// confined to; one long enough to join it covers ground faster than any street carries
/// travel.
///
/// The numbered roads are joined where they meet one another, [`TRUNK_EVERY`] grid roads
/// apart, so what decides whether a journey can travel them is its own LENGTH — not how near
/// one of them its endpoints happen to fall. Each row is asked for through OptimizeWaypoints,
/// whose connection metrics are read off the same traversal, and the row's separation decides
/// which side of the access spacing it is on.
#[tokio::test]
async fn a_journey_travels_the_through_roads_only_once_it_is_long_enough_to_join_them() {
    let router = routes_service();
    let street_pace = street_pace_mps("Car");

    for (case, origin, destination) in JOURNEYS {
        assert!(
            is_on_local_streets(origin) && is_on_local_streets(destination),
            "case {case:?}: both ends must sit on local streets for the journey to have to \
             reach a numbered road, got {origin:?} and {destination:?}"
        );
        let connection = sole_connection(&router, origin, destination, "Car", "FastestRoute", case).await;
        let distance = int(&connection, "Distance", case);
        let duration = int(&connection, "TravelDuration", case);
        assert!(
            duration > 0 && distance > 0,
            "case {case:?}: a journey covers ground and takes time, got {connection:?}"
        );
        let rectilinear = rectilinear_m(origin, destination);
        // A match moves each end onto a road at most half the grid spacing away in each
        // axis: that is the only part of a reported distance that is not travel along a road.
        let slack_m = 4.0 * ROAD_SPACING_DEG * 111_320.0;
        assert!(
            distance as f64 + slack_m >= rectilinear,
            "case {case:?}: the roads run north-south and east-west, so the journey covers the \
             {rectilinear:.0} m rectilinear journey at least, got {distance}"
        );

        let implied = distance as f64 / duration as f64;
        let separation = great_circle_m(origin, destination);
        let access = shortest_journey_that_joins_a_through_road_m((origin[1] + destination[1]) / 2.0);
        if separation < access {
            assert!(
                implied <= street_pace + 0.1,
                "case {case:?}: a {separation:.0} m journey cannot reach the numbered network, \
                 whose access points are {access:.0} m apart, so it is paced by the streets at \
                 {street_pace:.2} m/s at most, got {distance} m in {duration} s, i.e. \
                 {implied:.2} m/s"
            );
        } else {
            assert!(
                implied > street_pace,
                "case {case:?}: a {separation:.0} m journey reaches the numbered network, whose \
                 access points are {access:.0} m apart, so it covers ground faster than the \
                 {street_pace:.2} m/s a street carries travel at, got {distance} m in \
                 {duration} s, i.e. {implied:.2} m/s"
            );
        }
    }
}

/// The single connection OptimizeWaypoints answers a one-stop journey with.
async fn sole_connection(
    router: &smithy_server_runtime::MultiServiceRouter,
    origin: [f64; 2],
    destination: [f64; 2],
    travel_mode: &str,
    objective: &str,
    case: &str,
) -> Value {
    let (status, answer, _) = post(
        router,
        OPTIMIZE,
        &json!({
            "Origin": origin,
            "OriginOptions": { "Id": "depot" },
            "Waypoints": [{ "Id": "stop", "Position": destination }],
            "TravelMode": travel_mode,
            "OptimizeSequencingFor": objective,
        }),
    )
    .await;
    assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");
    let connections = answer["Connections"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: Connections is required, got {answer:?}"));
    assert_eq!(
        connections.len(),
        1,
        "case {case:?}: an origin and one waypoint make one connection, got {connections:?}"
    );
    connections[0].clone()
}

// ---------------------------------------------------------------------------
// One pace per road, whichever way a run heads and wherever on the globe it is
// ---------------------------------------------------------------------------

/// The coordinate of the LOCAL STREET of the network nearest `coordinate`: the road a run
/// below is driven along. Every road at a multiple of [`TRUNK_EVERY`] is numbered and posted
/// faster than a street, and every [`FOOTPATH_EVERY`]th meridian road the numbered classes
/// leave over carries no vehicle (`class_of` in `src/state.rs`), so neither is one.
fn street_line(coordinate: f64, meridian: bool) -> f64 {
    let mut index = road_index(coordinate);
    while index.rem_euclid(TRUNK_EVERY) == 0 || (meridian && index.rem_euclid(FOOTPATH_EVERY) == 0) {
        index += 1;
    }
    road_line(index)
}

/// Places the network has roads in, one per row: six latitudes from the equator to the
/// arctic, in both hemispheres and both signs of longitude. A degree of longitude is worth
/// 111.3 km at the first and 41 km at the last, which is what the rule below generalises
/// over.
const PLACES: [(&str, [f64; 2]); 6] = [
    ("on the equator, the Congo basin", [23.0, 0.0]),
    ("in the tropics, the Sahel", [3.0, 15.0]),
    ("in the southern hemisphere, inland New South Wales", [147.0, -33.0]),
    ("in the mid latitudes, the Great Plains", [-100.0, 39.0]),
    ("where the fixtures were recorded, Seattle", [-122.33, 47.61]),
    ("in the far north, Finnish Lapland", [26.0, 68.4]),
];

/// How far each run below covers, in metres: a journey well short of the spacing of the
/// numbered network's access points at every latitude in [`PLACES`], so each row is
/// confined to the local streets and is paced by them alone.
const RUN_M: f64 = 700.0;

/// A journey takes its length at the pace of the roads it runs on, and that pace is a
/// property of the ROAD and the traveller: one class of road carries travel at one pace
/// whichever way a run heads and wherever on the globe it runs.
///
/// A road's pace is its posted speed less what travel gives up at the junctions it gives way
/// at, and those sit a BLOCK apart on the ground. The grid locates its carriageways in
/// degrees, and a degree of longitude is a shorter distance the further from the equator it
/// is measured, so counting a run's junctions off that degree interval instead would make
/// one and the same street run slower the more of it heads east-west and the nearer the
/// poles it runs — at the last row's latitude, less than half the pace of the first row's.
///
/// Each row is driven as a one-stop journey through `OptimizeWaypoints`, whose connection
/// carries "the total distance of travel for this connection" and the travel duration of it;
/// with one connection and no rest, wait or service time configured, the response's own
/// `Distance`, `Duration` and `TimeBreakdown.TravelDuration` are the sums over that one
/// connection, so each row checks those too.
#[tokio::test]
async fn one_class_of_road_carries_travel_at_one_pace_whichever_way_a_run_heads() {
    let router = routes_service();
    let pace = street_pace_mps("Car");
    // The matching hops at the two ends are the only part of a reported distance that is not
    // travel along the road the run follows, and a match moves a position at most half the
    // grid spacing in each axis.
    let slack_m = 2.0 * ROAD_SPACING_DEG * 111_320.0;

    for (place, [longitude, latitude]) in PLACES {
        let mut paces: Vec<(String, f64)> = Vec::new();
        // The same run along a road running east-west and along one running north-south:
        // the two bearings the roads of this network run on.
        let latitude_line = street_line(latitude, false);
        let longitude_line = street_line(longitude, true);
        let half_lon = RUN_M / 2.0 / (111_320.0 * latitude_line.to_radians().cos());
        let half_lat = RUN_M / 2.0 / METRES_PER_DEGREE_LAT;
        // Across the run's own road, each end sits midway between two roads of the crossing
        // orientation, so it is matched onto the road the run follows rather than onto one
        // crossing it.
        let runs: [(&str, [f64; 2], [f64; 2]); 2] = [
            (
                "east-west",
                [between_roads(longitude - half_lon), latitude_line],
                [between_roads(longitude + half_lon), latitude_line],
            ),
            (
                "north-south",
                [longitude_line, between_roads(latitude - half_lat)],
                [longitude_line, between_roads(latitude + half_lat)],
            ),
        ];

        for (bearing, from, to) in runs {
            let case = format!("{place}, {bearing}");
            let (distance, travel_duration, total_distance, total_duration, travel_breakdown) =
                sole_journey(&router, from, to, &case).await;
            let run_m = great_circle_m(from, to);
            assert!(
                (distance as f64 - run_m).abs() <= slack_m,
                "case {case:?}: the journey runs along one road from end to end, so it covers \
                 the {run_m:.0} m between its ends, got {distance}"
            );
            assert!(
                travel_duration > 0,
                "case {case:?}: travelling {distance} m takes time, got {travel_duration}"
            );
            assert_eq!(
                (total_distance, total_duration, travel_breakdown),
                (distance, travel_duration, travel_duration),
                "case {case:?}: the totals of a journey of one connection are that connection's \
                 {distance} m and {travel_duration} s, got {total_distance} m and \
                 {total_duration} s with {travel_breakdown} s of travel"
            );
            let implied = distance as f64 / travel_duration as f64;
            assert!(
                (implied - pace).abs() <= 0.15,
                "case {case:?}: a street carries travel at {pace:.2} m/s, so a run along one \
                 implies that pace, got {distance} m in {travel_duration} s, i.e. {implied:.2} m/s"
            );
            paces.push((case, implied));
        }

        let (east_west, north_south) = (&paces[0], &paces[1]);
        assert!(
            (east_west.1 - north_south.1).abs() <= 0.15,
            "case {place:?}: the same run along the same class of road is paced the same \
             whichever way it heads, got {:.2} m/s for {:?} and {:.2} m/s for {:?}",
            east_west.1,
            east_west.0,
            north_south.1,
            north_south.0
        );
    }
}

/// What `OptimizeWaypoints` answers a one-stop journey with: its sole connection's
/// `Distance` and `TravelDuration`, and the response's own `Distance`, `Duration` and
/// `TimeBreakdown.TravelDuration`.
async fn sole_journey(
    router: &smithy_server_runtime::MultiServiceRouter,
    origin: [f64; 2],
    destination: [f64; 2],
    case: &str,
) -> (i64, i64, i64, i64, i64) {
    let (status, answer, _) = post(
        router,
        OPTIMIZE,
        &json!({
            "Origin": origin,
            "OriginOptions": { "Id": "depot" },
            "Destination": destination,
            "DestinationOptions": { "Id": "stop" },
            "TravelMode": "Car",
        }),
    )
    .await;
    assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");
    let connections = answer["Connections"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: Connections is required, got {answer:?}"));
    assert_eq!(
        connections.len(),
        1,
        "case {case:?}: an origin and a destination make one connection, got {connections:?}"
    );
    let connection = connections[0].clone();
    (
        int(&connection, "Distance", case),
        int(&connection, "TravelDuration", case),
        int(&answer, "Distance", case),
        int(&answer, "Duration", case),
        int(&answer["TimeBreakdown"], "TravelDuration", case),
    )
}

// ---------------------------------------------------------------------------
// The speed a request states for its traveller
// ---------------------------------------------------------------------------

/// Vehicle maximum speeds, in km/h, spanning the published range of the member that states
/// one (`smithy_query(query="shape",shape="RouteMatrixCarOptions")`: `MaxSpeed`, a
/// `SpeedKilometersPerHour` with `@range` min 3.6, max 252, "Maximum speed. Unit:
/// kilometers per hour"): both published bounds and two values between them. The top of
/// the range is above every road of this network and above every mode's own top speed, so
/// it is the row that must change nothing.
const STATED_MAX_SPEEDS_KPH: [f64; 4] = [3.6, 20.0, 60.0, 252.0];

/// Walking speeds, in km/h, spanning the published range of the member that states one
/// (`smithy_query(query="shape",shape="RoutePedestrianOptions")`: `Speed`, `@range` min
/// 1.8, max 7.2, "Walking speed in Kilometers per hour"). 5 km/h is the pace this service
/// walks at when a request states none, so that row must change nothing.
const STATED_WALKING_SPEEDS_KPH: [f64; 4] = [1.8, 3.0, 5.0, 7.2];

/// A stated maximum speed is the MOST travel is made at: no cell asked for under one
/// implies a higher pace than it, every cell asked for under one is at least as slow as the
/// same cell with no maximum stated, a lower maximum is never quicker than a higher one,
/// and a maximum above every road the mode may travel changes nothing at all.
///
/// The rows span the modes whose option block states a maximum, the published range of the
/// member, and a journey confined to the local streets beside one long enough to travel the
/// numbered network — where the paces the maximum is held against are different roads.
#[tokio::test]
async fn a_stated_maximum_speed_bounds_the_pace_of_every_matrix_cell() {
    let router = routes_service();

    for mode in ["Car", "Truck", "Scooter"] {
        for (pair, origin, destination) in [PAIRS[0], PAIRS[3]] {
            let open_case = format!("{mode}, {pair}, no stated maximum");
            let open = matrix_cell(&router, origin, destination, mode, None, &open_case).await;
            let open_distance = int(&open, "Distance", &open_case);
            let open_duration = int(&open, "Duration", &open_case);

            let mut lower: Option<(f64, i64)> = None;
            for kph in STATED_MAX_SPEEDS_KPH {
                let case = format!("{mode}, {pair}, MaxSpeed {kph} km/h");
                let cell = matrix_cell(&router, origin, destination, mode, Some(kph), &case).await;
                let distance = int(&cell, "Distance", &case);
                let duration = int(&cell, "Duration", &case);
                assert!(
                    distance > 0 && duration > 0,
                    "case {case:?}: the pair is routed, so it covers ground and takes time, got {cell:?}"
                );
                let implied = distance as f64 / duration as f64;
                let stated = kph * KPH_TO_MPS;
                assert!(
                    implied <= stated + 0.2,
                    "case {case:?}: a stated maximum is the most travel is made at, so the cell \
                     cannot imply more than {stated:.2} m/s, got {distance} m in {duration} s, \
                     i.e. {implied:.2} m/s"
                );
                assert!(
                    duration + 1 >= open_duration,
                    "case {case:?}: a stated maximum cannot make a journey quicker than the \
                     {open_duration} s it takes with none stated, got {duration} s"
                );
                if let Some((lower_kph, lower_duration)) = lower {
                    assert!(
                        duration <= lower_duration + 1,
                        "case {case:?}: a higher maximum is never slower than {lower_kph} km/h, \
                         got {duration} s against {lower_duration} s"
                    );
                }
                lower = Some((kph, duration));
                if kph >= STATED_MAX_SPEEDS_KPH[STATED_MAX_SPEEDS_KPH.len() - 1] {
                    assert_eq!(
                        (distance, duration),
                        (open_distance, open_duration),
                        "case {case:?}: this maximum is above every road this mode may travel, so \
                         the road and the mode are still what pace the journey — it must report \
                         what the same request with no maximum reports"
                    );
                }
            }
        }
    }
}

/// A stated walking speed is the PACE the walk is made at: the walk takes its distance at
/// that speed, a higher stated speed is quicker, and stating the pace this service walks at
/// anyway changes nothing.
///
/// Every road a walker may use is posted at or above that default pace, so a stated speed
/// at or below it is what paces the whole walk; the top of the published range is above
/// what a footpath is posted at, so there the road can still be the slower of the two and
/// the assertion is the bound rather than the equality.
#[tokio::test]
async fn a_stated_walking_speed_is_the_pace_of_the_walk() {
    let router = routes_service();
    let (pair, origin, destination) = PAIRS[0];
    let open_case = format!("{pair}, no stated speed");
    let open = route_summary(&router, origin, destination, "Pedestrian", None, &open_case).await;
    let open_duration = int(&open, "Duration", &open_case);

    let mut slower: Option<(f64, i64)> = None;
    for kph in STATED_WALKING_SPEEDS_KPH {
        let case = format!("{pair}, Speed {kph} km/h");
        let summary = route_summary(&router, origin, destination, "Pedestrian", Some(kph), &case).await;
        let distance = int(&summary, "Distance", &case);
        let duration = int(&summary, "Duration", &case);
        assert!(
            distance > 0 && duration > 0,
            "case {case:?}: the pair is walkable, so it covers ground and takes time, got {summary:?}"
        );
        let implied = distance as f64 / duration as f64;
        let stated = kph * KPH_TO_MPS;
        assert!(
            implied <= stated + 0.05,
            "case {case:?}: a walk is made at the speed stated for it, so it cannot imply more \
             than {stated:.2} m/s, got {distance} m in {duration} s, i.e. {implied:.2} m/s"
        );
        if kph <= FOOTPATH_SPEED_KPH {
            // No road a walker may use is posted below the default walking pace, and a
            // walker gives up nothing at a junction, so a speed at or under it paces the
            // whole walk.
            assert!(
                (implied - stated).abs() <= 0.02 * stated + 0.01,
                "case {case:?}: every road carries a walker at this speed, so the walk is made at \
                 {stated:.2} m/s throughout, got {implied:.2} m/s"
            );
        }
        if (kph - FOOTPATH_SPEED_KPH).abs() < f64::EPSILON {
            assert_eq!(
                duration, open_duration,
                "case {case:?}: this is the pace the service walks at when a request states none, \
                 so stating it must report what the same request with no speed reports"
            );
        }
        if let Some((slower_kph, slower_duration)) = slower {
            assert!(
                duration <= slower_duration,
                "case {case:?}: a higher stated speed is never slower than {slower_kph} km/h, got \
                 {duration} s against {slower_duration} s"
            );
        }
        slower = Some((kph, duration));
    }
}

/// One cost function serves every operation that reports a route metric, and the speed a
/// request states for its traveller reaches all of them: a matrix cell and the direct route
/// for the same pair under the same stated maximum report the same metrics, and a walk
/// asked for through CalculateRoutes and through OptimizeWaypoints under the same stated
/// walking speed does too.
#[tokio::test]
async fn a_stated_speed_reaches_every_operation_that_reports_a_route_metric() {
    let router = routes_service();

    for (pair, origin, destination) in [PAIRS[0], PAIRS[3]] {
        // A vehicle maximum, which the matrix and the route both declare.
        let case = format!("Car, {pair}, MaxSpeed 45 km/h");
        let cell = matrix_cell(&router, origin, destination, "Car", Some(45.0), &case).await;
        let summary = route_summary(&router, origin, destination, "Car", Some(45.0), &case).await;
        assert_eq!(
            (int(&summary, "Distance", &case), int(&summary, "Duration", &case)),
            (int(&cell, "Distance", &case), int(&cell, "Duration", &case)),
            "case {case:?}: the cell and the direct route are one traversal under one stated \
             maximum, got {summary:?} against {cell:?}"
        );

        // A walking speed, which the route and the waypoint optimization both declare.
        let case = format!("Pedestrian, {pair}, Speed 3 km/h");
        let walk = route_summary(&router, origin, destination, "Pedestrian", Some(3.0), &case).await;
        let (status, answer, _) = post(
            &router,
            OPTIMIZE,
            &json!({
                "Origin": origin,
                "OriginOptions": { "Id": "depot" },
                "Waypoints": [{ "Id": "stop", "Position": destination }],
                "TravelMode": "Pedestrian",
                "TravelModeOptions": { "Pedestrian": { "Speed": 3.0 } },
                "OptimizeSequencingFor": "FastestRoute",
            }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");
        let connection = &answer["Connections"][0];
        assert_eq!(
            (
                int(connection, "Distance", &case),
                int(connection, "TravelDuration", &case)
            ),
            (int(&walk, "Distance", &case), int(&walk, "Duration", &case)),
            "case {case:?}: the connection and the direct route are one traversal under one \
             stated walking speed, got {connection:?} against {walk:?}"
        );
    }
}

/// The area reachable within a TIME is the area reachable by the traveller the request
/// describes: a stated maximum speed holds the isoline's reach to what that maximum covers
/// in the threshold's seconds, and so inside the area reachable with no maximum stated.
#[tokio::test]
async fn a_stated_maximum_speed_holds_in_the_area_reachable_within_a_time() {
    let router = routes_service();
    let anchor = [-122.3321, 47.6062];
    let seconds = 900_i64;
    // An anchor is matched onto a road before anything is reached from it, and a match
    // moves a position at most half the grid spacing in each axis.
    let slack_m = 4.0 * ROAD_SPACING_DEG * 111_320.0;

    let open = isoline_reach_m(&router, anchor, seconds, None, "no stated maximum").await;
    for kph in [3.6, 36.0] {
        let case = format!("MaxSpeed {kph} km/h");
        let reach = isoline_reach_m(&router, anchor, seconds, Some(kph), &case).await;
        let covers = seconds as f64 * kph * KPH_TO_MPS;
        assert!(
            reach <= covers + slack_m,
            "case {case:?}: a traveller held to {kph} km/h covers {covers:.0} m in {seconds} s, \
             so the area cannot reach further than that, got {reach:.0} m"
        );
        assert!(
            reach < open,
            "case {case:?}: holding the traveller to {kph} km/h cannot reach as far as the \
             {open:.0} m reached with no maximum stated, got {reach:.0} m"
        );
    }
}

/// A speed outside the range its own member publishes is refused, not quietly costed: the
/// bounds are the model's (`MaxSpeed` 3.6..252, `Speed` 1.8..7.2), and a value just past
/// either end of either member is a `ValidationException` naming that member and the bound
/// it broke.
#[tokio::test]
async fn a_stated_speed_outside_the_published_range_is_refused() {
    let router = routes_service();
    let (_, origin, destination) = PAIRS[0];

    // member path, the body that states it, the sentence the bound it broke is stated with.
    let refusals: [(&str, Value, &str); 4] = [
        (
            "TravelModeOptions.Car.MaxSpeed",
            json!({
                "Origins": [{ "Position": origin }],
                "Destinations": [{ "Position": destination }],
                "TravelMode": "Car",
                "TravelModeOptions": { "Car": { "MaxSpeed": 3.5 } },
            }),
            "'TravelModeOptions.Car.MaxSpeed' must not be less than 3.6",
        ),
        (
            "TravelModeOptions.Car.MaxSpeed",
            json!({
                "Origins": [{ "Position": origin }],
                "Destinations": [{ "Position": destination }],
                "TravelMode": "Car",
                "TravelModeOptions": { "Car": { "MaxSpeed": 252.1 } },
            }),
            "'TravelModeOptions.Car.MaxSpeed' must not be greater than 252",
        ),
        (
            "TravelModeOptions.Pedestrian.Speed",
            json!({
                "Origin": origin,
                "Destination": destination,
                "TravelMode": "Pedestrian",
                "TravelModeOptions": { "Pedestrian": { "Speed": 1.7 } },
            }),
            "'TravelModeOptions.Pedestrian.Speed' must not be less than 1.8",
        ),
        (
            "TravelModeOptions.Pedestrian.Speed",
            json!({
                "Origin": origin,
                "Destination": destination,
                "TravelMode": "Pedestrian",
                "TravelModeOptions": { "Pedestrian": { "Speed": 7.3 } },
            }),
            "'TravelModeOptions.Pedestrian.Speed' must not be greater than 7.2",
        ),
    ];

    for (member, body, message) in refusals {
        let path = if body.get("Origins").is_some() { MATRIX } else { ROUTES };
        let case = format!("{member} outside its range: {body}");
        let (status, answer, _) = post(&router, path, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a speed outside the range its member publishes is refused, got \
             {status} with {answer:?}"
        );
        assert_eq!(
            answer["message"].as_str(),
            Some(message),
            "case {case:?}: expected the bound it broke, got {answer:?}"
        );
        assert_eq!(
            answer["fieldList"][0]["name"].as_str(),
            Some(member),
            "case {case:?}: the refusal names the member at fault, got {answer:?}"
        );
    }
}

/// The single cell of a 1x1 matrix, asked for with the maximum speed `max_speed_kph` stated
/// in the option block of `travel_mode` where one is given.
async fn matrix_cell(
    router: &smithy_server_runtime::MultiServiceRouter,
    origin: [f64; 2],
    destination: [f64; 2],
    travel_mode: &str,
    max_speed_kph: Option<f64>,
    case: &str,
) -> Value {
    let mut body = json!({
        "Origins": [{ "Position": origin }],
        "Destinations": [{ "Position": destination }],
        "TravelMode": travel_mode,
        "OptimizeRoutingFor": "FastestRoute",
    });
    if let Some(kph) = max_speed_kph {
        body["TravelModeOptions"] = json!({ travel_mode: { "MaxSpeed": kph } });
    }
    let (status, answer, _) = post(router, MATRIX, &body).await;
    assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");
    let cell = answer["RouteMatrix"][0][0].clone();
    assert!(
        cell["Error"].is_null(),
        "case {case:?}: the pair is on the road network, so it is routed, got {cell:?}"
    );
    cell
}

/// The summary of the direct route between two positions, asked for with the speed
/// `speed_kph` stated in the option block of `travel_mode` where one is given — a walker's
/// `Speed`, a vehicle's `MaxSpeed`.
async fn route_summary(
    router: &smithy_server_runtime::MultiServiceRouter,
    origin: [f64; 2],
    destination: [f64; 2],
    travel_mode: &str,
    speed_kph: Option<f64>,
    case: &str,
) -> Value {
    let mut body = json!({
        "Origin": origin,
        "Destination": destination,
        "TravelMode": travel_mode,
        "OptimizeRoutingFor": "FastestRoute",
    });
    if let Some(kph) = speed_kph {
        let member = if travel_mode == "Pedestrian" { "Speed" } else { "MaxSpeed" };
        body["TravelModeOptions"] = json!({ travel_mode: { member: kph } });
    }
    let (status, answer, _) = post(router, ROUTES, &body).await;
    assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");
    answer["Routes"][0]["Summary"].clone()
}

/// How far the isoline for a time threshold of `seconds` reaches from `anchor`, in metres,
/// under the stated maximum speed `max_speed_kph` where one is given.
async fn isoline_reach_m(
    router: &smithy_server_runtime::MultiServiceRouter,
    anchor: [f64; 2],
    seconds: i64,
    max_speed_kph: Option<f64>,
    case: &str,
) -> f64 {
    let mut body = json!({
        "Origin": anchor,
        "Thresholds": { "Time": [seconds] },
        "IsolineGeometryFormat": "Simple",
        "IsolineGranularity": { "MaxPoints": 31 },
        "TravelMode": "Car",
    });
    if let Some(kph) = max_speed_kph {
        body["TravelModeOptions"] = json!({ "Car": { "MaxSpeed": kph } });
    }
    let (status, answer, _) = post(router, ISOLINES, &body).await;
    assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");
    let ring = answer["Isolines"][0]["Geometries"][0]["Polygon"][0]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: a Simple isoline carries a Polygon, got {answer:?}"))
        .clone();
    assert!(
        ring.len() >= 4,
        "case {case:?}: a linear ring carries at least 4 positions, got {ring:?}"
    );
    ring.iter()
        .map(|value| great_circle_m(anchor, position(value, case)))
        .fold(0.0_f64, f64::max)
}

/// The single cell of a 1x1 matrix for `origin` -> `destination`, which must be routed.
async fn cell(
    router: &smithy_server_runtime::MultiServiceRouter,
    origin: [f64; 2],
    destination: [f64; 2],
    travel_mode: &str,
    objective: &str,
    case: &str,
) -> Value {
    let (status, answer, _) = post(
        router,
        MATRIX,
        &json!({
            "Origins": [{ "Position": origin }],
            "Destinations": [{ "Position": destination }],
            "TravelMode": travel_mode,
            "OptimizeRoutingFor": objective,
        }),
    )
    .await;
    assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");
    let cell = answer["RouteMatrix"][0][0].clone();
    assert!(
        cell["Error"].is_null(),
        "case {case:?}: the pair is on the road network, so it is routed, got {cell:?}"
    );
    cell
}
