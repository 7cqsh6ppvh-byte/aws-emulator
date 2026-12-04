// SPDX-License-Identifier: CC0-1.0

//! What `ListGeofences` reports once a `BatchDeleteGeofence` has taken effect.
//!
//! RULE: a batch delete removes from the named collection every geofence it holds
//! under one of the named `GeofenceId`s, so the listing that projects what the
//! collection holds reports only the geofences that SURVIVED the delete — the ids a
//! batch removed are gone from every later page of it, whatever page size it is read
//! with, and a collection the delete drained is answered 200 with `Entries` present
//! as an empty list (the member is `@required`, so never missing) and no `NextToken`.
//! An id the collection does not hold removes nothing and is reported per entry in
//! `Errors` with `Code` `"ResourceNotFoundError"` without stopping the ids named
//! beside it being removed, and because the listing only reports
//! (`smithy_query(query="operation",operation="ListGeofences")`: `@readonly`,
//! `POST /geofencing/v0/collections/{CollectionName}/list-geofences`), reading the
//! drained collection again answers the same thing, which is what lets a client poll
//! for the drain. Deletion is addressed by collection, so another collection holding
//! the same ids keeps listing them.
//!
//! The table spans what the rule generalises over: how many geofences the collection
//! holds (1 up to the modelled batch maximum of 10), the write they arrived through
//! (`PutGeofence` and `BatchPutGeofence`), the geometry member each was stored with
//! (circle, polygon, multipolygon), how much of the collection the batch deletes (all
//! of it, a subset), how many ids of the batch the collection never held and where
//! they sit in it (none, one last, two around the held ones), and the page size the
//! listing after the delete is read with (the default, and one entry per page so the
//! whole token chain is walked).
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine: a geofence a later listing does
//! not report is absent because the delete PERSISTED, not because one request
//! rewrote its own answer.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, clockwise_ring, counter_clockwise_ring, emulator, next_token, Answer};

/// Largest batch one delete can name: `BatchDeleteGeofenceRequest$GeofenceIds` is
/// `len 1..10` (`smithy_query(query="operation",operation="BatchDeleteGeofence")`).
const MAX_IDS_PER_BATCH: usize = 10;

/// The `BatchItemError$Code` a per-entry failure about a geofence the collection does
/// not hold carries: the `BatchItemErrorCode` member for "The target resource does
/// not exist" (`smithy_query(query="shape",shape="BatchItemErrorCode")`).
const RESOURCE_NOT_FOUND_ERROR: &str = "ResourceNotFoundError";

/// How often a drained listing is read again: the listing reports and writes nothing,
/// so a client polling for the drain is answered the same every time.
const REPEATED_LISTINGS: usize = 3;

/// The geometry the geofence at `index` is written with: the rows walk the three
/// geometry members a geofence can be measured by, so the drain is read against more
/// than one shape of stored geometry.
fn geometry_for(index: usize) -> Value {
    let longitude = -122.33 + index as f64 * 0.1;
    match index % 3 {
        0 => json!({ "Circle": { "Center": [longitude, 47.60], "Radius": 500.0 } }),
        1 => json!({ "Polygon": [counter_clockwise_ring(longitude, 47.60, 0.01)] }),
        _ => json!({
            "MultiPolygon": [
                [counter_clockwise_ring(longitude, 47.60, 0.01)],
                [counter_clockwise_ring(longitude, 48.60, 0.01)],
            ]
        }),
    }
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

/// Store the geofences `ids` names in `collection`, through the write path the row
/// asks for: one `PutGeofence` per geofence, or one `BatchPutGeofence` for all of
/// them.
async fn store_geofences(
    router: &MultiServiceRouter,
    collection: &str,
    ids: &[String],
    through_batch_put: bool,
) {
    if through_batch_put {
        let entries: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(index, id)| json!({ "GeofenceId": id, "Geometry": geometry_for(index) }))
            .collect();
        let answer = call(
            router,
            "POST",
            &format!("/geofencing/v0/collections/{collection}/put-geofences"),
            Some(json!({ "Entries": entries })),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "the setup batch write must be served, got {} {:?}",
            answer.status, answer.body
        );
        let body = answer.json();
        assert!(
            body.get("Errors")
                .and_then(Value::as_array)
                .is_some_and(|errors| errors.is_empty()),
            "the setup batch must store every entry, got {body}"
        );
        return;
    }
    for (index, id) in ids.iter().enumerate() {
        let answer = call(
            router,
            "PUT",
            &format!("/geofencing/v0/collections/{collection}/geofences/{id}"),
            Some(json!({ "Geometry": geometry_for(index) })),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "the setup write of {id:?} must be served, got {} {:?}",
            answer.status, answer.body
        );
    }
}

async fn batch_delete(router: &MultiServiceRouter, collection: &str, ids: &[String]) -> Answer {
    call(
        router,
        "POST",
        &format!("/geofencing/v0/collections/{collection}/delete-geofences"),
        Some(json!({ "GeofenceIds": ids })),
    )
    .await
}

/// One `ListGeofences` call.
async fn list_geofences(
    router: &MultiServiceRouter,
    collection: &str,
    max_results: Option<i32>,
    token: Option<&str>,
) -> Answer {
    let mut body = Map::new();
    if let Some(max) = max_results {
        body.insert("MaxResults".to_string(), json!(max));
    }
    if let Some(cursor) = token {
        body.insert("NextToken".to_string(), json!(cursor));
    }
    call(
        router,
        "POST",
        &format!("/geofencing/v0/collections/{collection}/list-geofences"),
        Some(Value::Object(body)),
    )
    .await
}

/// The `Entries` list of a served listing, which the member being `@required` means
/// is always present — an empty collection carries `[]`, not a missing member.
fn entries(case: &str, answer: &Answer) -> Vec<Value> {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the listing must be served, got {} {:?}",
        answer.status, answer.body
    );
    let body = answer.json();
    let found = body
        .get("Entries")
        .unwrap_or_else(|| panic!("case {case:?}: Entries must be present, got {body}"));
    found
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: Entries must be a list, got {found}"))
        .clone()
}

/// Every `GeofenceId` the listing of `collection` still reports, walked across the
/// whole token chain and sorted, so a row can compare it against what it expects the
/// collection to hold.
async fn listed_ids(
    router: &MultiServiceRouter,
    collection: &str,
    max_results: Option<i32>,
    case: &str,
) -> Vec<String> {
    let mut walked: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    // Bounded by the largest set a row stores: one page per geofence is the longest
    // walk of it, and a longer chain would be a token that never ends.
    for _ in 0..=MAX_IDS_PER_BATCH {
        let answer = list_geofences(router, collection, max_results, token.as_deref()).await;
        for entry in entries(case, &answer) {
            walked.push(
                entry
                    .get("GeofenceId")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: every entry names a GeofenceId, got {entry}")
                    })
                    .to_string(),
            );
        }
        token = next_token(&answer);
        if token.is_none() {
            break;
        }
    }
    assert_eq!(
        token, None,
        "case {case:?}: the walk of {collection:?} must end without a further token, \
         got {token:?}"
    );
    walked.sort();
    walked
}

/// The `GeofenceId`s a batch answer reported per entry in `Errors`, sorted, each
/// checked to carry the code a geofence the collection does not hold is reported
/// with.
fn reported_ids(case: &str, answer: &Answer) -> Vec<String> {
    let body = answer.json();
    let mut ids: Vec<String> = body
        .get("Errors")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected an Errors list, got {body}"))
        .iter()
        .map(|entry| {
            let id = entry
                .get("GeofenceId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: an error entry names an id, got {entry}"))
                .to_string();
            assert_eq!(
                entry
                    .get("Error")
                    .and_then(|error| error.get("Code"))
                    .and_then(Value::as_str),
                Some(RESOURCE_NOT_FOUND_ERROR),
                "case {case:?}: entry {id:?} must carry Code {RESOURCE_NOT_FOUND_ERROR:?}, \
                 got {entry}"
            );
            id
        })
        .collect();
    ids.sort();
    ids
}

/// RULE, for a collection the delete drained: the listing is 200 with `Entries` an
/// EMPTY list and no `NextToken`, and stays that way however often it is read.
async fn assert_drained(router: &MultiServiceRouter, collection: &str, case: &str) {
    for attempt in 1..=REPEATED_LISTINGS {
        let read = format!("{case}, listing {attempt}");
        let answer = list_geofences(router, collection, None, None).await;
        let found = entries(&read, &answer);
        assert!(
            found.is_empty(),
            "case {read:?}: a drained collection must list nothing, got {found:?}"
        );
        assert_eq!(
            answer.json().get("NextToken"),
            None,
            "case {read:?}: a drained collection names no further page, got {:?}",
            answer.body
        );
    }
}

/// One row of the drain table.
struct DrainCase {
    case: &'static str,
    /// How many geofences the collection holds before the delete.
    stored: usize,
    /// The write they arrive through: `BatchPutGeofence` when set, else `PutGeofence`.
    through_batch_put: bool,
    /// Which of the stored geofences the delete batch names, by position.
    delete_held: &'static [usize],
    /// Ids named in the same batch that the collection never held, in the order they
    /// sit in it.
    delete_unknown: &'static [&'static str],
    /// The page size the listing after the delete is read with.
    max_results: Option<i32>,
}

/// The drain table. Rows differ along the stored-set size, the write path, how much
/// of the set the batch deletes, how many of its ids are unknown and where they sit,
/// and the page size the listing is read with.
fn drain_cases() -> Vec<DrainCase> {
    vec![
        DrainCase {
            case: "one geofence, deleted alone",
            stored: 1,
            through_batch_put: false,
            delete_held: &[0],
            delete_unknown: &[],
            max_results: None,
        },
        DrainCase {
            case: "one geofence, deleted beside an id the collection never held",
            stored: 1,
            through_batch_put: true,
            delete_held: &[0],
            delete_unknown: &["never-stored"],
            max_results: None,
        },
        DrainCase {
            case: "two geofences, both deleted in one batch",
            stored: 2,
            through_batch_put: true,
            delete_held: &[0, 1],
            delete_unknown: &[],
            max_results: None,
        },
        DrainCase {
            case: "two geofences deleted between two ids the collection never held",
            stored: 2,
            through_batch_put: false,
            delete_held: &[0, 1],
            delete_unknown: &["ghost-a", "ghost-z"],
            max_results: None,
        },
        DrainCase {
            case: "three stored, the middle one left behind",
            stored: 3,
            through_batch_put: false,
            delete_held: &[0, 2],
            delete_unknown: &[],
            max_results: None,
        },
        DrainCase {
            case: "four stored, one deleted, read two entries at a time",
            stored: 4,
            through_batch_put: true,
            delete_held: &[1],
            delete_unknown: &[],
            max_results: Some(2),
        },
        DrainCase {
            case: "a full batch of ten deleted, read one entry at a time",
            stored: MAX_IDS_PER_BATCH,
            through_batch_put: true,
            delete_held: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
            delete_unknown: &[],
            max_results: Some(1),
        },
    ]
}

#[tokio::test]
async fn a_listing_after_a_batch_delete_reports_only_the_geofences_that_survived_it() {
    for DrainCase {
        case,
        stored,
        through_batch_put,
        delete_held,
        delete_unknown,
        max_results,
    } in drain_cases()
    {
        let router = emulator();
        create_collection(&router, "fences").await;
        // A second collection holding the SAME ids: deletion is addressed by
        // collection, so its listing may lose nothing.
        create_collection(&router, "other-fences").await;

        let mut ids: Vec<String> = (0..stored).map(|index| format!("fence-{index}")).collect();
        store_geofences(&router, "fences", &ids, through_batch_put).await;
        store_geofences(&router, "other-fences", &ids, through_batch_put).await;
        ids.sort();

        let before = listed_ids(&router, "fences", max_results, case).await;
        assert_eq!(
            before, ids,
            "case {case:?}: the listing must report every stored geofence before the \
             delete, got {before:?}"
        );

        let named: Vec<String> = delete_held
            .iter()
            .map(|index| format!("fence-{index}"))
            .chain(delete_unknown.iter().map(|id| (*id).to_string()))
            .collect();
        let answered = batch_delete(&router, "fences", &named).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: the batch delete must be served, got {} {:?}",
            answered.status, answered.body
        );
        let mut unknown: Vec<String> = delete_unknown.iter().map(|id| (*id).to_string()).collect();
        unknown.sort();
        assert_eq!(
            reported_ids(case, &answered),
            unknown,
            "case {case:?}: exactly the ids the collection does not hold are reported, \
             got {:?}",
            answered.body
        );

        let mut remaining: Vec<String> = (0..stored)
            .filter(|index| !delete_held.contains(index))
            .map(|index| format!("fence-{index}"))
            .collect();
        remaining.sort();
        let after = listed_ids(&router, "fences", max_results, case).await;
        assert_eq!(
            after, remaining,
            "case {case:?}: the listing must report only the surviving geofences \
             {remaining:?}, got {after:?}"
        );

        if remaining.is_empty() {
            assert_drained(&router, "fences", case).await;
        }

        let elsewhere = listed_ids(&router, "other-fences", max_results, case).await;
        assert_eq!(
            elsewhere, ids,
            "case {case:?}: the other collection must keep listing every geofence, \
             got {elsewhere:?}"
        );
    }
}

#[tokio::test]
async fn a_mixed_batch_put_lists_only_its_accepted_entry_and_the_delete_drains_it() {
    // A batch write judges each entry on its own: the ones it refuses are stored by
    // nobody, so the listing reports only the accepted geofence — and once the delete
    // removes that one, the listing drains, which is how a caller tells "refused"
    // from "deleted".
    let router = emulator();
    create_collection(&router, "fences").await;

    let written = call(
        &router,
        "POST",
        "/geofencing/v0/collections/fences/put-geofences",
        Some(json!({
            "Entries": [
                // A clockwise EXTERIOR ring, which the `GeofenceGeometry$Polygon` doc
                // refuses: "The vertices for the exterior ring must be listed in
                // counter-clockwise sequence."
                {
                    "GeofenceId": "refused-clockwise",
                    "Geometry": { "Polygon": [clockwise_ring(-122.40, 47.60, 0.01)] },
                },
                // The one entry the batch accepts.
                {
                    "GeofenceId": "stored-counter-clockwise",
                    "Geometry": { "Polygon": [counter_clockwise_ring(-122.40, 47.60, 0.01)] },
                },
                // An OPEN ring, which the same doc refuses: "A linear ring is an array
                // of 4 or more vertices, where the first and last vertex are the same."
                {
                    "GeofenceId": "refused-open",
                    "Geometry": {
                        "Polygon": [[[0.0, 0.0], [0.1, 0.0], [0.1, 0.1], [0.05, 0.05]]]
                    },
                },
            ]
        })),
    )
    .await;
    assert_eq!(
        written.status, 200,
        "case \"a mixed batch\": the batch write must be served, got {} {:?}",
        written.status, written.body
    );
    let mut refused: Vec<String> = written
        .json()
        .get("Errors")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case \"a mixed batch\": expected Errors, got {:?}", written.body))
        .iter()
        .map(|entry| {
            entry
                .get("GeofenceId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case \"a mixed batch\": an error entry names an id, got {entry}")
                })
                .to_string()
        })
        .collect();
    refused.sort();
    assert_eq!(
        refused,
        vec![
            "refused-clockwise".to_string(),
            "refused-open".to_string()
        ],
        "case \"a mixed batch\": exactly the ill-formed entries must be refused, got {:?}",
        written.body
    );

    let listed = listed_ids(&router, "fences", None, "a mixed batch").await;
    assert_eq!(
        listed,
        vec!["stored-counter-clockwise".to_string()],
        "case \"a mixed batch\": only the accepted entry may be listed, got {listed:?}"
    );

    let deleted = batch_delete(
        &router,
        "fences",
        &["stored-counter-clockwise".to_string()],
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "case \"a mixed batch\": the delete must be served, got {} {:?}",
        deleted.status, deleted.body
    );
    assert_eq!(
        reported_ids("a mixed batch", &deleted),
        Vec::<String>::new(),
        "case \"a mixed batch\": deleting the id the batch stored reports nothing, got {:?}",
        deleted.body
    );

    assert_drained(&router, "fences", "a mixed batch").await;
}
