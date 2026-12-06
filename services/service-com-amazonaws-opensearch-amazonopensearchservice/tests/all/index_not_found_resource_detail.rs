// SPDX-License-Identifier: CC0-1.0

//! WHAT the domain data plane says about an index it could not resolve, driven over the real
//! wire path: a signed request addressed to the endpoint host the control plane published,
//! through the router, into the mounted service.
//!
//! RULE: the engine's index-not-found refusal is a STRUCTURED exception — beside its `type`
//! and the `no such index [<index>]` reason it carries the metadata naming the resource it
//! could not resolve: `index`, an `index_uuid` of `_na_` (there is no index to have one), and
//! the `resource.type` `index_or_alias` with the `resource.id` of the name addressed — and
//! that metadata travels with the refusal wherever it is rendered: as the whole answer to a
//! request, where the engine's full failure document repeats it under `root_cause`, and as
//! ONE entry's own `error` inside a batch answer that is 200 however its entries fared. A
//! client reading a partial failure therefore attributes it from the structured members
//! rather than from the reason sentence.
//!
//! So the assertions span a SET of inputs rather than one call, differing along what the rule
//! generalises over: the index NAME addressed (the shapes an index name takes — one letter,
//! dashed and dated, dotted, underscored), the FORM the batch names addresses in (`ids` and
//! `docs`, with and without their own `_index`), the SCOPE the request is sent at (the
//! index-scoped route and the global one), the METHOD, whether the batch spans a held index
//! beside the missing one, and which SURFACE met the condition (a batch read, a single read,
//! a single write and one item of a bulk stream).
//!
//! The harness, the domain create and the data-plane request builders are this crate's own
//! ([`crate::domain_lifecycle`], [`crate::data_source_registry`],
//! [`crate::domain_rest_data_plane`], [`crate::domain_rest_bulk_and_index_apis`]); this suite
//! adds no second copy of any of them.

use serde_json::{json, Value};

use crate::data_source_registry::created_domain;
use crate::domain_lifecycle::{Answer, Emulator, DEFAULT_ACCESS_KEY_ID};
use crate::domain_rest_bulk_and_index_apis::bulk;
use crate::domain_rest_data_plane::{endpoint_of, rest};

/// The engine's error type for an index the cluster does not hold.
const INDEX_NOT_FOUND: &str = "index_not_found_exception";

/// The uuid an index the engine could not resolve reports: there is no index to carry one.
const UNRESOLVED_INDEX_UUID: &str = "_na_";

/// The kind of resource an index-not-found names.
const INDEX_OR_ALIAS: &str = "index_or_alias";

/// The index the domain DOES hold, so a batch spanning it and a missing one is answered per
/// entry.
const PRESENT_INDEX: &str = "present";

/// The id the held document is written under, and the id every missing-index address asks
/// for — the same id, so what differs between the entries is the index and nothing else.
const DOCUMENT_ID: &str = "present-1";

/// Index names no cluster of this suite holds, differing in the shapes an index name takes:
/// one letter, a dashed and dated name, a dotted name, and an underscored one.
const MISSING_INDEXES: [&str; 4] = ["a", "logs-2026-01-14", "app.events", "orders_archive"];

/// The exception the engine states about `index`, as a client reads it off one `error`
/// object: the type, the reason, and the metadata naming the resource that could not be
/// resolved.
fn stated(index: &str) -> Value {
    json!({
        "type": INDEX_NOT_FOUND,
        "reason": format!("no such index [{index}]"),
        "index": index,
        "index_uuid": UNRESOLVED_INDEX_UUID,
        "resource.type": INDEX_OR_ALIAS,
        "resource.id": index,
    })
}

/// Assert `error` is the exception [`stated`] names, with the `root_cause` array repeating it
/// — the shape the engine renders a FAILURE in, whether it is the whole answer or one entry
/// of a batch answer.
fn assert_failure(error: &Value, index: &str, case: &str) {
    let expected = stated(index);
    let mut members = error.clone();
    if let Some(members) = members.as_object_mut() {
        members.remove("root_cause");
    }
    assert_eq!(
        members, expected,
        "case {case}: expected the exception to name the resource it could not resolve \
         ({expected:?}), got {error:?}"
    );
    assert_eq!(
        error["root_cause"],
        json!([expected]),
        "case {case}: expected root_cause to repeat the same members ({expected:?}), got {error:?}"
    );
}

/// A domain holding [`PRESENT_INDEX`] with one document in it, and the endpoint host it
/// published.
async fn given_domain(name: &str) -> (Emulator, String) {
    let emulator = Emulator::new();
    created_domain(&emulator, name).await;
    let host = endpoint_of(&emulator, name);
    let created = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "PUT",
        &format!("/{PRESENT_INDEX}/_doc/{DOCUMENT_ID}"),
        Some(json!({ "company": "AnyCompany", "page": 1 })),
    )
    .await;
    assert!(
        created.status == 200 || created.status == 201,
        "case the seeded write: expected it taken, got {} with {:?}",
        created.status,
        created.body
    );
    (emulator, host)
}

/// The `docs` array of a multi-get answer, asserted to be the 200 the API answers whatever
/// its addresses resolved to.
fn answered_docs(answer: &Answer, case: &str) -> Vec<Value> {
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200 whatever the addresses resolved to, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["docs"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: expected a docs array, got {:?}", answer.body))
        .clone()
}

/// One multi-get request: the method, the path and the body a row names.
async fn mget(
    emulator: &Emulator,
    host: &str,
    method: &str,
    path: &str,
    body: Value,
) -> Answer {
    rest(
        emulator,
        DEFAULT_ACCESS_KEY_ID,
        host,
        method,
        path,
        Some(body),
    )
    .await
}

/// RULE: a multi-get entry whose index the cluster does not hold carries that index's own
/// index-not-found exception as its `error` — the type, the reason and the metadata naming
/// the missing index, with `root_cause` repeating them — and no `found` flag or `_source`,
/// while the entries beside it are the documents they address.
#[tokio::test]
async fn a_multi_get_entry_for_a_missing_index_names_the_index_it_could_not_resolve() {
    let (emulator, host) = given_domain("mget-missing-detail").await;

    for missing in MISSING_INDEXES {
        // The forms a batch can address a missing index in: the `ids` form read from the
        // index the PATH named, the `docs` form defaulted by that path, the same under `GET`,
        // and the GLOBAL route where the address names its own `_index` beside a held one.
        let rows: Vec<(&str, String, Value, usize)> = vec![
            (
                "POST",
                format!("/{missing}/_mget"),
                json!({ "ids": [DOCUMENT_ID] }),
                1,
            ),
            (
                "GET",
                format!("/{missing}/_mget"),
                json!({ "docs": [{ "_id": DOCUMENT_ID }] }),
                1,
            ),
            (
                "POST",
                "/_mget".to_string(),
                json!({
                    "docs": [
                        { "_index": missing, "_id": DOCUMENT_ID },
                        { "_index": PRESENT_INDEX, "_id": DOCUMENT_ID },
                    ]
                }),
                2,
            ),
        ];
        for (method, path, body, entries_expected) in rows {
            let case = format!("{method} {path} ({missing:?} is not held)");
            let answer = mget(&emulator, &host, method, &path, body).await;
            let entries = answered_docs(&answer, &case);
            assert_eq!(
                entries.len(),
                entries_expected,
                "case {case}: expected one entry per address, got {:?}",
                answer.body
            );
            let refused = entries.first().unwrap_or_else(|| {
                panic!("case {case}: expected a first entry, got {:?}", answer.body)
            });
            assert_eq!(
                (refused["_index"].as_str(), refused["_id"].as_str()),
                (Some(missing), Some(DOCUMENT_ID)),
                "case {case}: expected the entry to name the address it was asked for, got \
                 {refused:?}"
            );
            assert!(
                refused["found"].is_null() && refused["_source"].is_null(),
                "case {case}: an entry that failed reports no document, got {refused:?}"
            );
            assert_failure(&refused["error"], missing, &case);

            // A batch spanning the held index answers THAT address as the document it is: the
            // failure is attributed to one entry and stops nothing else.
            if entries_expected > 1 {
                let served = entries.get(1).cloned().unwrap_or(Value::Null);
                assert_eq!(
                    (
                        served["_index"].as_str(),
                        served["found"].as_bool(),
                        served["_source"]["company"].as_str(),
                        served["error"].is_null(),
                    ),
                    (Some(PRESENT_INDEX), Some(true), Some("AnyCompany"), true),
                    "case {case}: expected the held address to be served, got {served:?}"
                );
            }
        }
    }
}

/// RULE: one statement of the condition — the `error` a multi-get entry carries for a missing
/// index is the very object the whole answer to a single read of that index carries, so a
/// client reads the same members whether the index was addressed on its own or inside a
/// batch.
#[tokio::test]
async fn a_batch_entry_and_a_single_read_state_the_missing_index_identically() {
    let (emulator, host) = given_domain("mget-missing-identity").await;

    for missing in MISSING_INDEXES {
        // The whole answer to a read of the missing index, at both the document route and the
        // index route: a missing index is a 404 carrying the engine's failure document.
        for path in [format!("/{missing}/_doc/{DOCUMENT_ID}"), format!("/{missing}")] {
            let case = format!("GET {path}");
            let read = rest(&emulator, DEFAULT_ACCESS_KEY_ID, &host, "GET", &path, None).await;
            assert_eq!(
                (read.status, read.body["status"].as_i64()),
                (404, Some(404)),
                "case {case}: expected the missing index to be a 404 carrying its own status, \
                 got {} with {:?}",
                read.status,
                read.body
            );
            assert_failure(&read.body["error"], missing, &case);
        }

        let case = format!("POST /{missing}/_mget beside GET /{missing}/_doc/{DOCUMENT_ID}");
        let single = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "GET",
            &format!("/{missing}/_doc/{DOCUMENT_ID}"),
            None,
        )
        .await;
        let batched = mget(
            &emulator,
            &host,
            "POST",
            &format!("/{missing}/_mget"),
            json!({ "ids": [DOCUMENT_ID] }),
        )
        .await;
        let entries = answered_docs(&batched, &case);
        let refused = entries.first().cloned().unwrap_or(Value::Null);
        assert_eq!(
            refused["error"], single.body["error"],
            "case {case}: expected the entry's error to be what the single read answers \
             ({:?}), got {:?}",
            single.body["error"], refused["error"]
        );
    }
}

/// RULE: a WRITE the cluster will not create the index for met the same missing index, so it
/// is refused with the same exception — the whole answer carrying the failure document, and
/// one item of a bulk stream carrying the exception as its own `error` beside its 404.
#[tokio::test]
async fn a_write_refused_for_a_missing_index_names_the_same_resource() {
    let (emulator, host) = given_domain("write-missing-detail").await;

    // The cluster setting that forbids creating an index for a write, so the write meets the
    // index it names as a MISSING one rather than minting it.
    let applied = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "PUT",
        "/_cluster/settings",
        Some(json!({ "persistent": { "action.auto_create_index": "false" } })),
    )
    .await;
    assert_eq!(
        applied.status, 200,
        "case the settings update: expected 200, got {} with {:?}",
        applied.status, applied.body
    );

    for missing in MISSING_INDEXES {
        let case = format!("PUT /{missing}/_doc/{DOCUMENT_ID} (no index, no creation)");
        let written = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "PUT",
            &format!("/{missing}/_doc/{DOCUMENT_ID}"),
            Some(json!({ "company": "AnyCompany" })),
        )
        .await;
        assert_eq!(
            written.status, 404,
            "case {case}: expected the missing index, got {} with {:?}",
            written.status, written.body
        );
        assert_failure(&written.body["error"], missing, &case);

        // The same condition inside a stream: the request is 200 and the ITEM carries the
        // exception, which is where a client reads which index its action was refused for.
        let case = format!("POST /_bulk (index into {missing:?}, no creation)");
        let batched = bulk(
            &emulator,
            &host,
            "/_bulk",
            &[
                json!({ "index": { "_index": missing, "_id": DOCUMENT_ID } }),
                json!({ "company": "AnyCompany" }),
            ],
        )
        .await;
        assert_eq!(
            batched.status, 200,
            "case {case}: the bulk API answers 200 whatever its items did, got {} with {:?}",
            batched.status, batched.body
        );
        let item = &batched.body["items"][0]["index"];
        assert_eq!(
            (item["status"].as_i64(), &item["error"]),
            (Some(404), &stated(missing)),
            "case {case}: expected the item to carry the missing index it was refused for, \
             got {item:?}"
        );
    }
}
