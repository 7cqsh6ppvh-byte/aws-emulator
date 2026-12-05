// SPDX-License-Identifier: CC0-1.0

//! Every projection of a stored field-level encryption configuration reports the query
//! argument-profile forwarding posture the request SUBMITTED — including a configuration that
//! states no content type-profile section at all.
//!
//! RULE: `QueryArgProfileConfig$ForwardWhenQueryArgProfileIsUnknown` is a `@required` boolean
//! the model gives no `@default` — "Flag to set if you want
//! a request to be forwarded to the origin even if the profile specified by the field-level
//! encryption query argument, fle-profile, is unknown"
//! (`smithy_query(query="shape",shape="QueryArgProfileConfig")`) — so the boolean a stated
//! section carries is the boolean the create's own answer and the update's answer report, while
//! the RECORD those calls leave behind is held forwarding what the section it states cannot
//! resolve: `GetFieldLevelEncryption`, `GetFieldLevelEncryptionConfig` and every
//! `FieldLevelEncryptionSummary` the listing carries report the flag SET for a section that maps
//! at least one query argument to a profile ([`reported_posture`]). The posture is a property of
//! the query argument section ALONE: nothing else about the submitted
//! configuration moves it, so a configuration that states no `ContentTypeProfileConfig` — which
//! is stored carrying the content type-profile mapping the service supplies — is answered and
//! read back just as one that states both sections is.
//!
//! WHAT the rows span is what the rule generalises over: both settings of the flag, crossed
//! with whether the configuration states a `ContentTypeProfileConfig` at all (left out, stated
//! fail-closed naming a profile, stated fail-open naming none) and with how many query
//! arguments its own mapping maps (one, two). The sibling suites table the SPELLING of the
//! document (`crate::field_level_encryption_submitted_flag_spelling`) and both sections' flags
//! together over configurations that always state both
//! (`crate::field_level_encryption_flag_round_trip`); the dimension tabled here is the section
//! the configuration LEAVES OUT, over every reader of the stored record.
//!
//! `ContentTypeProfileConfig$ForwardWhenContentTypeIsUnknown` is asserted beside it: "If true,
//! content is forwarded without being encrypted when the content type is unknown. If false (the
//! default), an error is returned if the content type is unknown"
//! (`smithy_query(query="doc",shape="ContentTypeProfileConfig",member="ForwardWhenContentTypeIsUnknown")`),
//! so a stated section reports the boolean it submitted and one the request left out reports the
//! documented default.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and serialization — the same path a
//! client takes. The wire harness is [`crate::distribution_lifecycle`]'s, the configuration
//! document, its readers, its listing and its update are the configuration suites' own helpers,
//! and the profile every mapping points at is stored through the profile suite's create —
//! reused rather than copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{emulator, Answer, Node};
use crate::field_level_encryption_config_lifecycle::{
    create_config, get_config, get_config_document, is_config_id, Config, ContentTypeMapping,
    QueryArgMapping, Section,
};
use crate::field_level_encryption_config_list::list_configs;
use crate::field_level_encryption_config_update::update_config;
use crate::field_level_encryption_profile_lifecycle::store_profile;

/// The query argument names a row maps, in the order it maps them.
const QUERY_ARGS: [&str; 2] = ["fle-profile", "alt-profile"];

/// The content type a row that STATES a content type-profile section covers.
const COVERED_CONTENT_TYPE: &str = "application/x-www-form-urlencoded";

/// `ForwardWhenContentTypeIsUnknown` for a configuration that states no content type-profile
/// section: the documented default of that member, which is what the supplied mapping carries.
const SUPPLIED_CONTENT_TYPE_FORWARDING: bool = false;

/// How one row states its content type-profile section.
#[derive(Clone, Copy, Debug)]
enum ContentType {
    /// The whole `ContentTypeProfileConfig` is left out of the document.
    LeftOut,
    /// The section is stated, with `ForwardWhenContentTypeIsUnknown` set as the flag says and a
    /// mapping that names the profile (`true`) or names none at all (`false`).
    Stated { forwarding: bool, names_profile: bool },
}

/// One row: the posture the query argument section declares, how many query arguments it maps,
/// and how the row states the sibling section.
#[derive(Clone, Copy, Debug)]
struct Row {
    case: &'static str,
    declared: bool,
    mapped: usize,
    content_type: ContentType,
}

/// The rows every assertion below runs over.
///
/// Each row maps at least one query argument naming a stored profile, because a configuration
/// that names no profile in either section is refused (`QueryArgProfileEmpty`, 400) and the rows
/// that state no content type section name one nowhere else.
const ROWS: &[Row] = &[
    Row {
        case: "the flag ON over one mapping, with no content type section at all",
        declared: true,
        mapped: 1,
        content_type: ContentType::LeftOut,
    },
    Row {
        case: "the flag OFF over one mapping, with no content type section at all",
        declared: false,
        mapped: 1,
        content_type: ContentType::LeftOut,
    },
    Row {
        case: "the flag ON over two mappings, with no content type section at all",
        declared: true,
        mapped: 2,
        content_type: ContentType::LeftOut,
    },
    Row {
        case: "the flag OFF over two mappings, with no content type section at all",
        declared: false,
        mapped: 2,
        content_type: ContentType::LeftOut,
    },
    Row {
        case: "the flag ON beside a fail-closed content type section naming the profile",
        declared: true,
        mapped: 1,
        content_type: ContentType::Stated {
            forwarding: false,
            names_profile: true,
        },
    },
    Row {
        case: "the flag OFF beside a fail-open content type section naming no profile",
        declared: false,
        mapped: 2,
        content_type: ContentType::Stated {
            forwarding: true,
            names_profile: false,
        },
    },
];

/// The `ForwardWhenContentTypeIsUnknown` the stored configuration reports for `row`: the one a
/// stated section submitted, or the documented default for a row that states none.
fn content_type_forwarding(row: &Row) -> bool {
    match row.content_type {
        ContentType::LeftOut => SUPPLIED_CONTENT_TYPE_FORWARDING,
        ContentType::Stated { forwarding, .. } => forwarding,
    }
}

/// What `ForwardWhenQueryArgProfileIsUnknown` every READER of the stored record reports for a
/// row that declared `declared`: the flag is set for a section that maps at least one query
/// argument to a profile, and the declared boolean for one that maps nothing.
///
/// Spelled out here rather than taken from the crate, so a changed rule fails this suite.
fn reported_posture(row: &Row, declared: bool) -> bool {
    declared || row.mapped > 0
}

/// The configuration `row` submits, declaring `declared` for the query argument section so one
/// row can be submitted twice — once as written and once with the posture flipped, which is what
/// the read-modify-write round trip below does.
fn config(row: &Row, reference: &str, profile: &str, declared: bool) -> Config {
    let content_type = match row.content_type {
        ContentType::LeftOut => None,
        ContentType::Stated {
            forwarding,
            names_profile,
        } => Some(Section::new(
            forwarding,
            Some(vec![ContentTypeMapping::new(
                COVERED_CONTENT_TYPE,
                names_profile.then_some(profile),
            )]),
        )),
    };
    Config::new(
        row.case,
        reference,
        Some("a configuration an emulator test submits"),
        Some(Section::new(
            declared,
            Some(
                QUERY_ARGS
                    .iter()
                    .take(row.mapped)
                    .map(|query_arg| QueryArgMapping::new(query_arg, profile))
                    .collect(),
            ),
        )),
        content_type,
    )
}

/// Assert that `node` — a serialised `FieldLevelEncryptionConfig`, or the
/// `FieldLevelEncryptionSummary` that repeats the same two sections — reports `declared` beside
/// the mappings the request submitted and the sibling section's own flag.
///
/// The posture is asserted BESIDE the mapping count, because the flag alone does not separate a
/// section this service READ from one it lost: a lost section is supplied as a mapping that maps
/// nothing, so an answer reporting a plausible flag over a mapping it dropped fails here.
fn assert_posture(node: &Node, row: &Row, context: &str, declared: bool, raw: &str) {
    let case = row.case;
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
        Some(row.mapped.to_string().as_str()),
        "case {case:?} ({context}): expected QueryArgProfiles Quantity {}, got {quantity:?} in \
         {raw}",
        row.mapped
    );
    let mappings = node
        .at("QueryArgProfileConfig/QueryArgProfiles/Items")
        .map(|items| items.children_named("QueryArgProfile"))
        .unwrap_or_default();
    assert_eq!(
        mappings.len(),
        row.mapped,
        "case {case:?} ({context}): expected {} QueryArgProfile entries, got {} in {raw}",
        row.mapped,
        mappings.len()
    );
    for (index, mapping) in mappings.iter().enumerate() {
        let query_arg = mapping.text_at("QueryArg");
        assert_eq!(
            query_arg,
            Some(QUERY_ARGS[index]),
            "case {case:?} ({context}): expected the mapping {index} to carry QueryArg {:?}, got \
             {query_arg:?} in {raw}",
            QUERY_ARGS[index]
        );
    }
    let sibling = node.text_at("ContentTypeProfileConfig/ForwardWhenContentTypeIsUnknown");
    let expected_sibling = content_type_forwarding(row);
    assert_eq!(
        sibling,
        Some(expected_sibling.to_string().as_str()),
        "case {case:?} ({context}): expected ForwardWhenContentTypeIsUnknown {expected_sibling}, \
         got {sibling:?} in {raw}"
    );
}

/// The `FieldLevelEncryptionConfig` one answer carries, whichever call produced it: the payload
/// of the configuration reader, and the element nested in the create's and the resource read's.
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

/// Create `row`'s configuration and report its minted id and the version token the create
/// handed back.
async fn created(router: &MultiServiceRouter, row: &Row, document: &Config) -> (String, String) {
    let answer = create_config(router, &document.xml()).await;
    assert_eq!(
        answer.status, 201,
        "case {:?}: expected HTTP 201 from CreateFieldLevelEncryptionConfig, got {} with {}",
        row.case, answer.status, answer.raw
    );
    let id = answer.root().text_at("Id").unwrap_or_default().to_string();
    assert!(
        is_config_id(&id),
        "case {:?}: expected a minted configuration id, got {id:?} in {}",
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
    assert_posture(
        configuration(&answer, row.case, "CreateFieldLevelEncryptionConfig"),
        row,
        "CreateFieldLevelEncryptionConfig",
        document
            .query_arg
            .as_ref()
            .expect("every row states a query argument section")
            .forward_when_unknown,
        &answer.raw,
    );
    (id, etag)
}

/// Assert that every READER of the stored configuration `id` reports the posture the record is
/// held with for a row that declared `declared`: the resource read, the configuration-document
/// read and the summary the listing carries.
async fn assert_every_reader(
    router: &MultiServiceRouter,
    id: &str,
    row: &Row,
    declared: bool,
    etag: &str,
) {
    let reported = reported_posture(row, declared);
    let read = get_config(router, id).await;
    assert_eq!(
        read.status, 200,
        "case {:?}: expected HTTP 200 from GetFieldLevelEncryption, got {} with {}",
        row.case, read.status, read.raw
    );
    assert_posture(
        configuration(&read, row.case, "GetFieldLevelEncryption"),
        row,
        "GetFieldLevelEncryption",
        reported,
        &read.raw,
    );
    assert_eq!(
        read.header("etag"),
        etag,
        "case {:?}: the resource read answers at the stored version, got {}",
        row.case,
        read.raw
    );

    let document = get_config_document(router, id).await;
    assert_eq!(
        document.status, 200,
        "case {:?}: expected HTTP 200 from GetFieldLevelEncryptionConfig, got {} with {}",
        row.case, document.status, document.raw
    );
    assert_posture(
        configuration(&document, row.case, "GetFieldLevelEncryptionConfig"),
        row,
        "GetFieldLevelEncryptionConfig",
        reported,
        &document.raw,
    );
    assert_eq!(
        document.header("etag"),
        etag,
        "case {:?}: the configuration read answers at the stored version, got {}",
        row.case,
        document.raw
    );

    let page = list_configs(router, "").await;
    assert_eq!(
        page.status, 200,
        "case {:?}: expected HTTP 200 from ListFieldLevelEncryptionConfigs, got {} with {}",
        row.case, page.status, page.raw
    );
    assert_posture(
        summary_of(&page, id, row.case),
        row,
        "the ListFieldLevelEncryptionConfigs summary",
        reported,
        &page.raw,
    );
}

/// RULE: the boolean the query argument section submits is the one the create answers, and every
/// reader of the stored record reports the posture that record is held with — whether or not the
/// configuration states a content type-profile section of its own.
#[tokio::test]
async fn every_projection_reports_the_submitted_query_arg_forwarding_flag() {
    let router: MultiServiceRouter = emulator();
    let profile = store_profile(&router, "fle-projection-profile").await;

    for (index, row) in ROWS.iter().enumerate() {
        let document = config(
            row,
            &format!("fle-projection-{index}"),
            &profile,
            row.declared,
        );
        let (id, etag) = created(&router, row, &document).await;
        assert_every_reader(&router, &id, row, row.declared, &etag).await;
    }
}

/// RULE: the same write path serves an UPDATE, so a read-modify-write round trip that flips the
/// posture answers with the flag it submitted and every reader then reports the posture the
/// record is held with — at the version the update minted, with the posture the create stored
/// gone.
#[tokio::test]
async fn a_read_modify_write_round_trip_stores_the_posture_it_submits() {
    let router: MultiServiceRouter = emulator();
    let profile = store_profile(&router, "fle-round-trip-profile").await;

    for (index, row) in ROWS.iter().enumerate() {
        let reference = format!("fle-round-trip-{index}");
        let document = config(row, &reference, &profile, row.declared);
        let (id, etag) = created(&router, row, &document).await;

        let flipped = config(row, &reference, &profile, !row.declared);
        let updated = update_config(&router, &id, &flipped.xml(), Some(&etag)).await;
        assert_eq!(
            updated.status, 200,
            "case {:?}: expected HTTP 200 from UpdateFieldLevelEncryptionConfig, got {} with {}",
            row.case, updated.status, updated.raw
        );
        assert_posture(
            configuration(&updated, row.case, "UpdateFieldLevelEncryptionConfig"),
            row,
            "UpdateFieldLevelEncryptionConfig",
            !row.declared,
            &updated.raw,
        );
        let next_etag = updated.header("etag").to_string();
        assert_ne!(
            next_etag, etag,
            "case {:?}: the update must mint a new version token, got {next_etag:?} in {}",
            row.case, updated.raw
        );

        assert_every_reader(&router, &id, row, !row.declared, &next_etag).await;
    }
}
