// SPDX-License-Identifier: CC0-1.0

//! The sentences a geofence geometry is refused with when it sets more than one of
//! the members that each describe a WHOLE geometry, and when a `Circle` radius falls
//! outside one of the bounds its member publishes.
//!
//! RULE (members): a geometry that sets more than one of the mutually exclusive
//! members of `GeofenceGeometry` is refused with the fixed sentence `"Only one of
//! the following fields may be set within '<containing member>': '<member>',
//! ... ."` — the containing member named first, then EVERY mutually exclusive member
//! the shape declares, each quoted on its own and listed in the order the shape's
//! doc enumerates them, whichever of them the request actually set. The requirement
//! is the `GeofenceGeometry` doc's "A geofence geometry can be a circle, a polygon,
//! or a multipolygon. `Polygon` and `MultiPolygon` geometries can be defined using
//! their respective parameters, or encoded in Geobuf format using the `Geobuf`
//! parameter. Including multiple geometry types in the same request will return a
//! validation error." (`smithy_query(query="shape",shape="GeofenceGeometry")`).
//!
//! RULE (bounds): a numeric member outside a bound its member documents is refused
//! with a sentence stating the ONE bound it broke, in the unit that member is
//! documented in — never the whole admitted interval. `Circle$Radius` is documented
//! "The radius of the circle in meters. Must be greater than zero and no larger than
//! 100,000 (100 kilometers)." (`smithy_query(query="shape",shape="Circle")`), so a
//! radius that is not greater than zero is refused against the lower bound and one
//! past the ceiling against the upper bound, each in metres.
//!
//! Both sentences are the same wherever a geofence write reports a refusal: per entry
//! as a `BatchItemError` with `Code` `"ValidationError"` inside `BatchPutGeofence`'s
//! 200, and as the `message` (and the single `fieldList` entry) of a 400
//! `ValidationException` for `PutGeofence`, which has no per-entry channel.
//!
//! The tables span what the rules generalise over: every combination of two, three
//! and four of the mutually exclusive members; the sign and size of a radius outside
//! each bound (zero, negative zero, a small and a large negative, one metre and far
//! past the ceiling); and the published bounds themselves, which are inside.
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, counter_clockwise_ring, emulator, Answer};

/// The `BatchItemError$Code` every per-entry refusal of a bad geometry carries:
/// the `BatchItemErrorCode` member for "Input fails to satisfy the constraints
/// specified by the service".
const VALIDATION_ERROR: &str = "ValidationError";

/// The sentence a geometry setting more than one of its mutually exclusive members
/// is refused with, written out as a LITERAL so the wire text is pinned by text
/// rather than re-derived from the implementation's own template.
const ONLY_ONE_MEMBER: &str =
    "Only one of the following fields may be set within 'Geometry': 'Circle', 'Polygon', \
     'MultiPolygon', 'Geobuf'.";

/// The sentence a radius that is not greater than zero is refused with: the member
/// path and the LOWER bound it broke, in metres.
const RADIUS_LOWER_BOUND: &str = "'Geometry.Circle.Radius' must be greater than 0 m.";

/// The sentence a radius past the published ceiling is refused with: the same member
/// path and the UPPER bound it broke, in metres.
const RADIUS_UPPER_BOUND: &str = "'Geometry.Circle.Radius' must be no larger than 100000 m.";

/// The `ValidationExceptionReason` a value that was present and broke a rule is
/// reported under (`smithy_query(query="shape",shape="ValidationExceptionReason")`).
const FIELD_VALIDATION_FAILED: &str = "FieldValidationFailed";

/// The members of `GeofenceGeometry` that each describe a WHOLE geometry, in the
/// order the shape's doc enumerates them — the catalog both rules read. Source:
/// `smithy_query(query="shape",shape="GeofenceGeometry")`, whose members are exactly
/// `Polygon`, `MultiPolygon`, `Circle` and `Geobuf`.
const GEOMETRY_MEMBERS: [&str; 4] = ["Circle", "Polygon", "MultiPolygon", "Geobuf"];

/// A WELL-FORMED value for one of those members, so a row that sets two of them
/// breaks the exclusivity rule and nothing else.
fn member_value(member: &str) -> Value {
    match member {
        "Circle" => json!({ "Center": [-122.33, 47.60], "Radius": 500.0 }),
        "Polygon" => json!([counter_clockwise_ring(-122.35, 47.65, 0.01)]),
        "MultiPolygon" => json!([[counter_clockwise_ring(10.0, 10.0, 0.01)]]),
        // A blob member travels base64-encoded: "The Geobuf must be
        // Base64-encoded." Any non-empty encoding names a geometry.
        "Geobuf" => json!("R2VvYnVmLWJsb2I="),
        other => panic!("GeofenceGeometry declares no member {other:?}"),
    }
}

/// A `Geometry` setting exactly the named members.
fn geometry_of(members: &[&str]) -> Value {
    let mut geometry = Map::new();
    for member in members {
        geometry.insert((*member).to_string(), member_value(member));
    }
    Value::Object(geometry)
}

/// Every combination of TWO OR MORE of the mutually exclusive members: the six
/// pairs, the four triples and all four at once. Each one must be refused with the
/// same sentence, which is what "fixed text" means — the sentence does not depend on
/// which members the request set.
fn mixed_geometry_cases() -> Vec<(String, Vec<&'static str>)> {
    let mut cases = Vec::new();
    for mask in 0_u8..(1 << GEOMETRY_MEMBERS.len()) {
        let chosen: Vec<&'static str> = GEOMETRY_MEMBERS
            .iter()
            .enumerate()
            .filter(|(index, _)| mask & (1 << index) != 0)
            .map(|(_, member)| *member)
            .collect();
        if chosen.len() < 2 {
            continue;
        }
        cases.push((chosen.join(" + "), chosen));
    }
    cases
}

/// One radius outside a bound: the value to submit and the sentence it must be
/// refused with.
struct RadiusCase {
    case: &'static str,
    radius: f64,
    message: &'static str,
}

/// The out-of-bound radius table. Rows differ along which of the two published
/// bounds they break and how far past it they sit, so each sentence is read against
/// several values rather than one.
fn radius_cases() -> Vec<RadiusCase> {
    vec![
        RadiusCase {
            case: "a radius of zero",
            radius: 0.0,
            message: RADIUS_LOWER_BOUND,
        },
        RadiusCase {
            case: "a radius of negative zero",
            radius: -0.0,
            message: RADIUS_LOWER_BOUND,
        },
        RadiusCase {
            case: "a radius just below zero",
            radius: -0.000_001,
            message: RADIUS_LOWER_BOUND,
        },
        RadiusCase {
            case: "a whole metre below zero",
            radius: -1.0,
            message: RADIUS_LOWER_BOUND,
        },
        RadiusCase {
            case: "a radius as far below zero as the ceiling is above it",
            radius: -100_000.0,
            message: RADIUS_LOWER_BOUND,
        },
        RadiusCase {
            case: "a radius half a metre past the ceiling",
            radius: 100_000.5,
            message: RADIUS_UPPER_BOUND,
        },
        RadiusCase {
            case: "a radius one metre past the ceiling",
            radius: 100_001.0,
            message: RADIUS_UPPER_BOUND,
        },
        RadiusCase {
            case: "a radius ten times the ceiling",
            radius: 1_000_000.0,
            message: RADIUS_UPPER_BOUND,
        },
    ]
}

/// The circle geometry of one radius row, centred on an in-domain coordinate so the
/// radius is the only thing wrong with it.
fn circle_of(radius: f64) -> Value {
    json!({ "Circle": { "Center": [-122.33, 47.60], "Radius": radius } })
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

/// The `Error` of the batch entry keyed to `geofence_id`.
fn reported_error(case: &str, body: &Value, geofence_id: &str) -> Value {
    let errors = list(case, body, "Errors");
    let entry = errors
        .iter()
        .find(|entry| text(case, entry, "GeofenceId") == geofence_id)
        .unwrap_or_else(|| {
            panic!("case {case:?}: entry {geofence_id:?} must be reported, got {errors:?}")
        });
    entry
        .get("Error")
        .unwrap_or_else(|| panic!("case {case:?}: expected an Error member, got {entry}"))
        .clone()
}

/// Assert a single write was refused 400 `ValidationException` stating `sentence`,
/// with `member` as the one `fieldList` entry's name.
fn assert_single_write_refusal(case: &str, refused: &Answer, member: &str, sentence: &str) {
    assert_eq!(
        refused.status, 400,
        "case {case:?}: expected a 400 refusal, got {} {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code(),
        "ValidationException",
        "case {case:?}: expected ValidationException, got {:?}",
        refused.body
    );
    assert_eq!(
        refused.message(),
        sentence,
        "case {case:?}: expected message {sentence:?}, got {:?}",
        refused.message()
    );
    let body = refused.json();
    assert_eq!(
        body.get("reason").and_then(Value::as_str),
        Some(FIELD_VALIDATION_FAILED),
        "case {case:?}: expected reason {FIELD_VALIDATION_FAILED:?}, got {body}"
    );
    let entries = list(case, &body, "fieldList");
    let reported: Vec<(String, String)> = entries
        .iter()
        .map(|entry| (text(case, entry, "name"), text(case, entry, "message")))
        .collect();
    assert_eq!(
        reported,
        vec![(member.to_string(), sentence.to_string())],
        "case {case:?}: expected fieldList [({member:?}, {sentence:?})], got {reported:?}"
    );
}

#[tokio::test]
async fn a_geometry_setting_several_members_is_refused_with_the_fixed_exclusivity_sentence() {
    let router = emulator();
    create_collection(&router, "fences").await;

    for (index, (case, members)) in mixed_geometry_cases().into_iter().enumerate() {
        let geofence = format!("mixed-{index}");
        let refused = put_geofence(&router, "fences", &geofence, geometry_of(&members)).await;
        assert_single_write_refusal(&case, &refused, "Geometry", ONLY_ONE_MEMBER);

        // The sentence names the containing member and every member that may be set
        // in it instead, each quoted on its own — not only the ones this request
        // carried, and not as a bracketed list.
        let message = refused.message();
        for member in GEOMETRY_MEMBERS {
            assert!(
                message.contains(&format!("'{member}'")),
                "case {case:?}: the sentence must quote {member:?} on its own, got {message:?}"
            );
        }
        assert!(
            !message.contains('[') && !message.contains(']'),
            "case {case:?}: the sentence lists the members quoted, not bracketed, got {message:?}"
        );

        // A refused write stores nothing.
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
async fn a_batch_reports_every_mixed_geometry_entry_with_that_same_sentence() {
    let router = emulator();
    create_collection(&router, "fences").await;

    let cases = mixed_geometry_cases();
    // `BatchPutGeofence$Entries` is `@length 1..10`, so the table is sent in chunks
    // the model admits, each chunk carrying a well-formed control entry beside the
    // mixed ones.
    for (chunk_index, chunk) in cases.chunks(5).enumerate() {
        let mut entries: Vec<Value> = chunk
            .iter()
            .enumerate()
            .map(|(index, (_, members))| {
                json!({
                    "GeofenceId": format!("mixed-{chunk_index}-{index}"),
                    "Geometry": geometry_of(members),
                })
            })
            .collect();
        let control = format!("single-{chunk_index}");
        entries.push(json!({
            "GeofenceId": control.clone(),
            "Geometry": { "Circle": { "Center": [-122.33, 47.60], "Radius": 500.0 } },
        }));

        let answered = batch_put(&router, "fences", json!(entries)).await;
        assert_eq!(
            answered.status, 200,
            "chunk {chunk_index}: a batch write answers 200 whatever its entries carry, \
             got {} {:?}",
            answered.status, answered.body
        );
        let body = answered.json();

        let stored: Vec<String> = list(&control, &body, "Successes")
            .iter()
            .map(|entry| text(&control, entry, "GeofenceId"))
            .collect();
        assert_eq!(
            stored,
            vec![control.clone()],
            "chunk {chunk_index}: only the entry naming ONE member may be stored, got {stored:?}"
        );

        for (index, (case, _)) in chunk.iter().enumerate() {
            let id = format!("mixed-{chunk_index}-{index}");
            let error = reported_error(case, &body, &id);
            assert_eq!(
                text(case, &error, "Message"),
                ONLY_ONE_MEMBER,
                "case {case:?}: expected Error.Message {ONLY_ONE_MEMBER:?}, got {error}"
            );
            assert_eq!(
                text(case, &error, "Code"),
                VALIDATION_ERROR,
                "case {case:?}: expected Error.Code {VALIDATION_ERROR:?}, got {error}"
            );
        }
    }
}

#[tokio::test]
async fn a_radius_outside_a_bound_is_refused_with_the_bound_it_broke() {
    let router = emulator();
    create_collection(&router, "fences").await;

    for (index, row) in radius_cases().into_iter().enumerate() {
        let case = row.case;
        let geofence = format!("radius-{index}");
        let refused = put_geofence(&router, "fences", &geofence, circle_of(row.radius)).await;
        assert_single_write_refusal(
            case,
            &refused,
            "Geometry.Circle.Radius",
            row.message,
        );

        // The sentence states ONE bound: the lower-bound refusal does not restate
        // the ceiling, and the upper-bound refusal does not restate the floor.
        let message = refused.message();
        if row.message == RADIUS_LOWER_BOUND {
            assert!(
                !message.contains("100000") && !message.contains("100,000"),
                "case {case:?}: the lower-bound sentence must not restate the ceiling, \
                 got {message:?}"
            );
        } else {
            assert!(
                !message.contains("greater than 0"),
                "case {case:?}: the upper-bound sentence must not restate the floor, \
                 got {message:?}"
            );
        }
        // It is stated in the unit the member documents, and echoes no submitted
        // radius (`Circle` and its `Radius` are `@sensitive`). A row submitting the
        // bound itself is not read for an echo: the bound is part of the sentence.
        assert!(
            message.ends_with(" m."),
            "case {case:?}: the sentence states the bound in metres, got {message:?}"
        );
        let submitted = format!("{}", row.radius);
        if row.radius != 0.0 {
            assert!(
                !message.contains(&submitted),
                "case {case:?}: the sentence must echo no submitted radius, \
                 found {submitted:?} in {message:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_batch_reports_each_radius_entry_with_the_bound_it_broke() {
    let router = emulator();
    create_collection(&router, "fences").await;

    let cases = radius_cases();
    for (chunk_index, chunk) in cases.chunks(4).enumerate() {
        let entries: Vec<Value> = chunk
            .iter()
            .enumerate()
            .map(|(index, row)| {
                json!({
                    "GeofenceId": format!("radius-{chunk_index}-{index}"),
                    "Geometry": circle_of(row.radius),
                })
            })
            .collect();
        let answered = batch_put(&router, "fences", json!(entries)).await;
        assert_eq!(
            answered.status, 200,
            "chunk {chunk_index}: a batch write answers 200 whatever its entries carry, \
             got {} {:?}",
            answered.status, answered.body
        );
        let body = answered.json();
        assert!(
            list("the chunk", &body, "Successes").is_empty(),
            "chunk {chunk_index}: no radius outside a bound may be stored, got {body}"
        );
        for (index, row) in chunk.iter().enumerate() {
            let case = row.case;
            let error = reported_error(case, &body, &format!("radius-{chunk_index}-{index}"));
            assert_eq!(
                text(case, &error, "Message"),
                row.message,
                "case {case:?}: expected Error.Message {:?}, got {error}",
                row.message
            );
            assert_eq!(
                text(case, &error, "Code"),
                VALIDATION_ERROR,
                "case {case:?}: expected Error.Code {VALIDATION_ERROR:?}, got {error}"
            );
        }
    }
}

#[tokio::test]
async fn one_member_and_a_radius_inside_its_bounds_are_accepted() {
    // The other side of both rules: a geometry naming exactly ONE member is stored,
    // and both published radius bounds are themselves inside — the smallest radius
    // greater than zero and the documented ceiling of 100,000 metres.
    let router = emulator();
    create_collection(&router, "fences").await;

    for (index, member) in GEOMETRY_MEMBERS.into_iter().enumerate() {
        let geofence = format!("one.member-{index}");
        let stored = put_geofence(
            &router,
            "fences",
            &geofence,
            geometry_of(&[member]),
        )
        .await;
        assert_eq!(
            stored.status, 200,
            "case {member:?}: a geometry naming one member must be stored, got {} {:?}",
            stored.status, stored.body
        );
        let read = call(
            &router,
            "GET",
            &format!("/geofencing/v0/collections/fences/geofences/{geofence}"),
            None,
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {member:?}: the stored geofence must be readable, got {} {:?}",
            read.status, read.body
        );
    }

    for (case, radius) in [
        ("the smallest radius greater than zero", f64::MIN_POSITIVE),
        ("one metre", 1.0),
        ("the published ceiling", 100_000.0),
    ] {
        let accepted = put_geofence(
            &router,
            "fences",
            &format!("inside-{}", radius.to_bits()),
            circle_of(radius),
        )
        .await;
        assert_eq!(
            accepted.status, 200,
            "case {case:?}: a radius inside its bounds must be stored, got {} {:?}",
            accepted.status, accepted.body
        );
    }
}
