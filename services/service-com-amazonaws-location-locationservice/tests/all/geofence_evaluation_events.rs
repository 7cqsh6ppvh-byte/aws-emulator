// SPDX-License-Identifier: CC0-1.0

//! Geofence evaluation: the crossings a reported device position announces, end to
//! end over the wire.
//!
//! RULE: evaluating a device position against a geofence collection announces ONE
//! event per CROSSING on the account's default Amazon EventBridge bus — `source`
//! `aws.geo`, `detail-type` `Location Geofence Event`, the collection's own ARN in
//! `resources`, and a `detail` stating which crossing it is (`ENTER` into a geofence,
//! `EXIT` out of one), the geofence and the device it is about, the sample time and
//! the position that was evaluated, plus the accuracy and the geofence and position
//! properties when there are any — while the evaluation's own answer carries no
//! crossing at all, only the entries it refused. A crossing is the difference from
//! the membership last observed for that device, so a position that leaves the device
//! on the side of a boundary it was already on announces nothing.
//!
//! Sources: the `BatchEvaluateGeofences` doc, which states that the operation
//! "always returns an empty response because geofences are asynchronously evaluated",
//! that the evaluation "publishes one of the following events to Amazon EventBridge:
//! ENTER … EXIT …", that "the last geofence that a device was observed within is
//! tracked for 30 days", and that evaluation "uses the given device position. It does
//! not account for the optional Accuracy"; the EventBridge reference for Amazon
//! Location events, which names the source, the detail type and the members of
//! `detail`; and `smithy_query(query="shape",shape="DevicePositionUpdate")` for what
//! one reported position carries.
//!
//! Every row drives the production front door — a `MultiServiceRouter` with Amazon
//! Location, EventBridge and Amazon SQS mounted on ONE engine — so what is asserted is
//! the message a client actually receives on a queue a rule targets, not a call into a
//! publisher.
//!
//! The rows differ along what the rule generalises over: the form of the stored
//! geometry a device is measured against (a circle, a polygon, a polygon with an
//! interior ring, a multipolygon, and a Geobuf blob this service decodes nowhere), how
//! many geofences the collection holds, where the walk takes the device (in, stay in,
//! out, stay out), how many devices one batch reports, and which members a reported
//! position and a stored geofence carry.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, counter_clockwise_ring, REGION};

/// The `source` and `detail-type` a geofence crossing is announced under, spelled out
/// here rather than imported from the service crate, so a wrong constant in the
/// implementation cannot make this suite pass.
const SOURCE: &str = "aws.geo";
const GEOFENCE_EVENT: &str = "Location Geofence Event";

/// The bus an AWS service's own events go to: the account's default event bus.
const DEFAULT_BUS: &str = "default";

/// The `BatchItemError$Code` a per-entry refusal carries: the `BatchItemErrorCode`
/// member for "Input fails to satisfy the constraints specified by the service".
const VALIDATION_ERROR: &str = "ValidationError";

/// How long a row waits for an announcement to reach the queue before it gives up: far
/// above the span the in-process publication takes, and driven off what has ARRIVED
/// rather than off a fixed sleep, so a slow machine delays a row instead of breaking
/// it.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(20);

/// One poll of the queue inside [`DELIVERY_DEADLINE`].
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The centre every geofence of this suite is drawn about.
const CENTRE: [f64; 2] = [-122.33, 47.60];

/// A position well outside every geofence of this suite — a degree away, which is tens
/// of kilometres at this latitude.
const FAR_AWAY: [f64; 2] = [-121.33, 47.60];

/// The sample time every reported position carries, as the `date-time` string the
/// model's `Timestamp` shape declares.
const SAMPLE_TIME: &str = "2024-03-04T05:06:07Z";

/// The whole emulator a row drives: Amazon Location announces the crossing through the
/// in-process callback, EventBridge routes it by its content, and Amazon SQS holds what
/// arrived.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The tests assert behaviour, not signatures; the emulator verifies signatures
    // itself and a service never checks them.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_location_locationservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: the router above runs with
/// request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20240101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One `X-Amz-Target` RPC call against the service whose signing name is
/// `signing_name`, which must answer 200.
async fn rpc(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {signing_name} {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`).
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(router, case, "events", "AWSEvents", "1.1", operation, body).await
}

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`).
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(router, case, "sqs", "AmazonSQS", "1.0", operation, body).await
}

/// A string member of a response, or a panic naming the case and what came back.
fn member(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected {pointer} in {body}"))
        .to_string()
}

/// An SQS queue carrying the grant a rule's target needs — EventBridge makes the
/// target's `sqs:SendMessage` as its own service principal and "relies on
/// resource-based policies" for a queue (`PutTargets`), so a queue that has granted it
/// nothing receives nothing — answering its url and the ARN a rule names it by.
async fn queue(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let created = sqs(router, case, "CreateQueue", &json!({"QueueName": name})).await;
    let url = member(case, &created, "/QueueUrl");
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({"QueueUrl": &url, "AttributeNames": ["QueueArn"]}),
    )
    .await;
    let arn = member(case, &attributes, "/Attributes/QueueArn");
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "events.amazonaws.com"},
            "Action": "sqs:SendMessage",
            "Resource": &arn,
        }],
    })
    .to_string();
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({"QueueUrl": &url, "Attributes": {"Policy": policy}}),
    )
    .await;
    (url, arn)
}

/// An ENABLED rule on the default bus matching this suite's source and detail type,
/// with `queue_arn` as its one target.
async fn rule(router: &MultiServiceRouter, case: &str, name: &str, queue_arn: &str) {
    let pattern = json!({"source": [SOURCE], "detail-type": [GEOFENCE_EVENT]});
    events(
        router,
        case,
        "PutRule",
        &json!({
            "Name": name,
            "EventBusName": DEFAULT_BUS,
            "EventPattern": pattern.to_string(),
            "State": "ENABLED",
        }),
    )
    .await;
    let targeted = events(
        router,
        case,
        "PutTargets",
        &json!({
            "Rule": name,
            "EventBusName": DEFAULT_BUS,
            "Targets": [{"Id": "t1", "Arn": queue_arn}],
        }),
    )
    .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: every target must be accepted, got {targeted}"
    );
}

/// Every envelope now waiting on the queue at `url`.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    received["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| {
            let raw = message["Body"].as_str().unwrap_or_default();
            serde_json::from_str::<Value>(raw).unwrap_or(Value::Null)
        })
        .collect()
}

/// Collect envelopes off the queue at `url` until `wanted` have arrived or
/// [`DELIVERY_DEADLINE`] passes; answers everything that did arrive.
async fn collect(router: &MultiServiceRouter, case: &str, url: &str, wanted: usize) -> Vec<Value> {
    let started = std::time::Instant::now();
    let mut arrived: Vec<Value> = Vec::new();
    while arrived.len() < wanted && started.elapsed() < DELIVERY_DEADLINE {
        arrived.extend(drain(router, case, url).await);
        if arrived.len() < wanted {
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
    arrived
}

/// `CreateGeofenceCollection`, answering the `CollectionArn` the service minted — the
/// ARN every event about this collection has to name.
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

/// `PutGeofence` for one geofence, with `properties` when the row gives it any.
async fn put_geofence(
    router: &MultiServiceRouter,
    case: &str,
    collection: &str,
    geofence: &str,
    geometry: &Value,
    properties: Option<&Value>,
) {
    let mut body = json!({ "Geometry": geometry });
    if let Some(properties) = properties {
        body["GeofenceProperties"] = properties.clone();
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

/// One `BatchEvaluateGeofences` call, answered as its status and parsed body.
async fn evaluate(
    router: &MultiServiceRouter,
    collection: &str,
    updates: Value,
) -> (u16, Value, String) {
    let answered = call(
        router,
        "POST",
        &format!("/geofencing/v0/collections/{collection}/positions"),
        Some(json!({ "DevicePositionUpdates": updates })),
    )
    .await;
    (
        answered.status,
        answered.json(),
        answered.error_code().to_string(),
    )
}

/// `BatchEvaluateGeofences` for one device at one position, which must answer 200 with
/// no per-entry failure.
async fn evaluate_one(
    router: &MultiServiceRouter,
    case: &str,
    collection: &str,
    device: &str,
    position: [f64; 2],
) {
    let (status, body, _) = evaluate(
        router,
        collection,
        json!([{
            "DeviceId": device,
            "SampleTime": SAMPLE_TIME,
            "Position": position,
        }]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: evaluating {position:?} must answer 200, got {status} with {body}"
    );
    assert_eq!(
        body["Errors"],
        json!([]),
        "case {case:?}: evaluating {position:?} must report no per-entry failure, got {body}"
    );
}

/// The crossing one envelope announces, as a row states it: the event type and the
/// geofence and device it is about.
fn announced(case: &str, envelope: &Value) -> (String, String, String) {
    assert_eq!(
        envelope["source"],
        json!(SOURCE),
        "case {case:?}: every announcement carries the service's own source, got {envelope}"
    );
    assert_eq!(
        envelope["detail-type"],
        json!(GEOFENCE_EVENT),
        "case {case:?}: every announcement carries the geofence detail type, got {envelope}"
    );
    (
        member(case, envelope, "/detail/EventType"),
        member(case, envelope, "/detail/GeofenceId"),
        member(case, envelope, "/detail/DeviceId"),
    )
}

/// One step of a row's walk: the position reported for the device, and the crossings
/// that evaluation must announce.
struct Step {
    position: [f64; 2],
    /// `(EventType, GeofenceId)` per crossing, in no particular order.
    announced: Vec<(&'static str, &'static str)>,
}

/// One row: the geofences a collection holds, and the walk a device takes through
/// them.
struct Row {
    case: &'static str,
    /// `(GeofenceId, Geometry)` per stored geofence.
    geofences: Vec<(&'static str, Value)>,
    walk: Vec<Step>,
}

/// A counter-clockwise square geofence geometry of side `2 * half` about `centre`.
fn square(centre: [f64; 2], half: f64) -> Value {
    json!({ "Polygon": [counter_clockwise_ring(centre[0], centre[1], half)] })
}

/// RULE: each crossing of a stored geofence is announced once on the default bus, and
/// a position that crosses nothing is announced not at all.
#[tokio::test]
async fn every_geofence_crossing_is_announced_once_on_the_default_bus() {
    let rows = [
        Row {
            case: "a circle geofence walked into and out of",
            geofences: vec![(
                "circle",
                json!({ "Circle": { "Center": CENTRE, "Radius": 500.0 } }),
            )],
            walk: vec![
                Step {
                    position: FAR_AWAY,
                    announced: vec![],
                },
                Step {
                    position: CENTRE,
                    announced: vec![("ENTER", "circle")],
                },
                Step {
                    position: [CENTRE[0] + 0.001, CENTRE[1]],
                    announced: vec![],
                },
                Step {
                    position: FAR_AWAY,
                    announced: vec![("EXIT", "circle")],
                },
                Step {
                    position: FAR_AWAY,
                    announced: vec![],
                },
            ],
        },
        Row {
            case: "a polygon geofence entered on the first position reported",
            geofences: vec![("polygon", square(CENTRE, 0.01))],
            walk: vec![
                Step {
                    position: CENTRE,
                    announced: vec![("ENTER", "polygon")],
                },
                Step {
                    position: FAR_AWAY,
                    announced: vec![("EXIT", "polygon")],
                },
            ],
        },
        Row {
            case: "a multipolygon geofence, entered through either part",
            geofences: vec![(
                "multi",
                json!({
                    "MultiPolygon": [
                        [counter_clockwise_ring(CENTRE[0], CENTRE[1], 0.01)],
                        [counter_clockwise_ring(CENTRE[0] + 0.5, CENTRE[1], 0.01)],
                    ]
                }),
            )],
            walk: vec![
                Step {
                    position: CENTRE,
                    announced: vec![("ENTER", "multi")],
                },
                // The other part of the same geofence: the device never left the
                // geofence, so there is nothing to announce.
                Step {
                    position: [CENTRE[0] + 0.5, CENTRE[1]],
                    announced: vec![],
                },
                Step {
                    position: FAR_AWAY,
                    announced: vec![("EXIT", "multi")],
                },
            ],
        },
        Row {
            case: "a polygon with an interior ring, whose hole is outside the geofence",
            geofences: vec![(
                "with-hole",
                json!({
                    "Polygon": [
                        counter_clockwise_ring(CENTRE[0], CENTRE[1], 0.05),
                        // Interior rings are listed clockwise, per the
                        // `GeofenceGeometry$Polygon` doc.
                        [
                            [CENTRE[0] - 0.01, CENTRE[1] - 0.01],
                            [CENTRE[0] - 0.01, CENTRE[1] + 0.01],
                            [CENTRE[0] + 0.01, CENTRE[1] + 0.01],
                            [CENTRE[0] + 0.01, CENTRE[1] - 0.01],
                            [CENTRE[0] - 0.01, CENTRE[1] - 0.01],
                        ],
                    ]
                }),
            )],
            walk: vec![
                // Inside the hole is not inside the geofence.
                Step {
                    position: CENTRE,
                    announced: vec![],
                },
                // Between the interior ring and the exterior one is.
                Step {
                    position: [CENTRE[0] + 0.03, CENTRE[1]],
                    announced: vec![("ENTER", "with-hole")],
                },
                Step {
                    position: CENTRE,
                    announced: vec![("EXIT", "with-hole")],
                },
            ],
        },
        Row {
            case: "two geofences of one collection, one enclosing the other",
            geofences: vec![
                ("inner", square(CENTRE, 0.01)),
                ("outer", square(CENTRE, 0.05)),
            ],
            walk: vec![
                // Between the two squares: only the outer one is entered.
                Step {
                    position: [CENTRE[0] + 0.03, CENTRE[1]],
                    announced: vec![("ENTER", "outer")],
                },
                // The centre lies in both, so only the inner one is a crossing.
                Step {
                    position: CENTRE,
                    announced: vec![("ENTER", "inner")],
                },
                Step {
                    position: FAR_AWAY,
                    announced: vec![("EXIT", "inner"), ("EXIT", "outer")],
                },
            ],
        },
        Row {
            case: "a Geobuf geometry beside a circle, which names no boundary to measure",
            geofences: vec![
                ("geobuf", json!({ "Geobuf": "Z2VvYnVm" })),
                (
                    "circle",
                    json!({ "Circle": { "Center": CENTRE, "Radius": 500.0 } }),
                ),
            ],
            walk: vec![
                Step {
                    position: CENTRE,
                    announced: vec![("ENTER", "circle")],
                },
                Step {
                    position: FAR_AWAY,
                    announced: vec![("EXIT", "circle")],
                },
            ],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let router = emulator();
        let collection = format!("walk-{index}");
        let (url, queue_arn) = queue(&router, case, &format!("walk-queue-{index}")).await;
        rule(&router, case, &format!("walk-rule-{index}"), &queue_arn).await;
        let collection_arn = create_collection(&router, case, &collection).await;
        for (geofence_id, geometry) in &row.geofences {
            put_geofence(&router, case, &collection, geofence_id, geometry, None).await;
        }

        let device = format!("device-{index}");
        let mut expected: Vec<(String, String, String)> = Vec::new();
        for step in &row.walk {
            evaluate_one(&router, case, &collection, &device, step.position).await;
            for (event_type, geofence_id) in &step.announced {
                expected.push((
                    (*event_type).to_string(),
                    (*geofence_id).to_string(),
                    device.clone(),
                ));
            }
        }

        let envelopes = collect(&router, case, &url, expected.len()).await;
        let mut arrived: Vec<(String, String, String)> = envelopes
            .iter()
            .map(|envelope| announced(case, envelope))
            .collect();
        arrived.sort();
        let mut wanted = expected.clone();
        wanted.sort();
        assert_eq!(
            arrived, wanted,
            "case {case:?}: expected the crossings {wanted:?} to be announced, got {arrived:?} \
             from {envelopes:?}"
        );
        // Every announcement names the collection the crossing was evaluated in, by
        // the ARN the create minted.
        for envelope in &envelopes {
            assert_eq!(
                envelope["resources"],
                json!([collection_arn]),
                "case {case:?}: an announcement must name {collection_arn:?} in resources, got \
                 {envelope}"
            );
            assert_eq!(
                envelope["detail"]["SampleTime"],
                json!(SAMPLE_TIME),
                "case {case:?}: an announcement carries the sample time of the position \
                 evaluated, got {envelope}"
            );
        }
        // Nothing beyond the expected crossings: a position that crossed no boundary
        // announced nothing, which is what an empty follow-up read of the queue —
        // taken after every expected announcement had already arrived — shows.
        let extra = drain(&router, case, &url).await;
        assert!(
            extra.is_empty(),
            "case {case:?}: only a crossing is announced, got the further announcements {extra:?}"
        );
    }
}

/// RULE: one batch evaluates every entry whose position is a coordinate, announcing
/// each device's own crossings, and reports the entries it refused — and only those —
/// in `Errors`.
#[tokio::test]
async fn one_batch_evaluates_every_accepted_entry_and_refuses_the_rest_per_entry() {
    let case = "a batch of three devices, one reporting a position off the globe";
    let router = emulator();
    let (url, queue_arn) = queue(&router, case, "batch-queue").await;
    rule(&router, case, "batch-rule", &queue_arn).await;
    let collection_arn = create_collection(&router, case, "batch").await;
    put_geofence(
        &router,
        case,
        "batch",
        "circle",
        &json!({ "Circle": { "Center": CENTRE, "Radius": 500.0 } }),
        None,
    )
    .await;

    let (status, body, _) = evaluate(
        &router,
        "batch",
        json!([
            {"DeviceId": "alpha", "SampleTime": SAMPLE_TIME, "Position": CENTRE},
            // A longitude outside the WGS 84 domain: this entry is refused and
            // evaluated against nothing.
            {"DeviceId": "beta", "SampleTime": SAMPLE_TIME, "Position": [200.0, 47.6]},
            {"DeviceId": "gamma", "SampleTime": SAMPLE_TIME, "Position": FAR_AWAY},
        ]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a batch with a refused entry still answers 200, got {status} with {body}"
    );
    let errors = body["Errors"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        errors.len(),
        1,
        "case {case:?}: only the entry off the globe is refused, got {body}"
    );
    assert_eq!(
        errors[0]["DeviceId"],
        json!("beta"),
        "case {case:?}: the refusal names the device it is about, got {body}"
    );
    assert_eq!(
        errors[0]["SampleTime"],
        json!(SAMPLE_TIME),
        "case {case:?}: the refusal carries the entry's own sample time, got {body}"
    );
    assert_eq!(
        errors[0]["Error"]["Code"],
        json!(VALIDATION_ERROR),
        "case {case:?}: a refused entry carries the per-entry validation code, got {body}"
    );
    assert!(
        errors[0]["Error"]["Message"]
            .as_str()
            .is_some_and(|message| !message.is_empty()),
        "case {case:?}: a refused entry states why, got {body}"
    );

    // `alpha` entered the geofence; `gamma` was never inside it, and `beta` was
    // evaluated against nothing, so one crossing is the whole announcement.
    let envelopes = collect(&router, case, &url, 1).await;
    let announcements: Vec<(String, String, String)> = envelopes
        .iter()
        .map(|envelope| announced(case, envelope))
        .collect();
    assert_eq!(
        announcements,
        vec![(
            "ENTER".to_string(),
            "circle".to_string(),
            "alpha".to_string()
        )],
        "case {case:?}: only the device that crossed a boundary is announced, got {envelopes:?}"
    );
    assert_eq!(
        envelopes[0]["resources"],
        json!([collection_arn]),
        "case {case:?}: the announcement names the collection it was evaluated in, got {:?}",
        envelopes[0]
    );
    let extra = drain(&router, case, &url).await;
    assert!(
        extra.is_empty(),
        "case {case:?}: a refused or non-crossing entry announces nothing, got {extra:?}"
    );
}

/// What one row of the detail table reports and what the announcement must carry.
struct Members {
    case: &'static str,
    /// The `GeofenceProperties` the stored geofence carries, if any.
    geofence_properties: Option<Value>,
    /// The `Accuracy` the reported position carries, if any.
    accuracy: Option<Value>,
    /// The `PositionProperties` it carries, if any.
    position_properties: Option<Value>,
}

/// RULE: the announcement carries the position that was evaluated, and the accuracy and
/// the geofence and position properties exactly when there are any — the optional
/// members are stated when the evaluation had them and absent when it did not.
#[tokio::test]
async fn the_announcement_carries_the_members_the_evaluation_had() {
    let rows = [
        Members {
            case: "an update carrying an accuracy and properties, in a geofence carrying \
                   properties",
            geofence_properties: Some(json!({"zone": "depot"})),
            accuracy: Some(json!({"Horizontal": 12.5})),
            position_properties: Some(json!({"driver": "ada"})),
        },
        Members {
            case: "an update carrying neither, in a geofence carrying none",
            geofence_properties: None,
            accuracy: None,
            position_properties: None,
        },
        Members {
            case: "an update carrying position properties only",
            geofence_properties: None,
            accuracy: None,
            position_properties: Some(json!({"driver": "grace", "trip": "7"})),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let router = emulator();
        let collection = format!("members-{index}");
        let (url, queue_arn) = queue(&router, case, &format!("members-queue-{index}")).await;
        rule(&router, case, &format!("members-rule-{index}"), &queue_arn).await;
        create_collection(&router, case, &collection).await;
        put_geofence(
            &router,
            case,
            &collection,
            "circle",
            &json!({ "Circle": { "Center": CENTRE, "Radius": 500.0 } }),
            row.geofence_properties.as_ref(),
        )
        .await;

        let mut update = json!({
            "DeviceId": "rover",
            "SampleTime": SAMPLE_TIME,
            "Position": CENTRE,
        });
        if let Some(accuracy) = &row.accuracy {
            update["Accuracy"] = accuracy.clone();
        }
        if let Some(properties) = &row.position_properties {
            update["PositionProperties"] = properties.clone();
        }
        let (status, body, _) = evaluate(&router, &collection, json!([update])).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the evaluation must answer 200, got {status} with {body}"
        );

        let envelopes = collect(&router, case, &url, 1).await;
        assert_eq!(
            envelopes.len(),
            1,
            "case {case:?}: the crossing must be announced once, got {envelopes:?}"
        );
        let detail = &envelopes[0]["detail"];
        assert_eq!(
            detail["Position"],
            json!(CENTRE),
            "case {case:?}: the announcement carries the position that was evaluated, got {detail}"
        );
        assert_eq!(
            detail["Accuracy"].as_object().is_some(),
            row.accuracy.is_some(),
            "case {case:?}: the accuracy is stated exactly when the update carried one, got \
             {detail}"
        );
        if let Some(accuracy) = &row.accuracy {
            assert_eq!(
                detail["Accuracy"]["Horizontal"], accuracy["Horizontal"],
                "case {case:?}: the stated accuracy is the update's own, got {detail}"
            );
        }
        for (name, expected) in [
            ("GeofenceProperties", row.geofence_properties.as_ref()),
            ("PositionProperties", row.position_properties.as_ref()),
        ] {
            match expected {
                Some(properties) => assert_eq!(
                    &detail[name], properties,
                    "case {case:?}: {name} must be the map the evaluation had, got {detail}"
                ),
                None => assert!(
                    detail.get(name).is_none(),
                    "case {case:?}: {name} must be absent when there is none, got {detail}"
                ),
            }
        }
    }
}

/// RULE: an evaluation against a collection this account holds nothing under is a
/// `ResourceNotFoundException` naming the collection, and announces nothing.
#[tokio::test]
async fn an_evaluation_against_an_unheld_collection_is_a_not_found() {
    let case = "a collection nothing was created under";
    let router = emulator();
    let (url, queue_arn) = queue(&router, case, "missing-queue").await;
    rule(&router, case, "missing-rule", &queue_arn).await;
    // One collection that DOES exist, so the refusal below is about the name the
    // request named and not about an empty store.
    create_collection(&router, case, "held").await;
    put_geofence(
        &router,
        case,
        "held",
        "circle",
        &json!({ "Circle": { "Center": CENTRE, "Radius": 500.0 } }),
        None,
    )
    .await;

    let (status, body, code) = evaluate(
        &router,
        "absent",
        json!([{"DeviceId": "rover", "SampleTime": SAMPLE_TIME, "Position": CENTRE}]),
    )
    .await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected HTTP 404, got {status} with {body}"
    );
    assert_eq!(
        code, "ResourceNotFoundException",
        "case {case:?}: expected the modelled not-found code, got {code:?} with {body}"
    );
    assert_eq!(
        body["message"],
        json!("Geofence collection not found: absent."),
        "case {case:?}: the refusal names the collection it could not find, got {body}"
    );

    // The crossing in the collection that DOES exist is the barrier: once it has
    // arrived, the refused request has had its chance to announce something.
    evaluate_one(&router, case, "held", "rover", CENTRE).await;
    let envelopes = collect(&router, case, &url, 1).await;
    let announcements: Vec<(String, String, String)> = envelopes
        .iter()
        .map(|envelope| announced(case, envelope))
        .collect();
    assert_eq!(
        announcements,
        vec![(
            "ENTER".to_string(),
            "circle".to_string(),
            "rover".to_string()
        )],
        "case {case:?}: only the evaluation that found its collection announces, got \
         {envelopes:?}"
    );
}
