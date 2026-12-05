// SPDX-License-Identifier: CC0-1.0

//! The domain REST data plane's INDEX-STATE and BATCH surfaces, driven over the real wire
//! path: a signed request to the endpoint `DescribeDomain` published, through the
//! multi-service router, into the mounted service. What is asserted is what a client sees.
//!
//! The rules, each over a SET of inputs rather than one recorded call:
//!
//! * an index is OPEN or CLOSED, and the state decides what reaches its documents: closing
//!   it refuses every read and write of them and opening it again makes exactly the
//!   documents it held reachable, while its metadata stays readable throughout and a
//!   cluster-wide read leaves a closed index out instead of failing;
//! * a STATIC index setting may be written only while the index is closed, and a FINAL one —
//!   the shard layout the index was cut with — never may;
//! * a MULTI-SEARCH is positional: slot `i` of the answer is what search `i` came to, a slot
//!   the cluster refused carries its own error and status, and the whole request is still
//!   200;
//! * a REINDEX copies the documents the source query selects into the destination, where the
//!   destination's own mapping governs them, and reports what it wrote;
//! * a ROLLOVER advances a write alias onto its next backing index, so writes through the
//!   alias land in the new index while the old one stays readable;
//! * a ROUTING value selects ONE shard of an index: the shard plan names it, a document
//!   written under it lands there, and a read that does not carry it reaches a shard the
//!   document is not on;
//! * the ALLOCATION EXPLANATION names an unassigned shard copy and the decision each node
//!   took about it, which is how a cluster that is not green is diagnosed.

use serde_json::{json, Value};

use super::domain_lifecycle::{Answer, Emulator, DEFAULT_ACCESS_KEY_ID};
use super::domain_rest_bulk_and_index_apis::created_index;
use super::domain_rest_data_plane::{endpoint_of, error_type, rest, rest_payload};

/// The engine's error type for a request this cluster's own bounds or the request's own
/// members refuse.
const ILLEGAL_ARGUMENT: &str = "illegal_argument_exception";

/// A domain of `nodes` data nodes, created and serving its data plane, as the host it
/// published.
async fn cluster(emulator: &Emulator, name: &str, nodes: i64) -> String {
    let answer = emulator
        .create(json!({
            "DomainName": name,
            "EngineVersion": "OpenSearch_2.11",
            "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": nodes },
        }))
        .await;
    assert_eq!(
        answer.status, 200,
        "case CreateDomain({name:?}, {nodes} nodes): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    endpoint_of(emulator, name)
}

/// Write `source` into `index` under `id`, published to search at once, asserting the write
/// was taken.
async fn written(emulator: &Emulator, host: &str, index: &str, id: &str, source: Value) {
    let answer = rest(
        emulator,
        DEFAULT_ACCESS_KEY_ID,
        host,
        "PUT",
        &format!("/{index}/_doc/{id}?refresh=true"),
        Some(source),
    )
    .await;
    assert!(
        answer.status == 200 || answer.status == 201,
        "case \"PUT /{index}/_doc/{id}\": expected the write to be taken, got {} with {:?}",
        answer.status,
        answer.body
    );
}

/// How many hits a `match_all` over `path` answers, and the status it was answered with.
async fn searched(emulator: &Emulator, host: &str, path: &str) -> (u16, i64) {
    let answer = rest(
        emulator,
        DEFAULT_ACCESS_KEY_ID,
        host,
        "POST",
        path,
        Some(json!({ "query": { "match_all": {} } })),
    )
    .await;
    let total = answer.body["hits"]["total"]["value"].as_i64().unwrap_or(-1);
    (answer.status, total)
}

/// RULE: an index is open or closed, and the state is what decides whether its documents are
/// reached at all — while its metadata stays readable either way.
#[tokio::test]
async fn closing_an_index_refuses_its_documents_and_opening_it_restores_them() {
    let emulator = Emulator::new();
    let host = cluster(&emulator, "state-domain", 1).await;
    created_index(
        &emulator,
        &host,
        "closable",
        json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 0 } }),
    )
    .await;
    created_index(
        &emulator,
        &host,
        "stays-open",
        json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 0 } }),
    )
    .await;
    written(&emulator, &host, "closable", "a", json!({ "v": 1 })).await;
    written(&emulator, &host, "closable", "b", json!({ "v": 2 })).await;
    written(&emulator, &host, "stays-open", "c", json!({ "v": 3 })).await;

    let closed = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/closable/_close",
        None,
    )
    .await;
    assert_eq!(
        (
            closed.status,
            closed.body["acknowledged"].as_bool(),
            closed.body["indices"]["closable"]["closed"].as_bool(),
        ),
        (200, Some(true), Some(true)),
        "case \"POST /closable/_close\": expected the close to be acknowledged for the index, \
         got {} with {:?}",
        closed.status,
        closed.body
    );

    // Every way of reaching the CLOSED index's documents is refused, and every way of
    // reading its metadata still answers.
    let refused: &[(&str, &str, Option<Value>)] = &[
        ("POST", "/closable/_search", Some(json!({}))),
        ("POST", "/closable/_count", Some(json!({}))),
        ("GET", "/closable/_doc/a", None),
    ];
    for (method, path, body) in refused {
        let answer = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            method,
            path,
            body.clone(),
        )
        .await;
        assert_eq!(
            (answer.status, error_type(&answer)),
            (400, "index_closed_exception".to_string()),
            "case \"{method} {path}\" on a closed index: expected the engine's closed-index \
             refusal, got {} with {:?}",
            answer.status,
            answer.body
        );
    }
    let blocked = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "PUT",
        "/closable/_doc/z",
        Some(json!({ "v": 9 })),
    )
    .await;
    assert_eq!(
        (blocked.status, error_type(&blocked)),
        (403, "cluster_block_exception".to_string()),
        "case \"PUT /closable/_doc/z\" on a closed index: expected the block closing it put \
         there, got {} with {:?}",
        blocked.status,
        blocked.body
    );
    let metadata = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "GET",
        "/closable/_settings",
        None,
    )
    .await;
    assert_eq!(
        metadata.status, 200,
        "case \"GET /closable/_settings\" on a closed index: expected the metadata to stay \
         readable, got {} with {:?}",
        metadata.status, metadata.body
    );
    let listed = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "GET",
        "/_cat/indices?format=json",
        None,
    )
    .await;
    let rows = listed.body.as_array().cloned().unwrap_or_default();
    let status_of = |index: &str| -> String {
        rows.iter()
            .find(|row| row["index"].as_str() == Some(index))
            .and_then(|row| row["status"].as_str())
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(
        (status_of("closable"), status_of("stays-open")),
        ("close".to_string(), "open".to_string()),
        "case \"GET /_cat/indices\": expected each row to report the state its index is in, \
         got {:?}",
        rows
    );

    // A cluster-wide read EXPANDS to the open indexes: the closed one is left out rather
    // than failing the request.
    assert_eq!(
        searched(&emulator, &host, "/_search").await,
        (200, 1),
        "case \"POST /_search\" with one index closed: expected the open index's document \
         alone"
    );

    let opened = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/closable/_open",
        None,
    )
    .await;
    assert_eq!(
        (opened.status, opened.body["acknowledged"].as_bool()),
        (200, Some(true)),
        "case \"POST /closable/_open\": expected the open to be acknowledged, got {} with {:?}",
        opened.status,
        opened.body
    );
    assert_eq!(
        searched(&emulator, &host, "/closable/_search").await,
        (200, 2),
        "case \"POST /closable/_search\" after reopening: expected both documents back"
    );

    // A close of an index the cluster does not hold is the missing index it names.
    let deleted = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "DELETE",
        "/closable",
        None,
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "case \"DELETE /closable\": expected 200, got {} with {:?}",
        deleted.status, deleted.body
    );
    let gone = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/closable/_close",
        None,
    )
    .await;
    assert_eq!(
        (
            gone.status,
            error_type(&gone),
            gone.body["error"]["reason"].as_str().unwrap_or_default().to_string(),
        ),
        (
            404,
            "index_not_found_exception".to_string(),
            "no such index [closable]".to_string(),
        ),
        "case \"POST /closable/_close\" on a deleted index: expected the missing index, got {} \
         with {:?}",
        gone.status,
        gone.body
    );
}

/// One settings-update case: the setting the update writes, whether the index is closed when
/// it is written, and the sentence the refusal has to carry — `None` for a row the rule
/// accepts.
struct Settings {
    case: &'static str,
    update: Value,
    closed: bool,
    refused: Option<&'static str>,
}

/// RULE: a static index setting is written only while the index is closed, and a final one
/// never is.
#[tokio::test]
async fn a_static_setting_needs_a_closed_index_and_a_final_setting_is_never_written() {
    let emulator = Emulator::new();
    let host = cluster(&emulator, "settings-state", 1).await;
    // The rows span the three classes of setting — dynamic, static and final — in both
    // states an index can be in. The static and final names come from the engine's own index
    // settings documentation, which is what [`STATIC_INDEX_SETTINGS`] and
    // [`FINAL_INDEX_SETTINGS`] are written from; `index.codec` is a static setting the
    // issue's own case does not name.
    let rows: &[Settings] = &[
        Settings {
            case: "a dynamic setting on an open index",
            update: json!({ "index": { "number_of_replicas": 0 } }),
            closed: false,
            refused: None,
        },
        Settings {
            case: "a static setting on an open index",
            update: json!({ "index": { "codec": "best_compression" } }),
            closed: false,
            refused: Some("Can't update non dynamic settings [[index.codec]] for open indices"),
        },
        Settings {
            case: "the same static setting on a closed index",
            update: json!({ "index": { "codec": "best_compression" } }),
            closed: true,
            refused: None,
        },
        Settings {
            case: "a dynamic setting on a closed index",
            update: json!({ "index": { "number_of_replicas": 0 } }),
            closed: true,
            refused: None,
        },
        Settings {
            case: "the shard count on an open index",
            update: json!({ "index": { "number_of_shards": 4 } }),
            closed: false,
            refused: Some("Can't update non dynamic settings [[index.number_of_shards]]"),
        },
        Settings {
            case: "the shard count on a closed index, which no state admits",
            update: json!({ "index": { "number_of_shards": 4 } }),
            closed: true,
            refused: Some("final shaped setting [index.number_of_shards], not updateable"),
        },
        Settings {
            case: "the routing shard count on a closed index, the sibling final setting",
            update: json!({ "index": { "number_of_routing_shards": 8 } }),
            closed: true,
            refused: Some(
                "final shaped setting [index.number_of_routing_shards], not updateable",
            ),
        },
    ];
    created_index(
        &emulator,
        &host,
        "shaped",
        json!({ "settings": { "number_of_shards": 2, "number_of_replicas": 0 } }),
    )
    .await;
    let mut closed = false;
    for row in rows {
        if row.closed != closed {
            let moved = rest(
                &emulator,
                DEFAULT_ACCESS_KEY_ID,
                &host,
                "POST",
                if row.closed {
                    "/shaped/_close"
                } else {
                    "/shaped/_open"
                },
                None,
            )
            .await;
            assert_eq!(
                moved.status, 200,
                "case {:?}: expected the index-state change to be acknowledged, got {} with {:?}",
                row.case, moved.status, moved.body
            );
            closed = row.closed;
        }
        let answer = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "PUT",
            "/shaped/_settings",
            Some(row.update.clone()),
        )
        .await;
        match row.refused {
            Some(sentence) => {
                assert_eq!(
                    (answer.status, error_type(&answer)),
                    (400, ILLEGAL_ARGUMENT.to_string()),
                    "case {:?}: expected the update to be refused, got {} with {:?}",
                    row.case,
                    answer.status,
                    answer.body
                );
                assert!(
                    answer.body["error"]["reason"]
                        .as_str()
                        .is_some_and(|reason| reason.contains(sentence)),
                    "case {:?}: expected the refusal to say {sentence:?}, got {:?}",
                    row.case,
                    answer.body
                );
            }
            None => assert_eq!(
                (answer.status, answer.body["acknowledged"].as_bool()),
                (200, Some(true)),
                "case {:?}: expected the update to be acknowledged, got {} with {:?}",
                row.case,
                answer.status,
                answer.body
            ),
        }
    }
    // The shard count the create chose is what the index still holds, whichever state it was
    // asked to change in.
    let held = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "GET",
        "/shaped/_settings?flat_settings=true",
        None,
    )
    .await;
    assert_eq!(
        held.body["shaped"]["settings"]["index.number_of_shards"].as_str(),
        Some("2"),
        "case the shard count after every refused update: expected it unchanged, got {:?}",
        held.body
    );
    // The refusal's INDEX is the index the update was applied to, not a fixed word: the same
    // update on a second closed index names that index instead.
    created_index(
        &emulator,
        &host,
        "boxed",
        json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 0 } }),
    )
    .await;
    for index in ["shaped", "boxed"] {
        let moved = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "POST",
            &format!("/{index}/_close"),
            None,
        )
        .await;
        assert_eq!(
            moved.status, 200,
            "case closing {index}: expected 200, got {} with {:?}",
            moved.status, moved.body
        );
        let refused = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "PUT",
            &format!("/{index}/_settings"),
            Some(json!({ "index": { "number_of_shards": 6 } })),
        )
        .await;
        assert_eq!(
            (
                refused.status,
                refused.body["error"]["reason"].as_str().unwrap_or_default().to_string(),
            ),
            (
                400,
                format!("final {index} setting [index.number_of_shards], not updateable"),
            ),
            "case the final-setting refusal on {index}: expected it to name the index the \
             update was applied to, got {} with {:?}",
            refused.status,
            refused.body
        );
    }
}

/// RULE: a multi-search answers one POSITIONAL slot per search it carries, each with its own
/// status, and a slot the cluster refuses does not fail the request or its siblings.
#[tokio::test]
async fn a_multi_search_is_positional_and_isolates_the_slot_that_failed() {
    let emulator = Emulator::new();
    let host = cluster(&emulator, "msearch-domain", 1).await;
    for index in ["left", "right"] {
        created_index(
            &emulator,
            &host,
            index,
            json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 0 } }),
        )
        .await;
    }
    written(&emulator, &host, "left", "1", json!({ "colour": "red" })).await;
    written(&emulator, &host, "left", "2", json!({ "colour": "blue" })).await;
    written(&emulator, &host, "right", "1", json!({ "colour": "red" })).await;

    // The slots span the classes: a search of one index, a search of an index the cluster
    // does not hold, a search whose body names a clause the engine has no key for, and a
    // search of another index — so what is asserted is the POSITION of each outcome.
    let body = [
        r#"{"index":"left"}"#,
        r#"{"query":{"match_all":{}}}"#,
        r#"{"index":"absent"}"#,
        r#"{"query":{"match_all":{}}}"#,
        r#"{"index":"left"}"#,
        r#"{"query":{"not_a_clause":{"colour":"red"}}}"#,
        r#"{"index":"right"}"#,
        r#"{"query":{"match_all":{}}}"#,
        "",
    ]
    .join("\n");
    let answer = rest_payload(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/_msearch",
        body,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"POST /_msearch\" with one failing slot: expected the whole request to be 200, \
         got {} with {:?}",
        answer.status, answer.body
    );
    let responses = answer.body["responses"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        responses.len(),
        4,
        "case \"POST /_msearch\": expected one slot per search, got {:?}",
        answer.body
    );
    let statuses: Vec<i64> = responses
        .iter()
        .map(|slot| slot["status"].as_i64().unwrap_or(-1))
        .collect();
    assert_eq!(
        statuses,
        vec![200, 404, 400, 200],
        "case \"POST /_msearch\": expected each slot to carry its own status in its own \
         position, got {:?}",
        answer.body
    );
    let hits = |at: usize| -> i64 {
        responses
            .get(at)
            .map(|slot| slot["hits"]["total"]["value"].as_i64().unwrap_or(-1))
            .unwrap_or(-1)
    };
    assert_eq!(
        (hits(0), hits(3)),
        (2, 1),
        "case \"POST /_msearch\": expected the slots that succeeded to keep their hits, got \
         {:?}",
        answer.body
    );
    assert!(
        responses[1]["error"]["type"].as_str() == Some("index_not_found_exception")
            && responses[2]["error"]["type"].as_str().is_some(),
        "case \"POST /_msearch\": expected each failing slot to carry its own error, got {:?}",
        answer.body
    );

    // A slot's own header decides WHERE its search is sent: a `routing` it names selects the
    // shards that slot reads, exactly as the parameter of a single search does.
    created_index(
        &emulator,
        &host,
        "sharded",
        json!({ "settings": { "number_of_shards": 3, "number_of_replicas": 0 } }),
    )
    .await;
    for (id, routing) in [("a", "one"), ("b", "two")] {
        let write = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "PUT",
            &format!("/sharded/_doc/{id}?routing={routing}&refresh=true"),
            Some(json!({ "v": 1 })),
        )
        .await;
        assert!(
            write.status == 200 || write.status == 201,
            "case the routed write of {id}: expected it taken, got {} with {:?}",
            write.status,
            write.body
        );
    }
    let routed = rest_payload(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/_msearch",
        [
            r#"{"index":"sharded","routing":"one"}"#,
            r#"{"query":{"match_all":{}}}"#,
            r#"{"index":"sharded"}"#,
            r#"{"query":{"match_all":{}}}"#,
            "",
        ]
        .join("\n"),
    )
    .await;
    let slots = routed.body["responses"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        (
            routed.status,
            slots.first().map(|slot| slot["_shards"]["total"].clone()),
            slots.get(1).map(|slot| slot["_shards"]["total"].clone()),
        ),
        (200, Some(json!(1)), Some(json!(3))),
        "case a slot naming its own routing: expected it sent to the one shard the value \
         selects while the slot naming none fans out, got {} with {:?}",
        routed.status,
        routed.body
    );
}

/// RULE: a reindex copies the documents the source query selects into the destination, under
/// the destination's own mapping, and reports what it wrote.
#[tokio::test]
async fn a_reindex_copies_the_selected_documents_under_the_destinations_mapping() {
    let emulator = Emulator::new();
    let host = cluster(&emulator, "reindex-domain", 1).await;
    created_index(
        &emulator,
        &host,
        "source",
        json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 0 } }),
    )
    .await;
    for (id, kind) in [("1", "alpha"), ("2", "beta"), ("3", "alpha")] {
        written(&emulator, &host, "source", id, json!({ "kind": kind })).await;
    }
    // The destination's own mapping is what governs the copy: a keyword field holds its
    // value whole, so a term query over the destination matches the exact string.
    created_index(
        &emulator,
        &host,
        "dest",
        json!({
            "settings": { "number_of_shards": 1, "number_of_replicas": 0 },
            "mappings": { "properties": { "kind": { "type": "keyword" } } },
        }),
    )
    .await;

    // Row one: every document the source holds.
    let all = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/_reindex",
        Some(json!({ "source": { "index": "source" }, "dest": { "index": "dest" } })),
    )
    .await;
    assert_eq!(
        (
            all.status,
            all.body["total"].as_i64(),
            all.body["created"].as_i64(),
            all.body["updated"].as_i64(),
        ),
        (200, Some(3), Some(3), Some(0)),
        "case \"POST /_reindex\" of every document: expected three documents created, got {} \
         with {:?}",
        all.status,
        all.body
    );
    // ROUND TRIP: each copied document is read back through the destination's own read.
    for id in ["1", "2", "3"] {
        let read = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "GET",
            &format!("/dest/_doc/{id}"),
            None,
        )
        .await;
        assert_eq!(
            (read.status, read.body["found"].as_bool()),
            (200, Some(true)),
            "case \"GET /dest/_doc/{id}\" after the reindex: expected the copied document, got \
             {} with {:?}",
            read.status,
            read.body
        );
    }
    let matched = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/dest/_search",
        Some(json!({ "query": { "term": { "kind": "alpha" } } })),
    )
    .await;
    assert_eq!(
        (
            matched.status,
            matched.body["hits"]["total"]["value"].as_i64(),
        ),
        (200, Some(2)),
        "case a term query over the destination's keyword mapping: expected the two documents \
         carrying the value, got {} with {:?}",
        matched.status,
        matched.body
    );

    // Row two: a SUBSET the source query selects, copied again — the ids are already there,
    // so what the copy reports is an update and not a create.
    let subset = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/_reindex",
        Some(json!({
            "source": { "index": "source", "query": { "term": { "kind": "beta" } } },
            "dest": { "index": "dest" },
        })),
    )
    .await;
    assert_eq!(
        (
            subset.status,
            subset.body["total"].as_i64(),
            subset.body["created"].as_i64(),
            subset.body["updated"].as_i64(),
        ),
        (200, Some(1), Some(0), Some(1)),
        "case \"POST /_reindex\" of the subset one query selects: expected the one document \
         re-written, got {} with {:?}",
        subset.status,
        subset.body
    );

    // Row three: a destination the cluster does not hold is CREATED by the copy, as a write
    // to a missing index creates one.
    let fresh = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/_reindex",
        Some(json!({ "source": { "index": "source" }, "dest": { "index": "minted" } })),
    )
    .await;
    assert_eq!(
        (fresh.status, fresh.body["created"].as_i64()),
        (200, Some(3)),
        "case \"POST /_reindex\" into an index the cluster does not hold: expected it created \
         with the documents, got {} with {:?}",
        fresh.status,
        fresh.body
    );
    let minted = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "GET",
        "/minted/_doc/2",
        None,
    )
    .await;
    assert_eq!(
        (minted.status, minted.body["found"].as_bool()),
        (200, Some(true)),
        "case \"GET /minted/_doc/2\": expected the copy to be backed by the destination's own \
         read, got {} with {:?}",
        minted.status,
        minted.body
    );

    // Row four: a source the cluster does not hold selects nothing, and the copy states the
    // missing index rather than reporting a copy of no documents.
    let absent = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/_reindex",
        Some(json!({ "source": { "index": "absent" }, "dest": { "index": "dest" } })),
    )
    .await;
    assert_eq!(
        (absent.status, error_type(&absent)),
        (404, "index_not_found_exception".to_string()),
        "case \"POST /_reindex\" from a missing source: expected the missing index, got {} \
         with {:?}",
        absent.status,
        absent.body
    );
}

/// One rollover case: the name the request asks the new index to have, the conditions it is
/// taken under, and what the rollover comes to.
struct Rollover {
    case: &'static str,
    /// The last path segment the request names the new index with, where it names one.
    named: Option<&'static str>,
    body: Value,
    /// The new index the answer has to name, and whether the rollover happened.
    expect: Option<&'static str>,
}

/// RULE: a rollover advances a write alias onto its next backing index, so writes through
/// the alias land in the new index while the old one stays readable.
#[tokio::test]
async fn a_rollover_advances_the_write_alias_onto_its_next_backing_index() {
    let emulator = Emulator::new();
    let host = cluster(&emulator, "rollover-domain", 1).await;
    // The rows span what decides the rollover: the name derived from the old index's own
    // series, a name the request chooses, conditions the index does not meet, and an index
    // whose name is no series at all.
    let rows: &[Rollover] = &[
        Rollover {
            case: "conditions the index does not meet",
            named: None,
            body: json!({ "conditions": { "max_docs": 1000 } }),
            expect: None,
        },
        Rollover {
            case: "a condition the index does meet",
            named: None,
            body: json!({ "conditions": { "max_docs": 1 } }),
            expect: Some("logs-000002"),
        },
        Rollover {
            case: "no conditions at all",
            named: None,
            body: json!({}),
            expect: Some("logs-000003"),
        },
        Rollover {
            case: "the name the request chooses",
            named: Some("logs-chosen-000009"),
            body: json!({}),
            expect: Some("logs-chosen-000009"),
        },
    ];
    created_index(
        &emulator,
        &host,
        "logs-000001",
        json!({
            "settings": { "number_of_shards": 1, "number_of_replicas": 0 },
            "aliases": { "logs": { "is_write_index": true } },
        }),
    )
    .await;
    written(&emulator, &host, "logs", "first", json!({ "n": 1 })).await;

    let mut expected_old = "logs-000001".to_string();
    for row in rows {
        let path = match row.named {
            Some(named) => format!("/logs/_rollover/{named}"),
            None => "/logs/_rollover".to_string(),
        };
        let answer = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "POST",
            &path,
            Some(row.body.clone()),
        )
        .await;
        match row.expect {
            Some(new_index) => {
                assert_eq!(
                    (
                        answer.status,
                        answer.body["old_index"].as_str(),
                        answer.body["new_index"].as_str(),
                        answer.body["rolled_over"].as_bool(),
                    ),
                    (200, Some(expected_old.as_str()), Some(new_index), Some(true)),
                    "case {:?}: expected the alias to roll onto its next index, got {} with \
                     {:?}",
                    row.case,
                    answer.status,
                    answer.body
                );
                // The write side of the alias is the NEW index from here on, and the old one
                // is still read through it.
                written(&emulator, &host, "logs", "next", json!({ "n": 2 })).await;
                let landed = rest(
                    &emulator,
                    DEFAULT_ACCESS_KEY_ID,
                    &host,
                    "GET",
                    &format!("/{new_index}/_doc/next"),
                    None,
                )
                .await;
                assert_eq!(
                    (landed.status, landed.body["found"].as_bool()),
                    (200, Some(true)),
                    "case {:?}: expected the write through the alias to land in the new \
                     backing index, got {} with {:?}",
                    row.case,
                    landed.status,
                    landed.body
                );
                // The FIRST backing index — the one the series started with — is still
                // readable after every rollover, since a rollover writes none of its
                // documents away.
                let read = rest(
                    &emulator,
                    DEFAULT_ACCESS_KEY_ID,
                    &host,
                    "GET",
                    "/logs-000001/_doc/first",
                    None,
                )
                .await;
                assert_eq!(
                    (read.status, read.body["found"].as_bool()),
                    (200, Some(true)),
                    "case {:?}: expected the old backing index to stay readable, got {} with \
                     {:?}",
                    row.case,
                    read.status,
                    read.body
                );
                expected_old = new_index.to_string();
            }
            None => {
                assert_eq!(
                    (
                        answer.status,
                        answer.body["rolled_over"].as_bool(),
                        answer.body["new_index"].as_str(),
                    ),
                    (200, Some(false), Some("logs-000002")),
                    "case {:?}: expected no rollover and the name it would have taken, got {} \
                     with {:?}",
                    row.case,
                    answer.status,
                    answer.body
                );
            }
        }
    }
    // A rollover addressed to an INDEX rather than an alias is no rollover at all.
    // An index whose name carries no numeric series cannot be advanced, and the engine
    // refuses the rollover rather than inventing a name for it.
    created_index(
        &emulator,
        &host,
        "unnumbered",
        json!({ "aliases": { "flat": { "is_write_index": true } } }),
    )
    .await;
    let unnumbered = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/flat/_rollover",
        Some(json!({})),
    )
    .await;
    assert_eq!(
        (unnumbered.status, error_type(&unnumbered)),
        (400, ILLEGAL_ARGUMENT.to_string()),
        "case a rollover of an index whose name is no series: expected it refused, got {} \
         with {:?}",
        unnumbered.status,
        unnumbered.body
    );
    let concrete = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/logs-000001/_rollover",
        Some(json!({})),
    )
    .await;
    assert_eq!(
        (concrete.status, error_type(&concrete)),
        (400, ILLEGAL_ARGUMENT.to_string()),
        "case a rollover of a concrete index: expected it refused, got {} with {:?}",
        concrete.status,
        concrete.body
    );
}

/// The shard plan `path` answers — which shards a search of the indexes it names would be
/// sent to.
async fn plan(emulator: &Emulator, host: &str, path: &str) -> Answer {
    rest(emulator, DEFAULT_ACCESS_KEY_ID, host, "GET", path, None).await
}

/// RULE: a reindex writes a document the destination already holds only where the request
/// asks it to, and what it does about one it may not overwrite is the request's `conflicts`.
#[tokio::test]
async fn a_create_only_reindex_leaves_the_documents_the_destination_already_holds() {
    let emulator = Emulator::new();
    let host = cluster(&emulator, "reindex-conflicts", 1).await;
    for index in ["from", "into"] {
        created_index(
            &emulator,
            &host,
            index,
            json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 0 } }),
        )
        .await;
    }
    for id in ["1", "2", "3"] {
        written(&emulator, &host, "from", id, json!({ "where": "source" })).await;
    }
    // The destination already holds one of those ids, carrying a DIFFERENT document: that is
    // the document a create-only copy may not overwrite.
    written(&emulator, &host, "into", "2", json!({ "where": "destination" })).await;

    let copy = |body: Value| async {
        rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "POST",
            "/_reindex",
            Some(body),
        )
        .await
    };
    // ABORT is the default: the copy stops at the conflict, and the documents past it are
    // not written.
    let aborted = copy(json!({
        "source": { "index": "from", "sort": [{ "_id": "asc" }] },
        "dest": { "index": "into", "op_type": "create" },
    }))
    .await;
    assert_eq!(
        (
            aborted.status,
            aborted.body["created"].as_i64(),
            aborted.body["updated"].as_i64(),
            aborted.body["version_conflicts"].as_i64(),
        ),
        (200, Some(1), Some(0), Some(1)),
        "case a create-only copy that aborts: expected it to stop at the conflict, got {} \
         with {:?}",
        aborted.status,
        aborted.body
    );
    // PROCEED counts each conflict and copies the rest — the ids the aborted copy had
    // already written are conflicts of their own now.
    let proceeded = copy(json!({
        "source": { "index": "from" },
        "dest": { "index": "into", "op_type": "create" },
        "conflicts": "proceed",
    }))
    .await;
    assert_eq!(
        (
            proceeded.status,
            proceeded.body["created"].as_i64(),
            proceeded.body["updated"].as_i64(),
            proceeded.body["version_conflicts"].as_i64(),
        ),
        (200, Some(1), Some(0), Some(2)),
        "case a create-only copy that proceeds: expected the document the destination held \
         none of to be copied and each conflict counted, got {} with {:?}",
        proceeded.status,
        proceeded.body
    );
    // The document the destination already held is UNTOUCHED by either copy.
    let held = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "GET",
        "/into/_doc/2",
        None,
    )
    .await;
    assert_eq!(
        (held.status, held.body["_source"]["where"].as_str()),
        (200, Some("destination")),
        "case the document a create-only copy may not overwrite: expected it as the \
         destination held it, got {} with {:?}",
        held.status,
        held.body
    );
    // Without `op_type`, the same copy overwrites it — which is what the two counts tell
    // apart.
    let overwritten = copy(json!({
        "source": { "index": "from" },
        "dest": { "index": "into" },
    }))
    .await;
    assert_eq!(
        (
            overwritten.status,
            overwritten.body["created"].as_i64(),
            overwritten.body["updated"].as_i64(),
            overwritten.body["version_conflicts"].as_i64(),
        ),
        (200, Some(0), Some(3), Some(0)),
        "case the same copy with no op_type: expected every document overwritten, got {} \
         with {:?}",
        overwritten.status,
        overwritten.body
    );
    // A value that is neither word the engine takes is refused rather than read as the
    // other one.
    let refused = copy(json!({
        "source": { "index": "from" },
        "dest": { "index": "into", "op_type": "replace" },
    }))
    .await;
    assert_eq!(
        (refused.status, error_type(&refused)),
        (400, ILLEGAL_ARGUMENT.to_string()),
        "case an op_type the engine does not take: expected it refused, got {} with {:?}",
        refused.status,
        refused.body
    );
}

/// One condition case: the `conditions` body the rollover carries and what the cluster makes
/// of it — whether the conditions are met, or the refusal a condition it cannot read earns.
struct Condition {
    case: &'static str,
    conditions: Value,
    /// Whether the conditions are met, and `None` for a row the cluster refuses.
    met: Option<bool>,
}

/// RULE: every condition a rollover carries is evaluated against what the index holds, and a
/// dry run reports that evaluation without writing anything.
#[tokio::test]
async fn a_rollover_evaluates_every_condition_and_a_dry_run_writes_nothing() {
    let emulator = Emulator::new();
    let host = cluster(&emulator, "rollover-conditions", 1).await;
    created_index(
        &emulator,
        &host,
        "events-000001",
        json!({
            "settings": { "number_of_shards": 1, "number_of_replicas": 0 },
            "aliases": { "events": { "is_write_index": true } },
        }),
    )
    .await;
    written(&emulator, &host, "events", "one", json!({ "n": 1 })).await;
    written(&emulator, &host, "events", "two", json!({ "n": 2 })).await;

    // The rows span EVERY condition the engine registers, each in a form the index meets and
    // one it does not, plus the two a cluster refuses: a condition it does not register and
    // a value that is no value for the condition it was written under. The names come from
    // the engine's own rollover conditions.
    let rows: &[Condition] = &[
        Condition {
            case: "a document count the index has reached",
            conditions: json!({ "max_docs": 2 }),
            met: Some(true),
        },
        Condition {
            case: "a document count it has not",
            conditions: json!({ "max_docs": 3 }),
            met: Some(false),
        },
        Condition {
            case: "a per-primary-shard document count it has reached",
            conditions: json!({ "max_primary_shard_docs": 1 }),
            met: Some(true),
        },
        Condition {
            case: "a per-primary-shard document count it has not",
            conditions: json!({ "max_primary_shard_docs": 99 }),
            met: Some(false),
        },
        Condition {
            case: "an age every index has reached",
            conditions: json!({ "max_age": "0s" }),
            met: Some(true),
        },
        Condition {
            case: "an age no index of this run has reached",
            conditions: json!({ "max_age": "30d" }),
            met: Some(false),
        },
        Condition {
            case: "a size the documents already occupy",
            conditions: json!({ "max_size": "1b" }),
            met: Some(true),
        },
        Condition {
            case: "a size they do not",
            conditions: json!({ "max_primary_shard_size": "5gb" }),
            met: Some(false),
        },
        Condition {
            case: "one condition met beside one that is not",
            conditions: json!({ "max_docs": 2, "max_age": "30d" }),
            met: Some(true),
        },
        Condition {
            case: "a condition the engine does not register",
            conditions: json!({ "max_segments": 3 }),
            met: None,
        },
        Condition {
            case: "a value that is no size",
            conditions: json!({ "max_size": "quite-large" }),
            met: None,
        },
    ];
    for row in rows {
        // Every row is asked as a DRY RUN, so the evaluation is what is asserted and the
        // index set is the same for each of them.
        let answer = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "POST",
            "/events/_rollover?dry_run=true",
            Some(json!({ "conditions": row.conditions.clone() })),
        )
        .await;
        match row.met {
            Some(met) => {
                assert_eq!(
                    (
                        answer.status,
                        answer.body["dry_run"].as_bool(),
                        answer.body["rolled_over"].as_bool(),
                    ),
                    (200, Some(true), Some(false)),
                    "case {:?}: expected a simulation that rolled nothing over, got {} with \
                     {:?}",
                    row.case,
                    answer.status,
                    answer.body
                );
                let evaluated = answer.body["conditions"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                assert_eq!(
                    evaluated.len(),
                    row.conditions.as_object().map_or(0, serde_json::Map::len),
                    "case {:?}: expected every condition the request carried to be \
                     evaluated, got {:?}",
                    row.case,
                    answer.body
                );
                assert_eq!(
                    evaluated.values().any(|held| held == &json!(true)),
                    met,
                    "case {:?}: expected the conditions to evaluate to {met}, got {:?}",
                    row.case,
                    answer.body
                );
            }
            None => assert_eq!(
                (answer.status, error_type(&answer)),
                (400, ILLEGAL_ARGUMENT.to_string()),
                "case {:?}: expected the cluster to refuse a condition it cannot evaluate, \
                 got {} with {:?}",
                row.case,
                answer.status,
                answer.body
            ),
        }
    }
    // NOTHING the dry runs asked for was written: the next index of the series does not
    // exist and the alias still writes through the first one.
    let next = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "GET",
        "/events-000002",
        None,
    )
    .await;
    assert_eq!(
        (next.status, error_type(&next)),
        (404, "index_not_found_exception".to_string()),
        "case the index a dry run would have created: expected it never created, got {} with \
         {:?}",
        next.status,
        next.body
    );
    written(&emulator, &host, "events", "three", json!({ "n": 3 })).await;
    let still = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "GET",
        "/events-000001/_doc/three",
        None,
    )
    .await;
    assert_eq!(
        (still.status, still.body["found"].as_bool()),
        (200, Some(true)),
        "case the write after the dry runs: expected the alias to still write through the \
         first backing index, got {} with {:?}",
        still.status,
        still.body
    );
    // The same request WITHOUT the parameter performs the rollover the simulation reported.
    let performed = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/events/_rollover",
        Some(json!({ "conditions": { "max_docs": 2 } })),
    )
    .await;
    assert_eq!(
        (
            performed.status,
            performed.body["dry_run"].as_bool(),
            performed.body["rolled_over"].as_bool(),
            performed.body["new_index"].as_str(),
        ),
        (200, Some(false), Some(true), Some("events-000002")),
        "case the rollover the simulation reported: expected it performed, got {} with {:?}",
        performed.status,
        performed.body
    );
}

/// RULE: a routing value selects ONE shard of an index — the shard plan names it, a document
/// written under it lands there, and a read that does not carry it reaches another shard.
#[tokio::test]
async fn a_routing_value_pins_a_document_to_the_shard_the_plan_names() {
    let emulator = Emulator::new();
    let host = cluster(&emulator, "routing-domain", 2).await;
    created_index(
        &emulator,
        &host,
        "routed",
        json!({ "settings": { "number_of_shards": 3, "number_of_replicas": 0 } }),
    )
    .await;
    // The rows span the routing values: each selects one shard of the three, and two
    // different values need not select different shards — what is asserted is that the plan
    // and the document agree.
    let values = ["k", "tenant-7", "another-value", "9"];
    let every = plan(&emulator, &host, "/routed/_search_shards").await;
    assert_eq!(
        (
            every.status,
            every.body["shards"].as_array().map(Vec::len),
        ),
        (200, Some(3)),
        "case \"GET /routed/_search_shards\" with no routing: expected a group per shard of \
         the index, got {} with {:?}",
        every.status,
        every.body
    );
    for value in values {
        let routed = plan(&emulator, &host, &format!("/routed/_search_shards?routing={value}")).await;
        let groups = routed.body["shards"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            (routed.status, groups.len()),
            (200, 1),
            "case \"GET /routed/_search_shards?routing={value}\": expected exactly the shard \
             the value selects, got {} with {:?}",
            routed.status,
            routed.body
        );
        let selected = groups[0][0]["shard"].as_i64().unwrap_or(-1);
        assert!(
            (0..3).contains(&selected),
            "case routing={value}: expected a shard of the index, got {selected} in {:?}",
            routed.body
        );
        // The document written under the value lands on exactly that shard, which the shard
        // listing's own document counts show.
        let id = format!("doc-{value}");
        let write = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "PUT",
            &format!("/routed/_doc/{id}?routing={value}&refresh=true"),
            Some(json!({ "v": 1 })),
        )
        .await;
        assert!(
            write.status == 200 || write.status == 201,
            "case the write under routing={value}: expected it taken, got {} with {:?}",
            write.status,
            write.body
        );
        let read = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "GET",
            &format!("/routed/_doc/{id}?routing={value}"),
            None,
        )
        .await;
        assert_eq!(
            (
                read.status,
                read.body["found"].as_bool(),
                read.body["_routing"].as_str(),
            ),
            (200, Some(true), Some(value)),
            "case \"GET /routed/_doc/{id}?routing={value}\": expected the document and the \
             routing it was written with, got {} with {:?}",
            read.status,
            read.body
        );
        // A read that carries NO routing is sent to the shard the id hashes to; where that
        // is another shard, nothing it asked reaches the document.
        let unrouted = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "GET",
            &format!("/routed/_doc/{id}"),
            None,
        )
        .await;
        let id_shard = plan(&emulator, &host, &format!("/routed/_search_shards?routing={id}"))
            .await
            .body["shards"][0][0]["shard"]
            .as_i64()
            .unwrap_or(-1);
        let found = unrouted.body["found"].as_bool().unwrap_or(false);
        assert_eq!(
            found,
            id_shard == selected,
            "case \"GET /routed/_doc/{id}\" without routing: the read reaches shard \
             {id_shard} and the document is on shard {selected}, got {:?}",
            unrouted.body
        );
        // A SEARCH naming the value reads only that shard, and the document written under it
        // is on it.
        let searched = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "POST",
            &format!("/routed/_search?routing={value}"),
            Some(json!({ "query": { "ids": { "values": [id] } } })),
        )
        .await;
        assert_eq!(
            (
                searched.status,
                searched.body["hits"]["total"]["value"].as_i64(),
                searched.body["_shards"]["total"].as_i64(),
            ),
            (200, Some(1), Some(1)),
            "case \"POST /routed/_search?routing={value}\": expected the document from the one \
             shard the value selects, got {} with {:?}",
            searched.status,
            searched.body
        );
    }
    // A search naming NO routing fans out over every shard of the index.
    let fanned = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/routed/_search",
        Some(json!({ "query": { "match_all": {} }, "size": 0 })),
    )
    .await;
    assert_eq!(
        (
            fanned.status,
            fanned.body["_shards"]["total"].as_i64(),
            fanned.body["hits"]["total"]["value"].as_i64(),
        ),
        (200, Some(3), Some(4)),
        "case \"POST /routed/_search\" with no routing: expected every shard searched and \
         every document counted, got {} with {:?}",
        fanned.status,
        fanned.body
    );
}

/// RULE: the allocation explanation names a shard copy and the decision each node took about
/// it — an unassigned copy where the cluster has one, and the engine's refusal where it has
/// none.
#[tokio::test]
async fn the_allocation_explanation_names_the_copy_no_node_will_take() {
    let emulator = Emulator::new();
    let host = cluster(&emulator, "explain-domain", 1).await;
    // A cluster whose every copy is assigned has no unassigned shard to explain, which is
    // what the engine refuses a request that names none.
    created_index(
        &emulator,
        &host,
        "fits",
        json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 0 } }),
    )
    .await;
    let nothing = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "GET",
        "/_cluster/allocation/explain",
        None,
    )
    .await;
    assert_eq!(
        (nothing.status, error_type(&nothing)),
        (400, ILLEGAL_ARGUMENT.to_string()),
        "case the explanation on a cluster with nothing unassigned: expected the engine's \
         refusal, got {} with {:?}",
        nothing.status,
        nothing.body
    );

    // An index asking for more copies of its shards than the topology can hold leaves the
    // copies past them unassigned, which is the shard the explanation is about.
    created_index(
        &emulator,
        &host,
        "over-replicated",
        json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 2 } }),
    )
    .await;
    let explained = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "GET",
        "/_cluster/allocation/explain",
        None,
    )
    .await;
    assert_eq!(
        (
            explained.status,
            explained.body["index"].as_str(),
            explained.body["primary"].as_bool(),
            explained.body["current_state"].as_str(),
            explained.body["can_allocate"].as_str(),
        ),
        (
            200,
            Some("over-replicated"),
            Some(false),
            Some("unassigned"),
            Some("no"),
        ),
        "case the explanation of an over-replicated index: expected an unassigned replica \
         that can be allocated nowhere, got {} with {:?}",
        explained.status,
        explained.body
    );
    assert!(
        explained.body["node_allocation_decisions"]
            .as_array()
            .is_some_and(|decisions| !decisions.is_empty()
                && decisions.iter().all(|decision| {
                    decision["node_decision"].as_str() == Some("no")
                        && decision["deciders"][0]["decision"].as_str() == Some("NO")
                })),
        "case the explanation's per-node decisions: expected every node to refuse the copy, \
         got {:?}",
        explained.body
    );

    // The same call NAMING a shard explains that shard: the primary of an index is assigned,
    // and the explanation says where it sits.
    let primary = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/_cluster/allocation/explain",
        Some(json!({ "index": "fits", "shard": 0, "primary": true })),
    )
    .await;
    assert_eq!(
        (
            primary.status,
            primary.body["index"].as_str(),
            primary.body["current_state"].as_str(),
            primary.body["can_remain_on_current_node"].as_str(),
        ),
        (200, Some("fits"), Some("started"), Some("yes")),
        "case the explanation of an assigned primary: expected the copy as it sits, got {} \
         with {:?}",
        primary.status,
        primary.body
    );
    let absent = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/_cluster/allocation/explain",
        Some(json!({ "index": "absent", "shard": 0, "primary": true })),
    )
    .await;
    assert_eq!(
        (absent.status, error_type(&absent)),
        (404, "index_not_found_exception".to_string()),
        "case the explanation of an index the cluster does not hold: expected the missing \
         index, got {} with {:?}",
        absent.status,
        absent.body
    );
}
