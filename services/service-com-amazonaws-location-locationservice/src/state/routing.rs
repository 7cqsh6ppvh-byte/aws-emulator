// SPDX-License-Identifier: CC0-1.0

//! What calculating a route between two positions MEASURES: how far the route runs,
//! how long it takes at the travel mode asked for, and which travel modes the route
//! calculator's own data provider calculates a route at at all.
//!
//! Kept beside [`super`] rather than inside one operation's file because every part
//! of it is a question about a STORED route calculator and the units a request asks
//! it in — the data provider the calculator was created with, the road network this
//! crate calculates every route over ([`super::road_graph`]) and the `DistanceUnit` a
//! request states its distances in — so a route operation states the contract and this
//! module answers the questions. A matrix of routes and a single route ask exactly the
//! same questions of one calculator, so neither operation owns the answers.
//!
//! A route is travel ALONG ROADS, so both of a route's measurements are the PATH's:
//! `Distance` is "the total distance of travel for the route" — the length of the roads
//! it travels — and `DurationSeconds` is "the expected duration of travel" over those
//! same roads, each run of them at the posted speed of the road it runs on, held down to
//! the travel mode's own top speed where the mode cannot keep up
//! ([`super::road_graph::travel`], which chooses the way and costs it). Only the
//! TRAVEL MODE's part of that is this module's: a mode's top speed, which of them a
//! provider calculates at all, and the unit and the resolution the two measurements are
//! reported at — whole seconds, as the member the service answers with carries.
//!
//! WHETHER a route between two positions can be calculated at all is not measured
//! here: that is whether the network covers each position, which
//! [`super::route_network`] answers.

use super::road_graph;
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

/// Most intermediate positions one route request may list in `WaypointPositions`.
///
/// The API's own maximum: the member declares `@length(max: 23)`
/// (`smithy_query(query="operation",operation="CalculateRoute")`), which its doc states
/// as "an ordered list of up to 23 intermediate positions" and "specifying more than 23
/// waypoints returns a 400 ValidationException error". Enforced by the handler itself
/// for the same reason the matrix's bound is: a route is then at most this many legs
/// plus one however large a body arrives.
pub const MAX_WAYPOINT_POSITIONS: usize = 23;

/// The input member a refusal about the intermediate positions of a route names.
pub const WAYPOINT_POSITIONS_MEMBER: &str = "WaypointPositions";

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
/// EMULATOR MODEL, not an AWS figure: Amazon Location times a route over its provider's
/// road network under predicted traffic, and this emulator times it over its own
/// network ([`super::road_graph`]) — each run of a route at the posted speed of the road
/// it travels, held down to the mode's top speed wherever the mode is the slower of the
/// two. The figures are the ordinary speeds of those modes — 60, 50, 45 and 16 km/h and
/// a 5 km/h walk — so the ordering a caller can observe between two modes over one pair
/// of positions is the ordering of the modes themselves.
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

/// The input member a refusal about the requested time of arrival names.
pub const ARRIVAL_TIME_MEMBER: &str = "ArrivalTime";

/// Whether a route calculator sourcing `data_source` calculates a route to a requested
/// time of ARRIVAL at all.
///
/// Source: the `ArrivalTime` member doc, whose note excludes one provider —
/// "ArrivalTime is not supported Esri" — and says nothing about the others.
pub fn supports_arrival_time(data_source: &str) -> bool {
    data_source != super::PROVIDER_ESRI
}

/// The sentence a requested time of arrival the calculator's data provider does not
/// calculate a route to is refused with.
///
/// Like [`travel_mode_not_available`], the restriction is a property of the STORED
/// calculator rather than of the request, so the sentence names the member and the
/// provider the restriction comes from and carries no value from the request: the
/// member is `@sensitive`.
pub fn arrival_time_not_supported(data_source: &str) -> String {
    format!(
        "'{ARRIVAL_TIME_MEMBER}' is not supported when the route calculator's data \
         provider is {data_source}."
    )
}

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

/// One calculated route: how far it runs and how long it takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RouteEstimate {
    /// The length of the roads the route travels, in the `DistanceUnit` it was asked
    /// for.
    pub distance: f64,
    /// How long travelling them takes at the travel mode, in whole seconds.
    pub duration_seconds: f64,
}

/// The route from `from` to `to` at `travel_mode`, with its distance stated in
/// `distance_unit`.
///
/// Both measurements are the road network's ([`road_graph::travel`], which chooses the
/// way the mode's top speed makes quickest and costs the roads it travels): the
/// distance is the length of those roads, stated in the unit asked for, and the
/// duration is what travelling them takes, counted in the whole seconds a travel time
/// is reported in. Two positions at the same place are a route of zero length taking
/// no time, which is what the `@range(min: 0)` on both output members admits.
pub fn route_estimate(
    from: [f64; 2],
    to: [f64; 2],
    travel_mode: &str,
    distance_unit: &str,
) -> RouteEstimate {
    let route = road_graph::travel(from, to, travel_mode_speed_metres_per_second(travel_mode));
    RouteEstimate {
        distance: route.metres / metres_per_distance_unit(distance_unit),
        duration_seconds: route.seconds.round(),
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

    /// A route's two measurements are the ROADS it travels: the ground it covers is
    /// never the straight line between its ends, and the time it takes is never the
    /// time that line would take at the mode's top speed — it is counted in whole
    /// seconds, at a pace no road of the network lets the mode beat.
    ///
    /// The rows differ along what the rule generalises over: how long the route is (a
    /// few blocks, a city hop, a long haul and a zero-length route), which way it
    /// heads, and which mode travels it. The expectations are computed from the arc
    /// between the ends and the mode's own top speed — neither of them the network's
    /// own arithmetic — so a duration synthesized from that arc fails here.
    #[test]
    fn a_routes_measurements_are_the_roads_it_travels_in_whole_seconds() {
        let pairs: &[(&str, [f64; 2], [f64; 2])] = &[
            ("a few hundred metres", [-123.115, 49.285], [-123.112, 49.287]),
            ("a city hop", [-123.115, 49.285], [-123.0, 49.25]),
            ("due north", [8.6821, 50.1109], [8.6821, 50.3]),
            ("a long haul", [-123.115, 49.285], [-122.339, 47.615]),
            ("the same place", [8.6821, 50.1109], [8.6821, 50.1109]),
        ];
        for (case, from, to) in pairs {
            for travel_mode in TRAVEL_MODE_VALUES {
                let case = format!("{case} by {travel_mode}");
                let route = route_estimate(*from, *to, travel_mode, DISTANCE_UNIT_KILOMETERS);
                let top_speed = travel_mode_speed_metres_per_second(travel_mode);
                let straight_metres = crate::state::places::great_circle_metres(*from, *to);
                let road_metres = route.distance * 1_000.0;

                assert_eq!(
                    route.duration_seconds.fract(),
                    0.0,
                    "case {case:?}: a duration is a whole number of seconds, got {}",
                    route.duration_seconds
                );
                assert!(
                    road_metres + 1e-6 >= straight_metres,
                    "case {case:?}: roads are never shorter than the {straight_metres} m line \
                     between their ends, got {road_metres} m"
                );
                // The ground the cell reports covered cannot have been covered quicker
                // than the mode's top speed, whatever roads carried it.
                let fastest = road_metres / top_speed;
                assert!(
                    route.duration_seconds + 0.5 >= fastest,
                    "case {case:?}: {road_metres} m cannot be travelled quicker than \
                     {fastest} s at this mode's top speed, got {}",
                    route.duration_seconds
                );
                if straight_metres > 0.0 {
                    // The signature of a duration read off the roads rather than off
                    // the line: the roads detour and are given way along, so they take
                    // strictly longer than the line at the mode's top speed.
                    let straight_line = straight_metres / top_speed;
                    assert!(
                        route.duration_seconds > straight_line,
                        "case {case:?}: expected longer than the straight line's \
                         {straight_line} s, got {}",
                        route.duration_seconds
                    );
                } else {
                    assert_eq!(
                        (route.distance, route.duration_seconds),
                        (0.0, 0.0),
                        "case {case:?}: two positions at the same place are a route of no \
                         length taking no time"
                    );
                }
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

    /// A requested time of arrival is calculated to by every documented provider but
    /// the one whose note excludes it, and the sentence the excluded pairing is refused
    /// with names the member and that provider.
    ///
    /// The expectation is a literal table of the documented providers rather than the
    /// predicate restated, so a change to that predicate fails here.
    #[test]
    fn one_provider_does_not_calculate_a_route_to_a_time_of_arrival() {
        let documented: [(&str, bool); 3] = [("Esri", false), ("Grab", true), ("Here", true)];
        let providers: Vec<&str> = documented.iter().map(|(provider, _)| *provider).collect();
        assert_eq!(
            providers,
            ROUTE_CALCULATOR_DATA_SOURCES.to_vec(),
            "the table must cover every documented data provider, got {providers:?}"
        );
        for (data_source, supported) in documented {
            assert_eq!(
                supports_arrival_time(data_source),
                supported,
                "case {data_source:?}: expected a time of arrival supported = {supported}"
            );
            let refusal = arrival_time_not_supported(data_source);
            assert_eq!(
                refusal,
                format!(
                    "'ArrivalTime' is not supported when the route calculator's data \
                     provider is {data_source}."
                ),
                "case {data_source:?}: expected the sentence to name the member and the \
                 provider, got {refusal:?}"
            );
        }
    }
}
