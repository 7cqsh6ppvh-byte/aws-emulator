// SPDX-License-Identifier: CC0-1.0

//! The query argument-profile forwarding flag a field-level encryption configuration was created
//! with is part of the STORED record, so the answer a REPEATED create gives under the same caller
//! reference reports it too — and a repeat that flips it asks for a different configuration.
//!
//! RULE: `QueryArgProfileConfig$ForwardWhenQueryArgProfileIsUnknown` ("Flag to set if you want a
//! request to be forwarded to the origin even if the profile specified by the field-level
//! encryption query argument, fle-profile, is unknown",
//! `smithy_query(query="shape",shape="QueryArgProfileConfig")`) is a `@required` boolean with no
//! `@default` and no server-side value, so the boolean a request submits for a section it states
//! belongs to that configuration: every projection of the stored record reports it verbatim, and
//! two requests whose flags differ describe two different configurations.
//!
//! What this adds to the flag suites beside it is the projection NO other suite reaches: the
//! answer `CreateFieldLevelEncryptionConfig` gives a repeat of a request it has already stored.
//! `FieldLevelEncryptionConfig$CallerReference` is "a unique number that ensures the request can't
//! be replayed", so a repeat of the same request mints nothing and is answered from the stored
//! record (`smithy_query(query="doc",shape="FieldLevelEncryptionConfig",member="CallerReference")`)
//! — a separate path through the handler from the one that stores a configuration, and one that
//! would report the mapping the service supplies for a configuration stating no section at all if
//! the flag were not the record's own. The second test is the other half of the same rule: the flag
//! takes part in what makes two requests the same request, so a repeat carrying the OTHER setting
//! is refused (`FieldLevelEncryptionConfigAlreadyExists`, 409) rather than answered with the
//! stored configuration, and the stored flag survives the refusal.
//!
//! The rows differ along what the rule generalises over: both settings of the flag, how many query
//! arguments the stated section maps (none, one, three), whether that section states its
//! `QueryArgProfiles` wrapper at all, whether a content type section is stated beside it, and
//! whether a comment is carried.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and serialization — the same path a client
//! takes.
//!
//! The harness (the router, the request helpers, the configuration writer and the profile every
//! mapping points at) is the configuration suites', reused rather than copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{emulator, Answer};
use crate::field_level_encryption_config_lifecycle::{
    create_config, get_config_document, Config, ContentTypeMapping, QueryArgMapping, Section,
    FORM_CONTENT_TYPE,
};
use crate::field_level_encryption_profile_lifecycle::store_profile;

/// The configurations the rule is asserted over, every mapping pointing at the stored profile
/// `profile`.
///
/// Every row names a profile in one of its two sections, since a configuration naming none in
/// either is refused (`QueryArgProfileEmpty`, 400) and so has no stored flag to report.
fn rows(profile: &str) -> Vec<Config> {
    let mapped = |query_arg: &str| QueryArgMapping::new(query_arg, profile);
    let covering = |content_type: &str| {
        Some(vec![ContentTypeMapping::new(content_type, Some(profile))])
    };
    vec![
        Config::new(
            "one mapped query argument, the flag submitted off and no content type section",
            "fle-replay-one-off",
            Some("a configuration a client writes twice"),
            Some(Section::new(false, Some(vec![mapped("fle-profile")]))),
            None,
        ),
        Config::new(
            "one mapped query argument, the flag submitted on and no content type section",
            "fle-replay-one-on",
            Some("a configuration a client writes twice"),
            Some(Section::new(true, Some(vec![mapped("fle-profile")]))),
            None,
        ),
        Config::new(
            "three mapped query arguments, the flag submitted off beside a content type section",
            "fle-replay-three-off",
            None,
            Some(Section::new(
                false,
                Some(vec![
                    mapped("fle-profile"),
                    mapped("alt-profile"),
                    mapped("profile&arg"),
                ]),
            )),
            Some(Section::new(true, covering("text/html"))),
        ),
        Config::new(
            "a wrapper that maps nothing, the flag submitted on",
            "fle-replay-empty-on",
            Some(""),
            Some(Section::new(true, Some(Vec::new()))),
            Some(Section::new(false, covering(FORM_CONTENT_TYPE))),
        ),
        Config::new(
            "a section stating no wrapper at all, the flag submitted off",
            "fle-replay-no-wrapper-off",
            None,
            Some(Section::new(false, None)),
            Some(Section::new(true, covering(FORM_CONTENT_TYPE))),
        ),
    ]
}

/// The identity one create minted: the configuration's id and its version token.
fn minted(answer: &Answer, case: &str) -> (String, String) {
    let id = answer.root().text_at("Id").unwrap_or_default().to_string();
    assert!(
        !id.is_empty(),
        "case {case:?}: the create must mint an id, got {}",
        answer.raw
    );
    let etag = answer.header("etag").to_string();
    assert!(
        !etag.is_empty(),
        "case {case:?}: the create must hand back a version token, got {}",
        answer.raw
    );
    (id, etag)
}

/// Assert that `answer` carries a configuration document reporting exactly the configuration
/// `row` submitted, and answer that document's own flag for the message of a failing caller.
fn assert_reports(answer: &Answer, row: &Config, context: &str) {
    let config = answer
        .root()
        .descendant("FieldLevelEncryptionConfig")
        .unwrap_or_else(|| {
            panic!(
                "case {:?} ({context}): expected a configuration in {}",
                row.case, answer.raw
            )
        });
    row.assert_matches(config, context, &answer.raw);
}

/// Create `row` and assert the create answered 201 reporting the configuration it submitted.
async fn created(router: &MultiServiceRouter, row: &Config) -> (String, String) {
    let answer = create_config(router, &row.xml()).await;
    assert_eq!(
        answer.status, 201,
        "case {:?}: expected HTTP 201 from CreateFieldLevelEncryptionConfig, got {} with {}",
        row.case, answer.status, answer.raw
    );
    assert_reports(&answer, row, "the create's own answer");
    minted(&answer, &row.case)
}

/// RULE: a repeat of a create the service already stored is answered from the stored record, which
/// carries the forwarding flag the first request submitted — as does the independent configuration
/// read of the same record.
#[tokio::test]
async fn a_replayed_create_reports_the_flag_the_first_request_submitted() {
    let router = emulator();
    let profile = store_profile(&router, "fle-replay-flag-profile").await;

    for row in rows(&profile) {
        let (id, etag) = created(&router, &row).await;

        // The same request again: nothing is minted, so the answer can only come from the stored
        // record — reported at the id and the version the first create left behind.
        let replay = create_config(&router, &row.xml()).await;
        assert_eq!(
            replay.status, 201,
            "case {:?}: expected the replayed create to be answered, got {} with {}",
            row.case, replay.status, replay.raw
        );
        let replayed_id = replay.root().text_at("Id").map(str::to_string);
        assert_eq!(
            replayed_id.as_deref(),
            Some(id.as_str()),
            "case {:?}: expected the replay to report the stored id {id:?}, got {replayed_id:?} \
             in {}",
            row.case,
            replay.raw
        );
        assert_eq!(
            replay.header("etag"),
            etag,
            "case {:?}: expected the replay at the stored version {etag:?}, got {:?} in {}",
            row.case,
            replay.header("etag"),
            replay.raw
        );
        assert_reports(&replay, &row, "the answer to a replayed create");

        // ROUND TRIP: the configuration reader answers from the same record, so it reports the
        // same flag at the same version.
        let read = get_config_document(&router, &id).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: expected HTTP 200 from GetFieldLevelEncryptionConfig, got {} with {}",
            row.case, read.status, read.raw
        );
        row.assert_matches(read.root(), "GetFieldLevelEncryptionConfig", &read.raw);
        assert_eq!(
            read.header("etag"),
            etag,
            "case {:?}: the configuration read answers at the version the create minted \
             ({etag:?}), got {:?} in {}",
            row.case,
            read.header("etag"),
            read.raw
        );
    }
}

/// RULE: the submitted flag is part of what the configuration IS, so a second create under the
/// same caller reference that differs in nothing but the flag is a different configuration under a
/// reference already taken — refused, with the stored flag left exactly as it was.
#[tokio::test]
async fn a_repeat_that_flips_the_flag_is_a_different_configuration() {
    let router = emulator();
    let profile = store_profile(&router, "fle-replay-flip-profile").await;

    for row in rows(&profile) {
        let (id, etag) = created(&router, &row).await;

        let flipped = Config {
            query_arg: row.query_arg.clone().map(|mut section| {
                section.forward_when_unknown = !section.forward_when_unknown;
                section
            }),
            ..row.clone()
        };
        let refused = create_config(&router, &flipped.xml()).await;
        assert_eq!(
            refused.status, 409,
            "case {:?}: expected HTTP 409 for a repeat carrying the other setting of the flag, \
             got {} with {}",
            row.case, refused.status, refused.raw
        );
        assert_eq!(
            refused.error_code(),
            "FieldLevelEncryptionConfigAlreadyExists",
            "case {:?}: expected FieldLevelEncryptionConfigAlreadyExists, got {}",
            row.case,
            refused.raw
        );

        // The refusal stored nothing: the record still carries the flag the first create
        // submitted, at the version it was stored under.
        let read = get_config_document(&router, &id).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: expected the stored configuration to still be readable, got {} with {}",
            row.case, read.status, read.raw
        );
        row.assert_matches(
            read.root(),
            "GetFieldLevelEncryptionConfig after the refused repeat",
            &read.raw,
        );
        assert_eq!(
            read.header("etag"),
            etag,
            "case {:?}: the refused repeat must not move the version ({etag:?}), got {:?} in {}",
            row.case,
            read.header("etag"),
            read.raw
        );
    }
}
