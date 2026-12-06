// SPDX-License-Identifier: CC0-1.0

//! What a `CalculateRoutes` answer says about the request it answers.
//!
//! The rules under test are not "this request gives these numbers" but invariants over
//! classes of requests:
//!
//! * a place reports the SUBMITTED position in `OriginalPosition` ("Position provided in
//!   the request") at full double precision, and the position MATCHED onto the road
//!   network in `Position` — the same match `SnapToRoads` reports for that position, so
//!   the two members differ by the snap offset, and the matched point is where the leg's
//!   own geometry begins or ends;
//! * a leg's `Summary` summarises the leg that was computed, so every leg carries it;
//! * a travel step carries the members the model requires, the `ExitNumber` list the
//!   service computes, and narration only where the request asked for it;
//! * a major road label identifies a road the way the road IS identified — by its route
//!   number where the network numbers it, by its name otherwise — and declares the
//!   language it is rendered in;
//! * `PricingBucket` is the pricing TIER a call is charged in, never a request or
//!   operation class.
//!
//! Every table spans what its rule generalises over: whether the submitted position lies
//! on the network, its precision, the travel mode (so leg type and which roads may be
//! travelled), the hemisphere, the step detail, the requested languages and the feature
//! list.

use serde_json::{json, Value};

use crate::road_graph_metrics::{
    between_roads, off_the_road_by, on_a_carriageway_line, on_a_road, PUBLISHED_SNAP_SLACK_DEG,
};
use crate::routing::{great_circle_m, int, position, post, routes_service, ROUTES, SNAP};

/// Tolerance, in degrees, for reading a coordinate as sitting on a road of the network — the
/// `POSITION_EPSILON` of `src/state.rs`, below which two positions are the same place.
const GRID_EPSILON_DEG: f64 = 1e-7;

/// Tolerance, in degrees, for reading a leg's `Place.Position` as the same match
/// `SnapToRoads` reports: the leg's member is published on the grid this API expresses a
/// position on and the snapped trace point on the coarser grid that operation publishes a
/// match to ([`PUBLISHED_SNAP_SLACK_DEG`]), so one place read through the two differs by at
/// most that.
const SNAP_AGREEMENT_EPSILON_DEG: f64 = GRID_EPSILON_DEG + PUBLISHED_SNAP_SLACK_DEG;

/// Whether `position` lies on a road of the network: a meridian road fixes its longitude and
/// a parallel road its latitude, so one of its two coordinates is a coordinate of that
/// road's carriageway (`road_coordinate` and `carriageway_at` in `src/state.rs`).
fn lies_on_the_grid(position: [f64; 2]) -> bool {
    position.iter().copied().any(on_a_carriageway_line)
}

/// The leg details of whichever leg type `leg` is.
fn leg_details(leg: &Value, case: &str) -> Value {
    for member in ["VehicleLegDetails", "PedestrianLegDetails"] {
        if leg[member].is_object() {
            return leg[member].clone();
        }
    }
    panic!("case {case:?}: the leg carries no details of its type: {leg:?}")
}

/// A direct route request between two positions.
fn route_request(origin: [f64; 2], destination: [f64; 2], travel_mode: &str) -> Value {
    json!({
        "Origin": origin,
        "Destination": destination,
        "TravelMode": travel_mode,
    })
}

/// The leg geometry's own line, which the places of a leg terminate.
fn leg_line(leg: &Value, case: &str) -> Vec<[f64; 2]> {
    leg["Geometry"]["LineString"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the leg's line string is required, got {:?}", leg["Geometry"]))
        .iter()
        .map(|vertex| position(vertex, case))
        .collect()
}

/// `position` written on the grid of nine decimal places — a tenth of a millimetre on the
/// ground, far finer than anything this service reports.
///
/// These suites send their request as JSON, so what the service receives is whatever the
/// request's own decimal form parses back to; a coordinate reached by arithmetic needs
/// seventeen significant digits to write and is not read back bit for bit. Nine decimals is
/// written and read without loss, so an echo that differs from the submitted coordinate is
/// the service rounding it and never these tests' own number formatting.
fn at_nine_decimals(position: [f64; 2]) -> [f64; 2] {
    position.map(|coordinate| (coordinate * 1e9).round() / 1e9)
}

/// A place of a leg reports the SUBMITTED coordinate in `OriginalPosition` ("Position
/// provided in the request") exactly as it was sent, and the point that coordinate was
/// resolved onto the road network in `Position` — which is the point the leg's own geometry
/// begins or ends at, so the marker a client draws sits on the line it draws beside it.
///
/// The echo is the submitted double ITSELF, bit for bit: a value re-quantized onto any grid
/// — including the ten-millionth of a degree this service reports its own computed positions
/// on — would differ in its bits even where it still prints alike. And how far `Position`
/// sits from that echo is read off the roads near the submitted coordinate, so it differs
/// from request to request rather than being one fixed offset: the rows are compared against
/// EACH OTHER at the end for that, which is a case no per-row expectation can express — a
/// constant added to the echo satisfies every row's own bound and still reports one distance
/// for every request.
///
/// Rows span what the rule generalises over: how many decimals the request wrote (four, and
/// the nine [`at_nine_decimals`] holds), how far the coordinate lies from the road nearest it
/// (on it, a quarter and two fifths of the grid's spacing off it, and midway between two),
/// whether that holds in one axis or both, the travel mode (so both leg-detail shapes), the
/// hemisphere, how many stops the route has (so a middle place that is both an arrival and a
/// departure), and the request options the answer is computed under. `off_the_network` is
/// true for a row whose two endpoints lie MIDWAY between two roads, where the match has to
/// move BOTH coordinates — a resolution onto a routable segment, not an offset applied to one
/// axis.
#[tokio::test]
async fn a_leg_place_echoes_the_request_and_terminates_the_leg_geometry() {
    let router = routes_service();
    /// name, the submitted stops in order, travel mode, whether every stop lies off the
    /// roads, extra request members.
    type PlaceTerminusCase = (&'static str, Vec<[f64; 2]>, &'static str, bool, Value);
    let cases: [PlaceTerminusCase; 9] = [
        (
            "both endpoints on a road",
            vec![[on_a_road(-123.1), on_a_road(49.28)], [on_a_road(-123.12), on_a_road(49.26)]],
            "Car",
            false,
            json!({}),
        ),
        (
            "both endpoints between the roads in both axes",
            vec![[between_roads(-123.1), between_roads(49.28)], [between_roads(-123.12), between_roads(49.26)]],
            "Car",
            true,
            json!({}),
        ),
        (
            // A quarter of the spacing off the roads, under the travel-mode options a truck
            // request carries: the match is nearer the roads than the row above it, so the
            // two rows cannot both come from one offset. `off_the_network` is false because
            // a coordinate this near its road is slid ALONG it by the road's own bow alone,
            // which can be finer than the grid the answer is reported on — the both-axes
            // check belongs to the rows that sit midway between two roads.
            "a quarter of the spacing off the roads, a truck under its own options",
            vec![
                [off_the_road_by(-123.1, 0.25), off_the_road_by(49.28, 0.25)],
                [off_the_road_by(-123.12, 0.25), off_the_road_by(49.26, 0.25)],
            ],
            "Truck",
            false,
            json!({ "TravelModeOptions": { "Truck": { "GrossWeight": 7000 } } }),
        ),
        (
            "two fifths of the spacing off the roads, a car asked for no alternative",
            vec![
                [off_the_road_by(-123.1, 0.4), off_the_road_by(49.28, 0.4)],
                [off_the_road_by(-123.12, 0.4), off_the_road_by(49.26, 0.4)],
            ],
            "Car",
            false,
            json!({ "MaxAlternatives": 0 }),
        ),
        (
            // Nine decimals: more than the ~1 cm grid the service reports its OWN computed
            // positions on, so a rounded echo would drop digits the request wrote.
            "nine decimals of precision between the roads",
            vec![
                [between_roads(-123.1) + 0.000_000_789, between_roads(49.28) + 0.000_000_321],
                [between_roads(-123.12) + 0.000_000_123, between_roads(49.26) + 0.000_000_987],
            ],
            "Truck",
            true,
            json!({}),
        ),
        (
            "a pedestrian leg between the roads",
            vec![[between_roads(-123.1), between_roads(49.28)], [between_roads(-123.102), between_roads(49.278)]],
            "Pedestrian",
            true,
            json!({}),
        ),
        (
            "a scooter leg in the southern hemisphere",
            vec![[between_roads(151.21), between_roads(-33.87)], [between_roads(151.2), between_roads(-33.86)]],
            "Scooter",
            true,
            json!({}),
        ),
        (
            // Off the roads in longitude only: the parallel road nearest the latitude is one
            // a car may travel, so that axis is already on the network.
            "between the roads in one axis only",
            vec![[between_roads(-123.1), on_a_road(49.28)], [on_a_road(-123.12), on_a_road(49.26)]],
            "Car",
            false,
            json!({}),
        ),
        (
            "three stops, so a place that both arrives and departs",
            vec![
                [between_roads(-123.1), between_roads(49.28)],
                [between_roads(-123.11), between_roads(49.27)],
                [between_roads(-123.12), between_roads(49.26)],
            ],
            "Car",
            true,
            json!({}),
        ),
    ];

    // How far each place's `Position` sits from its own echo, in metres, over every row: the
    // match is read off the roads near the submitted coordinate, so these differ.
    let mut offsets_m: Vec<(String, f64)> = Vec::new();

    for (case, stops, travel_mode, off_the_network, extra) in cases {
        let stops: Vec<[f64; 2]> = stops.into_iter().map(at_nine_decimals).collect();
        let mut body = json!({
            "Origin": stops[0],
            "Destination": stops[stops.len() - 1],
            "Waypoints": stops[1..stops.len() - 1]
                .iter()
                .map(|position| json!({ "Position": position }))
                .collect::<Vec<Value>>(),
            "TravelMode": travel_mode,
            "LegGeometryFormat": "Simple",
        });
        for (member, value) in extra.as_object().into_iter().flatten() {
            body[member.as_str()] = value.clone();
        }
        let (status, answer, _) = post(&router, ROUTES, &body).await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");

        let legs = answer["Routes"][0]["Legs"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: Legs is required, got {answer:?}"))
            .clone();
        assert_eq!(
            legs.len(),
            stops.len() - 1,
            "case {case:?}: one leg per pair of stops, got {} legs",
            legs.len()
        );

        for (index, leg) in legs.iter().enumerate() {
            let details = leg_details(leg, case);
            let line = leg_line(leg, case);
            for (which, submitted, terminus) in [
                ("Departure", stops[index], line.first().copied()),
                ("Arrival", stops[index + 1], line.last().copied()),
            ] {
                let case = &format!("{case} / leg {index} / {which}");
                let place = &details[which]["Place"];
                let original = position(&place["OriginalPosition"], case);
                let reported = position(&place["Position"], case);
                let terminus =
                    terminus.unwrap_or_else(|| panic!("case {case:?}: the line carries vertices, got {line:?}"));

                // The echo is the request's own coordinate, to the last digit it wrote — the
                // submitted double itself, which a value re-quantized onto any grid would
                // differ from in its bits even where it still printed alike.
                for (axis, name) in [(0, "longitude"), (1, "latitude")] {
                    assert_eq!(
                        original[axis].to_bits(),
                        submitted[axis].to_bits(),
                        "case {case:?}: OriginalPosition is the {name} provided in the request, \
                         un-rounded and bit for bit, got {:?} against {:?}",
                        original[axis],
                        submitted[axis]
                    );
                }
                // The resolved point terminates the line the leg reports: a marker drawn at
                // the place sits on the geometry drawn beside it.
                assert_eq!(
                    reported, terminus,
                    "case {case:?}: Position is where the leg's geometry {} , got {reported:?} \
                     against {terminus:?}",
                    if which == "Departure" { "begins" } else { "ends" }
                );
                assert!(
                    lies_on_the_grid(reported),
                    "case {case:?}: Position is a point of the road network, got {reported:?}"
                );

                if off_the_network {
                    // A match onto a routable segment moves the position ALONG the road as
                    // well as across onto it, so both coordinates move: an offset applied to
                    // one axis would leave the other equal to the submitted one.
                    for (axis, name) in [(0, "longitude"), (1, "latitude")] {
                        assert!(
                            (reported[axis] - original[axis]).abs() > GRID_EPSILON_DEG,
                            "case {case:?}: a position between the roads is resolved onto one, \
                             which moves its {name}, got {reported:?} against {original:?}"
                        );
                    }
                }

                offsets_m.push((case.clone(), great_circle_m(original, reported)));
            }
        }
    }

    // Across the rows the distance from the echo to the match is decided by the roads near
    // the submitted coordinate, not by a constant: a fixed step added to the echo would
    // report one distance for every request, however far from a road the request was.
    let mut distinct: Vec<i64> = offsets_m
        .iter()
        .map(|(_, offset_m)| (offset_m * 100.0).round() as i64)
        .collect();
    distinct.sort_unstable();
    distinct.dedup();
    assert!(
        distinct.len() >= 3,
        "the distance from a place's echo to its match is read off the network, so it differs \
         across these rows; got {offsets_m:?}"
    );
    let widest = offsets_m
        .iter()
        .map(|(_, offset_m)| *offset_m)
        .fold(f64::NEG_INFINITY, f64::max);
    let narrowest = offsets_m
        .iter()
        .map(|(_, offset_m)| *offset_m)
        .fold(f64::INFINITY, f64::min);
    assert!(
        widest - narrowest > 1.0,
        "a submitted coordinate farther from the roads is matched farther, so these rows \
         spread over metres; got {narrowest:.3} m to {widest:.3} m over {offsets_m:?}"
    );
}

/// Two requests whose coordinates differ by less than anything this network is built on
/// come back as the two distinct coordinates they were: the echo carries the difference, so
/// a client correlating a leg with the waypoint it submitted never sees two waypoints
/// collapse onto one value.
///
/// Rows span the size of the difference (from the smallest a double of this magnitude can
/// express, through the service's own ~1 cm reporting grid, to the network's road spacing)
/// and the axis it is applied to.
#[tokio::test]
async fn coordinates_that_differ_below_the_networks_grid_step_are_echoed_apart() {
    let router = routes_service();
    let base = at_nine_decimals([between_roads(-123.1), between_roads(49.28)]);
    let destination = at_nine_decimals([between_roads(-123.12), between_roads(49.26)]);
    // name, the delta added to the origin.
    let cases: [(&str, [f64; 2]); 6] = [
        ("a nanodegree of longitude", [1e-9, 0.0]),
        ("a nanodegree of latitude", [0.0, 1e-9]),
        ("a tenth of the reporting grid, in longitude", [1e-8, 0.0]),
        ("the reporting grid itself, in latitude", [0.0, 1e-7]),
        ("a tenth of the road spacing, in longitude", [5e-5, 0.0]),
        ("both axes at once", [3e-9, 7e-9]),
    ];

    let (status, plain, _) = post(
        &router,
        ROUTES,
        &json!({ "Origin": base, "Destination": destination, "LegGeometryFormat": "Simple" }),
    )
    .await;
    assert_eq!(status, 200, "case \"base\": expected 200, got {status} with {plain:?}");
    let base_echo = position(
        &leg_details(&plain["Routes"][0]["Legs"][0], "base")["Departure"]["Place"]["OriginalPosition"],
        "base",
    );
    assert_eq!(base_echo, base, "case \"base\": the echo is the submitted position");

    for (case, delta) in cases {
        let moved = at_nine_decimals([base[0] + delta[0], base[1] + delta[1]]);
        assert_ne!(
            moved, base,
            "case {case:?}: the row must submit a position the base does not equal"
        );
        let (status, answer, _) = post(
            &router,
            ROUTES,
            &json!({ "Origin": moved, "Destination": destination, "LegGeometryFormat": "Simple" }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");
        let echo = position(
            &leg_details(&answer["Routes"][0]["Legs"][0], case)["Departure"]["Place"]["OriginalPosition"],
            case,
        );
        assert_eq!(
            echo, moved,
            "case {case:?}: OriginalPosition is the submitted position, so it carries the \
             difference, got {echo:?}"
        );
        assert_ne!(
            echo, base_echo,
            "case {case:?}: two distinct submitted positions must not collapse onto one echo"
        );
    }
}

// ---------------------------------------------------------------------------
// Places
// ---------------------------------------------------------------------------

/// `OriginalPosition` is the submitted position, verbatim; `Position` is where that
/// position was matched onto the road network.
///
/// Rows span what the rule generalises over: a position already on a road, positions well
/// off one, a position given at 7-decimal precision (which must come back un-rounded),
/// both leg types, and both hemispheres. `moves_at_least_m` is 0 for a row submitted on a
/// road — there the two positions legitimately coincide — and positive for one that has to
/// be matched.
#[tokio::test]
async fn the_places_of_a_leg_report_the_submitted_position_and_its_match() {
    let router = routes_service();
    /// name, origin, destination, travel mode, how far each position must be matched.
    type PlaceCase = (&'static str, [f64; 2], [f64; 2], &'static str, f64);
    let cases: [PlaceCase; 6] = [
        // Both endpoints sit on the carriageway of a meridian road and of a parallel road,
        // so both are already on a road and nothing has to move.
        (
            "both endpoints on a road",
            [on_a_road(-123.1), on_a_road(49.28)],
            [on_a_road(-123.12), on_a_road(49.26)],
            "Car",
            0.0,
        ),
        (
            // Midway between the roads of both orientations: as far off the carriageways as
            // a position inside this network's coverage gets.
            "both endpoints off the roads",
            [between_roads(-123.1), between_roads(49.28)],
            [between_roads(-123.12), between_roads(49.26)],
            "Car",
            5.0,
        ),
        (
            "seven decimals of precision, off the roads",
            [between_roads(-123.1) + 0.000_000_7, between_roads(49.28) + 0.000_000_7],
            [between_roads(-123.12) + 0.000_000_3, between_roads(49.26) + 0.000_000_3],
            "Truck",
            5.0,
        ),
        (
            "a pedestrian leg, off the roads",
            [between_roads(-123.1), between_roads(49.28)],
            [between_roads(-123.102), between_roads(49.278)],
            "Pedestrian",
            5.0,
        ),
        (
            "a scooter leg in the southern hemisphere",
            [between_roads(151.21), between_roads(-33.87)],
            [between_roads(151.2), between_roads(-33.86)],
            "Scooter",
            5.0,
        ),
        (
            // A longitude midway between two meridian roads; the parallel road nearest
            // 49.28 is one a car may travel, so only one coordinate has to move.
            "a position on a parallel road but not a meridian one",
            [between_roads(-123.1), on_a_road(49.28)],
            [on_a_road(-123.12), on_a_road(49.26)],
            "Car",
            0.0,
        ),
    ];

    for (case, origin, destination, travel_mode, moves_at_least_m) in cases {
        let (status, answer, _) = post(&router, ROUTES, &route_request(origin, destination, travel_mode)).await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");

        let legs = answer["Routes"][0]["Legs"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: Legs is required, got {answer:?}"))
            .clone();
        let details = leg_details(&legs[0], case);

        // The same two positions, matched by SnapToRoads: the one operation of this
        // service whose whole job is the match, driven at a radius wide enough that
        // neither point can go unmatched. A leg's `Position` must be that same match.
        let snap = json!({
            "TracePoints": [{ "Position": origin }, { "Position": destination }],
            "TravelMode": travel_mode,
            "SnapRadius": 10_000,
        });
        let (snap_status, snapped, _) = post(&router, SNAP, &snap).await;
        assert_eq!(
            snap_status, 200,
            "case {case:?}: expected 200 from SnapToRoads, got {snap_status} with {snapped:?}"
        );
        let snapped_points = snapped["SnappedTracePoints"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: SnappedTracePoints is required, got {snapped:?}"))
            .clone();

        for (which, submitted, point) in [
            ("Departure", origin, &snapped_points[0]),
            ("Arrival", destination, &snapped_points[1]),
        ] {
            let case = &format!("{case} / {which}");
            let place = &details[which]["Place"];
            let original = position(&place["OriginalPosition"], case);
            let reported = position(&place["Position"], case);
            let matched = position(&point["SnappedPosition"], case);

            assert_eq!(
                original, submitted,
                "case {case:?}: OriginalPosition is the position provided in the request, un-rounded, got {original:?}"
            );
            assert!(
                (reported[0] - matched[0]).abs() <= SNAP_AGREEMENT_EPSILON_DEG
                    && (reported[1] - matched[1]).abs() <= SNAP_AGREEMENT_EPSILON_DEG,
                "case {case:?}: Position must be the position matched onto the road network, \
                 which SnapToRoads reports as {matched:?}, got {reported:?}"
            );
            assert!(
                lies_on_the_grid(reported),
                "case {case:?}: Position is a point of the road network, got {reported:?}"
            );

            let offset = great_circle_m(original, reported);
            if moves_at_least_m > 0.0 {
                assert!(
                    offset >= moves_at_least_m,
                    "case {case:?}: a position off the network is matched onto it, so Position \
                     must differ from OriginalPosition by at least {moves_at_least_m} m, got {offset:.3} m"
                );
            } else {
                assert!(
                    offset <= 0.05,
                    "case {case:?}: a position already on a road must not be moved, got {offset:.3} m"
                );
            }
        }
    }
}

/// A pass-through waypoint reports the same two positions under the same rule: it is a
/// place of the leg it falls inside, not a leg of its own.
#[tokio::test]
async fn a_pass_through_place_reports_the_submitted_position_and_its_match() {
    let router = routes_service();
    // Rows differ in how many pass-through waypoints the leg carries and how far off the
    // network they sit.
    let cases: [(&str, Vec<[f64; 2]>); 3] = [
        (
            "one waypoint on a road",
            vec![[on_a_road(-123.105), on_a_road(49.27)]],
        ),
        ("one waypoint off the roads", vec![[-123.105_18, 49.274_22]]),
        (
            "two waypoints off the roads",
            vec![[-123.104_18, 49.276_22], [-123.112_18, 49.267_22]],
        ),
    ];

    for (case, through) in cases {
        let mut body = route_request(
            [on_a_road(-123.1), on_a_road(49.28)],
            [on_a_road(-123.12), on_a_road(49.26)],
            "Car",
        );
        body["Waypoints"] = Value::Array(
            through
                .iter()
                .map(|position| json!({ "Position": position, "PassThrough": true }))
                .collect(),
        );
        let (status, answer, _) = post(&router, ROUTES, &body).await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");

        let details = leg_details(&answer["Routes"][0]["Legs"][0], case);
        let waypoints = details["PassThroughWaypoints"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: PassThroughWaypoints is required, got {details:?}"))
            .clone();
        assert_eq!(
            waypoints.len(),
            through.len(),
            "case {case:?}: every pass-through waypoint is reported, got {waypoints:?}"
        );

        for (index, submitted) in through.iter().enumerate() {
            let case = &format!("{case} / waypoint {index}");
            let place = &waypoints[index]["Place"];
            assert_eq!(
                position(&place["OriginalPosition"], case),
                *submitted,
                "case {case:?}: OriginalPosition is the submitted position, got {place:?}"
            );
            let reported = position(&place["Position"], case);
            assert!(
                lies_on_the_grid(reported),
                "case {case:?}: Position is a point of the road network, got {reported:?}"
            );
            assert_eq!(
                int(place, "WaypointIndex", case),
                index as i64,
                "case {case:?}: the place names the waypoint it is, got {place:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Travel steps
// ---------------------------------------------------------------------------

/// A travel step carries what the model REQUIRES of it (`Duration`, `Type`), the
/// `ExitNumber` list the service computes, and — only where the request asked for the
/// per-step narration — `Instruction`, `CurrentRoad` and `NextRoad`.
///
/// Rows span the step detail (none, both values of `RouteTravelStepType`) and the travel
/// mode, i.e. both step shapes the model declares; none of them asks for a leg feature.
#[tokio::test]
async fn a_step_asked_for_no_detail_carries_only_what_the_model_requires() {
    let router = routes_service();
    /// name, origin, destination, travel mode, TravelStepType.
    type StepCase = (&'static str, [f64; 2], [f64; 2], &'static str, Option<&'static str>);
    let cases: [StepCase; 5] = [
        ("car, no step type", [-123.1, 49.28], [-123.12, 49.26], "Car", None),
        ("car, basic steps", [-123.1, 49.28], [-123.12, 49.26], "Car", Some("Default")),
        (
            "car, turn by turn",
            [-123.1, 49.28],
            [-123.12, 49.26],
            "Car",
            Some("TurnByTurn"),
        ),
        (
            "a pedestrian leg",
            [-123.1, 49.28],
            [-123.103, 49.277],
            "Pedestrian",
            Some("Default"),
        ),
        (
            "a truck leg in the southern hemisphere",
            [151.21, -33.87],
            [151.2, -33.86],
            "Truck",
            None,
        ),
    ];

    for (case, origin, destination, travel_mode, step_type) in cases {
        let mut body = route_request(origin, destination, travel_mode);
        if let Some(step_type) = step_type {
            body["TravelStepType"] = json!(step_type);
        }
        let (status, answer, _) = post(&router, ROUTES, &body).await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");

        for (index, leg) in answer["Routes"][0]["Legs"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: Legs is required, got {answer:?}"))
            .iter()
            .enumerate()
        {
            let details = leg_details(leg, case);
            let steps = details["TravelSteps"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: TravelSteps is required, got {details:?}"))
                .clone();
            assert!(
                !steps.is_empty(),
                "case {case:?}: leg {index} travels, so it reports steps"
            );

            for (ordinal, step) in steps.iter().enumerate() {
                let case = &format!("{case} / leg {index} / step {ordinal}");
                assert!(
                    step["Type"].as_str().is_some_and(|value| !value.is_empty()),
                    "case {case:?}: Type is required, got {step:?}"
                );
                assert!(
                    step["Duration"].as_i64().is_some(),
                    "case {case:?}: Duration is required, got {step:?}"
                );
                assert_eq!(
                    step["ExitNumber"].as_array(),
                    Some(&Vec::new()),
                    "case {case:?}: ExitNumber is reported as the empty list where the step takes \
                     no numbered exit, got {:?}",
                    step["ExitNumber"]
                );
                for member in ["Instruction", "CurrentRoad", "NextRoad"] {
                    assert!(
                        step[member].is_null(),
                        "case {case:?}: {member} is narration the request did not ask for, got {:?}",
                        step[member]
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Major road labels
// ---------------------------------------------------------------------------

/// A major road label carries exactly one of the two members `RouteMajorRoadLabel`
/// declares, and it is the one the road HAS: the `RouteNumber` of a numbered road, the
/// `RoadName` of an unnumbered one. Either member declares the language it is rendered in.
///
/// Rows span both variants — the numbered roads of the grid are its motorways and trunk
/// roads, and a pedestrian may travel neither, so a walking route is labelled by name —
/// and the requested `Languages`, which is what the label's `Language` follows.
#[tokio::test]
async fn a_major_road_label_identifies_a_road_the_way_the_road_is_identified() {
    let router = routes_service();
    // name, origin, destination, travel mode, objective, requested languages, the language
    // tag the labels must carry, whether a numbered road must appear among the labels.
    type LabelCase = (
        &'static str,
        [f64; 2],
        [f64; 2],
        &'static str,
        Option<&'static str>,
        Option<&'static str>,
        &'static str,
        bool,
    );
    let cases: [LabelCase; 5] = [
        (
            // Latitude 49.3 is a trunk parallel of the grid — a numbered road — and the
            // shortest route runs straight along it.
            "a run along a numbered road",
            [-123.1, 49.3],
            [-123.0, 49.3],
            "Car",
            Some("ShortestRoute"),
            None,
            "en-us",
            true,
        ),
        (
            "the same run asked for in a regional variant",
            [-123.1, 49.3],
            [-123.0, 49.3],
            "Truck",
            Some("ShortestRoute"),
            Some("en-GB"),
            "en-GB",
            true,
        ),
        (
            "a walking route, which may not use a numbered road",
            [-123.1, 49.28],
            [-123.103, 49.277],
            "Pedestrian",
            None,
            None,
            "en-us",
            false,
        ),
        (
            "a walking route in a language the text is not held in",
            [-123.1, 49.28],
            [-123.103, 49.277],
            "Pedestrian",
            None,
            Some("ja"),
            "en-us",
            false,
        ),
        (
            // A scooter may travel the numbered roads, and the grid's trunk roads are near
            // enough anywhere that a route of a few hundred metres takes one.
            "a scooter route in the southern hemisphere",
            [151.21, -33.87],
            [151.2, -33.86],
            "Scooter",
            None,
            None,
            "en-us",
            true,
        ),
    ];

    for (case, origin, destination, travel_mode, objective, languages, tag, numbered) in cases {
        let mut body = route_request(origin, destination, travel_mode);
        if let Some(objective) = objective {
            body["OptimizeRoutingFor"] = json!(objective);
        }
        if let Some(languages) = languages {
            body["Languages"] = json!([languages]);
        }
        let (status, answer, _) = post(&router, ROUTES, &body).await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");

        let labels = answer["Routes"][0]["MajorRoadLabels"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: MajorRoadLabels is required, got {answer:?}"))
            .clone();
        assert!(
            !labels.is_empty(),
            "case {case:?}: a route over the grid travels named roads, so it carries labels"
        );

        let mut numbered_labels = 0;
        for (index, label) in labels.iter().enumerate() {
            let case = &format!("{case} / label {index}");
            let by_number = label["RouteNumber"].is_object();
            let by_name = label["RoadName"].is_object();
            assert!(
                by_number != by_name,
                "case {case:?}: a label identifies the road one way, got {label:?}"
            );
            let identity = if by_number {
                numbered_labels += 1;
                &label["RouteNumber"]
            } else {
                &label["RoadName"]
            };
            assert!(
                identity["Value"].as_str().is_some_and(|value| !value.is_empty()),
                "case {case:?}: Value is required on the label, got {label:?}"
            );
            assert_eq!(
                identity["Language"], json!(tag),
                "case {case:?}: the label declares the language it is rendered in, got {label:?}"
            );
            if by_number {
                // The network numbers its motorways and trunk roads; the number is not the
                // road's full name, which is what the other variant carries.
                let value = identity["Value"].as_str().unwrap_or_default();
                assert!(
                    value.starts_with('M') && value.len() > 1,
                    "case {case:?}: a route number names the numbered road, got {value:?}"
                );
            }
        }
        assert_eq!(
            numbered_labels > 0, numbered,
            "case {case:?}: expected a numbered road among the labels={numbered}, got {labels:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// PricingBucket
// ---------------------------------------------------------------------------

/// `PricingBucket` is the pricing TIER the call is charged in — never the name of the
/// request class or of the operation that served it, which no caller could bucket a bill
/// by.
///
/// Rows span requests that differ in everything the response varies over (travel mode,
/// waypoints, alternatives, step detail, features), because the tier is a property of the
/// query, not of its shape.
#[tokio::test]
async fn the_pricing_bucket_is_a_tier_and_not_a_request_class() {
    let router = routes_service();
    let expected = service_com_amazonaws_georoutes_routesservice::state::PRICING_BUCKET_CORE;
    let cases: [(&str, Value); 4] = [
        ("a direct route", route_request([-123.1, 49.28], [-123.12, 49.26], "Car")),
        (
            "a truck route with travel-mode options",
            json!({
                "Origin": [-123.1, 49.28],
                "Destination": [-123.12, 49.26],
                "TravelMode": "Truck",
                "TravelModeOptions": { "Truck": { "GrossWeight": 7000 } },
            }),
        ),
        (
            "a route with no alternatives asked for",
            json!({
                "Origin": [-123.1, 49.28],
                "Destination": [-123.12, 49.26],
                "MaxAlternatives": 0,
            }),
        ),
        (
            "a walking route with the step instructions",
            json!({
                "Origin": [-123.1, 49.28],
                "Destination": [-123.103, 49.277],
                "TravelMode": "Pedestrian",
                "TravelStepType": "TurnByTurn",
                "LegAdditionalFeatures": ["Summary", "TravelStepInstructions"],
            }),
        ),
    ];

    for (case, body) in cases {
        let (status, answer, bucket) = post(&router, ROUTES, &body).await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status} with {answer:?}");
        assert_eq!(
            bucket.as_deref(),
            Some(expected),
            "case {case:?}: expected the {expected:?} pricing tier, got {bucket:?}"
        );
        for not_a_tier in ["RoutesRequest", "CalculateRoutes", "CalculateRoutesRequest"] {
            assert_ne!(
                bucket.as_deref(),
                Some(not_a_tier),
                "case {case:?}: the pricing bucket must not be the request or operation class"
            );
        }
    }
}
