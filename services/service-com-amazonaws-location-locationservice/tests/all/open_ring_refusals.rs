// SPDX-License-Identifier: CC0-1.0

//! The sentence a geofence geometry holding an UNCLOSED linear ring is refused with.
//!
//! RULE: a geofence write whose geometry carries a linear ring that does not repeat
//! its first position as its last is refused with the fixed sentence `"'<ring path>'
//! contains an open ring. Close the ring by ensuring the first and last positions are
//! equal."` — the ring's own member path, reaching down to the ring by zero-based
//! bracketed index, is the ONLY variable part, and no position read from the request
//! appears in it. The requirement is the `GeofenceGeometry$Polygon` doc's "A linear
//! ring is an array of 4 or more vertices, where the first and last vertex are the
//! same (to form a closed boundary)"; `LinearRing` is a `@length 4..` list of
//! `@sensitive` `Position` (`smithy_query(query="shape",shape="LinearRing")`), so the
//! vertex that broke the requirement may not be echoed. The sentence is the same
//! wherever the write reports a refusal: per entry as a `BatchItemError` with `Code`
//! `"ValidationError"` inside the batch write's 200
//! (`smithy_query(query="shape",shape="BatchItemErrorCode")` — "Input fails to satisfy
//! the constraints specified by the service"), and as the `message` of a 400
//! `ValidationException` for the single write, which has no per-entry channel.
//!
//! The table spans what the rule generalises over: which geometry member holds the
//! ring (`Polygon`, `MultiPolygon`), how deep its subscript sits and which ordinal it
//! carries (the exterior ring, an interior ring, the component of a multipolygon), how
//! many vertices the open ring lists (4, 5, 8), and WHICH axis the last position
//! differs from the first on (longitude, latitude, both). A closed ring beside them is
//! the positive control, and the sibling winding refusal is a second control: the two
//! sentences are different diagnoses of the same ring list.
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, counter_clockwise_ring, emulator, Answer};

/// The `BatchItemError$Code` a per-entry refusal of a bad geometry carries.
const VALIDATION_ERROR: &str = "ValidationError";

/// One refused geometry: the geometry a write carries, and the sentence the service
/// must state about it — written out as a LITERAL so the wire text is pinned by text
/// rather than re-derived from the implementation's own template.
struct OpenRingCase {
    case: &'static str,
    geometry: fn() -> Value,
    message: &'static str,
}

/// The refused-geometry table.
fn open_ring_cases() -> Vec<OpenRingCase> {
    vec![
        OpenRingCase {
            case: "a four-vertex polygon ring whose last position differs in longitude",
            geometry: || {
                json!({
                    "Polygon": [[
                        [-122.40, 47.60],
                        [-122.30, 47.60],
                        [-122.30, 47.70],
                        [-122.35, 47.60],
                    ]]
                })
            },
            message: "'Geometry.Polygon[0]' contains an open ring. Close the ring by ensuring \
                      the first and last positions are equal.",
        },
        OpenRingCase {
            case: "a four-vertex polygon ring whose last position differs in latitude",
            geometry: || {
                json!({
                    "Polygon": [[
                        [-122.40, 47.60],
                        [-122.30, 47.60],
                        [-122.30, 47.70],
                        [-122.40, 47.65],
                    ]]
                })
            },
            message: "'Geometry.Polygon[0]' contains an open ring. Close the ring by ensuring \
                      the first and last positions are equal.",
        },
        OpenRingCase {
            case: "a five-vertex polygon ring whose last position differs on both axes",
            geometry: || {
                json!({
                    "Polygon": [[
                        [0.00, 0.00],
                        [0.02, 0.00],
                        [0.02, 0.02],
                        [0.00, 0.02],
                        [0.01, 0.01],
                    ]]
                })
            },
            message: "'Geometry.Polygon[0]' contains an open ring. Close the ring by ensuring \
                      the first and last positions are equal.",
        },
        OpenRingCase {
            case: "an eight-vertex polygon ring left open",
            geometry: || {
                json!({
                    "Polygon": [[
                        [0.00, 0.00],
                        [0.03, 0.00],
                        [0.04, 0.01],
                        [0.04, 0.03],
                        [0.03, 0.04],
                        [0.01, 0.04],
                        [0.00, 0.03],
                        [0.00, 0.01],
                    ]]
                })
            },
            message: "'Geometry.Polygon[0]' contains an open ring. Close the ring by ensuring \
                      the first and last positions are equal.",
        },
        OpenRingCase {
            case: "an open interior ring behind a closed exterior one, the polygon's ring 1",
            geometry: || {
                json!({
                    "Polygon": [
                        counter_clockwise_ring(0.0, 0.0, 0.05),
                        [
                            [-0.01, -0.01],
                            [-0.01, 0.01],
                            [0.01, 0.01],
                            [0.01, -0.01],
                        ],
                    ]
                })
            },
            message: "'Geometry.Polygon[1]' contains an open ring. Close the ring by ensuring \
                      the first and last positions are equal.",
        },
        OpenRingCase {
            case: "an open ring in a multipolygon's first component",
            geometry: || {
                json!({
                    "MultiPolygon": [
                        [[
                            [20.00, 20.00],
                            [20.02, 20.00],
                            [20.02, 20.02],
                            [20.01, 20.01],
                        ]],
                        [counter_clockwise_ring(-20.0, -20.0, 0.02)],
                    ]
                })
            },
            message: "'Geometry.MultiPolygon[0][0]' contains an open ring. Close the ring by \
                      ensuring the first and last positions are equal.",
        },
        OpenRingCase {
            case: "an open ring in a multipolygon's second component",
            geometry: || {
                json!({
                    "MultiPolygon": [
                        [counter_clockwise_ring(10.0, 10.0, 0.02)],
                        [[
                            [-10.00, -10.00],
                            [-9.98, -10.00],
                            [-9.98, -9.98],
                            [-9.99, -9.99],
                        ]],
                    ]
                })
            },
            message: "'Geometry.MultiPolygon[1][0]' contains an open ring. Close the ring by \
                      ensuring the first and last positions are equal.",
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

/// One geofence written through `PutGeofence`.
async fn put_geofence(
    router: &MultiServiceRouter,
    collection: &str,
    geofence: &str,
    geometry: Value,
) -> Answer {
    call(
        router,
        "PUT",
        &format!("/geofencing/v0/collections/{collection}/geofences/{geofence}"),
        Some(json!({ "Geometry": geometry })),
    )
    .await
}

/// A batch of geofences written through `BatchPutGeofence`.
async fn batch_put(router: &MultiServiceRouter, collection: &str, entries: Value) -> Answer {
    call(
        router,
        "POST",
        &format!("/geofencing/v0/collections/{collection}/put-geofences"),
        Some(json!({ "Entries": entries })),
    )
    .await
}

/// A named list member of a batch answer.
fn list(case: &str, body: &Value, member: &str) -> Vec<Value> {
    body.get(member)
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} list, got {body}"))
        .clone()
}

/// One member of a JSON object, as text.
fn text(case: &str, value: &Value, member: &str) -> String {
    value
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} member, got {value}"))
        .to_string()
}

#[tokio::test]
async fn a_single_write_refuses_an_open_ring_with_the_services_sentence() {
    let router = emulator();
    create_collection(&router, "fences").await;

    for (index, expected) in open_ring_cases().into_iter().enumerate() {
        let case = expected.case;
        let geofence = format!("open-{index}");
        let refused = put_geofence(&router, "fences", &geofence, (expected.geometry)()).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: an open ring must be refused with a 400, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?}",
            refused.body
        );
        let message = refused.message();
        assert_eq!(
            message, expected.message,
            "case {case:?}: expected message {:?}, got {message:?}",
            expected.message
        );
        // The refusal stored nothing: the geofence the write named does not exist.
        let read = call(
            &router,
            "GET",
            &format!("/geofencing/v0/collections/fences/geofences/{geofence}"),
            None,
        )
        .await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: a refused write must store nothing, got {} {:?}",
            read.status, read.body
        );
    }
}

#[tokio::test]
async fn a_batch_write_reports_an_open_ring_per_entry_with_the_same_sentence() {
    let router = emulator();
    create_collection(&router, "fences").await;

    let cases = open_ring_cases();
    let mut entries: Vec<Value> = cases
        .iter()
        .enumerate()
        .map(|(index, open)| {
            json!({ "GeofenceId": format!("open-{index}"), "Geometry": (open.geometry)() })
        })
        .collect();
    // The positive control: a closed, well-wound ring in the same batch is stored.
    entries.push(json!({
        "GeofenceId": "closed",
        "Geometry": { "Polygon": [counter_clockwise_ring(-30.0, 30.0, 0.02)] },
    }));

    let answered = batch_put(&router, "fences", json!(entries)).await;
    assert_eq!(
        answered.status, 200,
        "a batch write answers 200 whatever its entries carry, got {} {:?}",
        answered.status, answered.body
    );
    let body = answered.json();

    let stored: Vec<String> = list("the batch", &body, "Successes")
        .iter()
        .map(|entry| text("the batch", entry, "GeofenceId"))
        .collect();
    assert_eq!(
        stored,
        vec!["closed".to_string()],
        "case \"the batch\": only the closed ring may be stored, got {stored:?}"
    );

    let errors = list("the batch", &body, "Errors");
    assert_eq!(
        errors.len(),
        cases.len(),
        "case \"the batch\": every open ring must be reported, got {errors:?}"
    );
    for (index, expected) in cases.iter().enumerate() {
        let case = expected.case;
        let id = format!("open-{index}");
        let entry = errors
            .iter()
            .find(|entry| text(case, entry, "GeofenceId") == id)
            .unwrap_or_else(|| panic!("case {case:?}: entry {id:?} must be reported, got {errors:?}"));
        let error = entry
            .get("Error")
            .unwrap_or_else(|| panic!("case {case:?}: expected an Error member, got {entry}"));
        let message = text(case, error, "Message");
        assert_eq!(
            message, expected.message,
            "case {case:?}: expected Error.Message {:?}, got {message:?}",
            expected.message
        );
        let code = text(case, error, "Code");
        assert_eq!(
            code, VALIDATION_ERROR,
            "case {case:?}: expected Error.Code {VALIDATION_ERROR:?}, got {code:?}"
        );

        // The reported entry stored nothing, while the control in the same batch did.
        let read = call(
            &router,
            "GET",
            &format!("/geofencing/v0/collections/fences/geofences/{id}"),
            None,
        )
        .await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: a reported entry must store nothing, got {} {:?}",
            read.status, read.body
        );
    }

    let control = call(
        &router,
        "GET",
        "/geofencing/v0/collections/fences/geofences/closed",
        None,
    )
    .await;
    assert_eq!(
        control.status, 200,
        "case \"the closed control\": the stored geofence must be readable, got {} {:?}",
        control.status, control.body
    );
}

#[tokio::test]
async fn the_open_ring_sentence_names_only_the_ring_and_echoes_no_position() {
    // A `Position` is `@sensitive`, so the diagnosis may name the ring and nothing
    // the request sent — and the sentence is one fixed text, so a client matching it
    // sees the same words for every open ring.
    let router = emulator();
    create_collection(&router, "fences").await;

    for (index, expected) in open_ring_cases().into_iter().enumerate() {
        let case = expected.case;
        let refused =
            put_geofence(&router, "fences", &format!("text-{index}"), (expected.geometry)()).await;
        let message = refused.message();
        for echoed in ["47.6", "122.3", "20.02", "-9.98", "0.04"] {
            assert!(
                !message.contains(echoed),
                "case {case:?}: the sentence must echo no submitted coordinate, \
                 found {echoed:?} in {message:?}"
            );
        }
        let suffix = "contains an open ring. Close the ring by ensuring the first and last \
                      positions are equal.";
        assert!(
            message.ends_with(suffix),
            "case {case:?}: expected the sentence to end with {suffix:?}, got {message:?}"
        );
        let quoted = message
            .strip_suffix(suffix)
            .map(str::trim_end)
            .unwrap_or_default()
            .to_string();
        assert!(
            quoted.starts_with("'Geometry.") && quoted.ends_with("]'"),
            "case {case:?}: expected the sentence to quote the ring's bracketed path, \
             got {quoted:?}"
        );
    }
}

#[tokio::test]
async fn a_closed_ring_is_stored_and_a_mis_wound_one_keeps_its_own_sentence() {
    // The two controls the rule is read against: closing the ring is what the
    // sentence asks for and it is accepted, and the sibling winding refusal of the
    // same ring list keeps its own diagnosis rather than the open-ring one.
    let router = emulator();
    create_collection(&router, "fences").await;

    let accepted = put_geofence(
        &router,
        "fences",
        "closed",
        json!({ "Polygon": [counter_clockwise_ring(-122.35, 47.65, 0.02)] }),
    )
    .await;
    assert_eq!(
        accepted.status, 200,
        "case \"a closed ring\": the write must be served, got {} {:?}",
        accepted.status, accepted.body
    );

    // The same square listed the other way round: closed, so the only thing wrong
    // with it is its winding.
    let clockwise = put_geofence(
        &router,
        "fences",
        "clockwise",
        json!({
            "Polygon": [[
                [-122.40, 47.60],
                [-122.40, 47.70],
                [-122.30, 47.70],
                [-122.40, 47.60],
            ]]
        }),
    )
    .await;
    let message = clockwise.message();
    assert_eq!(
        message, "'Geometry.Polygon[0]' must be oriented counter-clockwise.",
        "case \"a clockwise ring\": expected the winding sentence, got {message:?}"
    );
}
