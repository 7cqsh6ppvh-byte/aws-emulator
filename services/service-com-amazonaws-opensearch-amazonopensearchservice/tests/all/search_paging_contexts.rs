// SPDX-License-Identifier: CC0-1.0

//! The two ways a client WALKS a result set larger than one page — a scroll and a
//! point-in-time reader paged by the order's own values — driven over the real wire path: a
//! signed request to the endpoint a domain publishes, through the multi-service router, into
//! the mounted service.
//!
//! Two rules:
//!
//! > a search carrying `scroll=<keep_alive>` answers its first page AND a `_scroll_id`, and
//! > each page asked for with that id answers the next hits of the same result set until one
//! > comes back empty — so the walk reports each document exactly once; closing the context
//! > leaves the id answering nothing;
//! >
//! > a search carrying the id of a point-in-time reader is answered from the documents that
//! > reader FROZE, so a document written after it was opened is in no page of the walk, and
//! > `search_after` pages that walk by the order's own values.
//!
//! The harness is [`super::domain_lifecycle`]'s and the data-plane request helper is
//! [`super::domain_rest_data_plane`]'s; this suite adds no second copy of either.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::domain_lifecycle::{Answer, Emulator};
use super::domain_rest_data_plane::{error_type, rest_prefixed};

/// The domain whose published endpoint every request below is addressed to.
const DOMAIN: &str = "paging-domain";

/// The index the documents are written into.
const INDEX: &str = "walked";

/// How many documents the walks below are taken over, and how many hits one page carries.
const DOCUMENTS: usize = 7;
const PAGE: usize = 3;

/// `CreateDomain`, then the index the walks are taken over.
async fn given_index(emulator: &Emulator) {
    let created = emulator
        .create(json!({
            "DomainName": DOMAIN,
            "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
            "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
        }))
        .await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({DOMAIN:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );
    let index = rest_prefixed(
        emulator,
        DOMAIN,
        "PUT",
        &format!("/{INDEX}"),
        Some(json!({
            "mappings": { "properties": { "ordinal": { "type": "integer" } } },
        })),
    )
    .await;
    assert_eq!(
        index.status, 200,
        "case \"PUT /{INDEX}\": expected 200, got {} with {:?}",
        index.status, index.body
    );
}

/// Write one document and publish it to search at once.
async fn written(emulator: &Emulator, id: &str, ordinal: usize) {
    let answer = rest_prefixed(
        emulator,
        DOMAIN,
        "PUT",
        &format!("/{INDEX}/_doc/{id}?refresh=true"),
        Some(json!({ "ordinal": ordinal })),
    )
    .await;
    assert!(
        answer.status == 200 || answer.status == 201,
        "case \"write {INDEX}/{id}\": expected 200 or 201, got {} with {:?}",
        answer.status,
        answer.body
    );
}

/// The ids an answer's hits carry, in the order the answer reports them.
fn hit_ids(answer: &Answer) -> Vec<String> {
    answer.body["hits"]["hits"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|hit| hit["_id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// RULE: a search asking to be paged answers a `_scroll_id`, the pages that id walks report
/// each document exactly once, and the walk ends with a page carrying no hit.
#[tokio::test]
async fn a_scroll_walks_the_whole_result_set_exactly_once() {
    let emulator = Emulator::new();
    given_index(&emulator).await;
    for ordinal in 0..DOCUMENTS {
        written(&emulator, &format!("d{ordinal}"), ordinal).await;
    }

    let first = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        &format!("/{INDEX}/_search?scroll=1m&size={PAGE}"),
        Some(json!({ "query": { "match_all": {} } })),
    )
    .await;
    assert_eq!(
        first.status, 200,
        "case \"the first page\": expected 200, got {} with {:?}",
        first.status, first.body
    );
    let scroll_id = first.body["_scroll_id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !scroll_id.is_empty(),
        "case \"the first page\": expected a _scroll_id to page with, got {:?}",
        first.body
    );
    assert_eq!(
        (
            first.body["hits"]["total"]["value"].as_u64(),
            hit_ids(&first).len()
        ),
        (Some(DOCUMENTS as u64), PAGE),
        "case \"the first page\": expected {PAGE} of {DOCUMENTS} hits, got {:?}",
        first.body
    );

    // Every page of the walk, until one comes back empty: the pages together are the whole
    // result set, each document on exactly one of them.
    let mut walked: Vec<String> = hit_ids(&first);
    let mut pages = 1_usize;
    loop {
        let page = rest_prefixed(
            &emulator,
            DOMAIN,
            "POST",
            "/_search/scroll",
            Some(json!({ "scroll_id": scroll_id, "scroll": "1m" })),
        )
        .await;
        assert_eq!(
            page.status, 200,
            "case \"page {pages}\": expected 200, got {} with {:?}",
            page.status, page.body
        );
        assert_eq!(
            page.body["_scroll_id"].as_str(),
            Some(scroll_id.as_str()),
            "case \"page {pages}\": expected the walk to report the id it was asked with, got \
             {:?}",
            page.body
        );
        assert_eq!(
            page.body["hits"]["total"]["value"].as_u64(),
            Some(DOCUMENTS as u64),
            "case \"page {pages}\": expected the total of the one result set, got {:?}",
            page.body
        );
        let ids = hit_ids(&page);
        pages = pages.saturating_add(1);
        if ids.is_empty() {
            break;
        }
        assert!(
            ids.len() <= PAGE,
            "case \"page {pages}\": expected at most {PAGE} hits, got {ids:?}"
        );
        walked.extend(ids);
        assert!(
            pages <= DOCUMENTS + 2,
            "case \"the walk\": expected it to end, got {pages} pages and {walked:?}"
        );
    }
    let distinct: BTreeSet<&String> = walked.iter().collect();
    assert_eq!(
        (walked.len(), distinct.len()),
        (DOCUMENTS, DOCUMENTS),
        "case \"the whole walk\": expected each of the {DOCUMENTS} documents exactly once, got \
         {walked:?}"
    );

    // Closing the context frees it, and the id then answers nothing — a walk a client has
    // finished with is gone rather than starting over.
    let closed = rest_prefixed(
        &emulator,
        DOMAIN,
        "DELETE",
        "/_search/scroll",
        Some(json!({ "scroll_id": [scroll_id.clone()] })),
    )
    .await;
    assert_eq!(
        (closed.status, closed.body["num_freed"].as_u64()),
        (200, Some(1)),
        "case \"closing the context\": expected one freed, got {} with {:?}",
        closed.status,
        closed.body
    );
    let after = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        "/_search/scroll",
        Some(json!({ "scroll_id": scroll_id })),
    )
    .await;
    assert_eq!(
        (after.status, error_type(&after)),
        (404, "search_phase_execution_exception".to_string()),
        "case \"a page of a closed context\": expected the engine's own refusal, got {} with \
         {:?}",
        after.status,
        after.body
    );
}

/// RULE: a search through a point-in-time reader sees the documents that reader froze and no
/// others, and `search_after` pages that walk by the order's own values.
#[tokio::test]
async fn a_point_in_time_walk_is_isolated_from_what_is_written_after_it() {
    let emulator = Emulator::new();
    given_index(&emulator).await;
    for ordinal in 0..DOCUMENTS {
        written(&emulator, &format!("d{ordinal}"), ordinal).await;
    }

    let opened = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        &format!("/{INDEX}/_search/point_in_time?keep_alive=5m"),
        None,
    )
    .await;
    assert_eq!(
        opened.status, 200,
        "case \"opening a reader\": expected 200, got {} with {:?}",
        opened.status, opened.body
    );
    let pit_id = opened.body["pit_id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !pit_id.is_empty(),
        "case \"opening a reader\": expected a pit_id to search with, got {:?}",
        opened.body
    );

    // Two documents written AFTER the reader was opened: they are in the index, and in no
    // page of the walk.
    for ordinal in DOCUMENTS..DOCUMENTS + 2 {
        written(&emulator, &format!("later{ordinal}"), ordinal).await;
    }

    let through = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        "/_search",
        Some(json!({
            "pit": { "id": pit_id, "keep_alive": "5m" },
            "query": { "match_all": {} },
            "size": 50,
        })),
    )
    .await;
    assert_eq!(
        (
            through.status,
            through.body["hits"]["total"]["value"].as_u64()
        ),
        (200, Some(DOCUMENTS as u64)),
        "case \"a search through the reader\": expected the {DOCUMENTS} documents it froze, got \
         {} with {:?}",
        through.status,
        through.body
    );
    // The index itself holds the later writes, which is what makes the isolation observable.
    let now = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        &format!("/{INDEX}/_search"),
        Some(json!({ "query": { "match_all": {} }, "size": 50 })),
    )
    .await;
    assert_eq!(
        now.body["hits"]["total"]["value"].as_u64(),
        Some(DOCUMENTS as u64 + 2),
        "case \"a search of the index as it stands\": expected the later writes among them, got \
         {:?}",
        now.body
    );

    // The walk itself: pages of PAGE hits, each asked for after the values the last hit of
    // the page before carried.
    let mut walked: Vec<String> = Vec::new();
    let mut after: Option<Value> = None;
    for page in 0..DOCUMENTS {
        let mut body = json!({
            "pit": { "id": pit_id, "keep_alive": "5m" },
            "query": { "match_all": {} },
            "sort": [{ "ordinal": "asc" }],
            "size": PAGE,
        });
        if let Some(after) = &after {
            body["search_after"] = after.clone();
        }
        let answer = rest_prefixed(&emulator, DOMAIN, "POST", "/_search", Some(body)).await;
        assert_eq!(
            answer.status, 200,
            "case \"page {page} of the walk\": expected 200, got {} with {:?}",
            answer.status, answer.body
        );
        let ids = hit_ids(&answer);
        if ids.is_empty() {
            break;
        }
        after = answer.body["hits"]["hits"]
            .as_array()
            .and_then(|hits| hits.last())
            .and_then(|hit| hit["sort"].as_array().cloned())
            .map(Value::Array);
        assert!(
            after.is_some(),
            "case \"page {page} of the walk\": expected the hits to carry the values the order \
             was taken on, got {:?}",
            answer.body
        );
        walked.extend(ids);
    }
    let distinct: BTreeSet<&String> = walked.iter().collect();
    assert_eq!(
        (walked.len(), distinct.len()),
        (DOCUMENTS, DOCUMENTS),
        "case \"the whole walk\": expected each frozen document exactly once, got {walked:?}"
    );

    // Closing the reader frees it, and the id then answers nothing.
    let closed = rest_prefixed(
        &emulator,
        DOMAIN,
        "DELETE",
        "/_search/point_in_time",
        Some(json!({ "pit_id": [pit_id.clone()] })),
    )
    .await;
    assert_eq!(
        (
            closed.status,
            closed.body["pits"][0]["successful"].as_bool()
        ),
        (200, Some(true)),
        "case \"closing the reader\": expected it freed, got {} with {:?}",
        closed.status,
        closed.body
    );
    let after_close = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        "/_search",
        Some(json!({ "pit": { "id": pit_id }, "query": { "match_all": {} } })),
    )
    .await;
    assert_eq!(
        (after_close.status, error_type(&after_close)),
        (404, "search_phase_execution_exception".to_string()),
        "case \"a search through a closed reader\": expected the engine's own refusal, got {} \
         with {:?}",
        after_close.status,
        after_close.body
    );
}
