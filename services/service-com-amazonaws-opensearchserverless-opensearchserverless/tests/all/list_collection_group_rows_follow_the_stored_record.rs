// SPDX-License-Identifier: CC0-1.0

//! `ListCollectionGroups` rows against the RECORD each one is rendered from: the
//! `storageConfiguration` object every `collectionGroupSummaries` row carries is read off
//! the one group that row reports, end to end over the wire.
//!
//! Every case drives the real request path (`MultiServiceRouter::dispatch` with `POST /`,
//! `X-Amz-Target: OpenSearchServerless.<Operation>` and an `awsJson1_0` body) through the
//! harness `collection_lifecycle` owns, so the boundary validator, the protocol codec and
//! the handler all take part exactly as they do for an SDK client.
//!
//! The rule under test: every listing row carries a `storageConfiguration` object whose
//! `v2Enabled` says whether THAT row's stored group sits on the next-generation storage
//! stack — which is what the group's own `ServerlessGeneration` names — so the value follows
//! the stored record and nothing else about the request, the listing or the group's
//! neighbours.
//!
//! `collection_group_storage_configuration` pins the rule over the three representations of
//! one group, and `list_collection_group_rows_storage_configuration` pins it over the pages
//! a listing is cut into. This suite adds the dimensions that show the row is rendered from
//! the live record rather than from anything keyed beside it: a group NAME reused by a
//! later group on the other storage stack, siblings REMOVED from the store under the page
//! select, and the Region the group was created in.

use serde_json::{json, Value};
use service_com_amazonaws_opensearchserverless_opensearchserverless::state::{
    SERVERLESS_GENERATION_CLASSIC, SERVERLESS_GENERATION_NEXTGEN,
};

use crate::collection_group_lifecycle::create_group;
use crate::collection_group_storage_configuration::expected_storage_configuration;
use crate::collection_lifecycle::{at, call_in, emulator, text, ACCOUNT};

/// Every `ServerlessGeneration` member, from the model's own value list
/// (`smithy_query(query="shape", shape="ServerlessGeneration")` -> `values`), plus `None`
/// for the create that names none — which `CreateCollectionGroup$generation` documents as
/// leaving the group on `CLASSIC`.
const GENERATIONS: [Option<&str>; 3] = [
    None,
    Some(SERVERLESS_GENERATION_CLASSIC),
    Some(SERVERLESS_GENERATION_NEXTGEN),
];

/// Four Regions a group may be created in, so the Region is a dimension of every case
/// below rather than a constant.
const REGIONS: [&str; 4] = ["us-east-1", "us-west-2", "eu-west-1", "ap-southeast-2"];

/// Whether a group created with `generation` sits on the next-generation storage stack.
fn expects_v2(generation: Option<&str>) -> bool {
    generation == Some(SERVERLESS_GENERATION_NEXTGEN)
}

/// A `CreateCollectionGroup` body for the group `name` on `generation` — `standbyReplicas`
/// is `@required`, so every create names one.
fn create_body(name: &str, generation: Option<&str>) -> Value {
    let mut body = json!({ "name": name, "standbyReplicas": "ENABLED" });
    if let Some(generation) = generation {
        body["generation"] = json!(generation);
    }
    body
}

/// Walk the WHOLE listing as `region` sees it, with the page bound `max_results`, and
/// answer every row the pages reported.
async fn list_rows(
    router: &smithy_server_runtime::MultiServiceRouter,
    region: &str,
    max_results: Option<i64>,
) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    // The store is finite and every page but the last carries at least one row, so this
    // bound is only a guard: a token that never clears fails here instead of hanging.
    for _ in 0..64 {
        let mut request = json!({});
        if let Some(max_results) = max_results {
            request["maxResults"] = json!(max_results);
        }
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let case = request.to_string();
        let (status, code, answer) = call_in(router, region, "ListCollectionGroups", request).await;
        assert_eq!(
            status, 200,
            "case ListCollectionGroups({case}) in {region}: expected 200, got {status} {code} \
             with {answer}"
        );
        rows.extend(
            at(&answer, "collectionGroupSummaries")
                .as_array()
                .cloned()
                .unwrap_or_default(),
        );
        match at(&answer, "nextToken").as_str() {
            Some(next) => token = Some(next.to_string()),
            None => return rows,
        }
    }
    panic!("case maxResults={max_results:?} in {region}: the listing never ended");
}

/// The row reporting the group `id`, if the listing reports one at all.
fn row_for_id<'a>(rows: &'a [Value], id: &str) -> Option<&'a Value> {
    rows.iter().find(|row| text(row, "id") == id)
}

/// Assert the listing reports `id` on the storage stack `generation` names, with the
/// generation it was stored with beside it on the same row.
fn assert_row_stack(rows: &[Value], id: &str, generation: Option<&str>, context: &str) {
    let row = row_for_id(rows, id)
        .unwrap_or_else(|| panic!("case {context}: the listing must report {id}, got {rows:?}"));
    assert_eq!(
        at(row, "storageConfiguration"),
        &expected_storage_configuration(expects_v2(generation)),
        "case {context}: the row must report v2Enabled {} for a group created with \
         generation={generation:?}, got {row}",
        expects_v2(generation)
    );
    assert_eq!(
        at(row, "generation").as_str(),
        Some(generation.unwrap_or(SERVERLESS_GENERATION_CLASSIC)),
        "case {context}: the row reports the stored generation beside its storage stack, \
         got {row}"
    );
}

/// Delete the group `id` in `region`, asserting it was accepted.
async fn delete_group(
    router: &smithy_server_runtime::MultiServiceRouter,
    region: &str,
    id: &str,
) {
    let (status, code, answer) =
        call_in(router, region, "DeleteCollectionGroup", json!({ "id": id })).await;
    assert_eq!(
        status, 200,
        "case DeleteCollectionGroup({id}) in {region}: expected 200, got {status} {code} \
         with {answer}"
    );
}

// ---------------------------------------------------------------------------
// A name a later group reuses: the row follows the group that holds the name NOW.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_reused_group_name_is_listed_on_the_storage_stack_of_the_group_that_now_holds_it() {
    let router = emulator();

    // Every ordered pair of distinct generations, so the reuse is pinned in both
    // directions and from the omitted case as well as to it.
    for (from_index, from) in GENERATIONS.into_iter().enumerate() {
        for (to_index, to) in GENERATIONS.into_iter().enumerate() {
            if from_index == to_index {
                continue;
            }
            let name = format!("reused-{from_index}-{to_index}");
            let region = REGIONS[(from_index + to_index) % REGIONS.len()];
            let context = format!("{name} in {region}: created {from:?}, recreated {to:?}");

            let first = create_group(&router, region, create_body(&name, from)).await;
            let first_id = text(&first, "id");
            assert_row_stack(
                &list_rows(&router, region, Some(2)).await,
                &first_id,
                from,
                &format!("{context}, before the delete"),
            );

            delete_group(&router, region, &first_id).await;
            let rows = list_rows(&router, region, Some(2)).await;
            assert!(
                row_for_id(&rows, &first_id).is_none(),
                "case {context}: a deleted group must not be listed at all, got {rows:?}"
            );

            // The freed name, created again on the other stack, mints a fresh record — and
            // the row the listing reports under it is that record's, not the deleted one's.
            let second = create_group(&router, region, create_body(&name, to)).await;
            let second_id = text(&second, "id");
            assert_ne!(
                second_id, first_id,
                "case {context}: recreating the freed name mints a new id, got {second}"
            );
            let rows = list_rows(&router, region, Some(2)).await;
            assert_row_stack(&rows, &second_id, to, &format!("{context}, after the reuse"));
            assert!(
                row_for_id(&rows, &first_id).is_none(),
                "case {context}: the deleted group stays unlisted after the reuse, got {rows:?}"
            );

            // Leave the store without this name, so the next pair starts from the same
            // place whatever this one stored.
            delete_group(&router, region, &second_id).await;
        }
    }
}

// ---------------------------------------------------------------------------
// Siblings removed under the page select: every remaining row keeps its own stack.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn deleting_siblings_leaves_every_remaining_row_on_its_own_storage_stack() {
    let router = emulator();

    // More groups than the smallest page bound can hold at once, cycling the generations
    // so both storage stacks are stored over and the kept and deleted halves mix them.
    let stored: Vec<(String, Option<&str>, bool)> = {
        let mut stored = Vec::new();
        for index in 0..7usize {
            let generation = GENERATIONS[index % GENERATIONS.len()];
            let created = create_group(
                &router,
                "us-east-1",
                create_body(&format!("sibling-{index}"), generation),
            )
            .await;
            // Every other group is deleted, so a kept group loses a neighbour on either
            // side of it in the id order the listing pages in.
            stored.push((text(&created, "id"), generation, index % 2 == 0));
        }
        stored
    };

    for (id, _, keep) in &stored {
        if !keep {
            delete_group(&router, "us-east-1", id).await;
        }
    }

    // Whatever the page bound — the published minimum, a bound that cuts the kept groups
    // into pages, the published maximum, and the request that names none
    // (`smithy_query(query="operation", operation="ListCollectionGroups")` -> `maxResults`
    // range `{min: 1, max: 100}`, documented "Default is 20").
    for bound in [Some(1), Some(2), Some(100), None] {
        let context = format!("maxResults={bound:?} after deleting every other sibling");
        let rows = list_rows(&router, "us-east-1", bound).await;
        let kept = stored.iter().filter(|(_, _, keep)| *keep).count();
        assert_eq!(
            rows.len(),
            kept,
            "case {context}: the listing reports exactly the groups still stored, got {rows:?}"
        );
        for (id, generation, keep) in &stored {
            if *keep {
                assert_row_stack(&rows, id, *generation, &context);
            } else {
                assert!(
                    row_for_id(&rows, id).is_none(),
                    "case {context}: {id} was deleted, so no row may report it, got {rows:?}"
                );
            }
        }

        // The rows must still distinguish the two stacks: the deletes removed groups, not
        // the property that tells them apart.
        let reported: Vec<bool> = rows
            .iter()
            .map(|row| at(row, "storageConfiguration")["v2Enabled"] == json!(true))
            .collect();
        assert!(
            reported.contains(&true) && reported.contains(&false),
            "case {context}: the remaining rows must still distinguish both storage stacks, \
             got {reported:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The Region the group was created in: it fills the ARN, and moves nothing else.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_region_a_group_was_created_in_does_not_move_its_listed_storage_stack() {
    let router = emulator();

    for region in REGIONS {
        for (index, generation) in GENERATIONS.into_iter().enumerate() {
            let name = format!("regional-{}-{index}", region.replace('-', ""));
            let context = format!("{name} created in {region} with generation={generation:?}");
            let created = create_group(&router, region, create_body(&name, generation)).await;
            let id = text(&created, "id");

            let rows = list_rows(&router, region, Some(3)).await;
            assert_row_stack(&rows, &id, generation, &context);

            // The row the stack was read off is the one whose ARN names this Region, so the
            // Region reached the record and still did not move its storage stack.
            let row = row_for_id(&rows, &id).expect("the row asserted just above");
            assert_eq!(
                text(row, "arn"),
                format!("arn:aws:aoss:{region}:{ACCOUNT}:collection-group/{id}"),
                "case {context}: the row's ARN is built from this group's own id and Region, \
                 got {row}"
            );
        }
    }
}
