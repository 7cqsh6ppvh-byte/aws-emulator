// SPDX-License-Identifier: CC0-1.0

//! How FAR a geoproximity record set's resource is from the querier, which is what a
//! geoproximity routing group is answered by.
//!
//! `GeoProximityLocation` is "a complex type that lets you specify where your resources are
//! located", one of three ways: the `AWSRegion` "the resource you are directing DNS traffic to,
//! is in", an `AWSLocalZoneGroup`, or the `Coordinates` — "the longitude and latitude for a
//! geographic region" — of the resource itself. So every member of such a group states a PLACE,
//! and the querier is somewhere too: answering the group is choosing the place NEAREST the
//! querier, which is what this module is.
//!
//! Three readings, in order:
//!
//! * the PLACE a member states ([`stated_place`]): the coordinates as given, or the published
//!   location of the Region (or the Region a Local Zone group extends) it names
//!   ([`REGION_LOCATIONS`]);
//! * the DISTANCE from the querier to that place ([`great_circle_km`]), which is the distance
//!   over the surface of the Earth between two points of it;
//! * the `Bias` on it, which "increases or decreases the size of the geographic region from
//!   which Route 53 routes traffic to a resource": a positive bias makes a resource reach
//!   FARTHER, a negative one makes it reach less far ([`biased_km`]).
//!
//! A querier no place is known for is one no distance can be measured from: then no member of
//! the group is nearer than another, and the group is answered as a group whose policy cannot be
//! applied is.
//!
//! Nothing here is contacted and nothing is measured at run time: a place is a point this module
//! holds or the request carried, and a distance is arithmetic over two points.

use crate::ops::types::shared_types::ResourceRecordSet;

/// A point on the surface of the Earth, in degrees: the pair `Coordinates` names — "a coordinate
/// of the north–south position of a geographic point on the surface of the Earth (-90 - 90)" and
/// "of the east–west position … (-180 - 180)".
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// The north–south position, in degrees.
    pub latitude: f64,
    /// The east–west position, in degrees.
    pub longitude: f64,
}

/// The radius of the Earth in kilometres, which turns an angle between two points of its surface
/// into a distance along it (the IUGG mean radius, 6371 km).
const EARTH_RADIUS_KM: f64 = 6371.0;

/// The widest `Bias` a location may carry, in either direction: "specify a positive integer from
/// 1 to 99 for the bias … specify a negative bias of -1 to -99" (`GeoProximityLocation$Bias`,
/// modelled `range -99..99`).
const MAX_BIAS: f64 = 99.0;

/// Where each Amazon Web Services Region is, as `(Region code, latitude, longitude)`.
///
/// Source: the geography each Region is published in — the city or area AWS names it by in its
/// Regions and Availability Zones documentation (`us-west-2` is Oregon, `eu-central-1` is
/// Frankfurt, `ap-southeast-1` is Singapore) — taken as that location's own coordinates. The
/// codes are the Region names `ResourceRecordSet$Region` and `GeoProximityLocation$AWSRegion`
/// carry.
///
/// A SUBSET: the Regions whose location is published. The isolated Regions (`us-iso-*`,
/// `us-isob-*`, `us-isof-*`, `eu-isoe-*`) and the GovCloud Regions publish no location, so no
/// point is invented for them — a Region this table does not hold is one this service cannot
/// place, which is the same position a querier it cannot place is in.
///
/// What matters about the table is that a lookup in it is a FUNCTION of the Region code, and
/// that two Regions far apart on the globe are far apart in it, never that a particular row
/// carries a particular decimal.
const REGION_LOCATIONS: &[(&str, f64, f64)] = &[
    // Africa.
    ("af-south-1", -33.92, 18.42), // Cape Town
    // Asia Pacific.
    ("ap-east-1", 22.32, 114.17),     // Hong Kong
    ("ap-east-2", 25.03, 121.57),     // Taipei
    ("ap-northeast-1", 35.68, 139.69), // Tokyo
    ("ap-northeast-2", 37.57, 126.98), // Seoul
    ("ap-northeast-3", 34.69, 135.50), // Osaka
    ("ap-south-1", 19.08, 72.88),     // Mumbai
    ("ap-south-2", 17.39, 78.49),     // Hyderabad
    ("ap-southeast-1", 1.35, 103.82), // Singapore
    ("ap-southeast-2", -33.87, 151.21), // Sydney
    ("ap-southeast-3", -6.21, 106.85), // Jakarta
    ("ap-southeast-4", -37.81, 144.96), // Melbourne
    ("ap-southeast-5", 3.139, 101.69), // Kuala Lumpur
    ("ap-southeast-6", -36.85, 174.76), // Auckland
    ("ap-southeast-7", 13.76, 100.50), // Bangkok
    // Canada.
    ("ca-central-1", 45.50, -73.57), // Montreal
    ("ca-west-1", 51.05, -114.07),   // Calgary
    // China.
    ("cn-north-1", 39.90, 116.41),     // Beijing
    ("cn-northwest-1", 38.47, 106.27), // Ningxia
    // Europe.
    ("eu-central-1", 50.11, 8.68),  // Frankfurt
    ("eu-central-2", 47.37, 8.54),  // Zurich
    ("eu-north-1", 59.33, 18.07),   // Stockholm
    ("eu-south-1", 45.46, 9.19),    // Milan
    ("eu-south-2", 41.65, -0.89),   // Zaragoza
    ("eu-west-1", 53.35, -6.26),    // Ireland
    ("eu-west-2", 51.51, -0.13),    // London
    ("eu-west-3", 48.86, 2.35),     // Paris
    ("eusc-de-east-1", 52.41, 12.55), // Brandenburg
    // Israel.
    ("il-central-1", 32.08, 34.78), // Tel Aviv
    // Middle East.
    ("me-central-1", 25.20, 55.27), // United Arab Emirates
    ("me-south-1", 26.07, 50.56),   // Bahrain
    // Mexico.
    ("mx-central-1", 20.59, -100.39), // Central Mexico
    // South America.
    ("sa-east-1", -23.55, -46.63), // São Paulo
    // United States.
    ("us-east-1", 39.04, -77.49),  // Northern Virginia
    ("us-east-2", 39.96, -83.00),  // Ohio
    ("us-west-1", 37.34, -121.89), // Northern California
    ("us-west-2", 45.84, -119.70), // Oregon
];

/// Where the Amazon Web Services Region `region` is, and `None` for a Region this service holds
/// no published location of ([`REGION_LOCATIONS`]).
///
/// The Region name is compared without regard to case, as every other Region name this service
/// resolves is.
#[must_use]
pub fn region_place(region: &str) -> Option<Place> {
    REGION_LOCATIONS
        .iter()
        .find(|(name, _, _)| name.eq_ignore_ascii_case(region))
        .map(|(_, latitude, longitude)| Place {
            latitude: *latitude,
            longitude: *longitude,
        })
}

/// Where a LOCAL ZONE GROUP is: the Region it extends.
///
/// "A local Zone Group is usually the Local Zone code without the ending character. For example,
/// if the Local Zone is `us-east-1-bue-1a` the Local Zone Group is `us-east-1-bue-1`"
/// (`GeoProximityLocation$LocalZoneGroup`) — so a group's name begins with the name of the
/// Region it extends, which is the place this service can put it at: the Local Zones themselves
/// publish no coordinates of their own, and a zone of a Region sits far nearer that Region than
/// any other.
///
/// The longest Region name the group's own name begins with wins, so a group of a Region whose
/// name extends another's (`us-east-1` beside `us-east-2`) is placed at its own.
#[must_use]
pub fn local_zone_group_place(group: &str) -> Option<Place> {
    REGION_LOCATIONS
        .iter()
        .filter(|(name, _, _)| {
            group.len() > name.len()
                && group.is_char_boundary(name.len())
                && group[..name.len()].eq_ignore_ascii_case(name)
        })
        .max_by_key(|(name, _, _)| name.len())
        .map(|(_, latitude, longitude)| Place {
            latitude: *latitude,
            longitude: *longitude,
        })
}

/// The place `record`'s own geoproximity location states, and `None` for a record set that
/// carries no geoproximity location or one this service cannot place.
///
/// "Only one of `LocalZoneGroup`, `Coordinates`, or `Amazon Web ServicesRegion` is allowed per
/// request at a time" (`GeoProximityLocation`), and each of the three is read as the place it
/// names: the coordinates as given, the published location of the Region named, and the Region a
/// Local Zone group extends.
#[must_use]
pub fn stated_place(record: &ResourceRecordSet) -> Option<Place> {
    let location = record.geo_proximity_location.as_ref()?;
    let named = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    if let Some(coordinates) = location.coordinates.as_ref() {
        let latitude = coordinates.latitude.trim().parse::<f64>().ok()?;
        let longitude = coordinates.longitude.trim().parse::<f64>().ok()?;
        return Some(Place {
            latitude,
            longitude,
        });
    }
    if let Some(region) = named(&location.aws_region) {
        return region_place(&region);
    }
    local_zone_group_place(&named(&location.local_zone_group)?)
}

/// The distance in kilometres between two points of the Earth's surface, along that surface.
///
/// The great-circle distance of the two points: the angle between them, taken through the
/// haversine of their difference in latitude and longitude, multiplied by the Earth's radius
/// ([`EARTH_RADIUS_KM`]). It is the length of the shortest path over the globe between them,
/// which is what "nearest" means for two places on it.
#[must_use]
pub fn great_circle_km(from: Place, to: Place) -> f64 {
    let latitude = (to.latitude - from.latitude).to_radians();
    let longitude = (to.longitude - from.longitude).to_radians();
    let haversine = (latitude / 2.0).sin().powi(2)
        + from.latitude.to_radians().cos()
            * to.latitude.to_radians().cos()
            * (longitude / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_KM * haversine.clamp(0.0, 1.0).sqrt().asin()
}

/// `distance` as the `bias` on a location leaves it.
///
/// `Bias` "increases or decreases the size of the geographic region from which Route 53 routes
/// traffic to a resource": "to expand the size of the geographic region from which Route 53
/// routes traffic to a resource, specify a positive integer from 1 to 99 for the bias. Route 53
/// shrinks the size of adjacent regions"; "to shrink the size of the geographic region … specify
/// a negative bias of -1 to -99. Route 53 expands the size of adjacent regions."
///
/// A region that reaches farther is one whose resource is effectively NEARER the queriers around
/// it, so the bias MOVES the distance: an expanded location comes nearer by that percentage of
/// the Earth's radius ([`EARTH_RADIUS_KM`]), a shrunk one goes farther away by it. So an expanded
/// location reaches past one that is nearer but not expanded — which is what expanding a region
/// into its neighbours' means — while one nearer by more than the whole shift stays the nearest,
/// and the two biases of a pair add up, one location coming as much nearer as the other goes
/// farther.
///
/// HOW FAR a bias reaches is this emulator's own reading — AWS publishes the direction of the
/// effect and not its arithmetic — chosen so that the whole modelled range ([`MAX_BIAS`]) is
/// monotone, a location with no bias is left exactly as far away as it is, and the widest
/// expansion is bounded by a distance of the globe's own scale rather than reaching everywhere.
#[must_use]
pub fn biased_km(distance: f64, bias: Option<i32>) -> f64 {
    let bias = f64::from(bias.unwrap_or(0)).clamp(-MAX_BIAS, MAX_BIAS);
    distance - bias / 100.0 * EARTH_RADIUS_KM
}

/// The member of a geoproximity group a query from `querier` is answered from: the one whose
/// place is nearest, bias applied ([`biased_km`]).
///
/// `None` when nothing can be chosen between the members: a querier this service cannot place,
/// and a group no member of which states a place this service can read. Two members the same
/// distance away are answered by the FIRST of them in the order the zone holds the group in,
/// which is `SetIdentifier` order.
#[must_use]
pub fn nearest_member<'a>(
    group: &[&'a ResourceRecordSet],
    querier: Option<Place>,
) -> Option<&'a ResourceRecordSet> {
    let querier = querier?;
    let mut nearest: Option<(f64, &'a ResourceRecordSet)> = None;
    for record in group.iter().copied() {
        let Some(place) = stated_place(record) else {
            continue;
        };
        let bias = record
            .geo_proximity_location
            .as_ref()
            .and_then(|location| location.bias);
        let distance = biased_km(great_circle_km(querier, place), bias);
        if nearest.is_none_or(|(nearer, _)| distance < nearer) {
            nearest = Some((distance, record));
        }
    }
    nearest.map(|(_, record)| record)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::ops::types::shared_types::{Coordinates, GeoProximityLocation};

    /// A geoproximity record set stating `location`.
    fn with(location: GeoProximityLocation) -> ResourceRecordSet {
        ResourceRecordSet {
            name: "site.example.com.".to_string(),
            r#type: "A".to_string(),
            geo_proximity_location: Some(location),
            ..ResourceRecordSet::default()
        }
    }

    /// RULE: a geoproximity location is placed at the point it names — the coordinates
    /// themselves, the published location of a Region, or the Region a Local Zone group extends —
    /// and a location naming a place this service does not publish is placed nowhere.
    #[test]
    fn a_geoproximity_location_is_placed_at_the_point_it_names() {
        let oregon = region_place("us-west-2").expect("the table holds Oregon");
        let frankfurt = region_place("eu-central-1").expect("the table holds Frankfurt");
        // (case, the location, the place it is read as)
        let rows: Vec<(&str, GeoProximityLocation, Option<Place>)> = vec![
            (
                "a Region of the table",
                GeoProximityLocation {
                    aws_region: Some("eu-central-1".to_string()),
                    ..GeoProximityLocation::default()
                },
                Some(frankfurt),
            ),
            (
                "the same Region in upper case",
                GeoProximityLocation {
                    aws_region: Some("EU-CENTRAL-1".to_string()),
                    ..GeoProximityLocation::default()
                },
                Some(frankfurt),
            ),
            (
                "a Region whose location is not published",
                GeoProximityLocation {
                    aws_region: Some("us-gov-west-1".to_string()),
                    ..GeoProximityLocation::default()
                },
                None,
            ),
            (
                "a Local Zone group of a Region of the table",
                GeoProximityLocation {
                    local_zone_group: Some("us-west-2-den-1".to_string()),
                    ..GeoProximityLocation::default()
                },
                Some(oregon),
            ),
            (
                "a Local Zone group of no Region of the table",
                GeoProximityLocation {
                    local_zone_group: Some("xx-south-9-abc-1".to_string()),
                    ..GeoProximityLocation::default()
                },
                None,
            ),
            (
                "coordinates of its own",
                GeoProximityLocation {
                    coordinates: Some(Coordinates {
                        latitude: "-33.86".to_string(),
                        longitude: "151.2".to_string(),
                    }),
                    ..GeoProximityLocation::default()
                },
                Some(Place {
                    latitude: -33.86,
                    longitude: 151.2,
                }),
            ),
            (
                "coordinates that are no numbers",
                GeoProximityLocation {
                    coordinates: Some(Coordinates {
                        latitude: "north".to_string(),
                        longitude: "east".to_string(),
                    }),
                    ..GeoProximityLocation::default()
                },
                None,
            ),
        ];
        for (case, location, expected) in rows {
            let placed = stated_place(&with(location));
            assert_eq!(
                placed, expected,
                "case {case:?}: expected {expected:?}, got {placed:?}"
            );
        }
    }

    /// RULE: the distance between two places is the distance over the surface of the Earth, so a
    /// place is no distance from itself and two far-apart Regions are far apart.
    #[test]
    fn the_distance_between_two_places_is_measured_over_the_globe() {
        let oregon = region_place("us-west-2").expect("the table holds Oregon");
        let frankfurt = region_place("eu-central-1").expect("the table holds Frankfurt");
        let virginia = region_place("us-east-1").expect("the table holds Northern Virginia");
        assert!(
            great_circle_km(oregon, oregon) < 1.0,
            "a place is no distance from itself, got {}",
            great_circle_km(oregon, oregon)
        );
        assert!(
            great_circle_km(oregon, virginia) < great_circle_km(oregon, frankfurt),
            "Oregon is nearer Northern Virginia ({} km) than Frankfurt ({} km)",
            great_circle_km(oregon, virginia),
            great_circle_km(oregon, frankfurt)
        );
        assert!(
            (great_circle_km(oregon, frankfurt) - great_circle_km(frankfurt, oregon)).abs() < 1.0,
            "the distance is the same measured either way"
        );
    }

    /// RULE: a positive bias leaves a resource effectively nearer by a share of the globe's own
    /// scale, a negative one farther away by it, and no bias leaves the distance as it is.
    #[test]
    fn a_bias_scales_how_far_away_a_resource_is() {
        // (case, the bias, the kilometres the biased distance must lie between)
        let rows: &[(&str, Option<i32>, f64, f64)] = &[
            ("no bias at all", None, 999.0, 1001.0),
            ("a bias of zero", Some(0), 999.0, 1001.0),
            ("the widest expansion", Some(99), -5400.0, -5200.0),
            ("a moderate expansion", Some(50), -2300.0, -2100.0),
            ("a moderate shrink", Some(-50), 4100.0, 4300.0),
            ("the widest shrink", Some(-99), 7200.0, 7400.0),
            ("a bias past the modelled range", Some(1000), -5400.0, -5200.0),
            ("a bias below the modelled range", Some(-1000), 7200.0, 7400.0),
        ];
        for (case, bias, at_least, at_most) in rows {
            let biased = biased_km(1000.0, *bias);
            assert!(
                biased >= *at_least && biased <= *at_most,
                "case {case:?}: expected {at_least}..{at_most} km, got {biased}"
            );
        }
        assert!(
            biased_km(1000.0, Some(10)) < biased_km(1000.0, Some(5)),
            "a wider expansion leaves a resource nearer than a narrower one"
        );
    }

    /// RULE: the member of a geoproximity group that answers is the one whose place is nearest
    /// the querier, bias applied, and a querier that cannot be placed chooses no member at all.
    #[test]
    fn the_nearest_place_to_the_querier_answers() {
        let near = with(GeoProximityLocation {
            aws_region: Some("us-west-2".to_string()),
            ..GeoProximityLocation::default()
        });
        let far = with(GeoProximityLocation {
            aws_region: Some("ap-southeast-2".to_string()),
            ..GeoProximityLocation::default()
        });
        let far_but_biased = with(GeoProximityLocation {
            aws_region: Some("us-east-2".to_string()),
            bias: Some(99),
            ..GeoProximityLocation::default()
        });
        let group: Vec<&ResourceRecordSet> = vec![&far, &near];
        let answered = nearest_member(&group, region_place("us-west-1"))
            .and_then(|record| record.geo_proximity_location.as_ref())
            .and_then(|location| location.aws_region.clone());
        assert_eq!(
            answered,
            Some("us-west-2".to_string()),
            "a querier in Northern California is answered by the Oregon member, got {answered:?}"
        );
        let answered = nearest_member(&group, region_place("ap-southeast-1"))
            .and_then(|record| record.geo_proximity_location.as_ref())
            .and_then(|location| location.aws_region.clone());
        assert_eq!(
            answered,
            Some("ap-southeast-2".to_string()),
            "a querier in Singapore is answered by the Sydney member, got {answered:?}"
        );
        let biased: Vec<&ResourceRecordSet> = vec![&near, &far_but_biased];
        let answered = nearest_member(&biased, region_place("us-west-1"))
            .and_then(|record| record.geo_proximity_location.as_ref())
            .and_then(|location| location.bias);
        assert_eq!(
            answered,
            Some(99),
            "an expanded location a continent away reaches the querier first, got {answered:?}"
        );
        assert!(
            nearest_member(&group, None).is_none(),
            "a querier that cannot be placed chooses no member"
        );
        let unplaceable = with(GeoProximityLocation {
            aws_region: Some("us-iso-east-1".to_string()),
            ..GeoProximityLocation::default()
        });
        assert!(
            nearest_member(&[&unplaceable], region_place("us-west-1")).is_none(),
            "a group whose only member states no place this service holds chooses none"
        );
    }
}
