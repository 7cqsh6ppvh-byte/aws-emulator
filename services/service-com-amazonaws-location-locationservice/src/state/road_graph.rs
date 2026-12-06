// SPDX-License-Identifier: CC0-1.0

//! The ROAD NETWORK a route of this service is calculated over: the roads it is built
//! of, which of them a journey between two positions travels, and what travelling them
//! costs.
//!
//! A route is travel ALONG ROADS. The network is a grid: roads run north-south at
//! longitudes a fixed spacing apart and east-west at latitudes the same spacing apart
//! ([`ROAD_SPACING_DEG`]), every [`THROUGH_EVERY`]th road of either orientation
//! carrying the numbered through network rather than a local street
//! ([`class_of_index`]). The grid carries no diagonal, so a journey leaves its origin
//! along one of those roads, crosses onto the roads that lead towards its destination,
//! and arrives along the road its destination sits on. Two numbers follow from the path
//! it takes and from nothing else:
//!
//! * its DISTANCE is the sum of the runs it travels — never the straight line between
//!   its ends, which no road of the network follows, and never that line times a
//!   constant;
//! * its DURATION is each run's length at the posted speed of the road THAT run travels
//!   ([`posted_speed_kilometres_per_hour`]), held down to the travel mode's own top
//!   speed wherever the mode cannot keep up with the road, plus what the run gives up at
//!   the junctions it crosses ([`junction_delay_seconds`]) — which is most of what a
//!   short journey on the local streets takes.
//!
//! That is why the two hang together the way a road answer does: a journey long enough
//! to reach the through network travels most of its length at its posted speed, while a
//! journey across a town spends all of it on streets it gives way along, and so averages
//! well under the mode's top speed. No single average speed, and no detour factor, is
//! applied to anything.
//!
//! WHICH roads a journey takes is chosen here, by travel time — a request that names no
//! departure time asks for "the best time of day to travel with the best traffic
//! conditions" (the operation doc), so the way this network answers with is the quickest
//! one it offers. The ways weighed are the two staircases through the local streets (one
//! per order of the two runs) and, for a journey long enough to join it, the ways that
//! run along the through road nearest either side of each end of the corridor — ten ways
//! at most, and the quickest is kept as they are weighed. The work per pair is therefore
//! bounded by the network's own rule and by nothing a request can grow: the graph is read
//! off the grid's arithmetic rather than searched, and costing a pair allocates nothing.
//!
//! WHETHER a route between two positions can be calculated at all is not decided here:
//! that is whether the network covers each position, which [`super::route_network`]
//! answers, and only a pair it covers is measured.

use super::places::EARTH_RADIUS_METRES;

/// Spacing of the grid's roads, in degrees: the roads running north-south sit this far
/// apart in longitude and the roads running east-west this far apart in latitude.
///
/// EMULATOR MODEL, not an AWS figure: ~222 m, the block of a town, so every position is
/// within half a block of a road of the network and a journey across a town crosses the
/// junctions of a few dozen of them.
const ROAD_SPACING_DEG: f64 = 0.002;

/// Every `THROUGH_EVERY`th road of either orientation carries the numbered through
/// network; the rest are local streets.
///
/// At the grid's spacing that puts one every ~5.5 km — the spacing of the roads that
/// carry traffic across a metropolitan area, and so also the spacing of the ACCESS
/// POINTS the through network is joined and left at ([`spans_the_access_spacing`]): two
/// of its roads meet that far apart and nothing joins one between two of those meetings.
const THROUGH_EVERY: i64 = 25;

/// Spacing of the roads of the numbered through network, in degrees: every
/// [`THROUGH_EVERY`]th line of the grid, so also the spacing of the ACCESS POINTS each
/// of its roads is joined and left at, since those are where two of them meet
/// ([`spans_the_access_spacing`]).
const THROUGH_SPACING_DEG: f64 = THROUGH_EVERY as f64 * ROAD_SPACING_DEG;

/// Posted speed of a local street of this network, in km/h.
///
/// EMULATOR MODEL, not an AWS figure: the speed a built-up road is posted at. A travel
/// mode that cannot keep up with it travels at its own top speed instead
/// ([`pace_metres_per_second`]).
const STREET_SPEED_KILOMETRES_PER_HOUR: f64 = 50.0;

/// Posted speed of a road of the numbered through network, in km/h: the open-road speed
/// of the classes that carry traffic between towns.
const THROUGH_SPEED_KILOMETRES_PER_HOUR: f64 = 90.0;

/// Seconds a traveller gives up at ONE junction of a local street — the second half of
/// what travelling a road takes, beside its posted speed.
///
/// EMULATOR MODEL, like the posted speeds above it: a street meets another at every
/// block of the grid and a traveller gives way where they cross, which is why travel
/// across a town is slower than any street is posted at. The delay, not the limit, is
/// most of what a short journey takes.
///
/// The figure is the network's own, chosen so that the pace it carries matches the travel
/// times this service reports for a journey across a town: a street block takes this long
/// on top of the ~16 s its 222 m take at the posted speed, so a journey that stays on the
/// streets averages about 44 km/h rather than the 50 they are posted at.
const STREET_JUNCTION_DELAY_SECONDS: f64 = 2.2;

/// The same figure for a road of the through network, which is the priority road at its
/// junctions and so gives up only a little at each.
const THROUGH_JUNCTION_DELAY_SECONDS: f64 = 1.5;

/// Kilometres per hour expressed in metres per second: a posted speed is held in km/h,
/// as a road carries one, and travel is costed in metres per second.
const KILOMETRES_PER_HOUR_IN_METRES_PER_SECOND: f64 = 1.0 / 3.6;

/// Metres in one degree of latitude on the sphere this crate measures every distance on,
/// which is the length of a run of a road that runs north-south.
const METRES_PER_DEGREE_LATITUDE: f64 = EARTH_RADIUS_METRES * std::f64::consts::PI / 180.0;

/// How far travel runs between the junctions it gives way at, in metres: the block of
/// this network, measured on the ground.
///
/// The grid locates its roads in DEGREES, and a degree of longitude is a shorter
/// distance than a degree of latitude everywhere but the equator, so the roads running
/// north-south close up as a journey moves away from it. The junctions a traveller has
/// to give way at are a block apart on the ground instead: a run keeps its priority
/// through crossings that sit closer together than that, so one class of road carries
/// travel at one pace whichever way a run heads and wherever on the globe it runs.
const BLOCK_METRES: f64 = ROAD_SPACING_DEG * METRES_PER_DEGREE_LATITUDE;

/// Degrees in half a turn of longitude, and in a whole one: the circle longitude is
/// written on, which [`longitude_span`] reads a journey's east-west span around.
const HALF_TURN_DEG: f64 = 180.0;
const FULL_TURN_DEG: f64 = 360.0;

/// What kind of road one road of the grid is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoadClass {
    /// A local street: posted low, giving way at every block.
    Street,
    /// A road of the numbered through network: posted high, the priority road at its
    /// junctions, and joined only at the access points its own grid puts along it.
    Through,
}

/// The class of the road at grid `index`: a road of the through network every
/// [`THROUGH_EVERY`]th line of the grid, and a local street everywhere else.
fn class_of_index(index: i64) -> RoadClass {
    if index.rem_euclid(THROUGH_EVERY) == 0 {
        RoadClass::Through
    } else {
        RoadClass::Street
    }
}

/// The grid index of the road of one orientation nearest `coordinate`: the roads sit a
/// spacing apart, so a position is within half a block of one.
///
/// A coordinate that is no number at all belongs to no road of the grid and is answered
/// with the index at the origin, which keeps the lookup total; every coordinate a
/// request of this service is admitted with lies inside the WGS 84 domain, whose index
/// range the grid expresses exactly.
fn road_index(coordinate: f64) -> i64 {
    if !coordinate.is_finite() {
        return 0;
    }
    (coordinate / ROAD_SPACING_DEG).round() as i64
}

/// The posted speed of a road of `class`, in km/h.
fn posted_speed_kilometres_per_hour(class: RoadClass) -> f64 {
    match class {
        RoadClass::Street => STREET_SPEED_KILOMETRES_PER_HOUR,
        RoadClass::Through => THROUGH_SPEED_KILOMETRES_PER_HOUR,
    }
}

/// What a traveller gives up at one junction of a road of `class`, in seconds.
fn junction_delay_seconds(class: RoadClass) -> f64 {
    match class {
        RoadClass::Street => STREET_JUNCTION_DELAY_SECONDS,
        RoadClass::Through => THROUGH_JUNCTION_DELAY_SECONDS,
    }
}

/// The pace travel of a mode whose top speed is `top_speed_metres_per_second` makes
/// along a road of `class`, in metres per second: the road's own posted speed, held down
/// to the mode's top speed wherever the mode is the slower of the two.
///
/// Neither alone is the speed of travel — nothing is driven past the road's limit, and
/// no road lets a pedestrian walk at a motorist's pace.
fn pace_metres_per_second(class: RoadClass, top_speed_metres_per_second: f64) -> f64 {
    (posted_speed_kilometres_per_hour(class) * KILOMETRES_PER_HOUR_IN_METRES_PER_SECOND)
        .min(top_speed_metres_per_second)
        .max(f64::MIN_POSITIVE)
}

/// Metres in one degree of longitude at `latitude`: the meridians close up away from the
/// equator, so a road running east-west is that much shorter per degree it spans.
fn metres_per_degree_longitude(latitude: f64) -> f64 {
    METRES_PER_DEGREE_LATITUDE * latitude.to_radians().cos().abs()
}

/// One RUN of a journey: travel along one road of the network, for `metres`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Run {
    /// The class of the road travelled, which fixes the pace and the junction cost.
    class: RoadClass,
    /// How far the run travels along it, in metres.
    metres: f64,
}

impl Run {
    /// What travelling this run takes, in seconds: its length at the road's own pace,
    /// plus what it gives up at the junctions it crosses — one per block of travel.
    fn seconds(self, top_speed_metres_per_second: f64) -> f64 {
        self.metres / pace_metres_per_second(self.class, top_speed_metres_per_second)
            + self.metres / BLOCK_METRES * junction_delay_seconds(self.class)
    }
}

/// A run along the road running EAST-WEST through `latitude`, from one longitude to
/// another: the road the grid puts nearest that latitude carries it.
fn east_west(latitude: f64, from_longitude: f64, to_longitude: f64) -> Run {
    Run {
        class: class_of_index(road_index(latitude)),
        metres: (to_longitude - from_longitude).abs() * metres_per_degree_longitude(latitude),
    }
}

/// A run along the road running NORTH-SOUTH through `longitude`, from one latitude to
/// another.
fn north_south(longitude: f64, from_latitude: f64, to_latitude: f64) -> Run {
    Run {
        class: class_of_index(road_index(longitude)),
        metres: (to_latitude - from_latitude).abs() * METRES_PER_DEGREE_LATITUDE,
    }
}

/// One way through the network, as the ground it covers and the time it takes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Way {
    metres: f64,
    seconds: f64,
}

impl Way {
    /// The way `runs` travels, costed for a mode of that top speed.
    fn of(runs: &[Run], top_speed_metres_per_second: f64) -> Self {
        Self {
            metres: runs.iter().map(|run| run.metres).sum(),
            seconds: runs
                .iter()
                .map(|run| run.seconds(top_speed_metres_per_second))
                .sum(),
        }
    }
}

/// The route the network carries from `from` to `to` for a mode travelling at
/// `top_speed_metres_per_second`: the ground it covers and the time it takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoadRoute {
    /// The length of the roads the route travels, in metres.
    pub metres: f64,
    /// What travelling them takes, in seconds — not yet rounded to the resolution a
    /// duration is reported at.
    pub seconds: f64,
}

/// The quickest way the network offers from `from` to `to` at a mode's top speed.
///
/// Two positions at the same place are a route of no length taking no time, which is
/// what the `@range(min: 0)` on both reported members admits. Every way weighed is one
/// the grid carries, so the length reported is a length of roads and the time reported is
/// the time those roads take.
///
/// The destination's longitude is read on the SAME turn of the globe as the departure's
/// ([`longitude_span`]), so a journey across the meridian where longitude is written as
/// either -180 or 180 travels the short way round rather than all the way round the
/// world. The grid's roads carry on past that meridian — a whole turn of longitude is a
/// whole number of its blocks, and of its through roads — so the roads a journey travels
/// there are the roads of the same network.
pub fn travel(from: [f64; 2], to: [f64; 2], top_speed_metres_per_second: f64) -> RoadRoute {
    let [from_longitude, from_latitude] = from;
    let [to_longitude, to_latitude] = to;
    let to_longitude = from_longitude + longitude_span(from_longitude, to_longitude);
    let mut quickest: Option<Way> = None;
    let mut weigh = |runs: &[Run]| {
        let way = Way::of(runs, top_speed_metres_per_second);
        let better = quickest.is_none_or(|best| {
            (way.seconds, way.metres) < (best.seconds, best.metres)
        });
        if better {
            quickest = Some(way);
        }
    };

    // The two staircases through the streets each end sits on: east-west first, or
    // north-south first. Neither is longer than the other by a road of the grid, so
    // which is quicker is decided by the classes of the roads they travel.
    weigh(&[
        east_west(from_latitude, from_longitude, to_longitude),
        north_south(to_longitude, from_latitude, to_latitude),
    ]);
    weigh(&[
        north_south(from_longitude, from_latitude, to_latitude),
        east_west(to_latitude, from_longitude, to_longitude),
    ]);

    // The ways along the through network, for a journey that spans far enough along one
    // of its roads to join it at one access point and leave it at the next: out to that
    // road, along it, and in from it at the far end.
    if spans_the_access_spacing(from_longitude, to_longitude) {
        for crossed in through_roads_near(from_latitude, to_latitude)
            .into_iter()
            .flatten()
        {
            weigh(&[
                north_south(from_longitude, from_latitude, crossed),
                east_west(crossed, from_longitude, to_longitude),
                north_south(to_longitude, crossed, to_latitude),
            ]);
        }
    }
    if spans_the_access_spacing(from_latitude, to_latitude) {
        for crossed in through_roads_near(from_longitude, to_longitude)
            .into_iter()
            .flatten()
        {
            weigh(&[
                east_west(from_latitude, from_longitude, crossed),
                north_south(crossed, from_latitude, to_latitude),
                east_west(to_latitude, crossed, to_longitude),
            ]);
        }
    }

    // The quickest way is the route, its length breaking a tie between two ways that
    // take the same time: a request that states no departure time asks for the best time
    // of day to travel, so what the network answers is its best time.
    let quickest = quickest.unwrap_or(Way {
        metres: 0.0,
        seconds: 0.0,
    });
    RoadRoute {
        metres: quickest.metres,
        seconds: quickest.seconds,
    }
}

/// How far east the longitude `to` lies from the longitude `from`, in degrees, the
/// SHORTER way round the globe: positive east, negative west, and never more than half a
/// turn either way.
///
/// Longitude is written on a circle that is cut at the meridian half a turn from
/// Greenwich — the WGS 84 domain the request boundary admits spells that meridian as
/// either -180 or 180 — so the difference between two longitudes read as plain numbers is
/// the long way round for any pair that straddles it: two positions a couple of hundred
/// kilometres apart would be measured as nearly a whole turn of the globe. The span is
/// therefore wrapped into half a turn either way, which is the way a traveller goes;
/// where the two are exactly half a turn apart, either way round is the same ground.
///
/// A coordinate that is no number at all is no position of the globe and spans nothing,
/// which keeps the function total for whatever reaches it — every position a request of
/// this service is admitted with lies inside the WGS 84 domain.
fn longitude_span(from: f64, to: f64) -> f64 {
    let span = to - from;
    if !span.is_finite() {
        return 0.0;
    }
    (span + HALF_TURN_DEG).rem_euclid(FULL_TURN_DEG) - HALF_TURN_DEG
}

/// Whether a journey spanning from `from` to `to` ALONG one axis can use a through road
/// that runs on it: whether it spans at least the spacing of that road's access points,
/// so that it can join the road at one of them and leave it at the next.
///
/// A road of the through network is not joined wherever a street crosses it — it is
/// reached at the junctions it makes with the other roads of its own grid, which sit
/// [`THROUGH_EVERY`] grid roads apart ALONG it; a street that meets it between two of
/// those passes it rather than joining it. A journey that does not span that far along
/// the road therefore has no pair of access points to travel between and stays on the
/// local streets, which is why a journey across a town is paced by its streets while one
/// between towns is paced by the roads it is long enough to join — and why a journey that
/// is long one way and short the other uses the through roads of the one axis only.
///
/// Both the span and the spacing are read in degrees of the road's own axis, which is
/// the grid's own unit: on either axis the access points of a through road sit
/// [`THROUGH_SPACING_DEG`] apart whatever that is in metres where the road runs.
fn spans_the_access_spacing(from: f64, to: f64) -> bool {
    (to - from).abs() >= THROUGH_SPACING_DEG
}

/// The coordinates of the through roads nearest the two ends of a corridor running from
/// `from` to `to` on one axis: the one at or below each end and the one at or above it,
/// each named once — the two ends share a road where they sit between the same pair.
///
/// A through road BETWEEN the two ends carries travel at no detour at all, and one
/// outside them is a detour that pays only where the road it reaches is enough quicker to
/// earn it back — so both kinds are offered and the costing decides. Answered in a fixed
/// array, so weighing a pair's ways allocates nothing.
fn through_roads_near(from: f64, to: f64) -> [Option<f64>; 4] {
    let spacing = THROUGH_SPACING_DEG;
    let mut coordinates: [Option<f64>; 4] = [None; 4];
    let mut named = 0;
    for end in [from, to] {
        if !end.is_finite() {
            continue;
        }
        let line = end / spacing;
        for coordinate in [line.floor() * spacing, line.ceil() * spacing] {
            let already = coordinates
                .iter()
                .flatten()
                .any(|held| *held == coordinate);
            if coordinate.is_finite() && !already {
                if let Some(slot) = coordinates.get_mut(named) {
                    *slot = Some(coordinate);
                    named += 1;
                }
            }
        }
    }
    coordinates
}

#[cfg(test)]
mod tests {
    use super::super::places::great_circle_metres;
    use super::*;

    /// A car's top speed in metres per second: fast enough that a street holds it and
    /// slow enough that a through road does not.
    const CAR: f64 = 60.0 / 3.6;

    /// How closely two journeys over the same roads have to agree: the two are summed
    /// in a different order, so the last bit of the quotient can differ.
    const TOLERANCE: f64 = 1e-6;

    /// The grid puts a through road every `THROUGH_EVERY` lines and a street everywhere
    /// else, so which class a coordinate's road is follows from the grid's arithmetic.
    #[test]
    fn every_nth_road_of_the_grid_carries_the_through_network() {
        for (case, coordinate, expected) in [
            ("the origin", 0.0, RoadClass::Through),
            ("one block east of it", 0.002, RoadClass::Street),
            ("a line of the through grid", 0.05, RoadClass::Through),
            ("one west of it", 0.048, RoadClass::Street),
            ("a line of the through grid, south", -0.1, RoadClass::Through),
            ("one east of it, south", -0.098, RoadClass::Street),
            ("a town street", 46.9754, RoadClass::Street),
        ] {
            let class = class_of_index(road_index(coordinate));
            assert_eq!(
                class, expected,
                "case {case:?}: expected the road at {coordinate} to be {expected:?}, got {class:?}"
            );
        }
    }

    /// How far east one longitude lies from another is the SHORTER way round the globe,
    /// whichever side of the cut in the circle of longitude the two are written on.
    ///
    /// The rows span what the rule generalises over: a span that crosses nothing, one
    /// each way across the cut, the two spellings of the cut itself, and half a turn,
    /// where either way round is the same ground. The expectations are the spans
    /// themselves, written out rather than computed by the function under test.
    #[test]
    fn a_longitude_span_is_read_the_shorter_way_round_the_globe() {
        for (case, from, to, expected) in [
            ("a few degrees east", 10.0, 12.5, 2.5),
            ("a few degrees west", 10.0, 7.5, -2.5),
            ("east across the cut", 179.011, -179.011, 1.978),
            ("west across the cut", -179.011, 179.011, -1.978),
            ("from one spelling of the cut", 180.0, -179.5, 0.5),
            ("to the other spelling of it", -180.0, 179.5, -0.5),
            ("half a turn apart", 0.0, 180.0, -180.0),
            ("no span at all", 23.5, 23.5, 0.0),
        ] {
            let span = longitude_span(from, to);
            assert!(
                (span - expected).abs() < 1e-9,
                "case {case:?}: expected {expected}° from {from} to {to}, got {span}"
            );
        }
    }

    /// A journey across the meridian where longitude is cut travels the SHORT way round:
    /// the same ground, wherever on the circle of longitude it is written.
    ///
    /// Asserted against the same journey a whole turn away, which crosses nothing — the
    /// grid's blocks and its through roads divide a turn of longitude exactly, so the two
    /// are journeys over the same roads of the same network.
    #[test]
    fn a_journey_across_the_cut_in_longitude_is_the_short_way_round() {
        for (case, from, to) in [
            ("due east across the cut", [179.011, 10.011], [-179.011, 10.011]),
            ("across it and north", [179.011, 10.011], [-179.5, 10.511]),
            ("westward across it", [-179.011, -5.011], [179.011, -5.011]),
        ] {
            let across = travel(from, to, CAR);
            let turned = travel(
                [from[0] - FULL_TURN_DEG, from[1]],
                [to[0] - FULL_TURN_DEG, to[1]],
                CAR,
            );
            let line = great_circle_metres(from, to);
            assert!(
                (across.metres - turned.metres).abs() / across.metres.max(1.0) <= TOLERANCE
                    && (across.seconds - turned.seconds).abs() / across.seconds.max(1.0)
                        <= TOLERANCE,
                "case {case:?}: expected the same journey as the one a turn away, got \
                 {across:?} and {turned:?}"
            );
            assert!(
                across.metres < line * 1.5 + BLOCK_METRES,
                "case {case:?}: the short way round the globe is {line} m as the crow \
                 flies, so its roads cannot run {} m",
                across.metres
            );
        }
    }

    /// A route travels the ROADS, so it is never shorter than the straight line between
    /// its ends and never quicker than its roads allow — over pairs differing along the
    /// length of the journey, the way it heads and where on the globe it runs.
    #[test]
    fn a_route_is_longer_than_the_line_and_slower_than_its_roads() {
        let pairs: &[(&str, [f64; 2], [f64; 2])] = &[
            ("a few blocks", [-123.8157, 46.9754], [-123.8100, 46.9770]),
            ("a town hop", [-123.8157, 46.9754], [-123.8890, 46.9810]),
            ("due north", [8.6821, 50.1109], [8.6821, 50.5000]),
            ("due east", [8.6821, 50.1109], [9.2000, 50.1109]),
            ("a long haul", [-123.115, 49.285], [-122.339, 47.615]),
            ("across the equator", [23.5, -1.0], [24.5, 1.0]),
            ("across the antimeridian", [179.011, 10.011], [-179.011, 10.011]),
            ("the same place", [8.6821, 50.1109], [8.6821, 50.1109]),
        ];
        for (case, from, to) in pairs {
            let route = travel(*from, *to, CAR);
            let line = great_circle_metres(*from, *to);
            assert!(
                route.metres >= line - 1e-6,
                "case {case:?}: the roads cannot be shorter than the {line} m line, got {}",
                route.metres
            );
            let fastest = route.metres / (THROUGH_SPEED_KILOMETRES_PER_HOUR / 3.6);
            assert!(
                route.seconds >= fastest,
                "case {case:?}: {} m of road cannot be travelled quicker than {fastest} s, got {}",
                route.metres,
                route.seconds
            );
            assert!(
                route.seconds >= 0.0 && route.metres >= 0.0,
                "case {case:?}: both measurements are @range(min: 0), got {route:?}"
            );
        }
    }

    /// The network is the same ground in either direction: the ways weighed for a pair
    /// are the ways weighed for the pair reversed, so a matrix is symmetric.
    #[test]
    fn a_route_is_the_same_journey_in_either_direction() {
        let pairs: &[(&str, [f64; 2], [f64; 2])] = &[
            ("a town hop", [-123.8157, 46.9754], [-123.8890, 46.9810]),
            ("a long haul", [-123.115, 49.285], [-122.339, 47.615]),
            ("across a continent", [8.6821, 50.1109], [23.5, 24.5]),
        ];
        for (case, from, to) in pairs {
            let there = travel(*from, *to, CAR);
            let back = travel(*to, *from, CAR);
            for (member, forth, backward) in [
                ("metres", there.metres, back.metres),
                ("seconds", there.seconds, back.seconds),
            ] {
                let scale = forth.abs().max(backward.abs()).max(1.0);
                assert!(
                    (forth - backward).abs() / scale <= TOLERANCE,
                    "case {case:?}: expected the same {member} either way, got {forth} and \
                     {backward}"
                );
            }
        }
    }

    /// A journey that does not span the access points of a through road cannot use it,
    /// so it is paced by the streets it stays on — while the same pair of streets, far
    /// enough apart along that road, is paced by the road.
    ///
    /// The rows differ along the axis the journey is long on: a journey long east-west
    /// and short north-south uses the through roads running east-west and not the ones
    /// running north-south, which is what keeps a short hop beside a trunk road off it.
    #[test]
    fn a_journey_that_does_not_span_a_through_roads_access_points_stays_on_the_streets() {
        let street_pace = STREET_SPEED_KILOMETRES_PER_HOUR / 3.6;
        // A latitude and a longitude that are both streets of the grid, so the roads the
        // ends sit on are not themselves through roads.
        let (latitude, longitude) = (10.011, 0.011);
        for (case, from, to, paced_by_a_through_road) in [
            (
                "a few blocks east",
                [longitude, latitude],
                [longitude + 0.008, latitude],
                false,
            ),
            (
                "a few blocks north",
                [longitude, latitude],
                [longitude, latitude + 0.008],
                false,
            ),
            (
                "half a degree east",
                [longitude, latitude],
                [longitude + 0.5, latitude],
                true,
            ),
            (
                "half a degree north",
                [longitude, latitude],
                [longitude, latitude + 0.5],
                true,
            ),
        ] {
            let route = travel(from, to, CAR);
            let implied = route.metres / route.seconds;
            assert_eq!(
                implied > street_pace,
                paced_by_a_through_road,
                "case {case:?}: expected paced by a through road = \
                 {paced_by_a_through_road}, got {implied} m/s against a street's \
                 {street_pace} m/s"
            );
        }
    }

    /// A mode that cannot keep up with a road travels at its own top speed, so a slower
    /// mode takes longer over the same ground while covering the same ground.
    #[test]
    fn a_slower_mode_takes_longer_over_the_same_roads() {
        let from = [-123.115, 49.285];
        let to = [-122.339, 47.615];
        let ordered = [60.0, 50.0, 45.0, 16.0, 5.0];
        let mut previous: Option<(f64, RoadRoute)> = None;
        for kilometres_per_hour in ordered {
            let route = travel(from, to, kilometres_per_hour / 3.6);
            if let Some((faster, quicker)) = previous {
                assert!(
                    route.seconds > quicker.seconds,
                    "case {kilometres_per_hour} km/h: expected longer than {faster} km/h's {} s, got {}",
                    quicker.seconds,
                    route.seconds
                );
            }
            previous = Some((kilometres_per_hour, route));
        }
    }
}
