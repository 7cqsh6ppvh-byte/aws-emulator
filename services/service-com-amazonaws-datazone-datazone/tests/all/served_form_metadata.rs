// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the metadata-form members the DataZone wire reports that this
//! checkout's Smithy model declares nowhere.
//!
//! Every case drives the service the way a client does — a real `restJson1` request through
//! the router, with only the response body as evidence — so a handler answering from a
//! hardcoded value instead of from the store would fail here.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one request:
//!
//! 1. Every metadata form an answer reports as an instance of a form TYPE carries, beside
//!    the members `FormOutput` declares (`smithy_query(query="shape",shape="FormOutput")`:
//!    `formName`/`typeName`/`typeRevision`/`content`), the RENDERING configuration of that
//!    type: how a client lays the form's fields out. No call of this model sets one
//!    on a form type (`smithy_query(query="shape",shape="CreateFormTypeInput")` declares
//!    `name`, `model`, `status`, `description` and the owning project, and nothing else), so
//!    every stored form type declares none and every form typed by one is reported with the
//!    all-defaults configuration — while a form naming no type has none to report. The rule
//!    is about a FORM, so it holds whichever operation reports one and whatever type it
//!    names — and an asset TYPE's form ENTRIES (`FormEntryOutput`:
//!    `typeName`/`typeRevision`/`required`) are no forms, so they carry no such block.
//! 2. A catalog listing of a published asset reports one form-metadata entry per metadata
//!    form the recorded snapshot carries — the form's name, the type it is an instance of
//!    and that type's rendering configuration, which is its reported form output without the
//!    content — and an empty list, never a missing member, for a published asset that
//!    carries no form.
//! 3. The entries belong to the listing REVISION they are read from: a listing is the
//!    record of the entity at a given time, so a later revision of the asset does not
//!    rewrite the metadata a recorded revision already reports.

use serde_json::{json, Value};

use crate::harness::Emulator;

/// The member a form's rendering configuration is reported under, and the configuration a
/// form of a stored form type carries: the one setting is `collapse`, and a form type that
/// declares no configuration leaves it at its default, so nothing is collapsed.
const RENDERING_CONFIG: &str = "renderingConfig";

fn all_defaults_config() -> Value {
    json!({ "collapse": false })
}

/// The member the served wire reports a published asset's form metadata under.
const ASSET_FORMS_METADATA: &str = "assetFormsMetadata";

/// The form type a case attaches a form of: created in the domain, so the form names a type
/// this store HOLDS rather than one the service defines.
const STORED_FORM_TYPE: &str = "probe_order_form";

/// One row: the `formsInput` an asset is created with. The rows differ along what the rules
/// generalise over — how many forms the asset carries, whether a form names a form type this
/// store holds, one the service defines or none at all, whether it pins the type's revision,
/// and whether its content is JSON, not JSON or absent.
struct FormCase {
    label: &'static str,
    forms: Value,
}

fn form_cases() -> Vec<FormCase> {
    vec![
        FormCase {
            label: "no form at all",
            forms: json!([]),
        },
        FormCase {
            label: "one form of a form type this domain holds",
            forms: json!([{
                "formName": STORED_FORM_TYPE,
                "typeIdentifier": STORED_FORM_TYPE,
                "content": "{\"orderId\":\"1\"}",
            }]),
        },
        FormCase {
            label: "one form of a type the service defines, revision pinned",
            forms: json!([{
                "formName": "RelationalTableForm",
                "typeIdentifier": "amazon.datazone.RelationalTableFormType",
                "typeRevision": "3",
                "content": "{\"columns\":[]}",
            }]),
        },
        FormCase {
            label: "three forms: a stored type, content that is not JSON, and no type",
            forms: json!([
                {
                    "formName": STORED_FORM_TYPE,
                    "typeIdentifier": STORED_FORM_TYPE,
                    "content": "{}",
                },
                { "formName": "PlainNote", "content": "not json" },
                { "formName": "_untyped" },
            ]),
        },
    ]
}

/// The `formsOutput` entries of `body`.
fn forms_output(case: &str, operation: &str, body: &Value) -> Vec<Value> {
    body.get("formsOutput")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?} ({operation}): expected a formsOutput list, got {body}")
        })
}

/// Rule 1 on one answer: every form it reports as an instance of a form type carries the
/// all-defaults rendering configuration beside the modelled members, which keep the values
/// the request set, and a form naming no type carries none.
fn assert_rendering_configs(case: &FormCase, operation: &str, body: &Value) {
    let reported = forms_output(case.label, operation, body);
    let requested = case.forms.as_array().cloned().unwrap_or_default();
    assert_eq!(
        reported.len(),
        requested.len(),
        "case {:?} ({operation}): expected {} form(s), got {reported:?}",
        case.label,
        requested.len()
    );
    for (form, requested) in reported.iter().zip(requested.iter()) {
        // The configuration belongs to the form's TYPE, so only a form naming one reports
        // it.
        let expected = requested.get("typeIdentifier").map(|_| all_defaults_config());
        assert_eq!(
            form.get(RENDERING_CONFIG),
            expected.as_ref(),
            "case {:?} ({operation}): expected rendering configuration {expected:?}, got \
             {form:?}",
            case.label
        );
        assert_eq!(
            form.get("formName"),
            requested.get("formName"),
            "case {:?} ({operation}): the form's own name must be unchanged, got {form:?}",
            case.label
        );
        assert_eq!(
            form.get("typeName"),
            requested.get("typeIdentifier"),
            "case {:?} ({operation}): the form's type must be unchanged, got {form:?}",
            case.label
        );
        assert_eq!(
            form.get("content"),
            requested.get("content"),
            "case {:?} ({operation}): the form's content must be unchanged, got {form:?}",
            case.label
        );
    }
}

/// The form metadata rule 2 says a listing of an asset reporting `forms` must carry: each
/// form output without its content.
fn expected_form_metadata(forms_output: &[Value]) -> Value {
    Value::Array(
        forms_output
            .iter()
            .map(|form| {
                let mut entry = form.as_object().cloned().unwrap_or_default();
                entry.remove("content");
                Value::Object(entry)
            })
            .collect(),
    )
}

/// The `assetFormsMetadata` of a `GetListing` answer.
fn listed_form_metadata(case: &str, body: &Value) -> Value {
    body.get("item")
        .and_then(|item| item.get("assetListing"))
        .and_then(|listing| listing.get(ASSET_FORMS_METADATA))
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the asset listing must carry {ASSET_FORMS_METADATA}, got {body}")
        })
}

/// Create the form type the cases attach a form of, so a form naming it names a type this
/// store holds.
async fn stored_form_type(dz: &Emulator, domain: &str, project: &str) {
    let created = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/form-types"),
            Some(json!({
                "name": STORED_FORM_TYPE,
                "owningProjectIdentifier": project,
                "model": { "smithy": format!("structure {STORED_FORM_TYPE} {{\n  orderId: String\n}}") },
            })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "creating the form type: expected 201, got {} {:?}",
        created.status, created.body
    );
}

/// RULE 1: whichever operation reports an asset's metadata forms — the create, a read, or a
/// new revision — every form carries the rendering configuration of its type.
#[tokio::test]
async fn every_operation_reporting_a_form_carries_its_types_rendering_configuration() {
    let dz = Emulator::new();
    let domain = dz.available_domain("form-rendering-domain").await;
    let project = dz.project(&domain, "form rendering owner").await;
    stored_form_type(&dz, &domain, &project).await;
    let assets_uri = format!("/v2/domains/{domain}/assets");

    for case in form_cases() {
        let created = dz
            .call(
                "POST",
                &assets_uri,
                Some(json!({
                    "name": format!("asset for {}", case.label),
                    "typeIdentifier": "amazon.datazone.RelationalTable",
                    "owningProjectIdentifier": project,
                    "formsInput": case.forms.clone(),
                })),
            )
            .await;
        assert_eq!(
            created.status, 201,
            "case {:?}: creating the asset: expected 201, got {} {:?}",
            case.label, created.status, created.body
        );
        assert_rendering_configs(&case, "CreateAsset", &created.body);

        let asset_uri = format!("{assets_uri}/{}", created.s("id"));
        let read = dz.call("GET", &asset_uri, None).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: reading the asset back: expected 200, got {} {:?}",
            case.label, read.status, read.body
        );
        assert_rendering_configs(&case, "GetAsset", &read.body);

        // The same rule on a NEW revision of the asset, which reports the forms the
        // revision request carried.
        let revised = dz
            .call(
                "POST",
                &format!("{asset_uri}/revisions"),
                Some(json!({
                    "name": format!("revised asset for {}", case.label),
                    "formsInput": case.forms.clone(),
                })),
            )
            .await;
        assert_eq!(
            revised.status, 200,
            "case {:?}: revising the asset: expected 200, got {} {:?}",
            case.label, revised.status, revised.body
        );
        assert_rendering_configs(&case, "CreateAssetRevision", &revised.body);

        // Every read-only form list is still a list, and carries nothing to render.
        assert_eq!(
            read.body.get("readOnlyFormsOutput"),
            Some(&json!([])),
            "case {:?}: readOnlyFormsOutput must stay an empty list, got {:?}",
            case.label,
            read.body.get("readOnlyFormsOutput")
        );
    }
}

/// RULE 1, the other side: an asset TYPE's form entries are not metadata forms — they name a
/// form type and whether it is required, with no form of their own — so no rendering
/// configuration is reported for them.
#[tokio::test]
async fn an_asset_types_form_entries_carry_no_rendering_configuration() {
    let dz = Emulator::new();
    let domain = dz.available_domain("form-entry-domain").await;
    let project = dz.project(&domain, "form entry owner").await;
    stored_form_type(&dz, &domain, &project).await;

    let created = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/asset-types"),
            Some(json!({
                "name": "ProbeTable",
                "owningProjectIdentifier": project,
                "formsInput": {
                    "order": {
                        "typeIdentifier": STORED_FORM_TYPE,
                        "typeRevision": "1",
                        "required": true,
                    },
                },
            })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "creating the asset type: expected 201, got {} {:?}",
        created.status, created.body
    );
    let entries = created
        .body
        .get("formsOutput")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(|| panic!("the asset type must report its form entries, got {:?}", created.body));
    assert!(
        !entries.is_empty(),
        "the asset type must report the entry it was created with, got {entries:?}"
    );
    for (name, entry) in &entries {
        assert_eq!(
            entry.get(RENDERING_CONFIG),
            None,
            "entry {name:?}: a form entry is no form, so it carries no rendering \
             configuration, got {entry:?}"
        );
    }
}

/// RULE 2: the listing of a published asset reports one metadata entry per form the snapshot
/// recorded, whichever revision of the listing is read.
#[tokio::test]
async fn a_published_assets_listing_reports_the_metadata_of_every_form_it_recorded() {
    let dz = Emulator::new();
    let domain = dz.available_domain("form-metadata-domain").await;
    let project = dz.project(&domain, "form metadata owner").await;
    stored_form_type(&dz, &domain, &project).await;
    let assets_uri = format!("/v2/domains/{domain}/assets");
    let change_sets_uri = format!("/v2/domains/{domain}/listings/change-set");

    for case in form_cases() {
        let created = dz
            .call(
                "POST",
                &assets_uri,
                Some(json!({
                    "name": format!("published asset for {}", case.label),
                    "typeIdentifier": "amazon.datazone.RelationalTable",
                    "owningProjectIdentifier": project,
                    "formsInput": case.forms.clone(),
                })),
            )
            .await;
        assert_eq!(
            created.status, 201,
            "case {:?}: creating the asset: expected 201, got {} {:?}",
            case.label, created.status, created.body
        );
        let expected = expected_form_metadata(&forms_output(case.label, "CreateAsset", &created.body));

        let published = dz
            .call(
                "POST",
                &change_sets_uri,
                Some(json!({
                    "entityIdentifier": created.s("id"),
                    "entityType": "ASSET",
                    "action": "PUBLISH",
                })),
            )
            .await;
        assert_eq!(
            published.status, 200,
            "case {:?}: publishing: expected 200, got {} {:?}",
            case.label, published.status, published.body
        );
        let listing_id = published.s("listingId");
        let listing_uri = format!("/v2/domains/{domain}/listings/{listing_id}");

        // The listing as the change set left it, before the publish the clock owes is due.
        let creating = dz.call("GET", &listing_uri, None).await;
        assert_eq!(
            listed_form_metadata(case.label, &creating.body),
            expected,
            "case {:?}: the recorded snapshot's form metadata, got {:?}",
            case.label,
            creating.body.get("item")
        );
        // And once the publish has landed, which records the catalog's own copy of the same
        // snapshot as a further revision.
        let active = dz.await_listing_status(&domain, &listing_id, "ACTIVE").await;
        assert_eq!(
            listed_form_metadata(case.label, &active.body),
            expected,
            "case {:?}: the landed publish reports the same form metadata, got {:?}",
            case.label,
            active.body.get("item")
        );
        // Every revision the listing has is addressable, and each reports the snapshot it
        // recorded.
        for revision in ["1", "2"] {
            let pinned = dz
                .call("GET", &format!("{listing_uri}?listingRevision={revision}"), None)
                .await;
            assert_eq!(
                (pinned.status, pinned.s("listingRevision").as_str()),
                (200, revision),
                "case {:?}: revision {revision} must be addressable, got {} {:?}",
                case.label,
                pinned.status,
                pinned.body
            );
            assert_eq!(
                listed_form_metadata(case.label, &pinned.body),
                expected,
                "case {:?}: revision {revision}'s form metadata, got {:?}",
                case.label,
                pinned.body.get("item")
            );
        }
    }
}

/// RULE 3: a listing records the entity AT A GIVEN TIME, so a later revision of the asset —
/// one attaching different forms — does not rewrite the metadata a recorded listing revision
/// reports.
#[tokio::test]
async fn a_later_asset_revision_does_not_rewrite_a_recorded_listings_form_metadata() {
    let dz = Emulator::new();
    let domain = dz.available_domain("form-metadata-snapshot-domain").await;
    let project = dz.project(&domain, "snapshot owner").await;
    stored_form_type(&dz, &domain, &project).await;

    let created = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/assets"),
            Some(json!({
                "name": "orders",
                "typeIdentifier": "amazon.datazone.RelationalTable",
                "owningProjectIdentifier": project,
                "formsInput": [{
                    "formName": STORED_FORM_TYPE,
                    "typeIdentifier": STORED_FORM_TYPE,
                    "content": "{\"orderId\":\"1\"}",
                }],
            })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "creating the asset: expected 201, got {} {:?}",
        created.status, created.body
    );
    let asset_id = created.s("id");
    let published_metadata =
        expected_form_metadata(&forms_output("the published asset", "CreateAsset", &created.body));

    let published = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/listings/change-set"),
            Some(json!({
                "entityIdentifier": asset_id,
                "entityType": "ASSET",
                "action": "PUBLISH",
            })),
        )
        .await;
    assert_eq!(
        published.status, 200,
        "publishing: expected 200, got {} {:?}",
        published.status, published.body
    );
    let listing_id = published.s("listingId");

    // A new revision of the asset attaches other forms entirely.
    let revised = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/assets/{asset_id}/revisions"),
            Some(json!({
                "name": "orders",
                "formsInput": [
                    { "formName": "AddedLater", "typeIdentifier": "CustomOwnership" },
                    { "formName": "AlsoAdded" },
                ],
            })),
        )
        .await;
    assert_eq!(
        revised.status, 200,
        "revising the asset: expected 200, got {} {:?}",
        revised.status, revised.body
    );
    let revised_metadata =
        expected_form_metadata(&forms_output("the revised asset", "CreateAssetRevision", &revised.body));
    assert_ne!(
        revised_metadata, published_metadata,
        "the fixture must change the asset's forms, got {revised_metadata:?}"
    );

    // The recorded revision still reports what it recorded, and the asset's own reader
    // reports the forms the asset carries now — each with its rendering configuration.
    let listed = dz
        .call(
            "GET",
            &format!("/v2/domains/{domain}/listings/{listing_id}?listingRevision=1"),
            None,
        )
        .await;
    assert_eq!(
        listed_form_metadata("the recorded revision", &listed.body),
        published_metadata,
        "a recorded listing revision reports the forms it recorded, got {:?}",
        listed.body.get("item")
    );
    let read = dz
        .call("GET", &format!("/v2/domains/{domain}/assets/{asset_id}"), None)
        .await;
    assert_eq!(
        expected_form_metadata(&forms_output("the asset now", "GetAsset", &read.body)),
        revised_metadata,
        "the asset reports the forms it carries now, got {:?}",
        read.body.get("formsOutput")
    );
}
