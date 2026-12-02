// SPDX-License-Identifier: CC0-1.0

//! The BLOCKS an index's own settings put on it, driven over the real wire path: a signed
//! request through the multi-service router into the mounted service, so what is asserted is
//! what a client sees.
//!
//! ONE rule:
//!
//! > an `index.blocks.*` setting a client writes puts the engine's own cluster block on that
//! > index, and every data-plane operation at a level the block covers is refused with a
//! > `cluster_block_exception` at the block's own status, whose reason names the index the
//! > request addressed and the block that refused it — while an operation at a level it does
//! > not cover is served. Clearing the setting lifts the block.
//!
//! The rows span the blocks an index carries and the levels each covers: the read-only block
//! and the write block (writes and deletes refused, reads served), the read block (reads
//! refused, writes served), the read-only-allow-delete block a full disk puts on an index
//! (writes refused at its own status, deletes served) and the metadata block, whose level is
//! the index's metadata rather than its documents. Each refusal is asserted on the document
//! route, on a bulk item and on the by-query write, since all three are writes; each reason
//! is asserted DISTINCT from the other blocks' reasons; and every case ends by clearing the
//! setting and finding the operation served again.
//!
//! The settings read-back is asserted beside the behaviour, because the two must agree: a
//! block the cluster reports in force is a block its operations refuse by.
//!
//! The harness is this crate's own ([`super::domain_lifecycle`],
//! [`super::domain_rest_data_plane`]); this suite adds no second copy of it.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::index_blocks::{
    blocked_by, status_of, INDEX_BLOCKS,
};

use super::domain_lifecycle::{Answer, Emulator, DEFAULT_ACCESS_KEY_ID};
use super::domain_rest_data_plane::{endpoint_of, error_type, rest_payload, rest_prefixed};

/// The domain every case of this suite is served by.
const DOMAIN: &str = "index-blocks";

/// `CreateDomain`, asserting it was accepted.
async fn given_domain(emulator: &Emulator) {
    let answer = emulator.create(json!({ "DomainName": DOMAIN })).await;
    assert_eq!(
        answer.status, 200,
        "case CreateDomain({DOMAIN:?}): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
}

/// Create `index` holding one document, which is what a block is then put on it over: a
/// read has something to answer and a delete something to remove.
async fn given_index(emulator: &Emulator, index: &str) {
    let created = rest_prefixed(emulator, DOMAIN, "PUT", &format!("/{index}"), Some(json!({})))
        .await;
    assert_eq!(
        created.status, 200,
        "case the index {index:?}: expected 200 from the create, got {} with {:?}",
        created.status, created.body
    );
    let seeded = rest_prefixed(
        emulator,
        DOMAIN,
        "PUT",
        &format!("/{index}/_doc/seeded?refresh=true"),
        Some(json!({ "marker": "seeded" })),
    )
    .await;
    assert_eq!(
        seeded.status, 201,
        "case the index {index:?}: expected the seed write to be taken, got {} with {:?}",
        seeded.status, seeded.body
    );
}

/// Write `value` to the setting `name` of `index` and assert the settings API took it.
async fn set_block(emulator: &Emulator, index: &str, name: &str, value: Value) {
    let mut body = serde_json::Map::new();
    body.insert(format!("index.{name}"), value.clone());
    let written = rest_prefixed(
        emulator,
        DOMAIN,
        "PUT",
        &format!("/{index}/_settings"),
        Some(Value::Object(body)),
    )
    .await;
    assert_eq!(
        written.status, 200,
        "case the setting {name:?}={value:?} on {index:?}: expected 200, got {} with {:?}",
        written.status, written.body
    );
}

/// What `GET /{index}/_settings` reports for the setting `name` — the read-back a client
/// checks a block with, asserted beside what the block does.
async fn reported_block(emulator: &Emulator, index: &str, name: &str) -> Value {
    let answer = rest_prefixed(
        emulator,
        DOMAIN,
        "GET",
        &format!("/{index}/_settings?flat_settings=true"),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case GET /{index}/_settings: expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body[index]["settings"][format!("index.{name}")].clone()
}

/// One document write into `index`.
async fn write_document(emulator: &Emulator, index: &str, id: &str) -> Answer {
    rest_prefixed(
        emulator,
        DOMAIN,
        "PUT",
        &format!("/{index}/_doc/{id}"),
        Some(json!({ "marker": id })),
    )
    .await
}

/// One delete of a document of `index`.
async fn delete_document(emulator: &Emulator, index: &str, id: &str) -> Answer {
    rest_prefixed(
        emulator,
        DOMAIN,
        "DELETE",
        &format!("/{index}/_doc/{id}"),
        None,
    )
    .await
}

/// One read of a document of `index`.
async fn read_document(emulator: &Emulator, index: &str, id: &str) -> Answer {
    rest_prefixed(emulator, DOMAIN, "GET", &format!("/{index}/_doc/{id}"), None).await
}

/// One search over `index`.
async fn search(emulator: &Emulator, index: &str) -> Answer {
    rest_prefixed(emulator, DOMAIN, "GET", &format!("/{index}/_search"), None).await
}

/// One bulk `index` action addressed at `index`, whose ITEM carries whatever the write
/// earned.
async fn bulk_item(emulator: &Emulator, index: &str, id: &str) -> Value {
    let host = endpoint_of(emulator, DOMAIN);
    let lines = format!(
        "{}\n{}\n",
        json!({ "index": { "_index": index, "_id": id } }),
        json!({ "marker": id })
    );
    let answer = rest_payload(
        emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/_bulk",
        lines,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case the bulk item on {index:?}: expected the stream to be answered, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["items"][0]["index"].clone()
}

/// One row: the block setting, and what each level of operation earns while it is in force.
struct Row {
    case: &'static str,
    index: &'static str,
    /// The setting's name below `index.`, which is also the name the registry holds the
    /// block under.
    setting: &'static str,
    /// The status a refused operation is answered with.
    status: u16,
    /// Whether a write (and so a bulk item) is refused while the block is in force.
    refuses_writes: bool,
    /// Whether a delete is.
    refuses_deletes: bool,
    /// Whether a read — by id and by query — is.
    refuses_reads: bool,
}

/// The table: one row per block an index's settings put on it.
///
/// The statuses and levels are the engine's own
/// (`state::index_blocks::INDEX_BLOCKS`), which is also what the reasons are worded from,
/// so no row spells a reason for itself.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the write block",
            index: "blocked-write",
            setting: "blocks.write",
            status: 403,
            refuses_writes: true,
            refuses_deletes: true,
            refuses_reads: false,
        },
        Row {
            case: "the read-only block",
            index: "blocked-read-only",
            setting: "blocks.read_only",
            status: 403,
            refuses_writes: true,
            refuses_deletes: true,
            refuses_reads: false,
        },
        Row {
            case: "the read block",
            index: "blocked-read",
            setting: "blocks.read",
            status: 403,
            refuses_writes: false,
            refuses_deletes: false,
            refuses_reads: true,
        },
        Row {
            case: "the block a full disk puts on an index",
            index: "blocked-flood-stage",
            setting: "blocks.read_only_allow_delete",
            status: 429,
            refuses_writes: true,
            // The block a cluster puts on an index out of disk admits a delete, which is
            // what lets a client free space on it.
            refuses_deletes: false,
            refuses_reads: false,
        },
        Row {
            case: "the metadata block, whose level is not a document operation",
            index: "blocked-metadata",
            setting: "blocks.metadata",
            status: 403,
            refuses_writes: false,
            refuses_deletes: false,
            refuses_reads: false,
        },
    ]
}

/// The reason the engine words the block `setting` puts on `index` with, read off the
/// registry so a case cannot spell one for itself.
fn reason_of(index: &str, setting: &str) -> String {
    let block = INDEX_BLOCKS
        .iter()
        .find(|block| block.setting == setting)
        .unwrap_or_else(|| panic!("case {setting:?}: expected the registry to hold the block"));
    blocked_by(index, block)
}

/// Assert `answer` is the refusal `index`'s `setting` block answers with.
fn assert_blocked(answer: &Answer, case: &str, what: &str, index: &str, setting: &str, status: u16) {
    assert_eq!(
        (answer.status, error_type(answer).as_str()),
        (status, "cluster_block_exception"),
        "case {case:?} ({what}): expected the block to refuse it, got {} with {:?}",
        answer.status,
        answer.body
    );
    assert_eq!(
        answer.body["error"]["reason"].as_str(),
        Some(reason_of(index, setting).as_str()),
        "case {case:?} ({what}): expected the reason to name the index and the block, got {:?}",
        answer.body["error"]
    );
    assert_eq!(
        answer.body["status"].as_i64(),
        Some(i64::from(status)),
        "case {case:?} ({what}): expected the body to carry the status, got {:?}",
        answer.body
    );
}

#[tokio::test]
async fn an_index_block_refuses_the_operations_it_covers_and_is_lifted_by_clearing_it() {
    let emulator = Emulator::new();
    given_domain(&emulator).await;

    for row in rows() {
        let case = row.case;
        let index = row.index;
        given_index(&emulator, index).await;
        set_block(&emulator, index, row.setting, json!(true)).await;
        // The read-back and the behaviour agree: the cluster reports the block in force.
        assert_eq!(
            reported_block(&emulator, index, row.setting).await.as_str(),
            Some("true"),
            "case {case:?}: expected the settings read-back to report the block in force"
        );

        // A write, and the same write as a bulk item — and the refusal PERSISTS, so a
        // second attempt earns it too rather than the block lapsing after one.
        for attempt in ["the first write", "a second write"] {
            let written = write_document(&emulator, index, "blocked").await;
            if row.refuses_writes {
                assert_blocked(&written, case, attempt, index, row.setting, row.status);
            } else {
                assert!(
                    written.status == 200 || written.status == 201,
                    "case {case:?} ({attempt}): expected a write at a level this block does \
                     not cover to be served, got {} with {:?}",
                    written.status,
                    written.body
                );
            }
        }
        let item = bulk_item(&emulator, index, "blocked-in-bulk").await;
        if row.refuses_writes {
            assert_eq!(
                (
                    item["status"].as_i64(),
                    item["error"]["type"].as_str(),
                    item["error"]["reason"].as_str()
                ),
                (
                    Some(i64::from(row.status)),
                    Some("cluster_block_exception"),
                    Some(reason_of(index, row.setting).as_str())
                ),
                "case {case:?} (the bulk item): expected the item to carry the block's own \
                 refusal, got {item:?}"
            );
        } else {
            assert!(
                item["error"].is_null(),
                "case {case:?} (the bulk item): expected a level this block does not cover to \
                 be served, got {item:?}"
            );
        }

        // A read by id and a search over the index.
        let read = read_document(&emulator, index, "seeded").await;
        let searched = search(&emulator, index).await;
        if row.refuses_reads {
            assert_blocked(&read, case, "the read by id", index, row.setting, row.status);
            assert_blocked(&searched, case, "the search", index, row.setting, row.status);
        } else {
            assert_eq!(
                read.status, 200,
                "case {case:?} (the read by id): expected a read at a level this block does \
                 not cover to be served, got {} with {:?}",
                read.status, read.body
            );
            assert_eq!(
                searched.status, 200,
                "case {case:?} (the search): expected it to be served, got {} with {:?}",
                searched.status, searched.body
            );
        }

        // A delete by id, and the by-query write of the same.
        let deleted = delete_document(&emulator, index, "seeded").await;
        if row.refuses_deletes {
            assert_blocked(&deleted, case, "the delete", index, row.setting, row.status);
        } else {
            assert!(
                deleted.status == 200 || deleted.status == 404,
                "case {case:?} (the delete): expected a delete at a level this block does not \
                 cover to be served, got {} with {:?}",
                deleted.status,
                deleted.body
            );
        }
        let by_query = rest_prefixed(
            &emulator,
            DOMAIN,
            "POST",
            &format!("/{index}/_delete_by_query"),
            Some(json!({ "query": { "match_all": {} } })),
        )
        .await;
        // A by-query delete both READS the index — to select what it removes — and writes
        // it, so a block at either level refuses it.
        if row.refuses_deletes || row.refuses_reads {
            assert_blocked(
                &by_query,
                case,
                "the by-query delete",
                index,
                row.setting,
                row.status,
            );
        } else {
            assert_eq!(
                by_query.status, 200,
                "case {case:?} (the by-query delete): expected it to be served, got {} with \
                 {:?}",
                by_query.status, by_query.body
            );
        }

        // Clearing the setting LIFTS the block: every level is served again.
        set_block(&emulator, index, row.setting, Value::Null).await;
        assert!(
            reported_block(&emulator, index, row.setting).await.is_null(),
            "case {case:?}: expected the cleared setting to be reported by nothing"
        );
        let lifted = write_document(&emulator, index, "lifted").await;
        assert!(
            lifted.status == 200 || lifted.status == 201,
            "case {case:?}: expected the cleared block to let the write through, got {} with \
             {:?}",
            lifted.status,
            lifted.body
        );
        let readable = read_document(&emulator, index, "lifted").await;
        assert_eq!(
            readable.status, 200,
            "case {case:?}: expected the cleared block to let the read through, got {} with {:?}",
            readable.status, readable.body
        );
    }
}

#[tokio::test]
async fn a_block_switched_off_rather_than_cleared_refuses_nothing() {
    let emulator = Emulator::new();
    given_domain(&emulator).await;
    let index = "switched-off";
    given_index(&emulator, index).await;

    // The engine reads these settings as booleans, so the block is in force only where the
    // value is the boolean true: a block written `false` is a block nothing puts on.
    for value in [json!(false), json!("false")] {
        set_block(&emulator, index, "blocks.write", value.clone()).await;
        let written = write_document(&emulator, index, "served").await;
        assert!(
            written.status == 200 || written.status == 201,
            "case {value:?}: expected the write to be served, got {} with {:?}",
            written.status,
            written.body
        );
    }
    // And the text spelling of true puts it on, as the engine reads a boolean setting
    // written either way.
    set_block(&emulator, index, "blocks.write", json!("true")).await;
    let refused = write_document(&emulator, index, "refused").await;
    assert_eq!(
        (refused.status, error_type(&refused).as_str()),
        (403, "cluster_block_exception"),
        "case \"the text spelling of true\": expected the block to refuse the write, got {} \
         with {:?}",
        refused.status,
        refused.body
    );
}

#[tokio::test]
async fn each_block_words_its_own_reason() {
    // Two blocks refusing the same operation have to be told apart by the client, so no two
    // of the registry's reasons read alike and each names the index the request addressed.
    let index = "named-index";
    let reasons: BTreeSet<String> = INDEX_BLOCKS
        .iter()
        .map(|block| blocked_by(index, block))
        .collect();
    assert_eq!(
        reasons.len(),
        INDEX_BLOCKS.len(),
        "case \"the registry's reasons\": expected one distinct reason per block, got {reasons:?}"
    );
    for reason in &reasons {
        assert!(
            reason.contains(&format!("index [{index}]")),
            "case {reason:?}: expected the reason to name the index the request addressed"
        );
    }
    // And each reason resolves to the status of the block that worded it, which is what a
    // write path's answer takes its status from: a reason no longer resolving to its own
    // block would answer the flood-stage block at the forbidden status.
    for block in INDEX_BLOCKS {
        assert_eq!(
            status_of(&blocked_by(index, &block)),
            Some(block.status),
            "case {:?}: expected the reason to resolve to the block's own status",
            block.setting
        );
    }
}
