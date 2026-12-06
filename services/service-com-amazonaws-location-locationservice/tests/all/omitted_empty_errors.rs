// SPDX-License-Identifier: CC0-1.0

//! Which `Errors` member of a batch answer of this service is SERIALIZED when it holds
//! nothing, and which is left out of the body entirely.
//!
//! RULE: a collection member whose recorded answer omits it when it is empty carries no key
//! at all — geofence evaluation's `Errors` appears only once at least one reported position
//! was refused, and then it carries exactly the refused entries, so a fully accepted
//! evaluation answers the empty JSON object. The rule is a fact of the reported SHAPE, not of
//! the protocol: this service's other collections are still written when empty, and the
//! position-report plane's own `Errors` member — the same member NAME on another shape — stays
//! present and empty on a batch nothing was refused in.
//!
//! Sources: `BatchEvaluateGeofencesResponse` declares the single member `Errors`
//! (`BatchEvaluateGeofencesErrorList`, `@required`) and `BatchUpdateDevicePositionResponse`
//! declares its own `Errors` (`BatchUpdateDevicePositionErrorList`, `@required`) —
//! `smithy_query(query="shape",shape="BatchEvaluateGeofencesResponse,BatchUpdateDevicePositionResponse")`.
//! Both are `@required`, so the difference between them is recorded wire behaviour rather than
//! anything the model states, which is why each is asserted here on its own.
//!
//! The table spans what the rule generalises over: how many entries a batch carries, how many
//! of them are refused (none, one, several, all), where the refused entries sit in the batch,
//! and which axis took the reported position out of the WGS 84 domain.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, counter_clockwise_ring, emulator, wire_time};

/// The `BatchItemError$Code` a per-entry input failure carries.
const VALIDATION_ERROR: &str = "ValidationError";

/// A coordinate well inside the WGS 84 domain, used for every entry a row accepts.
const IN_DOMAIN: [f64; 2] = [-104.98, 39.74];

/// The body of a 200 that carries no member at all: what the `restJson1` renderer writes for
/// an output structure whose every member was left out.
const EMPTY_OBJECT: &str = "{}";

/// Create the geofence collection `name` with one polygon geofence in it, so an evaluation
/// against it has something to evaluate.
async fn collection_with_a_geofence(router: &MultiServiceRouter, name: &str) {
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
    let stored = call(
        router,
        "PUT",
        &format!("/geofencing/v0/collections/{name}/geofences/zone"),
        Some(json!({
            "Geometry": { "Polygon": [counter_clockwise_ring(IN_DOMAIN[0], IN_DOMAIN[1], 0.1)] }
        })),
    )
    .await;
    assert_eq!(
        stored.status, 200,
        "PutGeofence into {name:?} must succeed, got {} {:?}",
        stored.status, stored.body
    );
}

/// Create the tracker `name`, the resource the position-report plane's batch needs.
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

/// One `DevicePositionUpdate`, as both batch operations spell it.
fn update(device: &str, sample_time: &str, position: [f64; 2]) -> Value {
    json!({
        "DeviceId": device,
        "SampleTime": wire_time(sample_time),
        "Position": position,
    })
}

/// One row of the table: the batch an evaluation is sent, and which of its entries the WGS 84
/// domain refuses.
struct Row {
    case: &'static str,
    /// The position each entry of the batch reports, in order. `DevicePositionUpdateList` is
    /// `len 1..10`, so every row stays inside that bound.
    positions: Vec<[f64; 2]>,
    /// The indexes of `positions` whose coordinate is outside the domain — the entries that
    /// must be reported, and the only ones.
    refused: Vec<usize>,
}

/// Every row of the table, written out so the refused indexes are read off the row rather
/// than recomputed from the positions by the same rule the service applies.
fn rows() -> Vec<Row> {
    // A latitude and a longitude one step outside their own published bound (±90, ±180), and
    // one far outside, so the refusals of a row are not all of one form.
    let bad_latitude: [f64; 2] = [IN_DOMAIN[0], 90.5];
    let bad_latitude_south: [f64; 2] = [IN_DOMAIN[0], -1000.0];
    let bad_longitude: [f64; 2] = [181.5, IN_DOMAIN[1]];
    vec![
        Row {
            case: "one entry, accepted",
            positions: vec![IN_DOMAIN],
            refused: vec![],
        },
        Row {
            case: "a full batch of ten, every entry accepted",
            positions: vec![IN_DOMAIN; 10],
            refused: vec![],
        },
        Row {
            case: "three entries, every one accepted",
            positions: vec![IN_DOMAIN, [0.0, 0.0], [-180.0, -90.0]],
            refused: vec![],
        },
        Row {
            case: "one entry, refused for its latitude",
            positions: vec![bad_latitude],
            refused: vec![0],
        },
        Row {
            case: "the refused entry first, an accepted one after it",
            positions: vec![bad_longitude, IN_DOMAIN],
            refused: vec![0],
        },
        Row {
            case: "the refused entry last",
            positions: vec![IN_DOMAIN, IN_DOMAIN, bad_latitude],
            refused: vec![2],
        },
        Row {
            case: "two refused entries around an accepted one",
            positions: vec![bad_latitude, IN_DOMAIN, bad_longitude],
            refused: vec![0, 2],
        },
        Row {
            case: "every entry of the batch refused",
            positions: vec![bad_latitude, bad_longitude, bad_latitude_south],
            refused: vec![0, 1, 2],
        },
    ]
}

/// RULE: geofence evaluation's `Errors` member is written only when at least one reported
/// position was refused, and then it carries exactly the refused entries; a batch nothing was
/// refused in answers 200 with no `Errors` key at all.
#[tokio::test]
async fn an_evaluation_that_refuses_nothing_carries_no_errors_member() {
    let router = emulator();
    collection_with_a_geofence(&router, "zones").await;

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let updates: Vec<Value> = row
            .positions
            .iter()
            .enumerate()
            .map(|(entry, position)| {
                update(
                    &format!("rover-{index}-{entry}"),
                    &format!("2024-03-04T05:06:0{}Z", entry % 10),
                    *position,
                )
            })
            .collect();
        let answered = call(
            &router,
            "POST",
            "/geofencing/v0/collections/zones/positions",
            Some(json!({ "DevicePositionUpdates": updates })),
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: a batch is answered per entry, so the call itself succeeds, got {} \
             {:?}",
            answered.status, answered.body
        );
        let body = answered.json();

        if row.refused.is_empty() {
            assert!(
                body.get("Errors").is_none(),
                "case {case:?}: nothing was refused, so the answer carries no Errors member, \
                 got {body}"
            );
            assert_eq!(
                answered.body, EMPTY_OBJECT,
                "case {case:?}: an accepted batch answers the empty JSON object, got {:?}",
                answered.body
            );
            continue;
        }

        let reported = body
            .get("Errors")
            .and_then(Value::as_array)
            .unwrap_or_else(|| {
                panic!("case {case:?}: an entry was refused, so Errors must be a list, got {body}")
            });
        let devices: Vec<String> = reported
            .iter()
            .map(|entry| {
                entry
                    .get("DeviceId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        let expected: Vec<String> = row
            .refused
            .iter()
            .map(|entry| format!("rover-{index}-{entry}"))
            .collect();
        assert_eq!(
            devices, expected,
            "case {case:?}: Errors carries exactly the refused entries, got {body}"
        );
        for (position, entry) in row.refused.iter().zip(reported) {
            assert_eq!(
                entry.get("SampleTime").and_then(Value::as_str),
                Some(format!("2024-03-04T05:06:0{}Z", position % 10).as_str()),
                "case {case:?}: a reported entry carries its own sample time, got {entry}"
            );
            assert_eq!(
                entry.pointer("/Error/Code").and_then(Value::as_str),
                Some(VALIDATION_ERROR),
                "case {case:?}: a refused entry carries the per-entry validation code, got \
                 {entry}"
            );
            assert!(
                entry
                    .pointer("/Error/Message")
                    .and_then(Value::as_str)
                    .is_some_and(|message| !message.is_empty()),
                "case {case:?}: a refused entry states why, got {entry}"
            );
        }
    }
}

/// RULE: the omission is a fact of the reported shape, so the position-report plane's own
/// `Errors` member — the same member name on another shape — is still written present and
/// empty for a batch nothing was refused in.
#[tokio::test]
async fn the_position_report_batch_still_carries_its_empty_errors_list() {
    let router = emulator();
    create_tracker(&router, "fleet").await;

    // The rows differ along the batch size, which is what the member's presence must NOT
    // depend on: one entry, and a full batch at the modelled maximum of ten.
    for (case, count) in [("one accepted update", 1_usize), ("a full batch", 10)] {
        let updates: Vec<Value> = (0..count)
            .map(|entry| {
                update(
                    &format!("device-{entry}"),
                    &format!("2024-03-04T05:06:0{entry}Z"),
                    IN_DOMAIN,
                )
            })
            .collect();
        let answered = call(
            &router,
            "POST",
            "/tracking/v0/trackers/fleet/positions",
            Some(json!({ "Updates": updates })),
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: BatchUpdateDevicePosition must answer 200, got {} {:?}",
            answered.status, answered.body
        );
        assert_eq!(
            answered.json().get("Errors"),
            Some(&json!([])),
            "case {case:?}: this plane's answer carries its Errors member present and empty, \
             got {:?}",
            answered.body
        );
    }
}

/// RULE: no other empty collection of this service is dropped — the omission reaches the one
/// catalogued member and nothing else, so a listing with nothing to list still writes its own
/// empty list.
#[tokio::test]
async fn every_other_empty_collection_of_this_service_is_still_written() {
    let router = emulator();
    create_tracker(&router, "fleet").await;
    // A collection holding NO geofence, so its listing has an empty page to write.
    let created = call(
        &router,
        "POST",
        "/geofencing/v0/collections",
        Some(json!({ "CollectionName": "empty" })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "CreateGeofenceCollection must succeed, got {} {:?}",
        created.status, created.body
    );

    // (case, method, path, body, the member that must be present and empty)
    for (case, method, path, body, member) in [
        (
            "a geofence listing of a collection holding none",
            "POST",
            "/geofencing/v0/collections/empty/list-geofences",
            Some(json!({})),
            "Entries",
        ),
        (
            "a position listing of a tracker nothing reported to",
            "POST",
            "/tracking/v0/trackers/fleet/list-positions",
            Some(json!({})),
            "Entries",
        ),
    ] {
        let answered = call(&router, method, path, body).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected HTTP 200, got {} {:?}",
            answered.status, answered.body
        );
        assert_eq!(
            answered.json().get(member),
            Some(&json!([])),
            "case {case:?}: {member} is written present and empty, got {:?}",
            answered.body
        );
    }
}
