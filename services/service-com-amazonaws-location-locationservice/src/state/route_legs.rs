// SPDX-License-Identifier: CC0-1.0

//! What a SINGLE calculated route is MADE of: the legs between the stops a request
//! lists, the steps one leg is travelled in, and the path those steps follow.
//!
//! Kept beside [`super`] rather than inside one operation's file for the same reason
//! [`super::routing`] is: every part of it is a question about the road network this
//! crate calculates every route over ([`super::road_graph`]) and the units a request
//! states its distances in, so the operation states the contract and this module
//! answers it.
//!
//! A route is a chain of STOPS — the departure position, the waypoints a request lists
//! in the order it lists them, then the destination — and "the number of legs returned
//! corresponds to one fewer than the total number of positions in the request" (the
//! `Leg` doc): one leg per consecutive pair of stops. A leg is travelled along the roads
//! the network carries between its two stops, and a STEP is one run along one of those
//! roads: "a step contains instructions for how to move to the next step in the leg"
//! (the `Step` doc), which for this network is "carry on along this road to where it
//! meets the next one". The leg's own path is therefore the positions those steps run
//! between, which is what `Leg$Geometry` reports as a line string — "an ordered list of
//! positions used to plot a route on a map", whose "first position is closest to the
//! start position for the leg, and the last position is the closest to the end position"
//! — and `Step$GeometryOffset` is each step's "start position, or index, in a sequence of
//! steps within the leg's line string geometry".
//!
//! Every measurement is read off that one way through the network and summed UPWARD, so
//! a caller's own arithmetic agrees with the service's at each level: a step's
//! measurements are its run's, a leg's are the sum of its steps' ("subsections of a
//! leg"), and the route's are the sum of its legs' — `CalculateRouteSummary$Distance` is
//! "the sum of the distance travelled between every stop on the route" and its
//! `DurationSeconds` "the sum of the travel time between every stop". A travel time is
//! reported in whole seconds ([`crate::ops::types::duration_seconds_wire`]), so the
//! steps of a leg are given the whole seconds of the leg's own running total: they sum
//! to exactly the leg's travel time, and that is exactly the time the same pair of
//! positions is measured at anywhere else in this service.

use super::road_graph::{self, Preference};
use super::{metres_per_distance_unit, routing};

/// The `OptimizationMode` a request asks for the quickest route with, as the model's
/// enum spells it.
pub const OPTIMIZE_FOR_FASTEST_ROUTE: &str = "FastestRoute";

/// The `OptimizationMode` a request asks for the shortest route with.
pub const OPTIMIZE_FOR_SHORTEST_ROUTE: &str = "ShortestRoute";

/// What the network weighs a journey by for a request whose `OptimizeFor` is
/// `optimize_for`.
///
/// `OptimizationMode` is a modelled enum, so the request boundary already refused a
/// value outside its members; a request that names NO value asks for "the best time of
/// day to travel with the best traffic conditions" (the operation doc), which is the
/// quickest way the network offers.
pub fn preference_of(optimize_for: Option<&str>) -> Preference {
    match optimize_for {
        Some(OPTIMIZE_FOR_SHORTEST_ROUTE) => Preference::Shortest,
        _ => Preference::Quickest,
    }
}

/// One step of a leg: travel along ONE road of the network, from where the leg joins it
/// to where the leg leaves it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RouteStep {
    /// Where the step starts; the first step of a leg starts where the leg does.
    pub start: [f64; 2],
    /// Where the step ends; the last step of a leg ends where the leg does.
    pub end: [f64; 2],
    /// How far the step travels, in the `DistanceUnit` the route was asked for.
    pub distance: f64,
    /// What travelling it takes, in whole seconds.
    pub duration_seconds: f64,
}

/// One leg of a route: the path between two consecutive stops, and the steps it is
/// travelled in.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteLeg {
    /// The stop the leg departs from.
    pub start: [f64; 2],
    /// The stop the leg arrives at.
    pub end: [f64; 2],
    /// The sum of the steps' distances, in the `DistanceUnit` asked for.
    pub distance: f64,
    /// The sum of the steps' travel times, in whole seconds.
    pub duration_seconds: f64,
    /// The positions the leg's steps run between: the leg's start, each turn it makes,
    /// then its end — one more position than it has steps, and never fewer than the two
    /// `LineString`'s `@length(min: 2)` requires.
    pub line_string: Vec<[f64; 2]>,
    /// The steps, in travel order.
    pub steps: Vec<RouteStep>,
}

/// One whole calculated route: its legs and the totals over them.
#[derive(Debug, Clone, PartialEq)]
pub struct CalculatedRoute {
    /// One leg per consecutive pair of stops, in the order the request listed them.
    pub legs: Vec<RouteLeg>,
    /// The sum of the legs' distances, in the `DistanceUnit` asked for.
    pub distance: f64,
    /// The sum of the legs' travel times, in whole seconds.
    pub duration_seconds: f64,
    /// `[min longitude, min latitude, max longitude, max latitude]` over every position
    /// the route passes through, as `CalculateRouteSummary$RouteBBox` is documented:
    /// "the lower southwest corner" first, then "the upper northeast corner".
    pub bounding_box: [f64; 4],
}

/// The route through `stops` at `travel_mode`, with its distances stated in
/// `distance_unit` and its way through the network chosen by `preference`.
///
/// `stops` is the departure position, the waypoints in order, then the destination, so
/// a route of two stops is one leg and each waypoint adds one.
pub fn calculated_route(
    stops: &[[f64; 2]],
    travel_mode: &str,
    distance_unit: &str,
    preference: Preference,
) -> CalculatedRoute {
    let legs: Vec<RouteLeg> = stops
        .windows(2)
        .map(|pair| route_leg(pair[0], pair[1], travel_mode, distance_unit, preference))
        .collect();
    let distance = legs.iter().map(|leg| leg.distance).sum();
    let duration_seconds = legs.iter().map(|leg| leg.duration_seconds).sum();
    let bounding_box = bounding_box(&legs);
    CalculatedRoute {
        legs,
        distance,
        duration_seconds,
        bounding_box,
    }
}

/// The leg from `from` to `to`: the way the network carries between them, as the steps
/// it is travelled in and the measurements those steps sum to.
pub fn route_leg(
    from: [f64; 2],
    to: [f64; 2],
    travel_mode: &str,
    distance_unit: &str,
    preference: Preference,
) -> RouteLeg {
    let top_speed = routing::travel_mode_speed_metres_per_second(travel_mode);
    let metres_per_unit = metres_per_distance_unit(distance_unit);
    let way = road_graph::travel_way(from, to, top_speed, preference);
    let line_string = path_of(from, to, way.turns);

    // Each step is costed from the run it travels, and its travel time is the whole
    // seconds the leg's running total has reached: the steps therefore sum to the
    // leg's own travel time exactly, and that total is the whole seconds the way
    // itself takes — the figure the same pair of positions is measured at wherever
    // else this service measures it.
    let mut travelled_seconds = 0.0_f64;
    let mut reported_seconds = 0.0_f64;
    let mut steps: Vec<RouteStep> = Vec::with_capacity(line_string.len().saturating_sub(1));
    for pair in line_string.windows(2) {
        let run = road_graph::run_between(pair[0], pair[1], top_speed);
        travelled_seconds += run.seconds;
        let reached = travelled_seconds.round();
        steps.push(RouteStep {
            start: pair[0],
            end: pair[1],
            distance: run.metres / metres_per_unit,
            duration_seconds: reached - reported_seconds,
        });
        reported_seconds = reached;
    }

    RouteLeg {
        start: from,
        end: to,
        distance: steps.iter().map(|step| step.distance).sum(),
        duration_seconds: reported_seconds,
        line_string,
        steps,
    }
}

/// The positions a leg's steps run between: its start, the way's turns in travel order,
/// then its end — with a turn that is already one of its neighbours left out, so a step
/// is always travel between two different places.
///
/// Never fewer than two positions, whatever the way: a leg between two stops at the same
/// place is one step of no length, which is what the `@range(min: 0)` on both reported
/// measurements admits and what `LineString`'s `@length(min: 2)` requires.
fn path_of(from: [f64; 2], to: [f64; 2], turns: [Option<[f64; 2]>; 2]) -> Vec<[f64; 2]> {
    let mut path = vec![from];
    for position in turns.iter().flatten().copied().chain([to]) {
        if path.last() != Some(&position) {
            path.push(position);
        }
    }
    if path.len() < 2 {
        path.push(to);
    }
    path
}

/// The box surrounding every position the route's legs pass through.
fn bounding_box(legs: &[RouteLeg]) -> [f64; 4] {
    let mut corners: Option<[f64; 4]> = None;
    for position in legs.iter().flat_map(|leg| leg.line_string.iter()) {
        let [longitude, latitude] = *position;
        corners = Some(match corners {
            None => [longitude, latitude, longitude, latitude],
            Some([west, south, east, north]) => [
                west.min(longitude),
                south.min(latitude),
                east.max(longitude),
                north.max(latitude),
            ],
        });
    }
    corners.unwrap_or([0.0, 0.0, 0.0, 0.0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::OPTIMIZATION_MODE_VALUES;
    use crate::state::places::great_circle_metres;
    use crate::state::{DISTANCE_UNIT_KILOMETERS, DISTANCE_UNIT_MILES};

    /// A car, the travel mode a request naming none is calculated at.
    const CAR: &str = routing::TRAVEL_MODE_CAR;

    /// How closely two sums of the same measurements have to agree: they are summed in
    /// a different order, so the last bits of the quotients can differ.
    const TOLERANCE: f64 = 1e-9;

    /// The routes the rules below are read over: rows differing along the number of
    /// stops, the length of each leg, which way it heads, and a leg that goes nowhere.
    const ROUTES: &[(&str, &[[f64; 2]])] = &[
        (
            "two stops a few blocks apart",
            &[[-123.8157, 46.9754], [-123.8100, 46.9770]],
        ),
        (
            "two stops a long haul apart",
            &[[-123.115, 49.285], [-122.339, 47.615]],
        ),
        (
            "a waypoint between the ends",
            &[[-123.115, 49.285], [-122.757, 49.0021], [-122.349, 47.620]],
        ),
        (
            "three waypoints",
            &[
                [8.6821, 50.1109],
                [8.7000, 50.2000],
                [8.8000, 50.2500],
                [8.9000, 50.3000],
                [9.0000, 50.3500],
            ],
        ),
        (
            "a leg that goes nowhere",
            &[[8.6821, 50.1109], [8.6821, 50.1109]],
        ),
    ];

    /// RULE: one leg per consecutive pair of stops, each departing from one stop and
    /// arriving at the next, so a route of n stops is n - 1 legs.
    #[test]
    fn a_route_is_one_leg_per_pair_of_consecutive_stops() {
        for (case, stops) in ROUTES {
            let route = calculated_route(stops, CAR, DISTANCE_UNIT_KILOMETERS, Preference::Quickest);
            assert_eq!(
                route.legs.len(),
                stops.len() - 1,
                "case {case:?}: expected {} legs for {} stops, got {}",
                stops.len() - 1,
                stops.len(),
                route.legs.len()
            );
            for (index, leg) in route.legs.iter().enumerate() {
                assert_eq!(
                    (leg.start, leg.end),
                    (stops[index], stops[index + 1]),
                    "case {case:?}: leg {index} must run between the stops either side of it"
                );
            }
        }
    }

    /// RULE: every measurement is summed upward — a leg is the sum of its steps and the
    /// route is the sum of its legs — and a step runs between consecutive positions of
    /// the leg's own line string, which holds one more position than the leg has steps.
    #[test]
    fn a_leg_is_the_sum_of_its_steps_and_a_route_the_sum_of_its_legs() {
        for (case, stops) in ROUTES {
            for unit in [DISTANCE_UNIT_KILOMETERS, DISTANCE_UNIT_MILES] {
                let case = format!("{case} in {unit}");
                let route = calculated_route(stops, CAR, unit, Preference::Quickest);
                for (index, leg) in route.legs.iter().enumerate() {
                    assert_eq!(
                        leg.line_string.len(),
                        leg.steps.len() + 1,
                        "case {case:?}: leg {index}'s line string must hold one more \
                         position than it has steps, got {} and {}",
                        leg.line_string.len(),
                        leg.steps.len()
                    );
                    assert!(
                        leg.line_string.len() >= 2,
                        "case {case:?}: leg {index}'s line string must hold at least two \
                         positions, got {}",
                        leg.line_string.len()
                    );
                    assert_eq!(
                        (leg.line_string.first(), leg.line_string.last()),
                        (Some(&leg.start), Some(&leg.end)),
                        "case {case:?}: leg {index}'s path must run from its start to its end"
                    );
                    for (step_index, step) in leg.steps.iter().enumerate() {
                        assert_eq!(
                            (step.start, step.end),
                            (
                                leg.line_string[step_index],
                                leg.line_string[step_index + 1]
                            ),
                            "case {case:?}: leg {index} step {step_index} must run between \
                             the positions either side of it"
                        );
                        assert_eq!(
                            step.duration_seconds.fract(),
                            0.0,
                            "case {case:?}: a travel time is a whole number of seconds, got {}",
                            step.duration_seconds
                        );
                        assert!(
                            step.distance >= 0.0 && step.duration_seconds >= 0.0,
                            "case {case:?}: both of a step's measurements are \
                             @range(min: 0), got {step:?}"
                        );
                    }
                    let distance: f64 = leg.steps.iter().map(|step| step.distance).sum();
                    let duration: f64 = leg.steps.iter().map(|step| step.duration_seconds).sum();
                    assert!(
                        (leg.distance - distance).abs() <= TOLERANCE * leg.distance.max(1.0),
                        "case {case:?}: leg {index} must be as long as its steps' {distance}, \
                         got {}",
                        leg.distance
                    );
                    assert_eq!(
                        leg.duration_seconds, duration,
                        "case {case:?}: leg {index} must take exactly its steps' {duration} s"
                    );
                }
                let distance: f64 = route.legs.iter().map(|leg| leg.distance).sum();
                let duration: f64 = route.legs.iter().map(|leg| leg.duration_seconds).sum();
                assert!(
                    (route.distance - distance).abs() <= TOLERANCE * route.distance.max(1.0),
                    "case {case:?}: the route must be as long as its legs' {distance}, got {}",
                    route.distance
                );
                assert_eq!(
                    route.duration_seconds, duration,
                    "case {case:?}: the route must take exactly its legs' {duration} s"
                );
            }
        }
    }

    /// RULE: a leg is travel along the ROADS, so it is never shorter than the straight
    /// line between its two stops, and its box surrounds every position it passes
    /// through.
    #[test]
    fn a_legs_path_is_longer_than_the_line_and_inside_the_routes_box() {
        for (case, stops) in ROUTES {
            let route = calculated_route(stops, CAR, DISTANCE_UNIT_KILOMETERS, Preference::Quickest);
            for (index, leg) in route.legs.iter().enumerate() {
                let line = great_circle_metres(leg.start, leg.end) / 1_000.0;
                assert!(
                    leg.distance + 1e-9 >= line,
                    "case {case:?}: leg {index} cannot be shorter than the {line} km line \
                     between its stops, got {}",
                    leg.distance
                );
            }
            let [west, south, east, north] = route.bounding_box;
            assert!(
                west <= east && south <= north,
                "case {case:?}: the box must name its southwest corner first, got {:?}",
                route.bounding_box
            );
            for leg in &route.legs {
                for position in &leg.line_string {
                    let [longitude, latitude] = *position;
                    assert!(
                        (west..=east).contains(&longitude) && (south..=north).contains(&latitude),
                        "case {case:?}: expected {position:?} inside the box {:?}",
                        route.bounding_box
                    );
                }
            }
        }
    }

    /// RULE: what a route is optimized for is what it is best at — the shortest route
    /// covers no more ground than the quickest and the quickest takes no longer — and a
    /// request that asks for neither is answered with the quickest.
    ///
    /// The `OptimizeFor` values are the model's own enum, so every member of it is read
    /// here and a member added to it shows up as a failure rather than as a route
    /// silently weighed the default way.
    #[test]
    fn a_route_is_best_at_what_it_was_optimized_for() {
        assert_eq!(
            OPTIMIZATION_MODE_VALUES.to_vec(),
            vec![OPTIMIZE_FOR_FASTEST_ROUTE, OPTIMIZE_FOR_SHORTEST_ROUTE],
            "the preferences must cover the modelled OptimizationMode members, got {:?}",
            OPTIMIZATION_MODE_VALUES
        );
        for (case, stops) in ROUTES {
            let quickest = calculated_route(stops, CAR, DISTANCE_UNIT_KILOMETERS, Preference::Quickest);
            let shortest = calculated_route(stops, CAR, DISTANCE_UNIT_KILOMETERS, Preference::Shortest);
            assert!(
                shortest.distance <= quickest.distance + TOLERANCE,
                "case {case:?}: expected the shortest route to cover no more than the \
                 quickest route's {} km, got {} km",
                quickest.distance,
                shortest.distance
            );
            assert!(
                quickest.duration_seconds <= shortest.duration_seconds,
                "case {case:?}: expected the quickest route to take no longer than the \
                 shortest route's {} s, got {} s",
                shortest.duration_seconds,
                quickest.duration_seconds
            );
        }
        for (case, asked, expected) in [
            ("no preference at all", None, Preference::Quickest),
            (
                "the fastest route",
                Some(OPTIMIZE_FOR_FASTEST_ROUTE),
                Preference::Quickest,
            ),
            (
                "the shortest route",
                Some(OPTIMIZE_FOR_SHORTEST_ROUTE),
                Preference::Shortest,
            ),
        ] {
            let chosen = preference_of(asked);
            assert_eq!(
                chosen, expected,
                "case {case:?}: expected {expected:?}, got {chosen:?}"
            );
        }
    }

    /// RULE: a leg's measurements are the measurements of the same pair of positions
    /// anywhere else in this service, so a route and a route matrix answer the same
    /// numbers for the same journey.
    #[test]
    fn a_legs_measurements_are_the_measurements_of_that_pair() {
        for (case, stops) in ROUTES {
            for unit in [DISTANCE_UNIT_KILOMETERS, DISTANCE_UNIT_MILES] {
                for travel_mode in crate::ops::types::TRAVEL_MODE_VALUES {
                    let case = format!("{case} by {travel_mode} in {unit}");
                    let route = calculated_route(stops, travel_mode, unit, Preference::Quickest);
                    for (index, leg) in route.legs.iter().enumerate() {
                        let cell =
                            routing::route_estimate(leg.start, leg.end, travel_mode, unit);
                        assert!(
                            (leg.distance - cell.distance).abs()
                                <= 1e-6 * cell.distance.max(1.0),
                            "case {case:?}: leg {index} must be the {} km that pair measures, \
                             got {}",
                            cell.distance,
                            leg.distance
                        );
                        assert_eq!(
                            leg.duration_seconds, cell.duration_seconds,
                            "case {case:?}: leg {index} must take the {} s that pair measures",
                            cell.duration_seconds
                        );
                    }
                }
            }
        }
    }
}
