// SPDX-License-Identifier: CC0-1.0

//! Which `ForwardWhenQueryArgProfileIsUnknown` a field-level encryption configuration is
//! STORED with, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! RULE: `QueryArgProfileConfig$ForwardWhenQueryArgProfileIsUnknown` ("Flag to set if you want
//! a request to be forwarded to the origin even if the profile specified by the field-level
//! encryption query argument, fle-profile, is unknown" —
//! `smithy_query(query="shape",shape="QueryArgProfileConfig")`) is a `@required` member of a
//! submitted query argument-profile section that the model gives no `@default`: the call that
//! submits the section answers with the boolean it submitted, and the RECORD is held forwarding
//! what that section cannot resolve — SET wherever the section maps at least one query argument
//! to a profile, and the submitted boolean wherever it maps nothing. The reading rule holds of
//! the stored record, so every reader answers it and a read-modify-write round trip of the
//! configuration is a fixed point.
//!
//! The sibling flag `ContentTypeProfileConfig$ForwardWhenContentTypeIsUnknown` is stored
//! exactly as submitted under every row, which is what scopes the reading rule to the query
//! argument-profile section's own flag.
//!
//! The rows differ along what the rule generalises over: how many query arguments the stated
//! section maps (none, one, two, three), both settings of the flag submitted for it, and both
//! settings of the content type section's own flag beside it — crossed with the call that
//! stores the section (`CreateFieldLevelEncryptionConfig`, `UpdateFieldLevelEncryptionConfig`).
//! Every row is read back through both configuration readers and through the summary the
//! listing carries.
//!
//! The harness (the router, the request helpers, the configuration writer and the profile every
//! mapping points at) is the configuration suites', reused rather than copied.

use crate::distribution_lifecycle::{emulator, Answer, Node};
use crate::field_level_encryption_config_lifecycle::{
    create_config, get_config, get_config_document, Config, ContentTypeMapping, QueryArgMapping,
    Section,
};
use crate::field_level_encryption_config_list::list_configs;
use crate::field_level_encryption_config_update::update_config;
use crate::field_level_encryption_profile_lifecycle::store_profile;

/// The content type the mapping beside every row covers: the one body layout field-level
/// encryption reads fields out of.
const FORM_CONTENT_TYPE: &str = "application/x-www-form-urlencoded";

/// How many query arguments one row's section maps.
const MAPPED: [usize; 4] = [0, 1, 2, 3];

/// Both settings of a submitted boolean.
const SETTINGS: [bool; 2] = [true, false];

/// The query argument names the mappings of a row map, in the order it maps them.
const QUERY_ARGS: [&str; 3] = ["fle-profile", "alt-profile", "profile&arg"];

/// What `ForwardWhenQueryArgProfileIsUnknown` the stored RECORD carries for a section that
/// submitted `flag` over `mapped` mappings: the flag is SET for a section that maps at least one
/// query argument to a profile, and the submitted setting for one that maps nothing.
///
/// Spelled out here rather than taken from the crate, so a changed rule fails this suite.
fn stored_flag(flag: bool, mapped: usize) -> bool {
    flag || mapped > 0
}

/// One row's configuration: a query argument section submitting `flag` over `mapped` mappings,
/// beside a content type section submitting `content_type_flag` and naming `profile`.
fn config(
    reference: &str,
    flag: bool,
    mapped: usize,
    content_type_flag: bool,
    profile: &str,
) -> Config {
    Config::new(
        &format!(
            "{mapped} mapped query arguments under a flag submitted {flag}, beside a content \
             type flag submitted {content_type_flag}"
        ),
        reference,
        Some("the configuration an emulator test submits"),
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
            content_type_flag,
            Some(vec![ContentTypeMapping::new(
                FORM_CONTENT_TYPE,
                Some(profile),
            )]),
        )),
    )
}

/// Assert that `node` — a serialised `FieldLevelEncryptionConfig` or the
/// `FieldLevelEncryptionSummary` that repeats the same two sections — reports both flags and the
/// mapping the stored configuration carries.
fn assert_sections(
    node: &Node,
    case: &str,
    context: &str,
    expected: bool,
    mapped: usize,
    content_type_flag: bool,
    raw: &str,
) {
    let flag = node.text_at("QueryArgProfileConfig/ForwardWhenQueryArgProfileIsUnknown");
    assert_eq!(
        flag,
        Some(expected.to_string().as_str()),
        "case {case:?} ({context}): expected ForwardWhenQueryArgProfileIsUnknown {expected}, \
         got {flag:?} in {raw}"
    );
    // The flag travels beside the mapping it is decided by, so both are read from the one
    // document: a configuration reported with the right flag over the wrong mapping would
    // otherwise pass.
    let quantity = node.text_at("QueryArgProfileConfig/QueryArgProfiles/Quantity");
    assert_eq!(
        quantity,
        Some(mapped.to_string().as_str()),
        "case {case:?} ({context}): expected QueryArgProfiles Quantity {mapped}, got \
         {quantity:?} in {raw}"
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
    // The sibling flag is the request's under every row, which is what scopes the rule to the
    // one member.
    let sibling = node.text_at("ContentTypeProfileConfig/ForwardWhenContentTypeIsUnknown");
    assert_eq!(
        sibling,
        Some(content_type_flag.to_string().as_str()),
        "case {case:?} ({context}): expected ForwardWhenContentTypeIsUnknown \
         {content_type_flag}, got {sibling:?} in {raw}"
    );
}

/// The `FieldLevelEncryptionConfig` inside one answer, whichever reader produced it.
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

/// The `FieldLevelEncryptionSummary` the listing carries for the configuration `id`.
fn summary_of<'a>(page: &'a Answer, id: &str, case: &str) -> &'a Node {
    page.root()
        .at("Items")
        .map(|items| items.children_named("FieldLevelEncryptionSummary"))
        .unwrap_or_default()
        .into_iter()
        .find(|summary| summary.text_at("Id") == Some(id))
        .unwrap_or_else(|| panic!("case {case:?}: no summary for {id} in {}", page.raw))
}

/// RULE: the create answers with the flag its request submitted, and every reader of the stored
/// record answers the flag that record is held with.
#[tokio::test]
async fn a_create_stores_the_flag_its_request_submitted() {
    let router = emulator();
    let profile = store_profile(&router, "fle-mapped-forwarding-profile").await;

    for mapped in MAPPED {
        for flag in SETTINGS {
            for content_type_flag in SETTINGS {
                let reference = format!("fle-mapped-{mapped}-{flag}-{content_type_flag}");
                let row = config(&reference, flag, mapped, content_type_flag, &profile);
                let case = row.case.clone();
                let expected = stored_flag(flag, mapped);

                let created = create_config(&router, &row.xml()).await;
                assert_eq!(
                    created.status, 201,
                    "case {case:?}: expected HTTP 201 from the create, got {} with {}",
                    created.status, created.raw
                );
                assert_sections(
                    configuration(&created, &case, "the create's answer"),
                    &case,
                    "the create's answer",
                    flag,
                    mapped,
                    content_type_flag,
                    &created.raw,
                );

                let id = created.root().text_at("Id").unwrap_or_default().to_string();
                let read = get_config(&router, &id).await;
                assert_eq!(
                    read.status, 200,
                    "case {case:?}: expected HTTP 200 from GetFieldLevelEncryption, got {} with \
                     {}",
                    read.status, read.raw
                );
                assert_sections(
                    configuration(&read, &case, "GetFieldLevelEncryption"),
                    &case,
                    "GetFieldLevelEncryption",
                    expected,
                    mapped,
                    content_type_flag,
                    &read.raw,
                );

                let document = get_config_document(&router, &id).await;
                assert_eq!(
                    document.status, 200,
                    "case {case:?}: expected HTTP 200 from GetFieldLevelEncryptionConfig, got {} \
                     with {}",
                    document.status, document.raw
                );
                assert_sections(
                    document.root(),
                    &case,
                    "GetFieldLevelEncryptionConfig",
                    expected,
                    mapped,
                    content_type_flag,
                    &document.raw,
                );

                let page = list_configs(&router, "").await;
                assert_sections(
                    summary_of(&page, &id, &case),
                    &case,
                    "ListFieldLevelEncryptionConfigs",
                    expected,
                    mapped,
                    content_type_flag,
                    &page.raw,
                );
            }
        }
    }
}

/// RULE: the update is answered and held under the same rule, and the readback is a FIXED POINT
/// — the document a client reads back, submitted again, is held with the same flag once more.
#[tokio::test]
async fn an_update_stores_the_submitted_flag_and_the_readback_is_a_fixed_point() {
    let router = emulator();
    let profile = store_profile(&router, "fle-mapped-forwarding-update-profile").await;

    for mapped in MAPPED {
        for flag in SETTINGS {
            let content_type_flag = mapped % 2 == 0;
            let reference = format!("fle-mapped-update-{mapped}-{flag}");
            let row = config(&reference, flag, mapped, content_type_flag, &profile);
            let case = row.case.clone();
            let expected = stored_flag(flag, mapped);

            let created = create_config(&router, &row.xml()).await;
            assert_eq!(
                created.status, 201,
                "case {case:?}: expected HTTP 201 from the create, got {} with {}",
                created.status, created.raw
            );
            let id = created.root().text_at("Id").unwrap_or_default().to_string();
            let mut version = created.header("etag").to_string();

            // The same section again, and then the section as the READ reported it: both are
            // answered with the flag the request submitted and held under the reading rule.
            let documents = [
                ("the document submitted again", row.clone(), flag),
                (
                    "the document the read reported",
                    config(&reference, expected, mapped, content_type_flag, &profile),
                    expected,
                ),
            ];
            for (context, document, submitted) in documents {
                let updated = update_config(&router, &id, &document.xml(), Some(&version)).await;
                assert_eq!(
                    updated.status, 200,
                    "case {case:?} ({context}): expected HTTP 200 from the update, got {} with {}",
                    updated.status, updated.raw
                );
                version = updated.header("etag").to_string();
                assert_sections(
                    configuration(&updated, &case, context),
                    &case,
                    context,
                    submitted,
                    mapped,
                    content_type_flag,
                    &updated.raw,
                );

                let document = get_config_document(&router, &id).await;
                assert_sections(
                    document.root(),
                    &case,
                    "the configuration read after that update",
                    expected,
                    mapped,
                    content_type_flag,
                    &document.raw,
                );
            }
        }
    }
}
