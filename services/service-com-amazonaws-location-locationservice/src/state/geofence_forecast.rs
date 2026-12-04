// SPDX-License-Identifier: CC0-1.0

//! What a forecast of geofence events MEASURES: where a device's reported position
//! lies in relation to one stored geofence's geometry, how far it can travel inside
//! the forecast's time horizon, and which event that pair of facts is.
//!
//! Kept beside [`super`] rather than inside one operation's file because every part
//! of it is a question about a STORED geofence and the units a request asks it in —
//! the geometry a geofence write persisted ([`super::geofence_geometry`] is what
//! checked it), the great-circle arc this crate measures every distance with
//! ([`super::places::great_circle_metres`]) and the planar containment question a
//! polygon's rings answer ([`super::ring_predicates`]) — so the operation states the
//! contract and this module answers the questions.
//!
//! The distance reported for a geofence is the shortest distance from the device to
//! the nearest point of the geofence's BOUNDARY, inside it as well as outside it:
//! that is the one quantity both a crossing forecast and an `IsDeviceInGeofence` of
//! `true` are read from, so "the closest distance from the device's position to the
//! geofence" (`ForecastedEvent$NearestDistance`) is answered the same way wherever
//! the device stands.

use cavalier_contours::core::math::Vector2;

use super::places::great_circle_metres;
use super::ring_predicates::{closed_ring, encloses};
use crate::ops::types::{Circle, GeofenceGeometry};

/// The `DistanceUnit` of the metric measurement system, and this API's default.
/// Source: the `ForecastGeofenceEventsRequest$DistanceUnit` doc — "Default Value:
/// Kilometers".
pub const DISTANCE_UNIT_KILOMETERS: &str = "Kilometers";

/// The `DistanceUnit` of the imperial measurement system.
pub const DISTANCE_UNIT_MILES: &str = "Miles";

/// The `SpeedUnit` of the metric measurement system, and this API's default. Source:
/// the `ForecastGeofenceEventsRequest$SpeedUnit` doc — "Default Value:
/// KilometersPerHour."
pub const SPEED_UNIT_KILOMETERS_PER_HOUR: &str = "KilometersPerHour";

/// The `SpeedUnit` of the imperial measurement system.
pub const SPEED_UNIT_MILES_PER_HOUR: &str = "MilesPerHour";

/// Metres in one kilometre.
const METRES_PER_KILOMETRE: f64 = 1_000.0;

/// Metres in one international mile, the mile a `Miles` distance and a `MilesPerHour`
/// speed are measured in.
const METRES_PER_MILE: f64 = 1_609.344;

/// Milliseconds in one hour, the period a `SpeedUnit` states a speed over.
const MILLIS_PER_HOUR: f64 = 60.0 * 60.0 * 1_000.0;

/// Milliseconds in one minute, the unit `TimeHorizonMinutes` states the horizon in.
const MILLIS_PER_MINUTE: f64 = 60.0 * 1_000.0;

/// The `ForecastedGeofenceEventType` for a device outside the geofence that may cross
/// into it within the horizon, as the model's enum spells it.
pub const FORECASTED_EVENT_ENTER: &str = "ENTER";

/// The `ForecastedGeofenceEventType` for a device inside the geofence that may leave
/// it within the horizon.
pub const FORECASTED_EVENT_EXIT: &str = "EXIT";

/// The `ForecastedGeofenceEventType` for a device inside the geofence that stays
/// inside it through the end of the horizon.
pub const FORECASTED_EVENT_IDLE: &str = "IDLE";

/// The cursor tag a forecast's `NextToken` is minted with, whose page key is the
/// `GeofenceId` of the next page's first event: the events of one forecast are
/// reported in the collection's own geofence-id order, one event per geofence.
pub const FORECASTED_EVENTS_CURSOR: &str = "forecast-geofence-events";

/// Most forecasted events one page carries, and the page size a request naming no
/// `MaxResults` gets: the member is `range 1..20` and its doc states "Default value:
/// 20".
pub const MAX_FORECASTED_EVENTS_PER_PAGE: i32 = 20;

/// The page size to use for a forecast request's `MaxResults`.
///
/// The model bounds the member at `range 1..20` and the request boundary refuses a
/// violation before any handler runs, so the clamp is defence in depth: it keeps this
/// helper total for every `i32` a caller could hand it.
pub fn forecasted_events_page_size(max_results: Option<i32>) -> usize {
    max_results
        .unwrap_or(MAX_FORECASTED_EVENTS_PER_PAGE)
        .clamp(1, MAX_FORECASTED_EVENTS_PER_PAGE) as usize
}

/// The `ValidationException` sentence a forecast whose two units name different
/// measurement systems is refused with: the value `DistanceUnit` would have had to
/// carry for the `SpeedUnit` the request named, and that speed unit.
///
/// The requirement is stated on both members — "The measurement system must match for
/// DistanceUnit and SpeedUnit; if Kilometers is specified for DistanceUnit, then
/// SpeedUnit must be KilometersPerHour" — and the sentence states it as the
/// consequence for the distance unit: the member whose value has to follow, the value
/// it has to take, then the member and value it follows. Both values are the enum
/// members the model declares, read from the request's own speed unit rather than
/// written out per direction.
pub fn measurement_systems_must_match(speed_unit: &str) -> String {
    let required = implied_distance_unit(speed_unit);
    format!("'DistanceUnit' must have value {required} when 'SpeedUnit' has value {speed_unit}.")
}

/// The one `DistanceUnit` that measures in the same system as `speed_unit`.
fn implied_distance_unit(speed_unit: &str) -> &'static str {
    if imperial_speed(speed_unit) {
        DISTANCE_UNIT_MILES
    } else {
        DISTANCE_UNIT_KILOMETERS
    }
}

/// Whether a distance unit and a speed unit measure in the same measurement system.
///
/// Each unit is a modelled enum, so the request boundary already refuses a value
/// outside its two members; what it cannot refuse is the metric unit of one paired
/// with the imperial unit of the other.
pub fn same_measurement_system(distance_unit: &str, speed_unit: &str) -> bool {
    imperial_distance(distance_unit) == imperial_speed(speed_unit)
}

/// Whether a distance unit measures in miles rather than kilometres.
fn imperial_distance(distance_unit: &str) -> bool {
    distance_unit == DISTANCE_UNIT_MILES
}

/// Whether a speed unit measures in miles rather than kilometres.
fn imperial_speed(speed_unit: &str) -> bool {
    speed_unit == SPEED_UNIT_MILES_PER_HOUR
}

/// Metres in one unit of `distance_unit`, the divisor a distance in metres is
/// reported in that unit by.
pub fn metres_per_distance_unit(distance_unit: &str) -> f64 {
    if imperial_distance(distance_unit) {
        METRES_PER_MILE
    } else {
        METRES_PER_KILOMETRE
    }
}

/// How many decimal places of its `DistanceUnit` a distance this API reports is stated
/// to: the resolution `ForecastedEvent$NearestDistance` is reported at on the recorded
/// wire, where the member carries exactly three decimals — a metre of a kilometre.
///
/// Source: recorded behaviour of `ForecastGeofenceEvents`. The model fixes no resolution
/// (`NearestDistance` is a `double` with `@range min 0`), so the member's precision is a
/// fact of the service's wire, and a client that compares, formats or snapshot-tests the
/// payload — or that thresholds on it — reads a number of that shape.
const REPORTED_DISTANCE_DECIMALS: i32 = 3;

/// `metres` reported in `distance_unit` at the resolution this API states a distance to
/// ([`REPORTED_DISTANCE_DECIMALS`]).
///
/// The conversion and the resolution are one step on purpose: the resolution is the
/// REPORTED unit's, so a distance stated in miles is rounded in miles and one stated in
/// kilometres in kilometres — rounding the metres first would state a different number in
/// either unit.
///
/// A distance that has no rounding at all — one that is not a number, or so large that
/// scaling it leaves the finite range — keeps the converted value rather than becoming a
/// number the member cannot carry, which keeps this total for every `f64`.
pub fn reported_distance(metres: f64, distance_unit: &str) -> f64 {
    let stated = metres / metres_per_distance_unit(distance_unit);
    let scale = 10_f64.powi(REPORTED_DISTANCE_DECIMALS);
    let rounded = (stated * scale).round() / scale;
    if rounded.is_finite() {
        rounded
    } else {
        stated
    }
}

/// Metres covered in one millisecond at `speed` stated in `speed_unit`.
fn metres_per_millisecond(speed: f64, speed_unit: &str) -> f64 {
    let metres_per_hour = speed
        * if imperial_speed(speed_unit) {
            METRES_PER_MILE
        } else {
            METRES_PER_KILOMETRE
        };
    metres_per_hour / MILLIS_PER_HOUR
}

/// The `EventId` of one forecasted event: a fresh version-4 UUID, the form
/// `ForecastedEvent$EventId` requires (the `Uuid` shape's `@pattern`).
///
/// A forecast is computed from the device state the request carried and the geofences
/// stored at that instant, and nothing of it is persisted, so each forecasted event is
/// a new event and carries an identifier minted for it.
pub fn new_forecast_event_id() -> String {
    ::uuid::Uuid::new_v4().hyphenated().to_string()
}

/// Where a device's position lies in relation to ONE geofence.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeofenceReach {
    /// `ForecastedEvent$IsDeviceInGeofence` — whether the position is enclosed by the
    /// geofence.
    pub inside: bool,
    /// The shortest distance in metres from the position to the nearest point of the
    /// geofence's boundary, which is `ForecastedEvent$NearestDistance` before it is
    /// reported in the request's `DistanceUnit`.
    pub boundary_metres: f64,
}

/// How far the device travels while the forecast looks ahead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DeviceMovement {
    /// The device covers no ground within the horizon, so the forecast is the
    /// containment check the model documents: "When speed is omitted, this API
    /// performs a containment check", and the same for a request naming no
    /// `TimeHorizonMinutes`. A speed or a horizon of zero covers no ground either,
    /// so it is the same question.
    Stationary,
    /// The device is moving, and so may cross a boundary it can reach.
    Moving {
        /// Metres covered in one millisecond at the reported speed.
        metres_per_millisecond: f64,
        /// How long the forecast looks ahead, in milliseconds.
        horizon_millis: f64,
    },
}

impl DeviceMovement {
    /// The movement a request describes: `Moving` only when it named BOTH a usable
    /// speed and a usable time horizon, since either one missing, zero or not a
    /// number covers no ground.
    ///
    /// `ForecastGeofenceEventsDeviceState$Speed` and
    /// `ForecastGeofenceEventsRequest$TimeHorizonMinutes` are both `range min 0` in
    /// the model, so the request boundary already refuses a negative value before any
    /// handler runs; the checks below are what keep this constructor total for every
    /// `f64` a caller could reach it with, including one that is not a number.
    pub fn new(speed: Option<f64>, speed_unit: &str, horizon_minutes: Option<f64>) -> Self {
        let (Some(speed), Some(horizon_minutes)) = (speed, horizon_minutes) else {
            return Self::Stationary;
        };
        let metres_per_millisecond = metres_per_millisecond(speed, speed_unit);
        let horizon_millis = horizon_minutes * MILLIS_PER_MINUTE;
        if !(metres_per_millisecond > 0.0 && metres_per_millisecond.is_finite())
            || !(horizon_millis > 0.0 && horizon_millis.is_finite())
        {
            return Self::Stationary;
        }
        Self::Moving {
            metres_per_millisecond,
            horizon_millis,
        }
    }

    /// How long from now the device is forecast to reach a boundary `metres` away, in
    /// milliseconds, or `None` when it covers no ground at all or cannot cover that
    /// much of it before the horizon ends.
    ///
    /// A crossing is therefore always forecast for an instant inside the horizon the
    /// request named, and a device covering no ground crosses nothing however near a
    /// boundary it stands.
    fn crossing_after_millis(&self, metres: f64) -> Option<i64> {
        let Self::Moving {
            metres_per_millisecond,
            horizon_millis,
        } = self
        else {
            return None;
        };
        let millis = metres / metres_per_millisecond;
        (millis.is_finite() && millis <= *horizon_millis).then(|| millis.round() as i64)
    }
}

/// The event one geofence contributes to a forecast: the `EventType` and, for a
/// forecast crossing, how long from now the crossing is forecast for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ForecastedReach {
    /// The `ForecastedGeofenceEventType` this reach is.
    pub event_type: &'static str,
    /// `ForecastedEvent$ForecastedBreachTime` as a delay from the instant the
    /// forecast was made, absent for an event that forecasts no crossing.
    pub breach_after_millis: Option<i64>,
}

/// The event `reach` contributes to a forecast of a device moving as `movement`
/// says, or `None` for a geofence this forecast reports no event for.
///
/// * A device that can reach the boundary within the horizon crosses it: `EXIT` from
///   inside, `ENTER` from outside, at the instant it covers that distance. Heading is
///   not considered, so the conservative answer — the event can occur for some
///   heading — is the one given.
/// * A device inside a geofence whose boundary it cannot reach stays inside it:
///   `IDLE`.
/// * A device outside a geofence whose boundary it cannot reach forecasts nothing,
///   since the API "only returns events that are predicted to occur within this time
///   horizon".
pub fn forecasted_reach(
    reach: &GeofenceReach,
    movement: &DeviceMovement,
) -> Option<ForecastedReach> {
    if let Some(after_millis) = movement.crossing_after_millis(reach.boundary_metres) {
        return Some(ForecastedReach {
            event_type: if reach.inside {
                FORECASTED_EVENT_EXIT
            } else {
                FORECASTED_EVENT_ENTER
            },
            breach_after_millis: Some(after_millis),
        });
    }
    reach.inside.then_some(ForecastedReach {
        event_type: FORECASTED_EVENT_IDLE,
        breach_after_millis: None,
    })
}

/// Where `device` lies in relation to `geometry`, or `None` for a geometry this
/// service holds no coordinates for.
///
/// A geofence put as a `Geobuf` blob is the one such geometry: the encoding is stored
/// and reported back byte for byte and no operation of this service decodes it, so it
/// names no boundary to measure a device against.
pub fn geofence_reach(device: [f64; 2], geometry: &GeofenceGeometry) -> Option<GeofenceReach> {
    if let Some(circle) = &geometry.circle {
        return circle_reach(device, circle);
    }
    if let Some(polygon) = &geometry.polygon {
        return polygon_reach(device, polygon);
    }
    if let Some(multi_polygon) = &geometry.multi_polygon {
        // A multipolygon is one geofence drawn as several polygons: the device is
        // inside it when any component encloses it, and the nearest boundary is the
        // nearest of the components'.
        return multi_polygon
            .iter()
            .filter_map(|polygon| polygon_reach(device, polygon))
            .reduce(nearer);
    }
    None
}

/// The nearer of two reaches of one geofence's parts.
fn nearer(one: GeofenceReach, other: GeofenceReach) -> GeofenceReach {
    GeofenceReach {
        inside: one.inside || other.inside,
        boundary_metres: one.boundary_metres.min(other.boundary_metres),
    }
}

/// Where `device` lies in relation to a circle geofence: inside it when it is no
/// further from the centre than the radius, and the nearest boundary point is that
/// far from the circumference either way.
fn circle_reach(device: [f64; 2], circle: &Circle) -> Option<GeofenceReach> {
    let centre = super::wgs84_position(&circle.center).ok()?;
    let to_centre = great_circle_metres(device, centre);
    Some(GeofenceReach {
        inside: to_centre <= circle.radius,
        boundary_metres: (to_centre - circle.radius).abs(),
    })
}

/// Where `device` lies in relation to a polygon geofence, whose first linear ring is
/// its exterior ring and the rest its holes.
fn polygon_reach(device: [f64; 2], rings: &[Vec<Vec<f64>>]) -> Option<GeofenceReach> {
    let at = Vector2::new(device[0], device[1]);
    let mut boundary_metres = f64::INFINITY;
    let mut in_exterior = false;
    let mut in_hole = false;
    for (index, ring) in rings.iter().enumerate() {
        let mut vertices: Vec<[f64; 2]> = Vec::with_capacity(ring.len());
        for vertex in ring {
            vertices.push(super::wgs84_position(vertex).ok()?);
        }
        boundary_metres = boundary_metres.min(nearest_boundary_metres(device, &vertices));
        // Containment is the planar winding question this crate asks of a ring
        // throughout, asked in the coordinate plane the ring is stored in.
        let encloses_device = encloses(&closed_ring(&vertices), at);
        if index == 0 {
            in_exterior = encloses_device;
        } else if encloses_device {
            in_hole = true;
        }
    }
    boundary_metres.is_finite().then_some(GeofenceReach {
        // A device in a hole of the polygon is outside the geofence, however far
        // inside the exterior ring it stands.
        inside: in_exterior && !in_hole,
        boundary_metres,
    })
}

/// The shortest distance in metres from `device` to the closed ring `vertices` draws.
///
/// The ring's vertices are projected onto the plane tangent at the device — each axis
/// measured with the great-circle arc this crate measures every distance with, so the
/// projection carries no second Earth model — and the device sits at that plane's
/// origin, so the answer is the nearest of its distances to the ring's edges.
fn nearest_boundary_metres(device: [f64; 2], vertices: &[[f64; 2]]) -> f64 {
    let projected: Vec<[f64; 2]> = vertices
        .iter()
        .map(|vertex| local_metres(device, *vertex))
        .collect();
    let edges = projected
        .windows(2)
        .map(|edge| metres_to_edge(edge[0], edge[1]));
    // The corners as well as the edges, so a ring listing a single vertex — which
    // draws no edge at all — still answers with a distance rather than infinity.
    let corners = projected.iter().map(|corner| corner[0].hypot(corner[1]));
    edges.chain(corners).fold(f64::INFINITY, f64::min)
}

/// `vertex` in metres east and north of `device`, on the plane tangent at the device.
fn local_metres(device: [f64; 2], vertex: [f64; 2]) -> [f64; 2] {
    let east_degrees = wrapped_longitude_delta(vertex[0] - device[0]);
    let north_degrees = vertex[1] - device[1];
    let east = great_circle_metres(device, [device[0] + east_degrees, device[1]]);
    let north = great_circle_metres(device, [device[0], vertex[1]]);
    [signed(east, east_degrees), signed(north, north_degrees)]
}

/// `metres` carrying the sign of the `degrees` it was measured over. Written as a
/// comparison rather than `f64::signum`, which answers `1.0` for a zero offset.
fn signed(metres: f64, degrees: f64) -> f64 {
    if degrees < 0.0 {
        -metres
    } else {
        metres
    }
}

/// A longitude offset in degrees as the SHORTER way round the globe, so a device and
/// a geofence on opposite sides of the antimeridian are a short distance apart rather
/// than almost a whole circumference.
fn wrapped_longitude_delta(degrees: f64) -> f64 {
    let full_turn = 2.0 * super::MAX_LONGITUDE;
    let wrapped = degrees.rem_euclid(full_turn);
    if wrapped > super::MAX_LONGITUDE {
        wrapped - full_turn
    } else {
        wrapped
    }
}

/// The distance from the origin to the segment from `from` to `to`, both in metres on
/// the tangent plane: the nearest point of the segment is its own nearest point to
/// the origin, which is an end when the perpendicular foot falls outside it.
fn metres_to_edge(from: [f64; 2], to: [f64; 2]) -> f64 {
    let along = [to[0] - from[0], to[1] - from[1]];
    let length_squared = along[0] * along[0] + along[1] * along[1];
    // An edge of no length is a corner, which the distance to its own position
    // answers; written as a refutation so a coordinate that is not a number cannot
    // divide below.
    if !(length_squared.is_finite() && length_squared > 0.0) {
        return from[0].hypot(from[1]);
    }
    let foot = -(from[0] * along[0] + from[1] * along[1]) / length_squared;
    let foot = foot.clamp(0.0, 1.0);
    (from[0] + foot * along[0]).hypot(from[1] + foot * along[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Metres this module's distances are asserted to, which is far finer than any
    /// difference a forecast turns on: the tangent-plane projection and the
    /// great-circle arc agree to within this over a geofence's span.
    const TOLERANCE_METRES: f64 = 2.0;

    /// A closed linear ring as a geofence write lists one: the vertices, with the
    /// first one repeated last.
    fn ring(vertices: &[[f64; 2]]) -> Vec<Vec<f64>> {
        let mut listed: Vec<Vec<f64>> = vertices.iter().map(|point| point.to_vec()).collect();
        if let Some(first) = vertices.first() {
            listed.push(first.to_vec());
        }
        listed
    }

    /// A square geofence one degree of latitude on a side, with its south-west
    /// corner at `[0, 0]`, wound counter-clockwise as an exterior ring must be.
    fn unit_square() -> GeofenceGeometry {
        GeofenceGeometry {
            polygon: Some(vec![ring(&[
                [0.0, 0.0],
                [1.0, 0.0],
                [1.0, 1.0],
                [0.0, 1.0],
            ])]),
            ..GeofenceGeometry::default()
        }
    }

    /// RULE: the reach of a geofence is whether the device is enclosed by it and how
    /// far the device is from the nearest point of its boundary, whatever member the
    /// geometry is drawn with.
    #[test]
    fn a_geofences_reach_is_containment_and_the_distance_to_its_boundary() {
        let circle = GeofenceGeometry {
            circle: Some(Circle {
                center: vec![10.0, 0.0],
                radius: 5_000.0,
            }),
            ..GeofenceGeometry::default()
        };
        let one_degree_north = great_circle_metres([0.0, 0.0], [0.0, 1.0]);
        for (case, geometry, device, inside, boundary) in [
            (
                "a device at the centre of a circle",
                &circle,
                [10.0, 0.0],
                true,
                5_000.0,
            ),
            (
                "a device inside a circle, off centre",
                &circle,
                [10.0 + 0.01, 0.0],
                true,
                5_000.0 - great_circle_metres([10.0, 0.0], [10.01, 0.0]),
            ),
            (
                "a device outside a circle",
                &circle,
                [10.1, 0.0],
                false,
                great_circle_metres([10.0, 0.0], [10.1, 0.0]) - 5_000.0,
            ),
            (
                // The nearest edge is a side rather than the top: half a degree of
                // LONGITUDE at this latitude is a shorter arc than half a degree of
                // latitude.
                "a device at the centre of a square, nearest the edges",
                &unit_square(),
                [0.5, 0.5],
                true,
                great_circle_metres([0.5, 0.5], [0.0, 0.5]),
            ),
            (
                "a device north of a square",
                &unit_square(),
                [0.5, 1.25],
                false,
                great_circle_metres([0.5, 1.25], [0.5, 1.0]),
            ),
            (
                // Level with the square's western side, so the nearest point of the
                // boundary is the corner itself.
                "a device beyond a square's corner",
                &unit_square(),
                [0.0, -0.5],
                false,
                one_degree_north / 2.0,
            ),
        ] {
            let found = geofence_reach(device, geometry)
                .unwrap_or_else(|| panic!("case {case:?}: the geometry must name a boundary"));
            assert_eq!(
                found.inside, inside,
                "case {case:?}: expected inside {inside}, got {found:?}"
            );
            assert!(
                (found.boundary_metres - boundary).abs() <= TOLERANCE_METRES,
                "case {case:?}: expected {boundary} m to the boundary, got {found:?}"
            );
        }
    }

    /// RULE: a polygon's interior rings are holes — a device standing in one is
    /// outside the geofence, and its nearest boundary is the hole's own edge.
    #[test]
    fn a_device_in_a_hole_of_a_polygon_is_outside_the_geofence() {
        let doughnut = GeofenceGeometry {
            polygon: Some(vec![
                ring(&[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]]),
                // An interior ring is listed clockwise.
                ring(&[[1.0, 1.0], [1.0, 3.0], [3.0, 3.0], [3.0, 1.0]]),
            ]),
            ..GeofenceGeometry::default()
        };
        for (case, device, inside, boundary) in [
            (
                "in the hole's centre",
                [2.0, 2.0],
                false,
                great_circle_metres([2.0, 2.0], [1.0, 2.0]),
            ),
            (
                "in the ring between the hole and the exterior",
                [0.5, 2.0],
                true,
                great_circle_metres([0.5, 2.0], [0.0, 2.0]),
            ),
            (
                "outside the exterior ring",
                [5.0, 2.0],
                false,
                great_circle_metres([5.0, 2.0], [4.0, 2.0]),
            ),
        ] {
            let found = geofence_reach(device, &doughnut).expect("the polygon names a boundary");
            assert_eq!(
                found.inside, inside,
                "case {case:?}: expected inside {inside}, got {found:?}"
            );
            assert!(
                (found.boundary_metres - boundary).abs() <= TOLERANCE_METRES * 2.0,
                "case {case:?}: expected about {boundary} m to the boundary, got {found:?}"
            );
        }
    }

    /// RULE: a multipolygon is one geofence: the device is inside it when any
    /// component encloses it, and the distance reported is to the nearest of them.
    #[test]
    fn a_multipolygon_is_the_nearest_of_its_components() {
        let two_squares = GeofenceGeometry {
            multi_polygon: Some(vec![
                vec![ring(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]])],
                vec![ring(&[[10.0, 0.0], [11.0, 0.0], [11.0, 1.0], [10.0, 1.0]])],
            ]),
            ..GeofenceGeometry::default()
        };
        for (case, device, inside) in [
            ("inside the first component", [0.5, 0.5], true),
            ("inside the second component", [10.5, 0.5], true),
            ("between the two", [5.0, 0.5], false),
        ] {
            let found = geofence_reach(device, &two_squares).expect("a boundary");
            assert_eq!(
                found.inside, inside,
                "case {case:?}: expected inside {inside}, got {found:?}"
            );
        }
        // The nearer component is the one measured: a device just east of the first
        // square is far closer to it than to the second.
        let near_first = geofence_reach([1.1, 0.5], &two_squares).expect("a boundary");
        let near_second = geofence_reach([9.9, 0.5], &two_squares).expect("a boundary");
        assert!(
            (near_first.boundary_metres - near_second.boundary_metres).abs() <= TOLERANCE_METRES,
            "a device the same offset from either component is the same distance from the \
             geofence, got {near_first:?} and {near_second:?}"
        );
    }

    /// RULE: a geofence this service holds no coordinates for — a stored Geobuf
    /// encoding — names no boundary to measure a device against.
    #[test]
    fn a_geobuf_geometry_names_no_boundary() {
        let geobuf = GeofenceGeometry {
            geobuf: Some(vec![1, 2, 3]),
            ..GeofenceGeometry::default()
        };
        assert_eq!(
            geofence_reach([0.0, 0.0], &geobuf),
            None,
            "a stored Geobuf encoding names no coordinates, got a reach"
        );
    }

    /// RULE: the event a reach forecasts follows from the distance to the boundary
    /// against the distance the device can travel within the horizon — a boundary it
    /// can reach is crossed (`EXIT` from inside, `ENTER` from outside), a boundary it
    /// cannot reach leaves a device inside `IDLE` and a device outside with no event.
    #[test]
    fn the_forecast_follows_the_distance_the_device_can_travel() {
        // 36 km/h is 10 m/s, so one minute of horizon reaches 600 m.
        let moving = DeviceMovement::new(Some(36.0), SPEED_UNIT_KILOMETERS_PER_HOUR, Some(1.0));
        let stationary = DeviceMovement::new(None, SPEED_UNIT_KILOMETERS_PER_HOUR, Some(1.0));
        let no_horizon = DeviceMovement::new(Some(36.0), SPEED_UNIT_KILOMETERS_PER_HOUR, None);
        let parked = DeviceMovement::new(Some(0.0), SPEED_UNIT_KILOMETERS_PER_HOUR, Some(1.0));
        for (case, movement, inside, boundary_metres, event_type, breach_after) in [
            (
                "inside, boundary within reach",
                &moving,
                true,
                300.0,
                Some(FORECASTED_EVENT_EXIT),
                Some(30_000),
            ),
            (
                "inside, boundary beyond reach",
                &moving,
                true,
                900.0,
                Some(FORECASTED_EVENT_IDLE),
                None,
            ),
            (
                "outside, boundary within reach",
                &moving,
                false,
                600.0,
                Some(FORECASTED_EVENT_ENTER),
                Some(60_000),
            ),
            (
                "outside, boundary beyond reach",
                &moving,
                false,
                601.0,
                None,
                None,
            ),
            (
                "a containment check with the device inside",
                &stationary,
                true,
                900.0,
                Some(FORECASTED_EVENT_IDLE),
                None,
            ),
            (
                "a containment check with the device outside",
                &stationary,
                false,
                1.0,
                None,
                None,
            ),
            (
                "no horizon, device inside",
                &no_horizon,
                true,
                300.0,
                Some(FORECASTED_EVENT_IDLE),
                None,
            ),
            (
                "a parked device inside",
                &parked,
                true,
                300.0,
                Some(FORECASTED_EVENT_IDLE),
                None,
            ),
            (
                "a parked device outside",
                &parked,
                false,
                300.0,
                None,
                None,
            ),
            (
                // A device covering no ground crosses nothing, however near a
                // boundary it stands: a containment check reports the geofences the
                // device is inside and no other event.
                "a parked device standing on the boundary it is inside",
                &parked,
                true,
                0.0,
                Some(FORECASTED_EVENT_IDLE),
                None,
            ),
            (
                "a containment check for a device standing on a boundary it is outside",
                &stationary,
                false,
                0.0,
                None,
                None,
            ),
            (
                // A moving device standing on a boundary crosses it at once.
                "a moving device standing on the boundary",
                &moving,
                false,
                0.0,
                Some(FORECASTED_EVENT_ENTER),
                Some(0),
            ),
        ] {
            let reach = GeofenceReach {
                inside,
                boundary_metres,
            };
            let found = forecasted_reach(&reach, movement);
            assert_eq!(
                found.map(|forecast| forecast.event_type),
                event_type,
                "case {case:?}: expected {event_type:?}, got {found:?}"
            );
            assert_eq!(
                found.and_then(|forecast| forecast.breach_after_millis),
                breach_after,
                "case {case:?}: expected a crossing after {breach_after:?} ms, got {found:?}"
            );
        }
    }

    /// RULE: a speed and a distance are measured in the unit the request named, so
    /// the same ground is the same number of metres however it was stated.
    #[test]
    fn the_two_measurement_systems_measure_the_same_ground() {
        assert!(
            (metres_per_distance_unit(DISTANCE_UNIT_MILES) - METRES_PER_MILE).abs() < f64::EPSILON,
            "a mile is {METRES_PER_MILE} m, got {}",
            metres_per_distance_unit(DISTANCE_UNIT_MILES)
        );
        assert!(
            (metres_per_distance_unit(DISTANCE_UNIT_KILOMETERS) - METRES_PER_KILOMETRE).abs()
                < f64::EPSILON,
            "a kilometre is {METRES_PER_KILOMETRE} m, got {}",
            metres_per_distance_unit(DISTANCE_UNIT_KILOMETERS)
        );
        // 60 mph for 60 minutes is one mile a minute: the same ground, and the same
        // crossing times over it, as 96.56064 km/h for the same hour.
        let imperial = DeviceMovement::new(Some(60.0), SPEED_UNIT_MILES_PER_HOUR, Some(60.0));
        let metric = DeviceMovement::new(
            Some(60.0 * METRES_PER_MILE / METRES_PER_KILOMETRE),
            SPEED_UNIT_KILOMETERS_PER_HOUR,
            Some(60.0),
        );
        for (case, metres, after_millis) in [
            ("one mile ahead", METRES_PER_MILE, Some(60_000)),
            ("sixty miles ahead", 60.0 * METRES_PER_MILE, Some(3_600_000)),
            ("sixty-one miles ahead, past the horizon", 61.0 * METRES_PER_MILE, None),
        ] {
            let found_imperial = imperial.crossing_after_millis(metres);
            let found_metric = metric.crossing_after_millis(metres);
            assert_eq!(
                found_imperial, found_metric,
                "case {case:?}: the same ground must forecast the same crossing in either \
                 measurement system, got {found_imperial:?} and {found_metric:?}"
            );
            match (found_imperial, after_millis) {
                (Some(found), Some(expected)) => assert!(
                    (found - expected).abs() <= 1,
                    "case {case:?}: expected a crossing after {expected} ms, got {found}"
                ),
                (found, expected) => assert_eq!(
                    found, expected,
                    "case {case:?}: expected {expected:?}, got {found:?}"
                ),
            }
        }
    }

    /// RULE: the two units of a request must measure in the same system.
    #[test]
    fn the_units_of_a_request_must_name_one_measurement_system() {
        for (case, distance_unit, speed_unit, matching) in [
            (
                "both metric",
                DISTANCE_UNIT_KILOMETERS,
                SPEED_UNIT_KILOMETERS_PER_HOUR,
                true,
            ),
            (
                "both imperial",
                DISTANCE_UNIT_MILES,
                SPEED_UNIT_MILES_PER_HOUR,
                true,
            ),
            (
                "a metric distance with an imperial speed",
                DISTANCE_UNIT_KILOMETERS,
                SPEED_UNIT_MILES_PER_HOUR,
                false,
            ),
            (
                "an imperial distance with a metric speed",
                DISTANCE_UNIT_MILES,
                SPEED_UNIT_KILOMETERS_PER_HOUR,
                false,
            ),
        ] {
            let found = same_measurement_system(distance_unit, speed_unit);
            assert_eq!(
                found, matching,
                "case {case:?}: expected {matching}, got {found}"
            );
        }
    }

    /// RULE: every unit and event type this module names is a value the model's own
    /// enum declares, read from the generated value lists beside the shapes — so a
    /// spelling here cannot drift from the wire, and a value added to an enum cannot
    /// go unhandled unnoticed.
    #[test]
    fn every_value_this_module_names_is_one_the_model_declares() {
        use crate::ops::types::{
            DISTANCE_UNIT_VALUES, FORECASTED_GEOFENCE_EVENT_TYPE_VALUES, SPEED_UNIT_VALUES,
        };
        for (member, value, declared) in [
            (
                "DistanceUnit",
                DISTANCE_UNIT_KILOMETERS,
                DISTANCE_UNIT_VALUES,
            ),
            ("DistanceUnit", DISTANCE_UNIT_MILES, DISTANCE_UNIT_VALUES),
            (
                "SpeedUnit",
                SPEED_UNIT_KILOMETERS_PER_HOUR,
                SPEED_UNIT_VALUES,
            ),
            ("SpeedUnit", SPEED_UNIT_MILES_PER_HOUR, SPEED_UNIT_VALUES),
            (
                "ForecastedGeofenceEventType",
                FORECASTED_EVENT_ENTER,
                FORECASTED_GEOFENCE_EVENT_TYPE_VALUES,
            ),
            (
                "ForecastedGeofenceEventType",
                FORECASTED_EVENT_EXIT,
                FORECASTED_GEOFENCE_EVENT_TYPE_VALUES,
            ),
            (
                "ForecastedGeofenceEventType",
                FORECASTED_EVENT_IDLE,
                FORECASTED_GEOFENCE_EVENT_TYPE_VALUES,
            ),
        ] {
            assert!(
                declared.contains(&value),
                "{member}: {value:?} must be one of the declared values {declared:?}"
            );
        }
        // Both measurement systems and all three event types are named above, so
        // every member of each enum is accounted for here.
        for (member, declared, named) in [
            ("DistanceUnit", DISTANCE_UNIT_VALUES, 2),
            ("SpeedUnit", SPEED_UNIT_VALUES, 2),
            (
                "ForecastedGeofenceEventType",
                FORECASTED_GEOFENCE_EVENT_TYPE_VALUES,
                3,
            ),
        ] {
            assert_eq!(
                declared.len(),
                named,
                "{member}: this module names {named} of its values, but the model declares \
                 {declared:?}"
            );
        }
    }

    /// RULE: the page size is the request's `MaxResults`, and the documented default
    /// when it named none.
    #[test]
    fn the_page_size_is_the_requested_one_or_the_documented_default() {
        for (case, max_results, expected) in [
            ("no MaxResults", None, 20),
            ("the smallest page", Some(1), 1),
            ("a mid-range page", Some(7), 7),
            ("the largest page", Some(20), 20),
        ] {
            let found = forecasted_events_page_size(max_results);
            assert_eq!(
                found, expected,
                "case {case:?}: expected {expected}, got {found}"
            );
        }
    }
}
