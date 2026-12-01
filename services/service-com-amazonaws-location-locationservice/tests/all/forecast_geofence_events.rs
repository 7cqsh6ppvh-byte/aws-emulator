// SPDX-License-Identifier: CC0-1.0

//! `ForecastGeofenceEvents`: what the geofences a collection HOLDS forecast for a
//! device state a request describes.
//!
//! RULE: a forecast reads every geofence stored in the named collection and reports,
//! for each one whose boundary the device can reach within the forecast's time
//! horizon at its reported speed, the crossing that reach is — `EXIT` for a device
//! inside it, `ENTER` for a device outside it, each with the instant it is forecast
//! to cross — and, for a geofence whose boundary the device cannot reach, `IDLE` when
//! the device is inside it and no event at all when it is outside it; a request
//! naming no speed or no time horizon is the containment check the model documents,
//! which reports `IDLE` for the geofences the device is inside and nothing else.
//! Every event carries the distance from the device to the nearest point of that
//! geofence's boundary, stated in the request's `DistanceUnit`, and the events are
//! paged in the collection's `GeofenceId` order under a cursor this service minted.
//!
//! The members and their defaults come from the model
//! (`smithy_query(query="operation",operation="ForecastGeofenceEvents")`):
//! `DistanceUnit` defaults to `Kilometers` and `SpeedUnit` to `KilometersPerHour`,
//! the two must measure in one measurement system, `MaxResults` is `range 1..20` and
//! defaults to 20, and `ForecastedEvent` reports `EventId` (a `Uuid`), `GeofenceId`,
//! `IsDeviceInGeofence`, `NearestDistance`, `EventType` (one of `ENTER`, `EXIT`,
//! `IDLE`), an optional `ForecastedBreachTime` and the geofence's
//! `GeofenceProperties`.
//!
//! The tables span what the rule generalises over: the geometry member a geofence is
//! drawn with (circle, polygon), where the device stands (inside, within reach,
//! beyond reach), how far the horizon looks ahead, which units the request measures
//! in, how many events a page carries, and which part of a request is malformed.
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine: a geofence a forecast reports on
//! was read from the store, not echoed back from the forecast's own request.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, emulator, millis_of, Answer};

/// The length in metres of one degree of arc on the Earth, which at the equator is
/// one degree of longitude as well as one of latitude.
///
/// The expectations below are written against this rather than against the service's
/// own arc, so a case states the ground it means in metres. The figure is the mean
/// Earth radius' degree (6 371 008.8 m × π / 180).
const METRES_PER_DEGREE: f64 = 111_195.0;

/// How far a distance assertion may be from the ground it names: the forecast
/// measures a great-circle arc and these cases name a round number of degrees, so a
/// few tens of metres over tens of kilometres is agreement.
const TOLERANCE_METRES: f64 = 60.0;

/// The speed every moving case reports, in kilometres per hour: 36 km/h is 10 m/s,
/// so a horizon of one minute reaches 600 m.
const SPEED_KMH: f64 = 36.0;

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

/// The collection's own `CreateTime`, a server-stamped instant every timestamp a
/// forecast reports must fall after.
async fn collection_create_millis(router: &MultiServiceRouter, collection: &str) -> i64 {
    let described = call(
        router,
        "GET",
        &format!("/geofencing/v0/collections/{collection}"),
        None,
    )
    .await;
    assert_eq!(
        described.status, 200,
        "DescribeGeofenceCollection {collection:?} must succeed, got {} {:?}",
        described.status, described.body
    );
    millis_of(&described.json(), "CreateTime")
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

async fn forecast(router: &MultiServiceRouter, collection: &str, body: Value) -> Answer {
    call(
        router,
        "POST",
        &format!("/geofencing/v0/collections/{collection}/forecast-geofence-events"),
        Some(body),
    )
    .await
}

/// A circle geofence of `radius` metres centred `degrees_east` of the test's device.
fn circle(degrees_east: f64, radius: f64) -> Value {
    json!({ "Circle": { "Center": [degrees_east, 0.0], "Radius": radius } })
}

/// A square geofence spanning `west..east` in longitude and the same span either side
/// of the equator, listed counter-clockwise as an exterior ring must be.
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

/// The device every case reports: on the equator at the prime meridian, so a degree
/// of longitude and a degree of latitude are the same arc.
fn device_state(speed: Option<f64>) -> Value {
    let mut state = json!({ "Position": [0.0, 0.0] });
    if let Some(speed) = speed {
        state["Speed"] = json!(speed);
    }
    state
}

/// The events of one answer, keyed by `GeofenceId`.
fn events_by_geofence(answer: &Answer) -> Vec<(String, Value)> {
    let body = answer.json();
    let events = body
        .get("ForecastedEvents")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("ForecastedEvents must be a list, got {body}"));
    events
        .iter()
        .map(|event| {
            let id = event
                .get("GeofenceId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every event names its GeofenceId, got {event}"));
            (id.to_string(), event.clone())
        })
        .collect()
}

/// A member of one event, as a string.
fn member_str(event: &Value, member: &str) -> String {
    event
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{member} must be a string in {event}"))
        .to_string()
}

/// The five geofences every classification case is forecast against, with the ground
/// each one's boundary lies at, in metres from the device.
///
/// The ids run in the order the collection stores them, which is the order a page of
/// events is reported in.
fn geofences() -> Vec<(&'static str, Value, bool, f64)> {
    vec![
        // A circle around the device: the device is inside it, 1 000 m from its
        // circumference.
        (
            "a-circle-around-the-device",
            circle(0.0, 1_000.0),
            true,
            1_000.0,
        ),
        // A circle 0.05° east with a 1 km radius: its near edge is that arc less the
        // radius away.
        (
            "b-circle-ahead",
            circle(0.05, 1_000.0),
            false,
            0.05 * METRES_PER_DEGREE - 1_000.0,
        ),
        // The same, a whole degree east: far beyond any horizon these cases look
        // ahead over.
        (
            "c-circle-a-degree-east",
            circle(1.0, 1_000.0),
            false,
            METRES_PER_DEGREE - 1_000.0,
        ),
        // A square around the device, 0.1° to each side.
        (
            "d-square-around-the-device",
            square(-0.1, 0.1, 0.1),
            true,
            0.1 * METRES_PER_DEGREE,
        ),
        // A square whose western side is 0.2° east of the device.
        (
            "e-square-beside-the-device",
            square(0.2, 0.4, 0.1),
            false,
            0.2 * METRES_PER_DEGREE,
        ),
    ]
}

/// Store the table's geofences in `collection`, each through its own request.
async fn store_geofences(router: &MultiServiceRouter, collection: &str) {
    for (geofence_id, geometry, _, _) in geofences() {
        put_geofence(router, collection, geofence_id, geometry).await;
    }
}

/// RULE: the event a geofence contributes is decided by the distance from the device
/// to its boundary against the distance the device can travel within the horizon —
/// a boundary within reach is crossed (`EXIT` from inside, `ENTER` from outside), a
/// boundary beyond reach leaves a device inside `IDLE` and a device outside with no
/// event at all.
#[tokio::test]
async fn a_forecast_classifies_every_stored_geofence_by_what_the_device_can_reach() {
    let router = emulator();
    let collection = "forecast-by-reach";
    create_collection(&router, collection).await;
    store_geofences(&router, collection).await;

    // (case, horizon in minutes, the event each geofence of the table contributes)
    for (case, horizon_minutes, expected) in [
        (
            "a ten-minute horizon reaches 6 km",
            10.0,
            vec![
                ("a-circle-around-the-device", Some("EXIT")),
                ("b-circle-ahead", Some("ENTER")),
                ("c-circle-a-degree-east", None),
                ("d-square-around-the-device", Some("IDLE")),
                ("e-square-beside-the-device", None),
            ],
        ),
        (
            "a two-hour horizon reaches 72 km",
            120.0,
            vec![
                ("a-circle-around-the-device", Some("EXIT")),
                ("b-circle-ahead", Some("ENTER")),
                ("c-circle-a-degree-east", None),
                ("d-square-around-the-device", Some("EXIT")),
                ("e-square-beside-the-device", Some("ENTER")),
            ],
        ),
        (
            "a half-minute horizon reaches 300 m, short of every boundary",
            0.5,
            vec![
                ("a-circle-around-the-device", Some("IDLE")),
                ("b-circle-ahead", None),
                ("c-circle-a-degree-east", None),
                ("d-square-around-the-device", Some("IDLE")),
                ("e-square-beside-the-device", None),
            ],
        ),
    ] {
        let answered = forecast(
            &router,
            collection,
            json!({
                "DeviceState": device_state(Some(SPEED_KMH)),
                "TimeHorizonMinutes": horizon_minutes,
            }),
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: the forecast must be served, got {} {:?}",
            answered.status, answered.body
        );
        let reported = events_by_geofence(&answered);
        let reported_ids: Vec<&str> = reported.iter().map(|(id, _)| id.as_str()).collect();
        let wanted_ids: Vec<&str> = expected
            .iter()
            .filter(|(_, event_type)| event_type.is_some())
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(
            reported_ids, wanted_ids,
            "case {case:?}: expected events for {wanted_ids:?} in GeofenceId order, got {reported_ids:?}"
        );
        for ((geofence_id, _, inside, boundary_metres), (_, event_type)) in
            geofences().into_iter().zip(expected.iter())
        {
            let found = reported
                .iter()
                .find(|(id, _)| id == geofence_id)
                .map(|(_, event)| event.clone());
            let Some(event_type) = event_type else {
                assert!(
                    found.is_none(),
                    "case {case:?}: {geofence_id:?} is beyond reach and outside, so it must \
                     contribute no event, got {found:?}"
                );
                continue;
            };
            let event =
                found.unwrap_or_else(|| panic!("case {case:?}: {geofence_id:?} must be reported"));
            assert_eq!(
                member_str(&event, "EventType"),
                *event_type,
                "case {case:?}: {geofence_id:?} must be {event_type}, got {event}"
            );
            assert_eq!(
                event.get("IsDeviceInGeofence").and_then(Value::as_bool),
                Some(inside),
                "case {case:?}: {geofence_id:?} must report IsDeviceInGeofence {inside}, got {event}"
            );
            let reported_km = event
                .get("NearestDistance")
                .and_then(Value::as_f64)
                .unwrap_or_else(|| panic!("case {case:?}: NearestDistance must be a number in {event}"));
            let expected_km = boundary_metres / 1_000.0;
            assert!(
                (reported_km - expected_km).abs() <= TOLERANCE_METRES / 1_000.0,
                "case {case:?}: {geofence_id:?} must report {expected_km} km to its boundary, \
                 got {reported_km}"
            );
            // A crossing names the instant it is forecast for; staying inside names
            // none, because nothing is forecast to be crossed.
            let breach = event.get("ForecastedBreachTime");
            assert_eq!(
                breach.is_some(),
                *event_type != "IDLE",
                "case {case:?}: {geofence_id:?} ({event_type}) must {} a ForecastedBreachTime, \
                 got {event}",
                if *event_type == "IDLE" { "omit" } else { "carry" }
            );
        }
    }
}

/// RULE: a forecast crossing is timed by the distance to the boundary at the device's
/// speed, so two crossings of one forecast are forecast as far apart in time as the
/// ground between their boundaries takes to cover.
#[tokio::test]
async fn a_forecast_times_each_crossing_by_the_ground_between_the_device_and_it() {
    let router = emulator();
    let collection = "forecast-crossing-times";
    create_collection(&router, collection).await;
    store_geofences(&router, collection).await;
    let created_at = collection_create_millis(&router, collection).await;

    let horizon_minutes = 120.0;
    let answered = forecast(
        &router,
        collection,
        json!({
            "DeviceState": device_state(Some(SPEED_KMH)),
            "TimeHorizonMinutes": horizon_minutes,
        }),
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "the forecast must be served, got {} {:?}",
        answered.status, answered.body
    );
    let reported = events_by_geofence(&answered);

    // 36 km/h is 10 metres a second.
    let metres_per_milli = SPEED_KMH * 1_000.0 / (60.0 * 60.0 * 1_000.0);
    let crossings: Vec<(String, i64, f64)> = geofences()
        .into_iter()
        .filter_map(|(geofence_id, _, _, boundary_metres)| {
            let event = reported
                .iter()
                .find(|(id, _)| id == geofence_id)
                .map(|(_, event)| event.clone())?;
            let breach = event.get("ForecastedBreachTime")?;
            let at = millis_of(&event, "ForecastedBreachTime");
            assert!(
                breach.is_string(),
                "{geofence_id:?}: ForecastedBreachTime is an ISO 8601 string, got {breach}"
            );
            Some((geofence_id.to_string(), at, boundary_metres))
        })
        .collect();
    assert!(
        crossings.len() >= 2,
        "this case needs at least two crossings to compare, got {crossings:?}"
    );

    // Every instant a forecast names lies after the collection was created and
    // within a span far wider than the horizon it looks over: both bounds are
    // instants the SERVICE stamped.
    let generous_window_millis = 60 * 60 * 1_000;
    for (geofence_id, at, _) in &crossings {
        assert!(
            *at > created_at && *at < created_at + generous_window_millis,
            "{geofence_id:?}: a forecast crossing at {at} must lie after the collection's \
             {created_at} and well within the horizon's end"
        );
    }

    // The ground between two boundaries takes the same time to cover whichever
    // geofences they belong to, so the difference between the two crossings is the
    // difference between the two distances at the device's speed.
    for pair in crossings.windows(2) {
        let (first_id, first_at, first_metres) = &pair[0];
        let (second_id, second_at, second_metres) = &pair[1];
        let expected_gap = (second_metres - first_metres) / metres_per_milli;
        let found_gap = (second_at - first_at) as f64;
        assert!(
            (found_gap - expected_gap).abs() <= TOLERANCE_METRES / metres_per_milli,
            "{first_id:?} to {second_id:?}: covering the {} m between their boundaries takes \
             {expected_gap} ms, but the two crossings are {found_gap} ms apart",
            second_metres - first_metres
        );
    }
}

/// RULE: a request that names no speed, or no time horizon, is a containment check:
/// it reports `IDLE` for every geofence the device is inside and nothing else, with
/// no crossing forecast for any of them.
#[tokio::test]
async fn a_request_without_a_speed_or_a_horizon_is_a_containment_check() {
    let router = emulator();
    let collection = "forecast-containment";
    create_collection(&router, collection).await;
    store_geofences(&router, collection).await;

    let containing: Vec<&str> = geofences()
        .into_iter()
        .filter(|(_, _, inside, _)| *inside)
        .map(|(geofence_id, _, _, _)| geofence_id)
        .collect();

    for (case, body) in [
        (
            "no speed, with a horizon",
            json!({ "DeviceState": device_state(None), "TimeHorizonMinutes": 120.0 }),
        ),
        (
            "a speed, with no horizon",
            json!({ "DeviceState": device_state(Some(SPEED_KMH)) }),
        ),
        ("neither", json!({ "DeviceState": device_state(None) })),
        (
            "a standing device, which covers no ground either",
            json!({ "DeviceState": device_state(Some(0.0)), "TimeHorizonMinutes": 120.0 }),
        ),
    ] {
        let answered = forecast(&router, collection, body).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: the containment check must be served, got {} {:?}",
            answered.status, answered.body
        );
        let reported = events_by_geofence(&answered);
        let reported_ids: Vec<&str> = reported.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            reported_ids, containing,
            "case {case:?}: a containment check reports only the geofences the device is \
             inside, expected {containing:?}, got {reported_ids:?}"
        );
        for (geofence_id, event) in &reported {
            assert_eq!(
                member_str(event, "EventType"),
                "IDLE",
                "case {case:?}: {geofence_id:?} must be IDLE in a containment check, got {event}"
            );
            assert_eq!(
                event.get("IsDeviceInGeofence").and_then(Value::as_bool),
                Some(true),
                "case {case:?}: {geofence_id:?} must report the device inside it, got {event}"
            );
            assert!(
                event.get("ForecastedBreachTime").is_none(),
                "case {case:?}: {geofence_id:?} forecasts no crossing, so it names no \
                 ForecastedBreachTime, got {event}"
            );
        }
    }
}

/// RULE: a forecast measures in the units the request named — the documented
/// defaults when it named none — and reports those units back; a request pairing one
/// measurement system's distance unit with the other's speed unit is refused.
#[tokio::test]
async fn a_forecast_measures_in_the_units_the_request_named() {
    let router = emulator();
    let collection = "forecast-units";
    create_collection(&router, collection).await;
    store_geofences(&router, collection).await;

    // One mile is 1 609.344 metres, so a distance in miles is that many times
    // smaller a number than the same distance in kilometres.
    const METRES_PER_MILE: f64 = 1_609.344;

    for (case, units, distance_unit, speed_unit, metres_per_unit) in [
        (
            "no units at all, so the documented defaults",
            json!({}),
            "Kilometers",
            "KilometersPerHour",
            1_000.0,
        ),
        (
            "the metric system, named",
            json!({ "DistanceUnit": "Kilometers", "SpeedUnit": "KilometersPerHour" }),
            "Kilometers",
            "KilometersPerHour",
            1_000.0,
        ),
        (
            "the imperial system",
            json!({ "DistanceUnit": "Miles", "SpeedUnit": "MilesPerHour" }),
            "Miles",
            "MilesPerHour",
            METRES_PER_MILE,
        ),
    ] {
        let mut body = json!({
            "DeviceState": device_state(Some(SPEED_KMH)),
            "TimeHorizonMinutes": 0.5,
        });
        for (member, value) in units.as_object().expect("the table's units are an object") {
            body[member] = value.clone();
        }
        let answered = forecast(&router, collection, body).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: the forecast must be served, got {} {:?}",
            answered.status, answered.body
        );
        let reported = answered.json();
        assert_eq!(
            reported.get("DistanceUnit").and_then(Value::as_str),
            Some(distance_unit),
            "case {case:?}: the answer states the distance unit it measured in, got {reported}"
        );
        assert_eq!(
            reported.get("SpeedUnit").and_then(Value::as_str),
            Some(speed_unit),
            "case {case:?}: the answer states the speed unit it measured in, got {reported}"
        );
        // The circle around the device lies 1 000 m from it however the request asks
        // for that distance.
        let (_, event) = events_by_geofence(&answered)
            .into_iter()
            .find(|(id, _)| id == "a-circle-around-the-device")
            .unwrap_or_else(|| panic!("case {case:?}: the surrounding circle must be reported"));
        let found = event
            .get("NearestDistance")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| panic!("case {case:?}: NearestDistance must be a number"));
        let expected = 1_000.0 / metres_per_unit;
        assert!(
            (found - expected).abs() <= TOLERANCE_METRES / metres_per_unit,
            "case {case:?}: 1 000 m is {expected} {distance_unit}, got {found}"
        );
    }

    for (case, distance_unit, speed_unit, required_distance_unit) in [
        (
            "a metric distance with an imperial speed",
            "Kilometers",
            "MilesPerHour",
            "Miles",
        ),
        (
            "an imperial distance with a metric speed",
            "Miles",
            "KilometersPerHour",
            "Kilometers",
        ),
    ] {
        let refused = forecast(
            &router,
            collection,
            json!({
                "DeviceState": device_state(Some(SPEED_KMH)),
                "TimeHorizonMinutes": 10.0,
                "DistanceUnit": distance_unit,
                "SpeedUnit": speed_unit,
            }),
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: mismatched measurement systems are refused, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {:?}",
            refused.body
        );
        // The sentence states the value the distance unit would have had to carry for
        // the speed unit the request named, and the speed unit it named.
        let expected = format!(
            "'DistanceUnit' must have value {required_distance_unit} when 'SpeedUnit' \
             has value {speed_unit}."
        );
        assert_eq!(
            refused.message(),
            expected,
            "case {case:?}: expected message {expected:?}, got {:?}",
            refused.message()
        );
        // The two units have to agree, so no single input field is at fault and the
        // refusal names none: the member the model requires carries no entry.
        let entries = refused
            .json()
            .get("fieldList")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the body carries the modelled fieldList"));
        assert!(
            entries.is_empty(),
            "case {case:?}: a rule spanning two members blames no field, got {entries:?}"
        );
    }
}

/// RULE: the events of one forecast are paged in `GeofenceId` order under a cursor
/// this service minted, `MaxResults` events to a page, and the last page names no
/// cursor.
#[tokio::test]
async fn a_forecast_pages_its_events_in_geofence_id_order() {
    let router = emulator();
    let collection = "forecast-paging";
    create_collection(&router, collection).await;
    // Five circles around the device, so every one of them contributes an event and
    // the pages span the whole collection.
    let stored: Vec<String> = (1..=5).map(|index| format!("ring-{index}")).collect();
    for (index, geofence_id) in stored.iter().enumerate() {
        let radius = 1_000.0 * (index as f64 + 1.0);
        put_geofence(&router, collection, geofence_id, circle(0.0, radius)).await;
    }

    for (case, page_size) in [
        ("one event to a page", Some(1)),
        ("two events to a page", Some(2)),
        ("the whole collection in one page", Some(5)),
        ("the documented default page size", None),
    ] {
        let mut walked: Vec<String> = Vec::new();
        let mut next_token: Option<String> = None;
        // Bounded so a cursor that never advanced cannot loop: a page carries at
        // least one event, so the walk is over in at most this many requests.
        for _ in 0..=stored.len() {
            let mut body = json!({ "DeviceState": device_state(None) });
            if let Some(page_size) = page_size {
                body["MaxResults"] = json!(page_size);
            }
            if let Some(token) = &next_token {
                body["NextToken"] = json!(token);
            }
            let answered = forecast(&router, collection, body).await;
            assert_eq!(
                answered.status, 200,
                "case {case:?}: a page must be served, got {} {:?}",
                answered.status, answered.body
            );
            let page = events_by_geofence(&answered);
            if let Some(page_size) = page_size {
                assert!(
                    page.len() <= page_size as usize,
                    "case {case:?}: a page carries at most {page_size} events, got {}",
                    page.len()
                );
            }
            walked.extend(page.into_iter().map(|(id, _)| id));
            next_token = answered
                .json()
                .get("NextToken")
                .and_then(Value::as_str)
                .map(str::to_string);
            if next_token.is_none() {
                break;
            }
        }
        assert_eq!(
            next_token, None,
            "case {case:?}: the walk must end on a page naming no cursor"
        );
        assert_eq!(
            walked, stored,
            "case {case:?}: the pages together report every geofence once, in GeofenceId order"
        );
    }
}

/// RULE: a `NextToken` this service did not mint names no page, so it is refused
/// rather than read as one.
#[tokio::test]
async fn a_forecast_refuses_a_pagination_token_it_never_issued() {
    let router = emulator();
    let collection = "forecast-tokens";
    create_collection(&router, collection).await;
    store_geofences(&router, collection).await;

    for (case, token) in [
        ("a client-invented string", "not-a-token"),
        (
            "a cursor another list operation of this service mints",
            "geofence-collections:a-collection",
        ),
        ("a geofence id on its own", "a-circle-around-the-device"),
        (
            "this operation's own tag naming no page",
            "forecast-geofence-events:",
        ),
    ] {
        let refused = forecast(
            &router,
            collection,
            json!({
                "DeviceState": device_state(None),
                "NextToken": token,
            }),
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: an unissued token is refused, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {:?}",
            refused.body
        );
        assert_eq!(
            refused.message(),
            UNREADABLE_TOKEN_SENTENCE,
            "case {case:?}: expected the unreadable-cursor sentence, got {:?}",
            refused.message()
        );
        let field = refused
            .json()
            .get("fieldList")
            .and_then(Value::as_array)
            .and_then(|entries| entries.first().cloned())
            .unwrap_or_else(|| panic!("case {case:?}: the refusal names the member it is about"));
        assert_eq!(
            field.get("name").and_then(Value::as_str),
            Some("NextToken"),
            "case {case:?}: the refusal is about the cursor, got {field}"
        );
    }

    // The sentence is the service's, not this operation's: another paginated read
    // handed a cursor it never issued states the same one.
    let listed = call(
        &router,
        "POST",
        "/geofencing/v0/list-collections",
        Some(json!({ "NextToken": "not-a-token" })),
    )
    .await;
    assert_eq!(
        listed.status, 400,
        "ListGeofenceCollections must refuse an unissued cursor too, got {} {:?}",
        listed.status, listed.body
    );
    assert_eq!(
        listed.message(),
        UNREADABLE_TOKEN_SENTENCE,
        "every paginated read of this service states one sentence for an unreadable \
         cursor, got {:?}",
        listed.message()
    );
}

/// The `ValidationException` message a cursor this service never issued draws, which
/// is recorded behaviour of `ForecastGeofenceEvents`.
const UNREADABLE_TOKEN_SENTENCE: &str = "'NextToken' must be a valid token.";

/// RULE: a forecast is about the geofences of a collection this service holds, so a
/// name no collection is stored under is the resource-not-found refusal every read of
/// this service states, and a device position outside the WGS 84 domain is refused as
/// the bad input it is.
#[tokio::test]
async fn a_forecast_refuses_an_unknown_collection_and_an_impossible_position() {
    let router = emulator();
    let collection = "forecast-refusals";
    create_collection(&router, collection).await;

    for (case, name) in [
        ("a name nothing was created under", "no-such-collection"),
        ("another one", "forecast-refusals-2"),
    ] {
        let refused = forecast(
            &router,
            name,
            json!({ "DeviceState": device_state(None) }),
        )
        .await;
        assert_eq!(
            refused.status, 404,
            "case {case:?}: an unknown collection is not found, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected a ResourceNotFoundException, got {:?}",
            refused.body
        );
        assert_eq!(
            refused.message(),
            format!("Geofence collection not found: {name}."),
            "case {case:?}: the refusal names the collection the request asked about"
        );
    }

    for (case, position) in [
        ("a longitude past the meridian", json!([181.0, 0.0])),
        ("a latitude past the pole", json!([0.0, 91.0])),
        ("both", json!([-200.0, -95.0])),
    ] {
        let refused = forecast(
            &router,
            collection,
            json!({ "DeviceState": { "Position": position } }),
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: a position outside the WGS 84 domain is refused, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {:?}",
            refused.body
        );
    }
}

/// RULE: a forecast reports the stored geofence's own properties, and mints a fresh
/// `Uuid` `EventId` for every event it reports.
#[tokio::test]
async fn every_forecasted_event_carries_the_geofences_properties_and_its_own_id() {
    let router = emulator();
    let collection = "forecast-event-identity";
    create_collection(&router, collection).await;
    // Two geofences around the device: one carrying properties, one without.
    let answered = call(
        &router,
        "PUT",
        &format!("/geofencing/v0/collections/{collection}/geofences/with-properties"),
        Some(json!({
            "Geometry": circle(0.0, 1_000.0),
            "GeofenceProperties": { "Owner": "fleet-7", "Kind": "depot" },
        })),
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "the geofence carrying properties must be stored, got {} {:?}",
        answered.status, answered.body
    );
    put_geofence(&router, collection, "without-properties", circle(0.0, 2_000.0)).await;

    let forecasted = forecast(
        &router,
        collection,
        json!({ "DeviceState": device_state(None) }),
    )
    .await;
    assert_eq!(
        forecasted.status, 200,
        "the forecast must be served, got {} {:?}",
        forecasted.status, forecasted.body
    );
    let reported = events_by_geofence(&forecasted);
    assert_eq!(
        reported.len(),
        2,
        "both geofences enclose the device, so both are reported, got {reported:?}"
    );

    for (geofence_id, event) in &reported {
        let event_id = member_str(event, "EventId");
        assert!(
            is_uuid(&event_id),
            "{geofence_id:?}: EventId {event_id:?} must have the modelled Uuid form"
        );
        let properties = event.get("GeofenceProperties");
        if geofence_id == "with-properties" {
            assert_eq!(
                properties,
                Some(&json!({ "Owner": "fleet-7", "Kind": "depot" })),
                "{geofence_id:?}: the stored properties are reported, got {properties:?}"
            );
        } else {
            assert!(
                properties.is_none(),
                "{geofence_id:?}: a geofence stored without properties reports none, got \
                 {properties:?}"
            );
        }
    }

    let ids: Vec<String> = reported
        .iter()
        .map(|(_, event)| member_str(event, "EventId"))
        .collect();
    assert_ne!(
        ids[0], ids[1],
        "two events of one forecast are two events, so each carries its own EventId: {ids:?}"
    );
    // A second forecast is a second set of events, so it mints identifiers of its
    // own rather than reusing the first's.
    let again = forecast(
        &router,
        collection,
        json!({ "DeviceState": device_state(None) }),
    )
    .await;
    let later: Vec<String> = events_by_geofence(&again)
        .iter()
        .map(|(_, event)| member_str(event, "EventId"))
        .collect();
    assert!(
        later.iter().all(|id| !ids.contains(id)),
        "a later forecast mints its own EventIds, got {later:?} after {ids:?}"
    );
}

/// Whether `value` has the form the model's `Uuid` shape requires
/// (`smithy_query(query="shape",shape="Uuid")`: `@pattern
/// ^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$`).
fn is_uuid(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(group, width)| {
                group.len() == width && group.chars().all(|digit| digit.is_ascii_hexdigit())
            })
}
