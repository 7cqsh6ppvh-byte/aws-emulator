// SPDX-License-Identifier: CC0-1.0

//! At what RESOLUTION a forecast states the distance from the device to a geofence.
//!
//! RULE: `ForecastedEvent$NearestDistance` is reported at the resolution this API states a
//! distance to — three decimal places of the response's `DistanceUnit` — rather than at the
//! full precision of the double the distance was computed as.
//!
//! The resolution is a fact of the recorded wire: the model declares the member a `double`
//! with `@range min 0` and fixes no precision
//! (`smithy_query(query="shape",shape="ForecastedEvent")`), so a client that compares,
//! formats, hashes or snapshot-tests the payload — or that thresholds on the distance at the
//! published resolution — reads a number of that shape.
//!
//! The rows span what the rule generalises over: how far the boundary is (a boundary the
//! device stands inside, one a short arc away, one tens of kilometres away and one a whole
//! degree away), the geometry the geofence is drawn with (circle, polygon) and the unit the
//! distance is stated in (both measurement systems). The resolution is the REPORTED unit's,
//! so each row is read in both units and the two readings are held against each other: they
//! must describe the same ground.
//!
//! Every call goes through the shared harness (`crate::harness`), so each distance is read
//! off a geofence the service loaded from its store.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, emulator, Answer};

/// The length in metres of one degree of arc on the Earth, which at the equator is one
/// degree of longitude as well as one of latitude: the mean Earth radius' degree
/// (6 371 008.8 m × π / 180). The rows name the ground they mean in metres through it.
const METRES_PER_DEGREE: f64 = 111_195.0;

/// Metres in one kilometre.
const METRES_PER_KILOMETRE: f64 = 1_000.0;

/// Metres in one international mile, the mile a `Miles` distance is stated in.
const METRES_PER_MILE: f64 = 1_609.344;

/// How many decimal places of its unit a reported distance is stated to.
const REPORTED_DECIMALS: i32 = 3;

/// How far a distance assertion may be from the ground the row names: the forecast measures
/// a great-circle arc while the rows name a round number of degrees, so a few tens of metres
/// over tens of kilometres is agreement.
const TOLERANCE_METRES: f64 = 60.0;

/// How far the two unit readings of ONE geofence may be apart, in metres: each is rounded in
/// its own unit, so half a metre of a kilometre plus half a thousandth of a mile is the whole
/// difference a correct pair can show.
const UNIT_AGREEMENT_METRES: f64 = 2.0;

/// The speed every case reports, in kilometres per hour, and a horizon long enough that every
/// boundary below is within reach — so every stored geofence contributes an event whose
/// distance can be read.
const SPEED_KMH: f64 = 36.0;

/// How far ahead every case looks, in minutes.
const HORIZON_MINUTES: f64 = 10_000.0;

/// One stored geofence, and the ground between the device and its boundary.
struct Row {
    about: &'static str,
    geofence_id: &'static str,
    geometry: Value,
    /// The shortest distance in metres from the device at `[0, 0]` to the nearest point of
    /// that boundary, as the row's own geometry states it.
    boundary_metres: f64,
}

/// The device every case reports: on the equator at the prime meridian, so a degree of
/// longitude and a degree of latitude are the same arc.
fn device_state() -> Value {
    json!({ "Position": [0.0, 0.0], "Speed": SPEED_KMH })
}

/// A circle geofence of `radius` metres centred `degrees_east` of the device.
fn circle(degrees_east: f64, radius: f64) -> Value {
    json!({ "Circle": { "Center": [degrees_east, 0.0], "Radius": radius } })
}

/// A square geofence spanning `west..east` in longitude and the same span either side of the
/// equator, listed counter-clockwise as an exterior ring must be.
fn square(west: f64, east: f64, half_height: f64) -> Value {
    json!({
        "Polygon": [[
            [west, -half_height],
            [east, -half_height],
            [east, half_height],
            [west, half_height],
            [west, -half_height],
        ]]
    })
}

/// The geofences every case of this suite is read against, each with the ground between the
/// device and its boundary.
fn rows() -> Vec<Row> {
    vec![
        Row {
            about: "a circle the device stands inside",
            geofence_id: "a-inside",
            geometry: circle(0.0, 1_234.5),
            boundary_metres: 1_234.5,
        },
        Row {
            about: "a circle whose boundary is a short arc away",
            geofence_id: "b-short-arc",
            geometry: circle(0.0025, 1.0),
            boundary_metres: 0.0025 * METRES_PER_DEGREE - 1.0,
        },
        Row {
            about: "a circle tens of kilometres away",
            geofence_id: "c-tens-of-km",
            geometry: circle(0.1, 500.0),
            boundary_metres: 0.1 * METRES_PER_DEGREE - 500.0,
        },
        Row {
            about: "a circle a whole degree away",
            geofence_id: "d-one-degree",
            geometry: circle(1.0, 100.0),
            boundary_metres: METRES_PER_DEGREE - 100.0,
        },
        Row {
            about: "a polygon the device stands outside",
            geofence_id: "e-polygon",
            geometry: square(0.03, 0.05, 0.01),
            boundary_metres: 0.03 * METRES_PER_DEGREE,
        },
        Row {
            about: "a polygon the device stands inside",
            geofence_id: "f-polygon-around",
            geometry: square(-0.007, 0.007, 0.02),
            boundary_metres: 0.007 * METRES_PER_DEGREE,
        },
    ]
}

async fn create_collection(router: &MultiServiceRouter, name: &str) {
    let answer = call(
        router,
        "POST",
        "/geofencing/v0/collections",
        Some(json!({ "CollectionName": name })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "CreateGeofenceCollection {name:?} must succeed, got {} {:?}",
        answer.status, answer.body
    );
}

async fn put_geofence(
    router: &MultiServiceRouter,
    collection: &str,
    geofence: &str,
    geometry: Value,
) {
    let answer = call(
        router,
        "PUT",
        &format!("/geofencing/v0/collections/{collection}/geofences/{geofence}"),
        Some(json!({ "Geometry": geometry })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "PutGeofence {geofence:?} must succeed, got {} {:?}",
        answer.status, answer.body
    );
}

/// One forecast in `distance_unit`, with the speed unit of the same measurement system.
async fn forecast(router: &MultiServiceRouter, collection: &str, distance_unit: &str) -> Answer {
    let speed_unit = if distance_unit == "Miles" {
        "MilesPerHour"
    } else {
        "KilometersPerHour"
    };
    let answer = call(
        router,
        "POST",
        &format!("/geofencing/v0/collections/{collection}/forecast-geofence-events"),
        Some(json!({
            "DeviceState": device_state(),
            "TimeHorizonMinutes": HORIZON_MINUTES,
            "DistanceUnit": distance_unit,
            "SpeedUnit": speed_unit,
        })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "the forecast in {distance_unit:?} must be served, got {} {:?}",
        answer.status, answer.body
    );
    answer
}

/// Each event's `NearestDistance`, keyed by the geofence it was reported for.
fn distances_by_geofence(answer: &Answer) -> Vec<(String, f64)> {
    let body = answer.json();
    let events = body
        .get("ForecastedEvents")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("the forecast reports its events, got {body}"));
    events
        .iter()
        .map(|event| {
            let geofence_id = event
                .get("GeofenceId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every event names its geofence, got {event}"))
                .to_string();
            let distance = event
                .get("NearestDistance")
                .and_then(Value::as_f64)
                .unwrap_or_else(|| panic!("every event states its distance, got {event}"));
            (geofence_id, distance)
        })
        .collect()
}

/// How many decimals `value` is stated to, up to the resolution under test: the smallest
/// count whose scaling leaves a whole number.
fn decimals_of(value: f64) -> i32 {
    (0..=REPORTED_DECIMALS)
        .find(|places| {
            let scaled = value * 10_f64.powi(*places);
            (scaled - scaled.round()).abs() <= 1e-6
        })
        .unwrap_or(REPORTED_DECIMALS + 1)
}

/// RULE: the distance is stated at three decimal places of the response's unit, in either
/// measurement system, and the two statements of one geofence describe the same ground.
#[tokio::test]
async fn a_forecast_states_its_distance_at_the_services_resolution() {
    let router = emulator();
    let collection = "forecast-distance-resolution";
    create_collection(&router, collection).await;
    for row in rows() {
        put_geofence(&router, collection, row.geofence_id, row.geometry).await;
    }

    // (the unit a reading is stated in, metres in one of its units)
    let units: [(&str, f64); 2] = [
        ("Kilometers", METRES_PER_KILOMETRE),
        ("Miles", METRES_PER_MILE),
    ];
    let mut metres_per_unit_reading: Vec<(&str, Vec<(String, f64)>)> = Vec::new();

    for (distance_unit, metres_per_unit) in units {
        let reported = distances_by_geofence(&forecast(&router, collection, distance_unit).await);
        for row in rows() {
            let case = format!("{} in {distance_unit}", row.about);
            let found = reported
                .iter()
                .find(|(geofence_id, _)| geofence_id == row.geofence_id)
                .map(|(_, distance)| *distance)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the geofence must be forecast against, got {reported:?}")
                });
            let places = decimals_of(found);
            assert!(
                places <= REPORTED_DECIMALS,
                "case {case:?}: a distance is stated to at most {REPORTED_DECIMALS} decimals, \
                 got {found} ({places} decimals)"
            );
            // The reported number is the ground the row names, stated in that unit: the
            // resolution rounds it by at most half a step, and the arc the service measures
            // differs from the row's own degree by no more than the tolerance.
            let expected = row.boundary_metres / metres_per_unit;
            let allowed =
                0.5 * 10_f64.powi(-REPORTED_DECIMALS) + TOLERANCE_METRES / metres_per_unit;
            assert!(
                (found - expected).abs() <= allowed,
                "case {case:?}: expected about {expected} {distance_unit} (within {allowed}), \
                 got {found}"
            );
        }
        metres_per_unit_reading.push((distance_unit, reported));
    }

    // The same geofence read in either system is the same ground, each statement rounded in
    // its own unit: that is what makes the resolution the REPORTED unit's.
    let metric = metres_per_unit_reading
        .iter()
        .find(|(unit, _)| *unit == "Kilometers")
        .map(|(_, reported)| reported.clone())
        .expect("the metric reading");
    let imperial = metres_per_unit_reading
        .iter()
        .find(|(unit, _)| *unit == "Miles")
        .map(|(_, reported)| reported.clone())
        .expect("the imperial reading");
    for (geofence_id, kilometres) in metric {
        let miles = imperial
            .iter()
            .find(|(other, _)| other == &geofence_id)
            .map(|(_, distance)| *distance)
            .unwrap_or_else(|| {
                panic!("case {geofence_id:?}: the geofence must be forecast in both units")
            });
        let metric_metres = kilometres * METRES_PER_KILOMETRE;
        let imperial_metres = miles * METRES_PER_MILE;
        assert!(
            (metric_metres - imperial_metres).abs() <= UNIT_AGREEMENT_METRES,
            "case {geofence_id:?}: the same boundary must be the same ground in either unit, \
             got {metric_metres} m from {kilometres} km and {imperial_metres} m from {miles} mi"
        );
    }
}
