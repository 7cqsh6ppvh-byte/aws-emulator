// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the DEFAULT BUILD of a published add-on — the build
//! `DescribeAddonVersions` flags `defaultVersion` and the one `CreateAddon`
//! installs when the caller names no `addonVersion` — driven over the wire
//! through the same `MultiServiceRouter` the production binary mounts.
//!
//! The RULE under test: **`AddonInfo$addonVersions` is the add-on's own published
//! build table, one `AddonVersionInfo` per published build newest first, and
//! `Compatibility$defaultVersion` marks the add-on's DEFAULT BUILD — the newest
//! build the catalog publishes — on EVERY compatibility row that build carries,
//! while every other build carries it on none. So a caller reads ONE default
//! version per add-on out of the listing, and a listing filtered to a Kubernetes
//! version reports a build it keeps exactly as the unfiltered listing does: a
//! filter selects builds, it does not rewrite them.**
//!
//! Which build an INSTALL resolves to is a different question — a cluster running
//! a version the default build dropped is installed with the newest build that
//! still supports it — and `addon_version_lines.rs` covers that one.
//!
//! The rows differ along what the rule generalises over: every add-on the catalog
//! publishes (the ones Amazon EKS builds, the upstream projects it curates, the
//! AWS Marketplace listings and the vendor rebuilds), add-ons with one published
//! build and with several, add-ons whose published line reaches the default
//! Kubernetes version and add-ons whose line ended before it, and every
//! Kubernetes version the published calendar carries. Nothing here writes a
//! version, a build or a date out: the calendar comes from
//! `DescribeClusterVersions` and the builds from `DescribeAddonVersions`, so these
//! cases keep asserting the rule as the published tables grow.

use std::collections::{BTreeMap, BTreeSet};

use smithy_server_runtime::MultiServiceRouter;

use crate::addon_versions::{
    addons, calendar_cluster_versions, compatibilities_of, describe_addon_versions, flagged_builds,
    string_member, supported_minors, versions_of, whole_catalog,
};
use crate::wire::{call, emulator, encode_label};

/// The region every request in this suite is signed for.
const REGION: &str = "us-west-2";

/// The Kubernetes version Amazon EKS creates a cluster at when the caller names
/// none, read out of the published calendar rather than written here: the row
/// `DescribeClusterVersions` flags `defaultVersion`.
async fn default_cluster_version(router: &MultiServiceRouter) -> String {
    let answer = call(router, REGION, "GET", "/cluster-versions?defaultOnly=true", "").await;
    assert_eq!(
        answer.status, 200,
        "setup DescribeClusterVersions: expected HTTP 200, got {answer:?}"
    );
    let rows = answer.body["clusterVersions"]
        .as_array()
        .unwrap_or_else(|| panic!("expected a clusterVersions list, got {:?}", answer.body))
        .clone();
    assert_eq!(
        rows.len(),
        1,
        "setup defaultOnly: expected exactly the default row, got {rows:?}"
    );
    string_member(&rows[0], "clusterVersion")
}

/// Every Kubernetes version the published calendar carries, newest first — the
/// out-of-support rows included, since a published build still names them.
async fn published_calendar(router: &MultiServiceRouter) -> Vec<String> {
    let versions = calendar_cluster_versions(router, true).await;
    assert!(
        versions.len() > 1,
        "setup DescribeClusterVersions: expected the published calendar, got {versions:?}"
    );
    versions
}

// ---------------------------------------------------------------------------
// RULE: the add-on's default build — the newest build the catalog publishes — is
// flagged on every compatibility row it carries, and no row of any other build
// is flagged, so a caller reads exactly one default version per add-on. This
// holds for an add-on whose published line ended before the Kubernetes version
// clusters are created at by default as much as for one still offered for it.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_published_default_build_is_flagged_on_every_row_it_carries() {
    let router = emulator();
    let default_version = default_cluster_version(&router).await;
    let catalog = addons(&whole_catalog(&router).await);
    assert!(
        catalog.len() > 1,
        "setup: the catalog must publish add-ons, got {catalog:?}"
    );

    // Both classes must be exercised, or the case says nothing about either: the
    // add-ons still offered for the default Kubernetes version, and the ones
    // whose published line ended before it — whose newest build is flagged all
    // the same.
    let mut offered_for_default = 0_usize;
    let mut ended_before_default = 0_usize;
    for addon in &catalog {
        let addon_name = string_member(addon, "addonName");
        let builds = versions_of(addon);
        assert!(
            !builds.is_empty(),
            "case {addon_name}: a published add-on reports its builds, got {addon:?}"
        );
        let newest = string_member(&builds[0], "addonVersion");
        assert_eq!(
            flagged_builds(addon),
            vec![newest.clone()],
            "case {addon_name}: expected the newest published build {newest} flagged and no \
             other, got {:?}",
            addon["addonVersions"]
        );
        for (index, build) in builds.iter().enumerate() {
            let version = string_member(build, "addonVersion");
            let case = format!("{addon_name}/{version}");
            let rows = compatibilities_of(build);
            assert!(
                !rows.is_empty(),
                "case {case}: a published build names the versions it supports, got {build:?}"
            );
            let expected = index == 0;
            for row in &rows {
                let minor = string_member(row, "clusterVersion");
                assert_eq!(
                    row["defaultVersion"].as_bool(),
                    Some(expected),
                    "case {case} on {minor}: the flag belongs to the build, so every row of \
                     the default build carries it and every row of another build does not, got \
                     {row:?}"
                );
            }
        }
        let mut published_for: BTreeSet<String> = BTreeSet::new();
        for build in &builds {
            published_for.extend(supported_minors(build));
        }
        if published_for.contains(&default_version) {
            offered_for_default += 1;
        } else {
            ended_before_default += 1;
        }
    }
    assert!(
        offered_for_default > 1,
        "setup: the catalog must publish add-ons offered for {default_version}, got \
         {offered_for_default}"
    );
    assert!(
        ended_before_default > 0,
        "setup: the catalog must publish an add-on whose published line ended before \
         {default_version}, got {ended_before_default}"
    );
}

// ---------------------------------------------------------------------------
// RULE: a `kubernetesVersion` filter selects WHICH builds a listing carries; a
// build it keeps is reported exactly as the unfiltered listing reports it — its
// whole published compatibility set, with the same `defaultVersion` flags.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_filtered_listing_reports_a_kept_build_as_the_whole_catalog_does() {
    let router = emulator();
    let calendar = published_calendar(&router).await;
    let catalog = addons(&whole_catalog(&router).await);
    // What the unfiltered catalog says, per add-on.
    let unfiltered: BTreeMap<String, serde_json::Value> = catalog
        .iter()
        .map(|addon| (string_member(addon, "addonName"), addon.clone()))
        .collect();

    let mut kept_builds = 0_usize;
    for minor in &calendar {
        let answer =
            describe_addon_versions(&router, &format!("kubernetesVersion={minor}&maxResults=100"))
                .await;
        assert_eq!(
            answer.status, 200,
            "case kubernetesVersion {minor}: expected HTTP 200, got {answer:?}"
        );
        for addon in addons(&answer) {
            let addon_name = string_member(&addon, "addonName");
            let case = format!("{addon_name} on {minor}");
            let published = unfiltered
                .get(&addon_name)
                .unwrap_or_else(|| panic!("case {case}: the whole catalog must publish it"));
            // A kept build is the record the whole catalog carries, byte for byte.
            for build in versions_of(&addon) {
                let version = string_member(&build, "addonVersion");
                let whole = versions_of(published)
                    .into_iter()
                    .find(|candidate| string_member(candidate, "addonVersion") == version)
                    .unwrap_or_else(|| {
                        panic!(
                            "case {case}/{version}: a filtered listing reports a build the \
                             catalog publishes, got {:?}",
                            published["addonVersions"]
                        )
                    });
                assert_eq!(
                    build, whole,
                    "case {case}/{version}: a filter selects builds, it does not rewrite one — \
                     expected the catalog's own record {whole:?}, got {build:?}"
                );
                // Every kept build supports the version asked for; the filter is
                // what it says it is.
                assert!(
                    supported_minors(&build).iter().any(|named| named == minor),
                    "case {case}/{version}: a kept build supports the version asked for, got \
                     {build:?}"
                );
                kept_builds += 1;
            }
            // Only the add-on's own default build is flagged, whichever version the
            // listing was filtered to.
            for version in flagged_builds(&addon) {
                assert!(
                    flagged_builds(published).contains(&version),
                    "case {case}: a filtered listing flags the catalog's own default build and \
                     no other, got {version} flagged against {:?}",
                    published["addonVersions"]
                );
            }
        }
    }
    assert!(
        kept_builds > 1,
        "setup: the filtered listings must keep builds to assert about, got {kept_builds}"
    );
}

// ---------------------------------------------------------------------------
// RULE: `addonVersions` is the add-on's published build table — the builds it
// publishes and no others, newest first, each with its own compatibility run —
// so two add-ons publish different histories and an add-on with several builds
// reports each of them once.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_addons_builds_are_its_own_published_table() {
    let router = emulator();
    let catalog = addons(&whole_catalog(&router).await);
    let mut histories: BTreeSet<Vec<String>> = BTreeSet::new();
    let mut with_several_builds = 0_usize;

    for addon in &catalog {
        let addon_name = string_member(addon, "addonName");
        let builds: Vec<String> = versions_of(addon)
            .iter()
            .map(|build| string_member(build, "addonVersion"))
            .collect();
        let distinct: BTreeSet<&String> = builds.iter().collect();
        assert_eq!(
            distinct.len(),
            builds.len(),
            "case {addon_name}: a published build is reported once, got {builds:?}"
        );
        if builds.len() > 1 {
            with_several_builds += 1;
        }
        histories.insert(builds);

        // Each build names its own compatibility run, and the add-on's builds do
        // not all name the same single version: the history is a table, not one
        // row repeated.
        for build in versions_of(addon) {
            let case = format!("{addon_name}/{}", string_member(&build, "addonVersion"));
            let supported = supported_minors(&build);
            assert!(
                !supported.is_empty(),
                "case {case}: a published build names the Kubernetes versions it supports, got \
                 {supported:?}"
            );
        }
    }
    assert!(
        with_several_builds > 1,
        "setup: the catalog must publish add-ons with several builds, got {with_several_builds}"
    );
    assert!(
        histories.len() > 1,
        "case the published histories: a catalog that publishes one history for every add-on \
         cannot answer which builds an add-on has, got {histories:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE: a name-filtered listing of an add-on whose published builds the catalog
// CITES reports exactly those builds, newest first, each over its own cited run
// of Kubernetes versions — including an add-on whose line ended, which keeps the
// builds it published.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_cited_build_tables_builds_are_served_newest_first_over_their_own_run() {
    let router = emulator();
    let calendar = published_calendar(&router).await;
    let catalog = addons(&whole_catalog(&router).await);

    for addon in &catalog {
        let addon_name = string_member(addon, "addonName");
        let named = describe_addon_versions(
            &router,
            &format!("addonName={}", encode_label(&addon_name)),
        )
        .await;
        assert_eq!(
            named.status, 200,
            "case {addon_name}: expected HTTP 200, got {named:?}"
        );
        let listed = addons(&named);
        assert_eq!(
            listed.len(),
            1,
            "case {addon_name}: a name-filtered listing reports that add-on alone, got {:?}",
            named.body["addons"]
        );
        // The name-filtered answer is the same record the whole catalog carries:
        // the filter selects rows, it does not compose them.
        assert_eq!(
            listed[0], *addon,
            "case {addon_name}: expected the catalog's own record, got {:?}",
            listed[0]
        );

        for build in versions_of(&listed[0]) {
            let version = string_member(&build, "addonVersion");
            let case = format!("{addon_name}/{version}");
            let supported = supported_minors(&build);
            // One unbroken run of published calendar rows, newest first.
            let expected: Vec<String> = calendar
                .iter()
                .skip_while(|minor| **minor != supported[0])
                .take(supported.len())
                .cloned()
                .collect();
            assert_eq!(
                supported, expected,
                "case {case}: expected one unbroken run of published rows newest first from {}, \
                 got {supported:?}",
                supported[0]
            );
        }
    }
}
