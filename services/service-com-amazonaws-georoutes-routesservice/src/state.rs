// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-georoutes-routesservice service.
//!
//! This module carries BOTH the per-service state struct and the deterministic routing
//! model the handlers compute their answers from. `src/lib.rs` is generated and `src/ops/`
//! takes one file per operation, so this is the one module every handler of this service
//! can share: the cost function lives here exactly once, which is why a route matrix cell,
//! a direct route and an optimized-waypoint connection for the same pair of positions
//! cannot disagree.
//!
//! That cost function is a TRAVERSAL of the road graph ([`road_graph`]): a leg travels the
//! roads the network offers between its two matched endpoints, its DISTANCE is the sum of
//! the stretches it travels along them — which is the length of the geometry the response
//! carries, and never the straight line between the endpoints, because no road of the grid
//! runs diagonally — and its DURATION is each stretch's length at the posted speed of the
//! road THAT stretch runs on, held down to the TRAVELLER's own top speed wherever the
//! traveller cannot keep up with the road. That top speed is the one the request stated for
//! the traveller in its travel-mode options where it stated one — a vehicle's maximum speed
//! or a pedestrian's walking speed — and otherwise the travel mode's own
//! ([`Traveller`], [`ComAmazonawsGeoroutesRoutesserviceState::travel_mode_speeds`]), so a
//! journey asked for under a stated speed is costed for that traveller and not for the
//! mode's default one. So the road CLASSES are part of the cost: the numbered
//! classes are the network's through-roads and are joined and left where they meet one
//! another rather than wherever a street crosses them, so a journey long enough to reach
//! one of those access points travels most of its length near their posted speed, while a
//! journey too short to reach one is confined to the local streets and comes out at their
//! pace. Which roads a leg takes is chosen by the request's own
//! routing objective — the quickest way through the graph for `FastestRoute`, the shortest
//! for `ShortestRoute` — and its alternatives are the next-best distinct ways through it.
//!
//! The network has COVERAGE where a territory of the world is mapped and nowhere else
//! ([`is_mapped_territory`]): a grid cell in the open sea materialises no road, so a
//! position there snaps to nothing and a leg whose corridor crosses it is not carried by
//! the network ([`CachedLeg::connected`]). That is the one place real geography enters
//! this model; within a mapped territory the grid below is uniform.
//!
//! The network also carries the manoeuvre data a leg's TRAVEL STEPS are derived from. A
//! road is a run of the grid with an orientation and a grid index ([`RoadSegment`]), two
//! roads of different orientations meet in a [`Junction`] with the angle between their own
//! directions ([`TravelledRoad::junction_with`]), and a leg's geometry is a sequence of
//! [`PathVertex`] each carrying the road it is on — so [`leg_runs`] cuts the leg into
//! [`LegRun`]s at the junctions where its road changes, each run with its share of the
//! leg's distance and duration and the angle it turned through. No step boundary, turn
//! angle or road name is chosen: each is read off the network.
//!
//! Nothing in here reads a clock or a random source except [`now`], so a request repeated
//! with the same inputs computes the same distances, durations and geometry.

/// The road graph a leg is traversed on, and what travelling it costs: the one place a
/// distance and a duration of this service are computed, so a route, a matrix cell and an
/// optimized-waypoint connection for the same pair cannot disagree.
pub mod road_graph;

/// Whether the caller's own identity-based IAM policies let a request perform the action it
/// asks for — the decision every operation of this service takes before it computes
/// anything. It is a fact of the CREDENTIAL the request presented rather than of the road
/// model, so it lives beside this module rather than inside it.
pub mod identity_authorization;

use std::collections::HashMap;

use std::sync::OnceLock;
use std::time::SystemTime;

use aws_smithy_types::DateTime;
use country_boundaries::{CountryBoundaries, LatLon, BOUNDARIES_ODBL_360X180};

/// The instant type this service computes its departure and arrival times with: the
/// framework's own timestamp, already a dependency of every service crate, so no handler
/// needs a second calendar implementation.
pub type Instant = DateTime;

/// A WGS 84 position in the order the model carries it: `[longitude, latitude]`.
pub type Position = [f64; 2];

/// The inclusive bounds of a WGS 84 position. Positions outside them are refused with a
/// `ValidationException`; the model's `Position` shape only pins the list length.
pub const LONGITUDE_BOUNDS: (f64, f64) = (-180.0, 180.0);
/// See [`LONGITUDE_BOUNDS`].
pub const LATITUDE_BOUNDS: (f64, f64) = (-90.0, 90.0);

/// Upper bound of the model's `DistanceMeters` / `DurationSeconds` ranges (`0..4294967295`).
pub const MAX_DISTANCE_OR_DURATION: i64 = 4_294_967_295;

/// Mean Earth radius in metres, for the haversine distance every cost in this service is
/// derived from.
const EARTH_RADIUS_M: f64 = 6_371_008.8;

/// Metres per degree of latitude (mean meridional degree), used for the local planar
/// projection that snaps a position onto a road segment.
const METRES_PER_DEGREE_LAT: f64 = 110_574.0;
/// Metres per degree of longitude at the equator; scaled by `cos(latitude)` in use.
const METRES_PER_DEGREE_LON_EQUATOR: f64 = 111_320.0;

/// Spacing of the synthetic road grid, in degrees: the roads running north-south sit this
/// far apart in longitude and the roads running east-west this far apart in latitude, each
/// at the coordinate [`road_coordinate`] puts it at. ~55 m, so any position is within ~28 m
/// of a road.
const ROAD_SPACING_DEG: f64 = 0.0005;

/// How far the carriageways of this network sit OFF the decimal coordinate grid a caller
/// writes a position on, in degrees: the road at grid index `i` runs at
/// `i * ROAD_SPACING_DEG + CARRIAGEWAY_OFFSET_DEG` rather than at the multiple of the
/// spacing itself ([`road_coordinate`]).
///
/// A carriageway lies where it was surveyed, and nothing ties that to the round decimals a
/// position is written in, so a submitted coordinate is ON a road only where it is a
/// coordinate of that road's own geometry. The offset is a whole number of the network's own
/// precision ([`POLYLINE_PRECISION`] digits), so a road sits at a coordinate the geometry
/// can carry exactly; it is not a multiple of a tenth of the spacing, so no coordinate
/// written to four or five decimals lies on a road of this network, and a position matched
/// onto one is moved onto the carriageway by the distance to it — which is what tells a
/// client whether its own position was on a road at all.
///
/// The offset is where the carriageway's grid LINE runs; the carriageway itself bows off
/// that line between the junctions that pin it down ([`CARRIAGEWAY_BOW_M`]), so a road of
/// this network runs at an angle to the meridians and parallels everywhere but at its
/// junctions.
const CARRIAGEWAY_OFFSET_DEG: f64 = 0.000_164;

/// Side, in degrees, of the grid cell materialised into
/// [`ComAmazonawsGeoroutesRoutesserviceState::road_network`] at a time. One cell carries
/// `2 * (CELL_DEG / ROAD_SPACING_DEG + 1)` segments.
const CELL_DEG: f64 = 0.002;

/// Cap on the grid cells materialised at once. Reaching it drops the materialised
/// network, which the next request regenerates from the same deterministic rule: the
/// network is a cache of a pure function of the position, so dropping it cannot change an
/// answer, and nothing holds a reference into it across a call.
const MAX_MATERIALISED_CELLS: usize = 4096;

/// The mapped territories of the world, read once from the boundary data the
/// `country-boundaries` crate embeds and shared by every request.
///
/// A road network exists where a territory is mapped and nowhere else: a position in
/// international waters lies in no territory, so the grid below materialises no road for
/// it. `None` when the data cannot be read at all, which leaves coverage unknown rather
/// than empty — see [`is_mapped_territory`].
fn mapped_territories() -> Option<&'static CountryBoundaries> {
    static TERRITORIES: OnceLock<Option<CountryBoundaries>> = OnceLock::new();
    TERRITORIES
        .get_or_init(|| CountryBoundaries::from_reader(BOUNDARIES_ODBL_360X180).ok())
        .as_ref()
}

/// Whether the road network covers `pos`: whether the GRID CELL holding it lies in a
/// mapped territory. A cell that lies in none — the open sea — materialises no road, so
/// nothing snaps to a position in it and no route travels through it.
///
/// The question is asked of the CELL, never of the bare position, so every reader of
/// coverage answers alike: a position that snaps onto a road cannot also be one a leg
/// reports leaving the network at, which is what keeps an endpoint's own `NoMatch` and a
/// pair's `NoRoute` apart.
///
/// With the boundary data unreadable the coverage of a position is UNKNOWN, and the
/// network answers for it as it does for mapped land: an emulator that could not read its
/// own data would otherwise report every position of the world as unroutable.
pub fn is_mapped_territory(pos: Position) -> bool {
    let Some(territories) = mapped_territories() else {
        return true;
    };
    let cell = cell_of(pos);
    let centre = [
        (cell.0 as f64 + 0.5) * CELL_DEG,
        (cell.1 as f64 + 0.5) * CELL_DEG,
    ];
    LatLon::new(centre[1], centre[0]).is_ok_and(|at| !territories.ids(at).is_empty())
}

/// Every 10th meridian road that carries no numbered road is a footpath: pedestrians only.
const FOOTPATH_EVERY: i64 = 10;
/// Every 100th road of either orientation is a trunk road: the network's through-road grid,
/// numbered and controlled-access, posted at [`TRUNK_SPEED_KPH`]. At the grid's ~55 m
/// spacing that puts one every ~5 km, the spacing of the highways that carry traffic across
/// a metropolitan area.
///
/// It is also the spacing of the ACCESS POINTS the numbered network is joined and left at
/// (`access_spacing_m` in [`road_graph`]): a numbered road meets another of them that far
/// apart, and nothing joins one between two of those. So a journey of a few hundred metres
/// is on the local streets throughout, and one of tens of kilometres reaches a numbered road
/// and spends most of its length on it.
const TRUNK_EVERY: i64 = 100;
/// Every 400th road of either orientation is a motorway: the network's long-haul class, the
/// fastest road around, and so what `MajorRoadLabels` reports for a route that uses one. It
/// is four times as sparse as the trunk grid — one every ~20 km, the spacing of the
/// motorways between towns — so reaching one is a detour a journey within a metropolitan
/// area does not earn back and a journey between them does.
const MOTORWAY_EVERY: i64 = 400;

/// Posted speeds of the road classes of the synthetic network, in km/h. They are what a
/// stretch of a leg is costed at ([`road_graph::Stretch`]), they rank the roads a route
/// travelled for `MajorRoadLabels`, and a travel mode held slower than the road travels at
/// its own top speed instead.
const MOTORWAY_SPEED_KPH: f64 = 110.0;
const TRUNK_SPEED_KPH: f64 = 85.0;
const STREET_SPEED_KPH: f64 = 50.0;
const FOOTPATH_SPEED_KPH: f64 = 5.0;

/// How far travel runs between the junctions it GIVES WAY at, in metres: the block of this
/// network, measured on the ground.
///
/// The grid locates its carriageways in degrees ([`ROAD_SPACING_DEG`]), and a degree of
/// longitude is a shorter distance than a degree of latitude everywhere but the equator, so
/// the lines of the grid that run north-south close up as a journey moves away from it —
/// down to a few metres apart near the poles. The junctions a traveller has to give way at
/// are a BLOCK apart on the ground instead: a run keeps its priority through crossings that
/// sit closer together than that, so one class of road carries travel at one pace whichever
/// way a run heads and wherever on the globe it runs (`GridRoad::crossings` in
/// [`road_graph`]).
const BLOCK_LENGTH_M: f64 = ROAD_SPACING_DEG * METRES_PER_DEGREE_LAT;

/// Seconds a traveller loses at ONE at-grade junction of a road of each class — the second
/// half of what travelling a road takes, beside its posted speed ([`junction_delay_of`]).
///
/// The values are parameters of this emulator's network, like the posted speeds above them,
/// and they are applied in one place ([`road_graph`]) so every operation that reports a
/// duration reports the same pace.
///
/// A motorway's crossings are grade-separated, so nothing is given up at one and a motorway
/// run is travelled at its posted speed.
const MOTORWAY_JUNCTION_DELAY_S: f64 = 0.0;
/// A trunk road is the priority road at its crossings, so it gives up a little at each.
const TRUNK_JUNCTION_DELAY_S: f64 = 1.5;
/// A local street gives way at every block, which is what makes travel across a town slower
/// than any street is posted at — the delay, not the limit, is most of what a short journey
/// takes.
const STREET_JUNCTION_DELAY_S: f64 = 6.0;

/// Metres per second in one km/h: posted speeds are held in km/h, as a road carries them,
/// and travel is costed in metres per second.
pub const KPH_TO_MPS: f64 = 1_000.0 / 3_600.0;

/// Target spacing of the samples the COVERAGE of a leg's corridor is decided on. The
/// straight line between a leg's endpoints is sampled every ~250 m (at least two samples,
/// at most [`MAX_PATH_SEGMENTS`]) and each sample is matched against the network, so a
/// corridor that leaves the mapped territory is one the network does not carry. It is also
/// the spacing the vertices of a computed area are placed at where the request asks for no
/// other.
pub const SAMPLE_SPACING_M: f64 = 250.0;
/// Upper bound on the samples per leg, so a long leg stays a bounded number of matches.
const MAX_PATH_SEGMENTS: usize = 24;

/// Most alternatives this service can compute distinct routes for, which is the upper
/// bound of the model's own `MaxAlternatives` range (`0..5`).
pub const MAX_ALTERNATIVES: i32 = 5;

/// Cap on the memo of computed routes. Reaching it clears the memo: the memo only ever
/// saves recomputation of a pure function, so dropping it cannot change an answer.
const MAX_MEMOISED_ROUTES: usize = 4096;

/// `SnapRadius`'s documented default, in metres ("Default value: 300" on
/// `SnapToRoadsRequest$SnapRadius`), applied when the request leaves it at the model's
/// `@default` of 0.
pub const DEFAULT_SNAP_RADIUS_M: i64 = 300;

/// The upper bound of `SnapToRoadsRequest$SnapRadius`'s modeled range (`0..10000`).
pub const MAX_SNAP_RADIUS_M: i64 = 10_000;

/// The documented default of `LegGeometryFormat` / `SnappedGeometryFormat`.
pub const DEFAULT_GEOMETRY_FORMAT: &str = "FlexiblePolyline";

/// The base pricing TIER a geo-routes query is charged in.
///
/// `PricingBucket` is "the pricing bucket for which the query is charged at"
/// (`CalculateRoutesResponse$PricingBucket`), `@required` and bound to the
/// `x-amz-geo-pricing-bucket` header on every response of this service. The model
/// enumerates no values, and recorded behavior is a tier token shared by the Location
/// Service APIs — the sibling places service reports the same `Core` tier
/// (`PRICING_BUCKET_CORE` in `service-com-amazonaws-geoplaces-placesservice`). So the
/// bucket names the TIER the call is charged in and never the request class: the route and
/// matrix queries are charged in this base tier.
pub const PRICING_BUCKET_CORE: &str = "Core";

/// The higher pricing TIER a geo-routes query is charged in.
///
/// The tier a query falls in is a property of the OPERATION that serves it and of the
/// FEATURES the request asked for: recorded behavior answers every isoline, every
/// road-snapping and every plain waypoint-optimization query with this tier, and the route
/// and matrix queries with [`PRICING_BUCKET_CORE`]. A query that asked for a feature set of
/// a higher tier is charged in [`PRICING_BUCKET_PREMIUM`]. The tokens are the ones recorded
/// behavior carries; the model enumerates none.
pub const PRICING_BUCKET_ADVANCED: &str = "Advanced";

/// The highest pricing TIER a geo-routes query is charged in: what a query that asked for
/// a premium-tier FEATURE of its operation is charged in, whatever tier that operation's
/// plain queries fall in.
///
/// Recorded behavior charges a waypoint-optimization query that constrains its stops in
/// this tier rather than in [`PRICING_BUCKET_ADVANCED`], which is what the plain ordering
/// query costs: the constraints are the premium feature set of that operation. The model
/// enumerates no value, so the token is the one recorded behavior carries.
pub const PRICING_BUCKET_PREMIUM: &str = "Premium";

/// Precision of the Flexible Polyline encoding: 6 decimal digits, the default of the
/// `aws-geospatial/polyline` library the model's `LegGeometryFormat` documentation points
/// at.
pub const POLYLINE_PRECISION: u32 = 6;

/// Decimal digits of a coordinate this service COMPUTES, in degrees: this API expresses a
/// `Position` to a ten-millionth of a degree — ~1 cm of ground — and reports every position
/// it derives from its own network at that precision.
///
/// It is the grid the service's own coordinates live on, so a caller that round-trips a
/// computed position back into a request gets the same place again, and a position read off
/// the network cannot be reported with the artefacts of the arithmetic that located it. A
/// coordinate the CALLER wrote is not on that grid and is not put onto it: a member that
/// echoes the request's own position carries it as received ([`echoed_position`]).
pub const POSITION_PRECISION: u32 = 7;

/// Version of the Flexible Polyline format this service emits, carried as the first value
/// of the header: the format defines `FORMAT_VERSION = 1`.
const POLYLINE_FORMAT_VERSION: u64 = 1;

/// The 64 characters of the Flexible Polyline encoding, in value order, as the format
/// specifies (URL-safe base64 order: `A`-`Z`, `a`-`z`, `0`-`9`, `-`, `_`).
const POLYLINE_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// The travel modes this service's cost function knows, i.e. the union of the travel-mode
/// enums the five operations bind (`RouteTravelMode` is the widest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TravelMode {
    Car,
    Truck,
    Pedestrian,
    Scooter,
    Transit,
    Intermodal,
}

impl TravelMode {
    /// The mode named by a model enum value, or `None` for a value no travel-mode enum in
    /// this model declares.
    pub fn from_model(value: &str) -> Option<Self> {
        match value {
            "Car" => Some(Self::Car),
            "Truck" => Some(Self::Truck),
            "Pedestrian" => Some(Self::Pedestrian),
            "Scooter" => Some(Self::Scooter),
            "Transit" => Some(Self::Transit),
            "Intermodal" => Some(Self::Intermodal),
            _ => None,
        }
    }

    /// The mode named by a value of the narrower travel-mode enums, or `None` for a value
    /// `accepted` does not list. `accepted` is the generated list of that enum's wire
    /// values (`ROUTE_MATRIX_TRAVEL_MODE_VALUES` and friends), so the set a handler takes
    /// cannot drift from the model.
    pub fn from_model_values(value: &str, accepted: &[&str]) -> Option<Self> {
        accepted
            .contains(&value)
            .then(|| Self::from_model(value))
            .flatten()
    }

    /// This mode as the model's enum value.
    pub fn as_model(self) -> &'static str {
        match self {
            Self::Car => "Car",
            Self::Truck => "Truck",
            Self::Pedestrian => "Pedestrian",
            Self::Scooter => "Scooter",
            Self::Transit => "Transit",
            Self::Intermodal => "Intermodal",
        }
    }

    /// Whether this mode travels on foot, which is what decides the leg type and which
    /// roads of the network it may use.
    pub fn is_pedestrian(self) -> bool {
        matches!(self, Self::Pedestrian)
    }
}

/// WHO is travelling, as the cost function needs to know them: the travel mode, and the
/// speed the request's own travel-mode options stated for that traveller.
///
/// A mode carries a top speed of its own
/// ([`ComAmazonawsGeoroutesRoutesserviceState::speed_mps`]), and the per-mode option block
/// of a request may state the traveller's speed instead. The two members that do are read
/// as their own documentation words them, so a stated value reaches the duration the same
/// way for every operation that declares it:
///
/// * a vehicle's `MaxSpeed` ("Maximum speed. Unit: kilometers per hour") is the MOST the
///   traveller travels at, so it holds travel down where it is the lower of the two and
///   changes nothing where the vehicle is the slower one;
/// * a pedestrian's `Speed` ("Walking speed in Kilometers per hour") is the PACE the
///   traveller walks at, so it replaces the mode's default pace in either direction.
///
/// Neither ever raises travel above the posted speed of the road being travelled: that
/// limit belongs to the road ([`road_graph`]), and this is the traveller's own side of the
/// same minimum.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Traveller {
    /// The travel mode the request selected, which decides the roads the traveller may use
    /// and the top speed it has when the request states none.
    pub mode: TravelMode,
    /// The speed the request's own option block for `mode` stated, if it stated one.
    stated: Option<StatedSpeed>,
}

/// The speed a request stated for the traveller, and which of the two documented kinds it
/// is ([`Traveller`]).
#[derive(Debug, Clone, Copy, PartialEq)]
enum StatedSpeed {
    /// `Speed`, in km/h: the pace travel is made at.
    Pace(f64),
    /// `MaxSpeed`, in km/h: the most travel is made at.
    Limit(f64),
}

impl Traveller {
    /// A traveller of `mode` whose option block states the PACE it travels at, as a
    /// pedestrian's `Speed` does, in km/h.
    pub fn at_stated_pace(mode: TravelMode, speed_kph: Option<f64>) -> Self {
        Self {
            mode,
            stated: usable_speed(speed_kph).map(StatedSpeed::Pace),
        }
    }

    /// A traveller of `mode` whose option block states the MOST it travels at, as a
    /// vehicle's `MaxSpeed` does, in km/h.
    pub fn under_stated_limit(mode: TravelMode, max_speed_kph: Option<f64>) -> Self {
        Self {
            mode,
            stated: usable_speed(max_speed_kph).map(StatedSpeed::Limit),
        }
    }

    /// The traveller's top speed in metres per second, given the top speed `mode` itself
    /// has: the stated pace where one was stated, the lower of the two where a limit was,
    /// and the mode's own where the request stated nothing.
    fn top_speed_mps(self, mode_top_speed_mps: f64) -> f64 {
        let speed = match self.stated {
            None => mode_top_speed_mps,
            Some(StatedSpeed::Pace(kph)) => kph * KPH_TO_MPS,
            Some(StatedSpeed::Limit(kph)) => mode_top_speed_mps.min(kph * KPH_TO_MPS),
        };
        speed.max(f64::MIN_POSITIVE)
    }

    /// This traveller as part of a memo key: the mode, and the speed stated for it — two
    /// requests that state different speeds are two different journeys.
    fn key_fragment(self) -> String {
        match self.stated {
            None => self.mode.as_model().to_string(),
            Some(StatedSpeed::Pace(kph)) => format!("{}@{kph}", self.mode.as_model()),
            Some(StatedSpeed::Limit(kph)) => format!("{}<={kph}", self.mode.as_model()),
        }
    }
}

/// A speed read off a request member, in km/h, where it is one travel can be made at. The
/// model pins each speed member to a positive range and the handler reading it holds the
/// value to that range ([`MAX_SPEED_BOUNDS_KPH`], [`WALKING_SPEED_BOUNDS_KPH`]), so this is
/// the belt: a value that is no speed at all leaves the traveller on the top speed of its
/// mode rather than dividing a duration by it.
fn usable_speed(speed_kph: Option<f64>) -> Option<f64> {
    speed_kph.filter(|speed| speed.is_finite() && *speed > 0.0)
}

/// The published range of a vehicle's `MaxSpeed`, in km/h: `SpeedKilometersPerHour`'s
/// `@range` as every operation's own per-mode option block declares it (min 3.6, max 252).
pub const MAX_SPEED_BOUNDS_KPH: (f64, f64) = (3.6, 252.0);

/// The published range of a pedestrian's `Speed`, in km/h (`@range` min 1.8, max 7.2).
pub const WALKING_SPEED_BOUNDS_KPH: (f64, f64) = (1.8, 7.2);

/// The member path a refusal names the speed stated in `mode`'s own option block by:
/// `TravelModeOptions.<Mode>.<member>`, the model's own spelling.
pub fn travel_mode_option_member(mode: TravelMode, member: &str) -> String {
    format!("{TRAVEL_MODE_OPTIONS_MEMBER}.{}.{member}", mode.as_model())
}

/// `RoutingObjective` / `WaypointOptimizationSequencingObjective`: the trade-off between
/// travel time and physical distance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RoutingObjective {
    FastestRoute,
    ShortestRoute,
}

impl RoutingObjective {
    /// The objective named by a model enum value, or `None` for a value
    /// `ROUTING_OBJECTIVE_VALUES` does not list.
    pub fn from_model(value: &str) -> Option<Self> {
        if !crate::ops::types::ROUTING_OBJECTIVE_VALUES.contains(&value) {
            return None;
        }
        match value {
            "FastestRoute" => Some(Self::FastestRoute),
            "ShortestRoute" => Some(Self::ShortestRoute),
            _ => None,
        }
    }
}

/// The class of a road in the synthetic network, fastest first: the network is a
/// HIERARCHY, which is what makes the speed of a journey depend on its length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadClass {
    /// The long-haul class: the fastest road of the network and the sparsest
    /// ([`MOTORWAY_EVERY`]), so reaching one is a detour only a long journey earns back.
    Motorway,
    /// The through-road grid ([`TRUNK_EVERY`]): numbered and controlled-access like a
    /// motorway, and close enough to anywhere that a journey of more than a few kilometres
    /// travels one.
    Trunk,
    /// A local road. They sit at every other index of the grid, so every position inside
    /// the network's coverage has one beside it.
    Street,
    /// A pedestrian-only lane.
    Footpath,
}

impl RoadClass {
    /// Whether this class is a numbered road: one a client puts a route number on rather
    /// than a name ([`TravelledRoad::route_number`]).
    pub fn is_numbered(self) -> bool {
        matches!(self, Self::Motorway | Self::Trunk)
    }

    /// Whether this class is a controlled-access highway, which is what
    /// `Avoid$ControlledAccessHighways` asks to stay off and what no pedestrian may travel.
    pub fn is_controlled_access(self) -> bool {
        matches!(self, Self::Motorway | Self::Trunk)
    }
}

/// Which way a run of the grid points. It is what the angle between two runs — and so the
/// manoeuvre at the junction they meet in — is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadOrientation {
    /// A road of constant longitude, running north-south.
    Meridian,
    /// A road of constant latitude, running east-west.
    Parallel,
}

impl RoadOrientation {
    /// Bearing of the run's forward direction, in degrees clockwise from north: a meridian
    /// road points north and a parallel road east.
    pub fn forward_bearing_deg(self) -> f64 {
        match self {
            Self::Meridian => 0.0,
            Self::Parallel => 90.0,
        }
    }

    /// Which coordinate of a position runs ALONG this road: latitude for a meridian road,
    /// longitude for a parallel one.
    fn axis(self) -> usize {
        match self {
            Self::Meridian => 1,
            Self::Parallel => 0,
        }
    }

    /// The orientation of the roads that CROSS a road running this way: the grid has two
    /// orientations, and two roads of the same one run parallel and never meet.
    pub fn crossing(self) -> Self {
        match self {
            Self::Meridian => Self::Parallel,
            Self::Parallel => Self::Meridian,
        }
    }
}

/// Where two roads of the network meet: the point they cross in and the angle between them.
///
/// A junction is what makes a step boundary a manoeuvre rather than a chosen point: the
/// two roads genuinely cross here, and the angle is measured from their own directions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Junction {
    /// The crossing point, `[longitude, latitude]`.
    pub position: Position,
    /// Angle between the two roads' forward directions, in degrees in `[0, 180]`.
    pub crossing_angle_deg: f64,
}

/// One segment of the synthetic road network: the run of one grid road across one
/// materialised cell, along the alignment its own survey gave it
/// ([`carriageway_polyline`]).
#[derive(Debug, Clone)]
pub struct RoadSegment {
    /// Stable identifier, derived from the road's grid index and the cell.
    pub id: String,
    /// `[longitude, latitude]` endpoints of the run, in order.
    pub polyline: Vec<Position>,
    /// Posted speed of the road, in km/h.
    pub speed_kph: f64,
    /// Name of the road, as `MajorRoadLabels` reports it.
    pub road_label: String,
    /// The travel modes allowed on the road.
    pub allows: Vec<TravelMode>,
    /// The road's class.
    pub class: RoadClass,
    /// Which way the run points.
    pub orientation: RoadOrientation,
    /// The road's grid index: which line of the grid the road runs on
    /// ([`road_coordinate`]).
    /// With [`RoadSegment::orientation`] it identifies the ROAD, which the per-cell
    /// [`RoadSegment::id`] does not — one road crosses as many cells as it spans.
    pub grid_index: i64,
}

impl RoadSegment {
    /// Whether `mode` may travel on this road.
    pub fn allows(&self, mode: TravelMode) -> bool {
        self.allows.contains(&mode)
    }

    /// This run's road, as a travel step of a leg reports it.
    pub fn travelled(&self) -> TravelledRoad {
        TravelledRoad {
            label: self.road_label.clone(),
            class: self.class,
            speed_kph: self.speed_kph,
            orientation: self.orientation,
            grid_index: self.grid_index,
        }
    }
}

/// The road a stretch of a leg travels on: what a travel step reports as its road, and
/// what the manoeuvre at its start is classified from.
#[derive(Debug, Clone, PartialEq)]
pub struct TravelledRoad {
    /// Name of the road.
    pub label: String,
    /// The road's class.
    pub class: RoadClass,
    /// Posted speed of the road, in km/h.
    pub speed_kph: f64,
    /// Which way the road runs.
    pub orientation: RoadOrientation,
    /// The road's grid index.
    pub grid_index: i64,
}

impl TravelledRoad {
    /// Whether this is the same ROAD as `other`. A road runs across every cell it spans,
    /// so its identity is its orientation and grid index rather than the per-cell segment
    /// a position snapped onto — otherwise a leg crossing a cell boundary would read as
    /// changing road where it travels straight on.
    pub fn is_same_road(&self, other: &Self) -> bool {
        self.orientation == other.orientation && self.grid_index == other.grid_index
    }

    /// Which TOPOLOGY SEGMENT of this road `position` lies on: a linear stretch of road
    /// between two junctions.
    ///
    /// The roads crossing this one sit [`ROAD_SPACING_DEG`] apart along its own axis
    /// ([`Self::junction_with`]), so its junctions cut it into the intervals of that spacing
    /// and the segment is the interval `position` falls in. Two positions report the same
    /// segment of the same road exactly when no junction of the network lies between them.
    pub fn topology_segment(&self, position: Position) -> i64 {
        road_index_at(position[self.orientation.axis()]).floor() as i64
    }

    /// The junction this road and `other` meet in: the point they cross and the angle
    /// between their forward directions. `None` for two roads of the same orientation,
    /// which run parallel and so never meet.
    ///
    /// Every road of the grid runs at the coordinate [`road_coordinate`] puts it at and
    /// spans the whole of the other axis, so a meridian road and a parallel road cross in
    /// exactly one point: the meridian's longitude and the parallel's latitude. The
    /// per-cell segments the network materialises are pieces of those roads, not their
    /// extent, so the junction is read off the roads rather than off the pieces a leg
    /// happened to snap onto.
    pub fn junction_with(&self, other: &Self) -> Option<Junction> {
        if self.orientation == other.orientation {
            return None;
        }
        let (meridian, parallel) = match self.orientation {
            RoadOrientation::Meridian => (self, other),
            RoadOrientation::Parallel => (other, self),
        };
        Some(Junction {
            position: [
                road_coordinate(RoadOrientation::Meridian, meridian.grid_index),
                road_coordinate(RoadOrientation::Parallel, parallel.grid_index),
            ],
            crossing_angle_deg: turn_between_deg(
                self.orientation.forward_bearing_deg(),
                other.orientation.forward_bearing_deg(),
            )
            .abs(),
        })
    }

    /// The route number this road is designated by, where the network designates one.
    ///
    /// A numbered road of this network — a motorway or a trunk road — is named after its
    /// number, and it is what `MajorRoadLabels` reports for a route that travels one. A
    /// street and a footpath carry a name only, so they have no number to report: `None`
    /// is "this road is unnumbered", not "the number is unknown".
    pub fn route_number(&self) -> Option<String> {
        self.class
            .is_numbered()
            .then(|| road_number(self.grid_index))
    }

    /// Bearing travel takes along this road to get from `from` to `to`, in degrees
    /// clockwise from north: the road's own forward bearing, reversed where travel runs
    /// against it.
    ///
    /// `None` where the two positions do not differ along the road's axis, which leaves the
    /// direction travel takes along it undetermined.
    pub fn travel_bearing_deg(&self, from: Position, to: Position) -> Option<f64> {
        let axis = self.orientation.axis();
        let delta = to[axis] - from[axis];
        if delta.abs() < POSITION_EPSILON {
            return None;
        }
        let forward = self.orientation.forward_bearing_deg();
        Some(if delta > 0.0 {
            forward
        } else {
            (forward + 180.0).rem_euclid(360.0)
        })
    }
}

/// The type of a route leg this service computes, as `RouteLegType` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegType {
    Vehicle,
    Pedestrian,
}

impl LegType {
    /// The leg type a travel mode produces.
    pub fn for_mode(mode: TravelMode) -> Self {
        if mode.is_pedestrian() {
            Self::Pedestrian
        } else {
            Self::Vehicle
        }
    }

    /// This leg type as the model's enum value.
    pub fn as_model(self) -> &'static str {
        match self {
            Self::Vehicle => "Vehicle",
            Self::Pedestrian => "Pedestrian",
        }
    }
}

/// One vertex of a leg's geometry: the position, and the road the leg travels there.
#[derive(Debug, Clone)]
pub struct PathVertex {
    /// `[longitude, latitude]` of the vertex.
    pub position: Position,
    /// The road the leg is on here. `None` only on a vertex the network has no road for at
    /// all — an endpoint outside every mapped territory — which is the one kind of vertex a
    /// leg's geometry carries off the network.
    pub road: Option<TravelledRoad>,
    /// Whether this vertex is itself a point snapped onto the network, as against a
    /// submitted position the network held no road for.
    pub snapped: bool,
    /// Whether this vertex is a SHAPE POINT of the road travelled — one of the crossings
    /// that road passes between the places travel joins and leaves it
    /// ([`road_shape_points`]) — rather than a place the leg itself starts, ends or changes
    /// road in. It is the shape of a road already being travelled, so it is neither another
    /// traversal of that road nor a manoeuvre.
    pub shape_point: bool,
    /// The junction the previous vertex's road and this vertex's road meet in, when the
    /// road changes here and the two roads cross.
    pub junction: Option<Junction>,
}

impl PathVertex {
    /// A vertex off the road network: an endpoint the network held no road for, so there
    /// was nothing to match it onto.
    fn off_network(position: Position) -> Self {
        Self {
            position,
            road: None,
            snapped: false,
            shape_point: false,
            junction: None,
        }
    }

    /// A vertex ON the network: a point read off `road`, which is where a leg's geometry
    /// begins, ends and changes road.
    fn matched(position: Position, road: TravelledRoad) -> Self {
        Self {
            position,
            road: Some(road),
            snapped: true,
            shape_point: false,
            junction: None,
        }
    }

    /// The vertex a leg's geometry starts or ends at for the submitted position
    /// `submitted`: the point it was MATCHED onto, which is the position the leg's place
    /// reports and the point travel actually departs from or arrives at, or `submitted`
    /// itself where the network held no road to match it onto.
    fn endpoint(submitted: Position, matched: Option<&SnappedPosition>) -> Self {
        match matched {
            Some(matched) => Self::matched(matched.position, matched.road.clone()),
            None => Self::off_network(submitted),
        }
    }
}

/// One run of a leg: the stretch travelled on a single road, which is what one travel step
/// of the leg reports.
#[derive(Debug, Clone)]
pub struct LegRun {
    /// Offset into the leg's geometry of the vertex the run starts at.
    pub geometry_offset: usize,
    /// The run's share of the leg's distance, in metres.
    pub distance_m: i64,
    /// The run's share of the leg's duration, in seconds.
    pub duration_s: i64,
    /// The road travelled, when the run runs on the network.
    pub road: Option<TravelledRoad>,
    /// Signed angle the leg turns through to enter this run, in degrees in `[-180, 180]`:
    /// positive turns right. It is the angle between the two ROADS where they meet in a
    /// junction, signed by the bearings travel takes along them, and the angle between
    /// those bearings where the two roads never cross. `None` for the first run of a leg,
    /// which turns off nothing, and for a boundary neither run gives a direction for.
    pub turn_angle_deg: Option<f64>,
    /// The junction the previous run and this one meet in, when the two roads cross.
    pub junction: Option<Junction>,
}

/// One leg of a computed route: the section from one waypoint to the next.
#[derive(Debug, Clone)]
pub struct CachedLeg {
    pub start: Position,
    pub end: Position,
    pub distance_m: i64,
    pub duration_s: i64,
    /// The leg's geometry, following the road network, each vertex with the road it is on;
    /// at least two vertices.
    pub path: Vec<PathVertex>,
    /// The runs of the leg, in travel order: the manoeuvres its travel steps report.
    pub runs: Vec<LegRun>,
    pub travel_mode: TravelMode,
    pub leg_type: LegType,
    /// Whether the network carries this leg the whole way: false when the corridor between
    /// its endpoints leaves the mapped territory the network has roads in, so the leg has
    /// no road to travel there. The distance and duration are still computed — a caller
    /// that has nowhere to report "no route" needs an answer — so the flag is what an
    /// answer with a channel for it reports on.
    pub connected: bool,
}

/// The positions of a path, in order.
pub fn path_positions(path: &[PathVertex]) -> Vec<Position> {
    path.iter().map(|vertex| vertex.position).collect()
}

/// The runs of a leg whose geometry is `path`, with each run's share of the leg's
/// `distance_m` and `duration_s`.
///
/// A new run starts wherever the road changes, so a run is a stretch of ONE road and a run
/// boundary is a junction of two. A run's distance is its share of the leg's geometry, and
/// its duration that same share of the leg's duration — the cost function is the leg's
/// distance over one speed, so a share of the distance is that share of the time. Both are
/// rounded CUMULATIVELY, so the runs of a leg sum to exactly the leg's own distance and
/// duration rather than to it plus a rounding error per run.
pub fn leg_runs(path: &[PathVertex], distance_m: i64, duration_s: i64) -> Vec<LegRun> {
    if path.is_empty() {
        return Vec::new();
    }
    let last = path.len() - 1;

    // Length of the geometry up to each vertex, which is what the share of the leg a run
    // covers is read off.
    let mut cumulative = Vec::with_capacity(path.len());
    let mut travelled = 0.0;
    cumulative.push(travelled);
    for pair in path.windows(2) {
        travelled += haversine_m(pair[0].position, pair[1].position);
        cumulative.push(travelled);
    }
    let total = cumulative[last];
    // A leg with no length at all (two coincident positions) is divided by vertex count,
    // so the shares still run from 0 to 1 and the runs still sum to the leg.
    let share = |index: usize| -> f64 {
        if total > 0.0 {
            cumulative[index] / total
        } else {
            index as f64 / last.max(1) as f64
        }
    };

    // A run starts at the leg's first vertex and wherever the road changes.
    let mut starts = vec![0_usize];
    for index in 1..path.len() {
        let changed = match (&path[index - 1].road, &path[index].road) {
            (Some(previous), Some(current)) => !previous.is_same_road(current),
            (None, None) => false,
            _ => true,
        };
        if changed {
            starts.push(index);
        }
    }

    // The bearing travel takes along each run: the road's own direction where the run has
    // an extent along it, and otherwise the direction of the hop leaving it.
    let bearing = |start: usize, road_end: usize| -> Option<f64> {
        let from = path[start].position;
        if let Some(bearing) = path[start]
            .road
            .as_ref()
            .and_then(|road| road.travel_bearing_deg(from, path[road_end].position))
        {
            return Some(bearing);
        }
        planar_bearing_deg(from, path.get(road_end + 1)?.position)
    };
    let bearings: Vec<Option<f64>> = starts
        .iter()
        .enumerate()
        .map(|(ordinal, &start)| {
            let road_end = match starts.get(ordinal + 1) {
                // The next run starts at the vertex the road changes in, so the vertices on
                // THIS run's road end one before it.
                Some(&next) => next.saturating_sub(1).max(start),
                None => last,
            };
            bearing(start, road_end)
        })
        .collect();

    starts
        .iter()
        .enumerate()
        .map(|(ordinal, &start)| {
            // The run runs to where the next one starts, so the runs of a leg tile its
            // whole geometry; the last one runs to the leg's end.
            let end = starts.get(ordinal + 1).copied().unwrap_or(last);
            let turn_angle_deg = match (
                ordinal.checked_sub(1).and_then(|previous| bearings[previous]),
                bearings[ordinal],
            ) {
                (Some(entered), Some(left)) => {
                    let travelled = turn_between_deg(entered, left);
                    // Where the road the leg leaves and the road it joins meet in a
                    // junction, the leg turns through the angle BETWEEN THOSE ROADS, and
                    // the bearings decide only which way round it turns. Only a boundary
                    // with no junction — two roads that never cross — is left with the
                    // angle between the bearings alone.
                    Some(match path[start].junction {
                        Some(junction) if travelled < 0.0 => -junction.crossing_angle_deg,
                        Some(junction) => junction.crossing_angle_deg,
                        None => travelled,
                    })
                }
                _ => None,
            };
            LegRun {
                geometry_offset: start,
                distance_m: scaled_share(share(end), distance_m) - scaled_share(share(start), distance_m),
                duration_s: scaled_share(share(end), duration_s) - scaled_share(share(start), duration_s),
                road: path[start].road.clone(),
                turn_angle_deg,
                junction: path[start].junction,
            }
        })
        .collect()
}

/// `share` of `total`, rounded: the cumulative value a run's distance or duration is the
/// difference of.
fn scaled_share(share: f64, total: i64) -> i64 {
    clamp_cost(share.clamp(0.0, 1.0) * total as f64)
}

/// A computed route: its legs plus the totals and road labels derived from them.
#[derive(Debug, Clone)]
pub struct CachedRoute {
    pub legs: Vec<CachedLeg>,
    pub distance_m: i64,
    pub duration_s: i64,
    /// The fastest roads the route travels on, at most two (the length `MajorRoadLabels`
    /// allows). The ROAD is carried rather than its name alone, so a caller can label it
    /// by its route number where the network numbers it.
    pub major_roads: Vec<TravelledRoad>,
    /// Whether the route travels on a controlled-access highway (a motorway of the
    /// network), which is what an `Avoid.ControlledAccessHighways` request is answered
    /// against.
    pub uses_controlled_access_highway: bool,
    /// Whether EVERY leg of the route is carried by the network ([`CachedLeg::connected`]).
    pub connected: bool,
}

/// A position snapped onto the road network.
#[derive(Debug, Clone)]
pub struct SnappedPosition {
    /// The point on the road nearest the submitted position, at the coordinate precision
    /// this API expresses a position in ([`at_api_precision`]).
    ///
    /// It is a point of the CARRIAGEWAY ([`carriageway_polyline`]), which runs at an angle to
    /// the meridians and parallels between the junctions that pin it down, so it generally
    /// differs from the submitted position in both coordinates: the projection moves the
    /// position along the road as well as across onto it.
    pub position: Position,
    /// Distance from the submitted position to [`SnappedPosition::position`], in metres:
    /// the residual of the match. A position on the road was observed where the road is,
    /// one far from every road was not.
    pub offset_m: f64,
    /// Distance from the submitted position to the nearest OTHER road the travel mode may
    /// use, in metres — the runner-up this match was chosen over. `None` where the network
    /// offered no second road at all, which leaves the choice unambiguous.
    ///
    /// It is the second half of what makes a match a good one or a poor one: a residual
    /// says how well the chosen road explains the observation, and this says how much
    /// better it explains it than the next road does. A point 7 m from one road and 70 m
    /// from any other can only have been on the first; the same point with a second road
    /// 8 m away could have been on either.
    pub runner_up_m: Option<f64>,
    /// The road snapped to.
    pub road: TravelledRoad,
}

/// Per-service state for com-amazonaws-georoutes-routesservice. A handler reaches it through [`service_state`].
///
/// It is the whole routing model: the road network every geometry and snap is computed
/// against, the per-mode top speeds the traversal costs a stretch of road at, the pricing
/// bucket the responses report, and a memo of the routes already computed.
#[derive(Debug)]
pub struct ComAmazonawsGeoroutesRoutesserviceState {
    /// Segments of the synthetic road network materialised so far. Grown on demand, one
    /// grid cell at a time, from a deterministic rule — so the same position always sees
    /// the same roads however many requests came before.
    pub road_network: Vec<RoadSegment>,
    /// Indices into [`Self::road_network`] by grid cell, so a snap searches one cell.
    road_cells: HashMap<(i64, i64), Vec<usize>>,
    /// Top travel speed per mode, in metres per second: what the mode itself can do, which
    /// holds travel below the posted speed of the road wherever the mode is the slower of
    /// the two ([`road_graph`]). It is held here so CalculateRoutes, CalculateRouteMatrix,
    /// OptimizeWaypoints and CalculateIsolines cost a stretch of road identically.
    pub travel_mode_speeds: HashMap<TravelMode, f64>,
    /// The value returned in the `x-amz-geo-pricing-bucket` header, by the operation that
    /// answers the request: the tier is per-operation, so it is held per-operation and
    /// read through [`Self::pricing_bucket`].
    pub pricing_buckets: HashMap<&'static str, String>,
    /// Memo of computed routes, keyed by [`route_key`].
    pub calculated_routes: HashMap<String, CachedRoute>,
}

impl Default for ComAmazonawsGeoroutesRoutesserviceState {
    fn default() -> Self {
        // Metres per second: the top speed of each mode itself. A car keeps up with any
        // road of this network (110 km/h), a truck is held to 90 km/h and a transit
        // vehicle to 80, a scooter and an intermodal journey to 45, and a pedestrian walks
        // at 5 km/h. They are the parameters of this emulator's model, held here so every
        // handler costs a stretch of road identically.
        let travel_mode_speeds = HashMap::from([
            (TravelMode::Car, MOTORWAY_SPEED_KPH * KPH_TO_MPS),
            (TravelMode::Truck, 90.0 * KPH_TO_MPS),
            (TravelMode::Scooter, 45.0 * KPH_TO_MPS),
            (TravelMode::Pedestrian, FOOTPATH_SPEED_KPH * KPH_TO_MPS),
            (TravelMode::Transit, 80.0 * KPH_TO_MPS),
            (TravelMode::Intermodal, 45.0 * KPH_TO_MPS),
        ]);
        Self {
            road_network: Vec::new(),
            road_cells: HashMap::new(),
            travel_mode_speeds,
            pricing_buckets: HashMap::from([
                ("CalculateIsolines", PRICING_BUCKET_ADVANCED.to_string()),
                ("CalculateRouteMatrix", PRICING_BUCKET_CORE.to_string()),
                ("CalculateRoutes", PRICING_BUCKET_CORE.to_string()),
                ("OptimizeWaypoints", PRICING_BUCKET_ADVANCED.to_string()),
                ("SnapToRoads", PRICING_BUCKET_ADVANCED.to_string()),
            ]),
            calculated_routes: HashMap::new(),
        }
    }
}

impl ComAmazonawsGeoroutesRoutesserviceState {
    /// The pricing tier the queries `operation` serves are charged in, as its response
    /// reports it in `PricingBucket`. An operation no tier is held for is charged in the
    /// base tier rather than left without the `@required` member.
    pub fn pricing_bucket(&self, operation: &str) -> String {
        self.pricing_buckets
            .get(operation)
            .cloned()
            .unwrap_or_else(|| PRICING_BUCKET_CORE.to_string())
    }

    /// The tier a query of `operation` is charged in when the request asked for a premium
    /// FEATURE SET, and the operation's own tier ([`Self::pricing_bucket`]) when it did not.
    ///
    /// The bucket "for which the query is charged at" is a property of the query and not of
    /// its result, so it is decided from the REQUEST: a feature of the premium tier is
    /// charged there whether the answer it produced reports a usable one or not. The premium
    /// tier is the service's one top tier ([`PRICING_BUCKET_PREMIUM`]) and not a per-operation
    /// token, so `operation` decides only the base tier a query asking for no premium feature
    /// falls back to; which features are premium is each operation's own question, answered
    /// by its handler.
    pub fn pricing_bucket_of_features(&self, operation: &str, premium_features: bool) -> String {
        if premium_features {
            return PRICING_BUCKET_PREMIUM.to_string();
        }
        self.pricing_bucket(operation)
    }

    /// Top travel speed of `mode`, in metres per second: the fastest it goes on any road.
    pub fn speed_mps(&self, mode: TravelMode) -> f64 {
        self.travel_mode_speeds
            .get(&mode)
            .copied()
            .unwrap_or(FOOTPATH_SPEED_KPH * KPH_TO_MPS)
            .max(f64::MIN_POSITIVE)
    }

    /// Top travel speed of `traveller`, in metres per second: the speed its request stated
    /// for it, held against the top speed of its mode ([`Traveller`]). It is the one place
    /// a traveller's own speed is resolved, so every operation that declares a speed member
    /// costs a stretch of road for the same traveller identically.
    pub fn travel_speed_mps(&self, traveller: Traveller) -> f64 {
        traveller.top_speed_mps(self.speed_mps(traveller.mode))
    }

    /// Materialise the grid cell holding `pos`, if it is not materialised yet.
    ///
    /// A cell outside every mapped territory carries NO road: the network covers mapped
    /// land, so the open sea holds nothing to snap to or travel on.
    fn materialise_cell(&mut self, pos: Position) {
        let cell = cell_of(pos);
        if self.road_cells.contains_key(&cell) {
            return;
        }
        if self.road_cells.len() >= MAX_MATERIALISED_CELLS {
            self.road_network.clear();
            self.road_cells.clear();
        }
        let (lon_min, lat_min) = (cell.0 as f64 * CELL_DEG, cell.1 as f64 * CELL_DEG);
        let (lon_max, lat_max) = (lon_min + CELL_DEG, lat_min + CELL_DEG);
        if !is_mapped_territory(pos) {
            self.road_cells.insert(cell, Vec::new());
            return;
        }
        let mut indices = Vec::new();

        // Meridian roads: constant longitude, spanning the cell north to south.
        let first = road_index_at(lon_min).floor() as i64;
        let last = road_index_at(lon_max).ceil() as i64;
        for i in first..=last {
            let road = road_at(RoadOrientation::Meridian, i);
            indices.push(self.road_network.len());
            self.road_network.push(RoadSegment {
                id: format!("m{i}@{},{}", cell.0, cell.1),
                polyline: carriageway_polyline(RoadOrientation::Meridian, i, lat_min, lat_max),
                speed_kph: road.speed_kph,
                road_label: road.label,
                allows: allows_of(road.class),
                class: road.class,
                orientation: RoadOrientation::Meridian,
                grid_index: i,
            });
        }

        // Parallel roads: constant latitude, spanning the cell west to east.
        let first = road_index_at(lat_min).floor() as i64;
        let last = road_index_at(lat_max).ceil() as i64;
        for j in first..=last {
            let road = road_at(RoadOrientation::Parallel, j);
            indices.push(self.road_network.len());
            self.road_network.push(RoadSegment {
                id: format!("p{j}@{},{}", cell.0, cell.1),
                polyline: carriageway_polyline(RoadOrientation::Parallel, j, lon_min, lon_max),
                speed_kph: road.speed_kph,
                road_label: road.label,
                allows: allows_of(road.class),
                class: road.class,
                orientation: RoadOrientation::Parallel,
                grid_index: j,
            });
        }

        self.road_cells.insert(cell, indices);
    }

    /// Snap `pos` onto the nearest road of the network that `mode` may travel on, with the
    /// nearest OTHER road the match was chosen over beside it.
    ///
    /// The match is the projection of `pos` onto the nearest CARRIAGEWAY
    /// ([`carriageway_polyline`]) and not onto that road's bare grid line, so it is a point
    /// of the road: both of its coordinates are read off the network rather than one of them
    /// being the submitted coordinate re-emitted.
    ///
    /// `None` where the network holds no road `mode` may use near `pos`: the position lies
    /// outside every mapped territory, so there is no road network there at all. A caller
    /// still has to answer for it rather than inventing a position.
    pub fn snap(&mut self, pos: Position, mode: TravelMode) -> Option<SnappedPosition> {
        self.materialise_cell(pos);
        let cell = cell_of(pos);
        let candidates = self.road_cells.get(&cell)?;
        // Every road of the cell `mode` may travel, as the distance from `pos` to it: the
        // nearest is the match and the nearest of the rest is what the match was chosen
        // over. A cell carries a bounded number of roads ([`CELL_DEG`]), so weighing them
        // all is bounded work.
        let mut best: Option<(Position, f64, TravelledRoad)> = None;
        for &index in candidates {
            let Some(segment) = self.road_network.get(index) else {
                continue;
            };
            if !segment.allows(mode) {
                continue;
            }
            let (position, offset_m) = nearest_point_on_polyline(pos, &segment.polyline);
            if best.as_ref().is_none_or(|(_, nearest, _)| offset_m < *nearest) {
                best = Some((position, offset_m, segment.travelled()));
            }
        }
        let (position, offset_m, road) = best?;
        let mut runner_up_m: Option<f64> = None;
        for &index in candidates {
            let Some(segment) = self.road_network.get(index) else {
                continue;
            };
            // A road runs across every cell it spans, so the road is identified by its
            // place in the grid and not by the per-cell segment weighed here.
            if !segment.allows(mode) || segment.travelled().is_same_road(&road) {
                continue;
            }
            let (_, other_m) = nearest_point_on_polyline(pos, &segment.polyline);
            if runner_up_m.is_none_or(|nearest| other_m < nearest) {
                runner_up_m = Some(other_m);
            }
        }
        Some(SnappedPosition {
            // The point is read off the network, so it is carried at the precision
            // this API expresses a position in rather than with the artefacts of
            // the projection that located it. That precision is the API's own and
            // not the coarser one the polyline FORMAT encodes a vertex at: a
            // matched point is reported in a `Position` member, which carries every
            // digit of it ([`at_api_precision`]).
            position: at_api_precision(position),
            offset_m,
            runner_up_m,
            road,
        })
    }

    /// The route from `positions[0]` through every following position, costed by this
    /// service's one cost function.
    ///
    /// `variant` 0 is the direct route; 1, 2, … are the alternatives, each bowing further
    /// off the direct path. The answer is memoised in [`Self::calculated_routes`], so the
    /// same request twice — and a matrix cell beside the direct route for that pair —
    /// return the very same numbers.
    pub fn compute_route(
        &mut self,
        positions: &[Position],
        traveller: Traveller,
        objective: RoutingObjective,
        variant: u32,
    ) -> CachedRoute {
        let key = route_key(positions, traveller, objective, variant);
        if let Some(hit) = self.calculated_routes.get(&key) {
            return hit.clone();
        }

        let mut legs: Vec<CachedLeg> = Vec::new();
        // (road, times traversed), in first-seen order.
        let mut roads: Vec<(TravelledRoad, usize)> = Vec::new();
        let mut uses_controlled_access_highway = false;

        for pair in positions.windows(2) {
            let leg = self.leg_between(pair[0], pair[1], traveller, objective, variant);
            // The roads the route travelled, counted per stretch travelled on one: an
            // endpoint that inherited the road of its neighbour is the same travel on that
            // road, not a second traversal of it, and no more is a shape point of the road
            // the stretch runs along.
            for road in leg
                .path
                .iter()
                .filter(|vertex| vertex.snapped && !vertex.shape_point)
                .filter_map(|vertex| vertex.road.as_ref())
            {
                uses_controlled_access_highway |= road.class.is_controlled_access();
                match roads.iter_mut().find(|(seen, _)| seen.label == road.label) {
                    Some(entry) => entry.1 += 1,
                    None => roads.push((road.clone(), 1)),
                }
            }
            legs.push(leg);
        }

        // `MajorRoadLabels` is what "differentiates the current route from the
        // alternatives": the fastest roads the route actually travels on, most-travelled
        // first among equals. The model allows at most two.
        roads.sort_by(|a, b| {
            b.0.speed_kph
                .total_cmp(&a.0.speed_kph)
                .then(b.1.cmp(&a.1))
                .then_with(|| a.0.label.cmp(&b.0.label))
        });
        let major_roads = roads.into_iter().take(2).map(|(road, _)| road).collect();

        let route = CachedRoute {
            distance_m: clamp_cost(legs.iter().map(|leg| leg.distance_m as f64).sum()),
            duration_s: clamp_cost(legs.iter().map(|leg| leg.duration_s as f64).sum()),
            connected: legs.iter().all(|leg| leg.connected),
            legs,
            major_roads,
            uses_controlled_access_highway,
        };

        if self.calculated_routes.len() >= MAX_MEMOISED_ROUTES {
            self.calculated_routes.clear();
        }
        self.calculated_routes.insert(key, route.clone());
        route
    }

    /// One leg of a route: the roads it travels between two positions, what travelling them
    /// covers and takes, and whether the network carries it the whole way.
    ///
    /// Both endpoints are matched onto the network ([`Self::snap`]) and the roads between
    /// them are chosen by the objective's own cost ([`road_graph::traverse`]).
    ///
    /// The leg's geometry BEGINS at the point its origin was matched onto and ENDS at the
    /// point its destination was matched onto, with the stretches travelled along the roads
    /// between them: those two points are where travel departs from and arrives at, and
    /// they are the very positions the leg's places report, so the line a caller draws ends
    /// exactly at the markers it draws beside it. A submitted coordinate is not a point of
    /// the network — nothing travels the hop from it to the road it was matched onto — so it
    /// is reported only as the place's own echo of the request and never as a vertex of the
    /// travelled line. Hence the leg's DISTANCE is the length of the geometry the response
    /// carries, and its DURATION the sum of what travelling each stretch takes at the speed
    /// of the road that stretch runs on. Where the road changes, the two roads' own junction
    /// is recorded on the vertex: that is the manoeuvre boundary the leg's travel steps are
    /// cut at.
    ///
    /// A position the network holds no road near has nothing to travel on and nothing to be
    /// matched onto, so a leg with one is reported as the straight line between the points
    /// its places report — that position itself at the end that went unmatched — and is NOT
    /// carried by the network.
    fn leg_between(
        &mut self,
        from: Position,
        to: Position,
        traveller: Traveller,
        objective: RoutingObjective,
        variant: u32,
    ) -> CachedLeg {
        let mode = traveller.mode;
        // The traveller's own top speed, which is the speed its request stated for it where
        // it stated one ([`Traveller`]): what holds travel below the posted speed of a road
        // wherever the traveller is the slower of the two.
        let top_speed_mps = self.travel_speed_mps(traveller);
        let leg = |path: Vec<PathVertex>, distance_m: i64, duration_s: i64, connected: bool| CachedLeg {
            start: from,
            end: to,
            distance_m,
            duration_s,
            runs: leg_runs(&path, distance_m, duration_s),
            path,
            travel_mode: mode,
            leg_type: LegType::for_mode(mode),
            connected,
        };
        // A leg between two positions that are the same place has nothing to travel: it
        // costs zero and its geometry is the place it starts and ends at, held twice so the
        // leg is still a line, rather than a wander onto the road network and back.
        if positions_equal(from, to) {
            let here = PathVertex::endpoint(from, self.snap(from, mode).as_ref());
            return leg(vec![here.clone(), here], 0, 0, is_mapped_territory(from));
        }
        let carried = self.corridor_is_carried(from, to, mode);
        let (matched_from, matched_to) = (self.snap(from, mode), self.snap(to, mode));
        let (Some(start), Some(end)) = (matched_from.clone(), matched_to.clone()) else {
            // No road of the network is near one of the endpoints, so there is no path
            // through the graph to travel: the straight line between the two points the
            // places report is what there is to report, and nothing of this network carries
            // it.
            let path = vec![
                PathVertex::endpoint(from, matched_from.as_ref()),
                PathVertex::endpoint(to, matched_to.as_ref()),
            ];
            let distance_m = clamp_cost(polyline_length_m(&path_positions(&path)));
            let duration_s = clamp_cost(distance_m as f64 / top_speed_mps);
            return leg(path, distance_m, duration_s, false);
        };

        let stretches = road_graph::traverse(&start, &end, mode, objective, top_speed_mps, variant);
        let mut path = Vec::with_capacity(stretches.len() + 3);
        path.push(PathVertex::matched(start.position, start.road.clone()));
        let mut previous: Option<TravelledRoad> = None;
        for stretch in &stretches {
            // A run boundary is a junction of two roads: where the road changes, the two
            // roads' own crossing is the point they meet in and the angle between them is
            // what the manoeuvre there is read from.
            let junction = previous
                .as_ref()
                .filter(|previous| !previous.is_same_road(&stretch.road))
                .and_then(|previous| previous.junction_with(&stretch.road));
            previous = Some(stretch.road.clone());
            push_vertex(
                &mut path,
                PathVertex {
                    position: stretch.from,
                    road: Some(stretch.road.clone()),
                    snapped: true,
                    shape_point: false,
                    junction,
                },
            );
            // The stretch travels ALONG this road, so the geometry follows the road through
            // the crossings it passes rather than cutting from the place travel joined the
            // road to the place it leaves it ([`road_shape_points`]).
            for position in road_shape_points(stretch.road.orientation, stretch.from, stretch.to) {
                push_vertex(
                    &mut path,
                    PathVertex {
                        position,
                        road: Some(stretch.road.clone()),
                        snapped: true,
                        shape_point: true,
                        junction: None,
                    },
                );
            }
        }
        if let Some(last) = stretches.last() {
            push_vertex(
                &mut path,
                PathVertex {
                    position: last.to,
                    road: Some(last.road.clone()),
                    snapped: true,
                    shape_point: false,
                    junction: None,
                },
            );
        }
        let arrival = PathVertex::matched(end.position, end.road.clone());
        push_vertex(&mut path, arrival.clone());
        if path.len() < 2 {
            path.push(arrival);
        }

        // The distance IS the length of the geometry this leg reports, so a client that
        // measures the returned line gets the number beside it.
        let distance_m = clamp_cost(polyline_length_m(&path_positions(&path)));
        let travelled: f64 = stretches.iter().map(|stretch| stretch.length_m).sum();
        let seconds: f64 = stretches.iter().map(|stretch| stretch.seconds).sum();
        let pace = if travelled > 0.0 && seconds > 0.0 {
            travelled / seconds
        } else {
            top_speed_mps
        };
        // The geometry follows the carriageway's own bends between the junctions the
        // stretches are measured straight between, so it is a little longer than they are;
        // that difference is travel on the roads travelled, covered at the pace of the path
        // itself.
        let duration_s = clamp_cost(seconds + (distance_m as f64 - travelled).max(0.0) / pace);
        leg(path, distance_m, duration_s, carried)
    }

    /// Whether the network carries travel between `from` and `to`: whether every sample of
    /// the corridor between them is inside the mapped territory the network has roads in.
    ///
    /// The corridor is sampled every [`SAMPLE_SPACING_M`], at most [`MAX_PATH_SEGMENTS`]
    /// times, and a sample the network holds no road near is a gap no road of this model
    /// bridges — an island, the open sea — so the pair is not connected by road at all.
    fn corridor_is_carried(&mut self, from: Position, to: Position, mode: TravelMode) -> bool {
        if !is_mapped_territory(from) || !is_mapped_territory(to) {
            return false;
        }
        let steps = ((haversine_m(from, to) / SAMPLE_SPACING_M).ceil() as usize).clamp(2, MAX_PATH_SEGMENTS);
        (1..steps).all(|step| {
            let sample = interpolate(from, to, step as f64 / steps as f64);
            self.snap(sample, mode).is_some()
        })
    }
}

/// Add `vertex` to a leg's geometry, unless it is the place the geometry already ends in.
///
/// Two roads of a path can cross in the very point one of them was joined in, and a
/// submitted endpoint can lie exactly on the road it matched onto. Neither is travel, so
/// neither adds a vertex — but the road the traveller LEAVES that place on is the one the
/// step from it reports, so it replaces the road recorded there.
fn push_vertex(path: &mut Vec<PathVertex>, vertex: PathVertex) {
    match path.last_mut() {
        Some(last) if positions_equal(last.position, vertex.position) => {
            if vertex.road.is_some() {
                last.road = vertex.road;
                last.snapped |= vertex.snapped;
                // A place the leg joins or leaves a road is that place however the shape of
                // the road travelled into it put a vertex there first.
                last.shape_point &= vertex.shape_point;
                last.junction = last.junction.or(vertex.junction);
            }
        }
        _ => path.push(vertex),
    }
}

/// What a traveller of `mode` gives up at one at-grade junction of a road of `class`, in
/// seconds.
///
/// A road does not carry travel at its posted speed from end to end: other roads of the
/// network cross it, and a vehicle gives way at those of them it is not grade-separated
/// from — at most one per [`BLOCK_LENGTH_M`] of travel. So the pace a journey makes is a
/// property of the CLASS of road it runs on and not of its speed limit alone — see
/// [`MOTORWAY_JUNCTION_DELAY_S`], [`TRUNK_JUNCTION_DELAY_S`] and
/// [`STREET_JUNCTION_DELAY_S`].
///
/// A journey ON FOOT gives up nothing at any of them: a walker crosses a road of this
/// network when the traffic on it allows rather than queueing for its turn, so what paces a
/// walk is the walking itself.
fn junction_delay_of(class: RoadClass, mode: TravelMode) -> f64 {
    if mode == TravelMode::Pedestrian {
        return 0.0;
    }
    match class {
        RoadClass::Motorway => MOTORWAY_JUNCTION_DELAY_S,
        RoadClass::Trunk => TRUNK_JUNCTION_DELAY_S,
        RoadClass::Street => STREET_JUNCTION_DELAY_S,
        // A footpath has no junction with the carriageway a vehicle travels, and no
        // vehicle of this network may use one.
        RoadClass::Footpath => 0.0,
    }
}

/// Posted speed of a road class, in km/h.
fn speed_of(class: RoadClass) -> f64 {
    match class {
        RoadClass::Motorway => MOTORWAY_SPEED_KPH,
        RoadClass::Trunk => TRUNK_SPEED_KPH,
        RoadClass::Street => STREET_SPEED_KPH,
        RoadClass::Footpath => FOOTPATH_SPEED_KPH,
    }
}

/// How many grid roads apart the roads of `class` sit: the spacing of the hierarchy's
/// classes, and so what decides how far a leg detours to reach one. A street sits at every
/// index the faster classes leave over, so its spacing is one road.
fn spacing_of(class: RoadClass) -> i64 {
    match class {
        RoadClass::Motorway => MOTORWAY_EVERY,
        RoadClass::Trunk => TRUNK_EVERY,
        RoadClass::Footpath => FOOTPATH_EVERY,
        RoadClass::Street => 1,
    }
}

/// The class of the road of the grid at `index` running `orientation`.
///
/// The faster the class, the sparser it is: a motorway every [`MOTORWAY_EVERY`] roads, a
/// trunk road every [`TRUNK_EVERY`], a pedestrian-only footpath on every
/// [`FOOTPATH_EVERY`]th meridian the numbered classes leave over, and a local street
/// everywhere else. The rule is a pure function of the index, so the class of a road is
/// the same for every reader of the network and nothing has to be materialised to ask.
pub fn class_of(orientation: RoadOrientation, index: i64) -> RoadClass {
    if index.rem_euclid(MOTORWAY_EVERY) == 0 {
        RoadClass::Motorway
    } else if index.rem_euclid(TRUNK_EVERY) == 0 {
        RoadClass::Trunk
    } else if orientation == RoadOrientation::Meridian && index.rem_euclid(FOOTPATH_EVERY) == 0 {
        RoadClass::Footpath
    } else {
        RoadClass::Street
    }
}

/// The road of the grid at `index` running `orientation`, as a leg reports the road it
/// travels. It is the one place a road's class, posted speed and name are derived from its
/// place in the grid, so the network a traversal reads and the segments it materialises
/// cannot describe one road two ways.
pub fn road_at(orientation: RoadOrientation, index: i64) -> TravelledRoad {
    let class = class_of(orientation, index);
    TravelledRoad {
        label: label_of(class, orientation == RoadOrientation::Meridian, index),
        class,
        speed_kph: speed_of(class),
        orientation,
        grid_index: index,
    }
}

/// The modes a road class carries. A controlled-access road — a motorway or a trunk road —
/// carries no pedestrian; a footpath carries nothing else.
fn allows_of(class: RoadClass) -> Vec<TravelMode> {
    match class {
        RoadClass::Motorway | RoadClass::Trunk => vec![
            TravelMode::Car,
            TravelMode::Truck,
            TravelMode::Scooter,
            TravelMode::Transit,
            TravelMode::Intermodal,
        ],
        RoadClass::Street => vec![
            TravelMode::Car,
            TravelMode::Truck,
            TravelMode::Scooter,
            TravelMode::Pedestrian,
            TravelMode::Transit,
            TravelMode::Intermodal,
        ],
        RoadClass::Footpath => vec![TravelMode::Pedestrian],
    }
}

/// The route number designating a numbered road of the network at grid index `index`: the
/// network numbers its motorways and its trunk roads, which is what
/// [`TravelledRoad::route_number`] reports and what [`label_of`] names such a road after.
///
/// A designation is what a client puts on a highway shield, so it is built the way a road
/// designation is: a prefix, the road's own number, and the hemisphere letter that tells
/// the two roads of one number apart. The grid index it is derived from is an internal
/// coordinate of this network — its SIGN says which side of the origin the road is on and
/// its multiple of [`TRUNK_EVERY`] counts the numbered roads from there — so neither the
/// sign nor the spacing reaches the designation. Every numbered road sits at a multiple of
/// [`TRUNK_EVERY`], so one numbering serves both classes and no two roads share a number.
fn road_number(index: i64) -> String {
    format!(
        "M{}{}",
        (index / TRUNK_EVERY).unsigned_abs(),
        hemisphere(false, index)
    )
}

/// The name of the road at grid index `index`.
///
/// Like [`road_number`], a name carries the road's number and the side of the origin it
/// runs on, never the signed grid index itself: a negative numeral is an artefact of this
/// network's coordinates and not something a client could render or match a road by.
fn label_of(class: RoadClass, meridian: bool, index: i64) -> String {
    let number = index.unsigned_abs();
    let side = hemisphere(meridian, index);
    match (class, meridian) {
        (RoadClass::Motorway, _) => format!("Motorway {}", road_number(index)),
        (RoadClass::Trunk, _) => format!("Highway {}", road_number(index)),
        (RoadClass::Footpath, _) => format!("Footpath F{number}{side}"),
        (RoadClass::Street, true) => format!("Meridian Street {number}{side}"),
        (RoadClass::Street, false) => format!("Parallel Avenue {number}{side}"),
    }
}

/// Which side of the prime meridian a meridian road runs on, or which side of the equator
/// a parallel road runs on: the letter a road designation carries instead of the sign of
/// its grid index.
fn hemisphere(meridian: bool, index: i64) -> &'static str {
    match (meridian, index < 0) {
        (true, true) => "W",
        (true, false) => "E",
        (false, true) => "S",
        (false, false) => "N",
    }
}

/// The coordinate the GRID LINE of the road of `orientation` at grid index `index` runs at,
/// in degrees: its longitude where it runs north-south, its latitude where it runs
/// east-west.
///
/// It is the grid index's multiple of [`ROAD_SPACING_DEG`] plus [`CARRIAGEWAY_OFFSET_DEG`],
/// so the carriageway does not coincide with the decimal grid a caller writes a coordinate
/// on: this is the one place the network says where a road's line IS, so the junction two
/// roads meet in and the geometry of travel along one report the same carriageway. The
/// carriageway itself is pinned to this line at every junction and bows off it in between
/// ([`carriageway_at`]), so a position MATCHED onto the road lands on the line only where a
/// junction holds it there. A road at the edge of the WGS 84 domain is held inside it,
/// because no position of this API lies outside it.
pub fn road_coordinate(orientation: RoadOrientation, index: i64) -> f64 {
    let bounds = match orientation {
        RoadOrientation::Meridian => LONGITUDE_BOUNDS,
        RoadOrientation::Parallel => LATITUDE_BOUNDS,
    };
    road_line_at(index as f64).clamp(bounds.0, bounds.1)
}

/// Where the grid's `index`th line runs, in degrees, for a possibly fractional index: the
/// arithmetic behind [`road_coordinate`], used where a run of consecutive roads is walked.
fn road_line_at(index: f64) -> f64 {
    index * ROAD_SPACING_DEG + CARRIAGEWAY_OFFSET_DEG
}

/// How far the carriageway of a road of this network BOWS off its own grid line, in metres,
/// between two of the junctions that pin it down.
///
/// A carriageway is a surveyed curve and not the chord between the crossings along it: it
/// leaves one junction, bends away from the line its grid index names and comes back to the
/// next junction. The bend is a lane's width at its widest — far inside the ~55 m between
/// neighbouring roads, so it never carries a position onto another road, and far outside the
/// centimetre this API expresses a position to ([`POSITION_PRECISION`]), so it is the
/// difference between a position matched onto a ROAD and one moved onto a line of the grid's
/// own arithmetic.
///
/// It is also why a matched position differs from the submitted one in BOTH coordinates: a
/// stretch of carriageway between two junctions runs at an angle to the meridians and
/// parallels, so projecting a position onto it moves the position ALONG the road as well as
/// across onto it. A grid line alone would move it across only, leaving the other coordinate
/// the submitted one and the moved one on a lattice of the grid's own spacing — which is the
/// position the caller sent and the grid's arithmetic, not a point of a road.
const CARRIAGEWAY_BOW_M: f64 = 1.5;

/// Vertices the network holds a carriageway's alignment by per BLOCK of it: the road is the
/// line through them, so this is the resolution its own curve is expressed at — the junction
/// at each end of the block, the widest point of the bend either side of the block's middle,
/// and the middle itself, ~14 m apart on the ground.
const CARRIAGEWAY_VERTICES_PER_BLOCK: i64 = 4;

/// How far the carriageway of the road of `orientation` at grid `index` has bowed off its
/// grid line, in degrees ACROSS the road, at the point of it `along` grid lines along.
///
/// The bend is nothing at every junction — an integer `along`, where a crossing road pins
/// the carriageway onto its grid line — and widest between two of them, and which way it
/// bends is this road's own ([`carriageway_swing`]). So two roads meet exactly where
/// [`TravelledRoad::junction_with`] puts them, and the stretch between two junctions runs at
/// an angle to the grid.
fn carriageway_bow_deg(orientation: RoadOrientation, index: i64, along: f64) -> f64 {
    let latitude = match orientation {
        // The bow of a road running north-south is in LONGITUDE, which is a shorter distance
        // on the ground the further from the equator it is measured, so it is measured where
        // the bend is rather than at the road's own coordinate — a road running north-south
        // has no one latitude.
        RoadOrientation::Meridian => road_line_at(along),
        RoadOrientation::Parallel => road_line_at(index as f64),
    };
    let (per_lon, per_lat) = metres_per_degree(latitude);
    let per_degree = match orientation {
        RoadOrientation::Meridian => per_lon,
        RoadOrientation::Parallel => per_lat,
    };
    CARRIAGEWAY_BOW_M / per_degree.max(f64::MIN_POSITIVE)
        * carriageway_swing(orientation, index)
        * (std::f64::consts::TAU * along).sin()
}

/// Which way, and how much of [`CARRIAGEWAY_BOW_M`], the carriageway of the road of
/// `orientation` at grid `index` bends between its junctions: a value in `[-1, -0.5]` or
/// `[0.5, 1]`, this road's own.
///
/// Every road was surveyed on its own, so neighbouring roads do not bend alike: the value
/// turns with the grid index by an irrational part of a turn, which lands no two roads near
/// each other on the same bend, and the two orientations are half a turn apart so a road and
/// the roads crossing it do not share one either. No road of the network is left running
/// perfectly straight between its junctions, which is the case its bare grid line already
/// covers.
fn carriageway_swing(orientation: RoadOrientation, index: i64) -> f64 {
    /// The golden ratio's fractional part: successive multiples of it spread over the turn
    /// instead of repeating on a short cycle, so a run of neighbouring roads bends every
    /// which way.
    const TURN_PER_ROAD: f64 = 0.618_033_988_749_895;
    let phase = match orientation {
        RoadOrientation::Meridian => 0.0,
        RoadOrientation::Parallel => 0.5,
    };
    let turn = (index as f64 * TURN_PER_ROAD + phase).rem_euclid(1.0);
    // Half the bow at the narrowest, bending to one side of the grid line through the first
    // half of the turn and to the other through the second.
    if turn < 0.5 {
        0.5 + turn
    } else {
        -turn
    }
}

/// Where the carriageway of the road of `orientation` at grid `index` RUNS, in degrees, at
/// the point of it `along` grid lines along: its grid line ([`road_coordinate`]) plus the
/// bow its own survey put on it ([`carriageway_bow_deg`]).
fn carriageway_at(orientation: RoadOrientation, index: i64, along: f64) -> f64 {
    let bounds = axis_bounds(orientation.crossing().axis());
    (road_line_at(index as f64) + carriageway_bow_deg(orientation, index, along))
        .clamp(bounds.0, bounds.1)
}

/// A VERTEX of the carriageway of the road of `orientation` at grid `index`, `along` grid
/// lines along it, at the precision the network's geometry carries
/// ([`round_to_network_precision`]).
fn carriageway_position(orientation: RoadOrientation, index: i64, along: f64) -> Position {
    let axis = orientation.axis();
    let bounds = axis_bounds(axis);
    let mut position = [0.0; 2];
    position[axis] = road_line_at(along).clamp(bounds.0, bounds.1);
    position[orientation.crossing().axis()] = carriageway_at(orientation, index, along);
    round_to_network_precision(position)
}

/// The carriageway of the road of `orientation` at grid `index`, from `from` to `to` on the
/// axis the road runs along, as the line through the vertices the network holds it by
/// ([`CARRIAGEWAY_VERTICES_PER_BLOCK`]).
///
/// The vertices sit on the same lattice whichever stretch of the road is asked for, so the
/// pieces of one road materialised for neighbouring cells are pieces of ONE line, and each
/// stretch reaches at least as far as it was asked for.
fn carriageway_polyline(orientation: RoadOrientation, index: i64, from: f64, to: f64) -> Vec<Position> {
    let per_block = CARRIAGEWAY_VERTICES_PER_BLOCK as f64;
    let (lo, hi) = if from <= to { (from, to) } else { (to, from) };
    let first = (road_index_at(lo) * per_block).floor();
    let last = (road_index_at(hi) * per_block).ceil();
    // A stretch is asked for one materialised cell at a time, so the vertices of one are
    // bounded by the network's own rule rather than by anything a request states.
    let most = (CELL_DEG / ROAD_SPACING_DEG * per_block).ceil() as i64 + 1;
    let steps = if (last - first).is_finite() {
        ((last - first) as i64).clamp(1, most)
    } else {
        1
    };
    (0..=steps)
        .map(|step| carriageway_position(orientation, index, (first + step as f64) / per_block))
        .collect()
}

/// The inclusive bounds of the coordinate at `axis` of a position: [`LONGITUDE_BOUNDS`] for
/// a longitude, [`LATITUDE_BOUNDS`] for a latitude.
fn axis_bounds(axis: usize) -> (f64, f64) {
    if axis == 0 {
        LONGITUDE_BOUNDS
    } else {
        LATITUDE_BOUNDS
    }
}

/// `coordinate` expressed in grid lines: the inverse of [`road_line_at`]. Its whole part
/// names the road before `coordinate` and rounding it names the road nearest it, which is
/// the one a position there is matched onto.
fn road_index_at(coordinate: f64) -> f64 {
    (coordinate - CARRIAGEWAY_OFFSET_DEG) / ROAD_SPACING_DEG
}

/// The grid cell a position falls in.
fn cell_of(pos: Position) -> (i64, i64) {
    (
        (pos[0] / CELL_DEG).floor() as i64,
        (pos[1] / CELL_DEG).floor() as i64,
    )
}

/// Metres per degree of longitude and of latitude at `latitude`.
fn metres_per_degree(latitude: f64) -> (f64, f64) {
    (
        METRES_PER_DEGREE_LON_EQUATOR * latitude.to_radians().cos().abs().max(1e-6),
        METRES_PER_DEGREE_LAT,
    )
}

/// Great-circle distance between two positions, in metres.
pub fn haversine_m(a: Position, b: Position) -> f64 {
    let (lat1, lat2) = (a[1].to_radians(), b[1].to_radians());
    let d_lat = lat2 - lat1;
    let d_lon = (b[0] - a[0]).to_radians();
    let h = (d_lat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (d_lon / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_M * h.sqrt().clamp(0.0, 1.0).asin()
}

/// Length of a polyline, in metres: the sum of the haversine distance over its segments.
pub fn polyline_length_m(polyline: &[Position]) -> f64 {
    polyline
        .windows(2)
        .map(|pair| haversine_m(pair[0], pair[1]))
        .sum()
}

/// The position a fraction `t` of the way from `from` to `to`, interpolated linearly in
/// degrees (the legs this service costs are short enough for the difference from a
/// great-circle interpolation to stay below the geometry's 6-digit precision).
fn interpolate(from: Position, to: Position, t: f64) -> Position {
    [
        from[0] + (to[0] - from[0]) * t,
        from[1] + (to[1] - from[1]) * t,
    ]
}

/// The point of `polyline` nearest `pos`, and its distance from `pos` in metres.
///
/// A polyline carrying a single vertex is answered with that vertex, and an empty one with
/// `pos` itself at no distance, so a caller passing a line it may not have decides for
/// itself what an empty one means.
pub fn nearest_point_on_polyline(pos: Position, polyline: &[Position]) -> (Position, f64) {
    let mut best = (pos, f64::INFINITY);
    for pair in polyline.windows(2) {
        let candidate = nearest_point_on_segment(pos, pair[0], pair[1]);
        let distance = haversine_m(pos, candidate);
        if distance < best.1 {
            best = (candidate, distance);
        }
    }
    if best.1.is_finite() {
        best
    } else {
        let end = polyline.first().copied().unwrap_or(pos);
        (end, haversine_m(pos, end))
    }
}

/// The point of the segment `a`-`b` nearest `pos`, projected in the local planar frame at
/// `pos`'s latitude.
fn nearest_point_on_segment(pos: Position, a: Position, b: Position) -> Position {
    let (mx, my) = metres_per_degree(pos[1]);
    let (ax, ay) = (a[0] * mx, a[1] * my);
    let (bx, by) = (b[0] * mx, b[1] * my);
    let (px, py) = (pos[0] * mx, pos[1] * my);
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    if len2 < f64::EPSILON {
        return a;
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
    [(ax + dx * t) / mx, (ay + dy * t) / my]
}

/// `position` at the coordinate precision the network's GEOMETRY carries
/// ([`POLYLINE_PRECISION`] digits, ~0.1 m).
///
/// A VERTEX of a reported line — a junction two roads meet in, a shape point of a road, a
/// sample along one — is located by projecting into metres and back, so the arithmetic
/// leaves digits far below that precision on it. They are not part of the network: the same
/// road vertex reached two ways would otherwise be reported as two places, and the line's
/// own encoding carries this precision anyway.
///
/// A position the service RESOLVED for a caller is not one of them: a matched point is
/// reported in a `Position` member of its own, so it is carried at this API's own precision
/// ([`at_api_precision`]). Neither is a position the CALLER supplied — that is carried as it
/// was sent ([`echoed_position`]).
pub fn round_to_network_precision(position: Position) -> Position {
    round_to_digits(position, POLYLINE_PRECISION)
}

/// `position` at the coordinate precision this API expresses a position in
/// ([`POSITION_PRECISION`] digits, ~1 cm) — what a position READ OFF the network is
/// reported at.
///
/// A matched point is reported in a `Position` member, which is a list of `Double` and so
/// carries every digit of it; the coarser [`round_to_network_precision`] is the precision
/// the polyline FORMAT encodes a vertex at, and quantizing a matched point onto it throws
/// away a tenth of a metre of a position this service resolved. The match is a projection
/// ALONG a carriageway, so the coordinate it did not move is the submitted one: quantizing
/// it also moves the point along the road it was matched onto, away from where the caller
/// said it was.
pub fn at_api_precision(position: Position) -> Position {
    round_to_digits(position, POSITION_PRECISION)
}

/// Decimal digits of a coordinate the ROAD-SNAP matcher PUBLISHES, in degrees: a map match
/// is reported to a hundred-thousandth of a degree — about a metre of ground.
///
/// A match is not a position the caller can ask for to any depth: it is the matcher's reading
/// of where on the network an observed fix was made, and that reading is published on a grid
/// of its own, coarser than the one a routed place is reported on ([`POSITION_PRECISION`]).
/// Recorded behavior shows the grid: every coordinate of a snapped trace point and every
/// vertex of the snapped geometry a `SnapToRoads` answer carries is a whole number of these
/// units — the geometry's own encoding carries a finer step and uses none of it — while a
/// leg's `Place.Position` in the same corpus carries the finer grid.
pub const SNAP_POSITION_PRECISION: u32 = 5;

/// Decimal places a match CONFIDENCE is published to: a hundredth.
///
/// `Confidence` is a reading of how good a match is, published on a grid of hundredths like
/// the position beside it rather than with every digit of the arithmetic that scored it —
/// recorded behavior carries no finer step on it. A client thresholds on the published
/// value, so the grid is part of the contract: two matches the matcher cannot tell apart to
/// a hundredth are published as equally good.
pub const SNAP_CONFIDENCE_PRECISION: u32 = 2;

/// `position` at the precision the road-snap matcher publishes a position at
/// ([`SNAP_POSITION_PRECISION`]).
pub fn at_snap_precision(position: Position) -> Position {
    round_to_digits(position, SNAP_POSITION_PRECISION)
}

/// `confidence` at the precision the road-snap matcher publishes a match score at
/// ([`SNAP_CONFIDENCE_PRECISION`]).
pub fn at_snap_confidence_precision(confidence: f64) -> f64 {
    round_coordinate_to_digits(confidence, SNAP_CONFIDENCE_PRECISION)
}

/// `position` with each coordinate rounded to `digits` decimal places.
fn round_to_digits(position: Position, digits: u32) -> Position {
    [
        round_coordinate_to_digits(position[0], digits),
        round_coordinate_to_digits(position[1], digits),
    ]
}

/// One coordinate rounded to `digits` decimal places. A count of digits an `i32` cannot hold
/// is no grid this service publishes on, so the value is answered unrounded rather than
/// scaled by a cast that would not answer for itself.
fn round_coordinate_to_digits(value: f64, digits: u32) -> f64 {
    let Ok(digits) = i32::try_from(digits) else {
        return value;
    };
    let scale = 10_f64.powi(digits);
    (value * scale).round() / scale
}

/// The farthest, in metres at `latitude`, a position inside the network's coverage can lie
/// from the nearest road: half the spacing between neighbouring roads, on the axis where
/// that spacing is the tighter of the two.
///
/// It is the scale a snap offset means anything on — a match that moved a position this far
/// moved it as far as a match ever has to.
pub fn snap_ambiguity_m(latitude: f64) -> f64 {
    let (metres_per_lon, metres_per_lat) = metres_per_degree(latitude);
    (ROAD_SPACING_DEG * metres_per_lon.min(metres_per_lat) / 2.0).max(f64::MIN_POSITIVE)
}

/// The path ALONG THE ROADS from one matched position to another: the geometry a traveller
/// following the network covers between the two points.
///
/// Both ends lie on a road of the network, so the path runs on roads the whole way and
/// never cuts across the blocks between them:
///
/// * on one road, the stretch of that road between them;
/// * on two roads that cross, along the first to the junction the two meet in
///   ([`TravelledRoad::junction_with`]) and along the second from there;
/// * on two roads of the same orientation, which never meet, along the first to the
///   nearest road crossing both, along that one, and along the second — the corners are
///   junctions of the network, not chosen points.
///
/// Every run along a road carries that road's own SHAPE POINTS ([`road_shape_points`]), so
/// the line follows the road through the crossings it passes rather than running from
/// corner to corner.
pub fn road_path_between(from: &SnappedPosition, to: &SnappedPosition) -> Vec<Position> {
    let (start, end) = (from.position, to.position);
    let mut path = vec![start];
    // Travel along a road running `orientation` as far as `next`: the road's shape points
    // on the way there, then the place travel leaves it.
    let travel = |path: &mut Vec<Position>, orientation: RoadOrientation, next: Position| {
        if let Some(&at) = path.last() {
            path.extend(road_shape_points(orientation, at, next));
        }
        path.push(next);
    };
    if from.road.is_same_road(&to.road) {
        travel(&mut path, from.road.orientation, end);
    } else {
        match from.road.junction_with(&to.road) {
            Some(junction) => {
                travel(
                    &mut path,
                    from.road.orientation,
                    round_to_network_precision(junction.position),
                );
                travel(&mut path, to.road.orientation, end);
            }
            None => {
                // The two roads run parallel. The axis they both run along is where a
                // crossing road sits every grid spacing, so the one nearest the far end
                // connects them with no detour past it.
                let axis = from.road.orientation.axis();
                let across = from.road.orientation.crossing().axis();
                let crossing = road_coordinate(
                    from.road.orientation.crossing(),
                    road_index_at(end[axis]).round() as i64,
                );
                // Travel leaves the one road and joins the other in the JUNCTIONS that
                // crossing road makes with them, where both carriageways sit on their own
                // grid lines ([`carriageway_bow_deg`]) — not off them, where the two matched
                // ends of the path lie.
                let mut leave = start;
                leave[axis] = crossing;
                leave[across] = road_coordinate(from.road.orientation, from.road.grid_index);
                let mut join = end;
                join[axis] = crossing;
                join[across] = road_coordinate(to.road.orientation, to.road.grid_index);
                travel(
                    &mut path,
                    from.road.orientation,
                    round_to_network_precision(leave),
                );
                travel(
                    &mut path,
                    from.road.orientation.crossing(),
                    round_to_network_precision(join),
                );
                travel(&mut path, to.road.orientation, end);
            }
        }
    }
    path.dedup_by(|a, b| positions_equal(*a, *b));
    path
}

/// Most shape points a line this service reports carries along ONE road of the network.
///
/// The network holds a road's alignment by [`CARRIAGEWAY_VERTICES_PER_BLOCK`] vertices per
/// block of it, and a stretch carrying more of them than this reports the junctions those
/// blocks meet in instead — so the vertices of a reported line are bounded by this network's
/// own rule rather than by how far a request asked to travel.
const MAX_SHAPE_POINTS: usize = 32;

/// The SHAPE POINTS of travel along ONE road of the network from `from` to `to`: the
/// vertices the network holds that road's alignment by ([`carriageway_polyline`]) that lie
/// strictly between the two ends, in travel order.
///
/// A line reported along the network is the shape of the ROAD travelled and not the chord
/// between the places travel joined and left it. The road is the line through the vertices
/// the network pins its carriageway down by — the junction at each end of a block and the
/// bend between them ([`carriageway_bow_deg`]) — and those are the same vertices a position
/// is MATCHED onto ([`ComAmazonawsGeoroutesRoutesserviceState::snap`]), so a matched point
/// lies on the line this service reports and a client drawing that line draws the road it
/// was matched onto. Reporting only the junctions would report a line the road leaves
/// between every pair of them: shorter than the road, straight where the road bends, and
/// with no vertex off the grid's own arithmetic.
///
/// Nothing here is chosen — the points are the network's own alignment vertices, thinned to
/// [`MAX_SHAPE_POINTS`] where a stretch carries more of them than that. The bound therefore
/// decides WHICH of the road's vertices a long line keeps, never whether they are the road's:
/// a stretch inside it is reported at the alignment's own resolution and a longer one on the
/// junctions, which is a step change at the bound rather than a line growing coarser with
/// every block.
pub fn road_shape_points(orientation: RoadOrientation, from: Position, to: Position) -> Vec<Position> {
    let axis = orientation.axis();
    let (start, end) = (from[axis], to[axis]);
    let span = end - start;
    if !span.is_finite() || span.abs() < POSITION_EPSILON {
        return Vec::new();
    }
    // The alignment vertices STRICTLY inside the stretch, counted in the lattice the
    // network holds the carriageway on: the two ends are vertices of the line already,
    // whether or not one of the road's own sits on them.
    let per_block = CARRIAGEWAY_VERTICES_PER_BLOCK as f64;
    let (lo, hi) = if span > 0.0 { (start, end) } else { (end, start) };
    let (mut first, mut last) = (
        (road_index_at(lo) * per_block).floor() + 1.0,
        (road_index_at(hi) * per_block).ceil() - 1.0,
    );
    let mut stride = 1.0;
    if last - first + 1.0 > MAX_SHAPE_POINTS as f64 {
        // A stretch carrying more of them than the bound reports its JUNCTIONS instead —
        // the vertices every block of the carriageway is pinned to its grid line in — and
        // every nth of those where even they are more than the bound. The thinning is on
        // whole blocks, so what a long stretch reports is the alignment sampled where the
        // road is pinned down rather than a line alternating between the sides its bends
        // reach.
        first = (road_index_at(lo).floor() + 1.0) * per_block;
        last = (road_index_at(hi).ceil() - 1.0) * per_block;
        let junctions = (last - first) / per_block + 1.0;
        stride = per_block * (junctions / MAX_SHAPE_POINTS as f64).ceil().max(1.0);
    }
    if last - first + 1.0 < 1.0 {
        return Vec::new();
    }
    let across = orientation.crossing().axis();
    // Which road of the grid the stretch runs on. Its two ends lie on that road's
    // carriageway, which bows off its grid line by far less than half the spacing between
    // roads ([`CARRIAGEWAY_BOW_M`]), so the road nearest either end is this one.
    let index = road_index_at(from[across]).round() as i64;
    let mut points = Vec::new();
    let mut at = if span > 0.0 { first } else { last };
    while points.len() < MAX_SHAPE_POINTS && at >= first && at <= last {
        // Read off the ROAD, at the point of it this lattice step names, rather than
        // interpolated between the stretch's two ends: those lie wherever the bow put them,
        // and the line between them is not the road.
        points.push(carriageway_position(orientation, index, at / per_block));
        at += if span > 0.0 { stride } else { -stride };
    }
    points
}

/// Whether two positions are the same at the 6-digit precision the geometry carries.
fn positions_equal(a: Position, b: Position) -> bool {
    (a[0] - b[0]).abs() < POSITION_EPSILON && (a[1] - b[1]).abs() < POSITION_EPSILON
}

/// Two positions closer than this in a coordinate are the same place at the 6-digit
/// precision the geometry carries, so nothing is read off the difference between them.
const POSITION_EPSILON: f64 = 1e-7;

/// Bearing from `from` to `to`, in degrees clockwise from north, in the local planar frame
/// between them. `None` when the two positions are the same place, which has no bearing.
pub fn planar_bearing_deg(from: Position, to: Position) -> Option<f64> {
    let (mx, my) = metres_per_degree((from[1] + to[1]) / 2.0);
    let (dx, dy) = ((to[0] - from[0]) * mx, (to[1] - from[1]) * my);
    if dx.hypot(dy) < f64::EPSILON {
        return None;
    }
    Some(dx.atan2(dy).to_degrees().rem_euclid(360.0))
}

/// The position `distance_m` metres from `from` along `bearing_deg`, the bearing measured
/// clockwise from north in the local planar frame at `from` — the inverse of
/// [`planar_bearing_deg`], kept inside the WGS 84 bounds.
pub fn position_at_bearing(from: Position, bearing_deg: f64, distance_m: f64) -> Position {
    let (mx, my) = metres_per_degree(from[1]);
    let radians = bearing_deg.to_radians();
    [
        (from[0] + distance_m * radians.sin() / mx).clamp(LONGITUDE_BOUNDS.0, LONGITUDE_BOUNDS.1),
        (from[1] + distance_m * radians.cos() / my).clamp(LATITUDE_BOUNDS.0, LATITUDE_BOUNDS.1),
    ]
}

/// The turn from bearing `entered` to bearing `left`, in degrees in `(-180, 180]`:
/// positive to the right (clockwise), negative to the left.
pub fn turn_between_deg(entered: f64, left: f64) -> f64 {
    let delta = (left - entered).rem_euclid(360.0);
    if delta > 180.0 {
        delta - 360.0
    } else {
        delta
    }
}

/// Round a cost into the model's `0..4294967295` range.
pub fn clamp_cost(value: f64) -> i64 {
    if !value.is_finite() || value < 0.0 {
        return 0;
    }
    (value.round() as i64).clamp(0, MAX_DISTANCE_OR_DURATION)
}

/// The memo key of a route: the positions at the geometry's precision, the traveller (its
/// mode and the speed the request stated for it), the objective and the alternative index.
pub fn route_key(
    positions: &[Position],
    traveller: Traveller,
    objective: RoutingObjective,
    variant: u32,
) -> String {
    let mut key = String::new();
    for position in positions {
        key.push_str(&format!("{:.6},{:.6};", position[0], position[1]));
    }
    key.push_str(&traveller.key_fragment());
    key.push('/');
    key.push_str(match objective {
        RoutingObjective::FastestRoute => "FastestRoute",
        RoutingObjective::ShortestRoute => "ShortestRoute",
    });
    key.push('/');
    key.push_str(&variant.to_string());
    key
}

/// A position read off a model member, or the sentence for the rule it broke.
///
/// The sentence carries NO member path: which member was refused is reported by the
/// caller in the `ValidationException`'s `fieldList`, and the sentence states the rule —
/// the coordinate component, the degree domain it has to lie in, and the value the
/// request set.
pub fn validate_position(value: &[f64]) -> Result<Position, String> {
    let [lon, lat] = match value {
        [lon, lat] => [*lon, *lat],
        other => {
            return Err(format!(
                "A position must be set to 2 values, [longitude, latitude], but was set to {} values.",
                other.len()
            ))
        }
    };
    check_degrees("Longitude", LONGITUDE_BOUNDS, lon)?;
    check_degrees("Latitude", LATITUDE_BOUNDS, lat)?;
    Ok([lon, lat])
}

/// One coordinate against its degree domain: `Ok` inside it, else the sentence for a
/// coordinate outside it.
fn check_degrees(component: &str, bounds: (f64, f64), value: f64) -> Result<(), String> {
    if value.is_finite() && value >= bounds.0 && value <= bounds.1 {
        return Ok(());
    }
    Err(must_be_between(component, bounds, "degrees", value))
}

/// The sentence for a value outside the degree domain a coordinate component lies in:
/// fixed text names the component, both bounds and the unit they are in, and the only part
/// taken from the request is the value it set.
fn must_be_between(
    component: &str,
    bounds: (f64, f64),
    unit: &str,
    value: impl std::fmt::Display,
) -> String {
    format!(
        "{component} must be between {} and {} {unit}, but was set to {value}.",
        bounds.0, bounds.1
    )
}

/// The sentence for a rule no model can express: a set of otherwise-optional members of
/// which a request must set at least one. The member list is the only variable part, and
/// the member the refusal names in its `fieldList` is the first of them.
///
/// Each name is single-quoted here, the way this service's other field-rule sentences
/// spell a member name ([`member_rule`], [`only_one_of`], [`only_one_of_within`]). How
/// this class is WORDED belongs to the operation that refuses the request rather than to
/// the rule, so an operation that states its member list undecorated renders it with
/// [`at_least_one_of_bare`] and says so at its call site.
pub fn at_least_one_of(members: &[&str]) -> String {
    at_least_one_of_listed(&quoted_list(members))
}

/// [`at_least_one_of`] for an operation that states the members of this rule BARE: each
/// name spelled exactly as the model spells that member and decorated with nothing, so a
/// consumer that splits the list out of the sentence reads identifiers.
pub fn at_least_one_of_bare(members: &[&str]) -> String {
    at_least_one_of_listed(&members.join(", "))
}

/// The fixed text both renderings of the rule share: the prefix, the member list as the
/// operation spells it, and a terminating period.
fn at_least_one_of_listed(listed: &str) -> String {
    format!("At least one of the following fields must be set: {listed}.")
}

/// The sentence for the opposite rule, equally inexpressible: a set of members that are
/// ALTERNATIVES, of which a request set more than one. The whole exclusive set is stated,
/// not the subset the request happened to populate, because the set is a property of the
/// shape the members belong to and is what a caller needs to pick one of.
pub fn only_one_of(members: &[&str]) -> String {
    format!(
        "Only one of the following fields may be set: {}.",
        quoted_list(members)
    )
}

/// [`only_one_of`] for alternatives that are members of a nested structure rather than of
/// the request itself: the container is named, so the member names read against the shape
/// that declares them.
pub fn only_one_of_within(container: &str, members: &[&str]) -> String {
    format!(
        "Only one of the following fields may be set within '{container}': {}.",
        quoted_list(members)
    )
}

/// Member names as a refusal ENUMERATES them: each quoted, separated by commas —
/// `'A'`, `'A', 'B'`. Used where the sentence lists a set rather than reading as prose.
pub fn quoted_list(members: &[&str]) -> String {
    quoted(members).join(", ")
}

/// Member names as a refusal lists them: each quoted, separated by commas, with the last
/// one joined by `and` — `'A'`, `'A' and 'B'`, `'A', 'B' and 'C'`.
pub fn quoted_members(members: &[&str]) -> String {
    let quoted = quoted(members);
    match quoted.split_last() {
        None => String::new(),
        Some((last, &[])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// Each member single-quoted, the one way a refusal of this service quotes a member name.
fn quoted(members: &[&str]) -> Vec<String> {
    members.iter().map(|member| format!("'{member}'")).collect()
}

/// `'{member}' {rule}` — the shape of a refusal that names the member at fault. The
/// member is single-quoted and spelled the way the refusal's `fieldList` names it: the
/// model's own spelling, with the position of the offending element where it is one.
pub fn member_rule(member: &str, rule: &str) -> String {
    format!("'{member}' {rule}")
}

/// A value below the minimum of the range its member allows.
pub fn must_not_be_less_than(member: &str, minimum: impl std::fmt::Display) -> String {
    member_rule(member, &format!("must not be less than {minimum}"))
}

/// A value above the maximum of the range its member allows.
pub fn must_not_be_greater_than(member: &str, maximum: impl std::fmt::Display) -> String {
    member_rule(member, &format!("must not be greater than {maximum}"))
}

/// A numeric member against the range it allows, stated by the bound the value broke and
/// never quoting the value back.
///
/// Bounds are taken as `f64` so one rule covers an integral member and a floating-point
/// one; an integral bound renders without a decimal point. A value that is not a number at
/// all cannot be inside the range, so it is reported against the maximum.
pub fn check_range(member: &str, bounds: (f64, f64), value: f64) -> Result<(), String> {
    if value.is_finite() && value >= bounds.0 && value <= bounds.1 {
        return Ok(());
    }
    if value < bounds.0 {
        return Err(must_not_be_less_than(member, bounds.0));
    }
    Err(must_not_be_greater_than(member, bounds.1))
}

/// A value shorter than the length its member allows. Worded as a LENGTH rather than in
/// entries, because the same rule applies to a string.
pub fn must_have_length_at_least(member: &str, minimum: impl std::fmt::Display) -> String {
    member_rule(member, &format!("must have length at least {minimum}"))
}

/// A value longer than the length its member allows.
pub fn must_have_length_at_most(member: &str, maximum: impl std::fmt::Display) -> String {
    member_rule(member, &format!("must have length at most {maximum}"))
}

/// A `@required` member the request left out.
///
/// Ends in a period, as the sibling Amazon Location service's recorded refusal of an absent
/// required member does; the bound sentences above carry none, which is how their own
/// recordings read.
pub fn must_not_be_null(member: &str) -> String {
    member_rule(member, "must not be null.")
}

/// A value that does not satisfy the `@pattern` its member declares, naming the modelled
/// expression itself so the caller can see what the value had to look like.
pub fn must_match_regex(member: &str, pattern: &str) -> String {
    member_rule(member, &format!("must match regex {pattern}"))
}

/// A value outside the set an enumerated member declares. The accepted set is taken from
/// the model — the generated value list, or the trait the boundary walk reported — so it
/// cannot drift from what the member actually admits.
pub fn must_be_one_of<S: AsRef<str>>(member: &str, accepted: &[S]) -> String {
    let accepted: Vec<&str> = accepted.iter().map(AsRef::as_ref).collect();
    member_rule(member, &format!("must be one of: {}", accepted.join(", ")))
}

/// A collection member against the length it allows, stated by the bound it broke. Worded
/// as a LENGTH rather than in entries, because the same rule applies to a string.
pub fn check_length(member: &str, bounds: (usize, usize), length: usize) -> Result<(), String> {
    if length < bounds.0 {
        return Err(must_have_length_at_least(member, bounds.0));
    }
    if length > bounds.1 {
        return Err(must_have_length_at_most(member, bounds.1));
    }
    Ok(())
}

/// The member a path from the framework's constraint walk names, spelled the way the MODEL
/// spells it — which is how every refusal of this service names a member.
///
/// The walk reports a path in lowerCamel with a collection step spelled `<1-based
/// position>.member` (`maxAlternatives`, `thresholds.time`, `waypoints.2.member.position`),
/// while this service names the member as the model declares it and locates an element by
/// its own 0-based subscript (`MaxAlternatives`, `Thresholds.Time`,
/// `Waypoints[1].Position`) — the spelling its handlers already use in a `fieldList` entry,
/// so one rule reads alike whether it was caught at the boundary or inside a handler.
///
/// Capitalising each segment recovers the model's spelling because every member this
/// service declares is PascalCase in the model and lowerCamel on the wire, which is the
/// regular mapping the path builder applies.
pub fn member_of_path(path: &str) -> String {
    let mut named: Vec<String> = Vec::new();
    let mut pending_position: Option<usize> = None;
    for segment in path.split('.') {
        // A collection step is the pair `<position>.member`: the position subscripts the
        // segment before it rather than becoming a segment of its own.
        if let Ok(position) = segment.parse::<usize>() {
            pending_position = Some(position);
            continue;
        }
        if segment == "member" {
            if let (Some(position), Some(last)) = (pending_position.take(), named.last_mut()) {
                last.push_str(&format!("[{}]", position.saturating_sub(1)));
            }
            continue;
        }
        pending_position = None;
        let mut characters = segment.chars();
        if let Some(first) = characters.next() {
            named.push(first.to_ascii_uppercase().to_string() + characters.as_str());
        }
    }
    if named.is_empty() {
        path.to_string()
    } else {
        named.join(".")
    }
}

/// This service's wording for ONE modelled constraint the framework found violated before
/// any handler ran: the member it names, and the rule the member's own trait states.
///
/// The rejected value is never quoted back: a refusal of this service states the RULE, and
/// which member broke it, so the sentence is the same for every value that breaks it.
pub fn violation_message(violation: &::smithy_server_runtime::Violation) -> String {
    use ::smithy_server_runtime::ViolationKind;

    let member = member_of_path(&violation.path);
    match &violation.kind {
        ViolationKind::MissingRequiredMember => must_not_be_null(&member),
        ViolationKind::MinLength(minimum) => must_have_length_at_least(&member, minimum),
        ViolationKind::MaxLength(maximum) => must_have_length_at_most(&member, maximum),
        ViolationKind::MinValue(minimum) => must_not_be_less_than(&member, minimum),
        ViolationKind::MaxValue(maximum) => must_not_be_greater_than(&member, maximum),
        ViolationKind::Pattern(pattern) => must_match_regex(&member, pattern),
        ViolationKind::EnumValue(accepted) => must_be_one_of(&member, accepted),
        ViolationKind::UniqueItems => member_rule(&member, "must not contain duplicate values"),
        // `ViolationKind` is `#[non_exhaustive]`: a class this service does not word yet
        // still names its member rather than falling back to a generic rendering that
        // spells the member a way no caller of this service ever sees.
        _ => member_rule(&member, "must satisfy the constraints the model declares"),
    }
}

/// This service's wording for every modelled constraint one refused request violated.
///
/// Each violation is stated in full and the sentences joined, rather than summarised behind
/// a count: a request that broke two rules has broken both, and a caller fixing it needs
/// each member named.
pub fn violations_message(violations: &[::smithy_server_runtime::Violation]) -> String {
    violations
        .iter()
        .map(violation_message)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Which of a `TravelModeOptions` structure's per-mode option blocks the request set.
///
/// One entry per member the operation's own options structure DECLARES, in the model's
/// order, paired with whether the request set it. Each handler builds this from its own
/// generated options type, so the set a rule is checked over cannot drift from the model.
pub type DeclaredTravelModeOptions<'a> = [(&'a str, bool)];

/// The option block of a `TravelModeOptions` structure that BELONGS to `mode`: the block
/// whose member names that mode. At most one can, since a structure declares each member
/// once; `None` where the structure declares no block for the selected mode (a matrix is
/// modelled with no pedestrian options at all).
pub fn block_of_mode<'a>(mode: &str, declared: &DeclaredTravelModeOptions<'a>) -> Option<&'a str> {
    declared
        .iter()
        .map(|(member, _)| *member)
        .find(|member| *member == mode)
}

/// The per-mode option block of a `TravelModeOptions` structure belongs to ONE travel mode:
/// the member whose name is that mode. A request may therefore set only a block the service
/// permits for the `TravelMode` it selected, and setting any other is refused — the options
/// would otherwise be silently dropped and the answer computed for a different vehicle than
/// the constraints describe.
///
/// `permitted` is the set of blocks the operation allows for the selected mode (normally the
/// block that names it, per [`block_of_mode`]); `declared` carries every block the
/// operation's options structure declares and whether the request set it. `Err` is the pair
/// a `ValidationException` is built from: the member path its `fieldList` names, and the
/// sentence. Which sentence it is depends on whether the mode permits any block at all:
/// where it does, the refusal states the blocks that may be set; where it permits none,
/// there is no set to state, so the refusal names the block that must not be set instead.
pub fn check_travel_mode_options(
    mode: &str,
    permitted: &[&str],
    declared: &DeclaredTravelModeOptions<'_>,
) -> Result<(), (String, String)> {
    let Some((offender, _)) = declared
        .iter()
        .find(|(member, is_set)| *is_set && !permitted.contains(member))
    else {
        return Ok(());
    };
    let member = format!("{TRAVEL_MODE_OPTIONS_MEMBER}.{offender}");
    let message = if permitted.is_empty() {
        format!("'{member}' must not be set when 'TravelMode' has value {mode}.")
    } else {
        format!(
            "Only the following fields may be set within '{TRAVEL_MODE_OPTIONS_MEMBER}' when \
             'TravelMode' has value {mode}: {}.",
            quoted_list(permitted)
        )
    };
    Err((member, message))
}

/// The member every operation of this service carries its per-mode options under.
const TRAVEL_MODE_OPTIONS_MEMBER: &str = "TravelModeOptions";

/// The geometry format a request asked for, or the documented default. `Err` names the
/// member for a value `GeometryFormat` does not declare, read from the generated
/// `GEOMETRY_FORMAT_VALUES` so the accepted set cannot drift from the model (the boundary
/// validator refuses those first; this is the belt).
pub fn geometry_format(member: &str, requested: Option<&String>) -> Result<String, String> {
    let accepted = crate::ops::types::GEOMETRY_FORMAT_VALUES;
    match requested.map(String::as_str) {
        None => Ok(DEFAULT_GEOMETRY_FORMAT.to_string()),
        Some(format) if accepted.contains(&format) => Ok(format.to_string()),
        Some(_) => Err(must_be_one_of(member, accepted)),
    }
}

/// `positions` encoded as a Flexible Polyline, the wire form of the `FlexiblePolyline`
/// geometry format, at this service's [`POLYLINE_PRECISION`]. `None` when a coordinate
/// cannot be carried at that precision.
pub fn encode_flexible_polyline(positions: &[Position]) -> Option<String> {
    encode_flexible_polyline_at(positions, POLYLINE_PRECISION)
}

/// `positions` encoded as a Flexible Polyline at `precision` decimal digits.
///
/// The Flexible Polyline format (HERE's published 2D/3D line encoding, which the model's
/// `FlexiblePolyline` geometry format names): a header of two unsigned varints — the
/// format version, then `thirdDimPrecision << 7 | thirdDim << 4 | precision2d`, here with
/// no third dimension — followed, for each position in order, by the latitude delta and
/// then the longitude delta from the previous position, each scaled by `10^precision`,
/// rounded to an integer and written as a zig-zag signed varint in the format's 64-character
/// alphabet. Deltas make a line of nearby positions short, which is the point of the format.
///
/// `None` when a scaled coordinate does not fit an `i64`, i.e. the caller handed in a
/// position outside the WGS 84 bounds this service validates before it ever gets here.
pub fn encode_flexible_polyline_at(positions: &[Position], precision: u32) -> Option<String> {
    if precision > 15 {
        return None;
    }
    let scale = 10_f64.powi(i32::try_from(precision).ok()?);
    let mut out = String::new();
    encode_unsigned_varint(POLYLINE_FORMAT_VERSION, &mut out);
    // No third dimension and so no third-dimension precision: the service returns 2D lines.
    encode_unsigned_varint(u64::from(precision), &mut out);

    let mut last_lat: i64 = 0;
    let mut last_lon: i64 = 0;
    for position in positions {
        let lat = scaled_coordinate(position[1], scale)?;
        let lon = scaled_coordinate(position[0], scale)?;
        encode_signed_varint(lat.checked_sub(last_lat)?, &mut out);
        encode_signed_varint(lon.checked_sub(last_lon)?, &mut out);
        last_lat = lat;
        last_lon = lon;
    }
    Some(out)
}

/// `value` scaled by `scale` and rounded to the nearest integer, half away from zero —
/// the rounding the format's reference implementation uses. `None` when the result is not
/// an `i64`.
fn scaled_coordinate(value: f64, scale: f64) -> Option<i64> {
    let scaled = (value * scale).round();
    if !scaled.is_finite() || scaled.abs() >= 9.0e18 {
        return None;
    }
    Some(scaled as i64)
}

/// `value` as a zig-zag signed varint: the sign moves into the low bit so that a small
/// negative delta stays short.
fn encode_signed_varint(value: i64, out: &mut String) {
    let shifted = (value as u64) << 1;
    let zigzag = if value < 0 { !shifted } else { shifted };
    encode_unsigned_varint(zigzag, out);
}

/// `value` as an unsigned varint in the format's alphabet: five bits per character, low
/// bits first, with bit 6 set on every character but the last.
fn encode_unsigned_varint(mut value: u64, out: &mut String) {
    while value > 0x1F {
        let index = ((value & 0x1F) | 0x20) as usize;
        out.push(char::from(POLYLINE_ALPHABET[index]));
        value >>= 5;
    }
    out.push(char::from(POLYLINE_ALPHABET[value as usize]));
}

/// A position this service COMPUTED, as the generated members carry it: at the coordinate
/// precision this API expresses a position in ([`POSITION_PRECISION`]).
///
/// Every position derived from the network goes through here — a matched point, a vertex of
/// a geometry, the centre of a boundary — so a computed coordinate is reported on the grid
/// the service's own positions live on rather than with the artefacts of the arithmetic
/// that located it. A position the CALLER supplied is NOT one of them: see
/// [`echoed_position`].
pub fn position_to_vec(position: Position) -> Vec<f64> {
    let position = round_to_digits(position, POSITION_PRECISION);
    vec![position[0], position[1]]
}

/// A position the CALLER supplied, as a member that reports the request's own coordinate
/// carries it: exactly as it was received.
///
/// A member documented as the position provided in the request is an ECHO, so nothing is
/// applied to it on the way out. The model carries it as a list of `Double`, which holds
/// every digit a caller can write, and a client joins a response back to the request it
/// answers by comparing the echo with the coordinate it sent: quantizing it — even onto the
/// grid this service's own computed positions live on ([`position_to_vec`]) — breaks that
/// comparison and silently moves the point the caller named. It is also what makes the
/// offset between an echo and the matched point beside it the real distance from the
/// submitted position to the road, rather than that distance plus a rounding step.
pub fn echoed_position(position: Position) -> Vec<f64> {
    vec![position[0], position[1]]
}

/// A polyline as a `LineString` member.
pub fn line_string(positions: &[Position]) -> Vec<Vec<f64>> {
    positions.iter().copied().map(position_to_vec).collect()
}

/// The current instant, for a request that asks to depart now and for the default
/// departure of one that names no time at all.
pub fn now() -> Instant {
    Instant::from(SystemTime::now())
}

/// An RFC 3339 timestamp as the model's `TimestampWithTimezoneOffset` carries it, or a
/// message naming the member.
///
/// Both forms the pattern admits name an instant and both are accepted: a UTC instant, and
/// a LOCAL time with an explicit UTC offset, which names the instant its local time is that
/// offset ahead of.
pub fn parse_timestamp(member: &str, value: &str) -> Result<Instant, String> {
    let parsed = ::chrono::DateTime::parse_from_rfc3339(value).map_err(|_| {
        format!("{member} must be a timestamp of the form YYYY-MM-DDThh:mm:ss.sssZ or YYYY-MM-DDThh:mm:ss.sss+hh:mm; got {value}")
    })?;
    Ok(Instant::from_secs_and_nanos(
        parsed.timestamp(),
        parsed.timestamp_subsec_nanos().min(999_999_999),
    ))
}

/// `instant` as a `TimestampWithTimezoneOffset` in UTC, truncated to whole seconds (the
/// durations this service computes are whole seconds). `None` only for an instant the
/// format cannot carry.
///
/// A time the REQUEST stated goes through [`UtcOffset`] instead, so it is reported the way
/// the request stated it.
pub fn format_timestamp(instant: Instant) -> Option<String> {
    UtcOffset::UTC.timestamp(instant)
}

/// How a reported timestamp is stated: at a fixed UTC offset, or in UTC with the format's
/// `Z` designator.
///
/// `TimestampWithTimezoneOffset` carries either a UTC instant or a local time with an
/// explicit offset — "Time format: `YYYY-MM-DDThh:mm:ss.sssZ |
/// YYYY-MM-DDThh:mm:ss.sss+hh:mm`" — and the times these operations report are the times
/// the REQUEST pinned the calculation to. So a reported timestamp is stated the way the
/// request stated its own: a caller that pinned a local departure reads that same local
/// time back, rather than the same instant re-expressed in UTC, and can tell which time
/// zone the answer describes. An instant that came from this service's clock was stated
/// nowhere, so it is reported in UTC.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UtcOffset(Option<::chrono::FixedOffset>);

impl UtcOffset {
    /// UTC, written with the format's `Z` designator: what an instant this service read off
    /// its own clock is reported at.
    pub const UTC: Self = Self(None);

    /// How the request stated `timestamp`: at the UTC offset it carries, or in UTC for a
    /// value written with the `Z` designator and for a request that named no timestamp at
    /// all.
    pub fn stated_in(timestamp: Option<&str>) -> Self {
        let Some(value) = timestamp else {
            return Self::UTC;
        };
        if value.ends_with('Z') || value.ends_with('z') {
            return Self::UTC;
        }
        Self(
            ::chrono::DateTime::parse_from_rfc3339(value)
                .ok()
                .map(|parsed| *parsed.offset()),
        )
    }

    /// `instant` as a `TimestampWithTimezoneOffset` stated this way: the same instant,
    /// written as the local time of this offset and labelled with it, or in UTC with the
    /// `Z` designator. Truncated to whole seconds, the resolution of every duration this
    /// service computes. `None` only for an instant the format cannot carry.
    pub fn timestamp(self, instant: Instant) -> Option<String> {
        let utc = ::chrono::DateTime::from_timestamp(instant.secs(), 0)?;
        Some(match self.0 {
            None => utc.to_rfc3339_opts(::chrono::SecondsFormat::Secs, true),
            Some(offset) => utc
                .with_timezone(&offset)
                .to_rfc3339_opts(::chrono::SecondsFormat::Secs, false),
        })
    }
}

/// `instant` moved by `seconds`, which may be negative.
pub fn shift_seconds(instant: Instant, seconds: i64) -> Instant {
    Instant::from_secs_and_nanos(instant.secs().saturating_add(seconds), instant.subsec_nanos())
}

/// Whole seconds from `from` to `to`, negative when `to` is the earlier instant. The
/// subsecond parts are dropped: every duration this service computes is whole seconds.
pub fn seconds_between(from: Instant, to: Instant) -> i64 {
    to.secs().saturating_sub(from.secs())
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsGeoroutesRoutesserviceState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsGeoroutesRoutesserviceState>)
}
