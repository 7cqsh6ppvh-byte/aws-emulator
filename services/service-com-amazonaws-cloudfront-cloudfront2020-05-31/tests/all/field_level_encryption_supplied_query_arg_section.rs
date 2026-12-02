// SPDX-License-Identifier: CC0-1.0

//! The `QueryArgProfileConfig` the SERVICE supplies for a field-level encryption
//! configuration that states none, end to end over HTTP.
//!
//! RULE: `FieldLevelEncryptionConfig$QueryArgProfileConfig` is optional in the model while
//! `QueryArgProfileConfig$ForwardWhenQueryArgProfileIsUnknown` inside it is `@required` with
//! no `@default`
//! (`smithy_query(query="shape",shape="FieldLevelEncryptionConfig,QueryArgProfileConfig")`),
//! so a configuration created WITHOUT the section is still reported with one and the service
//! has to supply that flag. The section it supplies maps NOTHING — `Quantity` 0 beside no
//! entries — so every profile a viewer can name in the `fle-profile` query argument is
//! unknown to it, and the flag that decides what happens to such a request ("Flag to set if
//! you want a request to be forwarded to the origin even if the profile specified by the
//! field-level encryption query argument, fle-profile, is unknown") is SET: the request
//! reaches the origin and the content type-profile mapping beside it decides whether its
//! fields are encrypted. The sibling section the service supplies is not empty — it covers
//! the one content type field-level encryption reads fields out of — so its own
//! `ForwardWhenContentTypeIsUnknown` stays unset, and the two supplied flags differ for that
//! reason.
//!
//! A section the request DOES state is persisted and answered as the service stores it: under
//! either setting of its flag where its mapping maps NOTHING, and forwarding what it cannot
//! resolve where its mapping maps something. The supplied value is what fills an ABSENT
//! section, never an answer computed over a stated one — which is why a section stated with an
//! empty mapping and the flag off reads back off, over a configuration the supplied section had
//! set it on for.
//!
//! The rows differ along what the rule generalises over: the comment carried (absent, empty,
//! text), how many content types the section beside it maps (one, two), whether each of those
//! mappings names a profile at all, and the setting of that section's own flag — crossed with
//! the query argument section being absent (the supplied value) and stated under both
//! settings (the submitted value). Every reader that reports a configuration is asserted for
//! each row: the create's own 201 body, `GetFieldLevelEncryption`,
//! `GetFieldLevelEncryptionConfig` and the `FieldLevelEncryptionSummary` a listing carries.
//!
//! The second test closes it as an invariant: an update that STATES the section over a
//! configuration created without one moves the stored flag — to the submitted setting where
//! the stated mapping maps nothing, and to forwarding where it maps a query argument — so the
//! value every reader answers is stored rather than fixed by the service.
//!
//! The harness (the router, the request helpers, the configuration writer and the profile
//! every mapping points at) is the configuration suites', reused rather than copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{emulator, Answer, Node};
use crate::field_level_encryption_config_lifecycle::{
    create_config, get_config, get_config_document, Config, ContentTypeMapping, QueryArgMapping,
    Section, FORM_CONTENT_TYPE,
};
use crate::field_level_encryption_config_list::list_configs;
use crate::field_level_encryption_config_update::update_config;
use crate::field_level_encryption_profile_lifecycle::store_profile;

/// `ForwardWhenQueryArgProfileIsUnknown` on the section the SERVICE supplies, spelled out
/// here rather than taken from the crate so a changed supplied section fails this suite.
const SUPPLIED_FORWARDING: bool = true;

/// Both settings of a required boolean, which the update rows span.
const SETTINGS: [bool; 2] = [true, false];

/// How many query arguments a row that STATES the query argument section maps ([`Row::config`]
/// writes exactly one).
const STATED_MAPPINGS: usize = 1;

/// One row: the configuration a client submits, and the flag every reader has to answer for
/// it.
struct Row {
    case: &'static str,
    reference: &'static str,
    /// `Comment`, or `None` to leave the optional member out of the document.
    comment: Option<&'static str>,
    /// The flag the request states for the query argument section, or `None` to leave the
    /// WHOLE section out — the case the supplied section answers.
    submitted: Option<bool>,
    /// The content types the content type section maps, each with whether that mapping names
    /// the stored profile.
    content_types: &'static [(&'static str, bool)],
    /// `ForwardWhenContentTypeIsUnknown` the request states beside them.
    content_type_forwarding: bool,
}

impl Row {
    /// What `ForwardWhenQueryArgProfileIsUnknown` has to read back as: for a row that states
    /// the section — which maps [`STATED_MAPPINGS`] query argument below — the forwarding the
    /// service stores for a mapping that maps something, whichever way the row set the flag;
    /// and the supplied section's own flag for a row that states no section at all.
    fn expected(&self) -> bool {
        match self.submitted {
            Some(flag) => flag || STATED_MAPPINGS > 0,
            None => SUPPLIED_FORWARDING,
        }
    }

    /// This row as the `FieldLevelEncryptionConfig` a client submits, with every mapping that
    /// names a profile naming `profile`.
    ///
    /// A row that states the query argument section maps one query argument to the profile,
    /// so the configuration names a profile whatever its content type mappings name
    /// (`QueryArgProfileEmpty` otherwise).
    fn config(&self, profile: &str) -> Config {
        Config::new(
            self.case,
            self.reference,
            self.comment,
            self.submitted.map(|flag| {
                Section::new(
                    flag,
                    Some(vec![QueryArgMapping::new("fle-profile", profile)]),
                )
            }),
            Some(Section::new(
                self.content_type_forwarding,
                Some(
                    self.content_types
                        .iter()
                        .map(|(content_type, names_profile)| {
                            ContentTypeMapping::new(content_type, names_profile.then_some(profile))
                        })
                        .collect(),
                ),
            )),
        )
    }
}

/// The rows. Every row that states NO query argument section names the profile in a content
/// type mapping, since a configuration naming one in neither section is refused
/// (`QueryArgProfileEmpty`, 400).
const ROWS: &[Row] = &[
    Row {
        case: "no query argument section, no comment, one content type naming the profile",
        reference: "fle-supplied-query-arg-plain",
        comment: None,
        submitted: None,
        content_types: &[(FORM_CONTENT_TYPE, true)],
        content_type_forwarding: false,
    },
    Row {
        case: "no query argument section, an empty comment, two content types one of which \
               names no profile",
        reference: "fle-supplied-query-arg-two-types",
        comment: Some(""),
        submitted: None,
        content_types: &[(FORM_CONTENT_TYPE, true), ("text/xml", false)],
        content_type_forwarding: true,
    },
    Row {
        case: "no query argument section, a comment, one content type naming the profile and \
               its own forwarding set",
        reference: "fle-supplied-query-arg-commented",
        comment: Some("no query argument section at all"),
        submitted: None,
        content_types: &[("text/html", true)],
        content_type_forwarding: true,
    },
    // The contrast: a section the request STATES is the stored one, mapping what that request
    // mapped, so the supplied section above is not an answer every configuration gets.
    Row {
        case: "a stated query argument section whose flag is off",
        reference: "fle-supplied-query-arg-stated-off",
        comment: None,
        submitted: Some(false),
        content_types: &[(FORM_CONTENT_TYPE, true)],
        content_type_forwarding: false,
    },
    Row {
        case: "a stated query argument section whose flag is on, beside content types naming \
               no profile",
        reference: "fle-supplied-query-arg-stated-on",
        comment: Some("stated"),
        submitted: Some(true),
        content_types: &[("application/json", false), ("text/plain", false)],
        content_type_forwarding: false,
    },
];

/// The `FieldLevelEncryptionConfig` element inside one answer, whichever reader produced it:
/// the create and `GetFieldLevelEncryption` nest it under `FieldLevelEncryption`, and
/// `GetFieldLevelEncryptionConfig` serves it on its own.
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

/// Assert that `node` — a serialised `FieldLevelEncryptionConfig` or the
/// `FieldLevelEncryptionSummary` that repeats the same two sections — reports `expected` for
/// the query argument section's forwarding flag, over a wrapper that maps `mappings` query
/// arguments.
fn assert_query_arg_section(
    node: &Node,
    expected: bool,
    mappings: usize,
    case: &str,
    context: &str,
    raw: &str,
) {
    let flag = node.text_at("QueryArgProfileConfig/ForwardWhenQueryArgProfileIsUnknown");
    assert_eq!(
        flag,
        Some(expected.to_string().as_str()),
        "case {case:?} ({context}): expected ForwardWhenQueryArgProfileIsUnknown {expected}, \
         got {flag:?} in {raw}"
    );
    // The section is reported whole: the flag sits beside the wrapper the stored mapping
    // carries, which for the supplied section counts nothing.
    let quantity = node.text_at("QueryArgProfileConfig/QueryArgProfiles/Quantity");
    assert_eq!(
        quantity,
        Some(mappings.to_string().as_str()),
        "case {case:?} ({context}): expected QueryArgProfiles Quantity {mappings}, got \
         {quantity:?} in {raw}"
    );
    let listed = node
        .at("QueryArgProfileConfig/QueryArgProfiles/Items")
        .map(|items| items.children_named("QueryArgProfile"))
        .unwrap_or_default();
    assert_eq!(
        listed.len(),
        mappings,
        "case {case:?} ({context}): expected {mappings} QueryArgProfile entries, got {} in \
         {raw}",
        listed.len()
    );
}

/// Create `config` and answer its id, the version token the create minted and its answer.
async fn created(router: &MultiServiceRouter, config: &Config) -> (String, String, Answer) {
    let answer = create_config(router, &config.xml()).await;
    assert_eq!(
        answer.status, 201,
        "case {:?}: expected HTTP 201 from the create, got {} with {}",
        config.case, answer.status, answer.raw
    );
    let id = answer.root().text_at("Id").unwrap_or_default().to_string();
    assert!(
        !id.is_empty(),
        "case {:?}: the create must mint an id, got {}",
        config.case,
        answer.raw
    );
    (id, answer.header("etag").to_string(), answer)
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

/// RULE: every reader of a configuration reports the query argument section the stored
/// configuration carries — the one the request stated, or the section the service supplies
/// for a request that stated none, which maps nothing and forwards what it cannot resolve.
#[tokio::test]
async fn every_reader_reports_the_supplied_query_argument_section() {
    let router = emulator();
    let profile = store_profile(&router, "fle-supplied-query-arg-profile").await;

    for row in ROWS {
        let case = row.case;
        let config = row.config(&profile);
        let expected = row.expected();
        // A stated section maps one query argument; the supplied one maps nothing.
        let mappings = usize::from(row.submitted.is_some());

        let (id, _etag, create) = created(&router, &config).await;
        assert_query_arg_section(
            configuration(&create, case, "the create's answer"),
            expected,
            mappings,
            case,
            "the create's answer",
            &create.raw,
        );

        let read = get_config(&router, &id).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected HTTP 200 from GetFieldLevelEncryption, got {} with {}",
            read.status, read.raw
        );
        assert_query_arg_section(
            configuration(&read, case, "GetFieldLevelEncryption"),
            expected,
            mappings,
            case,
            "GetFieldLevelEncryption",
            &read.raw,
        );

        let document = get_config_document(&router, &id).await;
        assert_eq!(
            document.status, 200,
            "case {case:?}: expected HTTP 200 from GetFieldLevelEncryptionConfig, got {} with \
             {}",
            document.status, document.raw
        );
        assert_query_arg_section(
            document.root(),
            expected,
            mappings,
            case,
            "GetFieldLevelEncryptionConfig",
            &document.raw,
        );

        let page = list_configs(&router, "").await;
        assert_eq!(
            page.status, 200,
            "case {case:?}: expected HTTP 200 from ListFieldLevelEncryptionConfigs, got {} \
             with {}",
            page.status, page.raw
        );
        assert_query_arg_section(
            summary_of(&page, &id, case),
            expected,
            mappings,
            case,
            "ListFieldLevelEncryptionConfigs",
            &page.raw,
        );
    }
}

/// RULE (the invariant): the flag is STORED, not fixed by the service — an update that states
/// the section over a configuration created without one moves the stored flag, to the submitted
/// setting where the stated mapping maps nothing and to forwarding where it maps a query
/// argument, and every reader follows.
#[tokio::test]
async fn an_update_that_states_the_section_replaces_the_supplied_flag() {
    let router = emulator();
    let profile = store_profile(&router, "fle-supplied-query-arg-update-profile").await;

    for submitted in SETTINGS {
        let case = if submitted {
            "an update stating the section with the flag on, over a supplied section"
        } else {
            "an update stating the section with the flag off, over a supplied section"
        };
        let content_type = || {
            Section::new(
                false,
                Some(vec![ContentTypeMapping::new(
                    FORM_CONTENT_TYPE,
                    Some(&profile),
                )]),
            )
        };
        let base = Config::new(
            case,
            &format!("fle-supplied-query-arg-update-{submitted}"),
            Some("created without a query argument section"),
            None,
            Some(content_type()),
        );
        let (id, etag, create) = created(&router, &base).await;
        assert_query_arg_section(
            configuration(&create, case, "the create's answer"),
            SUPPLIED_FORWARDING,
            0,
            case,
            "the create's answer",
            &create.raw,
        );

        // The same configuration, now STATING the section — one mapping, the flag this row
        // submits — which the service stores forwarding what it cannot resolve, and the
        // mapping it reports is the one the request stated.
        let stated = Config::new(
            case,
            &base.caller_reference,
            base.comment.as_deref(),
            Some(Section::new(
                submitted,
                Some(vec![QueryArgMapping::new("fle-profile", &profile)]),
            )),
            Some(content_type()),
        );
        let updated = update_config(&router, &id, &stated.xml(), Some(&etag)).await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected HTTP 200 from the update, got {} with {}",
            updated.status, updated.raw
        );
        let mapping_forwarding = submitted || STATED_MAPPINGS > 0;
        assert_query_arg_section(
            configuration(&updated, case, "the update's answer"),
            mapping_forwarding,
            STATED_MAPPINGS,
            case,
            "the update's answer",
            &updated.raw,
        );

        let read = get_config(&router, &id).await;
        assert_query_arg_section(
            configuration(&read, case, "the read after the update"),
            mapping_forwarding,
            STATED_MAPPINGS,
            case,
            "the read after the update",
            &read.raw,
        );

        let document = get_config_document(&router, &id).await;
        assert_query_arg_section(
            document.root(),
            mapping_forwarding,
            STATED_MAPPINGS,
            case,
            "the configuration read after the update",
            &document.raw,
        );

        // And the section stated with an EMPTY mapping keeps the flag the request submitted —
        // which is what shows the stored flag is the request's wherever the service does not
        // decide it: the supplied section had it set, and this update moves it to `submitted`.
        let empty = Config::new(
            case,
            &base.caller_reference,
            base.comment.as_deref(),
            Some(Section::new(submitted, Some(Vec::new()))),
            Some(content_type()),
        );
        let version = document.header("etag").to_string();
        let emptied = update_config(&router, &id, &empty.xml(), Some(&version)).await;
        assert_eq!(
            emptied.status, 200,
            "case {case:?}: expected HTTP 200 from the update that empties the mapping, got {} \
             with {}",
            emptied.status, emptied.raw
        );
        assert_query_arg_section(
            configuration(&emptied, case, "the update that empties the mapping"),
            submitted,
            0,
            case,
            "the update that empties the mapping",
            &emptied.raw,
        );
        let read = get_config(&router, &id).await;
        assert_query_arg_section(
            configuration(&read, case, "the read after the mapping was emptied"),
            submitted,
            0,
            case,
            "the read after the mapping was emptied",
            &read.raw,
        );
    }
}
