// SPDX-License-Identifier: CC0-1.0

//! The region a device-position LIST narrows its page to: the polygon a request
//! filters by, and whether one stored position lies inside it.
//!
//! The model declares the SHAPE of that polygon — `TrackingFilterGeometry$Polygon`
//! targets `LinearRings` (`len 1..`) whose member `LinearRing` is `len 4..`, so the
//! request boundary refuses a polygon with no ring and a ring with fewer than four
//! vertices before any handler runs
//! (`smithy_query(query="shape",shape="TrackingFilterGeometry")`). What it cannot
//! declare is the ring's own semantics: whether its coordinates name points of the
//! WGS 84 domain, whether it is closed, and how many vertices the whole polygon may
//! list — "A polygon can have between 4 and 1000 vertices", the
//! `TrackingFilterGeometry$Polygon` doc — so those are this service's own checks and
//! live here.
//!
//! A ring read here is read the same way a geofence's is, so the sentences are the
//! ones [`super::geofence_geometry`] already states for a ring — an open ring keeps
//! the fixed open-ring sentence, a coordinate outside its axis's domain keeps
//! [`super::wgs84_position`]'s — stated about the polygon MEMBER a filter is given
//! in (`FilterGeometry.Polygon`). The requirements a geofence polygon carries BEYOND
//! a well-formed ring (the winding its role requires, the intersections it may not
//! have, the antimeridian) are stated for a geofence's `GeofenceGeometry` and not for
//! this member, so they are not asked here: a filter is read as the region it
//! encloses, and the sequence its vertices are listed in does not change which
//! positions that region holds.
//!
//! Containment is answered by the closed-polyline winding number in
//! [`super::ring_predicates`], read from the `cavalier_contours` crate, rather than
//! derived here — the same predicate a geofence's containment questions use.

use cavalier_contours::core::math::Vector2;
use cavalier_contours::polyline::Polyline;

use super::geofence_geometry::{open_ring, GeometryRefusal};
use super::ring_predicates::{closed_ring, encloses};
use crate::ops::types::TrackingFilterGeometry;

/// The member path of the geometry a device-position list filters by, as a refusal
/// states it.
pub const FILTER_GEOMETRY_PATH: &str = "FilterGeometry";

/// The `TrackingFilterGeometry` member the filter's polygon is given in.
const POLYGON: &str = "Polygon";

/// Most vertices one filter polygon may list, counted across all of its rings.
/// Source: the `TrackingFilterGeometry$Polygon` doc — "A polygon can have between 4
/// and 1000 vertices." The lower bound of that sentence is modelled on `LinearRing`
/// (`len 4..`) and refused at the request boundary; the upper one is not modelled,
/// so it is checked here, and it also bounds the work one request can ask for.
pub const MAX_FILTER_POLYGON_VERTICES: usize = 1_000;

/// The region a request filters its page by: the polygon's exterior ring and the
/// interior rings cut out of it.
///
/// The rings are held as CLOSED polylines, so a containment question is answered
/// about the shape the request drew rather than about the vertex list it was given
/// as.
#[derive(Debug, Clone)]
pub struct TrackingFilter {
    /// The ring listed first, which is the polygon's exterior ring — the same role
    /// the `GeofenceGeometry$Polygon` doc gives the first ring of a polygon ("the
    /// exterior ring ... before any interior rings").
    exterior: Polyline<f64>,
    /// The rings listed after it, each one a hole in that region.
    interiors: Vec<Polyline<f64>>,
}

impl TrackingFilter {
    /// Whether `position` lies in the region this filter names: inside the exterior
    /// ring and in none of the holes cut out of it.
    ///
    /// A ring drawing fewer than three corners encloses no area, so it holds no
    /// position at all and a filter given one selects nothing; the winding number
    /// answers that without a case for it.
    pub fn holds(&self, position: [f64; 2]) -> bool {
        let point = Vector2::new(position[0], position[1]);
        encloses(&self.exterior, point)
            && !self
                .interiors
                .iter()
                .any(|interior| encloses(interior, point))
    }
}

/// The region `geometry` names, or the member the refusal concerns and the sentence
/// it states.
pub fn tracking_filter(
    geometry: &TrackingFilterGeometry,
) -> Result<TrackingFilter, GeometryRefusal> {
    let Some(rings) = geometry.polygon.as_ref() else {
        return Err(must_name_a_polygon());
    };

    let path = filter_polygon_path();
    let mut vertices = 0usize;
    let mut read: Vec<Polyline<f64>> = Vec::with_capacity(rings.len());
    for ring in rings {
        // The budget is checked BEFORE this ring's vertices are read, so the work
        // one request can ask for is bounded by the published bound rather than by
        // the length of a ring the caller chose (`LinearRing` has no maximum).
        vertices += ring.len();
        if vertices > MAX_FILTER_POLYGON_VERTICES {
            return Err(too_many_vertices());
        }
        let mut coords: Vec<[f64; 2]> = Vec::with_capacity(ring.len());
        for vertex in ring {
            coords.push(
                super::wgs84_position(vertex)
                    .map_err(|why| GeometryRefusal::new(path.clone(), why))?,
            );
        }
        // "a linear ring is an array of 4 or more vertices, where the first and last
        // vertex are the same (to form a closed boundary)": a ring that does not
        // repeat its first position as its last draws no boundary, so it names no
        // region to filter by.
        if coords.first() != coords.last() {
            return Err(open_ring(&path));
        }
        read.push(closed_ring(&coords));
    }

    let mut read = read.into_iter();
    let Some(exterior) = read.next() else {
        // Unreachable through the request boundary (`LinearRings` is `len 1..`),
        // stated rather than assumed so nothing below reads an empty list.
        return Err(must_name_a_polygon());
    };
    Ok(TrackingFilter {
        exterior,
        interiors: read.collect(),
    })
}

/// The member path a refusal about this filter's polygon names: the polygon MEMBER
/// itself, carrying no ring subscript.
///
/// Source: recorded behaviour of `ListDevicePositions`, where an unclosed filter
/// polygon is refused with the open-ring sentence stated about
/// `'FilterGeometry.Polygon'`. The member is spoken of as ONE polygon — "The set of
/// arrays which define the polygon. A polygon can have between 4 and 1000 vertices"
/// — so a refusal about it names the member, where a geofence's
/// `Geometry.Polygon[0]` reaches down to the ring because that polygon's rings carry
/// DIFFERENT requirements by position (an exterior ring and the interior rings after
/// it).
fn filter_polygon_path() -> String {
    format!("{FILTER_GEOMETRY_PATH}.{POLYGON}")
}

/// The sentence a filter geometry carrying no polygon at all is refused with: the
/// member path, what it has to satisfy, and the member it may name — no value read
/// from the request.
///
/// `TrackingFilterGeometry` models one member and models it optional, so a filter
/// that sets none is a filter naming no region, and this service states that the way
/// it states the same defect for a geofence geometry
/// ([`super::geofence_geometry`]'s "must specify one of").
fn must_name_a_polygon() -> GeometryRefusal {
    GeometryRefusal::new(
        FILTER_GEOMETRY_PATH,
        format!("'{FILTER_GEOMETRY_PATH}' must specify one of [{POLYGON}]."),
    )
}

/// The sentence a filter polygon listing more vertices than its published ceiling is
/// refused with: the member and the bound it broke, and nothing read from the
/// request — a `Position` is `@sensitive`.
fn too_many_vertices() -> GeometryRefusal {
    let path = filter_polygon_path();
    GeometryRefusal::new(
        path.clone(),
        format!("'{path}' must have no more than {MAX_FILTER_POLYGON_VERTICES} vertices."),
    )
}
