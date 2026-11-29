// SPDX-License-Identifier: CC0-1.0

//! WHICH packages the service's own catalog publishes, end to end over the wire.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The harness comes from [`super::domain_lifecycle`]
//! and the listing and history readers from [`super::published_package_catalog`]; this
//! suite adds no second copy of either.
//!
//! The rule under test: the catalog publishes exactly the packages the service VENDS —
//! separately licensed third-party plugins, each owned by its vendor, built against ONE
//! engine release and published for every release the service offers from the one the
//! vendor first built it for — and publishes nothing a domain already runs, because a
//! plugin the engine's own distribution ships is installed with the engine and is no
//! package a client can associate.
//!
//! So the assertions span a SET of inputs rather than one entry: every package the
//! listing publishes (crossed with the members a `PackageDetails` carries and with the
//! history read of the same package), every plugin name of the engine's bundled set,
//! and, for every row of the catalog, every release the service offers — the plugin's
//! own earliest release, the newest release the service offers, and the release just
//! BELOW the earliest, which is published nothing.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::ops::types::REQUIREMENT_LEVEL_VALUES;
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    published_package_id, published_packages, PACKAGE_STATUS_AVAILABLE, PACKAGE_TYPE_ZIP_PLUGIN,
    PUBLISHED_PACKAGES, REQUIREMENT_LEVEL_REQUIRED, SUPPORTED_ENGINE_VERSIONS,
};

use super::domain_lifecycle::{string_member, Emulator, PREFIX};
use super::published_package_catalog::{
    describe, history, instant, reported, service_published, version_entries, whole_listing,
};

/// The engine line a vended plugin is published for: the one the service's current
/// releases are on, as `EngineVersion`'s own pattern
/// `^Elasticsearch_[0-9]{1}\.[0-9]{1,2}$|^OpenSearch_[0-9]{1,2}\.[0-9]{1,2}$` spells it.
const OPENSEARCH_LINE: &str = "OpenSearch_";

/// Plugin names the catalog publishes NO package of.
///
/// Source: the plugin set the engine's own distribution ships and the service installs
/// on every domain it runs — the `analysis-*` tokenizers and token filters, the
/// `mapper-*` field types and the ingest processor. A client cannot install one, because
/// its domain already has it, so none of them is a package the service vends. The rows
/// below are the names of that set, and no case of this suite needs any one of them in
/// particular.
const ENGINE_BUNDLED_PLUGINS: [&str; 12] = [
    "analysis-icu",
    "analysis-kuromoji",
    "analysis-nori",
    "analysis-phonetic",
    "analysis-seunjeon",
    "analysis-smartcn",
    "analysis-stempel",
    "analysis-ukrainian",
    "ingest-attachment",
    "mapper-annotated-text",
    "mapper-murmur3",
    "mapper-size",
];

/// The packages the listing reports for one filter field and value.
async fn filtered(emulator: &Emulator, field: &str, value: &str, case: &str) -> Vec<Value> {
    let answer = describe(
        emulator,
        json!({ "Filters": [{ "Name": field, "Value": [value] }] }),
    )
    .await;
    reported(&answer, case)
}

/// The packages the listing reports for a plugin NAME and one engine release — the pair
/// a package of the catalog is published for.
async fn published_for(
    emulator: &Emulator,
    name: &str,
    engine_version: &str,
    case: &str,
) -> Vec<Value> {
    let answer = describe(
        emulator,
        json!({
            "Filters": [
                { "Name": "PackageName", "Value": [name] },
                { "Name": "EngineVersion", "Value": [engine_version] },
            ],
        }),
    )
    .await;
    reported(&answer, case)
}

#[tokio::test]
async fn every_published_package_is_a_separately_licensed_vended_plugin() {
    let emulator = Emulator::new();
    let published = service_published(&whole_listing(&emulator, "the published catalog").await);
    assert!(
        !published.is_empty(),
        "case the published catalog: expected the packages the service vends, got none"
    );

    // The releases a client can actually run, read over the wire from the catalog it
    // picks an engine version from, so a package built for a release nothing runs would
    // be one no domain could take.
    let answer = emulator
        .call("GET", &format!("{PREFIX}/opensearch/versions"), None)
        .await;
    let offered: BTreeSet<String> = answer.body["Versions"]
        .as_array()
        .unwrap_or_else(|| panic!("case ListVersions: expected a Versions array, got {:?}", answer.body))
        .iter()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect();

    for package in &published {
        let name = string_member(package, "PackageName", "a published package");
        let engine_version = string_member(package, "EngineVersion", &name);
        let case = format!("{name} for {engine_version}");

        assert!(
            engine_version.starts_with(OPENSEARCH_LINE),
            "case {case}: a vended plugin is built for the engine line the service's current \
             releases are on, got {engine_version}"
        );
        assert!(
            offered.contains(&engine_version),
            "case {case}: expected a release the service offers, got the offered set {offered:?}"
        );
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

        // The owner is the VENDOR: neither this account, which created none of these,
        // nor an empty value a client could not tell a vendor from.
        let owner = string_member(package, "PackageOwner", &case);
        assert!(
            !owner.is_empty() && owner != ::engine::emulator_account_id(),
            "case {case}: expected the vendor that publishes the plugin, got {owner:?}"
        );

        // The configuration a client reads before associating: the licence it must
        // supply, where to put it, whether the plugin takes configuration of its own and
        // whether changing that configuration replaces the domain's nodes.
        let configuration = &package["AvailablePackageConfiguration"];
        assert_eq!(
            configuration["LicenseRequirement"].as_str(),
            Some(REQUIREMENT_LEVEL_REQUIRED),
            "case {case}: a vended plugin is licensed separately from the service, got \
             {configuration:?}"
        );
        assert!(
            configuration["LicenseFilepath"]
                .as_str()
                .is_some_and(|path| !path.is_empty()),
            "case {case}: expected the relative path the licence is read from, got \
             {configuration:?}"
        );
        assert!(
            configuration["ConfigurationRequirement"]
                .as_str()
                .is_some_and(|level| REQUIREMENT_LEVEL_VALUES.contains(&level)),
            "case {case}: expected one of the modelled requirement levels, got {configuration:?}"
        );
        assert_eq!(
            configuration["RequiresRestartForConfigurationUpdate"].as_bool(),
            Some(true),
            "case {case}: a plugin is installed by replacing the domain's nodes, got \
             {configuration:?}"
        );

        // The plugin inside the archive, which the service knows because it publishes
        // the archive.
        let properties = &package["AvailablePluginProperties"];
        for member in ["Name", "Description", "Version", "ClassName"] {
            assert!(
                properties[member]
                    .as_str()
                    .is_some_and(|value| !value.is_empty()),
                "case {case}: expected the plugin's {member}, got {properties:?}"
            );
        }
        assert!(
            properties["UncompressedSizeInBytes"]
                .as_i64()
                .is_some_and(|size| size > 0),
            "case {case}: expected the unpacked size of the plugin, got {properties:?}"
        );

        // The same package read by its id: the history a client picks a version from,
        // newest first, and the version the listing reports as available is its newest.
        let id = string_member(package, "PackageID", &case);
        let read = history(&emulator, &id, "").await;
        assert_eq!(
            read.body["PackageID"].as_str(),
            Some(id.as_str()),
            "case GetPackageVersionHistory({case}): expected the requested id echoed, got {:?}",
            read.body
        );
        let versions = version_entries(&read, &case);
        assert!(
            !versions.is_empty(),
            "case GetPackageVersionHistory({case}): expected the package's versions, got {:?}",
            read.body
        );
        for pair in versions.windows(2) {
            assert!(
                instant(&pair[0], "CreatedAt", &case) > instant(&pair[1], "CreatedAt", &case),
                "case GetPackageVersionHistory({case}): expected the newest version first, got \
                 {pair:?}"
            );
        }
        for entry in &versions {
            assert_eq!(
                entry["PackageConfiguration"]["LicenseRequirement"].as_str(),
                Some(REQUIREMENT_LEVEL_REQUIRED),
                "case GetPackageVersionHistory({case}): expected the version's own \
                 configuration, got {entry:?}"
            );
            assert_eq!(
                entry["PluginProperties"]["Name"].as_str(),
                Some(name.as_str()),
                "case GetPackageVersionHistory({case}): expected the plugin of that version, \
                 got {entry:?}"
            );
        }
        assert_eq!(
            package["AvailablePackageVersion"].as_str(),
            versions[0]["PackageVersion"].as_str(),
            "case {case}: expected the newest version of its history as the available one, got \
             {package:?} and {versions:?}"
        );
    }
}

#[tokio::test]
async fn the_catalog_publishes_no_plugin_the_engine_already_ships() {
    let emulator = Emulator::new();
    let listing = whole_listing(&emulator, "the published catalog").await;
    let names: BTreeSet<String> = listing
        .iter()
        .map(|package| string_member(package, "PackageName", "a published package"))
        .collect();

    for bundled in ENGINE_BUNDLED_PLUGINS {
        assert!(
            !names.contains(bundled),
            "case {bundled}: a plugin the engine ships is on every domain already, so the \
             catalog publishes no package of it, got the published names {names:?}"
        );
        let case = format!("DescribePackages(PackageName={bundled})");
        let selected = filtered(&emulator, "PackageName", bundled, &case).await;
        assert!(
            selected.is_empty(),
            "case {case}: expected no package of a plugin the engine ships, got {selected:?}"
        );
    }

    // The positive control: the names the catalog DOES publish are selected by the same
    // filter, so the empty answers above are about the plugin and not about the filter.
    for package in published_packages() {
        let case = format!("DescribePackages(PackageName={})", package.package_name);
        let selected = filtered(&emulator, "PackageName", &package.package_name, &case).await;
        assert!(
            !selected.is_empty(),
            "case {case}: expected the packages the service vends for that plugin, got none"
        );
    }
}

#[tokio::test]
async fn a_vended_plugin_is_published_for_every_release_from_the_one_it_was_built_for() {
    let emulator = Emulator::new();

    for row in PUBLISHED_PACKAGES {
        let releases = row.releases();
        assert_eq!(
            releases.first().copied(),
            Some(row.first_release),
            "case {}: expected the plugin published from the release it was first built for, \
             got {releases:?}",
            row.name
        );

        // Every release the service offers, crossed with the one package the catalog
        // publishes for it: a release at or after the plugin's first is published
        // exactly one package, and a release before it none at all. The bounds are in
        // the set — the first release itself and the newest release the service offers —
        // and so is the release just BELOW the first, which is published nothing.
        let mut ids: BTreeSet<String> = BTreeSet::new();
        let mut instants: Vec<(String, f64)> = Vec::new();
        for engine_version in SUPPORTED_ENGINE_VERSIONS {
            let expected = releases.contains(&engine_version);
            let case = format!("{} for {engine_version}", row.name);
            let selected = published_for(&emulator, row.name, engine_version, &case).await;
            assert_eq!(
                selected.len(),
                usize::from(expected),
                "case {case}: expected {} package(s) for that release, got {selected:?}",
                usize::from(expected)
            );
            let Some(package) = selected.first() else {
                continue;
            };

            // A package per (plugin, release) pair is a resource of its own: its own id,
            // derived from both, and its own publication instant.
            let id = string_member(package, "PackageID", &case);
            assert_eq!(
                id,
                published_package_id(row.name, engine_version),
                "case {case}: expected the id derived from the plugin and its release, got {id}"
            );
            assert!(
                ids.insert(id.clone()),
                "case {case}: expected an id of its own, got the already-published {id}"
            );
            instants.push((engine_version.to_owned(), instant(package, "CreatedAt", &case)));
        }

        assert_eq!(
            ids.len(),
            releases.len(),
            "case {}: expected one package per release it is published for, got {ids:?}",
            row.name
        );
        for pair in instants.windows(2) {
            assert!(
                pair[1].1 > pair[0].1,
                "case {}: expected the package of the later release published later, got \
                 {pair:?}",
                row.name
            );
        }
    }
}
