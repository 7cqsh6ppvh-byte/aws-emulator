// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the reference-store slice of this service.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness is the one
//! `private_workflow_runs` owns; only the reference-store helpers live here.
//!
//! The rules under test:
//!
//! * a reference store is a resource of its own, stored once: whatever
//!   `CreateReferenceStore` carried is what the create's own response and a later
//!   `GetReferenceStore` report, each member taken from that one record and nothing
//!   invented for a member the request left out;
//!   * the store's id is the ten-digit decimal the modelled `ReferenceStoreId` length
//!     admits and its ARN names it, both minted per store;
//!   * a replayed `clientToken` answers with the store the first call created rather than
//!     minting a second one, while a create that presents no token is a new store every
//!     time;
//!   * the store carries no status member at all: neither response models one, so a store
//!     the create answered with is already usable;
//! * the store's tags live on the record, read back through the ARN-addressed tagging
//!   path;
//! * an id no reference store holds is the modelled 404, however the id is shaped — a
//!   sequence store's own id included.

use serde_json::{json, Value};
use service_com_amazonaws_omics_omics::state::MAX_TAGS;
use smithy_server_runtime::MultiServiceRouter;

use crate::private_workflow_runs::{
    assert_absent, assert_arn, assert_members, assert_timestamp, call, emulator, error_code,
    tag_map,
};
use crate::resource_tags::list_tags;
use crate::sequence_stores::{create_store as create_sequence_store, created_store_id};

/// The published bounds of the modelled `ReferenceStoreId` length (10..36).
/// Source: the `id` member of `CreateReferenceStoreResponse`.
pub(crate) const REFERENCE_STORE_ID_WIDTH: (usize, usize) = (10, 36);

/// The published upper bound of the modelled `ReferenceStoreDescription` length (1..255).
/// Source: the `description` member of `CreateReferenceStoreRequest`.
const DESCRIPTION_BOUND: usize = 255;

/// The published upper bound of the modelled `ReferenceStoreName` length (1..127).
/// Source: the `name` member of `CreateReferenceStoreRequest`.
const NAME_BOUND: usize = 127;

/// A KMS key ARN satisfying the modelled `SseConfig$keyArn` (len 20..2048, an ARN with a
/// twelve-digit account).
const KEY_ARN: &str = "arn:aws:kms:us-west-2:000000000000:key/omics-emulator-key";

/// `POST /referencestore` — `CreateReferenceStore`.
pub(crate) async fn create_reference_store(
    router: &MultiServiceRouter,
    body: &Value,
) -> (u16, Value) {
    call(router, "POST", "/referencestore", Some(body)).await
}

/// `GET /referencestore/{id}` — `GetReferenceStore`.
pub(crate) async fn get_reference_store(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    call(router, "GET", &format!("/referencestore/{id}"), None).await
}

/// The `id` member of a 200 create response, after asserting the status and the id's form.
pub(crate) fn created_reference_store_id(case: &str, status: u16, body: &Value) -> String {
    assert_eq!(status, 200, "case {case:?}: expected 200, got {body:?}");
    let id = body
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: response carried no id, got {body:?}"))
        .to_string();
    let (min, max) = REFERENCE_STORE_ID_WIDTH;
    assert!(
        id.len() >= min && id.len() <= max && id.bytes().all(|b| b.is_ascii_digit()),
        "case {case:?}: expected a {min}..{max} digit decimal id, got {id:?}"
    );
    id
}

/// A row of the create/read-back table: a request body, the members both the create and a
/// later read must report for it, and the members neither may carry.
struct StoreCase {
    /// How the row is reported in a failure, and the store's `clientToken`.
    case: &'static str,
    /// The name the row creates its store under; the `case` when it is `None`.
    name: Option<String>,
    /// The request body, without the `name`/`clientToken` the row fills in.
    request: Value,
    /// Every member the responses must carry with exactly this value.
    expected: Value,
    /// Members the responses must NOT carry: nothing is invented for what the request
    /// left out.
    absent: Vec<&'static str>,
}

/// Members no response of this operation pair models, so neither may ever carry one.
/// Source: `smithy_query(query="operation",operation="CreateReferenceStore,GetReferenceStore")`
/// — the two responses model `id`, `arn`, `name`, `description`, `sseConfig` and
/// `creationTime` and nothing else.
const UNMODELLED_MEMBERS: &[&str] = &["status", "statusMessage", "updateTime", "tags"];

/// The table: one row per way a create can differ, so the rule is asserted over the class
/// and not over one request. The rows vary along which optional members are present, the
/// form of the encryption settings, the size of the tag map and the width of the text
/// members, up to each published bound.
fn store_cases() -> Vec<StoreCase> {
    vec![
        StoreCase {
            case: "only the required name",
            name: None,
            request: json!({}),
            expected: json!({ "name": "only the required name" }),
            absent: vec!["description", "sseConfig"],
        },
        StoreCase {
            case: "a described store",
            name: None,
            request: json!({ "description": "the autumn cohort's reference genomes" }),
            expected: json!({
                "name": "a described store",
                "description": "the autumn cohort's reference genomes",
            }),
            absent: vec!["sseConfig"],
        },
        StoreCase {
            case: "a customer managed key",
            name: None,
            request: json!({ "sseConfig": { "type": "KMS", "keyArn": KEY_ARN } }),
            expected: json!({
                "name": "a customer managed key",
                "sseConfig": { "type": "KMS", "keyArn": KEY_ARN },
            }),
            absent: vec!["description"],
        },
        StoreCase {
            // The modelled `SseConfig` requires only `type`, so a create may name the
            // encryption type and no key; nothing invents a key ARN for it.
            case: "a key-less encryption type",
            name: None,
            request: json!({ "sseConfig": { "type": "KMS" } }),
            expected: json!({
                "name": "a key-less encryption type",
                "sseConfig": { "type": "KMS" },
            }),
            absent: vec!["description"],
        },
        StoreCase {
            // `tags` is accepted by the create and reported by NEITHER response: no `tags`
            // member is modelled on either, so the store's own tags are read through the
            // tagging operations.
            case: "tags at the documented bound",
            name: None,
            request: json!({ "tags": tag_map(MAX_TAGS) }),
            expected: json!({ "name": "tags at the documented bound" }),
            absent: vec!["description", "sseConfig"],
        },
        StoreCase {
            case: "no tags at all",
            name: None,
            request: json!({ "tags": {} }),
            expected: json!({ "name": "no tags at all" }),
            absent: vec!["description", "sseConfig"],
        },
        StoreCase {
            case: "a name at the published bound",
            name: Some("n".repeat(NAME_BOUND)),
            request: json!({}),
            expected: json!({ "name": "n".repeat(NAME_BOUND) }),
            absent: vec!["description", "sseConfig"],
        },
        StoreCase {
            case: "a one-character name",
            name: Some("r".to_string()),
            request: json!({}),
            expected: json!({ "name": "r" }),
            absent: vec!["description", "sseConfig"],
        },
        StoreCase {
            case: "a description at the published bound",
            name: None,
            request: json!({ "description": "d".repeat(DESCRIPTION_BOUND) }),
            expected: json!({
                "name": "a description at the published bound",
                "description": "d".repeat(DESCRIPTION_BOUND),
            }),
            absent: vec!["sseConfig"],
        },
        StoreCase {
            case: "every optional member at once",
            name: None,
            request: json!({
                "description": "everything named",
                "sseConfig": { "type": "KMS", "keyArn": KEY_ARN },
                "tags": tag_map(3),
            }),
            expected: json!({
                "name": "every optional member at once",
                "description": "everything named",
                "sseConfig": { "type": "KMS", "keyArn": KEY_ARN },
            }),
            absent: vec![],
        },
    ]
}

/// The request body for a row: its own members plus the `name` and `clientToken` the row
/// is named by.
fn request_for(store: &StoreCase) -> Value {
    let mut body = store.request.as_object().cloned().unwrap_or_default();
    let name = store
        .name
        .clone()
        .unwrap_or_else(|| store.case.to_string());
    body.insert("name".to_string(), Value::String(name));
    body.insert(
        "clientToken".to_string(),
        Value::String(format!("token-{}", store.case)),
    );
    Value::Object(body)
}

#[tokio::test]
async fn a_created_reference_store_reads_back_from_state() {
    let router = emulator();
    let cases = store_cases();

    // Create them all first, so each read-back also proves the registry keeps the rows
    // apart rather than answering with the most recent one.
    let mut created = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    for store in &cases {
        let (status, body) = create_reference_store(&router, &request_for(store)).await;
        let id = created_reference_store_id(store.case, status, &body);
        let arn = body.get("arn").and_then(Value::as_str).unwrap_or_default();
        assert_arn(store.case, arn, "referenceStore", &id);
        assert_timestamp(store.case, "creationTime", &body);
        let creation_time = body.get("creationTime").cloned().unwrap_or(Value::Null);
        // The create's own response already answers from the stored record.
        assert_members(store.case, "CreateReferenceStore", &store.expected, &body);
        assert_absent(store.case, &store.absent, &body);
        assert_absent(store.case, UNMODELLED_MEMBERS, &body);
        assert!(
            ids.insert(id.clone()),
            "case {:?}: id {id} was already handed out",
            store.case
        );
        created.push((id, arn.to_string(), creation_time));
    }

    for (store, (id, arn, creation_time)) in cases.iter().zip(&created) {
        let (status, body) = get_reference_store(&router, id).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected 200 from GetReferenceStore, got {body:?}",
            store.case
        );
        assert_members(store.case, "GetReferenceStore", &store.expected, &body);
        assert_absent(store.case, &store.absent, &body);
        assert_absent(store.case, UNMODELLED_MEMBERS, &body);
        assert_members(
            store.case,
            "GetReferenceStore",
            &json!({ "id": id, "arn": arn, "creationTime": creation_time }),
            &body,
        );

        // A read changes nothing: the second read reports the same record, creation time
        // included.
        let (_, again) = get_reference_store(&router, id).await;
        assert_eq!(
            again, body,
            "case {:?}: a second read must report the same store, got {again:?}",
            store.case
        );
    }
}

#[tokio::test]
async fn a_replayed_client_token_returns_the_same_reference_store() {
    let router = emulator();
    // The rule generalises over the token's text and over how much of the rest of the
    // request changes on the replay: the token alone decides.
    let rows: Vec<(&str, Value, Value)> = vec![
        (
            "identical replay",
            json!({ "clientToken": "reference-1", "name": "alpha" }),
            json!({ "clientToken": "reference-1", "name": "alpha" }),
        ),
        (
            "replay with different members",
            json!({ "clientToken": "reference-2", "name": "beta", "description": "first" }),
            json!({
                "clientToken": "reference-2",
                "name": "beta-renamed",
                "sseConfig": { "type": "KMS", "keyArn": KEY_ARN },
            }),
        ),
        (
            "replay of a token that is all punctuation",
            json!({ "clientToken": "::reference-3::", "name": "gamma" }),
            json!({ "clientToken": "::reference-3::", "name": "gamma" }),
        ),
    ];

    let mut first = Vec::new();
    for (case, body, _) in &rows {
        let (status, response) = create_reference_store(&router, body).await;
        let id = created_reference_store_id(case, status, &response);
        first.push((id, response));
    }

    for ((case, _, replay), (expected_id, expected_body)) in rows.iter().zip(&first) {
        let (status, body) = create_reference_store(&router, replay).await;
        let id = created_reference_store_id(case, status, &body);
        assert_eq!(
            &id, expected_id,
            "case {case:?}: a replayed clientToken must answer with the original store id, \
             got {body:?}"
        );
        for member in ["arn", "name", "description", "sseConfig", "creationTime"] {
            assert_eq!(
                body.get(member),
                expected_body.get(member),
                "case {case:?}: a replayed clientToken must answer with the original \
                 {member}, got {body:?}"
            );
        }
    }

    // A create that presents no token is deduped against nothing: each one is its own
    // store, even when every other member is identical.
    let untokened = json!({ "name": "no token at all" });
    let (status, body) = create_reference_store(&router, &untokened).await;
    let one = created_reference_store_id("no token, first call", status, &body);
    let (status, body) = create_reference_store(&router, &untokened).await;
    let two = created_reference_store_id("no token, second call", status, &body);
    assert_ne!(
        one, two,
        "case \"no token at all\": two creates carrying no clientToken must be two stores, \
         got {one} twice"
    );
}

#[tokio::test]
async fn an_unknown_reference_store_is_not_found() {
    let router = emulator();
    // One real reference store and one real sequence store exist, so the 404s below are
    // about the id, not about an empty registry.
    let (status, body) = create_reference_store(&router, &json!({ "name": "the only store" })).await;
    let existing = created_reference_store_id("the only store", status, &body);
    let (status, body) = create_sequence_store(&router, &json!({ "name": "a sequence store" })).await;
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
        let (status, body) = get_reference_store(&router, id).await;
        assert_eq!(
            status, 404,
            "case {id:?}: expected 404 from GetReferenceStore, got {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {id:?}: expected ResourceNotFoundException, got {body:?}"
        );
    }

    // The same separation the other way round: the reference store's id names no sequence
    // store.
    let (status, body) = call(
        &router,
        "GET",
        &format!("/sequencestore/{existing}"),
        None,
    )
    .await;
    assert_eq!(
        status, 404,
        "case \"a reference store id handed to GetSequenceStore\": expected 404, got {body:?}"
    );
}

#[tokio::test]
async fn reference_store_tags_read_back_through_the_tagging_path() {
    let router = emulator();
    // The tags a create carries live ON the record, so they are read back through the
    // ARN-addressed tagging path; the rows differ in how many tags the create carried.
    for (case, count) in [("no tags", 0usize), ("one tag", 1), ("three tags", 3)] {
        let (status, body) = create_reference_store(
            &router,
            &json!({ "name": case, "tags": tag_map(count), "clientToken": case }),
        )
        .await;
        created_reference_store_id(case, status, &body);
        let arn = body
            .get("arn")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: response carried no arn, got {body:?}"));

        let (status, listed) = list_tags(&router, arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListTagsForResource, got {listed:?}"
        );
        let expected = if count == 0 {
            json!({ "tags": {} })
        } else {
            json!({ "tags": tag_map(count) })
        };
        assert_members(case, "ListTagsForResource", &expected, &listed);
    }
}

#[tokio::test]
async fn too_many_tags_on_a_reference_store_are_refused() {
    let router = emulator();
    // The bound is MAX_TAGS, the tags-per-resource ceiling this service's tag-storing
    // operations share, so the row at the bound is accepted and the row one past it is
    // refused.
    for (case, count, expect_ok) in [
        ("at the tag bound", MAX_TAGS, true),
        ("one past the tag bound", MAX_TAGS + 1, false),
    ] {
        let (status, body) = create_reference_store(
            &router,
            &json!({ "name": format!("tags-{count}"), "tags": tag_map(count) }),
        )
        .await;
        if expect_ok {
            assert_eq!(status, 200, "case {case:?}: expected 200, got {body:?}");
        } else {
            assert_eq!(status, 400, "case {case:?}: expected 400, got {body:?}");
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {case:?}: expected ValidationException, got {body:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_name_or_description_outside_the_modelled_length_is_refused() {
    let router = emulator();
    // The modelled lengths are the contract the centralized walk enforces: the value AT
    // each published bound is accepted (asserted in the table above) and the one PAST it
    // is refused, as is the empty string the 1-character minimum excludes.
    let rows: Vec<(&str, Value)> = vec![
        (
            "a name one past the published bound",
            json!({ "name": "n".repeat(NAME_BOUND + 1) }),
        ),
        ("an empty name", json!({ "name": "" })),
        (
            "a description one past the published bound",
            json!({ "name": "described", "description": "d".repeat(DESCRIPTION_BOUND + 1) }),
        ),
        (
            "an empty description",
            json!({ "name": "described", "description": "" }),
        ),
        ("no name at all", json!({ "description": "nameless" })),
    ];
    for (case, body) in &rows {
        let (status, response) = create_reference_store(&router, body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from CreateReferenceStore, got {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {response:?}"
        );
    }
}
