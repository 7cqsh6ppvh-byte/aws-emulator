// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the two rules `DescribeDBEngineVersions` applies to an engine this
//! front door reports on behalf of ANOTHER control plane, over the wire this emulator
//! serves.
//!
//! * the per-engine half of a reported `DBEngineVersion` — its engine description, its
//!   version description, the certificate authorities it can be launched under and its
//!   certificate-rotation capability — is the ENGINE's own published datum, not this
//!   service's wide default, so the graph engine's entries carry what that engine publishes
//!   and an Amazon RDS engine's carry what IT publishes;
//! * the `Engine` member RESOLVES an engine family against the published vocabulary AS THAT
//!   VOCABULARY PUBLISHES IT: every name it publishes is published in lower case, so a value
//!   spelled in another case names no engine and the report refuses it rather than selecting
//!   that engine's rows.
//!
//! Both rules are asserted over TABLES rather than one request: the metadata rule over every
//! entry the report serves for the graph engine and over the two contrasting engine kinds
//! beside it (an Amazon RDS DB instance engine and the sibling document engine), and the
//! vocabulary rule over engines of each kind crossed with the ways a name can be spelled in
//! another case.
//!
//! The harness (`emulator`, `call` and the element readers) is the [`crate::db_instances`]
//! suite's, reused rather than copied.

use crate::db_instances::{
    call, element_is_empty, emulator, expect_error, expect_ok, subtrees, text, texts,
};
use crate::neptune_engine_catalog::scalars_of;

/// The operation under test.
const ACTION: &str = "DescribeDBEngineVersions";

/// The Query API code this front door answers a value its member does not accept with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The graph engine of the Amazon Neptune control plane this door serves.
const GRAPH_ENGINE: &str = "neptune";

/// The document engine of the Amazon DocumentDB control plane it also serves.
const DOCUMENT_ENGINE: &str = "docdb";

/// The `DBEngineDescription` the graph engine publishes: the engine NAME itself. That member
/// carries what the engine's own control plane publishes as the description of the engine,
/// which for this one is not a product title.
const GRAPH_ENGINE_DESCRIPTION: &str = GRAPH_ENGINE;

/// The product name the graph engine writes into `DBEngineVersionDescription`, before the
/// RELEASE of the version being described.
const GRAPH_VERSION_PRODUCT: &str = "Neptune";

/// One release of the graph engine as a LITERAL: the version, and the whole description the
/// report publishes for it. The version is one the issue cited nothing about, and its current
/// build is a later one than the first, so this row fails on a dropped build suffix as well as
/// on a wrong product name.
const A_PUBLISHED_RELEASE: (&str, &str) = ("1.2.0.0", "Neptune 1.2.0.0.R4");

/// Every `<DBEngineVersion>` the report serves for `engine`, each with its upgrade targets
/// stripped so the entry's own members can be read off it.
async fn entries_of(router: &smithy_server_runtime::MultiServiceRouter, engine: &str) -> Vec<String> {
    let body = expect_ok(
        engine,
        call(
            router,
            ACTION,
            &[("Engine", engine), ("MaxRecords", "100")],
        )
        .await,
    );
    let entries: Vec<String> = subtrees(&body, "DBEngineVersion")
        .iter()
        .map(|entry| scalars_of(entry))
        .collect();
    assert!(
        !entries.is_empty(),
        "case {engine:?}: this engine's versions are published reference data, expected at \
         least one entry, got {body}"
    );
    entries
}

/// The one `<SupportedCACertificateIdentifiers>` element of one entry.
fn authority_element(case: &str, entry: &str) -> String {
    let wrapped = subtrees(entry, "SupportedCACertificateIdentifiers");
    assert_eq!(
        wrapped.len(),
        1,
        "case {case:?}: one entry reports one authority list, got {entry}"
    );
    wrapped.into_iter().next().expect("checked just above")
}

#[tokio::test]
async fn the_graph_engines_entries_carry_that_engines_own_release_metadata() {
    let router = emulator();

    let mut described: Vec<(String, String)> = Vec::new();
    for entry in entries_of(&router, GRAPH_ENGINE).await {
        let version = text(&entry, "EngineVersion");
        let case = format!("{GRAPH_ENGINE} {version}");

        // `DBEngineDescription`: this engine's own description of itself.
        let description = text(&entry, "DBEngineDescription");
        assert_eq!(
            description, GRAPH_ENGINE_DESCRIPTION,
            "case {case:?}: expected the description this engine publishes \
             {GRAPH_ENGINE_DESCRIPTION:?}, got {description:?}"
        );

        // `DBEngineVersionDescription`: the product, then the RELEASE of that version —
        // this engine numbers a version in four parts and ships builds of it, so the
        // description names the build too.
        let version_description = text(&entry, "DBEngineVersionDescription");
        let expected_head = format!("{GRAPH_VERSION_PRODUCT} {version}.");
        assert!(
            version_description.starts_with(&expected_head),
            "case {case:?}: expected a description naming the product and a build of this \
             version ({expected_head}…), got {version_description:?}"
        );
        let build = &version_description[expected_head.len()..];
        assert!(
            build.starts_with('R') && build[1..].chars().all(|digit| digit.is_ascii_digit()),
            "case {case:?}: expected the release build the engine publishes (R<build>), got \
             {build:?} in {version_description:?}"
        );

        // `SupportedCACertificateIdentifiers`: this engine's own control plane lets no
        // caller choose an authority for a cluster member, so the element is served and
        // EMPTY rather than carrying this service's own authorities.
        let authorities = authority_element(&case, &entry);
        assert!(
            element_is_empty(&authorities, "SupportedCACertificateIdentifiers"),
            "case {case:?}: expected the authority list served empty, got {authorities}"
        );

        // `SupportsCertificateRotationWithoutRestart`: not a capability this engine
        // publishes for a member of its clusters.
        let rotation = text(&entry, "SupportsCertificateRotationWithoutRestart");
        assert_eq!(
            rotation, "false",
            "case {case:?}: expected this engine to publish no certificate rotation without \
             a restart, got {rotation:?}"
        );

        described.push((version, version_description));
    }

    // The one release pinned as a literal, so the rule above is checked against a published
    // build and not only against the shape of one.
    let (pinned_version, pinned_description) = A_PUBLISHED_RELEASE;
    let found = described
        .iter()
        .find(|(version, _)| version == pinned_version)
        .unwrap_or_else(|| {
            panic!(
                "case {pinned_version:?}: the report must publish this release, got \
                 {described:?}"
            )
        });
    assert_eq!(
        found.1, pinned_description,
        "case {pinned_version:?}: expected {pinned_description:?}, got {:?}",
        found.1
    );
}

#[tokio::test]
async fn an_engine_that_publishes_authorities_still_reports_them() {
    let router = emulator();

    // The contrast the rule above needs: the per-engine datum is the ENGINE's, so an engine
    // whose endpoint serves a certificate a caller may choose still publishes the
    // authorities and, where it offers it, the rotation. Rows: an Amazon RDS DB instance
    // engine, an Aurora cluster engine, and the sibling DOCUMENT engine this door reports
    // for another control plane — the row that keeps "an engine of another control plane"
    // from being read as "no authorities".
    for engine in ["mysql", "aurora-postgresql", DOCUMENT_ENGINE] {
        for entry in entries_of(&router, engine).await {
            let case = format!("{engine} {}", text(&entry, "EngineVersion"));
            let authorities = authority_element(&case, &entry);
            let listed = texts(&authorities, "member");
            assert!(
                !listed.is_empty(),
                "case {case:?}: this engine's instances are launched under an authority the \
                 caller picks, so its entries must name them, got {authorities}"
            );
            for identifier in &listed {
                assert!(
                    identifier.starts_with("rds-ca-"),
                    "case {case:?}: an authority of this service is named rds-ca-…, got \
                     {identifier:?}"
                );
            }
        }
    }

    // And the rotation capability is published by an engine that offers it, so the graph
    // engine's `false` above is that engine's datum rather than a member nothing sets.
    let rotating: Vec<String> = entries_of(&router, DOCUMENT_ENGINE)
        .await
        .iter()
        .map(|entry| text(entry, "SupportsCertificateRotationWithoutRestart"))
        .collect();
    assert!(
        rotating.iter().any(|flag| flag == "true"),
        "the document engine publishes certificate rotation without a restart, got \
         {rotating:?}"
    );
}

/// The ways a request can spell a published engine name in another case.
///
/// `fn` rather than a table of literals so the rows hold for every engine the table below
/// crosses them with: what the rule generalises over is the CASE, not the name.
fn other_spellings(engine: &str) -> Vec<(String, String)> {
    let mut capitalised: Vec<char> = engine.chars().collect();
    capitalised[0] = capitalised[0].to_ascii_uppercase();
    vec![
        ("every letter upper-cased".to_string(), engine.to_ascii_uppercase()),
        (
            "the first letter capitalised".to_string(),
            capitalised.into_iter().collect(),
        ),
        (
            "one letter inside it upper-cased".to_string(),
            engine
                .char_indices()
                .map(|(index, letter)| {
                    if index == engine.len() - 1 {
                        letter.to_ascii_uppercase()
                    } else {
                        letter
                    }
                })
                .collect(),
        ),
    ]
}

#[tokio::test]
async fn the_engine_member_resolves_a_published_name_only_as_published() {
    let router = emulator();

    // Rows spanning the kinds of engine this vocabulary publishes: the two this door
    // reports for another control plane, an Amazon RDS DB instance engine, an Aurora
    // cluster engine, and an engine whose name carries hyphens and a digit.
    for engine in [
        GRAPH_ENGINE,
        DOCUMENT_ENGINE,
        "postgres",
        "aurora-mysql",
        "db2-ae",
    ] {
        // The positive control: spelled as the vocabulary publishes it, the member resolves
        // that engine and the report carries its entries.
        for entry in entries_of(&router, engine).await {
            let reported = text(&entry, "Engine");
            assert_eq!(
                reported, engine,
                "case {engine:?}: expected only this engine's entries, got {reported:?}"
            );
        }

        for (how, spelling) in other_spellings(engine) {
            let case = format!("{engine:?} with {how} ({spelling:?})");
            let body = expect_error(
                &case,
                call(&router, ACTION, &[("Engine", spelling.as_str())]).await,
                400,
                INVALID_PARAMETER_VALUE,
            );
            // The sentence states the engine the report looked for, folded to the case the
            // vocabulary publishes an engine name in.
            let expected = format!("Unrecognized engine name: {}", spelling.to_ascii_lowercase());
            let message = text(&body, "Message");
            assert_eq!(
                message, expected,
                "case {case}: expected {expected:?}, got {message:?}"
            );
            assert!(
                !body.contains("<DBEngineVersion"),
                "case {case}: a refusal carries no engine version at all, got {body}"
            );
        }
    }
}
