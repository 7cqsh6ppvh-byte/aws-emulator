// SPDX-License-Identifier: CC0-1.0

//! Deleting geofences from a geofence collection in a batch.
//!
//! RULE: a batch geofence delete removes from the named collection exactly the
//! geofences it holds under the `GeofenceId`s the request names — permanently, so
//! each one is gone from every later read of that collection and from its
//! `GeofenceCount` — and reports every named id the collection did NOT hold per
//! entry in `Errors`, as a `BatchItemError` with `Code` `"ResourceNotFoundError"`
//! (the `BatchItemErrorCode` member for "The target resource does not exist",
//! `smithy_query(query="shape",shape="BatchItemErrorCode")`), while the request as a
//! whole still answers 200; a collection name no collection is stored under refuses
//! the whole request with a 404 `ResourceNotFoundException`. Deletion is addressed by
//! collection, so a geofence of the same id held by ANOTHER collection is untouched.
//! Because the delete persists, every later read is answered from a collection the
//! geofence is gone from: the name-addressed read answers 404
//! `ResourceNotFoundException`, naming that shape bare in `x-amzn-errortype` and
//! stating the sentence this service words a geofence it cannot resolve by name
//! with, and it answers the same however often it is repeated.
//!
//! The table spans what the rule generalises over: how many ids one batch names (1
//! up to 10, the `GeofenceIds` bound of `len 1..10`), how many of them the collection
//! holds (all, none, some), WHERE the unknown ids sit in the batch (first, last,
//! interleaved), the geometry member the deleted geofence was written with, and the
//! write it arrived through. The two recorded requests this suite answers — a batch
//! of only unknown ids, and a batch reporting one missing id while deleting the rest
//! — are two rows of it.
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine: a geofence a later read cannot
//! find is gone because the delete PERSISTED, not because a handler echoed its
//! input back.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The one HTTP harness this crate's suites share.
use crate::harness::{call, counter_clockwise_ring, emulator, Answer};
// The one assertion both delete suites of this crate make about a read issued
// after a delete.
use crate::reads_after_a_delete::{assert_read_as_gone, REPEATED_READS};

/// The `BatchItemError$Code` a per-entry failure about a geofence the collection does
/// not hold carries: the `BatchItemErrorCode` member for "The target resource does
/// not exist".
const RESOURCE_NOT_FOUND_ERROR: &str = "ResourceNotFoundError";

/// Largest batch the request admits: `BatchDeleteGeofenceRequest$GeofenceIds` is
/// `len 1..10` (`smithy_query(query="operation",operation="BatchDeleteGeofence")`).
const MAX_IDS_PER_BATCH: usize = 10;

// The error shape a read of a geofence this collection no longer holds answers
// with lives beside the assertion that reads it, in `crate::reads_after_a_delete`,
// together with `REPEATED_READS`.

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

/// The geometry the geofence at `index` of a batch is written with: the rows of one
/// batch alternate between the two members a geofence can be measured by, so the
/// delete is read against more than one shape of stored geometry.
fn geometry_for(index: usize) -> Value {
    if index.is_multiple_of(2) {
        json!({ "Polygon": [counter_clockwise_ring(-122.33 + index as f64 * 0.1, 47.60, 0.01)] })
    } else {
        json!({ "Circle": { "Center": [-122.33 + index as f64 * 0.1, 47.60], "Radius": 500.0 } })
    }
}

/// Store the geofences `ids` names in `collection` through `BatchPutGeofence`, the
/// write every row of this suite starts from. Sent in chunks of
/// [`MAX_IDS_PER_BATCH`], which is also the `Entries` bound of the batch write, so a
/// row that fills a delete batch can still be set up in one call per chunk.
async fn store_geofences(router: &MultiServiceRouter, collection: &str, ids: &[String]) {
    store_geofences_from(router, collection, ids, 0).await;
}

/// The same write with the geometry walk STARTED at `offset`, so a caller that
/// stores one geofence can choose which of the two geometry members it is measured
/// by rather than always getting the one at position 0.
async fn store_geofences_from(
    router: &MultiServiceRouter,
    collection: &str,
    ids: &[String],
    offset: usize,
) {
    for (chunk_index, chunk) in ids.chunks(MAX_IDS_PER_BATCH).enumerate() {
        let entries: Vec<Value> = chunk
            .iter()
            .enumerate()
            .map(|(index, id)| {
                json!({
                    "GeofenceId": id,
                    "Geometry": geometry_for(offset + chunk_index * MAX_IDS_PER_BATCH + index),
                })
            })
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
            "BatchPutGeofence into {collection:?} must succeed, got {} {:?}",
            answer.status, answer.body
        );
        let body = answer.json();
        assert!(
            body.get("Errors")
                .and_then(Value::as_array)
                .is_some_and(|errors| errors.is_empty()),
            "the setup batch must store every entry, got {body}"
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

/// `PutGeofence` (`PUT …/geofences/{GeofenceId}`) — the other write a geofence can
/// arrive through, so a delete is read against both.
async fn put_geofence(router: &MultiServiceRouter, collection: &str, geofence: &str, index: usize) {
    let answer = call(
        router,
        "PUT",
        &format!("/geofencing/v0/collections/{collection}/geofences/{geofence}"),
        Some(json!({ "Geometry": geometry_for(index) })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "PutGeofence {geofence:?} into {collection:?} must succeed, got {} {:?}",
        answer.status, answer.body
    );
}

async fn get_geofence(router: &MultiServiceRouter, collection: &str, geofence: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/geofencing/v0/collections/{collection}/geofences/{geofence}"),
        None,
    )
    .await
}

/// The `GeofenceId`s `ListGeofences` still projects for `collection`, sorted: the
/// other read of what a collection has LEFT after a delete.
async fn listed_geofence_ids(router: &MultiServiceRouter, collection: &str) -> Vec<String> {
    let answer = call(
        router,
        "POST",
        &format!("/geofencing/v0/collections/{collection}/list-geofences"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "ListGeofences on {collection:?} must be served, got {} {:?}",
        answer.status, answer.body
    );
    let body = answer.json();
    let mut ids: Vec<String> = body
        .get("Entries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("ListGeofences must report an Entries list, got {body}"))
        .iter()
        .map(|entry| {
            entry
                .get("GeofenceId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every listed entry names a GeofenceId, got {entry}"))
                .to_string()
        })
        .collect();
    ids.sort();
    ids
}

async fn geofence_count(router: &MultiServiceRouter, collection: &str) -> i64 {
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
    described
        .json()
        .get("GeofenceCount")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| {
            panic!(
                "DescribeGeofenceCollection must report a GeofenceCount, got {:?}",
                described.body
            )
        })
}

/// The `Errors` list of a batch answer, keyed by the `GeofenceId` each entry names.
fn reported_errors(case: &str, body: &Value) -> Vec<(String, Value)> {
    body.get("Errors")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected an Errors list, got {body}"))
        .iter()
        .map(|entry| {
            let id = entry
                .get("GeofenceId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: every reported entry names a GeofenceId, got {entry}")
                })
                .to_string();
            let error = entry.get("Error").cloned().unwrap_or_else(|| {
                panic!("case {case:?}: every reported entry carries an Error, got {entry}")
            });
            (id, error)
        })
        .collect()
}

/// The sentence this service states for a geofence it cannot resolve by name — the
/// same one its name-addressed read states for the same condition.
fn not_found_sentence(geofence_id: &str) -> String {
    format!("Geofence not found: {geofence_id}.")
}

/// One row of the delete table: how many ids the batch names, and which of those
/// positions the collection holds a geofence for.
struct DeleteCase {
    case: &'static str,
    /// `true` where the collection holds the geofence the batch names, `false` where
    /// the id was never stored.
    held: Vec<bool>,
}

/// The delete table. Rows differ along the batch size (1, 2, 3 and the modelled
/// maximum of 10), how many of the named ids are held, and where the unknown ids sit
/// in the batch.
fn delete_cases() -> Vec<DeleteCase> {
    vec![
        DeleteCase {
            case: "one held id",
            held: vec![true],
        },
        DeleteCase {
            case: "one unknown id",
            held: vec![false],
        },
        DeleteCase {
            case: "the unknown id first",
            held: vec![false, true],
        },
        DeleteCase {
            case: "the unknown id last",
            held: vec![true, false],
        },
        DeleteCase {
            case: "the unknown id between two held ones",
            held: vec![true, false, true],
        },
        DeleteCase {
            case: "every id unknown",
            held: vec![false, false, false],
        },
        DeleteCase {
            case: "every id held",
            held: vec![true, true, true],
        },
        DeleteCase {
            case: "a full batch, interleaved",
            held: (0..MAX_IDS_PER_BATCH).map(|i| i % 3 != 1).collect(),
        },
        DeleteCase {
            case: "a full batch of unknown ids",
            held: vec![false; MAX_IDS_PER_BATCH],
        },
        DeleteCase {
            case: "a full batch of held ids",
            held: vec![true; MAX_IDS_PER_BATCH],
        },
    ]
}

#[tokio::test]
async fn a_batch_delete_removes_the_held_geofences_and_reports_the_unknown_ids() {
    for DeleteCase { case, held } in delete_cases() {
        let router = emulator();
        create_collection(&router, "fences").await;
        // A second collection holding the SAME ids: deletion is addressed by
        // collection, so none of its geofences may be touched.
        create_collection(&router, "other-fences").await;

        let named: Vec<String> = (0..held.len()).map(|i| format!("fence-{i}")).collect();
        let stored: Vec<String> = named
            .iter()
            .zip(&held)
            .filter(|(_, held)| **held)
            .map(|(id, _)| id.clone())
            .collect();
        // A geofence the batch does NOT name, so the delete is shown to remove the
        // named ones only.
        let mut kept = stored.clone();
        kept.push("untouched.fence".to_string());
        store_geofences(&router, "fences", &kept).await;
        store_geofences(&router, "other-fences", &named).await;

        let answered = batch_delete(&router, "fences", &named).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: BatchDeleteGeofence must answer 200, got {} {:?}",
            answered.status, answered.body
        );
        let body = answered.json();
        let reported = reported_errors(case, &body);

        let expected_missing: Vec<String> = named
            .iter()
            .zip(&held)
            .filter(|(_, held)| !**held)
            .map(|(id, _)| id.clone())
            .collect();
        let mut reported_ids: Vec<String> = reported.iter().map(|(id, _)| id.clone()).collect();
        reported_ids.sort();
        let mut expected_sorted = expected_missing.clone();
        expected_sorted.sort();
        assert_eq!(
            reported_ids, expected_sorted,
            "case {case:?}: expected Errors for exactly {expected_sorted:?}, got {body}"
        );

        for (id, error) in &reported {
            assert_eq!(
                error.get("Code").and_then(Value::as_str),
                Some(RESOURCE_NOT_FOUND_ERROR),
                "case {case:?}: entry {id:?} must carry Code {RESOURCE_NOT_FOUND_ERROR:?}, \
                 got {error}"
            );
            let expected = not_found_sentence(id);
            assert_eq!(
                error.get("Message").and_then(Value::as_str),
                Some(expected.as_str()),
                "case {case:?}: entry {id:?} must carry Message {expected:?}, got {error}"
            );
        }

        // Every id the batch named is gone from this collection, whether the
        // collection held it before the delete or never did.
        for id in &named {
            let read = get_geofence(&router, "fences", id).await;
            assert_eq!(
                read.status, 404,
                "case {case:?}: {id:?} must be gone from the collection, got {} {:?}",
                read.status, read.body
            );
            assert_eq!(
                read.error_code(),
                "ResourceNotFoundException",
                "case {case:?}: {id:?} must read as ResourceNotFoundException, got {:?}",
                read.body
            );
        }
        let untouched = get_geofence(&router, "fences", "untouched.fence").await;
        assert_eq!(
            untouched.status, 200,
            "case {case:?}: a geofence the batch did not name must survive, got {} {:?}",
            untouched.status, untouched.body
        );

        // The collection reports what it still holds: the one geofence the batch
        // never named.
        let count = geofence_count(&router, "fences").await;
        assert_eq!(
            count, 1,
            "case {case:?}: expected the untouched geofence only, got GeofenceCount {count}"
        );

        // The other collection's geofences of the same ids are untouched.
        for id in &named {
            let elsewhere = get_geofence(&router, "other-fences", id).await;
            assert_eq!(
                elsewhere.status, 200,
                "case {case:?}: {id:?} in another collection must survive, got {} {:?}",
                elsewhere.status, elsewhere.body
            );
        }
        let elsewhere_count = geofence_count(&router, "other-fences").await;
        assert_eq!(
            elsewhere_count,
            named.len() as i64,
            "case {case:?}: the other collection must keep every geofence, got \
             GeofenceCount {elsewhere_count}"
        );
    }
}

#[tokio::test]
async fn deleting_a_geofence_twice_reports_the_second_delete_as_unknown() {
    // The delete is permanent, so repeating it is not another delete: the id is one
    // the collection no longer holds, and is reported as such.
    let router = emulator();
    create_collection(&router, "fences").await;
    let ids = vec!["gone-1".to_string(), "gone-2".to_string()];
    store_geofences(&router, "fences", &ids).await;

    let first = batch_delete(&router, "fences", &ids).await;
    assert_eq!(
        first.status, 200,
        "the first delete must answer 200, got {} {:?}",
        first.status, first.body
    );
    assert!(
        reported_errors("first delete", &first.json()).is_empty(),
        "the first delete holds every named geofence, got {:?}",
        first.body
    );

    let second = batch_delete(&router, "fences", &ids).await;
    assert_eq!(
        second.status, 200,
        "the second delete must answer 200, got {} {:?}",
        second.status, second.body
    );
    let reported = reported_errors("second delete", &second.json());
    let mut reported_ids: Vec<String> = reported.iter().map(|(id, _)| id.clone()).collect();
    reported_ids.sort();
    assert_eq!(
        reported_ids, ids,
        "case \"second delete\": every id must be reported unknown, got {:?}",
        second.body
    );
    for (id, error) in &reported {
        assert_eq!(
            error.get("Code").and_then(Value::as_str),
            Some(RESOURCE_NOT_FOUND_ERROR),
            "case \"second delete\": entry {id:?} must carry Code \
             {RESOURCE_NOT_FOUND_ERROR:?}, got {error}"
        );
    }
}

#[tokio::test]
async fn an_id_named_twice_in_one_batch_deletes_that_geofence_and_reports_nothing() {
    // What an entry is judged against is the state the REQUEST found: both mentions
    // name one geofence the collection holds, so neither is a failure.
    let router = emulator();
    create_collection(&router, "fences").await;
    store_geofences(&router, "fences", &["twice".to_string()]).await;

    let answered = batch_delete(
        &router,
        "fences",
        &["twice".to_string(), "twice".to_string()],
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "case \"duplicate id\": BatchDeleteGeofence must answer 200, got {} {:?}",
        answered.status, answered.body
    );
    assert!(
        reported_errors("duplicate id", &answered.json()).is_empty(),
        "case \"duplicate id\": one held geofence named twice reports nothing, got {:?}",
        answered.body
    );
    let read = get_geofence(&router, "fences", "twice").await;
    assert_eq!(
        read.status, 404,
        "case \"duplicate id\": the geofence must be gone, got {} {:?}",
        read.status, read.body
    );
}

#[tokio::test]
async fn an_unknown_id_named_twice_in_one_batch_is_reported_once() {
    // The same rule for an id the collection does NOT hold: both mentions name one
    // geofence, judged against the state the request found, so the batch reports one
    // outcome for it rather than one per mention.
    let router = emulator();
    create_collection(&router, "fences").await;
    store_geofences(&router, "fences", &["held".to_string()]).await;

    for (case, ids) in [
        (
            "an unknown id named twice",
            vec!["missing".to_string(), "missing".to_string()],
        ),
        (
            "an unknown id named three times beside a held one",
            vec![
                "missing".to_string(),
                "held".to_string(),
                "missing".to_string(),
                "missing".to_string(),
            ],
        ),
    ] {
        let answered = batch_delete(&router, "fences", &ids).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: BatchDeleteGeofence must answer 200, got {} {:?}",
            answered.status, answered.body
        );
        let reported = reported_errors(case, &answered.json());
        let reported_ids: Vec<String> = reported.iter().map(|(id, _)| id.clone()).collect();
        assert_eq!(
            reported_ids,
            vec!["missing".to_string()],
            "case {case:?}: the unknown id must be reported exactly once, got {:?}",
            answered.body
        );
        assert_eq!(
            reported[0].1.get("Code").and_then(Value::as_str),
            Some(RESOURCE_NOT_FOUND_ERROR),
            "case {case:?}: expected Code {RESOURCE_NOT_FOUND_ERROR:?}, got {:?}",
            reported[0].1
        );
    }
}

#[tokio::test]
async fn a_batch_outside_the_modelled_size_bounds_is_refused() {
    // `GeofenceIds` is `len 1..10`, so a batch naming nothing and a batch naming one
    // id too many are both outside what the operation serves: a 400
    // `ValidationException` naming the member, and nothing is deleted.
    let router = emulator();
    create_collection(&router, "fences").await;
    let held: Vec<String> = (0..MAX_IDS_PER_BATCH).map(|i| format!("fence-{i}")).collect();
    store_geofences(&router, "fences", &held).await;

    let past_the_max: Vec<String> = (0..=MAX_IDS_PER_BATCH).map(|i| format!("fence-{i}")).collect();
    for (case, ids) in [
        ("an empty batch", Vec::new()),
        ("one id past the maximum", past_the_max),
    ] {
        let answered = batch_delete(&router, "fences", &ids).await;
        assert_eq!(
            answered.status, 400,
            "case {case:?}: expected 400, got {} {:?}",
            answered.status, answered.body
        );
        assert_eq!(
            answered.error_code(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?}",
            answered.body
        );
        let named_member = answered
            .json()
            .get("fieldList")
            .and_then(Value::as_array)
            .map(|fields| {
                fields
                    .iter()
                    .any(|field| field.get("name").and_then(Value::as_str) == Some("GeofenceIds"))
            })
            .unwrap_or(false);
        assert!(
            named_member,
            "case {case:?}: the refusal must name the GeofenceIds member, got {:?}",
            answered.body
        );
    }

    // Nothing the refused batches named was deleted.
    for id in &held {
        let read = get_geofence(&router, "fences", id).await;
        assert_eq!(
            read.status, 200,
            "a refused batch must delete nothing; {id:?} must still read back, got {} {:?}",
            read.status, read.body
        );
    }
}

#[tokio::test]
async fn deleting_from_a_collection_that_was_never_created_is_not_found() {
    // The collection is addressed by name in the URI, so an unknown name refuses the
    // whole request rather than reporting per entry.
    let router = emulator();
    create_collection(&router, "fences").await;

    for (case, collection) in [
        ("a name no collection holds", "no-such-collection"),
        ("a name that differs only in case", "FENCES"),
    ] {
        let answered = batch_delete(&router, collection, &["fence-0".to_string()]).await;
        assert_eq!(
            answered.status, 404,
            "case {case:?}: expected 404, got {} {:?}",
            answered.status, answered.body
        );
        assert_eq!(
            answered.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {:?}",
            answered.body
        );
        let expected = format!("Geofence collection not found: {collection}.");
        assert_eq!(
            answered.message(),
            expected,
            "case {case:?}: expected message {expected:?}, got {:?}",
            answered.body
        );
    }
}

#[tokio::test]
async fn a_geofence_stored_again_after_a_delete_reads_as_a_new_geofence() {
    // "This operation deletes the resource permanently": nothing of the deleted
    // geofence survives, so a geofence later stored under the same id is the one the
    // later write created.
    let router = emulator();
    create_collection(&router, "fences").await;
    store_geofences(&router, "fences", &["recycled".to_string()]).await;
    let before = get_geofence(&router, "fences", "recycled").await;
    assert_eq!(
        before.status, 200,
        "the geofence must be stored first, got {} {:?}",
        before.status, before.body
    );
    let first_geometry = before.json().get("Geometry").cloned();

    let deleted = batch_delete(&router, "fences", &["recycled".to_string()]).await;
    assert_eq!(
        deleted.status, 200,
        "the delete must answer 200, got {} {:?}",
        deleted.status, deleted.body
    );

    // Stored again with a DIFFERENT geometry member, so the read cannot be answered
    // from anything the first write left behind.
    let answer = call(
        &router,
        "PUT",
        "/geofencing/v0/collections/fences/geofences/recycled",
        Some(json!({ "Geometry": { "Circle": { "Center": [10.0, 20.0], "Radius": 750.0 } } })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "PutGeofence must store the geofence again, got {} {:?}",
        answer.status, answer.body
    );
    let after = get_geofence(&router, "fences", "recycled").await;
    assert_eq!(
        after.status, 200,
        "the geofence stored again must be readable, got {} {:?}",
        after.status, after.body
    );
    let second_geometry = after.json().get("Geometry").cloned();
    assert_ne!(
        first_geometry, second_geometry,
        "case \"recycled id\": the read must report the geometry of the LATER write, got \
         {second_geometry:?}"
    );
    assert_eq!(
        geofence_count(&router, "fences").await,
        1,
        "case \"recycled id\": the collection holds the one geofence stored again, got {:?}",
        after.body
    );
}

/// One row of the read-after-delete table: how the deleted geofence was stored, and
/// how the delete batch that named it was composed.
struct ReadAfterDeleteCase {
    case: &'static str,
    /// The geofence the row deletes; the ids span the punctuation `Id` admits.
    geofence_id: &'static str,
    /// `true` where the geofence arrived through `PutGeofence` rather than
    /// `BatchPutGeofence`.
    through_put: bool,
    /// `true` where it was stored with the `Circle` member rather than `Polygon`:
    /// `geometry_for` answers `Circle` at an odd position, so this is the position
    /// the write starts its geometry walk at.
    circle: bool,
    /// The `GeofenceIds` the delete batch names, built around `geofence_id`.
    batch: Vec<String>,
}

/// The read-after-delete table. Rows differ along the write the deleted geofence
/// arrived through, the geometry member it was stored with (both members over both
/// write paths), the punctuation of its id, and where it sits in the delete batch:
/// alone, first beside ids the collection never held, last, named twice, and inside
/// a batch filled to the modelled maximum.
fn read_after_delete_cases() -> Vec<ReadAfterDeleteCase> {
    let owned = |ids: &[&str]| ids.iter().map(|id| (*id).to_string()).collect::<Vec<_>>();
    let mut full: Vec<String> = (0..MAX_IDS_PER_BATCH - 1)
        .map(|index| format!("bulk-{index}"))
        .collect();
    full.insert(MAX_IDS_PER_BATCH / 2, "fence.six".to_string());

    vec![
        ReadAfterDeleteCase {
            case: "a polygon written one at a time, deleted alone",
            geofence_id: "fence-1",
            through_put: true,
            circle: false,
            batch: owned(&["fence-1"]),
        },
        ReadAfterDeleteCase {
            case: "a circle written in a batch, deleted alone",
            geofence_id: "fence.2",
            through_put: false,
            circle: true,
            batch: owned(&["fence.2"]),
        },
        ReadAfterDeleteCase {
            case: "a circle written one at a time, named first beside ids the collection \
                   never held",
            geofence_id: "fence_3",
            through_put: true,
            circle: true,
            batch: owned(&["fence_3", "never-stored", "also.missing"]),
        },
        ReadAfterDeleteCase {
            case: "a polygon written in a batch, named last in the batch",
            geofence_id: "Fence4",
            through_put: false,
            circle: false,
            batch: owned(&["never-stored", "Fence4"]),
        },
        ReadAfterDeleteCase {
            case: "named twice in one batch",
            geofence_id: "fence-five",
            through_put: true,
            circle: false,
            batch: owned(&["fence-five", "fence-five"]),
        },
        ReadAfterDeleteCase {
            case: "named inside a batch filled to the modelled maximum",
            geofence_id: "fence.six",
            through_put: false,
            circle: true,
            batch: full,
        },
    ]
}

/// RULE: the delete persists, so EVERY later read is answered from a collection the
/// geofence is gone from — the name-addressed read answers 404 with its shape named
/// bare in `x-amzn-errortype` and the service's "Geofence not found: <GeofenceId>."
/// sentence, the reads that project what is LEFT (`ListGeofences` and the
/// collection's `GeofenceCount`) no longer carry it, and each of those answers is
/// the same however often it is read, because a read changes nothing.
#[tokio::test]
async fn every_read_after_a_delete_states_the_geofence_sentence_and_stays_gone() {
    for ReadAfterDeleteCase {
        case,
        geofence_id,
        through_put,
        circle,
        batch,
    } in read_after_delete_cases()
    {
        let router = emulator();
        create_collection(&router, "fences").await;
        // `geometry_for` answers `Circle` at an odd position and `Polygon` at an
        // even one, so the row's own geometry member is the position its write
        // starts at — either member over either write path.
        let geometry_at = usize::from(circle);
        if through_put {
            put_geofence(&router, "fences", geofence_id, geometry_at).await;
        } else {
            store_geofences_from(
                &router,
                "fences",
                &[geofence_id.to_string()],
                geometry_at,
            )
            .await;
        }
        // A geofence the batch never names, so the row shows the delete reached the
        // named geofence only.
        store_geofences(&router, "fences", &["untouched.fence".to_string()]).await;

        // The read is served BEFORE the delete, so what it answers afterwards is the
        // delete's doing rather than a geofence that was never stored.
        let before = get_geofence(&router, "fences", geofence_id).await;
        assert_eq!(
            before.status, 200,
            "case {case:?}: the geofence must read back before the delete, got {} {:?}",
            before.status, before.body
        );
        // And it was stored with the member the row names, or the row is not the
        // case it says it is: "The returned geometry will always match the geometry
        // format used when the geofence was created".
        let expected_member = if circle { "Circle" } else { "Polygon" };
        assert!(
            before
                .json()
                .get("Geometry")
                .and_then(|geometry| geometry.get(expected_member))
                .is_some(),
            "case {case:?}: the geofence must be stored with its {expected_member} member, \
             got {:?}",
            before.body
        );
        let mut both = vec!["untouched.fence".to_string(), geofence_id.to_string()];
        both.sort();
        assert_eq!(
            listed_geofence_ids(&router, "fences").await,
            both,
            "case {case:?}: the listing must project both geofences before the delete"
        );

        let deleted = batch_delete(&router, "fences", &batch).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: BatchDeleteGeofence must answer 200, got {} {:?}",
            deleted.status, deleted.body
        );

        for attempt in 1..=REPEATED_READS {
            assert_read_as_gone(
                &format!("{case} (read {attempt})"),
                &get_geofence(&router, "fences", geofence_id).await,
                &not_found_sentence(geofence_id),
            );

            // The projections of what is left agree with it, on every attempt.
            assert_eq!(
                listed_geofence_ids(&router, "fences").await,
                vec!["untouched.fence".to_string()],
                "case {case:?} (read {attempt}): the listing must project only the geofence the \
                 batch never named"
            );
            let count = geofence_count(&router, "fences").await;
            assert_eq!(
                count, 1,
                "case {case:?} (read {attempt}): expected the untouched geofence only, got \
                 GeofenceCount {count}"
            );
        }

        let kept = get_geofence(&router, "fences", "untouched.fence").await;
        assert_eq!(
            kept.status, 200,
            "case {case:?}: the untouched geofence must still be served, got {} {:?}",
            kept.status, kept.body
        );
    }
}
