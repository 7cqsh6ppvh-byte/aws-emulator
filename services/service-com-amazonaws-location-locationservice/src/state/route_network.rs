// SPDX-License-Identifier: CC0-1.0

//! WHERE a route can be calculated at all: which positions the road network behind a
//! route calculator covers, and which `RouteMatrixErrorCode` a pair of positions it
//! does not cover is reported with.
//!
//! Kept beside [`super`] rather than inside one operation's file because coverage is a
//! question about a POSITION, asked the same way by every route this service
//! calculates: a position the network holds no road near is one no route can depart
//! from or arrive at, whichever operation asked for that route.
//!
//! The network covers MAPPED LAND. Amazon Location calculates a route over a data
//! provider's road network, so a position has to be found on that network before a
//! route through it can be measured — the `RouteMatrixEntryError` doc states the
//! condition for each of its codes in those words ("The destination position was not
//! found on the route network"). A position in international waters lies in no
//! mapped territory, so no road network reaches it: the territories are read once
//! from the boundary data the `country-boundaries` crate embeds, which is the
//! workspace's one offline statement of where the world's mapped land lies.
//!
//! A position inside a mapped territory is covered, and a route calculated from it is
//! measured from the position itself: Amazon Location "moves the position to the
//! nearest road" (the `DeparturePositions` doc) and this emulator holds no road
//! geometry to move it onto, so the coverage question is all the network is asked.

use std::sync::OnceLock;

use country_boundaries::{CountryBoundaries, LatLon, BOUNDARIES_ODBL_360X180};

/// The mapped territories of the world, read once from the boundary data the
/// `country-boundaries` crate embeds and shared by every request.
///
/// `None` when that data cannot be read at all, which leaves coverage UNKNOWN rather
/// than empty — see [`covers`].
fn mapped_territories() -> Option<&'static CountryBoundaries> {
    static TERRITORIES: OnceLock<Option<CountryBoundaries>> = OnceLock::new();
    TERRITORIES
        .get_or_init(|| CountryBoundaries::from_reader(BOUNDARIES_ODBL_360X180).ok())
        .as_ref()
}

/// Whether the route network covers `position`: whether it lies in a mapped
/// territory, where a provider's road network exists.
///
/// With the boundary data unreadable the coverage of a position is unknown, and the
/// network answers for it as it does for mapped land: an emulator that could not read
/// its own data would otherwise report every position of the world as unroutable.
pub fn covers(position: [f64; 2]) -> bool {
    let Some(territories) = mapped_territories() else {
        return true;
    };
    LatLon::new(position[1], position[0]).is_ok_and(|at| !territories.ids(at).is_empty())
}

/// `RouteMatrixErrorCode$DeparturePositionNotFound` — "The departure position was not
/// found on the route network."
pub const DEPARTURE_POSITION_NOT_FOUND: &str = "DeparturePositionNotFound";

/// `RouteMatrixErrorCode$DestinationPositionNotFound` — "The destination position was
/// not found on the route network."
pub const DESTINATION_POSITION_NOT_FOUND: &str = "DestinationPositionNotFound";

/// `RouteMatrixErrorCode$PositionsNotFound` — "One or more of the input positions were
/// not found on the route network." Reported where BOTH ends of the pair are off the
/// network, so that the code names the one end at fault whenever there is one.
pub const POSITIONS_NOT_FOUND: &str = "PositionsNotFound";

/// The `RouteMatrixErrorCode` the result for one departure/destination pair carries
/// instead of its measurements, or `None` when the network covers both ends and the
/// route can be calculated.
///
/// The code is driven by WHICH end failed to be found on the network, as the three
/// codes' own documentation splits them: the departure's own code, the destination's
/// own code, and the unqualified one for a pair with neither end on the network.
pub fn unroutable_pair(
    departure_covered: bool,
    destination_covered: bool,
) -> Option<&'static str> {
    match (departure_covered, destination_covered) {
        (true, true) => None,
        (false, true) => Some(DEPARTURE_POSITION_NOT_FOUND),
        (true, false) => Some(DESTINATION_POSITION_NOT_FOUND),
        (false, false) => Some(POSITIONS_NOT_FOUND),
    }
}

/// The sentence a position the network does not cover is reported with, as the
/// `RouteMatrixErrorCode` member for `code` documents that condition.
///
/// A matrix of routes reports such a position as the modelled error of the one cell it
/// spoils, but a SINGLE route has no per-pair channel to carry it in — a route either is
/// calculated or is not — so the operation that calculates one refuses the request and
/// states the condition in the words the API documents it with. Which code a route's
/// positions earn is the same question either way, so the two cannot disagree about why
/// a position was not found.
pub fn not_found_on_the_network(code: &str) -> &'static str {
    match code {
        DEPARTURE_POSITION_NOT_FOUND => "The departure position was not found on the route network.",
        DESTINATION_POSITION_NOT_FOUND => {
            "The destination position was not found on the route network."
        }
        _ => "One or more of the input positions were not found on the route network.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::ROUTE_MATRIX_ERROR_CODE_VALUES;

    /// Positions well inside a mapped territory, on five landmasses: the network
    /// covers them, so a route between any two of them is measured.
    const ON_MAPPED_LAND: &[(&str, [f64; 2])] = &[
        ("Vancouver", [-123.115, 49.285]),
        ("Seattle", [-122.339, 47.615]),
        ("Frankfurt", [8.6821, 50.1109]),
        ("the Libyan Sahara", [23.5, 24.5]),
        ("Canberra", [149.1287, -35.2820]),
        ("Brasilia", [-47.8825, -15.7942]),
    ];

    /// Positions in international waters, which lie in no mapped territory: the mid
    /// North Pacific, the mid North Atlantic, the middle of the Mediterranean, the
    /// Gulf of Guinea at the origin of the coordinate system and the Southern Ocean.
    const IN_INTERNATIONAL_WATERS: &[(&str, [f64; 2])] = &[
        ("the mid North Pacific", [-140.0, 40.0]),
        ("the mid North Atlantic", [-40.0, 40.0]),
        ("the Mediterranean", [17.0, 35.0]),
        ("the Gulf of Guinea", [0.0, 0.0]),
        ("the Southern Ocean", [0.0, -60.0]),
    ];

    /// The network covers mapped land and not the open sea, so which positions a
    /// route can be calculated between follows from where they lie.
    #[test]
    fn the_network_covers_mapped_land_and_not_international_waters() {
        for (case, position) in ON_MAPPED_LAND {
            assert!(
                covers(*position),
                "case {case:?}: expected {position:?} to be on the route network"
            );
        }
        for (case, position) in IN_INTERNATIONAL_WATERS {
            assert!(
                !covers(*position),
                "case {case:?}: expected {position:?} to be off the route network"
            );
        }
    }

    /// Every combination of the two ends' coverage, with the code the pair reports:
    /// the table is written out from the three codes' own documentation rather than
    /// from the function under test.
    #[test]
    fn the_code_names_the_end_that_was_not_found_on_the_network() {
        let expected: [(bool, bool, Option<&str>); 4] = [
            (true, true, None),
            (false, true, Some("DeparturePositionNotFound")),
            (true, false, Some("DestinationPositionNotFound")),
            (false, false, Some("PositionsNotFound")),
        ];
        for (departure, destination, code) in expected {
            assert_eq!(
                unroutable_pair(departure, destination),
                code,
                "case departure covered = {departure}, destination covered = {destination}: \
                 expected {code:?}"
            );
            if let Some(code) = code {
                assert!(
                    ROUTE_MATRIX_ERROR_CODE_VALUES.contains(&code),
                    "case {code:?}: the code must be a modelled RouteMatrixErrorCode"
                );
            }
        }
    }
}
