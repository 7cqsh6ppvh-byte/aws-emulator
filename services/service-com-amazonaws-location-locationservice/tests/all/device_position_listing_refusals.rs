// SPDX-License-Identifier: CC0-1.0

//! The two refusals a device-position LIST owes a request it cannot serve, end to
//! end over the wire.
//!
//! RULE 1: the `@length` MINIMUM a list's ELEMENT shape declares is enforced on every
//! element, so a `FilterGeometry` whose polygon holds a ring shorter than that
//! minimum is refused with the modelled `ValidationException` (400, `reason`
//! `FieldValidationFailed`) — the sentence quoting the offending element as the
//! request indexed it and the `fieldList` entry naming the full path to it —
//! rather than served as a page the geometry was never applied to.
//! `smithy_query(query="shape",shape="TrackingFilterGeometry,LinearRings,LinearRing",
//! model_path="services/service-com-amazonaws-location-locationservice/smithy-model/com-amazonaws-location-locationservice.json")`
//! reports `TrackingFilterGeometry$Polygon` -> `LinearRings` (`@length` min 1) whose
//! member `LinearRing` is `@length` min 4, matching that member's doc ("A polygon can
//! have between 4 and 1000 vertices"). Both bounds are asserted AT the published
//! minimum and at every step below it: the element bound is this fix's, and the
//! polygon's own is the one the request boundary already refuses, so one suite shows
//! the pair reading the same way.
//!
//! RULE 2: a tracker-scoped read resolves its `TrackerName` against stored trackers
//! first, so a name no tracker is stored under is refused with
//! `ResourceNotFoundException` (404) stating this service's `<Resource> not found:
//! <name>.` sentence — the same precondition every other tracker-scoped read of this
//! service applies — rather than answered with the empty page a tracker holding no
//! device reports, which is a different fact.
//!
//! Every call goes through the shared harness (`crate::harness`) as a separate HTTP
//! request against one shared engine, so what is asserted is what a client reads.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refused, call, counter_clockwise_ring, emulator, Answer};

/// The tracker every row that must be SERVED addresses, and the one the refused
/// rows are read against. Its own name satisfies `ResourceName`'s `^[-._\w]+$`, so
/// the only thing a row refuses is what it means to.
const TRACKER: &str = "listing-refusal-tracker";

/// The `ValidationExceptionReason` a value that was present and broke a rule is
/// reported under.
const FIELD_VALIDATION_FAILED: &str = "FieldValidationFailed";

/// SOURCE: `LinearRing` is `@length` min 4 — "A linear ring is an array of 4 or more
/// vertices, where the first and last vertex are the same".
const MIN_RING_VERTICES: usize = 4;

/// SOURCE: `TrackingFilterGeometry$Polygon` targets `LinearRings`, `@length` min 1.
const MIN_RINGS_PER_POLYGON: usize = 1;

/// One `ListDevicePositions` call against `tracker`.
async fn list(router: &MultiServiceRouter, tracker: &str, body: Value) -> Answer {
    call(
        router,
        "POST",
        &format!("/tracking/v0/trackers/{tracker}/list-positions"),
        Some(body),
    )
    .await
}

/// Create `name`, asserting the create was served.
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
        "CreateTracker {name:?}: expected 200, got {} {}",
        created.status, created.body
    );
}

/// An emulator holding one tracker with one device position, so a page is something
/// a served row can actually report.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_tracker(&router, TRACKER).await;
    let written = call(
        &router,
        "POST",
        &format!("/tracking/v0/trackers/{TRACKER}/positions"),
        Some(json!({
            "Updates": [{
                "DeviceId": "alpha",
                "SampleTime": "2024-05-01T08:00:00Z",
                "Position": [10.0, 10.0],
            }],
        })),
    )
    .await;
    assert_eq!(
        written.status, 200,
        "BatchUpdateDevicePosition must be served, got {} {}",
        written.status, written.body
    );
    router
}

/// A ring of `vertices` positions: the vertex COUNT is what a row varies, so the
/// positions themselves walk one well-formed convex boundary inside both WGS 84
/// domains, closed by repeating the first corner as the last wherever the count
/// leaves room to close at all.
fn ring_of(vertices: usize) -> Value {
    let corners = [[0.0, 0.0], [1.0, 0.0], [1.1, 1.0], [0.0, 1.0]];
    let ring: Vec<Value> = (0..vertices)
        .map(|index| {
            let corner = if vertices > 1 && index + 1 == vertices {
                corners[0]
            } else {
                corners[index % corners.len()]
            };
            json!(corner)
        })
        .collect();
    json!(ring)
}

/// The `fieldList` of a refusal body, as the pairs a client reads it as.
fn field_list(case: &str, body: &Value) -> Vec<(String, String)> {
    body.get("fieldList")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a fieldList, got {body}"))
        .iter()
        .map(|entry| {
            let text = |member: &str| {
                entry
                    .get(member)
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: a fieldList entry must carry {member}, got {entry}")
                    })
                    .to_string()
            };
            (text("name"), text("message"))
        })
        .collect()
}

/// Assert the three members the modelled `ValidationException` requires: the
/// sentence, the reason naming the failure's class, and one `fieldList` entry
/// naming where in the request the value sat and repeating that sentence.
fn assert_validation_body(case: &str, refused: &Answer, sentence: &str, named: &str) {
    assert_eq!(
        refused.status, 400,
        "case {case:?}: expected a 400 refusal, got {} {}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code(),
        "ValidationException",
        "case {case:?}: expected error code ValidationException, got {:?} ({})",
        refused.error_code(),
        refused.body
    );
    assert_eq!(
        refused.error_type.as_deref(),
        Some("ValidationException"),
        "case {case:?}: the refusal must name the error shape in x-amzn-errortype, got {:?}",
        refused.error_type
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
    assert_eq!(
        field_list(case, &body),
        vec![(named.to_string(), sentence.to_string())],
        "case {case:?}: expected fieldList [({named:?}, {sentence:?})], got {body}"
    );
}

#[tokio::test]
async fn a_filter_ring_shorter_than_the_modelled_minimum_is_refused_naming_that_ring() {
    let router = seeded().await;

    // The rows differ along what the rule generalises over: how far below the
    // minimum the ring falls (one vertex short, down to none at all), which ring of
    // the polygon carries it (the only ring, the first of several, a later one), and
    // whether the rings around it are well formed — a well-formed ring before the
    // short one is what shows the refusal names the ring the request got wrong
    // rather than the first one.
    let square = counter_clockwise_ring(0.5, 0.5, 0.25);
    let mut rows: Vec<(String, Value, usize)> = Vec::new();
    for short in 0..MIN_RING_VERTICES {
        rows.push((
            format!("the only ring, holding {short} vertices"),
            json!([ring_of(short)]),
            0,
        ));
        rows.push((
            format!("the first of two rings, holding {short} vertices"),
            json!([ring_of(short), square.clone()]),
            0,
        ));
        rows.push((
            format!("the second of two rings, holding {short} vertices"),
            json!([square.clone(), ring_of(short)]),
            1,
        ));
        rows.push((
            format!("the third of three rings, holding {short} vertices"),
            json!([square.clone(), square.clone(), ring_of(short)]),
            2,
        ));
    }

    for (case, polygon, index) in rows {
        let refused = list(
            &router,
            TRACKER,
            json!({ "FilterGeometry": { "Polygon": polygon } }),
        )
        .await;
        let sentence = format!("'Polygon[{index}]' must have length at least {MIN_RING_VERTICES}");
        assert_validation_body(
            &case,
            &refused,
            &sentence,
            &format!("FilterGeometry.Polygon[{index}]"),
        );
        // The sentence states the model's limit and no coordinate the request sent:
        // a `Position` is `@sensitive`.
        assert!(
            !refused.message().contains("0.0"),
            "case {case:?}: the sentence must echo no position the request sent, got {:?}",
            refused.message()
        );
    }
}

#[tokio::test]
async fn a_polygon_holding_no_ring_is_refused_against_the_polygons_own_minimum() {
    let router = seeded().await;

    // The bound one level up, which the request boundary refuses: the POLYGON
    // member's own `@length` minimum, stated about that member rather than about a
    // ring of it.
    let refused = list(
        &router,
        TRACKER,
        json!({ "FilterGeometry": { "Polygon": Vec::<Value>::new() } }),
    )
    .await;
    assert_validation_body(
        "a polygon holding no ring at all",
        &refused,
        &format!("'Polygon' must have length at least {MIN_RINGS_PER_POLYGON}"),
        "FilterGeometry.Polygon",
    );
}

#[tokio::test]
async fn a_filter_ring_at_the_published_minimum_is_served() {
    let router = seeded().await;

    // The other side of each bound: a ring holding exactly the fewest vertices the
    // model admits is inside it, and so is one holding more, so neither is refused
    // for a length — whatever region it encloses.
    let square = counter_clockwise_ring(0.5, 0.5, 0.25);
    for (case, polygon) in [
        (
            "one ring at the published minimum",
            json!([ring_of(MIN_RING_VERTICES)]),
        ),
        (
            "one ring a vertex past the minimum",
            json!([ring_of(MIN_RING_VERTICES + 1)]),
        ),
        (
            "the fewest rings a polygon may hold",
            json!(vec![ring_of(MIN_RING_VERTICES); MIN_RINGS_PER_POLYGON]),
        ),
        (
            "an exterior ring with a hole inside it, both at the minimum",
            json!([counter_clockwise_ring(0.5, 0.5, 0.4), square.clone()]),
        ),
    ] {
        let served = list(
            &router,
            TRACKER,
            json!({ "FilterGeometry": { "Polygon": polygon } }),
        )
        .await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: a polygon inside every modelled bound must be served, got {} {}",
            served.status, served.body
        );
        assert!(
            served.json().get("Entries").is_some(),
            "case {case:?}: a served page carries its Entries, got {}",
            served.body
        );
    }
}

#[tokio::test]
async fn a_listing_of_a_tracker_that_is_not_stored_is_refused_as_not_found() {
    let router = seeded().await;

    // A tracker created and then deleted is a name nothing is stored under too, so
    // it is read against the same rule.
    create_tracker(&router, "listing-refusal-deleted").await;
    let deleted = call(
        &router,
        "DELETE",
        "/tracking/v0/trackers/listing-refusal-deleted",
        None,
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "DeleteTracker must be served, got {} {}",
        deleted.status, deleted.body
    );

    // The rows differ in HOW the name misses — never created, created and deleted,
    // differing from a stored name only in case, a name one character longer — and
    // in what else the request asks for, so the refusal is shown to be about the
    // tracker rather than about the rest of the request.
    let names = [
        ("a name never created", "listing-refusal-absent"),
        ("a name created and then deleted", "listing-refusal-deleted"),
        (
            "a name differing from a stored one only in case",
            "Listing-Refusal-Tracker",
        ),
        (
            "a name a character longer than a stored one",
            "listing-refusal-trackers",
        ),
    ];
    let bodies = [
        ("no other member", json!({})),
        ("a page size", json!({ "MaxResults": 1 })),
        (
            "a filter geometry",
            json!({ "FilterGeometry": { "Polygon": [counter_clockwise_ring(0.5, 0.5, 0.25)] } }),
        ),
    ];
    for (named, tracker) in names {
        for (asked, body) in &bodies {
            let case = format!("{named}, asking for {asked}");
            let refused = list(&router, tracker, body.clone()).await;
            assert_refused(
                &case,
                &refused,
                404,
                "ResourceNotFoundException",
                &format!("Tracker not found: {tracker}."),
            );
        }
    }
}

#[tokio::test]
async fn a_listing_of_a_stored_tracker_is_still_served() {
    let router = seeded().await;

    // The other half of the rule: a name a tracker IS stored under is served, and a
    // stored tracker holding no device at all still reports the empty page rather
    // than the not-found refusal — the two facts a caller branches on.
    create_tracker(&router, "listing-refusal-empty").await;
    for (case, tracker, reported) in [
        ("a tracker holding one device", TRACKER, vec!["alpha"]),
        ("a tracker holding none", "listing-refusal-empty", vec![]),
    ] {
        let served = list(&router, tracker, json!({})).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: a stored tracker must be served, got {} {}",
            served.status, served.body
        );
        let devices: Vec<String> = served
            .json()
            .get("Entries")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: expected Entries, got {}", served.body))
            .iter()
            .map(|entry| {
                entry
                    .get("DeviceId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        assert_eq!(
            devices, reported,
            "case {case:?}: expected {reported:?}, got {devices:?}"
        );
    }
}
