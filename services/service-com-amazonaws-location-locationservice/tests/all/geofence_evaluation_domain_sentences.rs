// SPDX-License-Identifier: CC0-1.0

//! The sentence `BatchEvaluateGeofences` states per entry for a reported position
//! outside the WGS 84 coordinate domain.
//!
//! RULE: the coordinate-domain refusal sentence is a property of the OPERATION that
//! states it, not of the coordinate — geofence evaluation words it `"<axis> range
//! should be between <min> and <max> degrees"`, where the axis name and that axis's
//! two domain bounds are the only substituted parts, while the position-report plane
//! words the same refusal `"<axis> must be between <min> and <max> degrees"`. The
//! refused entry is still reported inside a 200, keyed by its own `DeviceId` and
//! `SampleTime`, with `BatchItemError$Code` `"ValidationError"` — the
//! `BatchItemErrorCode` member for "Input fails to satisfy the constraints specified
//! by the service".
//!
//! Source of the domain: `DevicePositionUpdate$Position` targets `Position`, a
//! `@sensitive` list of `Double` with `@length 2..2` and NO `@range` on its members
//! (`smithy_query(query="shape",shape="Position")`), documented "WGS 84 format: `[X
//! or longitude, Y or latitude]`" — longitude in [-180, 180] degrees, latitude in
//! [-90, 90] degrees. Because nothing is modelled, both the domain and the sentence
//! are the service's own behaviour, and `Position` being `@sensitive` is why no
//! submitted coordinate may appear in the text.
//!
//! The table spans what the rule generalises over: the axis, the sign of the bound
//! passed, how far past it the coordinate sits (one ulp, a whole degree, an extreme)
//! and where the offending entry sits in the batch. Each published bound and one step
//! past it are both rows, and the in-domain entries beside a refused one must still
//! be evaluated.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The one HTTP harness this crate's suites share.
use crate::harness::{call, counter_clockwise_ring, emulator, wire_time};

/// The `BatchItemErrorCode` member a per-entry input failure carries.
const VALIDATION_ERROR: &str = "ValidationError";

/// The WGS 84 domain, one row per axis: the axis name a refusal states, that axis's
/// bound, the sentence GEOFENCE EVALUATION states for a coordinate outside it, and
/// the sentence the POSITION-REPORT plane states for the same coordinate. Both
/// sentences are written out as literals, so the wording is pinned by text rather
/// than re-derived from the implementation's template. Source of the axes and their
/// bounds: the `Position` doc quoted in this file's header.
const AXES: [Axis; 2] = [
    Axis {
        name: "longitude",
        bound: 180.0,
        evaluation_sentence: "longitude range should be between -180 and 180 degrees",
        report_sentence: "longitude must be between -180 and 180 degrees",
    },
    Axis {
        name: "latitude",
        bound: 90.0,
        evaluation_sentence: "latitude range should be between -90 and 90 degrees",
        report_sentence: "latitude must be between -90 and 90 degrees",
    },
];

/// One axis of the coordinate domain and the two sentences stated about it.
struct Axis {
    name: &'static str,
    bound: f64,
    evaluation_sentence: &'static str,
    report_sentence: &'static str,
}

impl Axis {
    /// A `[longitude, latitude]` pair whose value on THIS axis is `value` and whose
    /// other half is well inside its own domain, so this axis is the only possible
    /// reason for a refusal.
    fn at(&self, value: f64) -> [f64; 2] {
        if self.name == "longitude" {
            [value, 39.74]
        } else {
            [-104.98, value]
        }
    }
}

/// The axis row for `name`.
fn axis(name: &str) -> &'static Axis {
    AXES.iter()
        .find(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("the table must carry the {name} axis"))
}

/// One out-of-domain coordinate: the case label, the axis it violates and the pair to
/// submit.
struct OutOfDomain {
    case: String,
    axis: &'static str,
    position: [f64; 2],
}

/// The out-of-domain table: every axis, both signs of its bound, and overshoots from
/// one ulp-ish step to an extreme. Every row must earn the SAME sentence for its axis.
fn out_of_domain_cases() -> Vec<OutOfDomain> {
    let mut cases = Vec::new();
    for entry in &AXES {
        for (label, value) in [
            ("just past the max bound", entry.bound + 0.000_001),
            ("just past the min bound", -entry.bound - 0.000_001),
            ("a whole degree past the max bound", entry.bound + 1.0),
            ("a whole degree past the min bound", -entry.bound - 1.0),
            ("far past the max bound", entry.bound * 10.0 + 20.0),
            ("far past the min bound", -(entry.bound * 10.0 + 20.0)),
        ] {
            cases.push(OutOfDomain {
                case: format!("{} {label}", entry.name),
                axis: entry.name,
                position: entry.at(value),
            });
        }
    }
    cases
}

/// Coordinates exactly ON each published bound, which are INSIDE the domain and must
/// be evaluated rather than refused.
fn on_bound_cases() -> Vec<(String, [f64; 2])> {
    let mut cases = Vec::new();
    for entry in &AXES {
        for (label, value) in [("at the max bound", entry.bound), ("at the min bound", -entry.bound)] {
            cases.push((format!("{} {label}", entry.name), entry.at(value)));
        }
    }
    cases
}

/// One device position update, as the wire carries it.
fn update(device: &str, sample_time: &str, position: [f64; 2]) -> Value {
    json!({
        "DeviceId": device,
        "SampleTime": wire_time(sample_time),
        "Position": [position[0], position[1]],
    })
}

async fn create_collection(router: &MultiServiceRouter, name: &str) {
    let created = call(
        router,
        "POST",
        "/geofencing/v0/collections",
        Some(json!({ "CollectionName": name })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "CreateGeofenceCollection {name:?} must succeed, got {} {:?}",
        created.status, created.body
    );
}

/// A collection holding one simple polygon geofence, the state an evaluation runs
/// against.
async fn collection_with_a_geofence(router: &MultiServiceRouter, name: &str) {
    create_collection(router, name).await;
    let stored = call(
        router,
        "PUT",
        &format!("/geofencing/v0/collections/{name}/geofences/zone"),
        Some(json!({ "Geometry": { "Polygon": [counter_clockwise_ring(-104.98, 39.74, 0.1)] } })),
    )
    .await;
    assert_eq!(
        stored.status, 200,
        "PutGeofence must succeed, got {} {:?}",
        stored.status, stored.body
    );
}

/// `BatchEvaluateGeofences`, which must answer 200 whatever its entries carry.
async fn evaluate(router: &MultiServiceRouter, case: &str, collection: &str, updates: Value) -> Value {
    let answered = call(
        router,
        "POST",
        &format!("/geofencing/v0/collections/{collection}/positions"),
        Some(json!({ "DevicePositionUpdates": updates })),
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "case {case:?}: BatchEvaluateGeofences must answer 200, got {} {:?}",
        answered.status, answered.body
    );
    answered.json()
}

/// `BatchUpdateDevicePosition` on a tracker, the operation whose wording this one
/// must NOT share.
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

async fn create_tracker(router: &MultiServiceRouter, name: &str) {
    let created = call(
        router,
        "POST",
        "/tracking/v0/trackers",
        Some(json!({ "TrackerName": name })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "CreateTracker {name:?} must succeed, got {} {:?}",
        created.status, created.body
    );
}

/// The `Errors` list of a batch answer.
fn errors(case: &str, body: &Value) -> Vec<Value> {
    body.get("Errors")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected an Errors list, got {body}"))
        .clone()
}

/// The reported entry for `device`.
fn entry_for(case: &str, reported: &[Value], device: &str) -> Value {
    reported
        .iter()
        .find(|entry| entry.get("DeviceId").and_then(Value::as_str) == Some(device))
        .unwrap_or_else(|| panic!("case {case:?}: {device:?} must be reported, got {reported:?}"))
        .clone()
}

/// Assert one reported entry: its code, its message and that the message leaks
/// neither the model member nor the submitted coordinate.
fn assert_reported(case: &str, entry: &Value, expected: &str, offending: f64) {
    let error = entry
        .get("Error")
        .unwrap_or_else(|| panic!("case {case:?}: expected an Error member, got {entry}"));
    assert_eq!(
        error.get("Code").and_then(Value::as_str),
        Some(VALIDATION_ERROR),
        "case {case:?}: expected Error.Code {VALIDATION_ERROR:?}, got {error}"
    );
    let message = error
        .get("Message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an Error.Message, got {error}"));
    assert_eq!(
        message, expected,
        "case {case:?}: expected Error.Message {expected:?}, got {message:?}"
    );
    assert!(
        !message.contains("Position"),
        "case {case:?}: the message must not name the model member, got {message:?}"
    );
    for rendering in [format!("{offending}"), format!("{offending:.1}")] {
        assert!(
            !message.contains(&rendering),
            "case {case:?}: the message must not echo the submitted coordinate {rendering:?}, \
             got {message:?}"
        );
    }
}

/// The coordinate of `position` on `axis`.
fn offending_value(axis: &str, position: [f64; 2]) -> f64 {
    if axis == "longitude" {
        position[0]
    } else {
        position[1]
    }
}

#[tokio::test]
async fn an_out_of_domain_position_is_refused_with_the_evaluation_sentence() {
    let router = emulator();
    collection_with_a_geofence(&router, "zones").await;

    for OutOfDomain {
        case,
        axis: axis_name,
        position,
    } in out_of_domain_cases()
    {
        let sample_time = "2024-03-04T05:06:07Z";
        let body = evaluate(
            &router,
            &case,
            "zones",
            json!([update("rover", sample_time, position)]),
        )
        .await;
        let reported = errors(&case, &body);
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: exactly the one invalid update is refused, got {reported:?}"
        );
        assert_eq!(
            reported[0].get("SampleTime").and_then(Value::as_str),
            Some(sample_time),
            "case {case:?}: the entry carries its own sample time, got {:?}",
            reported[0]
        );
        assert_reported(
            &case,
            &reported[0],
            axis(axis_name).evaluation_sentence,
            offending_value(axis_name, position),
        );
    }
}

#[tokio::test]
async fn evaluation_and_position_reporting_word_the_same_refusal_differently() {
    // The point of the rule: one coordinate, two operations, two sentences. A client
    // that classifies the refusal by its text sees the wording of the operation it
    // called, not the other one's.
    let router = emulator();
    collection_with_a_geofence(&router, "zones").await;
    create_tracker(&router, "fleet").await;

    for entry in &AXES {
        for (label, value) in [
            ("past the max bound", entry.bound + 1.5),
            ("past the min bound", -entry.bound - 1.5),
        ] {
            let case = format!("{} {label}", entry.name);
            let position = entry.at(value);
            let offending = offending_value(entry.name, position);

            let evaluated = evaluate(
                &router,
                &case,
                "zones",
                json!([update("rover", "2024-03-04T05:06:07Z", position)]),
            )
            .await;
            let reported = errors(&case, &evaluated);
            assert_eq!(
                reported.len(),
                1,
                "case {case:?}: the evaluation refuses exactly this entry, got {reported:?}"
            );
            assert_reported(&case, &reported[0], entry.evaluation_sentence, offending);

            let reported_position = report(
                &router,
                &case,
                "fleet",
                json!([update("rover", "2024-03-04T05:06:07Z", position)]),
            )
            .await;
            let refused = errors(&case, &reported_position);
            assert_eq!(
                refused.len(),
                1,
                "case {case:?}: the position report refuses exactly this entry, got {refused:?}"
            );
            assert_reported(&case, &refused[0], entry.report_sentence, offending);

            assert_ne!(
                entry.evaluation_sentence, entry.report_sentence,
                "case {case:?}: the two operations state different sentences"
            );
        }
    }
}

#[tokio::test]
async fn every_refused_entry_of_a_batch_is_keyed_and_worded_on_its_own() {
    // `DevicePositionUpdateList` is `len 1..10`, so the table is sent in chunks the
    // model admits, each chunk putting the offending entries at different offsets and
    // giving each entry its own device id and sample time.
    let router = emulator();
    collection_with_a_geofence(&router, "zones").await;

    let cases = out_of_domain_cases();
    for (chunk_index, chunk) in cases.chunks(4).enumerate() {
        let case = format!("chunk {chunk_index}");
        let updates: Vec<Value> = chunk
            .iter()
            .enumerate()
            .map(|(i, bad)| {
                update(
                    &format!("rover-{chunk_index}-{i}"),
                    &format!("2024-03-04T05:06:0{i}Z"),
                    bad.position,
                )
            })
            .collect();
        let body = evaluate(&router, &case, "zones", json!(updates)).await;
        let reported = errors(&case, &body);
        assert_eq!(
            reported.len(),
            chunk.len(),
            "case {case:?}: every entry of this chunk is out of domain, got {reported:?}"
        );
        for (i, bad) in chunk.iter().enumerate() {
            let device = format!("rover-{chunk_index}-{i}");
            let entry = entry_for(&case, &reported, &device);
            let labelled = format!("{case} entry {i} ({})", bad.case);
            assert_eq!(
                entry.get("SampleTime").and_then(Value::as_str),
                Some(format!("2024-03-04T05:06:0{i}Z").as_str()),
                "case {labelled:?}: the entry carries its own sample time, got {entry}"
            );
            assert_reported(
                &labelled,
                &entry,
                axis(bad.axis).evaluation_sentence,
                offending_value(bad.axis, bad.position),
            );
        }
    }
}

#[tokio::test]
async fn a_position_on_a_published_bound_is_evaluated_rather_than_refused() {
    // The bounds themselves are inside the domain, so the sentence is stated only one
    // step past them: a refusal here would be the rule applied to the wrong side.
    let router = emulator();
    collection_with_a_geofence(&router, "zones").await;

    for (case, position) in on_bound_cases() {
        let body = evaluate(
            &router,
            &case,
            "zones",
            json!([update("rover", "2024-03-04T05:06:07Z", position)]),
        )
        .await;
        assert!(
            body.get("Errors").is_none(),
            "case {case:?}: a coordinate on the bound is inside the domain, so the answer \
             carries no Errors member at all, got {body}"
        );
    }
}

#[tokio::test]
async fn an_in_domain_entry_beside_a_refused_one_is_still_evaluated() {
    // The refusal is per entry: the crossing of the valid entry is still observed, so
    // reporting the same position again announces nothing new while the refused entry
    // keeps earning the evaluation sentence.
    let router = emulator();
    collection_with_a_geofence(&router, "zones").await;

    let inside: [f64; 2] = [-104.98, 39.74];
    let bad = axis("latitude").at(90.5);
    let case = "one valid entry beside an out-of-domain one";
    let body = evaluate(
        &router,
        case,
        "zones",
        json!([
            update("inside", "2024-03-04T05:06:07Z", inside),
            update("offglobe", "2024-03-04T05:06:08Z", bad),
        ]),
    )
    .await;
    let reported = errors(case, &body);
    assert_eq!(
        reported.len(),
        1,
        "case {case:?}: only the out-of-domain entry is refused, got {reported:?}"
    );
    let entry = entry_for(case, &reported, "offglobe");
    assert_reported(
        case,
        &entry,
        axis("latitude").evaluation_sentence,
        offending_value("latitude", bad),
    );

    // The valid entry was evaluated: the collection now remembers the device inside
    // the geofence, which a second evaluation of the SAME position must still accept
    // with no per-entry failure.
    let again = evaluate(
        &router,
        case,
        "zones",
        json!([update("inside", "2024-03-04T05:06:09Z", inside)]),
    )
    .await;
    assert!(
        again.get("Errors").is_none(),
        "case {case:?}: the valid entry is evaluated on its own, refusing nothing, so the \
         answer carries no Errors member at all, got {again}"
    );
}
