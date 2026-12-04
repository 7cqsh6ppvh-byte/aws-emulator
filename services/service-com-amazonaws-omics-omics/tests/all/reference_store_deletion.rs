// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `DeleteReferenceStore`.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness is the one
//! `private_workflow_runs` owns and the reference-store helpers are `reference_stores`'.
//!
//! The rule under test: deleting a resource RETIRES it — the record, and the tags held on
//! it, leave the service's state — so every later call that resolves the id answers the
//! refusal that resource's absence calls for (the modelled `ResourceNotFoundException`,
//! HTTP 404, with the wording this service states for that class of store) instead of
//! reporting a resource the caller has already deleted. It holds whatever the store carried
//! and however many tags it had, no other store is touched, an id the registry does not
//! hold is that same 404 however the id is shaped, and a `clientToken` whose store was
//! retired mints a new one rather than answering with the record that is gone.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_omics_omics::state::{
    service_state, MAX_TAGS, REFERENCE_STORE_NOT_FOUND_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::multipart_read_set_uploads::emulator_holding_its_engine;
use crate::private_workflow_runs::{call, error_code, tag_map};
use crate::reference_stores::{
    create_reference_store, created_reference_store_id, get_reference_store,
    REFERENCE_STORE_ID_WIDTH,
};
use crate::resource_tags::list_tags;
use crate::sequence_stores::{create_store as create_sequence_store, created_store_id};

/// A KMS key ARN satisfying the modelled `SseConfig$keyArn` (len 20..2048).
const KEY_ARN: &str = "arn:aws:kms:us-west-2:000000000000:key/omics-emulator-key";

/// `DELETE /referencestore/{id}` — `DeleteReferenceStore`.
async fn delete_reference_store(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    call(router, "DELETE", &format!("/referencestore/{id}"), None).await
}

/// Assert a refusal is the modelled reference-store 404, carrying the service's own wording
/// for it.
fn assert_store_not_found(case: &str, operation: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 404,
        "case {case:?}: expected 404 from {operation}, got {body:?}"
    );
    assert_eq!(
        error_code(body),
        "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException from {operation}, got {body:?}"
    );
    assert_eq!(
        body.get("message").and_then(Value::as_str),
        Some(REFERENCE_STORE_NOT_FOUND_MESSAGE),
        "case {case:?}: expected the service's own wording from {operation}, got {body:?}"
    );
}

/// Whether the service still holds a reference store record for `id`.
fn store_is_held(engine: &Arc<engine::InMemoryEngine>, id: &str) -> bool {
    let state = service_state(&**engine).expect("the omics service state");
    // Bound rather than returned directly: the guard the read borrows from would otherwise
    // outlive `state`, which the borrow checker refuses.
    let held = state.lock().reference_store(id).is_some();
    held
}

/// A row of the delete table: a store to build and whether another call read it back before
/// the delete is issued.
struct DeleteCase {
    /// How the row is reported in a failure, and the store's `name`/`clientToken`.
    case: &'static str,
    /// The create body, without the `name`/`clientToken` the row's `case` fills in.
    request: Value,
    /// How many tags the store carries, so the reclamation is asserted over a store that
    /// has some and a store that has none.
    tags: usize,
    /// Whether to read the store back before deleting it.
    read_back: bool,
}

/// The table: one row per way a store can differ when it is deleted, so the rule is
/// asserted over the class and not over one request. The rows vary along the optional
/// members the store carries, the number of tags held on it — up to the documented bound —
/// and whether anything read the store before the delete.
fn delete_cases() -> Vec<DeleteCase> {
    vec![
        DeleteCase {
            case: "a bare store, deleted without being read",
            request: json!({}),
            tags: 0,
            read_back: false,
        },
        DeleteCase {
            case: "a bare store, read back first",
            request: json!({}),
            tags: 0,
            read_back: true,
        },
        DeleteCase {
            case: "a described store",
            request: json!({ "description": "the autumn cohort's reference genomes" }),
            tags: 1,
            read_back: true,
        },
        DeleteCase {
            case: "a customer managed key",
            request: json!({ "sseConfig": { "type": "KMS", "keyArn": KEY_ARN } }),
            tags: 3,
            read_back: false,
        },
        DeleteCase {
            case: "tags at the documented bound",
            request: json!({}),
            tags: MAX_TAGS,
            read_back: true,
        },
        DeleteCase {
            case: "every optional member at once",
            request: json!({
                "description": "everything named",
                "sseConfig": { "type": "KMS", "keyArn": KEY_ARN },
            }),
            tags: 2,
            read_back: true,
        },
    ]
}

/// The create body for a row: its own members plus the tags, the `name` and the
/// `clientToken` the row's `case` names it by.
fn request_for(row: &DeleteCase) -> Value {
    let mut body = row.request.as_object().cloned().unwrap_or_default();
    body.insert("name".to_string(), Value::String(row.case.to_string()));
    body.insert(
        "clientToken".to_string(),
        Value::String(format!("delete-{}", row.case)),
    );
    body.insert("tags".to_string(), tag_map(row.tags));
    Value::Object(body)
}

#[tokio::test]
async fn a_deleted_reference_store_and_the_tags_it_held_are_reclaimed() {
    let (router, engine) = emulator_holding_its_engine();

    // A bystander store, carrying tags of its own: every row below must leave it and its
    // tags exactly as they were — a delete retires ONE store.
    let (status, body) = create_reference_store(
        &router,
        &json!({ "name": "the bystander", "tags": tag_map(2) }),
    )
    .await;
    let bystander = created_reference_store_id("the bystander", status, &body);
    let bystander_arn = body
        .get("arn")
        .and_then(Value::as_str)
        .expect("the create reports the store's arn")
        .to_string();

    for row in delete_cases() {
        let case = row.case;
        let (status, body) = create_reference_store(&router, &request_for(&row)).await;
        let id = created_reference_store_id(case, status, &body);
        let arn = body
            .get("arn")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: the create reported no arn, got {body:?}"))
            .to_string();
        if row.read_back {
            let (status, body) = get_reference_store(&router, &id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetReferenceStore before the delete, got \
                 {body:?}"
            );
        }

        let (status, body) = delete_reference_store(&router, &id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from DeleteReferenceStore, got {body:?}"
        );

        // The record really left the service's state.
        assert!(
            !store_is_held(&engine, &id),
            "case {case:?}: reference store {id} is still in the service's state after its \
             delete"
        );

        // And every implemented reader of the id, or of the ARN naming it, now answers the
        // refusal that resource's absence calls for — the tags went with the record. The
        // tagging path refuses an ARN it resolves to nothing on the REQUEST (HTTP 400
        // `ValidationException`), which `tagging_a_reclaimed_resource` pins the wording of;
        // what matters here is that the retired store's ARN is one of them.
        let (status, body) = get_reference_store(&router, &id).await;
        assert_store_not_found(case, "GetReferenceStore", status, &body);
        let (status, body) = list_tags(&router, &arn).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from ListTagsForResource on the retired store's arn, \
             got {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException from ListTagsForResource, got \
             {body:?}"
        );

        // The bystander is untouched, record and tags alike.
        let (status, body) = get_reference_store(&router, &bystander).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the bystander store must still read back, got {body:?}"
        );
        let (status, listed) = list_tags(&router, &bystander_arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the bystander's tags must still read back, got {listed:?}"
        );
        assert_eq!(
            listed.get("tags"),
            Some(&tag_map(2)),
            "case {case:?}: the bystander must still hold its own tags, got {listed:?}"
        );
    }
}

#[tokio::test]
async fn deleting_a_reference_store_the_registry_does_not_hold_is_not_found() {
    let router = crate::private_workflow_runs::emulator();
    // One real reference store and one real sequence store exist, so the 404s below are
    // about the id and not about an empty registry.
    let (status, body) =
        create_reference_store(&router, &json!({ "name": "the only store" })).await;
    let existing = created_reference_store_id("the only store", status, &body);
    let (status, body) =
        create_sequence_store(&router, &json!({ "name": "a sequence store" })).await;
    let sequence_store = created_store_id("a sequence store", status, &body);

    // The rule generalises over the id's width and value, across the whole modelled
    // `ReferenceStoreId` length (10..36): anything the reference store registry does not
    // hold is not found, however it is shaped — including an id another kind of store
    // really holds, which names no reference store.
    let (min, max) = REFERENCE_STORE_ID_WIDTH;
    let ids = [
        "0".repeat(min),
        "9".repeat(min),
        "1234567890".to_string(),
        "1".repeat(max),
        "9".repeat(max),
        sequence_store.clone(),
    ];
    for id in &ids {
        assert_ne!(
            id, &existing,
            "the fixture must not collide with the real reference store id"
        );
        let (status, body) = delete_reference_store(&router, id).await;
        assert_store_not_found(id, "DeleteReferenceStore", status, &body);
    }

    // A refused delete retired nothing: the real store, and the sequence store whose id was
    // handed to this operation, are both still there.
    let (status, body) = get_reference_store(&router, &existing).await;
    assert_eq!(
        status, 200,
        "a refused delete must leave the store it did not name, got {body:?}"
    );
    let (status, body) = call(
        &router,
        "GET",
        &format!("/sequencestore/{sequence_store}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "a reference store's delete must leave a sequence store of that id, got {body:?}"
    );

    // Deleting it twice: the first call retires it, so the second names an id the registry
    // no longer holds and is the same 404.
    let (status, body) = delete_reference_store(&router, &existing).await;
    assert_eq!(
        status, 200,
        "expected 200 from the first delete, got {body:?}"
    );
    let (status, body) = delete_reference_store(&router, &existing).await;
    assert_store_not_found(
        "a second delete of the same store",
        "DeleteReferenceStore",
        status,
        &body,
    );
}

#[tokio::test]
async fn a_client_token_whose_reference_store_was_deleted_creates_a_new_one() {
    let router = crate::private_workflow_runs::emulator();
    // A replay can only answer with a store the service still holds, so once the store a
    // `clientToken` created is retired, that token mints a fresh one. The rule generalises
    // over the token's text.
    for token in ["reference-1", "::reference-2::", "Ω-reference-3"] {
        let body = json!({ "name": "recreated", "clientToken": token });
        let (status, response) = create_reference_store(&router, &body).await;
        let first = created_reference_store_id(token, status, &response);

        let (status, response) = delete_reference_store(&router, &first).await;
        assert_eq!(
            status, 200,
            "case {token:?}: expected 200 from DeleteReferenceStore, got {response:?}"
        );

        let (status, response) = create_reference_store(&router, &body).await;
        let second = created_reference_store_id(token, status, &response);
        assert_ne!(
            first, second,
            "case {token:?}: a token whose store was deleted must mint a new store, got \
             {first} twice"
        );
        let (status, response) = get_reference_store(&router, &second).await;
        assert_eq!(
            status, 200,
            "case {token:?}: the recreated store must read back, got {response:?}"
        );
    }
}
