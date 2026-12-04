// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the Glue asset type READ: `GetAssetType`.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is the HTTP behaviour and not a direct call into a handler.
//!
//! The rule under test: the asset types of the Data Catalog are the ones the catalog itself
//! DEFINES — "retrieves an asset type in Glue Data Catalog by its identifier" and "lists the
//! asset types defined in Glue Data Catalog" are the only two operations the model binds for
//! them, so no request writes one — and a read of one resolves the `Identifier` it is
//! addressed by in either form a client holds it in: the `AssetTypeName` the type is defined
//! under and the catalog-qualified `AssetTypeId` a read reports. An identifier this catalog
//! defines no asset type under is refused with the modelled `EntityNotFoundException`.
//!
//! The suites are tables whose rows differ along what the rule generalises over: the form and
//! length of the name, the number and keys of the forms, which of the two addressing forms the
//! read uses, and how a missing identifier misses.
//!
//! The defined types are seeded into the store, because the model binds no operation that
//! writes one: what a request can reach is the READ, which is what these suites drive.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::{AssetTypeEntry, ComAmazonawsGlueAwsglueState};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator_on, error_code, ok, qualified_asset_type_id};

/// The longest `AssetTypeName` the model accepts: "len 1..128"
/// (`smithy_query shape=AssetTypeName`), whose pattern `^(?![0-9_])\w+$|^_\w*[a-zA-Z0-9]\w*$`
/// is what the rows below keep to.
const MAX_NAME_LENGTH: usize = 128;

/// The widest identifier the model accepts: "len 1..256" on `AssetTypeId`
/// (`smithy_query shape=AssetTypeId`), which every identifier a read reports must sit inside.
const MAX_ASSET_TYPE_ID_LENGTH: usize = 256;

/// A name of exactly `length` characters that satisfies `AssetTypeName`'s pattern.
fn name_of_length(length: usize) -> String {
    let mut name = String::from("A");
    name.push_str(&"x".repeat(length - 1));
    name
}

/// Define `name` as an asset type of this catalog, over the `(form name, form type id)` pairs
/// given, and answer the name — which is the `AssetTypeId` the catalog addresses it by.
fn given_asset_type(
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
    forms: &[(&str, &str)],
) -> String {
    let state = engine.state::<ComAmazonawsGlueAwsglueState>();
    let mut store = state.lock();
    let mut defined: BTreeMap<String, String> = BTreeMap::new();
    for (form_name, form_type_id) in forms {
        defined.insert((*form_name).to_string(), (*form_type_id).to_string());
    }
    store.asset_types.insert(
        name.to_string(),
        AssetTypeEntry::new(name.to_string(), defined),
    );
    name.to_string()
}

/// The `GetAssetType` response for the asset type `identifier` names.
async fn get(router: &MultiServiceRouter, identifier: &str) -> Value {
    ok(router, "GetAssetType", &json!({ "Identifier": identifier })).await
}

/// The forms a read must report for the pairs an asset type was defined over: the modelled
/// `AssetTypeFormOutputMap`, each value an `AssetTypeFormOutput` naming the form type that
/// defines that form's schema (`smithy_query shape=AssetTypeFormOutput`).
fn expected_forms(forms: &[(&str, &str)]) -> Value {
    let mut map = serde_json::Map::new();
    for (form_name, form_type_id) in forms {
        map.insert(
            (*form_name).to_string(),
            json!({ "FormTypeId": form_type_id }),
        );
    }
    Value::Object(map)
}

/// One row of the read table: the case, the name the asset type is defined under, and the
/// `(form name, form type id)` pairs it is defined over.
type ReadRow<'a> = (&'a str, &'a str, Vec<(&'a str, &'a str)>);

/// RULE: a read reports the asset type the catalog defines, under its catalog-qualified id,
/// with its name and the form of every entry — and it resolves whichever of the two
/// addressing forms the request carries.
#[tokio::test]
async fn a_defined_asset_type_is_read_back_by_either_addressing_form() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(Arc::clone(&engine));

    let long_name = name_of_length(MAX_NAME_LENGTH);
    // (case, the name the type is defined under, the forms it is defined over)
    let rows: Vec<ReadRow<'_>> = vec![
        ("one form", "OrderAsset", vec![("Details", "OrderForm")]),
        (
            "two forms over two form types",
            "AuditedOrderAsset",
            vec![("Details", "OrderForm"), ("Audit", "AuditForm")],
        ),
        (
            "two forms over ONE form type",
            "TwiceFormedAsset",
            vec![("Primary", "OrderForm"), ("Secondary", "OrderForm")],
        ),
        (
            "a one-character name and a one-character form key",
            "A",
            vec![("f", "OrderForm")],
        ),
        (
            "a name and a form key carrying digits and underscores",
            "Order_Asset_2",
            vec![("details_2", "OrderForm")],
        ),
        (
            "a name starting with an underscore",
            "_internalAsset",
            vec![("Details", "AuditForm")],
        ),
        (
            "a name at the modelled length bound",
            long_name.as_str(),
            vec![("Details", "OrderForm")],
        ),
        ("no forms at all", "FormlessAsset", Vec::new()),
    ];

    for (case, name, forms) in &rows {
        let id = given_asset_type(&engine, name, forms);

        for (addressed, identifier) in [
            ("by the name it is defined under", id.clone()),
            (
                "by the catalog-qualified id a read reports",
                qualified_asset_type_id(&id),
            ),
        ] {
            let read = get(&router, &identifier).await;
            let reported = read
                .get("Id")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case}: the read must carry an Id, got {read}"));
            assert_eq!(
                reported,
                qualified_asset_type_id(&id),
                "case {case} addressed {addressed}: expected the catalog-qualified id, got \
                 {read}"
            );
            assert!(
                !reported.is_empty() && reported.chars().count() <= MAX_ASSET_TYPE_ID_LENGTH,
                "case {case}: the Id must satisfy AssetTypeId's length \
                 1..{MAX_ASSET_TYPE_ID_LENGTH}, got {reported:?}"
            );
            assert_eq!(
                read.get("Name").and_then(Value::as_str),
                Some(*name),
                "case {case} addressed {addressed}: expected the defined name, got {read}"
            );
            assert_eq!(
                read.get("Forms"),
                Some(&expected_forms(forms)),
                "case {case} addressed {addressed}: expected the defined forms, got {read}"
            );
        }

        // Reading it again reports the same identifier: the id is the record's identity, not
        // something minted per read.
        let again = get(&router, &id).await;
        assert_eq!(
            again.get("Id").and_then(Value::as_str),
            Some(qualified_asset_type_id(&id).as_str()),
            "case {case}: two reads of one asset type must report one identifier, got {again}"
        );
    }
}

/// RULE: an identifier this catalog defines no asset type under is refused with the modelled
/// `EntityNotFoundException` (HTTP 400).
///
/// The rows differ along how the identifier misses: never defined, a prefix of a defined
/// identifier, a defined identifier with one more character, a defined identifier recased,
/// and the identifier of a DIFFERENT resource kind.
#[tokio::test]
async fn reading_an_unknown_asset_type_is_refused() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(Arc::clone(&engine));
    let id = given_asset_type(&engine, "StoredAsset", &[("Details", "OrderForm")]);

    let truncated = &id[..id.len() - 1];
    let extended = format!("{id}0");
    let recased = id.to_uppercase();
    let rows: Vec<(&str, &str)> = [
        ("never defined", "no-such-asset-type"),
        ("a prefix of a defined identifier", truncated),
        ("a defined identifier with one more character", &extended),
        ("a defined identifier recased", &recased),
        ("the defined name lowercased", "storedasset"),
        ("the identifier of a form type", "OrderForm"),
    ]
    .into_iter()
    .filter(|(_, identifier)| *identifier != id.as_str())
    .collect();
    assert!(
        rows.len() >= 4,
        "case the miss table: expected at least four identifiers that miss, got {rows:?}"
    );

    for (case, identifier) in rows {
        let (status, body) =
            call(&router, "GetAssetType", &json!({ "Identifier": identifier })).await;
        assert_eq!(
            status, 400,
            "case {case}: expected 400 for {identifier:?}, got {status} with {body}"
        );
        assert!(
            error_code(&body).contains("EntityNotFoundException"),
            "case {case}: expected EntityNotFoundException for {identifier:?}, got {body}"
        );
    }

    // The identifier the catalog defines still resolves, so the misses above are misses and
    // not a broken lookup.
    let read = get(&router, &id).await;
    assert_eq!(
        read.get("Name").and_then(Value::as_str),
        Some("StoredAsset"),
        "case the defined identifier: expected the defined asset type, got {read}"
    );
}

/// RULE: a read of an asset type is REPORTING — two reads of one asset type answer the same
/// document, and a read never changes what a later read sees.
#[tokio::test]
async fn reading_an_asset_type_changes_nothing() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(Arc::clone(&engine));
    let id = given_asset_type(&engine, "OrderAsset", &[("Details", "OrderForm")]);

    let first = get(&router, &id).await;
    let listed_before = ok(&router, "ListAssetTypes", &json!({})).await;
    let second = get(&router, &id).await;
    let listed_after = ok(&router, "ListAssetTypes", &json!({})).await;

    assert_eq!(
        first, second,
        "two reads of one asset type must answer the same document, got {second}"
    );
    assert_eq!(
        listed_before, listed_after,
        "a read must leave the listing as it was, got {listed_after}"
    );
}
