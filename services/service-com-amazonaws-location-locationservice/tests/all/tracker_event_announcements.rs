// SPDX-License-Identifier: CC0-1.0

//! What a position update reported to a TRACKER announces, end to end over the wire.
//!
//! RULE: a position update a tracker accepts is announced on the account's default
//! Amazon EventBridge bus under `source` `aws.geo` — one `Location Device Position
//! Event` naming the tracker in `resources`, with `detail.EventType` `UPDATE`, for each
//! sample the tracker STORES, when and only when the tracker was created with
//! `EventBridgeEnabled`, plus one `Location Geofence Event` naming BOTH the geofence
//! collection and that tracker in `resources` per crossing each sample the tracker
//! EVALUATES is, for each collection the tracker consumes through
//! `AssociateTrackerConsumer`, whatever `EventBridgeEnabled` says. Which samples those
//! are is the tracker's `PositionFiltering` mode: `TimeBased` evaluates every update and
//! stores at most one per 30 s interval, while `DistanceBased` and `AccuracyBased` both
//! store and evaluate only a move past their threshold — so a short move across a fence
//! edge under those two crosses nothing at all.
//!
//! Sources: `CreateTrackerRequest$EventBridgeEnabled` — "Whether to enable position
//! `UPDATE` events from this tracker to be sent to EventBridge … You do not need enable
//! this feature to get `ENTER` and `EXIT` events for geofences with this tracker. Those
//! events are always sent to EventBridge"; the `BatchUpdateDevicePosition` doc, for the
//! `PositionFiltering` modes ("location data is stored and evaluated against linked
//! geofence collections only if…") and for what each mode measures; the
//! `AssociateTrackerConsumer` doc, for a tracker's consumption of a collection being
//! what links the two; and the Amazon EventBridge reference for Amazon Location events,
//! for the source, the two detail types and the members of each `detail`.
//!
//! Every case drives the production front door — a `MultiServiceRouter` with Amazon
//! Location, EventBridge and Amazon SQS mounted on ONE engine
//! ([`crate::harness::emulator_with_event_bus`]) — so what is asserted is the message a
//! client actually receives on a queue a rule targets, not a call into a publisher.
//!
//! The cases differ along what the rule generalises over: whether the tracker enables
//! EventBridge, whether it consumes the collection, how many collections it consumes,
//! which `PositionFiltering` mode it applies and whether the move clears that mode's
//! threshold, how many devices and updates one batch carries, and which members a
//! reported position and a stored geofence carry.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    assert_refused, call, collect_envelopes, counter_clockwise_ring, drain_queue,
    emulator_with_event_bus, event_rule, iso_millis, member, sqs_queue,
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

/// The centre of the geofence every case is drawn about, and the half-side of that
/// square in degrees (about 1.1 km, so the fence is comfortably larger than every
/// filter threshold a case tests).
const CENTRE: [f64; 2] = [-122.33, 47.60];
const HALF: f64 = 0.01;

/// The sample instants a case reports positions at, far enough apart that the
/// `TimeBased` interval is not the gate except where a case makes it one.
const T0: &str = "2024-03-04T05:06:07Z";
const T0_PLUS_10S: &str = "2024-03-04T05:06:17Z";
const T0_PLUS_30S: &str = "2024-03-04T05:06:37Z";
const T0_PLUS_HOUR: &str = "2024-03-04T06:06:07Z";

/// Degrees of longitude spanning one metre at the latitude every case is drawn at: the
/// WGS 84 equatorial degree, 111_320 m, narrowed by the cosine of that latitude. A case
/// states its moves in METRES, because the thresholds the service applies are in
/// metres.
fn degrees_per_metre() -> f64 {
    1.0 / (111_320.0 * CENTRE[1].to_radians().cos())
}

/// A position `metres` INSIDE the fence's eastern edge, at the fence's own latitude.
fn inside_by(metres: f64) -> [f64; 2] {
    [CENTRE[0] + HALF - metres * degrees_per_metre(), CENTRE[1]]
}

/// A position `metres` OUTSIDE that same edge: the pair with [`inside_by`] is a move
/// across the boundary of exactly the two distances summed.
fn outside_by(metres: f64) -> [f64; 2] {
    [CENTRE[0] + HALF + metres * degrees_per_metre(), CENTRE[1]]
}

/// A counter-clockwise square geofence geometry of side `2 * HALF` about `centre`.
fn square(centre: [f64; 2]) -> Value {
    json!({ "Polygon": [counter_clockwise_ring(centre[0], centre[1], HALF)] })
}

/// `CreateTracker`, with the `PositionFiltering` mode and the `EventBridgeEnabled`
/// member a case asks for — `None` leaving the member off the request entirely, which
/// is the shape every tracker created before the feature existed has.
async fn create_tracker(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    filtering: &str,
    event_bridge_enabled: Option<bool>,
) -> String {
    let mut body = json!({ "TrackerName": name, "PositionFiltering": filtering });
    if let Some(enabled) = event_bridge_enabled {
        body["EventBridgeEnabled"] = json!(enabled);
    }
    let created = call(router, "POST", "/tracking/v0/trackers", Some(body)).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateTracker {name:?} must succeed, got {} {:?}",
        created.status, created.body
    );
    member(case, &created.json(), "/TrackerArn")
}

/// `CreateGeofenceCollection`, answering the `CollectionArn` the service minted — the
/// ARN a crossing of this collection has to name.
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

/// `PutGeofence` for one geofence, with `properties` when the case gives it any.
async fn put_geofence(
    router: &MultiServiceRouter,
    case: &str,
    collection: &str,
    geofence: &str,
    geometry: &Value,
    properties: Option<Value>,
) {
    let mut body = json!({ "Geometry": geometry });
    if let Some(properties) = properties {
        body["GeofenceProperties"] = properties;
    }
    let stored = call(
        router,
        "PUT",
        &format!("/geofencing/v0/collections/{collection}/geofences/{geofence}"),
        Some(body),
    )
    .await;
    assert_eq!(
        stored.status, 200,
        "case {case:?}: PutGeofence {geofence:?} must succeed, got {} {:?}",
        stored.status, stored.body
    );
}

/// `AssociateTrackerConsumer`: the tracker consumes the collection `consumer_arn`
/// names.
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

/// One entry of a `BatchUpdateDevicePosition` batch.
fn update_entry(
    device: &str,
    sample_time: &str,
    position: [f64; 2],
    accuracy: Option<f64>,
    properties: Option<Value>,
) -> Value {
    let mut entry = json!({
        "DeviceId": device,
        "SampleTime": sample_time,
        "Position": position,
    });
    if let Some(horizontal) = accuracy {
        entry["Accuracy"] = json!({ "Horizontal": horizontal });
    }
    if let Some(properties) = properties {
        entry["PositionProperties"] = properties;
    }
    entry
}

/// `BatchUpdateDevicePosition`, which must answer 200 reporting no per-entry failure:
/// a filtered update is NOT a failed one.
async fn report(router: &MultiServiceRouter, case: &str, tracker: &str, updates: Value) {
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
    assert_eq!(
        answered.json()["Errors"],
        json!([]),
        "case {case:?}: an accepted batch reports no per-entry failure, got {:?}",
        answered.body
    );
}

/// One update for one device, reported on its own.
async fn report_one(
    router: &MultiServiceRouter,
    case: &str,
    tracker: &str,
    device: &str,
    sample_time: &str,
    position: [f64; 2],
    accuracy: Option<f64>,
) {
    report(
        router,
        case,
        tracker,
        json!([update_entry(device, sample_time, position, accuracy, None)]),
    )
    .await;
}

/// `GetDevicePosition`: what the tracker now holds as the device's last known position,
/// which is what a filtered update must leave untouched.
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

/// `UpdateTracker` for the members a case states, answering the parsed response.
async fn update_tracker(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    body: Value,
) -> Value {
    let updated = call(
        router,
        "PATCH",
        &format!("/tracking/v0/trackers/{name}"),
        Some(body),
    )
    .await;
    assert_eq!(
        updated.status, 200,
        "case {case:?}: UpdateTracker {name:?} must succeed, got {} {:?}",
        updated.status, updated.body
    );
    updated.json()
}

/// `DescribeTracker`: the tracker as it is now stored.
async fn describe_tracker(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let described = call(router, "GET", &format!("/tracking/v0/trackers/{name}"), None).await;
    assert_eq!(
        described.status, 200,
        "case {case:?}: DescribeTracker {name:?} must succeed, got {} {:?}",
        described.status, described.body
    );
    described.json()
}

/// The `detail` of one envelope, after checking the envelope itself: every
/// announcement of this service carries its own source, the detail type the rule
/// matched and, in `resources`, every resource it is about.
fn detail_of(case: &str, envelope: &Value, detail_type: &str, resource_arns: &[&str]) -> Value {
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
    envelope["detail"].clone()
}

/// Two positions are the same WGS 84 coordinate, within the slack a JSON round trip of
/// an `f64` leaves.
fn same_position(case: &str, what: &str, reported: &Value, expected: [f64; 2]) {
    let got: Vec<f64> = reported
        .as_array()
        .map(|values| values.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default();
    assert_eq!(
        got.len(),
        2,
        "case {case:?}: {what} must be a WGS 84 pair, got {reported}"
    );
    for (axis, (actual, wanted)) in got.iter().zip(expected.iter()).enumerate() {
        assert!(
            (actual - wanted).abs() < 1e-9,
            "case {case:?}: {what} axis {axis} must be {wanted}, got {actual}"
        );
    }
}

/// RULE: a stored update announces a `Location Device Position Event` naming the
/// tracker when and only when that tracker enables EventBridge.
///
/// Each case reports its own batch and then reports one update to a SECOND, always
/// enabled tracker: that announcement is what the case waits for, so a case that
/// expects silence reads the queue only once something has certainly travelled the
/// whole path.
#[tokio::test]
async fn a_stored_update_announces_a_position_event_only_for_an_eventbridge_enabled_tracker() {
    /// The barrier tracker every case reports to last.
    const BARRIER: &str = "barrier-tracker";
    let cases: [(&str, Option<bool>, bool); 3] = [
        ("EventBridgeEnabled true", Some(true), true),
        ("EventBridgeEnabled false", Some(false), false),
        ("EventBridgeEnabled left unset", None, false),
    ];
    for (case, enabled, announced) in cases {
        let router = emulator_with_event_bus();
        let (url, queue_arn) = sqs_queue(&router, case, "position-events").await;
        event_rule(
            &router,
            case,
            "position-events",
            &json!({"source": [SOURCE], "detail-type": [POSITION_EVENT]}),
            &queue_arn,
        )
        .await;
        let tracker_arn = create_tracker(&router, case, "fleet", "TimeBased", enabled).await;
        create_tracker(&router, case, BARRIER, "TimeBased", Some(true)).await;

        // Two devices in one batch, one reporting an accuracy and properties and one
        // reporting neither: every stored sample of the batch is announced.
        report(
            &router,
            case,
            "fleet",
            json!([
                update_entry(
                    "device-a",
                    T0,
                    CENTRE,
                    Some(12.5),
                    Some(json!({"route": "north"}))
                ),
                update_entry("device-b", T0, outside_by(500.0), None, None),
            ]),
        )
        .await;
        report_one(&router, case, BARRIER, "device-z", T0, CENTRE, None).await;

        let mut wanted: Vec<(String, String)> = vec![(BARRIER.to_string(), "device-z".to_string())];
        if announced {
            wanted.push(("fleet".to_string(), "device-a".to_string()));
            wanted.push(("fleet".to_string(), "device-b".to_string()));
        }
        let arrived = collect_envelopes(&router, case, &url, wanted.len()).await;
        let mut got: Vec<(String, String)> = arrived
            .iter()
            .map(|envelope| {
                (
                    member(case, envelope, "/detail/TrackerName"),
                    member(case, envelope, "/detail/DeviceId"),
                )
            })
            .collect();
        got.sort();
        wanted.sort();
        assert_eq!(
            got, wanted,
            "case {case:?}: expected exactly these (tracker, device) announcements, got {arrived:?}"
        );
        if !announced {
            continue;
        }

        // The members of the announcement about the device that reported everything,
        // read against what the tracker stored for the same sample.
        let envelope = arrived
            .iter()
            .find(|envelope| envelope.pointer("/detail/DeviceId") == Some(&json!("device-a")))
            .unwrap_or_else(|| panic!("case {case:?}: device-a must be announced, got {arrived:?}"));
        let detail = detail_of(case, envelope, POSITION_EVENT, &[&tracker_arn]);
        assert_eq!(
            detail["EventType"],
            json!(UPDATE),
            "case {case:?}: a stored sample is an UPDATE, got {detail}"
        );
        same_position(case, "the announced position", &detail["Position"], CENTRE);
        assert_eq!(
            detail["Accuracy"],
            json!({"Horizontal": 12.5}),
            "case {case:?}: the reported accuracy is announced, got {detail}"
        );
        assert_eq!(
            detail["PositionProperties"],
            json!({"route": "north"}),
            "case {case:?}: the reported position properties are announced, got {detail}"
        );
        let stored = latest(&router, case, "fleet", "device-a").await;
        assert_eq!(
            iso_millis(&member(case, &detail, "/SampleTime")),
            iso_millis(&member(case, &stored, "/SampleTime")),
            "case {case:?}: the announced SampleTime is the sample's own, got {detail}"
        );
        assert_eq!(
            iso_millis(&member(case, &detail, "/ReceivedTime")),
            iso_millis(&member(case, &stored, "/ReceivedTime")),
            "case {case:?}: the announced ReceivedTime is the one the service stamped, got {detail}"
        );
        // The announcement about the device that reported neither states neither.
        let bare = arrived
            .iter()
            .find(|envelope| envelope.pointer("/detail/DeviceId") == Some(&json!("device-b")))
            .unwrap_or_else(|| panic!("case {case:?}: device-b must be announced, got {arrived:?}"));
        let bare_detail = detail_of(case, bare, POSITION_EVENT, &[&tracker_arn]);
        assert_eq!(
            bare_detail.get("Accuracy"),
            None,
            "case {case:?}: an update carrying no accuracy announces none, got {bare_detail}"
        );
        assert_eq!(
            bare_detail.get("PositionProperties"),
            None,
            "case {case:?}: an update carrying no properties announces none, got {bare_detail}"
        );
    }
}

/// RULE: a crossing of a collection the tracker consumes is announced whatever
/// `EventBridgeEnabled` says, naming that collection, once per collection consumed.
#[tokio::test]
async fn a_crossing_of_a_consumed_collection_is_announced_whatever_eventbridge_enabled_says() {
    let cases: [(&str, Option<bool>, usize); 4] = [
        ("one consumed collection, EventBridge enabled", Some(true), 1),
        (
            "one consumed collection, EventBridge disabled",
            Some(false),
            1,
        ),
        ("one consumed collection, EventBridge unset", None, 1),
        ("two consumed collections", Some(false), 2),
    ];
    for (case, enabled, collections) in cases {
        let router = emulator_with_event_bus();
        let (url, queue_arn) = sqs_queue(&router, case, "geofence-events").await;
        event_rule(
            &router,
            case,
            "geofence-events",
            &json!({"source": [SOURCE], "detail-type": [GEOFENCE_EVENT]}),
            &queue_arn,
        )
        .await;
        create_tracker(&router, case, "fleet", "TimeBased", enabled).await;
        let tracker_arn = describe_tracker(&router, case, "fleet").await["TrackerArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let mut arns = Vec::new();
        for index in 0..collections {
            let name = format!("collection-{index}");
            let arn = create_collection(&router, case, &name).await;
            put_geofence(
                &router,
                case,
                &name,
                "fence",
                &square(CENTRE),
                Some(json!({"zone": name})),
            )
            .await;
            associate(&router, case, "fleet", &arn).await;
            arns.push((name, arn));
        }

        // In, then out: two crossings per consumed collection.
        report_one(&router, case, "fleet", "device-a", T0, CENTRE, None).await;
        report_one(
            &router,
            case,
            "fleet",
            "device-a",
            T0_PLUS_30S,
            outside_by(500.0),
            None,
        )
        .await;
        let arrived = collect_envelopes(&router, case, &url, 2 * collections).await;
        assert_eq!(
            arrived.len(),
            2 * collections,
            "case {case:?}: expected one ENTER and one EXIT per consumed collection, got \
             {arrived:?}"
        );
        for (name, arn) in &arns {
            let announced: Vec<Value> = arrived
                .iter()
                .filter(|envelope| envelope["resources"] == json!([arn, &tracker_arn]))
                .cloned()
                .collect();
            assert_eq!(
                announced.len(),
                2,
                "case {case:?}: collection {name:?} must be named by both its crossings, got \
                 {arrived:?}"
            );
            let types: Vec<String> = announced
                .iter()
                .map(|envelope| member(case, envelope, "/detail/EventType"))
                .collect();
            assert!(
                types.contains(&ENTER.to_string()) && types.contains(&EXIT.to_string()),
                "case {case:?}: collection {name:?} must announce an ENTER and an EXIT, got \
                 {types:?}"
            );
            let entered = announced
                .iter()
                .find(|envelope| envelope.pointer("/detail/EventType") == Some(&json!(ENTER)))
                .expect("the ENTER was just asserted to be there");
            let detail = detail_of(case, entered, GEOFENCE_EVENT, &[arn, &tracker_arn]);
            assert_eq!(
                detail["GeofenceId"],
                json!("fence"),
                "case {case:?}: the crossed geofence is named, got {detail}"
            );
            assert_eq!(
                detail["DeviceId"],
                json!("device-a"),
                "case {case:?}: the device that crossed is named, got {detail}"
            );
            assert_eq!(
                detail["GeofenceProperties"],
                json!({"zone": name}),
                "case {case:?}: the crossed geofence's own properties are announced, got {detail}"
            );
            same_position(case, "the evaluated position", &detail["Position"], CENTRE);
            assert_eq!(
                iso_millis(&member(case, &detail, "/SampleTime")),
                iso_millis(T0),
                "case {case:?}: the announced SampleTime is the sample's own, got {detail}"
            );
        }
    }
}

/// RULE: a tracker that does not consume the collection announces no crossing of it;
/// the association is what links the two.
///
/// The position `UPDATE` event the same update announces is the barrier: the geofence
/// queue is read only after the update has certainly travelled the whole path.
#[tokio::test]
async fn an_unassociated_tracker_announces_no_crossing_until_it_consumes_the_collection() {
    let case = "a tracker associated only after its first report";
    let router = emulator_with_event_bus();
    let (geofence_url, geofence_arn) = sqs_queue(&router, case, "geofence-events").await;
    event_rule(
        &router,
        case,
        "geofence-events",
        &json!({"source": [SOURCE], "detail-type": [GEOFENCE_EVENT]}),
        &geofence_arn,
    )
    .await;
    let (position_url, position_arn) = sqs_queue(&router, case, "position-events").await;
    event_rule(
        &router,
        case,
        "position-events",
        &json!({"source": [SOURCE], "detail-type": [POSITION_EVENT]}),
        &position_arn,
    )
    .await;
    create_tracker(&router, case, "fleet", "TimeBased", Some(true)).await;
    let tracker_arn = describe_tracker(&router, case, "fleet").await["TrackerArn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let collection_arn = create_collection(&router, case, "zones").await;
    put_geofence(&router, case, "zones", "fence", &square(CENTRE), None).await;

    // Unassociated: the position is stored and announced as an UPDATE, and no crossing
    // is announced for a collection this tracker does not consume.
    report_one(&router, case, "fleet", "device-a", T0, CENTRE, None).await;
    let updates = collect_envelopes(&router, case, &position_url, 1).await;
    assert_eq!(
        updates.len(),
        1,
        "case {case:?}: the stored update must be announced, got {updates:?}"
    );
    let unassociated = drain_queue(&router, case, &geofence_url).await;
    assert!(
        unassociated.is_empty(),
        "case {case:?}: an unassociated tracker announces no crossing, got {unassociated:?}"
    );

    // Associated: the next stored position is evaluated, and entering the geofence is
    // announced — the device's first observation in this collection, however many
    // positions were reported before the association.
    associate(&router, case, "fleet", &collection_arn).await;
    report_one(
        &router,
        case,
        "fleet",
        "device-a",
        T0_PLUS_30S,
        CENTRE,
        None,
    )
    .await;
    let associated = collect_envelopes(&router, case, &geofence_url, 1).await;
    assert_eq!(
        associated.len(),
        1,
        "case {case:?}: the crossing must be announced once the collection is consumed, got \
         {associated:?}"
    );
    let detail = detail_of(
        case,
        &associated[0],
        GEOFENCE_EVENT,
        &[&collection_arn, &tracker_arn],
    );
    assert_eq!(
        detail["EventType"],
        json!(ENTER),
        "case {case:?}: entering the geofence is an ENTER, got {detail}"
    );
    assert_eq!(
        detail["GeofenceId"],
        json!("fence"),
        "case {case:?}: the crossed geofence is named, got {detail}"
    );
    assert_eq!(
        detail.get("GeofenceProperties"),
        None,
        "case {case:?}: a geofence stored without properties announces none, got {detail}"
    );
}

/// RULE: `UpdateTracker` updates the properties the request states and leaves the rest
/// as stored, so flipping `EventBridgeEnabled` is what decides whether the updates that
/// follow are announced — and flipping it back stops them.
#[tokio::test]
async fn updating_the_tracker_decides_whether_the_updates_that_follow_are_announced() {
    let case = "EventBridgeEnabled flipped on, then off, then on again";
    let router = emulator_with_event_bus();
    let (url, queue_arn) = sqs_queue(&router, case, "position-events").await;
    event_rule(
        &router,
        case,
        "position-events",
        &json!({"source": [SOURCE], "detail-type": [POSITION_EVENT]}),
        &queue_arn,
    )
    .await;
    let created = call(
        &router,
        "POST",
        "/tracking/v0/trackers",
        Some(json!({
            "TrackerName": "fleet",
            "PositionFiltering": "TimeBased",
            "EventBridgeEnabled": false,
            "Description": "the fleet",
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateTracker must succeed, got {} {:?}",
        created.status, created.body
    );

    // Disabled: the update is stored and not announced.
    report_one(&router, case, "fleet", "device-a", T0, CENTRE, None).await;

    // Enabled, with every other property left unset and therefore unchanged.
    let updated = update_tracker(
        &router,
        case,
        "fleet",
        json!({ "EventBridgeEnabled": true }),
    )
    .await;
    assert_eq!(
        updated["TrackerName"],
        json!("fleet"),
        "case {case:?}: the update names the tracker, got {updated}"
    );
    assert_eq!(
        updated["TrackerArn"],
        describe_tracker(&router, case, "fleet").await["TrackerArn"],
        "case {case:?}: the update answers the tracker's own ARN, got {updated}"
    );
    let described = describe_tracker(&router, case, "fleet").await;
    assert_eq!(
        (
            described["EventBridgeEnabled"].clone(),
            described["PositionFiltering"].clone(),
            described["Description"].clone()
        ),
        (json!(true), json!("TimeBased"), json!("the fleet")),
        "case {case:?}: only the stated member changes, got {described}"
    );
    report_one(
        &router,
        case,
        "fleet",
        "device-a",
        T0_PLUS_30S,
        CENTRE,
        None,
    )
    .await;

    // Disabled again, together with a second property, so the next update is stored
    // under the new mode and announced not at all.
    update_tracker(
        &router,
        case,
        "fleet",
        json!({ "EventBridgeEnabled": false, "PositionFiltering": "DistanceBased" }),
    )
    .await;
    let described = describe_tracker(&router, case, "fleet").await;
    assert_eq!(
        (
            described["EventBridgeEnabled"].clone(),
            described["PositionFiltering"].clone(),
            described["Description"].clone()
        ),
        (json!(false), json!("DistanceBased"), json!("the fleet")),
        "case {case:?}: both stated members change and the rest stays, got {described}"
    );
    report_one(
        &router,
        case,
        "fleet",
        "device-a",
        T0_PLUS_HOUR,
        outside_by(5_000.0),
        None,
    )
    .await;

    // Enabled once more: this announcement is the barrier the queue is read against,
    // so the two silent updates above are proven silent rather than merely slow.
    update_tracker(
        &router,
        case,
        "fleet",
        json!({ "EventBridgeEnabled": true }),
    )
    .await;
    report_one(
        &router,
        case,
        "fleet",
        "device-a",
        "2024-03-04T07:06:07Z",
        outside_by(10_000.0),
        None,
    )
    .await;

    let arrived = collect_envelopes(&router, case, &url, 2).await;
    let announced: Vec<i64> = arrived
        .iter()
        .map(|envelope| iso_millis(&member(case, envelope, "/detail/SampleTime")))
        .collect();
    assert_eq!(
        announced,
        vec![iso_millis(T0_PLUS_30S), iso_millis("2024-03-04T07:06:07Z")],
        "case {case:?}: only the updates reported while EventBridge was enabled are \
         announced, got {arrived:?}"
    );
}

/// The sentence a retired `PricingPlan` is refused with, as every other write of this
/// service states it (`PricingPlan` doc: "No longer used. If included, the only allowed
/// value is RequestBasedUsage").
const PRICING_PLAN_REFUSAL: &str = "'PricingPlan' must be RequestBasedUsage";

/// RULE: `UpdateTracker` refuses what every write of this service refuses — a name no
/// tracker is stored under with `ResourceNotFoundException`, and one of the
/// `PricingPlan` enum's two retired values with `ValidationException` — and a refused
/// update changes nothing.
#[tokio::test]
async fn updating_a_tracker_is_refused_for_an_unknown_name_and_a_retired_pricing_plan() {
    let case = "an update of a tracker no name is stored under";
    let router = emulator_with_event_bus();
    create_tracker(&router, case, "fleet", "TimeBased", Some(false)).await;

    // A name no tracker is stored under, including the one a delete would free: the
    // shared not-found sentence of this service, carrying the name the request asked
    // about.
    for unknown in ["absent", "fleet.2", "Fleet"] {
        let refused = call(
            &router,
            "PATCH",
            &format!("/tracking/v0/trackers/{unknown}"),
            Some(json!({ "EventBridgeEnabled": true })),
        )
        .await;
        assert_refused(
            case,
            &refused,
            404,
            "ResourceNotFoundException",
            &format!("Tracker not found: {unknown}."),
        );
    }

    // The enum's two retired values (`smithy_query shape=PricingPlan`), refused before
    // anything is written.
    for plan in ["MobileAssetManagement", "MobileAssetTracking"] {
        let refused = call(
            &router,
            "PATCH",
            "/tracking/v0/trackers/fleet",
            Some(json!({ "PricingPlan": plan, "PositionFiltering": "DistanceBased" })),
        )
        .await;
        assert_refused(
            case,
            &refused,
            400,
            "ValidationException",
            PRICING_PLAN_REFUSAL,
        );
        let body = refused.json();
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("FieldValidationFailed"),
            "case {plan:?}: expected reason FieldValidationFailed, got {body}"
        );
        assert_eq!(
            body.get("fieldList")
                .and_then(Value::as_array)
                .map(|entries| entries
                    .iter()
                    .map(|entry| (
                        entry.get("name").and_then(Value::as_str).unwrap_or_default(),
                        entry
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                    ))
                    .collect::<Vec<_>>()),
            Some(vec![("PricingPlan", PRICING_PLAN_REFUSAL)]),
            "case {plan:?}: fieldList must name the offending member and repeat the \
             sentence, got {body}"
        );
    }

    // A refused update changed nothing: the member the retired plan came with is not
    // applied either.
    let described = describe_tracker(&router, case, "fleet").await;
    assert_eq!(
        (
            described["EventBridgeEnabled"].clone(),
            described["PositionFiltering"].clone()
        ),
        (json!(false), json!("TimeBased")),
        "case {case:?}: a refused update must leave the tracker as stored, got {described}"
    );
}

/// One case of the filter table: the mode the tracker applies, the two updates reported
/// to it, whether the second one is STORED and whether it is EVALUATED against the
/// consumed collection — which, for `TimeBased`, are not the same answer.
struct FilterCase {
    case: &'static str,
    filtering: &'static str,
    /// `(SampleTime, Position, Accuracy)` of the update that puts the device inside.
    first: (&'static str, [f64; 2], Option<f64>),
    /// The same, for the update that would take it back out.
    second: (&'static str, [f64; 2], Option<f64>),
    second_stored: bool,
    second_evaluated: bool,
}

/// RULE: an update a tracker's `PositionFiltering` mode drops is not stored and
/// announces no position `UPDATE` event; it crosses no geofence either under the two
/// modes that gate evaluation on the same movement — while `TimeBased`, which bounds
/// only the storing, still announces the crossing an unstored update is.
///
/// Each case reports a third update that every mode stores, so the queues are read only
/// after something has certainly travelled the whole path: an update that was not
/// evaluated shows as the EXIT being announced for the THIRD position rather than the
/// second.
#[tokio::test]
async fn a_filtered_update_is_stored_and_evaluated_only_as_its_mode_allows() {
    // The third update of every case: an hour later, kilometres away, which no
    // documented mode filters.
    let third_position = outside_by(5_000.0);
    let cases = [
        FilterCase {
            case: "TimeBased, a sample inside the 30 s interval",
            filtering: "TimeBased",
            first: (T0, inside_by(10.0), None),
            second: (T0_PLUS_10S, outside_by(10.0), None),
            second_stored: false,
            second_evaluated: true,
        },
        FilterCase {
            case: "TimeBased, a sample at the 30 s interval",
            filtering: "TimeBased",
            first: (T0, inside_by(10.0), None),
            second: (T0_PLUS_30S, outside_by(10.0), None),
            second_stored: true,
            second_evaluated: true,
        },
        FilterCase {
            case: "DistanceBased, a 20 m move across the fence edge",
            filtering: "DistanceBased",
            first: (T0, inside_by(10.0), None),
            second: (T0_PLUS_30S, outside_by(10.0), None),
            second_stored: false,
            second_evaluated: false,
        },
        FilterCase {
            case: "DistanceBased, a 50 m move across the fence edge",
            filtering: "DistanceBased",
            first: (T0, inside_by(10.0), None),
            second: (T0_PLUS_30S, outside_by(40.0), None),
            second_stored: true,
            second_evaluated: true,
        },
        FilterCase {
            case: "AccuracyBased, a 20 m move inside the summed 50 m accuracy",
            filtering: "AccuracyBased",
            first: (T0, inside_by(10.0), Some(25.0)),
            second: (T0_PLUS_30S, outside_by(10.0), Some(25.0)),
            second_stored: false,
            second_evaluated: false,
        },
        FilterCase {
            case: "AccuracyBased, a 20 m move past the summed 10 m accuracy",
            filtering: "AccuracyBased",
            first: (T0, inside_by(10.0), Some(5.0)),
            second: (T0_PLUS_30S, outside_by(10.0), Some(5.0)),
            second_stored: true,
            second_evaluated: true,
        },
    ];
    for row in cases {
        let case = row.case;
        let router = emulator_with_event_bus();
        let (geofence_url, geofence_arn) = sqs_queue(&router, case, "geofence-events").await;
        event_rule(
            &router,
            case,
            "geofence-events",
            &json!({"source": [SOURCE], "detail-type": [GEOFENCE_EVENT]}),
            &geofence_arn,
        )
        .await;
        let (position_url, position_arn) = sqs_queue(&router, case, "position-events").await;
        event_rule(
            &router,
            case,
            "position-events",
            &json!({"source": [SOURCE], "detail-type": [POSITION_EVENT]}),
            &position_arn,
        )
        .await;
        create_tracker(&router, case, "fleet", row.filtering, Some(true)).await;
        let tracker_arn = describe_tracker(&router, case, "fleet").await["TrackerArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let collection_arn = create_collection(&router, case, "zones").await;
        put_geofence(&router, case, "zones", "fence", &square(CENTRE), None).await;
        associate(&router, case, "fleet", &collection_arn).await;

        let (first_time, first_position, first_accuracy) = row.first;
        report_one(
            &router,
            case,
            "fleet",
            "device-a",
            first_time,
            first_position,
            first_accuracy,
        )
        .await;
        let (second_time, second_position, second_accuracy) = row.second;
        report_one(
            &router,
            case,
            "fleet",
            "device-a",
            second_time,
            second_position,
            second_accuracy,
        )
        .await;

        // What the tracker holds after the second update is the proof of whether it was
        // stored at all: a filtered update leaves the device's last known position
        // where it was.
        let held = latest(&router, case, "fleet", "device-a").await;
        let expected_held = if row.second_stored {
            second_position
        } else {
            first_position
        };
        same_position(case, "the last known position", &held["Position"], expected_held);

        report_one(
            &router,
            case,
            "fleet",
            "device-a",
            T0_PLUS_HOUR,
            third_position,
            Some(1.0),
        )
        .await;

        // One UPDATE per stored sample: two when the second was filtered, three when it
        // was stored.
        let expected_updates = if row.second_stored { 3 } else { 2 };
        let updates = collect_envelopes(&router, case, &position_url, expected_updates).await;
        assert_eq!(
            updates.len(),
            expected_updates,
            "case {case:?}: expected {expected_updates} position announcements, got {updates:?}"
        );

        // Two crossings either way — into the fence and out of it — but the EXIT is
        // announced for the position that was actually stored.
        let crossings = collect_envelopes(&router, case, &geofence_url, 2).await;
        assert_eq!(
            crossings.len(),
            2,
            "case {case:?}: expected one ENTER and one EXIT, got {crossings:?}"
        );
        let exited = crossings
            .iter()
            .find(|envelope| envelope.pointer("/detail/EventType") == Some(&json!(EXIT)))
            .unwrap_or_else(|| panic!("case {case:?}: the EXIT must be announced, got {crossings:?}"));
        let detail = detail_of(
            case,
            exited,
            GEOFENCE_EVENT,
            &[&collection_arn, &tracker_arn],
        );
        let exit_position = if row.second_evaluated {
            second_position
        } else {
            third_position
        };
        same_position(
            case,
            "the position the EXIT was evaluated from",
            &detail["Position"],
            exit_position,
        );
    }
}

/// RULE: the crossed geofence's own `GeofenceProperties` are carried in the `detail`,
/// so a rule pattern on them routes only the crossings of the fence that carries them.
#[tokio::test]
async fn a_rule_pattern_on_the_geofence_properties_routes_only_the_matching_fence() {
    let case = "two fences, one rule filtering on a fence property";
    let router = emulator_with_event_bus();
    let (all_url, all_arn) = sqs_queue(&router, case, "every-crossing").await;
    event_rule(
        &router,
        case,
        "every-crossing",
        &json!({"source": [SOURCE], "detail-type": [GEOFENCE_EVENT]}),
        &all_arn,
    )
    .await;
    let (alpha_url, alpha_arn) = sqs_queue(&router, case, "alpha-crossings").await;
    event_rule(
        &router,
        case,
        "alpha-crossings",
        &json!({
            "source": [SOURCE],
            "detail-type": [GEOFENCE_EVENT],
            "detail": {"GeofenceProperties": {"zone": ["alpha"]}},
        }),
        &alpha_arn,
    )
    .await;
    create_tracker(&router, case, "fleet", "TimeBased", Some(false)).await;
    let collection_arn = create_collection(&router, case, "zones").await;
    put_geofence(
        &router,
        case,
        "zones",
        "alpha-fence",
        &square(CENTRE),
        Some(json!({"zone": "alpha"})),
    )
    .await;
    // The second fence lies a few kilometres east, so no position is inside both.
    let beta_centre = [CENTRE[0] + 0.05, CENTRE[1]];
    put_geofence(
        &router,
        case,
        "zones",
        "beta-fence",
        &square(beta_centre),
        Some(json!({"zone": "beta"})),
    )
    .await;
    associate(&router, case, "fleet", &collection_arn).await;

    // Into alpha, then into beta: three crossings in all (ENTER alpha, then EXIT alpha
    // and ENTER beta in one evaluation).
    report_one(&router, case, "fleet", "device-a", T0, CENTRE, None).await;
    report_one(
        &router,
        case,
        "fleet",
        "device-a",
        T0_PLUS_30S,
        beta_centre,
        None,
    )
    .await;

    let all = collect_envelopes(&router, case, &all_url, 3).await;
    let mut announced: Vec<(String, String)> = all
        .iter()
        .map(|envelope| {
            (
                member(case, envelope, "/detail/EventType"),
                member(case, envelope, "/detail/GeofenceId"),
            )
        })
        .collect();
    announced.sort();
    assert_eq!(
        announced,
        vec![
            (ENTER.to_string(), "alpha-fence".to_string()),
            (ENTER.to_string(), "beta-fence".to_string()),
            (EXIT.to_string(), "alpha-fence".to_string()),
        ],
        "case {case:?}: the unfiltered rule receives every crossing, got {all:?}"
    );

    let alpha = collect_envelopes(&router, case, &alpha_url, 2).await;
    let mut matched: Vec<(String, String)> = alpha
        .iter()
        .map(|envelope| {
            (
                member(case, envelope, "/detail/EventType"),
                member(case, envelope, "/detail/GeofenceId"),
            )
        })
        .collect();
    matched.sort();
    assert_eq!(
        matched,
        vec![
            (ENTER.to_string(), "alpha-fence".to_string()),
            (EXIT.to_string(), "alpha-fence".to_string()),
        ],
        "case {case:?}: only the crossings of the fence carrying the matched property are \
         routed, got {alpha:?}"
    );
}
