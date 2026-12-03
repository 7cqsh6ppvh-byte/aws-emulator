// SPDX-License-Identifier: CC0-1.0

//! `ListGeofences`: the page of stored geofences a collection reports.
//!
//! RULE: `ListGeofences` REPORTS the geofences the named collection holds — one entry
//! per stored geofence, carrying its `GeofenceId`, the `Geometry` it was put with
//! ("The returned geometry will always match the geometry format used when the
//! geofence was created"), its `Status`, its `CreateTime`/`UpdateTime` as ISO 8601
//! strings and the `GeofenceProperties` stored with it (absent when none were) —
//! ordered by `GeofenceId` and cut into pages of at most `MaxResults`
//! (`@range 1..100`, "Default value: 100"), with a `NextToken` present exactly when a
//! further page exists, so walking the token chain visits every geofence once and
//! none twice (`smithy_query(query="operation",operation="ListGeofences")`:
//! `POST /geofencing/v0/collections/{CollectionName}/list-geofences`, `@readonly`,
//! paginated on `NextToken`/`MaxResults`). A collection this account does not hold is
//! a 404 `ResourceNotFoundException`, and a `NextToken` this service never issued is a
//! 400 `ValidationException`.
//!
//! The tables span what the rule generalises over: the geometry member a geofence was
//! stored with (circle, single-ring polygon, polygon with an interior ring,
//! multipolygon, Geobuf blob), how many properties it carries (0..3, the modelled
//! bound), the page size the walk is driven with (1, 2, 3 and the default), the size
//! of the stored set the DEFAULT page is read at (one short of the default, exactly
//! it, and one past it), and the ways a token can fail to name a page (a
//! client-invented string, and a cursor another list operation of this service
//! minted).
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine: what the listing reports was
//! PERSISTED by the write, not echoed back inside one request.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, clockwise_ring, counter_clockwise_ring, emulator, millis_of, next_token, Answer,
};

/// The sentence a `NextToken` this service never issued is refused with.
const NEXT_TOKEN_NOT_VALID: &str = "'NextToken' must be a valid token.";

/// One geofence to store: the id it is written under, the geometry it carries and the
/// properties stored with it.
struct StoredCase {
    case: &'static str,
    geofence_id: &'static str,
    geometry: fn() -> Value,
    properties: &'static [(&'static str, &'static str)],
}

/// The stored-geofence table. Ids are written out of order so the listing's ordering
/// is read from the store rather than from the order the writes arrived in.
fn stored_cases() -> Vec<StoredCase> {
    vec![
        StoredCase {
            case: "a circle geofence with no properties",
            geofence_id: "fence-c",
            geometry: || json!({ "Circle": { "Center": [-122.335, 47.605], "Radius": 1500.5 } }),
            properties: &[],
        },
        StoredCase {
            case: "a single-ring polygon with one property",
            geofence_id: "fence-a",
            geometry: || json!({ "Polygon": [counter_clockwise_ring(-122.345, 47.615, 0.015)] }),
            properties: &[("zone", "north")],
        },
        StoredCase {
            case: "a polygon with an interior ring and three properties, the modelled bound",
            geofence_id: "fence-e",
            geometry: || {
                json!({
                    "Polygon": [
                        counter_clockwise_ring(0.0, 0.0, 0.055),
                        clockwise_ring(0.0, 0.0, 0.015),
                    ]
                })
            },
            properties: &[("zone", "donut"), ("tier", "gold"), ("owner", "fleet-7")],
        },
        StoredCase {
            case: "a multipolygon with two components",
            geofence_id: "fence-b",
            geometry: || {
                json!({
                    "MultiPolygon": [
                        [counter_clockwise_ring(10.125, 10.125, 0.025)],
                        [counter_clockwise_ring(-10.125, -10.125, 0.025)],
                    ]
                })
            },
            properties: &[("zone", "pair")],
        },
        StoredCase {
            case: "a Geobuf-encoded geometry, reported byte for byte",
            geofence_id: "fence-d",
            // A Geobuf blob is a `@blob` member, so the wire form is base64 and the
            // service stores and reports it unchanged rather than decoding it.
            geometry: || json!({ "Geobuf": "CgRuYW1l" }),
            properties: &[("zone", "encoded"), ("tier", "silver")],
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

/// Write one geofence through `PutGeofence`.
async fn put_geofence(router: &MultiServiceRouter, collection: &str, stored: &StoredCase) {
    let mut body = json!({ "Geometry": (stored.geometry)() });
    if !stored.properties.is_empty() {
        body["GeofenceProperties"] = Value::Object(
            stored
                .properties
                .iter()
                .map(|(key, value)| ((*key).to_string(), json!(value)))
                .collect::<Map<String, Value>>(),
        );
    }
    let answer = call(
        router,
        "PUT",
        &format!(
            "/geofencing/v0/collections/{collection}/geofences/{}",
            stored.geofence_id
        ),
        Some(body),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {:?}: the write must be served, got {} {:?}",
        stored.case, answer.status, answer.body
    );
}

/// One `ListGeofences` call.
async fn list_geofences(
    router: &MultiServiceRouter,
    collection: &str,
    max_results: Option<i32>,
    next_token: Option<&str>,
) -> Answer {
    let mut body = Map::new();
    if let Some(max) = max_results {
        body.insert("MaxResults".to_string(), json!(max));
    }
    if let Some(token) = next_token {
        body.insert("NextToken".to_string(), json!(token));
    }
    call(
        router,
        "POST",
        &format!("/geofencing/v0/collections/{collection}/list-geofences"),
        Some(Value::Object(body)),
    )
    .await
}

/// The `Entries` list of a served listing.
fn entries(case: &str, answer: &Answer) -> Vec<Value> {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the listing must be served, got {} {:?}",
        answer.status, answer.body
    );
    answer
        .json()
        .get("Entries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected an Entries list, got {:?}", answer.body))
        .clone()
}

/// The same JSON with every number rendered as a float, so a table's `1500.5`
/// compares equal to the wire form whichever way a serializer spelled it.
fn normalized(value: &Value) -> Value {
    match value {
        Value::Number(number) => json!(number.as_f64().unwrap_or_default()),
        Value::Array(items) => Value::Array(items.iter().map(normalized).collect()),
        Value::Object(members) => Value::Object(
            members
                .iter()
                .map(|(key, held)| (key.clone(), normalized(held)))
                .collect::<Map<String, Value>>(),
        ),
        other => other.clone(),
    }
}

/// One entry of a listing, by `GeofenceId`.
fn entry_of<'a>(case: &str, found: &'a [Value], geofence_id: &str) -> &'a Value {
    found
        .iter()
        .find(|entry| entry.get("GeofenceId").and_then(Value::as_str) == Some(geofence_id))
        .unwrap_or_else(|| panic!("case {case:?}: {geofence_id:?} must be listed, got {found:?}"))
}

/// Store the whole table in `collection`.
async fn store_table(router: &MultiServiceRouter, collection: &str) {
    create_collection(router, collection).await;
    for stored in stored_cases() {
        put_geofence(router, collection, &stored).await;
    }
}

#[tokio::test]
async fn a_listing_projects_every_stored_geofence_as_it_was_put() {
    let router = emulator();
    store_table(&router, "fences").await;

    let answer = list_geofences(&router, "fences", None, None).await;
    let found = entries("the default page", &answer);
    assert_eq!(
        found.len(),
        stored_cases().len(),
        "case \"the default page\": every stored geofence must be listed, got {found:?}"
    );
    assert_eq!(
        answer.json().get("NextToken"),
        None,
        "case \"the default page\": a page holding everything carries no NextToken, got {:?}",
        answer.body
    );

    for stored in stored_cases() {
        let case = stored.case;
        let entry = entry_of(case, &found, stored.geofence_id);
        assert_eq!(
            normalized(
                entry
                    .get("Geometry")
                    .unwrap_or_else(|| panic!("case {case:?}: expected a Geometry, got {entry}"))
            ),
            normalized(&(stored.geometry)()),
            "case {case:?}: expected the geometry it was put with, got {entry}"
        );
        assert_eq!(
            entry.get("Status").and_then(Value::as_str),
            Some("ACTIVE"),
            "case {case:?}: expected the stored Status, got {entry}"
        );
        // The entry's timestamps are the stored ones, which is what the single read
        // of the same geofence reports: the two reads project one record.
        let read = call(
            &router,
            "GET",
            &format!(
                "/geofencing/v0/collections/fences/geofences/{}",
                stored.geofence_id
            ),
            None,
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the geofence must be readable, got {} {:?}",
            read.status, read.body
        );
        let one = read.json();
        for member in ["CreateTime", "UpdateTime"] {
            assert_eq!(
                millis_of(entry, member),
                millis_of(&one, member),
                "case {case:?}: the listing's {member} must be the stored one, got {entry}"
            );
        }
        let expected_properties = if stored.properties.is_empty() {
            None
        } else {
            Some(Value::Object(
                stored
                    .properties
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), json!(value)))
                    .collect::<Map<String, Value>>(),
            ))
        };
        assert_eq!(
            entry.get("GeofenceProperties").cloned(),
            expected_properties,
            "case {case:?}: expected GeofenceProperties {expected_properties:?}, got {entry}"
        );
    }
}

#[tokio::test]
async fn a_listing_is_ordered_by_geofence_id_and_walks_every_page_once() {
    let router = emulator();
    store_table(&router, "fences").await;

    let mut ids: Vec<String> = stored_cases()
        .iter()
        .map(|stored| stored.geofence_id.to_string())
        .collect();
    ids.sort();

    // The page sizes span one entry per page, a size that divides the set unevenly,
    // one that leaves a short last page, and the default (the whole set).
    for max_results in [Some(1), Some(2), Some(3), Some(100), None] {
        let case = format!("MaxResults {max_results:?}");
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        // Bounded by the stored set: one page per entry is the most the walk can
        // take, and a chain longer than that would be a token that never ends.
        for _ in 0..=ids.len() {
            let answer = list_geofences(&router, "fences", max_results, token.as_deref()).await;
            let found = entries(&case, &answer);
            if let Some(limit) = max_results {
                assert!(
                    found.len() <= limit as usize,
                    "case {case:?}: a page may not exceed MaxResults, got {} entries",
                    found.len()
                );
            }
            for entry in &found {
                walked.push(
                    entry
                        .get("GeofenceId")
                        .and_then(Value::as_str)
                        .unwrap_or_else(|| {
                            panic!("case {case:?}: an entry must carry a GeofenceId, got {entry}")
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
            "case {case:?}: the walk must end without a further token, got {token:?}"
        );
        assert_eq!(
            walked, ids,
            "case {case:?}: expected every geofence once, in id order {ids:?}, got {walked:?}"
        );
    }
}

#[tokio::test]
async fn an_empty_collection_lists_nothing_and_an_unknown_one_is_not_found() {
    let router = emulator();
    create_collection(&router, "empty").await;

    let answer = list_geofences(&router, "empty", None, None).await;
    let found = entries("an empty collection", &answer);
    assert!(
        found.is_empty(),
        "case \"an empty collection\": expected no entries, got {found:?}"
    );
    assert_eq!(
        answer.json().get("NextToken"),
        None,
        "case \"an empty collection\": expected no NextToken, got {:?}",
        answer.body
    );

    let missing = list_geofences(&router, "no-such-collection", None, None).await;
    assert_eq!(
        missing.status, 404,
        "case \"an unknown collection\": expected a 404, got {} {:?}",
        missing.status, missing.body
    );
    assert_eq!(
        missing.error_code(),
        "ResourceNotFoundException",
        "case \"an unknown collection\": expected ResourceNotFoundException, got {:?}",
        missing.body
    );
}

#[tokio::test]
async fn a_token_this_service_never_issued_is_refused() {
    let router = emulator();
    store_table(&router, "fences").await;

    // A cursor minted by ANOTHER list operation of this service is as invalid here as
    // a client-invented string: neither names a page of this collection's geofences.
    let collections = call(
        &router,
        "POST",
        "/geofencing/v0/list-collections",
        Some(json!({ "MaxResults": 1 })),
    )
    .await;
    assert_eq!(
        collections.status, 200,
        "ListGeofenceCollections must be served, got {} {:?}",
        collections.status, collections.body
    );

    for (case, token) in [
        ("a client-invented token", "Z2VvZmVuY2UtZm9yZ2VkLXRva2Vu"),
        ("a token with no cursor tag", "fence-a"),
        ("a cursor of another collection kind", "geofence-collections:fences"),
        ("a cursor of the position history", "device-positions:0"),
    ] {
        let refused = list_geofences(&router, "fences", Some(2), Some(token)).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected a 400, got {} {:?}",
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
            message, NEXT_TOKEN_NOT_VALID,
            "case {case:?}: expected message {NEXT_TOKEN_NOT_VALID:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_listing_reports_a_write_that_arrived_after_the_first_one() {
    // The listing reads the store rather than a snapshot: a geofence written after an
    // earlier listing was served shows up in the next one.
    let router = emulator();
    store_table(&router, "fences").await;

    let added = StoredCase {
        case: "a geofence written after the first listing",
        geofence_id: "fence-f",
        geometry: || json!({ "Circle": { "Center": [-122.315, 47.625], "Radius": 750.25 } }),
        properties: &[],
    };
    put_geofence(&router, "fences", &added).await;

    let after_write = list_geofences(&router, "fences", None, None).await;
    let found = entries("after the write", &after_write);
    assert_eq!(
        found.len(),
        stored_cases().len() + 1,
        "case \"after the write\": the new geofence must be listed, got {found:?}"
    );
    let entry = entry_of("after the write", &found, "fence-f");
    assert_eq!(
        normalized(
            entry
                .get("Geometry")
                .unwrap_or_else(|| panic!("case \"after the write\": expected a Geometry, got {entry}"))
        ),
        normalized(&(added.geometry)()),
        "case \"after the write\": expected the geometry it was put with, got {entry}"
    );

    // An UPDATE of a listed geofence is reported by the listing too, as one entry
    // rather than a second one.
    let updated = StoredCase {
        case: "the same id written again",
        geofence_id: "fence-f",
        geometry: || json!({ "Polygon": [counter_clockwise_ring(-122.315, 47.625, 0.02)] }),
        properties: &[("zone", "moved")],
    };
    put_geofence(&router, "fences", &updated).await;
    let after_update = list_geofences(&router, "fences", None, None).await;
    let relisted = entries("after the update", &after_update);
    assert_eq!(
        relisted.len(),
        stored_cases().len() + 1,
        "case \"after the update\": a put of a held id updates its entry, got {relisted:?}"
    );
    let entry = entry_of("after the update", &relisted, "fence-f");
    assert_eq!(
        normalized(
            entry
                .get("Geometry")
                .unwrap_or_else(|| panic!("case \"after the update\": expected a Geometry, got {entry}"))
        ),
        normalized(&(updated.geometry)()),
        "case \"after the update\": expected the geometry of the second write, got {entry}"
    );
}

/// The number of geofences a request that names no `MaxResults` is served.
///
/// Source: the `ListGeofencesRequest$MaxResults` doc — "An optional limit for the
/// number of geofences returned in a single call. Default value: 100" — which is
/// also that member's `@range` maximum.
const DEFAULT_PAGE_SIZE: usize = 100;

/// The id of the `index`-th geofence of a bulk-written collection, zero padded so
/// the ids' lexicographic order — the order a listing reports them in — is the
/// order they are written in, and a walk can be compared against it.
fn bulk_id(index: usize) -> String {
    format!("fence-{index:03}")
}

/// Write `count` geofences into a fresh collection and answer their ids in listing
/// order. Each one is the same small circle: a page-size case is about how many
/// entries a page holds, not what they carry.
async fn store_bulk(router: &MultiServiceRouter, collection: &str, count: usize) -> Vec<String> {
    create_collection(router, collection).await;
    let mut ids = Vec::new();
    for index in 0..count {
        let geofence_id = bulk_id(index);
        let answer = call(
            router,
            "PUT",
            &format!("/geofencing/v0/collections/{collection}/geofences/{geofence_id}"),
            Some(json!({
                "Geometry": { "Circle": { "Center": [-122.0, 47.0], "Radius": 100.0 } }
            })),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {collection:?}: the write of {geofence_id:?} must be served, got {} {:?}",
            answer.status, answer.body
        );
        ids.push(geofence_id);
    }
    ids.sort();
    ids
}

/// The `GeofenceId`s a served listing reports, in the order it reported them.
fn listed_ids(case: &str, answer: &Answer) -> Vec<String> {
    entries(case, answer)
        .iter()
        .map(|entry| {
            entry
                .get("GeofenceId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: an entry must carry a GeofenceId, got {entry}")
                })
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn a_request_naming_no_page_size_is_served_the_documented_default_of_a_hundred() {
    let router = emulator();

    // Rows: the stored-set sizes the default page is read at — one geofence short of
    // the default, exactly the default (its published bound), and one past it, where
    // the default must cut the set and hand out a token for the rest.
    for count in [
        DEFAULT_PAGE_SIZE - 1,
        DEFAULT_PAGE_SIZE,
        DEFAULT_PAGE_SIZE + 1,
    ] {
        let case = format!("{count} stored geofences, no MaxResults");
        let collection = format!("bulk-{count}");
        let ids = store_bulk(&router, &collection, count).await;

        let answer = list_geofences(&router, &collection, None, None).await;
        let page = listed_ids(&case, &answer);
        let expected_page = count.min(DEFAULT_PAGE_SIZE);
        assert_eq!(
            page,
            ids[..expected_page],
            "case {case:?}: expected the first {expected_page} ids in id order, got {page:?}"
        );

        let token = next_token(&answer);
        assert_eq!(
            token.is_some(),
            count > DEFAULT_PAGE_SIZE,
            "case {case:?}: a NextToken is carried exactly when a further geofence \
             follows the page, got {token:?}"
        );

        // Asking for the default explicitly is the same page: the member's default IS
        // its range maximum.
        let explicit = list_geofences(
            &router,
            &collection,
            Some(DEFAULT_PAGE_SIZE as i32),
            None,
        )
        .await;
        assert_eq!(
            listed_ids(&case, &explicit),
            page,
            "case {case:?}: MaxResults {DEFAULT_PAGE_SIZE} must serve the same page as \
             naming none, got {:?}",
            explicit.body
        );

        // The rest of the set follows the token, each geofence exactly once.
        let mut walked = page.clone();
        let mut next = token;
        // Bounded by the stored set: one page per geofence is the longest a walk of
        // it can be, and a longer chain would be a token that never ends.
        for _ in 0..=count {
            let Some(cursor) = next else { break };
            let followed = list_geofences(&router, &collection, None, Some(&cursor)).await;
            walked.extend(listed_ids(&case, &followed));
            next = next_token(&followed);
        }
        assert_eq!(
            next, None,
            "case {case:?}: the walk must end without a further token, got {next:?}"
        );
        assert_eq!(
            walked, ids,
            "case {case:?}: the walk must visit every geofence once, in id order"
        );
    }
}

#[tokio::test]
async fn listing_reports_the_store_without_consuming_a_page() {
    // `ListGeofences` is `@readonly`: it reports what the collection holds, so
    // reading a page — or replaying the token that names it — leaves every later
    // caller the same answer, and a page is never handed out once only.
    let router = emulator();
    let ids = store_bulk(&router, "fences", 5).await;

    let first = list_geofences(&router, "fences", Some(2), None).await;
    let first_page = listed_ids("the first page", &first);
    let token = next_token(&first).unwrap_or_else(|| {
        panic!(
            "a 5-geofence collection paged 2 at a time must carry a NextToken, got {:?}",
            first.body
        )
    });

    for attempt in 1..=3 {
        let case = format!("the first page, read again ({attempt})");
        let again = list_geofences(&router, "fences", Some(2), None).await;
        assert_eq!(
            listed_ids(&case, &again),
            first_page,
            "case {case:?}: the same request must report the same page, got {:?}",
            again.body
        );
        assert_eq!(
            next_token(&again).as_deref(),
            Some(token.as_str()),
            "case {case:?}: the same page must name the same next page, got {:?}",
            again.body
        );

        let replayed = format!("the second page, replayed ({attempt})");
        let second = list_geofences(&router, "fences", Some(2), Some(&token)).await;
        assert_eq!(
            listed_ids(&replayed, &second),
            ids[2..4],
            "case {replayed:?}: a replayed token must report its own page again, got {:?}",
            second.body
        );
    }

    // And the whole set is still there after all that paging.
    let whole = list_geofences(&router, "fences", None, None).await;
    assert_eq!(
        listed_ids("the whole collection after paging", &whole),
        ids,
        "case \"the whole collection after paging\": paging may not consume a geofence, got {:?}",
        whole.body
    );
}
