// SPDX-License-Identifier: CC0-1.0

//! A metadata form type and the asset types that REFERENCE it: what the reference holds up.
//!
//! The rule under test: a record another record still references cannot be deleted. "A form
//! type cannot be deleted if it is still referenced by an asset type" (`DeleteFormType`'s
//! own documentation), so while any asset type's forms declare a form type, the delete of
//! that form type is refused with the operation's modelled `ConflictException` at HTTP 400
//! and removes nothing: the form type still reads back with the schema its put stored. The
//! reference is the asset TYPE's declaration — an ASSET that merely carries a form of the
//! form type is an instance and not a declaration, so it holds nothing up. Once every
//! declaring asset type is gone, the same delete is served and the form type then resolves
//! to nothing.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: how many
//! asset types declare the form type, which form name each declares it under, how many other
//! forms each declares beside it, which address the delete names the form type by, and
//! whether assets of those asset types exist.
//!
//! The declaring asset types are seeded into the store, because the model binds no operation
//! that writes an asset type (see `crate::asset_types`); every other call goes over the wire
//! through the shared [`crate::wire`] harness.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Map, Value};
use service_com_amazonaws_glue_awsglue::state::{AssetTypeEntry, ComAmazonawsGlueAwsglueState};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator_on, error_code, error_message, ok, written_as_reported};

/// The error code the refusal is answered under: the `ConflictException` the operation
/// models, `smithy_query operation=DeleteFormType`.
const CONFLICT_CODE: &str = "ConflictException";

/// Register a form type and return the `Id` the catalog assigned it.
async fn put_form_type(router: &MultiServiceRouter, name: &str, schema: &str) -> String {
    ok(
        router,
        "PutFormType",
        &json!({ "Name": name, "Schema": schema }),
    )
    .await["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("PutFormType must report an Id for {name}"))
        .to_string()
}

/// Define `name` as an asset type of this catalog, declaring the `(form name, form type)`
/// pairs given.
fn given_asset_type(
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
    entries: &[(&str, &str)],
) {
    let state = engine.state::<ComAmazonawsGlueAwsglueState>();
    let mut store = state.lock();
    let mut declared: BTreeMap<String, String> = BTreeMap::new();
    for (form_name, form_type) in entries {
        declared.insert((*form_name).to_string(), (*form_type).to_string());
    }
    store.asset_types.insert(
        name.to_string(),
        AssetTypeEntry::new(name.to_string(), declared),
    );
}

/// Drop the asset type `name` from the store, which is how a declaration goes away with no
/// operation to write one.
fn drop_asset_type(engine: &Arc<engine::InMemoryEngine>, name: &str) {
    engine
        .state::<ComAmazonawsGlueAwsglueState>()
        .lock()
        .asset_types
        .remove(name);
}

/// The schema `GetFormType` reports for `identifier`, which must still resolve.
async fn read_schema(router: &MultiServiceRouter, identifier: &str) -> String {
    ok(router, "GetFormType", &json!({ "Identifier": identifier })).await["Schema"]
        .as_str()
        .unwrap_or_else(|| panic!("GetFormType must report a Schema for {identifier}"))
        .to_string()
}

/// `DeleteFormType` for `identifier`, as `(status, body)`.
async fn delete_form_type(router: &MultiServiceRouter, identifier: &str) -> (u16, Value) {
    call(
        router,
        "DeleteFormType",
        &json!({ "Identifier": identifier }),
    )
    .await
}

/// The message the refusal carries for a form type addressed as `addressed` that the asset
/// type `holder` declares: the sentence this surface words it with, carried as the JSON
/// document every refusal of the business-catalog surface puts on the wire.
fn conflict_message(addressed: &str, holder: &str) -> String {
    format!(
        "{{\"Message\":\"Metadata form type {addressed} cannot be deleted because it is \
         referenced by asset type {holder}.\"}}"
    )
}

/// Assert that `identifier` resolves to no form type: the miss `GetFormType` models.
async fn assert_read_misses(router: &MultiServiceRouter, case: &str, identifier: &str) {
    let (status, body) = call(router, "GetFormType", &json!({ "Identifier": identifier })).await;
    assert_eq!(
        status, 400,
        "case {case}: expected 400 reading {identifier:?}, got {status} with {body}"
    );
    assert!(
        error_code(&body).contains("EntityNotFoundException"),
        "case {case}: expected EntityNotFoundException for {identifier:?}, got {body}"
    );
}

/// One row: the asset types that declare the form type a delete addresses.
struct Row {
    case: &'static str,
    /// The form type the delete addresses.
    form_type: &'static str,
    /// Every asset type declaring it, in the order the catalog keys them.
    asset_types: &'static [&'static str],
    /// The form name each asset type declares it under.
    form_name: &'static str,
    /// How many further forms each asset type declares, all of another form type.
    other_forms: usize,
    /// Whether an asset of each asset type exists, carrying a form of the form type the
    /// delete addresses.
    with_asset: bool,
}

/// While an asset type declares the form type, the delete is refused — by either address
/// the form type answers to — and nothing is removed; once the declaring asset types are
/// gone, the very same delete is served.
#[tokio::test]
async fn a_form_type_an_asset_type_declares_cannot_be_deleted() {
    let rows = vec![
        Row {
            // The recorded shape: one asset type declaring the form type under one name.
            case: "one declaring asset type",
            form_type: "ConflictOne",
            asset_types: &["ConflictTypeA"],
            form_name: "primary",
            other_forms: 0,
            with_asset: false,
        },
        Row {
            case: "two declaring asset types",
            form_type: "ConflictTwo",
            asset_types: &["ConflictTypeB", "ConflictTypeC"],
            form_name: "details",
            other_forms: 1,
            with_asset: false,
        },
        Row {
            case: "three declaring asset types, under another form name",
            form_type: "ConflictThree",
            asset_types: &["ConflictTypeD", "ConflictTypeE", "ConflictTypeF"],
            form_name: "Retention_1",
            other_forms: 2,
            with_asset: false,
        },
        Row {
            case: "a declaring asset type with an asset that uses the form type",
            form_type: "ConflictFour",
            asset_types: &["ConflictTypeG"],
            form_name: "primary",
            other_forms: 1,
            with_asset: true,
        },
    ];

    for row in &rows {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let router = emulator_on(Arc::clone(&engine));
        let case = row.case;
        let schema = format!("structure {} {{ a: String }}", row.form_type);
        let identifier = put_form_type(&router, row.form_type, &schema).await;
        let other_schema = "structure ConflictOther { b: String }";
        let other = put_form_type(&router, "ConflictOther", other_schema).await;

        let mut assets: Vec<String> = Vec::new();
        for asset_type in row.asset_types {
            let mut entries: Vec<(&str, &str)> = vec![(row.form_name, identifier.as_str())];
            for index in 0..row.other_forms {
                let name: &'static str = match index {
                    0 => "other0",
                    _ => "other1",
                };
                entries.push((name, other.as_str()));
            }
            given_asset_type(&engine, asset_type, &entries);
            if row.with_asset {
                let asset = format!("{}-asset", asset_type.to_lowercase());
                ok(
                    &router,
                    "PutAsset",
                    &written_as_reported(&json!({
                        "Identifier": &asset,
                        "AssetTypeId": asset_type,
                        "Name": &asset,
                        "Forms": { "primary": { "FormTypeId": &identifier, "Content": "{}" } },
                    })),
                )
                .await;
                assets.push(asset);
            }
        }

        // The refusal names the asset type holding the reference — the first one the
        // catalog holds, which keys them by name — and carries no other part of the store.
        let holder = row
            .asset_types
            .iter()
            .min()
            .expect("every row declares at least one asset type");
        for addressed in [row.form_type, identifier.as_str()] {
            let (status, body) = delete_form_type(&router, addressed).await;
            assert_eq!(
                status, 400,
                "case {case}: the delete of a declared form type must be refused, got \
                 {status} with {body}"
            );
            assert!(
                error_code(&body).contains(CONFLICT_CODE),
                "case {case}: expected {CONFLICT_CODE} for {addressed:?}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                conflict_message(addressed, holder),
                "case {case}: unexpected refusal wording for {addressed:?}, got {body}"
            );
            // Refused, so nothing was removed.
            assert_eq!(
                read_schema(&router, &identifier).await,
                schema,
                "case {case}: a refused delete must leave the form type readable"
            );
        }

        // Nothing was rewritten either: every declaring asset type still reports the forms
        // it was defined over.
        for asset_type in row.asset_types {
            let read = ok(
                &router,
                "GetAssetType",
                &json!({ "Identifier": asset_type }),
            )
            .await;
            assert_eq!(
                read["Forms"][row.form_name]["FormTypeId"].as_str(),
                Some(identifier.as_str()),
                "case {case}: the refused delete must rewrite no asset type, got {read}"
            );
        }

        // Removing the declarations one at a time: the delete stays refused while ANY of
        // them stands, and is served once the last one is gone.
        for asset in &assets {
            ok(&router, "DeleteAsset", &json!({ "Identifier": asset })).await;
        }
        let mut remaining: Vec<&str> = row.asset_types.to_vec();
        while let Some(asset_type) = remaining.first().copied() {
            drop_asset_type(&engine, asset_type);
            remaining.remove(0);
            let (status, body) = delete_form_type(&router, &identifier).await;
            if remaining.is_empty() {
                assert_eq!(
                    status, 200,
                    "case {case}: with no declaration left the delete must be served, got \
                     {status} with {body}"
                );
            } else {
                assert_eq!(
                    status, 400,
                    "case {case}: {} declarations still stand, so the delete must be \
                     refused, got {status} with {body}",
                    remaining.len()
                );
                assert!(
                    error_code(&body).contains(CONFLICT_CODE),
                    "case {case}: expected {CONFLICT_CODE} while a declaration stands, got \
                     {body}"
                );
            }
        }

        // Served, so the form type is gone by either address, while the form type no row
        // addressed is untouched.
        assert_read_misses(&router, case, &identifier).await;
        assert_read_misses(&router, case, row.form_type).await;
        assert_eq!(
            read_schema(&router, &other).await,
            other_schema,
            "case {case}: the delete must leave every other form type in place"
        );
    }
}

/// An ASSET that carries a form of the form type is an instance and not a declaration, so it
/// holds nothing up: the delete is served while the asset stands, and the asset is left
/// exactly as its own put wrote it.
///
/// The rows differ along how many assets carry a form of the form type and how many forms
/// each of them carries.
#[tokio::test]
async fn an_asset_using_a_form_type_does_not_hold_the_delete_up() {
    // (case, how many assets carry a form of it, how many forms each asset carries)
    let cases: [(&str, usize, usize); 3] = [
        ("one asset carrying one form", 1, 1),
        ("one asset carrying two forms of it", 1, 2),
        ("three assets carrying one form each", 3, 1),
    ];

    for (case, asset_count, forms_each) in &cases {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let router = emulator_on(Arc::clone(&engine));
        let schema = "structure UsedForm { a: String }";
        let used = put_form_type(&router, "UsedForm", schema).await;
        let declared_schema = "structure DeclaredForm { b: String }";
        let declared = put_form_type(&router, "DeclaredForm", declared_schema).await;

        // The asset type declares ANOTHER form type, so the only reference to `used` is
        // through the assets.
        given_asset_type(&engine, "UsingType", &[("declared", declared.as_str())]);

        for index in 0..*asset_count {
            let mut asset_forms = Map::new();
            for form in 0..*forms_each {
                asset_forms.insert(
                    format!("carried{form}"),
                    json!({ "FormTypeId": &used, "Content": "{}" }),
                );
            }
            let asset = format!("using-asset-{index}");
            ok(
                &router,
                "PutAsset",
                &written_as_reported(&json!({
                    "Identifier": &asset,
                    "AssetTypeId": "UsingType",
                    "Name": &asset,
                    "Forms": Value::Object(asset_forms),
                })),
            )
            .await;
        }

        let (status, body) = delete_form_type(&router, &used).await;
        assert_eq!(
            status, 200,
            "case {case}: an asset's use of a form type must not hold the delete up, got \
             {status} with {body}"
        );
        assert_read_misses(&router, case, &used).await;

        // The assets are still there, and so is the form type the asset type declares.
        for index in 0..*asset_count {
            let asset = format!("using-asset-{index}");
            let read = ok(&router, "GetAsset", &json!({ "Identifier": &asset })).await;
            assert_eq!(
                read["AssetTypeId"].as_str(),
                Some("UsingType"),
                "case {case}: the using asset must be left in place, got {read}"
            );
        }
        assert_eq!(
            read_schema(&router, &declared).await,
            declared_schema,
            "case {case}: the declared form type must be untouched"
        );
    }
}
