// SPDX-License-Identifier: CC0-1.0

//! The forwarding flag a field-level encryption configuration DECLARES is the one every call
//! that reports the configuration answers, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! RULE: `QueryArgProfileConfig$ForwardWhenQueryArgProfileIsUnknown` ("Flag to set if you want a
//! request to be forwarded to the origin even if the profile specified by the field-level
//! encryption query argument, fle-profile, is unknown") is a `@required` boolean of the section
//! the request states, with no `@default` in the model
//! (`smithy_query(query="shape",shape="QueryArgProfileConfig,FieldLevelEncryptionConfig")`): the
//! boolean the request declares is the one the call that submitted it answers — the create's own
//! body and the answer of an `UpdateFieldLevelEncryptionConfig` — while the RECORD behind them is
//! held forwarding what the section it states cannot resolve, so every reader of the stored
//! record (`GetFieldLevelEncryption`, `GetFieldLevelEncryptionConfig`, the
//! `FieldLevelEncryptionSummary` a listing carries) reports the flag SET for a section that maps
//! a query argument to a profile and the declared boolean for a section that maps NOTHING
//! ([`stored_flag`]). Only a configuration that states no section at all carries a section the
//! service supplies, which is a different rule
//! (`field_level_encryption_supplied_query_arg_section.rs` pins it).
//!
//! The rows differ along what the rule generalises over: both settings of the submitted flag,
//! crossed with how many query arguments the section beside the flag maps (none, one, two,
//! three) — the dimension that separates what the submitting call answers from what the record
//! is held with. Each row is then UPDATED with the opposite setting over the same mapping, which
//! shows the update's answer is the document it submitted and the record moves with it.
//!
//! The harness (the router, the request helpers, the configuration writer and the profile every
//! mapping points at) is the configuration suites', reused rather than copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{emulator, Answer, Node};
use crate::field_level_encryption_config_lifecycle::{
    create_config, get_config, get_config_document, Config, ContentTypeMapping, QueryArgMapping,
    Section,
};
use crate::field_level_encryption_config_list::list_configs;
use crate::field_level_encryption_config_update::update_config;
use crate::field_level_encryption_profile_lifecycle::store_profile;

/// The content type every row's sibling section covers: the one body layout field-level
/// encryption reads fields out of.
const FORM_CONTENT_TYPE: &str = "application/x-www-form-urlencoded";

/// The query argument names a row maps, in the order it maps them.
const QUERY_ARGS: [&str; 3] = ["fle-profile", "alt-profile", "profile&arg"];

/// How many query arguments one row's section maps.
const MAPPED: [usize; 4] = [0, 1, 2, 3];

/// Both settings of a required boolean.
const SETTINGS: [bool; 2] = [true, false];

/// What `ForwardWhenQueryArgProfileIsUnknown` every READER of the stored record reports for a
/// section that declared `declared` over `mapped` mappings: the flag is SET for a section that
/// maps at least one query argument to a profile, and the declared boolean for one that maps
/// nothing.
///
/// Spelled out here rather than taken from the crate, so a changed rule fails this suite.
fn stored_flag(declared: bool, mapped: usize) -> bool {
    declared || mapped > 0
}

/// The configuration one row submits: a query argument section declaring `flag` over `mapped`
/// mappings, beside a content type section that names `profile` so the configuration names a
/// profile in every row (`QueryArgProfileEmpty`, 400, otherwise).
fn config(reference: &str, flag: bool, mapped: usize, profile: &str) -> Config {
    Config::new(
        &format!("ForwardWhenQueryArgProfileIsUnknown {flag} over {mapped} mapped query arguments"),
        reference,
        Some("a configuration an emulator test submits"),
        Some(Section::new(
            flag,
            Some(
                QUERY_ARGS
                    .iter()
                    .take(mapped)
                    .map(|query_arg| QueryArgMapping::new(query_arg, profile))
                    .collect(),
            ),
        )),
        Some(Section::new(
            false,
            Some(vec![ContentTypeMapping::new(
                FORM_CONTENT_TYPE,
                Some(profile),
            )]),
        )),
    )
}

/// Assert that `node` — a serialised `FieldLevelEncryptionConfig` or the
/// `FieldLevelEncryptionSummary` that repeats the same section — reports `declared` beside the
/// `mapped` mappings the request submitted.
///
/// The flag is asserted BESIDE the mapping count, so an answer reporting the right flag over a
/// mapping it lost, or the supplied section in place of the submitted one, fails here.
fn assert_declared(node: &Node, case: &str, context: &str, declared: bool, mapped: usize, raw: &str) {
    let flag = node.text_at("QueryArgProfileConfig/ForwardWhenQueryArgProfileIsUnknown");
    assert_eq!(
        flag,
        Some(declared.to_string().as_str()),
        "case {case:?} ({context}): expected ForwardWhenQueryArgProfileIsUnknown {declared}, got \
         {flag:?} in {raw}"
    );
    let quantity = node.text_at("QueryArgProfileConfig/QueryArgProfiles/Quantity");
    assert_eq!(
        quantity,
        Some(mapped.to_string().as_str()),
        "case {case:?} ({context}): expected QueryArgProfiles Quantity {mapped}, got {quantity:?} \
         in {raw}"
    );
    let listed = node
        .at("QueryArgProfileConfig/QueryArgProfiles/Items")
        .map(|items| items.children_named("QueryArgProfile"))
        .unwrap_or_default();
    assert_eq!(
        listed.len(),
        mapped,
        "case {case:?} ({context}): expected {mapped} QueryArgProfile entries, got {} in {raw}",
        listed.len()
    );
}

/// The `FieldLevelEncryptionConfig` one answer carries, whichever reader produced it.
fn configuration<'a>(answer: &'a Answer, case: &str, context: &str) -> &'a Node {
    answer
        .root()
        .descendant("FieldLevelEncryptionConfig")
        .unwrap_or_else(|| {
            panic!(
                "case {case:?} ({context}): expected a FieldLevelEncryptionConfig in {}",
                answer.raw
            )
        })
}

/// The `FieldLevelEncryptionSummary` a listing carries for the configuration `id`.
fn summary_of<'a>(page: &'a Answer, id: &str, case: &str) -> &'a Node {
    page.root()
        .at("Items")
        .map(|items| items.children_named("FieldLevelEncryptionSummary"))
        .unwrap_or_default()
        .into_iter()
        .find(|summary| summary.text_at("Id") == Some(id))
        .unwrap_or_else(|| panic!("case {case:?}: no summary for {id} in {}", page.raw))
}

/// Create `row` and report its id and the version token the create handed back.
async fn created(router: &MultiServiceRouter, row: &Config) -> (String, String, Answer) {
    let answer = create_config(router, &row.xml()).await;
    assert_eq!(
        answer.status, 201,
        "case {:?}: expected HTTP 201 from CreateFieldLevelEncryptionConfig, got {} with {}",
        row.case, answer.status, answer.raw
    );
    let id = answer.root().text_at("Id").unwrap_or_default().to_string();
    assert!(
        !id.is_empty(),
        "case {:?}: the create must mint an id, got {}",
        row.case,
        answer.raw
    );
    let etag = answer.header("etag").to_string();
    assert!(
        !etag.is_empty(),
        "case {:?}: the create must hand back a version token, got {}",
        row.case,
        answer.raw
    );
    (id, etag, answer)
}

/// RULE: the create echoes the declared flag and every reader of the stored record reports the
/// flag that record is held with.
#[tokio::test]
async fn every_reader_reports_the_declared_query_arg_forwarding_flag() {
    let router = emulator();
    let profile = store_profile(&router, "fle-declared-flag-profile").await;

    for mapped in MAPPED {
        for declared in SETTINGS {
            let row = config(
                &format!("fle-declared-{mapped}-{declared}"),
                declared,
                mapped,
                &profile,
            );
            let case = row.case.clone();
            let (id, _etag, create) = created(&router, &row).await;
            assert_declared(
                configuration(&create, &case, "the create's answer"),
                &case,
                "the create's answer",
                declared,
                mapped,
                &create.raw,
            );

            let read = get_config(&router, &id).await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: expected HTTP 200 from GetFieldLevelEncryption, got {} with {}",
                read.status, read.raw
            );
            assert_declared(
                configuration(&read, &case, "GetFieldLevelEncryption"),
                &case,
                "GetFieldLevelEncryption",
                stored_flag(declared, mapped),
                mapped,
                &read.raw,
            );

            let document = get_config_document(&router, &id).await;
            assert_eq!(
                document.status, 200,
                "case {case:?}: expected HTTP 200 from GetFieldLevelEncryptionConfig, got {} \
                 with {}",
                document.status, document.raw
            );
            assert_declared(
                document.root(),
                &case,
                "GetFieldLevelEncryptionConfig",
                stored_flag(declared, mapped),
                mapped,
                &document.raw,
            );

            let page = list_configs(&router, "").await;
            assert_eq!(
                page.status, 200,
                "case {case:?}: expected HTTP 200 from ListFieldLevelEncryptionConfigs, got {} \
                 with {}",
                page.status, page.raw
            );
            assert_declared(
                summary_of(&page, &id, &case),
                &case,
                "ListFieldLevelEncryptionConfigs",
                stored_flag(declared, mapped),
                mapped,
                &page.raw,
            );
        }
    }
}

/// RULE, as a change: an update that declares the OPPOSITE setting over the very same mapping
/// answers with the setting it declared and moves the record with it.
#[tokio::test]
async fn an_update_moves_the_declared_flag_over_the_same_mapping() {
    let router = emulator();
    let profile = store_profile(&router, "fle-declared-flag-update-profile").await;

    for mapped in MAPPED {
        for declared in SETTINGS {
            let reference = format!("fle-declared-update-{mapped}-{declared}");
            let row = config(&reference, declared, mapped, &profile);
            let case = row.case.clone();
            let (id, etag, _create) = created(&router, &row).await;

            let flipped = config(&reference, !declared, mapped, &profile);
            let updated = update_config(&router, &id, &flipped.xml(), Some(&etag)).await;
            assert_eq!(
                updated.status, 200,
                "case {case:?}: expected HTTP 200 from UpdateFieldLevelEncryptionConfig, got {} \
                 with {}",
                updated.status, updated.raw
            );
            assert_declared(
                configuration(&updated, &case, "the update's answer"),
                &case,
                "the update's answer",
                !declared,
                mapped,
                &updated.raw,
            );

            let document = get_config_document(&router, &id).await;
            assert_declared(
                document.root(),
                &case,
                "GetFieldLevelEncryptionConfig after the update",
                stored_flag(!declared, mapped),
                mapped,
                &document.raw,
            );

            let page = list_configs(&router, "").await;
            assert_declared(
                summary_of(&page, &id, &case),
                &case,
                "ListFieldLevelEncryptionConfigs after the update",
                stored_flag(!declared, mapped),
                mapped,
                &page.raw,
            );
        }
    }
}
