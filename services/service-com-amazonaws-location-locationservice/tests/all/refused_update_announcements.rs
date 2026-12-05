// SPDX-License-Identifier: CC0-1.0

//! What a position update the service REFUSES announces on the event bus: nothing.
//!
//! RULE: an entry of a position-report batch whose `Position` falls outside its axis's
//! WGS 84 domain is reported in that same call's `Errors` with `BatchItemError$Code`
//! `ValidationError` and is neither stored nor evaluated — so it announces no `Location
//! Device Position Event` and no `Location Geofence Event`, and the geofence membership
//! the collection last observed for that device is left exactly as it was; a coordinate
//! ON a domain bound is inside the domain, so it is accepted, stored and announced like
//! any other. A position announcement names ONLY the tracker in `resources`, a crossing
//! names the collection it was evaluated in and the tracker that reported it.
//!
//! Sources: `DevicePositionUpdate$Position` — "The latest device position defined in WGS
//! 84 format: `[X or longitude, Y or latitude]`" — a `@sensitive` `@length 2..2` list of
//! `Double` carrying no `@range` on its members, whose axes are longitude in [-180, 180]
//! and latitude in [-90, 90] degrees; `BatchItemErrorCode`'s `ValidationError` member,
//! "Input fails to satisfy the constraints specified by the service", reported per entry
//! through `BatchUpdateDevicePositionError`; the `CreateTrackerRequest$EventBridgeEnabled`
//! doc for the position `UPDATE` events a tracker announces and for `ENTER`/`EXIT` being
//! "always sent to EventBridge"; and the `BatchEvaluateGeofences` doc for the membership
//! an evaluation leaves behind — "the last geofence that a device was observed within is
//! tracked".
//!
//! The cases differ along what the rule generalises over: which axis is out of domain,
//! the sign of the bound passed and how far past it the coordinate sits (a millionth of
//! a degree, a whole degree, an order of magnitude) and, for the accepted half, each
//! published bound of each axis.
//!
//! Every case drives the production front door — Amazon Location, EventBridge and Amazon
//! SQS mounted on ONE engine ([`crate::harness::emulator_with_event_bus`]) — so what is
//! asserted is the message a client actually receives on a queue a rule targets, not a
//! call into a publisher.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, collect_envelopes, counter_clockwise_ring, emulator_with_event_bus, event_rule, member,
    sqs_queue,
};

/// The `source` and the two `detail-type`s this service announces under, spelled out
/// here rather than imported from the service crate, so a wrong constant in the
/// implementation cannot make this suite pass.
const SOURCE: &str = "aws.geo";
const POSITION_EVENT: &str = "Location Device Position Event";
const GEOFENCE_EVENT: &str = "Location Geofence Event";

/// The `detail.EventType` of a stored position update, and of each crossing.
const UPDATE: &str = "UPDATE";
const ENTER: &str = "ENTER";
const EXIT: &str = "EXIT";

/// The WGS 84 coordinate domain, one row per axis: the axis name a refusal states, that
/// axis's bound in degrees, and the fixed sentence the service states for a coordinate
/// outside it, written out as a LITERAL so the wording is pinned by text rather than
/// re-derived from the implementation's template.
///
/// Source: `DevicePositionUpdate$Position` is documented as "WGS 84 format: `[X or
/// longitude, Y or latitude]`", whose axes are longitude in [-180, 180] degrees and
/// latitude in [-90, 90] degrees.
const AXES: [(&str, f64, &str); 2] = [
    (
        "longitude",
        180.0,
        "longitude must be between -180 and 180 degrees",
    ),
    (
        "latitude",
        90.0,
        "latitude must be between -90 and 90 degrees",
    ),
];

/// The centre of the geofence every case is drawn about, and the half-side of that
/// square in degrees (about 1.1 km).
const CENTRE: [f64; 2] = [-122.33, 47.60];
const HALF: f64 = 0.01;

/// A position well OUTSIDE that square (about 3.7 km east of its centre) and still
/// inside the WGS 84 domain: the valid update that exits the fence.
const OUTSIDE: [f64; 2] = [-122.28, 47.60];

/// The sample instants the cases report positions at. The third is more than the
/// `TimeBased` interval (30 s) past the first, so the tracker stores it.
const T0: &str = "2024-03-04T05:06:07Z";
const T0_PLUS_10S: &str = "2024-03-04T05:06:17Z";
const T0_PLUS_40S: &str = "2024-03-04T05:06:47Z";

/// How far past a bound a refused coordinate of a case sits, and what that overshoot is
/// called: the rule holds whatever the size of the violation, so the rows span a
/// millionth of a degree, a whole degree and an order of magnitude, on both bounds.
fn overshoots(bound: f64) -> Vec<(String, f64)> {
    vec![
        (
            "a millionth of a degree past the max bound".to_string(),
            bound + 0.000_001,
        ),
        (
            "a whole degree past the min bound".to_string(),
            -bound - 1.0,
        ),
        (
            "an order of magnitude past the max bound".to_string(),
            bound * 10.0,
        ),
    ]
}

/// The `[longitude, latitude]` pair that carries `value` on `axis` and a valid
/// coordinate on the other, so only the named axis is ever the reason for a refusal.
fn position_on(axis: &str, value: f64) -> [f64; 2] {
    if axis == "longitude" {
        [value, CENTRE[1]]
    } else {
        [CENTRE[0], value]
    }
}

/// One entry of a `BatchUpdateDevicePosition` batch.
fn update_entry(device: &str, sample_time: &str, position: [f64; 2]) -> Value {
    json!({
        "DeviceId": device,
        "SampleTime": sample_time,
        "Position": [position[0], position[1]],
    })
}

/// `CreateTracker` with EventBridge enabled and `TimeBased` filtering — the mode that
/// evaluates every update it accepts, so a missing evaluation can only be a refusal —
/// answering the `TrackerArn` the service minted.
async fn create_tracker(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = call(
        router,
        "POST",
        "/tracking/v0/trackers",
        Some(json!({
            "TrackerName": name,
            "PositionFiltering": "TimeBased",
            "EventBridgeEnabled": true,
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateTracker {name:?} must succeed, got {} {:?}",
        created.status, created.body
    );
    member(case, &created.json(), "/TrackerArn")
}

/// `CreateGeofenceCollection`, answering the `CollectionArn` a crossing of it names.
async fn create_collection(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = call(
        router,
        "POST",
        "/geofencing/v0/collections",
        Some(json!({ "CollectionName": name })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateGeofenceCollection {name:?} must succeed, got {} {:?}",
        created.status, created.body
    );
    member(case, &created.json(), "/CollectionArn")
}

/// `PutGeofence` for the square the cases are drawn about.
async fn put_geofence(router: &MultiServiceRouter, case: &str, collection: &str, geofence: &str) {
    let stored = call(
        router,
        "PUT",
        &format!("/geofencing/v0/collections/{collection}/geofences/{geofence}"),
        Some(json!({
            "Geometry": { "Polygon": [counter_clockwise_ring(CENTRE[0], CENTRE[1], HALF)] },
        })),
    )
    .await;
    assert_eq!(
        stored.status, 200,
        "case {case:?}: PutGeofence {geofence:?} must succeed, got {} {:?}",
        stored.status, stored.body
    );
}

/// `AssociateTrackerConsumer`: the tracker consumes the collection `consumer_arn` names.
async fn associate(router: &MultiServiceRouter, case: &str, tracker: &str, consumer_arn: &str) {
    let associated = call(
        router,
        "POST",
        &format!("/tracking/v0/trackers/{tracker}/consumers"),
        Some(json!({ "ConsumerArn": consumer_arn })),
    )
    .await;
    assert_eq!(
        associated.status, 200,
        "case {case:?}: AssociateTrackerConsumer must succeed, got {} {:?}",
        associated.status, associated.body
    );
}

/// `BatchUpdateDevicePosition`, which answers 200 whatever any single entry was: a
/// per-entry refusal is reported inside the body.
async fn report(router: &MultiServiceRouter, case: &str, tracker: &str, updates: Value) -> Value {
    let answered = call(
        router,
        "POST",
        &format!("/tracking/v0/trackers/{tracker}/positions"),
        Some(json!({ "Updates": updates })),
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "case {case:?}: BatchUpdateDevicePosition must answer 200, got {} {:?}",
        answered.status, answered.body
    );
    answered.json()
}

/// The `Errors` list of a batch answer.
fn errors(case: &str, body: &Value) -> Vec<Value> {
    body.get("Errors")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected an Errors list, got {body}"))
        .clone()
}

/// What each envelope that arrived IS — its detail type, the device it is about and the
/// crossing or update it states — sorted, so a case compares the whole set it expects
/// against the whole set that arrived whatever order the queue served them in.
fn announced(case: &str, arrived: &[Value]) -> Vec<(String, String, String)> {
    let mut rows: Vec<(String, String, String)> = arrived
        .iter()
        .map(|envelope| {
            (
                member(case, envelope, "/detail-type"),
                member(case, envelope, "/detail/DeviceId"),
                member(case, envelope, "/detail/EventType"),
            )
        })
        .collect();
    rows.sort();
    rows
}

/// The same triples, written as a case expects them.
fn expected(rows: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
    let mut rows: Vec<(String, String, String)> = rows
        .iter()
        .map(|(detail_type, device, event_type)| {
            (
                (*detail_type).to_string(),
                (*device).to_string(),
                (*event_type).to_string(),
            )
        })
        .collect();
    rows.sort();
    rows
}

/// The one envelope of `detail_type` that arrived, or a panic naming the case.
fn only<'a>(case: &str, arrived: &'a [Value], detail_type: &str) -> &'a Value {
    let found: Vec<&Value> = arrived
        .iter()
        .filter(|envelope| envelope["detail-type"] == json!(detail_type))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: exactly one {detail_type:?} must have arrived, got {arrived:?}"
    );
    found[0]
}

/// Every envelope of this service carries its own source, and names in `resources`
/// exactly the resources it is about.
fn assert_envelope(case: &str, envelope: &Value, detail_type: &str, resource_arns: &[&str]) {
    assert_eq!(
        envelope["source"],
        json!(SOURCE),
        "case {case:?}: every announcement carries the service's own source, got {envelope}"
    );
    assert_eq!(
        envelope["detail-type"],
        json!(detail_type),
        "case {case:?}: expected detail type {detail_type:?}, got {envelope}"
    );
    assert_eq!(
        envelope["resources"],
        json!(resource_arns),
        "case {case:?}: the announcement names the resources it is about, got {envelope}"
    );
}

/// Two positions are the same WGS 84 coordinate, within the slack a JSON round trip of
/// an `f64` leaves.
fn same_position(case: &str, what: &str, reported: &Value, wanted: [f64; 2]) {
    let got: Vec<f64> = reported
        .as_array()
        .map(|values| values.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default();
    assert_eq!(
        got.len(),
        2,
        "case {case:?}: {what} must be a WGS 84 pair, got {reported}"
    );
    for (axis, (actual, expected)) in got.iter().zip(wanted.iter()).enumerate() {
        assert!(
            (actual - expected).abs() < 1e-9,
            "case {case:?}: {what} axis {axis} must be {expected}, got {actual}"
        );
    }
}

/// `GetDevicePosition`: what the tracker now holds as the device's last known position.
async fn latest(router: &MultiServiceRouter, case: &str, tracker: &str, device: &str) -> Value {
    let read = call(
        router,
        "GET",
        &format!("/tracking/v0/trackers/{tracker}/devices/{device}/positions/latest"),
        None,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: GetDevicePosition must answer 200, got {} {:?}",
        read.status, read.body
    );
    read.json()
}

/// RULE: an entry refused for a coordinate outside its axis's domain is reported in
/// `Errors` and announces nothing at all — no position event and no crossing — and the
/// membership the collection observed for that device is untouched, so the next VALID
/// update outside the fence is still an exit.
#[tokio::test]
async fn a_refused_coordinate_announces_nothing_and_leaves_the_geofence_membership() {
    for (axis, bound, sentence) in AXES {
        for (overshoot, value) in overshoots(bound) {
            let case = format!("{axis} {overshoot}");
            let bad = position_on(axis, value);

            let router = emulator_with_event_bus();
            let (url, queue_arn) = sqs_queue(&router, &case, "location-events").await;
            event_rule(
                &router,
                &case,
                "location-events",
                &json!({ "source": [SOURCE] }),
                &queue_arn,
            )
            .await;
            let tracker_arn = create_tracker(&router, &case, "fleet").await;
            let collection_arn = create_collection(&router, &case, "zone").await;
            put_geofence(&router, &case, "zone", "yard").await;
            associate(&router, &case, "fleet", &collection_arn).await;

            // The device starts INSIDE the fence: one position update and one entry.
            let answered = report(
                &router,
                &case,
                "fleet",
                json!([update_entry("rover", T0, CENTRE)]),
            )
            .await;
            assert_eq!(
                errors(&case, &answered),
                Vec::<Value>::new(),
                "case {case:?}: the first update is in domain, got {answered}"
            );
            let entered = collect_envelopes(&router, &case, &url, 2).await;
            assert_eq!(
                announced(&case, &entered),
                expected(&[
                    (GEOFENCE_EVENT, "rover", ENTER),
                    (POSITION_EVENT, "rover", UPDATE),
                ]),
                "case {case:?}: entering the fence announces an update and an entry, got \
                 {entered:?}"
            );
            // A position announcement is about the tracker alone; a crossing is about
            // the collection it was evaluated in and the tracker that reported it.
            assert_envelope(
                &case,
                only(&case, &entered, POSITION_EVENT),
                POSITION_EVENT,
                &[&tracker_arn],
            );
            assert_envelope(
                &case,
                only(&case, &entered, GEOFENCE_EVENT),
                GEOFENCE_EVENT,
                &[&collection_arn, &tracker_arn],
            );

            // One batch carrying the refused entry for the device inside the fence and a
            // valid entry for a second device. The valid entry's own announcements are
            // what the case waits for: both entries would be published by the SAME call,
            // so the queue is read only once this batch has certainly travelled the whole
            // path.
            let answered = report(
                &router,
                &case,
                "fleet",
                json!([
                    update_entry("rover", T0_PLUS_10S, bad),
                    update_entry("probe", T0_PLUS_10S, CENTRE),
                ]),
            )
            .await;
            let reported = errors(&case, &answered);
            assert_eq!(
                reported.len(),
                1,
                "case {case:?}: only the out-of-domain entry may be reported, got {answered}"
            );
            assert_eq!(
                reported[0]["DeviceId"],
                json!("rover"),
                "case {case:?}: the reported entry must name the refused device, got {:?}",
                reported[0]
            );
            assert_eq!(
                reported[0]["Error"]["Code"],
                json!("ValidationError"),
                "case {case:?}: a per-entry input failure carries ValidationError, got {:?}",
                reported[0]
            );
            assert_eq!(
                reported[0]["Error"]["Message"],
                json!(sentence),
                "case {case:?}: expected the fixed domain sentence {sentence:?}, got {:?}",
                reported[0]
            );

            let after = collect_envelopes(&router, &case, &url, 2).await;
            assert_eq!(
                announced(&case, &after),
                expected(&[
                    (GEOFENCE_EVENT, "probe", ENTER),
                    (POSITION_EVENT, "probe", UPDATE),
                ]),
                "case {case:?}: the refused entry announces nothing, got {after:?}"
            );

            // Nothing was stored for it either: the device still holds the position of
            // the update that was accepted.
            let held = latest(&router, &case, "fleet", "rover").await;
            same_position(
                &case,
                "the last known position after the refused update",
                &held["Position"],
                CENTRE,
            );

            // And nothing was evaluated for it: the collection still has the device
            // inside the fence, so this valid update OUTSIDE it is an exit. Had the
            // refused coordinate been evaluated, that exit would already have been
            // announced above and this one could not be.
            let answered = report(
                &router,
                &case,
                "fleet",
                json!([update_entry("rover", T0_PLUS_40S, OUTSIDE)]),
            )
            .await;
            assert_eq!(
                errors(&case, &answered),
                Vec::<Value>::new(),
                "case {case:?}: the exiting update is in domain, got {answered}"
            );
            let exited = collect_envelopes(&router, &case, &url, 2).await;
            assert_eq!(
                announced(&case, &exited),
                expected(&[
                    (GEOFENCE_EVENT, "rover", EXIT),
                    (POSITION_EVENT, "rover", UPDATE),
                ]),
                "case {case:?}: leaving the fence announces an update and an exit, got \
                 {exited:?}"
            );
        }
    }
}

/// RULE: a coordinate ON a published bound of its axis is INSIDE the domain, so the
/// entry carrying it is accepted, stored and announced like any other.
#[tokio::test]
async fn a_coordinate_on_a_domain_bound_is_accepted_stored_and_announced() {
    let case = "coordinates on the domain bounds";
    let router = emulator_with_event_bus();
    let (url, queue_arn) = sqs_queue(&router, case, "position-events").await;
    event_rule(
        &router,
        case,
        "position-events",
        &json!({ "source": [SOURCE], "detail-type": [POSITION_EVENT] }),
        &queue_arn,
    )
    .await;
    let tracker_arn = create_tracker(&router, case, "fleet").await;

    // Both published bounds of both axes, one device each, in ONE batch: every entry is
    // on a bound, so every entry is accepted.
    let mut updates = Vec::new();
    let mut wanted: Vec<(String, [f64; 2])> = Vec::new();
    for (axis, bound, _) in AXES {
        for (edge, value) in [("max", bound), ("min", -bound)] {
            let device = format!("{axis}-{edge}");
            let position = position_on(axis, value);
            updates.push(update_entry(&device, T0, position));
            wanted.push((device, position));
        }
    }
    let answered = report(&router, case, "fleet", json!(updates)).await;
    assert_eq!(
        errors(case, &answered),
        Vec::<Value>::new(),
        "case {case:?}: a coordinate on a bound is inside the domain, got {answered}"
    );

    let arrived = collect_envelopes(&router, case, &url, wanted.len()).await;
    assert_eq!(
        announced(case, &arrived),
        expected(
            &wanted
                .iter()
                .map(|(device, _)| (POSITION_EVENT, device.as_str(), UPDATE))
                .collect::<Vec<_>>()
        ),
        "case {case:?}: every accepted entry is announced once, got {arrived:?}"
    );
    for (device, position) in &wanted {
        let envelope = arrived
            .iter()
            .find(|envelope| envelope.pointer("/detail/DeviceId") == Some(&json!(device)))
            .unwrap_or_else(|| {
                panic!("case {case:?}: {device} must be announced, got {arrived:?}")
            });
        assert_envelope(case, envelope, POSITION_EVENT, &[&tracker_arn]);
        same_position(
            case,
            &format!("the position announced for {device}"),
            &envelope["detail"]["Position"],
            *position,
        );
        let held = latest(&router, case, "fleet", device).await;
        same_position(
            case,
            &format!("the position stored for {device}"),
            &held["Position"],
            *position,
        );
    }
}
