// SPDX-License-Identifier: CC0-1.0

//! WHAT the vended package catalog publishes of a plugin, and in what SEQUENCE, end to
//! end over the wire.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The harness comes from [`super::domain_lifecycle`]
//! and the listing and history readers from [`super::published_package_catalog`]; this
//! suite adds no second copy of either.
//!
//! The rules under test:
//!
//! * a vended plugin's package is published for each engine release its VENDOR has built
//!   it for — from the first to the latest — and for no release outside that span, so the
//!   newest `EngineVersion` a plugin's packages carry is the plugin's own latest release
//!   rather than the newest release the service happens to offer;
//! * the catalog publishes a plugin's packages NEWEST RELEASE FIRST, and a client that
//!   pages the listing walks that one sequence, published entries before the account's
//!   own;
//! * every entry carries the vendor's published content — the owner that publishes it,
//!   the description in full, the entry-point class, the plugin version stating the
//!   release and the vendor's build of it, and the licence the plugin cannot run without
//!   — and the same values are reported per version by the history read;
//! * every `PackageID` the listing publishes is readable under
//!   `GetPackageVersionHistory`: the ids the catalog hands a client and the ids the
//!   per-package route resolves are ONE set, across both halves of it.
//!
//! So each case spans a SET of inputs: every row of the catalog, every package the
//! listing publishes, every version of each of those packages, and — for the span a
//! plugin is built across — both its bounds and the release just outside each of them.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    bare_engine_release, package_version_label, published_package_id, published_packages,
    upgrade_rank, PublishedPackage, FIRST_PACKAGE_VERSION, PACKAGE_STATUS_AVAILABLE,
    PACKAGE_TYPE_ZIP_PLUGIN, PUBLISHED_PACKAGES, REQUIREMENT_LEVEL_REQUIRED,
    SUPPORTED_ENGINE_VERSIONS,
};

use super::domain_lifecycle::{poll_until, string_member, Emulator};
use super::package_associations::{create_package, PACKAGE_TYPES};
use super::published_package_catalog::{
    describe, history, reported, service_published, version_entries, whole_listing,
};

/// The longest `PackageDetails$PackageDescription` the model admits: `@length(0, 1024)`.
///
/// Source: the member's own constraint —
/// `smithy_query(query="shape",shape="PackageDetails")` — so the vendor's published text
/// is reported through a member that can carry it.
const MAX_PACKAGE_DESCRIPTION_CHARS: usize = 1024;

/// The ids of `listing`, in the order it reported them.
fn ids(listing: &[Value], case: &str) -> Vec<String> {
    listing
        .iter()
        .map(|package| string_member(package, "PackageID", case))
        .collect()
}

/// The packages the listing reports for one plugin NAME, in the listing's own order.
async fn of_plugin(emulator: &Emulator, name: &str, case: &str) -> Vec<Value> {
    let answer = describe(
        emulator,
        json!({ "Filters": [{ "Name": "PackageName", "Value": [name] }] }),
    )
    .await;
    reported(&answer, case)
}

/// The release [`SUPPORTED_ENGINE_VERSIONS`] publishes just BEFORE `engine_version`, and
/// `None` when the service offers none earlier — the bound just outside a published span.
fn release_before(engine_version: &str) -> Option<&'static str> {
    SUPPORTED_ENGINE_VERSIONS
        .iter()
        .copied()
        .rfind(|release| upgrade_rank(release) < upgrade_rank(engine_version))
}

/// The release the service publishes just AFTER `engine_version`, and `None` when it
/// offers none later.
fn release_after(engine_version: &str) -> Option<&'static str> {
    SUPPORTED_ENGINE_VERSIONS
        .iter()
        .copied()
        .find(|release| upgrade_rank(release) > upgrade_rank(engine_version))
}

/// The releases one row of the catalog is published for, newest first — the order its
/// packages are published in.
fn newest_first(row: &PublishedPackage) -> Vec<&'static str> {
    let mut releases = row.releases();
    releases.reverse();
    releases
}

#[tokio::test]
async fn a_plugin_is_published_only_for_the_releases_its_vendor_built_it_for() {
    let emulator = Emulator::new();

    for row in PUBLISHED_PACKAGES {
        let span = row.releases();
        assert_eq!(
            span.first().copied(),
            Some(row.first_release),
            "case {}: expected the span to start at the release the plugin was first built \
             for, got {span:?}",
            row.name
        );
        assert_eq!(
            span.last().copied(),
            Some(row.last_release),
            "case {}: expected the span to end at the vendor's latest build, got {span:?}",
            row.name
        );

        // The listing of that plugin: one package per release of the span and none
        // outside it, so the engine versions published are exactly the vendor's builds.
        let case = format!("DescribePackages(PackageName={})", row.name);
        let listed = of_plugin(&emulator, row.name, &case).await;
        let published_releases: Vec<String> = listed
            .iter()
            .map(|package| string_member(package, "EngineVersion", &case))
            .collect();
        assert_eq!(
            published_releases,
            newest_first(row),
            "case {case}: expected the plugin's own releases, newest first, got \
             {published_releases:?}"
        );

        // Both bounds of the span are published, and the release just outside each bound
        // is published nothing — the vendor has no build for it, so the service has no
        // package of it.
        let outside: Vec<&'static str> = [release_before(row.first_release), release_after(row.last_release)]
            .into_iter()
            .flatten()
            .collect();
        assert!(
            !outside.is_empty(),
            "case {}: expected the service to offer a release outside the plugin's span, got \
             {span:?}",
            row.name
        );
        for release in outside {
            assert!(
                !published_releases.iter().any(|published| published == release),
                "case {}: expected no package for {release}, which the vendor has no build \
                 for, got {published_releases:?}",
                row.name
            );
        }
        for bound in [row.first_release, row.last_release] {
            assert!(
                published_releases.iter().any(|published| published == bound),
                "case {}: expected the bound {bound} of the span published, got \
                 {published_releases:?}",
                row.name
            );
        }
    }
}

#[tokio::test]
async fn the_catalog_publishes_its_packages_newest_release_first() {
    let emulator = Emulator::new();
    let listing = whole_listing(&emulator, "the published catalog").await;
    let published = service_published(&listing);

    // The sequence the whole catalog is published in: the plugins by name, each one's
    // packages newest release first. Written out from the rows rather than from the
    // answer, so the case states the order instead of reading it back.
    let mut plugins: Vec<&PublishedPackage> = PUBLISHED_PACKAGES.iter().collect();
    plugins.sort_by_key(|plugin| plugin.name);
    let expected: Vec<String> = plugins
        .iter()
        .flat_map(|row| {
            newest_first(row)
                .into_iter()
                .map(|release| published_package_id(row.name, release))
                .collect::<Vec<String>>()
        })
        .collect();
    assert_eq!(
        ids(&published, "the published catalog"),
        expected,
        "case the published catalog: expected the catalog's own sequence"
    );

    // A page of it names a place in that one sequence: read one entry at a time, the walk
    // reports the same catalog in the same order, and only the last page carries no token.
    let mut walked: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut body = json!({ "MaxResults": 1 });
        if let Some(token) = token.as_deref() {
            body["NextToken"] = json!(token);
        }
        let answer = describe(&emulator, body).await;
        let page = reported(&answer, "paged one at a time");
        assert!(
            page.len() <= 1,
            "case paged one at a time: a page is never larger than the request asked for, got \
             {page:?}"
        );
        walked.extend(ids(&page, "paged one at a time"));
        assert!(
            walked.len() <= listing.len(),
            "case paged one at a time: the walk reported more packages than the catalog holds, \
             got {} entries",
            walked.len()
        );
        match answer.body["NextToken"].as_str() {
            None => break,
            Some(next) => token = Some(next.to_owned()),
        }
    }
    assert_eq!(
        walked,
        ids(&listing, "the published catalog"),
        "case paged one at a time: expected the paged walk to report the whole catalog once, in \
         the catalog's order"
    );
}

#[tokio::test]
async fn every_entry_carries_the_vendor_s_published_content() {
    let emulator = Emulator::new();
    let published = service_published(&whole_listing(&emulator, "the published catalog").await);
    assert!(
        !published.is_empty(),
        "case the published catalog: expected the packages the service vends, got none"
    );

    for package in &published {
        let name = string_member(package, "PackageName", "a published package");
        let engine_version = string_member(package, "EngineVersion", &name);
        let case = format!("{name} for {engine_version}");
        let row = PUBLISHED_PACKAGES
            .iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("case {case}: expected the catalog's row for {name}"));

        assert_eq!(
            package["PackageType"].as_str(),
            Some(PACKAGE_TYPE_ZIP_PLUGIN),
            "case {case}: a vended plugin is a plugin package, got {package:?}"
        );
        assert_eq!(
            package["PackageStatus"].as_str(),
            Some(PACKAGE_STATUS_AVAILABLE),
            "case {case}: a published package is already in place, got {package:?}"
        );

        // "The owner of the package": the vendor that publishes the plugin, named as the
        // catalog publishes it rather than as an account or a slug.
        assert_eq!(
            package["PackageOwner"].as_str(),
            Some(row.publisher),
            "case {case}: expected the vendor that publishes the plugin, got {package:?}"
        );
        assert_ne!(
            package["PackageOwner"].as_str(),
            Some(::engine::emulator_account_id()),
            "case {case}: a vended plugin belongs to its vendor, not to this account, got \
             {package:?}"
        );

        // The vendor's published description, reported IN FULL and in both places a
        // package states it, through a member that can carry it.
        let description = string_member(package, "PackageDescription", &case);
        assert_eq!(
            description, row.description,
            "case {case}: expected the vendor's published description, got {description:?}"
        );
        assert!(
            description.chars().count() <= MAX_PACKAGE_DESCRIPTION_CHARS,
            "case {case}: the published description is reported through a member of at most \
             {MAX_PACKAGE_DESCRIPTION_CHARS} characters, got {}",
            description.chars().count()
        );
        let properties = &package["AvailablePluginProperties"];
        assert_eq!(
            properties["Description"].as_str(),
            Some(row.description),
            "case {case}: expected the plugin's description to be the vendor's published text, \
             got {properties:?}"
        );
        assert_eq!(
            properties["ClassName"].as_str(),
            Some(row.class_name),
            "case {case}: expected the plugin's published entry-point class, got {properties:?}"
        );
        assert_eq!(
            properties["Version"].as_str(),
            Some(
                format!(
                    "{}.0.{}",
                    bare_engine_release(&engine_version),
                    row.build
                )
                .as_str()
            ),
            "case {case}: expected the release the plugin is built for and the vendor's build of \
             it, got {properties:?}"
        );

        // The licence the plugin cannot run without: the vendor's own path, and a licence
        // is REQUIRED exactly where there is a path to read it from.
        let configuration = &package["AvailablePackageConfiguration"];
        assert_eq!(
            configuration["LicenseFilepath"].as_str(),
            row.license_filepath,
            "case {case}: expected the vendor's published licence path, got {configuration:?}"
        );
        assert_eq!(
            configuration["LicenseRequirement"].as_str() == Some(REQUIREMENT_LEVEL_REQUIRED),
            row.license_filepath.is_some(),
            "case {case}: a licence is required exactly where one is published, got \
             {configuration:?}"
        );
        assert_eq!(
            configuration["ConfigurationRequirement"].as_str(),
            Some(row.configuration_requirement),
            "case {case}: expected the plugin's published configuration requirement, got \
             {configuration:?}"
        );

        // Every VERSION of the package reports the same published content, because the
        // history is what a client picks a version to associate by.
        let id = string_member(package, "PackageID", &case);
        let versions = version_entries(&history(&emulator, &id, "").await, &case);
        assert_eq!(
            versions.len(),
            usize::try_from(row.revisions).unwrap_or_default(),
            "case {case}: expected one entry per revision the vendor shipped, got {versions:?}"
        );
        for entry in &versions {
            assert_eq!(
                entry["PluginProperties"],
                *properties,
                "case {case}: expected the version to carry the plugin's published properties, \
                 got {entry:?}"
            );
            assert_eq!(
                entry["PackageConfiguration"],
                *configuration,
                "case {case}: expected the version to carry the published configuration, got \
                 {entry:?}"
            );
        }
    }
}

#[tokio::test]
async fn every_id_the_listing_publishes_has_a_readable_history() {
    let emulator = Emulator::new();

    // Both halves of the visible set: the packages the SERVICE publishes and one the
    // ACCOUNT created, because the ids a listing hands a client and the ids the
    // per-package route resolves are one set however the package got there.
    let created = create_package(&emulator, "own-history-dictionary", PACKAGE_TYPES[0]).await;
    poll_until("the created package is available", || async {
        describe(
            &emulator,
            json!({ "Filters": [{ "Name": "PackageID", "Value": [created.clone()] }] }),
        )
        .await
        .body["PackageDetailsList"][0]["PackageStatus"]
            .as_str()
            == Some(PACKAGE_STATUS_AVAILABLE)
    })
    .await;

    let listing = whole_listing(&emulator, "the visible set").await;
    let listed = ids(&listing, "the visible set");
    assert!(
        listed.contains(&created) && listed.len() > published_packages().len(),
        "case the visible set: expected the published catalog and the account's own package, got \
         {listed:?}"
    );

    let mut resolved: BTreeSet<String> = BTreeSet::new();
    for package in &listing {
        let id = string_member(package, "PackageID", "the visible set");
        let case = format!("GetPackageVersionHistory({id})");
        let answer = history(&emulator, &id, "").await;
        assert_eq!(
            answer.status, 200,
            "case {case}: an id the listing publishes resolves here, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.body["PackageID"].as_str(),
            Some(id.as_str()),
            "case {case}: expected the requested id echoed back, got {:?}",
            answer.body
        );
        let versions = version_entries(&answer, &case);
        assert!(
            !versions.is_empty(),
            "case {case}: expected the package's version history, got {:?}",
            answer.body
        );

        // Newest version FIRST, down to the package's first version, and the listing's
        // available version is that newest one — so a client picking a version off this
        // read picks the one the listing offered.
        let labels: Vec<String> = versions
            .iter()
            .map(|entry| string_member(entry, "PackageVersion", &case))
            .collect();
        let newest = FIRST_PACKAGE_VERSION
            .saturating_add(u32::try_from(labels.len()).unwrap_or_default())
            .saturating_sub(1);
        let descending: Vec<String> = (FIRST_PACKAGE_VERSION..=newest)
            .rev()
            .map(package_version_label)
            .collect();
        assert_eq!(
            labels, descending,
            "case {case}: expected the history numbered newest version first down to the \
             package's first, got {labels:?}"
        );
        assert_eq!(
            package["AvailablePackageVersion"].as_str(),
            labels.first().map(String::as_str),
            "case {case}: expected the newest version of the history as the available one, got \
             {package:?}"
        );
        assert!(
            resolved.insert(id.clone()),
            "case {case}: expected each id reported once, got the repeated {id}"
        );
    }
    assert_eq!(
        resolved.len(),
        listing.len(),
        "case the visible set: expected every listed id to resolve, got {resolved:?}"
    );
}
