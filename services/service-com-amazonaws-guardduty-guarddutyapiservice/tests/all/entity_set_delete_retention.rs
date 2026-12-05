// SPDX-License-Identifier: CC0-1.0

//! What repeated create-and-delete CHURN leaves behind on both entity-set families,
//! end to end over the wire: `DeleteThreatEntitySet` and `DeleteTrustedEntitySet`
//! share one removal helper, so the rule is asserted on each of them.
//!
//! `threat_entity_set_delete.rs` and `trusted_entity_set_delete.rs` own one delete
//! each and `entity_set_delete_observability.rs` what a single delete leaves on the id
//! it named; this suite owns what MANY of them do. A delete retains the record only
//! for the bounded window its status is observable in, so the rule a caller can
//! observe under churn is that the store keeps nothing of a deleted set for good: no
//! cycle's id resolves once that window has passed, however many cycles ran, none of
//! them occupies a slot the live allowance bounds, and none of them comes back into
//! the collection.
//! Every request goes through
//! [`smithy_server_runtime::MultiServiceRouter::dispatch`] (the harness lives in the
//! `detector_lifecycle` suite), so routing, restJson1 (de)serialization and the
//! handlers are exercised together.
//!
//! The rules under test, each asserted over a SET of inputs rather than one call:
//!
//! 1. Every id a delete took off the detector stops resolving once the record it
//!    retained is gone — the newest cycle of the churn as much as the oldest — so each
//!    is refused with the entity-set families' absence refusal, the same one an id no
//!    create ever minted gets. While the record is retained the read reports the
//!    delete members of the status enum instead, never a live status.
//! 2. A deleted set occupies no slot: the churn runs past the number of sets a
//!    detector may hold at once, and every cycle's create is still served.
//! 3. The listing names exactly the sets that are live: the churn leaves no ghost in
//!    the collection, and a create after it is served, mints an unused id and is
//!    readable and unused.
//!
//! The rows differ along the family, the number of cycles — one, several, and more
//! than the live allowance — and whether a read lands between a delete and the next
//! create.

use serde_json::{json, Value};

use crate::detector_lifecycle::{call, enabled_detector, new_router, Router};
use crate::set_delete_terminality::{assert_entity_set_absent, read_entity_set_until_absent};
use service_com_amazonaws_guardduty_guarddutyapiservice::state::{
    ENTITY_SET_DELETED, ENTITY_SET_DELETE_PENDING, ENTITY_SET_INACTIVE,
    THREAT_ENTITY_SETS_PER_DETECTOR, THREAT_ENTITY_SET_ID_MEMBER, TRUSTED_ENTITY_SET_ID_MEMBER,
};

/// One entity-set family: the collection segment of its URI under
/// `/detector/{DetectorId}/`, the member its create reports the minted id in, and the
/// member its listing reports ids in.
struct Family {
    collection: &'static str,
    id_member: &'static str,
    ids_member: &'static str,
}

/// Both families, so neither can drift from the shared deletion rule.
const FAMILIES: [Family; 2] = [
    Family {
        collection: "threatentityset",
        id_member: THREAT_ENTITY_SET_ID_MEMBER,
        ids_member: "threatEntitySetIds",
    },
    Family {
        collection: "trustedentityset",
        id_member: TRUSTED_ENTITY_SET_ID_MEMBER,
        ids_member: "trustedEntitySetIds",
    },
];

/// Create one entity set in `family`, answering the id the create minted.
async fn create_set(
    router: &Router,
    detector_id: &str,
    family: &Family,
    index: usize,
    case: &str,
) -> String {
    let collection = family.collection;
    let (status, created) = call(
        router,
        "POST",
        &format!("/detector/{detector_id}/{collection}"),
        Some(json!({
            "name": format!("churn-{index}"),
            "format": "TXT",
            "location": format!("s3://guardduty-lists/churn-{index}.txt"),
            "activate": false,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the create of set {index} to answer 200, got {status} {created:?}"
    );
    created[family.id_member]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a {} from the create of set {index}, got {created:?}",
                family.id_member
            )
        })
        .to_string()
}

/// Read one set of `family` back.
async fn get_set(router: &Router, detector_id: &str, family: &Family, id: &str) -> (u16, Value) {
    let collection = family.collection;
    call(
        router,
        "GET",
        &format!("/detector/{detector_id}/{collection}/{id}"),
        None,
    )
    .await
}

/// Delete one set of `family`, failing the test if the call did not succeed.
async fn delete_set(router: &Router, detector_id: &str, family: &Family, id: &str, case: &str) {
    let collection = family.collection;
    let (status, body) = call(
        router,
        "DELETE",
        &format!("/detector/{detector_id}/{collection}/{id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the delete of {id} to answer 200, got {status} {body:?}"
    );
}

/// The ids `family`'s listing names for a detector. The whole collection is bounded
/// well under the modelled page size, so it arrives in one page.
async fn listed(router: &Router, detector_id: &str, family: &Family, case: &str) -> Vec<String> {
    let collection = family.collection;
    let (status, got) = call(
        router,
        "GET",
        &format!("/detector/{detector_id}/{collection}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the listing to answer 200, got {status} {got:?}"
    );
    got[family.ids_member]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected {} in {got:?}",
                family.ids_member
            )
        })
        .iter()
        .map(|id| id.as_str().unwrap_or_default().to_string())
        .collect()
}

#[tokio::test]
async fn churn_leaves_no_deleted_entity_set_behind() {
    // Every row's store and the ids it deleted, kept so the wait for the retained
    // records to go is taken ONCE for the whole table: all the deletes are behind us
    // by the time the first wait ends, so every later row's records are already due.
    let mut awaiting_removal: Vec<(Router, String, &Family, Vec<String>, String)> = Vec::new();
    // The rows differ along the number of create-and-delete cycles — one, several,
    // and more than the sets a detector may hold at once — so each row spans a
    // deletion that has just happened, deletions many cycles old, and a churn longer
    // than the live allowance, which a deleted set must not consume.
    for cycles in [
        1_usize,
        THREAT_ENTITY_SETS_PER_DETECTOR - 2,
        THREAT_ENTITY_SETS_PER_DETECTOR + 3,
    ] {
        for family in &FAMILIES {
            let case = format!("{} churned {cycles} times", family.collection);
            let case = case.as_str();
            let router = new_router();
            let detector_id = enabled_detector(&router).await;

            let mut deleted_ids: Vec<String> = Vec::new();
            for index in 0..cycles {
                // Rule 2: the create is served however many cycles have already run,
                // because nothing a delete took away still holds a slot.
                let id = create_set(&router, &detector_id, family, index, case).await;
                // Every id this cycle minted is live until its delete: one set at a
                // time is enough for both families, the one-at-a-time trusted set
                // included.
                let listing = listed(&router, &detector_id, family, case).await;
                assert_eq!(
                    listing,
                    vec![id.clone()],
                    "case {case:?}: cycle {index} must leave exactly its own set listed"
                );
                delete_set(&router, &detector_id, family, &id, case).await;
                // Rule 1, read right after the delete: the record is retained for a
                // bounded window, so the read reports where the removal has got to
                // rather than a live status.
                if index % 2 == 0 {
                    let (status, body) = get_set(&router, &detector_id, family, &id).await;
                    assert_eq!(
                        status, 200,
                        "case {case:?}: cycle {index} must stay readable while its record is \
                         retained, got {status} {body:?}"
                    );
                    let reported = body["status"].as_str().unwrap_or_default().to_string();
                    assert!(
                        reported == ENTITY_SET_DELETE_PENDING || reported == ENTITY_SET_DELETED,
                        "case {case:?}: cycle {index} read straight after its delete must report \
                         {ENTITY_SET_DELETE_PENDING} or {ENTITY_SET_DELETED}, got {body:?}"
                    );
                }
                deleted_ids.push(id);
            }

            // Rule 3: the collection is empty, and a fresh create is served and
            // readable — the churn left the family usable.
            let empty = listed(&router, &detector_id, family, case).await;
            assert!(
                empty.is_empty(),
                "case {case:?}: every set was deleted, so the listing must name none, got \
                 {empty:?}"
            );
            let fresh = create_set(&router, &detector_id, family, cycles, case).await;
            assert!(
                !deleted_ids.contains(&fresh),
                "case {case:?}: a create after the churn must mint an unused id, got {fresh}"
            );
            let (status, body) = get_set(&router, &detector_id, family, &fresh).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the fresh set must be readable, got {status} {body:?}"
            );
            assert_eq!(
                body["status"].as_str().unwrap_or_default(),
                ENTITY_SET_INACTIVE,
                "case {case:?}: the fresh set was created unused, got {body:?}"
            );
            awaiting_removal.push((router, detector_id, family, deleted_ids, case.to_string()));
        }
    }

    // Rule 1: every id the churn deleted stops resolving, whichever cycle and
    // whichever row it belongs to — the store kept nothing of any of them for good.
    // Each wait ends on the refusal, never on a fixed pause.
    for (router, detector_id, family, deleted_ids, case) in &awaiting_removal {
        for (index, id) in deleted_ids.iter().enumerate() {
            let case = format!("{case}: deletion {index}");
            read_entity_set_until_absent(router, detector_id, family.collection, id, &case).await;
            let (status, body) = get_set(router, detector_id, family, id).await;
            assert_entity_set_absent(&case, status, &body, id);
        }
    }
}
