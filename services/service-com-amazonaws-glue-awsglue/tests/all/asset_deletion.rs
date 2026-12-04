// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `DeleteAsset`, the delete of the Glue asset slice `PutAsset` writes
//! and `GetAsset` reads back.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is the HTTP behaviour and not a direct call into a handler.
//!
//! The rule under test: a delete removes the ONE record its `Identifier` resolves to —
//! resolved the way the matching read resolves it, which for an asset is the `AssetId` its
//! put was addressed with — so a later read of that record misses while every other record,
//! and every record the deleted one merely REFERRED to, still reads back; and it reports no
//! miss, because the operation models no not-found error (`smithy_query
//! operation=DeleteAsset` lists `AccessDeniedException`, `ConcurrentModificationException`,
//! `InternalServiceException`, `InvalidInputException` and `ThrottlingException` and no
//! `EntityNotFoundException`, unlike `GetAsset`).
//!
//! The suites are tables whose rows differ along what the rule generalises over: the form
//! and length of the identifier, whether the deleted record carried glossary term
//! associations, and how an identifier misses.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, error_code, error_message, ok, written_as_reported};

/// The longest `Identifier` the model accepts: "len 1..1087" on `AssetId`
/// (`smithy_query operation=DeleteAsset`), whose pattern `^[a-zA-Z0-9\-\:\/\.\_\*]+$` is
/// what the rows below keep to.
const MAX_ASSET_ID_LENGTH: usize = 1087;

/// Register a form type and return the identifier the catalog assigned it.
async fn form_type(router: &MultiServiceRouter, name: &str) -> String {
    let stored = ok(
        router,
        "PutFormType",
        &json!({ "Name": name, "Schema": format!("structure {name} {{ note: String }}") }),
    )
    .await;
    stored
        .get("Id")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("PutFormType must report an Id, got {stored}"))
        .to_string()
}

/// The identifier of an asset type for an asset to be an instance of: the model binds no
/// operation that writes one, so `PutAsset` stores it as sent (`src/ops/put_asset.rs`).
fn asset_type(name: &str) -> String {
    name.to_string()
}

/// Store an asset under `identifier`, an instance of `asset_type_id`.
///
/// The `Name` is the identifier's leading characters: `AssetName`'s length is "1..256"
/// (`smithy_query operation=PutAsset`) while `AssetId`'s is "1..1087", so an identifier at
/// its own bound is no name.
async fn put_asset(router: &MultiServiceRouter, identifier: &str, asset_type_id: &str) {
    let name: String = identifier.chars().take(256).collect();
    ok(
        router,
        "PutAsset",
        &written_as_reported(&json!({
            "Identifier": identifier,
            "AssetTypeId": asset_type_id,
            "Name": name,
            "Forms": {},
        })),
    )
    .await;
}

/// Delete the asset `identifier` names, asserting the modelled 200 and the empty response.
async fn delete_asset(router: &MultiServiceRouter, case: &str, identifier: &str) {
    let (status, body) = call(router, "DeleteAsset", &json!({ "Identifier": identifier })).await;
    assert_eq!(
        status, 200,
        "case {case}: DeleteAsset of {identifier:?} must answer 200, got {status} with {body}"
    );
    assert!(
        body.is_null() || body.as_object().is_some_and(Map::is_empty),
        "case {case}: DeleteAssetResponse models no members, got {body}"
    );
}

/// Assert `identifier` resolves to no asset: 400 `EntityNotFoundException`, worded the one
/// way this service's asset surface words that miss.
async fn assert_asset_misses(router: &MultiServiceRouter, case: &str, identifier: &str) {
    let (status, body) = call(router, "GetAsset", &json!({ "Identifier": identifier })).await;
    assert_eq!(
        status, 400,
        "case {case}: expected 400 reading the deleted asset {identifier:?}, got {status} with \
         {body}"
    );
    assert!(
        error_code(&body).contains("EntityNotFoundException"),
        "case {case}: expected EntityNotFoundException for {identifier:?}, got {body}"
    );
    // The refusal's `Message` member, pinned exactly: this surface's refusal text is itself
    // a JSON document carrying the sentence under a `Message` key, with the identifier from
    // the request as its one variable part.
    assert_eq!(
        error_message(&body),
        format!(r#"{{"Message":"Asset not found: {identifier}"}}"#),
        "case {case}: expected the asset surface's own miss wording, got {body}"
    );
}

// ---------------------------------------------------------------------------
// DeleteAsset
// ---------------------------------------------------------------------------

/// A delete removes the asset its `Identifier` names and nothing else: a read of it then
/// misses, every other asset still reads back, and the records it merely referred to — the
/// form types its forms named and every glossary term its association named — are untouched.
#[tokio::test]
async fn deleting_an_asset_removes_only_the_one_it_names() {
    let router = emulator();
    let form = form_type(&router, "DeleteForm").await;
    let asset_type_id = asset_type("DeletedAssetType");
    let glossary = ok(
        &router,
        "CreateGlossary",
        &json!({ "Name": "DeletionGlossary" }),
    )
    .await;
    let glossary_id = glossary
        .get("Id")
        .and_then(Value::as_str)
        .expect("CreateGlossary must mint an Id")
        .to_string();

    let longest = "a".repeat(MAX_ASSET_ID_LENGTH);
    // (case, identifier, how many glossary terms the asset is associated with)
    let rows: Vec<(&str, String, usize)> = vec![
        (
            "the shape a lifecycle client stores",
            "order-1".to_string(),
            0,
        ),
        ("a one-character identifier", "a".to_string(), 1),
        (
            "an identifier carrying every character class the pattern allows",
            "Order-2:v1/p.0_x*".to_string(),
            2,
        ),
        ("an identifier at the modelled length bound", longest, 0),
    ];

    // A bystander, to prove each delete is scoped to the asset it names.
    put_asset(&router, "bystander", &asset_type_id).await;

    // Every row is stored FIRST, so each delete runs against a store holding several
    // assets and has to reach exactly one of them.
    let mut associated: Vec<(usize, Vec<String>)> = Vec::new();
    for (index, (case, identifier, term_count)) in rows.iter().enumerate() {
        put_asset(&router, identifier, &asset_type_id).await;
        let mut terms: Vec<String> = Vec::new();
        for term_index in 0..*term_count {
            let created = ok(
                &router,
                "CreateGlossaryTerm",
                &json!({
                    "GlossaryIdentifier": &glossary_id,
                    "Name": format!("Term{index}_{term_index}"),
                }),
            )
            .await;
            terms.push(
                created
                    .get("Id")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| panic!("case {case}: CreateGlossaryTerm must mint an Id"))
                    .to_string(),
            );
        }
        if !terms.is_empty() {
            ok(
                &router,
                "AssociateGlossaryTerms",
                &json!({ "AssetIdentifier": identifier, "GlossaryTermIdentifiers": &terms }),
            )
            .await;
        }
        associated.push((index, terms));
    }

    for ((case, identifier, _), (_, terms)) in rows.iter().zip(associated.iter()) {
        // The record is there to begin with, so the miss asserted below is the delete's
        // doing.
        let read = ok(&router, "GetAsset", &json!({ "Identifier": identifier })).await;
        assert_eq!(
            read.get("Id").and_then(Value::as_str),
            Some(identifier.as_str()),
            "case {case}: the asset must be readable before the delete, got {read}"
        );

        delete_asset(&router, case, identifier).await;
        assert_asset_misses(&router, case, identifier).await;

        // The records the deleted asset merely referred to are untouched: the form type its
        // forms named, and every glossary term its association named.
        let form_read = ok(&router, "GetFormType", &json!({ "Identifier": &form })).await;
        assert_eq!(
            form_read.get("Id").and_then(Value::as_str),
            Some(form.as_str()),
            "case {case}: the form type must survive the asset's delete, got {form_read}"
        );
        for term in terms {
            let term_read = ok(&router, "GetGlossaryTerm", &json!({ "Identifier": term })).await;
            assert_eq!(
                term_read.get("Id").and_then(Value::as_str),
                Some(term.as_str()),
                "case {case}: the glossary term must survive the asset's delete, got {term_read}"
            );
        }

        // A put under the freed identifier stores the asset afresh — the delete freed the
        // identifier, it did not latch it — and the fresh record carries no association,
        // because the association surface is the only writer of one.
        put_asset(&router, identifier, &asset_type_id).await;
        let reborn = ok(&router, "GetAsset", &json!({ "Identifier": identifier })).await;
        assert_eq!(
            reborn.get("Id").and_then(Value::as_str),
            Some(identifier.as_str()),
            "case {case}: a put after the delete must store the asset afresh, got {reborn}"
        );
        assert_eq!(
            reborn.get("GlossaryTerms").and_then(Value::as_array),
            Some(&Vec::new()),
            "case {case}: a freshly stored asset carries no glossary term, got {reborn}"
        );
    }

    // Nothing any delete did reached the asset it did not name.
    let bystander = ok(&router, "GetAsset", &json!({ "Identifier": "bystander" })).await;
    assert_eq!(
        bystander.get("Id").and_then(Value::as_str),
        Some("bystander"),
        "case bystander: a delete must leave every other asset in place, got {bystander}"
    );
}

/// A delete for an identifier this account holds no asset under is SERVED: this operation
/// models no not-found error, so the caller that asks for the state the store is already in
/// is answered as though the delete had happened, and nothing is removed.
///
/// The rows differ along how the identifier misses: never stored, a prefix of a stored one,
/// a stored one with one more character, a stored one recased, an already deleted asset,
/// and the identifier of a resource of another kind.
#[tokio::test]
async fn deleting_an_asset_the_store_does_not_hold_is_served() {
    let router = emulator();
    let form = form_type(&router, "KeptForm").await;
    let asset_type_id = asset_type("KeptAssetType");
    put_asset(&router, "kept-asset", &asset_type_id).await;
    // An asset stored and then deleted, so one row names an address that WAS live.
    put_asset(&router, "gone-asset", &asset_type_id).await;
    delete_asset(&router, "the asset deleted up front", "gone-asset").await;

    let rows: Vec<(&str, String)> = vec![
        ("never stored", "no-such-asset".to_string()),
        ("a prefix of a stored identifier", "kept-asse".to_string()),
        (
            "a stored identifier with one more character",
            "kept-asset0".to_string(),
        ),
        ("a stored identifier recased", "Kept-Asset".to_string()),
        ("an already deleted asset", "gone-asset".to_string()),
        ("the identifier of an asset type", asset_type_id.clone()),
        ("the identifier of a form type", form.clone()),
        (
            "an identifier at the modelled length bound",
            "z".repeat(MAX_ASSET_ID_LENGTH),
        ),
    ];
    // No row may name the one asset the store holds, or it would assert a delete that
    // happened rather than one that resolved to nothing.
    for (case, identifier) in &rows {
        assert_ne!(
            identifier, "kept-asset",
            "case {case}: the row must name an identifier the store does not hold"
        );
    }

    for (case, identifier) in &rows {
        delete_asset(&router, case, identifier).await;
        // Repeating it answers the same way: the delete of something absent is not a state
        // change that a second call could fail on.
        delete_asset(&router, case, identifier).await;
    }

    // Nothing was removed by any of those calls: the asset the store does hold is still
    // readable, and so is the form type a row addressed.
    let kept = ok(&router, "GetAsset", &json!({ "Identifier": "kept-asset" })).await;
    assert_eq!(
        kept.get("Id").and_then(Value::as_str),
        Some("kept-asset"),
        "case the stored asset: a delete that resolved to nothing must remove nothing, got {kept}"
    );
    let kept_form = ok(&router, "GetFormType", &json!({ "Identifier": &form })).await;
    assert_eq!(
        kept_form.get("Id").and_then(Value::as_str),
        Some(form.as_str()),
        "case the stored form type: an asset delete must not reach a form type, got {kept_form}"
    );
}
