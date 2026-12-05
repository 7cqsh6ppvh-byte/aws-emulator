// SPDX-License-Identifier: CC0-1.0

//! Which `ForwardWhenQueryArgProfileIsUnknown` a field-level encryption configuration is HELD
//! with, as against the one the call that submitted the document answers — end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! RULE: `QueryArgProfileConfig$ForwardWhenQueryArgProfileIsUnknown` ("Flag to set if you want a
//! request to be forwarded to the origin even if the profile specified by the field-level
//! encryption query argument, fle-profile, is unknown" —
//! `smithy_query(query="shape",shape="QueryArgProfileConfig")`) is a `@required` boolean the
//! model gives no `@default`, so CloudFront reads it off the section the request states and
//! answers the submitting call with it — the create's 201 body and the update's 200 body. The
//! RECORD those calls leave behind is held forwarding what the section they state cannot
//! resolve: a configuration whose `QueryArgProfiles` maps AT LEAST ONE query argument to a
//! profile is held with that flag SET, whatever the request submitted, so every reader of the
//! record reports it set — `GetFieldLevelEncryption`, `GetFieldLevelEncryptionConfig` and the
//! `FieldLevelEncryptionSummary` a listing carries. A section that maps NOTHING (an empty
//! wrapper, no wrapper at all) is held with the boolean it submitted, which is what leaves a
//! configuration able to hold back a request naming a profile at all.
//!
//! WHAT the rows span is what the rule turns on and what it must ignore: how many query
//! arguments the stated section maps (none, one, two, three), whether it states its
//! `QueryArgProfiles` wrapper at all, both settings of the submitted flag, and \u2014 the dimension
//! that shows the posture is a property of the query argument section ALONE \u2014 whether a
//! `ContentTypeProfileConfig` is stated beside it and how its own flag is set, which is read
//! back as submitted under every row.
//!
//! Each row is asserted on the create's answer, on both readers, on the listing's summary, on
//! the answer of an update that submits the same document again and on the reader after it; the
//! document the reader REPORTED is then submitted back, which is where a client's
//! read-modify-write round trip converges. The last test walks the whole recorded shape to its
//! end: the configuration is deleted at its current version and the configuration read then
//! answers the absent-record sentence under `NoSuchFieldLevelEncryptionConfig`.
//!
//! The harness (the router, the request helpers, the configuration document, its readers, its
//! listing, its update, its delete and the profile every mapping points at) is the
//! configuration suites', reused rather than copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{emulator, Answer, Node};
use crate::field_level_encryption_config_delete::delete_config;
use crate::field_level_encryption_config_lifecycle::{
    create_config, get_config, get_config_document, Config, ContentTypeMapping, QueryArgMapping,
    Section,
};
use crate::field_level_encryption_config_list::list_configs;
use crate::field_level_encryption_config_update::update_config;
use crate::field_level_encryption_profile_lifecycle::store_profile;

/// The content type a row that states a content type-profile section covers: the one body
/// layout field-level encryption reads fields out of.
const FORM_CONTENT_TYPE: &str = "application/x-www-form-urlencoded";

/// The query argument names a row maps, in the order it maps them.
const QUERY_ARGS: [&str; 3] = ["fle-profile", "alt-profile", "profile&arg"];

/// The sentence `NoSuchFieldLevelEncryptionConfig` carries for an id no configuration is held
/// under, spelled out here rather than taken from the crate so a reworded refusal fails this
/// suite.
const NO_SUCH_CONFIG: &str = "The specified field level encryption config does not exist.";

/// How a row states its query argument-profile mapping wrapper.
#[derive(Clone, Copy, Debug)]
enum Wrapper {
    /// The whole `QueryArgProfiles` wrapper is left out of the stated section.
    LeftOut,
    /// The wrapper is stated, mapping this many query arguments to the stored profile.
    Mapping(usize),
}

impl Wrapper {
    /// How many query arguments this wrapper maps.
    fn mapped(self) -> usize {
        match self {
            Self::LeftOut => 0,
            Self::Mapping(count) => count,
        }
    }
}

/// One row: the posture the query argument section declares, the wrapper it declares it over,
/// and the content type-profile section stated beside it.
#[derive(Clone, Copy, Debug)]
struct Row {
    case: &'static str,
    declared: bool,
    wrapper: Wrapper,
    /// `ForwardWhenContentTypeIsUnknown` of a stated content type-profile section, or `None` to
    /// leave that section out of the document.
    content_type: Option<bool>,
}

/// The rows every assertion below runs over.
///
/// A row whose query argument section maps nothing names its profile in a content type mapping
/// instead, since a configuration naming a profile in neither section is refused
/// (`QueryArgProfileEmpty`, 400).
const ROWS: &[Row] = &[
    Row {
        case: "the flag OFF over one mapped query argument, with no content type section",
        declared: false,
        wrapper: Wrapper::Mapping(1),
        content_type: None,
    },
    Row {
        case: "the flag OFF over one mapped query argument, beside a fail-open content type \
               section",
        declared: false,
        wrapper: Wrapper::Mapping(1),
        content_type: Some(true),
    },
    Row {
        case: "the flag ON over one mapped query argument, beside a fail-closed content type \
               section",
        declared: true,
        wrapper: Wrapper::Mapping(1),
        content_type: Some(false),
    },
    Row {
        case: "the flag OFF over two mapped query arguments",
        declared: false,
        wrapper: Wrapper::Mapping(2),
        content_type: Some(false),
    },
    Row {
        case: "the flag OFF over three mapped query arguments, with no content type section",
        declared: false,
        wrapper: Wrapper::Mapping(3),
        content_type: None,
    },
    Row {
        case: "the flag ON over three mapped query arguments",
        declared: true,
        wrapper: Wrapper::Mapping(3),
        content_type: Some(true),
    },
    Row {
        case: "the flag OFF over a wrapper that maps nothing",
        declared: false,
        wrapper: Wrapper::Mapping(0),
        content_type: Some(false),
    },
    Row {
        case: "the flag ON over a wrapper that maps nothing",
        declared: true,
        wrapper: Wrapper::Mapping(0),
        content_type: Some(true),
    },
    Row {
        case: "the flag OFF over a section stating no wrapper at all",
        declared: false,
        wrapper: Wrapper::LeftOut,
        content_type: Some(false),
    },
    Row {
        case: "the flag ON over a section stating no wrapper at all",
        declared: true,
        wrapper: Wrapper::LeftOut,
        content_type: Some(true),
    },
];

/// What `ForwardWhenQueryArgProfileIsUnknown` the record is HELD with for a section declaring
/// `declared` over `row`'s wrapper: set wherever that wrapper maps a query argument to a
/// profile, the declared boolean wherever it maps nothing.
///
/// Spelled out here rather than taken from the crate, so a changed rule fails this suite.
fn held(row: &Row, declared: bool) -> bool {
    declared || row.wrapper.mapped() > 0
}

/// `ForwardWhenContentTypeIsUnknown` every projection reports for `row`: the one a stated
/// section submitted, or the documented default of that member — "If false (the default), an
/// error is returned if the content type is unknown"
/// (`smithy_query(query="doc",shape="ContentTypeProfileConfig",member="ForwardWhenContentTypeIsUnknown")`)
/// — which is what the section the service supplies for a row that states none carries.
fn content_type_forwarding(row: &Row) -> bool {
    row.content_type.unwrap_or(false)
}

/// The configuration `row` submits, declaring `declared` for the query argument section so one
/// row can be submitted more than once with the posture moved.
fn config(row: &Row, reference: &str, profile: &str, declared: bool) -> Config {
    let mappings: Option<Vec<QueryArgMapping>> = match row.wrapper {
        Wrapper::LeftOut => None,
        Wrapper::Mapping(count) => Some(
            QUERY_ARGS
                .iter()
                .take(count)
                .map(|query_arg| QueryArgMapping::new(query_arg, profile))
                .collect(),
        ),
    };
    Config::new(
        row.case,
        reference,
        Some("a configuration an emulator test submits"),
        Some(Section::new(declared, mappings)),
        row.content_type.map(|forwarding| {
            Section::new(
                forwarding,
                Some(vec![ContentTypeMapping::new(
                    FORM_CONTENT_TYPE,
                    Some(profile),
                )]),
            )
        }),
    )
}

/// The `FieldLevelEncryptionConfig` one answer carries, whichever call produced it: the payload
/// of the configuration reader, and the element nested in the create's, the update's and the
/// resource read's.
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

/// Assert that `node` — a serialised `FieldLevelEncryptionConfig`, or the
/// `FieldLevelEncryptionSummary` that repeats the same two sections — reports `expected` for the
/// query argument-profile forwarding flag, beside the mapping the request submitted and the
/// sibling section's own flag.
///
/// The posture is asserted BESIDE the mapping, because the flag alone does not separate a
/// section this service READ from one it lost: a lost section is supplied as a mapping that maps
/// nothing, so an answer reporting a plausible flag over a mapping it dropped fails here.
fn assert_posture(node: &Node, row: &Row, context: &str, expected: bool, raw: &str) {
    let case = row.case;
    let flag = node.text_at("QueryArgProfileConfig/ForwardWhenQueryArgProfileIsUnknown");
    assert_eq!(
        flag,
        Some(expected.to_string().as_str()),
        "case {case:?} ({context}): expected ForwardWhenQueryArgProfileIsUnknown {expected}, got \
         {flag:?} in {raw}"
    );

    let mapped = row.wrapper.mapped();
    let quantity = node.text_at("QueryArgProfileConfig/QueryArgProfiles/Quantity");
    match row.wrapper {
        // A section the request states WITHOUT its wrapper is held without one.
        Wrapper::LeftOut => assert!(
            node.at("QueryArgProfileConfig/QueryArgProfiles").is_none(),
            "case {case:?} ({context}): expected no QueryArgProfiles wrapper, got {raw}"
        ),
        Wrapper::Mapping(_) => assert_eq!(
            quantity,
            Some(mapped.to_string().as_str()),
            "case {case:?} ({context}): expected QueryArgProfiles Quantity {mapped}, got \
             {quantity:?} in {raw}"
        ),
    }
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
    for (index, mapping) in listed.iter().enumerate() {
        let query_arg = mapping.text_at("QueryArg");
        assert_eq!(
            query_arg,
            Some(QUERY_ARGS[index]),
            "case {case:?} ({context}): expected mapping {index} to carry QueryArg {:?}, got \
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

/// Create `document` for `row`, assert the create answers with the posture it SUBMITTED, and
/// report the minted id beside the version token the create handed back.
async fn created(
    router: &MultiServiceRouter,
    row: &Row,
    document: &Config,
    declared: bool,
) -> (String, String) {
    let answer = create_config(router, &document.xml()).await;
    assert_eq!(
        answer.status, 201,
        "case {:?}: expected HTTP 201 from CreateFieldLevelEncryptionConfig, got {} with {}",
        row.case, answer.status, answer.raw
    );
    assert_posture(
        configuration(&answer, row.case, "CreateFieldLevelEncryptionConfig"),
        row,
        "CreateFieldLevelEncryptionConfig",
        declared,
        &answer.raw,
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
    (id, etag)
}

/// Assert that every READER of the configuration `id` reports the posture the record is held
/// with, at the version token `etag`: the resource read, the configuration-document read and the
/// summary the listing carries.
async fn assert_every_reader(
    router: &MultiServiceRouter,
    id: &str,
    row: &Row,
    declared: bool,
    etag: &str,
) {
    let expected = held(row, declared);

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
        expected,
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
        document.root(),
        row,
        "GetFieldLevelEncryptionConfig",
        expected,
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
        expected,
        &page.raw,
    );
}

/// RULE: the create answers with the posture its request declared, and every reader of the
/// record reports the posture that record is held with — set wherever the section maps a query
/// argument to a profile.
#[tokio::test]
async fn every_reader_reports_the_posture_the_record_is_held_with() {
    let router: MultiServiceRouter = emulator();
    let profile = store_profile(&router, "fle-held-posture-profile").await;

    for (index, row) in ROWS.iter().enumerate() {
        let document = config(row, &format!("fle-held-{index}"), &profile, row.declared);
        let (id, etag) = created(&router, row, &document, row.declared).await;
        assert_every_reader(&router, &id, row, row.declared, &etag).await;
    }
}

/// RULE: the UPDATE is answered and held the same way — resubmitting the same document answers
/// its own posture again, and the document the READER reported, submitted back, is held with the
/// same posture once more, so a client's read-modify-write round trip converges.
#[tokio::test]
async fn an_update_answers_its_own_posture_and_the_round_trip_converges() {
    let router: MultiServiceRouter = emulator();
    let profile = store_profile(&router, "fle-held-posture-update-profile").await;

    for (index, row) in ROWS.iter().enumerate() {
        let reference = format!("fle-held-update-{index}");
        let document = config(row, &reference, &profile, row.declared);
        let (id, etag) = created(&router, row, &document, row.declared).await;

        // The same document again: the update answers the posture it submitted, and the record
        // is held under the one rule the create's write follows.
        let updated = update_config(&router, &id, &document.xml(), Some(&etag)).await;
        assert_eq!(
            updated.status, 200,
            "case {:?}: expected HTTP 200 from UpdateFieldLevelEncryptionConfig, got {} with {}",
            row.case, updated.status, updated.raw
        );
        assert_posture(
            configuration(&updated, row.case, "UpdateFieldLevelEncryptionConfig"),
            row,
            "UpdateFieldLevelEncryptionConfig",
            row.declared,
            &updated.raw,
        );
        let version = updated.header("etag").to_string();
        assert_ne!(
            version, etag,
            "case {:?}: the update must mint a fresh version token, got {version:?} in {}",
            row.case, updated.raw
        );
        assert_every_reader(&router, &id, row, row.declared, &version).await;

        // The document the READER reported, submitted straight back: the posture it carries is
        // the held one, so the record keeps it and the readers report it unchanged.
        let reported = held(row, row.declared);
        let back = config(row, &reference, &profile, reported);
        let again = update_config(&router, &id, &back.xml(), Some(&version)).await;
        assert_eq!(
            again.status, 200,
            "case {:?}: expected HTTP 200 writing back what the reader reported, got {} with {}",
            row.case, again.status, again.raw
        );
        assert_posture(
            configuration(&again, row.case, "the write-back's answer"),
            row,
            "the write-back's answer",
            reported,
            &again.raw,
        );
        let settled = again.header("etag").to_string();
        assert_every_reader(&router, &id, row, reported, &settled).await;
    }
}

/// RULE, to the end of the resource's life: the configuration deleted at the version its reader
/// reported is gone, and the configuration read then answers the absent-record sentence under
/// `NoSuchFieldLevelEncryptionConfig` (404) — the posture it reported a moment ago included.
#[tokio::test]
async fn the_held_posture_is_gone_once_the_configuration_is_deleted() {
    let router: MultiServiceRouter = emulator();
    let profile = store_profile(&router, "fle-held-posture-delete-profile").await;

    for (index, row) in ROWS.iter().enumerate() {
        let document = config(
            row,
            &format!("fle-held-delete-{index}"),
            &profile,
            row.declared,
        );
        let (id, etag) = created(&router, row, &document, row.declared).await;
        assert_every_reader(&router, &id, row, row.declared, &etag).await;

        let deleted = delete_config(&router, &id, Some(&etag)).await;
        assert_eq!(
            deleted.status, 204,
            "case {:?}: expected HTTP 204 from DeleteFieldLevelEncryptionConfig, got {} with {}",
            row.case, deleted.status, deleted.raw
        );

        let gone = get_config_document(&router, &id).await;
        assert_eq!(
            gone.status, 404,
            "case {:?}: expected HTTP 404 after the delete, got {} with {}",
            row.case, gone.status, gone.raw
        );
        assert_eq!(
            gone.error_code(),
            "NoSuchFieldLevelEncryptionConfig",
            "case {:?}: expected NoSuchFieldLevelEncryptionConfig, got {}",
            row.case,
            gone.raw
        );
        let message = gone.root().find_text("Message").unwrap_or_default();
        assert_eq!(
            message, NO_SUCH_CONFIG,
            "case {:?}: expected the absent-record sentence {NO_SUCH_CONFIG:?}, got {message:?}",
            row.case
        );
    }
}
