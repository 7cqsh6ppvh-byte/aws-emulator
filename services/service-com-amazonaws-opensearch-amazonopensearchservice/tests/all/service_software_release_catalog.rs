// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the service-software BUILD a domain reports —
//! `DomainStatus$ServiceSoftwareOptions$CurrentVersion`, "the current service software
//! version present on the domain".
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees. The harness, the create and the readiness waits come from
//! [`super::domain_lifecycle`]; this suite adds no second copy of them.
//!
//! The rule under test: a release of the service software is BUILT FOR one engine version,
//! so the build a domain reports is the one the service currently provisions for the engine
//! version that domain RUNS, read from the service's per-engine-version release catalog —
//! never one build stamped on every domain. So the rows span engine versions of both engine
//! lines and several majors and minors of each, no two releases report the same build, and
//! a domain upgraded onto another release comes up on THAT release's build.
//!
//! The clock-owed waits poll the CONDITION (a settled domain, a landed upgrade) rather than
//! sleeping for a span, so every case passes on a fast host and on a loaded one.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    published_engine_versions, SERVICE_SOFTWARE_RELEASES,
};

use super::domain_lifecycle::{
    poll_until, settled_domain, string_member, Emulator, PREFIX,
};

/// The whole `CurrentVersion` label a domain on one engine version reports: the engine
/// version in front of the `R<YYYYMMDD>` build the service provisions for it, and the build
/// alone on the legacy Elasticsearch line, which is the only form that engine's releases are
/// published under.
///
/// Source: the service's own per-engine-version release catalog
/// (`crate::state::SERVICE_SOFTWARE_RELEASES`, keyed by the releases
/// `crate::state::SUPPORTED_ENGINE_VERSIONS` publishes and `ListVersions` serves). The rows
/// span both engine lines and several majors and minors of each, including releases the
/// report that asked for this suite did not cite — the oldest and the newest OpenSearch
/// release the service publishes, and two Elasticsearch ones.
const REPORTED_BUILDS: [(&str, &str); 6] = [
    ("OpenSearch_2.19", "OpenSearch_2_19_R20260929"),
    ("OpenSearch_2.17", "OpenSearch_2_17_R20260728"),
    ("OpenSearch_1.3", "OpenSearch_1_3_R20250325"),
    ("OpenSearch_3.7", "OpenSearch_3_7_R20270525"),
    ("Elasticsearch_7.10", "R20240723"),
    ("Elasticsearch_6.8", "R20230725"),
];

/// The release the round-trip case upgrades FROM, and the one it upgrades TO: two releases
/// of one line, so the service publishes the second as an upgrade target of the first.
const UPGRADE_FROM: &str = "OpenSearch_2.17";
const UPGRADE_TO: &str = "OpenSearch_2.19";

/// The label [`REPORTED_BUILDS`] states for `engine_version`.
fn reported_build(engine_version: &str) -> &'static str {
    REPORTED_BUILDS
        .iter()
        .find(|(version, _)| *version == engine_version)
        .map(|(_, label)| *label)
        .unwrap_or_else(|| panic!("case {engine_version}: the table above states its build"))
}

/// The domain name the row at `index` is created under: `DomainName` is
/// `^[a-z][a-z0-9\-]+$`, 3..28 characters.
fn domain_name(index: usize) -> String {
    format!("software-build-{index}")
}

/// Whether `stated` ends in a build label the service publishes: `R` followed by the eight
/// digits of a calendar date, which is the form `CurrentVersion` carries on both engine
/// lines — alone on the Elasticsearch line, behind the engine version on the OpenSearch one.
fn dated_build(stated: &str) -> bool {
    let build = stated.rsplit('_').next().unwrap_or(stated);
    build
        .strip_prefix('R')
        .is_some_and(|date| date.len() == 8 && date.chars().all(|digit| digit.is_ascii_digit()))
}

/// RULE: a domain reports the build the service currently provisions for the engine version
/// it runs, so the build follows the release and no two releases report one build.
#[tokio::test]
async fn each_engine_version_reports_the_build_the_service_provisions_for_it() {
    let emulator = Emulator::new();

    // Every row's domain is created first, so the provisioning the clock owes them runs
    // alongside rather than one row after another.
    for (index, (engine_version, _)) in REPORTED_BUILDS.iter().enumerate() {
        let created = emulator
            .create(json!({
                "DomainName": domain_name(index),
                "EngineVersion": engine_version,
            }))
            .await;
        assert_eq!(
            created.status, 200,
            "case {engine_version}: expected CreateDomain accepted, got {} with {:?}",
            created.status, created.body
        );
    }

    let mut stated_builds: Vec<String> = Vec::new();
    for (index, (engine_version, expected)) in REPORTED_BUILDS.iter().enumerate() {
        let name = domain_name(index);
        let status = settled_domain(&emulator, &name).await;
        let stated = string_member(
            &status["ServiceSoftwareOptions"],
            "CurrentVersion",
            engine_version,
        );
        assert_eq!(
            &stated, expected,
            "case {engine_version}: expected the build the service provisions for it, got \
             {stated:?}"
        );
        assert!(
            dated_build(&stated),
            "case {engine_version}: expected a build label R<YYYYMMDD>, got {stated:?}"
        );
        stated_builds.push(stated);
    }

    // Not one stamp for every domain: each release is reported on its own build.
    let distinct: BTreeSet<&String> = stated_builds.iter().collect();
    assert_eq!(
        distinct.len(),
        stated_builds.len(),
        "expected each release to report a build of its own, got {stated_builds:?}"
    );
}

/// The catalog half of the same rule: the service publishes a build for every release it
/// offers, each release has a build of its own, and the build of a later release is never
/// older than the build of an earlier one — the relation a drift report between two domains
/// reads the label for.
#[test]
fn the_build_catalog_covers_every_published_release() {
    let builds: BTreeMap<&str, &str> = SERVICE_SOFTWARE_RELEASES.iter().copied().collect();
    let published = published_engine_versions();

    for engine_version in &published {
        let build = builds.get(engine_version).unwrap_or_else(|| {
            panic!("case {engine_version}: a published release must have a current build")
        });
        assert!(
            dated_build(build),
            "case {engine_version}: expected a build label R<YYYYMMDD>, got {build:?}"
        );
    }
    assert_eq!(
        builds.len(),
        published.len(),
        "expected one row per published release, got {} rows against {} releases",
        builds.len(),
        published.len()
    );

    // `published_engine_versions` is newest first, so a build never gets older as the
    // listing moves towards the oldest release.
    for pair in published.windows(2) {
        let (newer, older) = (pair[0], pair[1]);
        let (newer_build, older_build) = (builds[newer], builds[older]);
        assert!(
            newer_build >= older_build,
            "case {newer} after {older}: expected the later release's build not to be older, \
             got {newer_build} against {older_build}"
        );
    }

    let distinct: BTreeSet<&&str> = builds.values().collect();
    assert_eq!(
        distinct.len(),
        builds.len(),
        "expected every release to carry a build of its own, got {} distinct builds for {} \
         releases",
        distinct.len(),
        builds.len()
    );
}

/// RULE, through the operation that changes which release a domain runs: an upgraded domain
/// reports the build of the release it was upgraded ONTO, because the build it reports is
/// the one provisioned for the engine version it runs.
#[tokio::test]
async fn an_upgraded_domain_reports_the_build_of_the_release_it_runs() {
    let emulator = Emulator::new();
    let name = "software-build-upgraded";

    let created = emulator
        .create(json!({ "DomainName": name, "EngineVersion": UPGRADE_FROM }))
        .await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({UPGRADE_FROM}): expected 200, got {} with {:?}",
        created.status, created.body
    );
    let settled = settled_domain(&emulator, name).await;
    assert_eq!(
        string_member(&settled["ServiceSoftwareOptions"], "CurrentVersion", UPGRADE_FROM),
        reported_build(UPGRADE_FROM),
        "case {UPGRADE_FROM}: expected the build provisioned for the release it was created \
         on, got {:?}",
        settled["ServiceSoftwareOptions"]
    );

    let started = emulator
        .call(
            "POST",
            &format!("{PREFIX}/opensearch/upgradeDomain"),
            Some(json!({ "DomainName": name, "TargetVersion": UPGRADE_TO })),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "case UpgradeDomain({UPGRADE_FROM} -> {UPGRADE_TO}): expected 200, got {} with {:?}",
        started.status, started.body
    );

    // Wait for the CONDITION the clock owes the upgrade — the domain running the release it
    // was upgraded onto — rather than for a stretch of time.
    let landing = format!("{UPGRADE_FROM} -> {UPGRADE_TO} landing");
    poll_until(&landing, || async {
        emulator.describe(name).await.body["DomainStatus"]["EngineVersion"].as_str()
            == Some(UPGRADE_TO)
    })
    .await;

    let upgraded = emulator.describe(name).await.body["DomainStatus"].clone();
    assert_eq!(
        string_member(&upgraded["ServiceSoftwareOptions"], "CurrentVersion", &landing),
        reported_build(UPGRADE_TO),
        "case {landing}: expected the build provisioned for the release it now runs, got {:?}",
        upgraded["ServiceSoftwareOptions"]
    );
}
