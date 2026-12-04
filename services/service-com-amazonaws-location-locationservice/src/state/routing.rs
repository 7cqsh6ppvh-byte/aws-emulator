// SPDX-License-Identifier: CC0-1.0

//! What calculating a route between two positions MEASURES: how far the route runs,
//! how long it takes at the travel mode asked for, and which travel modes the route
//! calculator's own data provider calculates a route at at all.
//!
//! Kept beside [`super`] rather than inside one operation's file because every part
//! of it is a question about a STORED route calculator and the units a request asks
//! it in — the data provider the calculator was created with, the great-circle arc
//! this crate measures every distance with ([`super::places::great_circle_metres`])
//! and the `DistanceUnit` a request states its distances in — so a route operation
//! states the contract and this module answers the questions. A matrix of routes and
//! a single route ask exactly the same questions of one calculator, so neither
//! operation owns the answers.
//!
//! The emulator holds no road geometry, so the ground a route covers is the
//! great-circle arc between its two positions, which is what a route's `Distance`
//! reports. Its `DurationSeconds` is the time that journey takes over a ROAD
//! network: the roads between two places run longer than the line between them
//! ([`ROAD_CIRCUITY`]), a journey starts and ends on local streets and runs the rest
//! of its length on the through network ([`road_seconds`]), and the time is reported
//! at the resolution the member names — whole seconds — rather than at the precision
//! of the quotient that produced it.
//!
//! WHETHER a route between two positions can be calculated at all is not measured
//! here: that is whether the network covers each position, which
//! [`super::route_network`] answers.

use super::places::great_circle_metres;
use super::{metres_per_distance_unit, PROVIDER_GRAB};

/// The `TravelMode` member a refusal about the mode of transport names.
pub const TRAVEL_MODE_MEMBER: &str = "TravelMode";

/// Most positions one route-matrix request may list in `DeparturePositions`, and in
/// `DestinationPositions`.
///
/// The API's own maximum: both members declare `@length(min: 1, max: 350)`
/// (`smithy_query(query="operation",operation="CalculateRouteMatrix")`). A handler
/// enforces it itself rather than relying on the request boundary, so the matrix one
/// request can ask for is at most this many cells squared however large a body
/// arrives, and the work a request costs is never sized by the caller.
pub const MAX_ROUTE_MATRIX_POSITIONS: usize = 350;

/// The `TravelMode` a request naming none is calculated at. Source: the
/// `CalculateRouteMatrixRequest$TravelMode` doc — "Default Value: Car".
pub const DEFAULT_TRAVEL_MODE: &str = TRAVEL_MODE_CAR;

/// The `TravelMode` of a route driven by car, as the model's enum spells it.
pub const TRAVEL_MODE_CAR: &str = "Car";

/// The `TravelMode` of a route driven by truck.
pub const TRAVEL_MODE_TRUCK: &str = "Truck";

/// The `TravelMode` of a route walked.
pub const TRAVEL_MODE_WALKING: &str = "Walking";

/// The `TravelMode` of a route cycled.
pub const TRAVEL_MODE_BICYCLE: &str = "Bicycle";

/// The `TravelMode` of a route ridden by motorcycle.
pub const TRAVEL_MODE_MOTORCYCLE: &str = "Motorcycle";

/// How fast the default travel mode covers ground, in metres per second: a 60 km/h
/// drive. Named rather than written into the table alone so the lookup below stays
/// total for a mode the table does not name, with the figure stated once.
const DEFAULT_TRAVEL_MODE_SPEED_METRES_PER_SECOND: f64 = 60.0 / 3.6;

/// How fast each travel mode travels where no road holds it slower, in metres per
/// second: its TOP speed.
///
/// EMULATOR MODEL, not an AWS figure: Amazon Location times a route over a road
/// network under predicted traffic, neither of which this emulator holds, so a route
/// is timed from the length of its roads and one top speed per travel mode, held
/// against the speed the road it is on is travelled at ([`road_seconds`]). The
/// figures are the ordinary speeds of those modes — 60, 50, 45 and 16 km/h and a
/// 5 km/h walk — so the ordering a caller can observe between two modes over one
/// pair of positions is the ordering of the modes themselves.
const TRAVEL_MODE_SPEEDS_METRES_PER_SECOND: [(&str, f64); 5] = [
    (TRAVEL_MODE_CAR, DEFAULT_TRAVEL_MODE_SPEED_METRES_PER_SECOND),
    (TRAVEL_MODE_TRUCK, 45.0 / 3.6),
    (TRAVEL_MODE_MOTORCYCLE, 50.0 / 3.6),
    (TRAVEL_MODE_BICYCLE, 16.0 / 3.6),
    (TRAVEL_MODE_WALKING, 5.0 / 3.6),
];

/// Metres covered in one second at `travel_mode`'s top speed.
///
/// `TravelMode` is a modelled enum, so the request boundary already refused a value
/// outside its members before any handler ran, and the table names every member the
/// model declares; a mode it does not name is timed at the default mode's speed,
/// which keeps the function total for every string a future caller could hand it.
pub fn travel_mode_speed_metres_per_second(travel_mode: &str) -> f64 {
    TRAVEL_MODE_SPEEDS_METRES_PER_SECOND
        .iter()
        .find(|(mode, _)| *mode == travel_mode)
        .map(|(_, speed)| *speed)
        .unwrap_or(DEFAULT_TRAVEL_MODE_SPEED_METRES_PER_SECOND)
}

/// Whether a route calculator sourcing `data_source` calculates a route at
/// `travel_mode` at all.
///
/// Source: the `TravelMode` member doc, which restricts two modes to one provider
/// ("Bicycle or Motorcycle are only valid when using Grab as a data provider") and
/// excludes one from it ("Truck is not available for Grab"). Every other pairing of
/// the documented providers and the modelled modes is available.
pub fn travel_mode_available_from(data_source: &str, travel_mode: &str) -> bool {
    let grab = data_source == PROVIDER_GRAB;
    match travel_mode {
        TRAVEL_MODE_BICYCLE | TRAVEL_MODE_MOTORCYCLE => grab,
        TRAVEL_MODE_TRUCK => !grab,
        _ => true,
    }
}

/// The travel modes a route calculator sourcing `data_source` calculates a route at,
/// in the order the model's `TravelMode` enum lists them.
pub fn travel_modes_of_data_source(data_source: &str) -> Vec<&'static str> {
    crate::ops::types::TRAVEL_MODE_VALUES
        .iter()
        .copied()
        .filter(|travel_mode| travel_mode_available_from(data_source, travel_mode))
        .collect()
}

/// `Ok` when the calculator's data provider calculates a route at `travel_mode`,
/// otherwise the sentence that pairing is refused with.
pub fn validate_travel_mode(data_source: &str, travel_mode: &str) -> Result<(), String> {
    if travel_mode_available_from(data_source, travel_mode) {
        return Ok(());
    }
    Err(travel_mode_not_available(data_source))
}

/// The sentence a `TravelMode` the calculator's data provider has no road network
/// for is refused with: the member in single quotes, the modes that provider does
/// calculate in the order the enum lists them, then the provider the restriction
/// comes from.
///
/// The restriction is a property of the STORED calculator rather than of the
/// request, so the sentence names the provider as well as the member — the same shape
/// [`super::documented_value_set_refusal`] words for a member whose set is fixed,
/// with the condition that set depends on added.
fn travel_mode_not_available(data_source: &str) -> String {
    let allowed = travel_modes_of_data_source(data_source).join(", ");
    format!(
        "'{TRAVEL_MODE_MEMBER}' must be one of {allowed} when the route calculator's \
         data provider is {data_source}."
    )
}

/// The sentence a request pairing a travel-mode options member with another travel
/// mode is refused with.
///
/// Source: the `CarModeOptions` member doc ("Requirements: TravelMode must be
/// specified as Car") and the `TruckModeOptions` member doc, which states the same
/// requirement for `Truck`; both are stated as a requirement on the OTHER member, so
/// the sentence names the options member and the one mode it belongs to.
pub fn mode_options_require_travel_mode(member: &str, travel_mode: &str) -> String {
    format!("'{member}' is only valid when '{TRAVEL_MODE_MEMBER}' has value {travel_mode}.")
}

/// The input member a refusal about car route preferences names.
pub const CAR_MODE_OPTIONS_MEMBER: &str = "CarModeOptions";

/// The input member a refusal about truck route preferences names.
pub const TRUCK_MODE_OPTIONS_MEMBER: &str = "TruckModeOptions";

/// The input member a refusal about the requested time of departure names.
pub const DEPARTURE_TIME_MEMBER: &str = "DepartureTime";

/// The sentence a request that states its time of departure twice is refused with.
///
/// Source: the operation doc — "You can't specify both DepartureTime and DepartNow in
/// a single request. Specifying both parameters returns a validation error." Neither
/// member's value is the one at fault, so the sentence states the pair and carries no
/// value from the request: both members are `@sensitive`.
pub const DEPARTURE_TIME_AND_DEPART_NOW: &str =
    "'DepartureTime' and 'DepartNow' must not both be specified.";

/// The sentence a departure time that has already passed is refused with.
///
/// Source: the `DepartureTime` member doc — "Setting a departure time in the past
/// returns a 400 ValidationException error." It carries no value from the request:
/// the member is `@sensitive`.
pub const DEPARTURE_TIME_IN_THE_PAST: &str = "'DepartureTime' must not be in the past.";

/// Whether a route calculator sourcing `data_source` reports the positions a route
/// was calculated from back to the caller.
///
/// Source: the `SnappedDeparturePositions` member doc — "For routes calculated using
/// an Esri route calculator resource, departure positions are snapped to the closest
/// road. For Esri route calculator resources, this returns the list of
/// departure/origin positions used for calculation" — so the member is reported for
/// that one provider and absent for the others.
pub fn reports_snapped_positions(data_source: &str) -> bool {
    data_source == super::PROVIDER_ESRI
}

/// How much longer the roads between two positions run than the straight line
/// between them: the ratio of road distance to straight-line distance, which a road
/// network's layout fixes.
///
/// EMULATOR MODEL, not an AWS figure: a road bends around whatever lies between two
/// places and meets other roads at junctions a traveller gives way at, so a journey
/// over a network covers about a third more ground than the arc between its ends and
/// takes correspondingly longer. The time a route takes is read from that road
/// length, which is why a duration this service reports is longer than the arc
/// divided by the mode's top speed.
const ROAD_CIRCUITY: f64 = 1.3;

/// Posted speed of the local streets a journey starts and ends on, in km/h.
///
/// The speed of the workspace's own street class (the road network of the Routes V2
/// plane posts its streets at this figure), so the two planes time a journey through
/// a town at the same speed. A travel mode held slower than the street travels at its
/// own top speed instead.
const STREET_SPEED_KILOMETRES_PER_HOUR: f64 = 50.0;

/// How much of a journey's road length runs on those local streets, in metres: the
/// stretch at either end before the numbered through network is joined, and after it
/// is left.
///
/// The spacing of the access points of that network, which the workspace's road model
/// puts about 5 km apart — the spacing of the roads that carry traffic across a
/// metropolitan area. So a journey across a town is on the streets throughout, and
/// one between towns spends all but that stretch on the through network.
const ACCESS_ROAD_METRES: f64 = 5_000.0;

/// Kilometres per hour expressed in metres per second.
const KILOMETRES_PER_HOUR_IN_METRES_PER_SECOND: f64 = 1.0 / 3.6;

/// How long `road_metres` of road take at `travel_mode`: the stretch on the local
/// streets at either end, at the lower of the street's posted speed and the mode's
/// own top speed, and the rest on the through network, where only the mode's top
/// speed holds it.
///
/// A journey shorter than that stretch is on the streets the whole way, which is why
/// a short route averages less than the mode's top speed and a long one almost all of
/// it — the one statement of a route's cost, used by every route this service times.
fn road_seconds(road_metres: f64, travel_mode: &str) -> f64 {
    let top_speed = travel_mode_speed_metres_per_second(travel_mode);
    let street_speed =
        (STREET_SPEED_KILOMETRES_PER_HOUR * KILOMETRES_PER_HOUR_IN_METRES_PER_SECOND).min(top_speed);
    let on_streets = road_metres.min(ACCESS_ROAD_METRES);
    on_streets / street_speed + (road_metres - on_streets) / top_speed
}

/// One calculated route: how far it runs and how long it takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RouteEstimate {
    /// The length of the route, in the `DistanceUnit` it was asked for.
    pub distance: f64,
    /// How long the route's roads take at the travel mode's ground speed, in whole
    /// seconds.
    pub duration_seconds: f64,
}

/// The route from `from` to `to` at `travel_mode`, with its distance stated in
/// `distance_unit`.
///
/// The length is the great-circle arc between the two positions, which is the arc
/// this crate measures every distance on, and the duration is how long the ROADS over
/// that ground ([`ROAD_CIRCUITY`]) take ([`road_seconds`]), counted in whole seconds:
/// two positions at the same place are a route of zero length taking no time, which
/// is what the `@range(min: 0)` on both output members admits.
pub fn route_estimate(
    from: [f64; 2],
    to: [f64; 2],
    travel_mode: &str,
    distance_unit: &str,
) -> RouteEstimate {
    let metres = great_circle_metres(from, to);
    RouteEstimate {
        distance: metres / metres_per_distance_unit(distance_unit),
        duration_seconds: road_seconds(metres * ROAD_CIRCUITY, travel_mode).round(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::TRAVEL_MODE_VALUES;
    use crate::state::{DISTANCE_UNIT_KILOMETERS, DISTANCE_UNIT_MILES, ROUTE_CALCULATOR_DATA_SOURCES};

    /// Every mode the model declares is timed at a speed of its own, so a mode added
    /// to the enum shows up here rather than as a route timed at the default mode's
    /// speed.
    #[test]
    fn every_modelled_travel_mode_has_its_own_speed() {
        for travel_mode in TRAVEL_MODE_VALUES {
            let named = TRAVEL_MODE_SPEEDS_METRES_PER_SECOND
                .iter()
                .any(|(mode, _)| mode == travel_mode);
            assert!(
                named,
                "case {travel_mode:?}: the modelled travel mode must have a ground speed"
            );
            let speed = travel_mode_speed_metres_per_second(travel_mode);
            assert!(
                speed > 0.0,
                "case {travel_mode:?}: expected a positive ground speed, got {speed}"
            );
        }
    }

    /// A slower mode takes longer over the same ground: the orderings a caller can
    /// observe between two modes follow from the speeds alone.
    #[test]
    fn a_slower_mode_takes_longer_over_the_same_route() {
        let from = [-123.115, 49.285];
        let to = [-122.339, 47.615];
        let ordered = [
            TRAVEL_MODE_CAR,
            TRAVEL_MODE_MOTORCYCLE,
            TRAVEL_MODE_TRUCK,
            TRAVEL_MODE_BICYCLE,
            TRAVEL_MODE_WALKING,
        ];
        for pair in ordered.windows(2) {
            let [faster, slower] = [pair[0], pair[1]];
            let quick = route_estimate(from, to, faster, DISTANCE_UNIT_KILOMETERS);
            let slow = route_estimate(from, to, slower, DISTANCE_UNIT_KILOMETERS);
            assert!(
                slow.duration_seconds > quick.duration_seconds,
                "case {slower:?} vs {faster:?}: expected the slower mode to take longer, got {} and {}",
                slow.duration_seconds,
                quick.duration_seconds
            );
            assert_eq!(
                slow.distance, quick.distance,
                "case {slower:?} vs {faster:?}: the travel mode must not change the route's length"
            );
        }
    }

    /// The same route stated in either unit is the same ground: miles are the shorter
    /// count, and the duration does not depend on the unit it is reported in.
    #[test]
    fn the_distance_unit_states_the_same_route_in_either_system() {
        let from = [0.0, 0.0];
        let to = [1.0, 1.0];
        let metric = route_estimate(from, to, TRAVEL_MODE_CAR, DISTANCE_UNIT_KILOMETERS);
        let imperial = route_estimate(from, to, TRAVEL_MODE_CAR, DISTANCE_UNIT_MILES);
        assert!(
            imperial.distance < metric.distance,
            "a mile is longer than a kilometre, so the count must be smaller: got {} and {}",
            imperial.distance,
            metric.distance
        );
        assert_eq!(
            imperial.duration_seconds, metric.duration_seconds,
            "the distance unit must not change how long the route takes"
        );
    }

    /// A route's duration is the time its ROADS take, not the time the straight line
    /// would take, and it is counted in whole seconds.
    ///
    /// The rows differ along what the rule generalises over: how long the route is
    /// (shorter than the stretch on the local streets, a city hop, a long haul and a
    /// zero-length route) and which mode travels it. The expectation is computed from
    /// the arc, the detour a road network runs at and the two speeds a journey is
    /// travelled at, which a straight-line duration cannot satisfy for any route of
    /// some length.
    #[test]
    fn a_routes_duration_is_the_time_its_roads_take_in_whole_seconds() {
        let pairs: &[(&str, [f64; 2], [f64; 2])] = &[
            ("a few hundred metres", [-123.115, 49.285], [-123.112, 49.287]),
            ("a city hop", [-123.115, 49.285], [-123.0, 49.25]),
            ("a long haul", [-123.115, 49.285], [-122.339, 47.615]),
            ("the same place", [8.6821, 50.1109], [8.6821, 50.1109]),
        ];
        for (case, from, to) in pairs {
            for travel_mode in TRAVEL_MODE_VALUES {
                let case = format!("{case} by {travel_mode}");
                let route = route_estimate(*from, *to, travel_mode, DISTANCE_UNIT_KILOMETERS);
                let straight_metres = great_circle_metres(*from, *to);
                let top_speed = travel_mode_speed_metres_per_second(travel_mode);
                // The road length, split at the stretch the journey spends on the
                // local streets: 50 km/h posted, or the mode's own top speed where
                // that is lower.
                let road_metres = straight_metres * 1.3;
                let street_speed = (50.0 / 3.6_f64).min(top_speed);
                let on_streets = road_metres.min(5_000.0);
                let expected = (on_streets / street_speed
                    + (road_metres - on_streets) / top_speed)
                    .round();
                assert_eq!(
                    route.duration_seconds, expected,
                    "case {case:?}: expected {expected} seconds, got {}",
                    route.duration_seconds
                );
                assert_eq!(
                    route.duration_seconds.fract(),
                    0.0,
                    "case {case:?}: a duration is a whole number of seconds, got {}",
                    route.duration_seconds
                );
                let straight_line = straight_metres / top_speed;
                assert!(
                    route.duration_seconds >= straight_line,
                    "case {case:?}: roads are longer than the line between their ends, so {} \
                     must be at least {straight_line}",
                    route.duration_seconds
                );
            }
        }
    }

    /// The provider restriction the `TravelMode` doc states, over every documented
    /// provider and every modelled mode.
    ///
    /// The expectation is a literal table — each documented provider with the modes
    /// it calculates a route at, as the member doc states them — rather than the
    /// predicate under test restated, so a change to that predicate fails here.
    #[test]
    fn two_modes_are_grab_only_and_one_is_not_available_from_grab() {
        let documented: [(&str, &[&str]); 3] = [
            ("Esri", &["Car", "Truck", "Walking"]),
            ("Grab", &["Bicycle", "Car", "Motorcycle", "Walking"]),
            ("Here", &["Car", "Truck", "Walking"]),
        ];
        let providers: Vec<&str> = documented.iter().map(|(provider, _)| *provider).collect();
        assert_eq!(
            providers,
            ROUTE_CALCULATOR_DATA_SOURCES.to_vec(),
            "the table must cover every documented data provider, got {providers:?}"
        );

        for (data_source, available) in documented {
            for travel_mode in TRAVEL_MODE_VALUES {
                let expected = available.contains(travel_mode);
                assert_eq!(
                    travel_mode_available_from(data_source, travel_mode),
                    expected,
                    "case {data_source:?}/{travel_mode:?}: expected available = {expected}"
                );
                assert_eq!(
                    validate_travel_mode(data_source, travel_mode).is_ok(),
                    expected,
                    "case {data_source:?}/{travel_mode:?}: the refusal must follow availability"
                );
            }
            assert_eq!(
                travel_modes_of_data_source(data_source),
                available.to_vec(),
                "case {data_source:?}: expected the modes {available:?} in the enum's own order"
            );
        }
    }
}
