// SPDX-License-Identifier: CC0-1.0

//! Where each LISTED collection group's data is held: `storageConfiguration` on every
//! `collectionGroupSummaries` row `ListCollectionGroups` answers with, end to end over the
//! wire.
//!
//! Every case drives the real request path (`MultiServiceRouter::dispatch` with `POST /`,
//! `X-Amz-Target: OpenSearchServerless.<Operation>` and an `awsJson1_0` body) through the
//! harness `collection_lifecycle` owns, so the boundary validator, the protocol codec and
//! the handler all take part exactly as they do for an SDK client.
//!
//! The rule under test: every representation of a collection group carries a
//! `storageConfiguration` object whose `v2Enabled` is read off that one group's stored
//! `ServerlessGeneration` — so a listing ROW carries it as much as the create detail and
//! the read detail do, on every row of every page, however the page was cut and whatever a
//! later write moved.
//!
//! `collection_group_storage_configuration` pins that rule over the three representations
//! of one group and the overlay model the member is declared in; this suite pins the half
//! the listing owns, which two earlier fixes left to regress: the projection the PAGE
//! select renders. It reuses that suite's generation table and expectation helpers rather
//! than restating them, and adds the dimensions only a listing has — the page bound, from
//! the model's published minimum through bounds that cut the stored groups into many pages
//! to its published maximum and the request that names none, how many collections name the
//! group, and a group a later write moved.

use serde_json::{json, Value};
use service_com_amazonaws_opensearchserverless_opensearchserverless::state::SERVERLESS_GENERATION_CLASSIC;

use crate::collection_group_lifecycle::create_group;
use crate::collection_group_storage_configuration::{
    expected_storage_configuration, row_for, storage_cases, StorageCase,
};
use crate::collection_lifecycle::{at, call, emulator, text};

/// The page bounds this suite walks the whole listing with: the published minimum, two that
/// cut the stored groups into many pages, one past the stored count, the published maximum,
/// and the request that names none — which the operation documents as a page of 20, so with
/// [`STORED_GROUPS`] stored it is cut too
/// (`smithy_query(query="operation", operation="ListCollectionGroups")` -> `maxResults`
/// range `{min: 1, max: 100}`, documented "The maximum number of results to return. Default
/// is 20.").
const PAGE_BOUNDS: [Option<i64>; 6] = [Some(1), Some(2), Some(3), Some(50), Some(100), None];

/// The page a request that names no `maxResults` gets, from that member's own
/// documentation ("Default is 20").
const DEFAULT_PAGE: i64 = 20;

/// How many groups each paging case stores: MORE than the default page, so a request that
/// names no `maxResults` is cut too and the rows of its second page are judged like every
/// other. The shared table is cycled to fill them, so every row of it is stored over.
const STORED_GROUPS: usize = DEFAULT_PAGE as usize + 3;

/// How many collections name the group stored at `index`: 0, 1 and 2 across the stored
/// groups, so a row's `numberOfCollections` — the one member of a row the stored group does
/// not itself hold — varies beside the storage stack.
fn collections_for(index: usize) -> usize {
    index % 3
}

/// Create one collection named `name` in the group `group`, asserting it was accepted.
///
/// A collection's encryption setting has to come from somewhere — the request's
/// `encryptionConfig` or an `encryption` policy covering its name — and these cases are
/// about the group it names, so each carries the AWS-owned key.
async fn create_collection_in(
    router: &smithy_server_runtime::MultiServiceRouter,
    name: &str,
    group: &str,
) {
    let (status, code, answer) = call(
        router,
        "CreateCollection",
        json!({
            "name": name,
            "collectionGroupName": group,
            "encryptionConfig": { "aWSOwnedKey": true },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case CreateCollection({name} in {group}): expected 200, got {status} {code} with {answer}"
    );
}

/// Walk the WHOLE listing with the page bound `max_results`, answering every row in the
/// order the pages reported them — and asserting each page holds at most the rows that
/// bound allows.
async fn list_every_row(
    router: &smithy_server_runtime::MultiServiceRouter,
    max_results: Option<i64>,
) -> Vec<Value> {
    let bound = max_results.unwrap_or(DEFAULT_PAGE);
    let mut rows: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    // The listing is finite, so the walk is too: one page per stored group is already more
    // pages than any bound needs, and a token that never clears would otherwise hang here.
    for _ in 0..=STORED_GROUPS {
        let mut request = json!({});
        if let Some(max_results) = max_results {
            request["maxResults"] = json!(max_results);
        }
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let case = request.to_string();
        let (status, code, answer) = call(router, "ListCollectionGroups", request).await;
        assert_eq!(
            status, 200,
            "case ListCollectionGroups({case}): expected 200, got {status} {code} with {answer}"
        );
        let page = at(&answer, "collectionGroupSummaries")
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            i64::try_from(page.len()).unwrap_or(i64::MAX) <= bound,
            "case ListCollectionGroups({case}): a page holds at most {bound} rows, got {}",
            page.len()
        );
        rows.extend(page);
        match at(&answer, "nextToken").as_str() {
            Some(next) => token = Some(next.to_string()),
            None => return rows,
        }
    }
    panic!("case maxResults={max_results:?}: the listing did not end after one page per group");
}

/// One stored group: the id the listing must report it under, the name its create named,
/// the row of the shared table it was stored from, and how many collections name it.
struct Stored {
    id: String,
    name: String,
    case_index: usize,
    collections: usize,
}

/// Store [`STORED_GROUPS`] groups, cycling the shared table so every row of it is stored,
/// each with the collections [`collections_for`] gives it.
async fn store_groups(
    router: &smithy_server_runtime::MultiServiceRouter,
    prefix: &str,
) -> Vec<Stored> {
    let cases = storage_cases();
    let mut stored = Vec::new();
    for index in 0..STORED_GROUPS {
        let case_index = index % cases.len();
        let name = format!("{prefix}-group-{index}");
        let created = create_group(router, "us-east-1", cases[case_index].create_body(&name)).await;
        let collections = collections_for(index);
        for collection in 0..collections {
            create_collection_in(router, &format!("{prefix}-coll-{index}-{collection}"), &name)
                .await;
        }
        stored.push(Stored {
            id: text(&created, "id"),
            name,
            case_index,
            collections,
        });
    }
    stored
}

/// What the listing must report for one stored group, whatever page it falls on.
fn assert_row(case: &StorageCase, group: &Stored, rows: &[Value], context: &str) {
    let label = format!("{} / {}", group.name, case.label());
    let row = row_for(rows, &group.id);
    assert_eq!(
        at(row, "storageConfiguration"),
        &expected_storage_configuration(case.expected_v2_enabled),
        "case {context} {label}: the row must report v2Enabled {} for this group, got {row}",
        case.expected_v2_enabled
    );
    // The member the stack is derived from, and the count the page select must not disturb,
    // are reported beside it on the same row.
    assert_eq!(
        at(row, "generation").as_str(),
        Some(case.generation.unwrap_or(SERVERLESS_GENERATION_CLASSIC)),
        "case {context} {label}: the row reports the stored generation, got {row}"
    );
    assert_eq!(
        at(row, "numberOfCollections").as_u64(),
        u64::try_from(group.collections).ok(),
        "case {context} {label}: the row reports the collections that name this group, got {row}"
    );
}

// ---------------------------------------------------------------------------
// Every row of every page carries the stack of its own group.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_page_of_the_listing_carries_each_rows_own_storage_stack() {
    let router = emulator();
    let stored = store_groups(&router, "paged").await;
    let cases = storage_cases();

    for bound in PAGE_BOUNDS {
        let context = format!("maxResults={bound:?}");
        let rows = list_every_row(&router, bound).await;
        assert_eq!(
            rows.len(),
            stored.len(),
            "case {context}: the walk must report every stored group once, got {rows:?}"
        );
        for group in &stored {
            assert_row(&cases[group.case_index], group, &rows, &context);
        }

        // The stack is a property of the group, not of the listing: one walk reports both.
        let reported: Vec<bool> = stored
            .iter()
            .map(|group| {
                at(row_for(&rows, &group.id), "storageConfiguration")["v2Enabled"] == json!(true)
            })
            .collect();
        assert!(
            reported.contains(&true) && reported.contains(&false),
            "case {context}: the rows must distinguish the two storage stacks, got {reported:?}"
        );

        // The listing is a report: walking it again at the same bound answers the same.
        let again = list_every_row(&router, bound).await;
        assert_eq!(
            again, rows,
            "case {context}: a second walk must change nothing a later caller sees"
        );
    }
}

// ---------------------------------------------------------------------------
// A write that moves the group leaves its listed stack on the group's generation.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_write_that_moves_a_group_leaves_its_listed_storage_stack_on_its_generation() {
    let router = emulator();
    let stored = store_groups(&router, "updated").await;
    let cases = storage_cases();

    for group in &stored {
        let request = json!({
            "id": &group.id,
            "description": format!("moved: {}", group.name),
            "capacityLimits": { "maxSearchCapacityInOCU": 6, "minSearchCapacityInOCU": 2 },
        });
        let case = request.to_string();
        let (status, code, answer) = call(&router, "UpdateCollectionGroup", request).await;
        assert_eq!(
            status, 200,
            "case UpdateCollectionGroup({case}): expected 200, got {status} {code} with {answer}"
        );
    }

    let rows = list_every_row(&router, Some(3)).await;
    for group in &stored {
        assert_row(
            &cases[group.case_index],
            group,
            &rows,
            "after an update, whose generation no write this service offers moves,",
        );
    }
}
