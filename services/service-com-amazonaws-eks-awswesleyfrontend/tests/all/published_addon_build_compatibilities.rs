// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for what a `kubernetesVersion`-narrowed `DescribeAddonVersions`
//! reports about the builds it keeps, and for which build the listing flags as the
//! add-on's default version.
//!
//! The RULE under test: **the `kubernetesVersion` filter selects WHICH published
//! builds a listing carries — the ones that support the version asked for — and a
//! build it keeps is reported exactly as the unfiltered catalog reports it: its
//! WHOLE published compatibility set, with `Compatibility$defaultVersion` marking
//! the add-on's DEFAULT BUILD (the newest build the catalog publishes) on every
//! row that build carries and no row of any other build.** A filter selects rows,
//! it does not rewrite one; and the flag belongs to the BUILD, so a caller reads
//! one default version per add-on out of the listing rather than one answer per
//! Kubernetes version.
//!
//! Which build an INSTALL resolves to is the other question, and is unchanged: a
//! cluster running a version the default build dropped is installed with the
//! newest build that still supports it (`addon_version_records.rs` and
//! `addon_catalog_coverage.rs` drive that round trip through `CreateAddon`), and
//! `addon_default_build.rs` asserts the flag itself over the WHOLE catalog. What
//! this suite adds is the per-add-on table: named classes of add-on, every
//! Kubernetes version the calendar carries AND one it does not, and the
//! requirement that the discriminating case (a version with a published build but
//! no flagged default) actually occurs.
//!
//! The rows differ along what the rule generalises over: add-ons with one
//! published build and with several, an Amazon EKS-managed add-on whose newest
//! line dropped the cluster versions its oldest builds still support, an add-on
//! whose published line ended before the newest cluster version, a Marketplace
//! listing, a vendor rebuild — crossed with EVERY Kubernetes version the published
//! calendar carries plus one it does not carry at all. Nothing here writes a build
//! or a cluster version out: the calendar comes from `DescribeClusterVersions` and
//! the builds from the unfiltered `DescribeAddonVersions`, so the cases keep
//! asserting the rule as the published tables grow.

use std::collections::{BTreeMap, BTreeSet};

use smithy_server_runtime::MultiServiceRouter;

use crate::addon_versions::{
    addons, calendar_cluster_versions, describe_addon_configuration, describe_addon_versions,
    is_flagged_default as build_is_flagged_default, string_member, supported_minors, versions_of,
};
use crate::wire::{emulator, encode_label};

/// The add-ons the table runs over, each with what makes it a case of its own.
///
/// SOURCE: the catalog's own rows (`crate::state::addon_catalog`'s
/// `ADDON_CATALOG`, its published build tables and the vendor rebuilds beside
/// them), read back through `DescribeAddonVersions` rather than written out here.
const ADDONS: &[(&str, &str)] = &[
    (
        "aws-efs-csi-driver",
        "an Amazon EKS-managed driver whose oldest published builds support cluster versions \
         its newest line dropped, so some versions have a build but no flagged default",
    ),
    (
        "adot",
        "an Amazon EKS-managed operator with several builds of two releases, all over one \
         window",
    ),
    (
        "accuknox_kubearmor",
        "a Marketplace listing with ONE published build, over cluster versions that have left \
         support",
    ),
    (
        "netapp_trident-operator",
        "a Marketplace listing with two builds of one release line",
    ),
    (
        "chainguard_aws-efs-csi-driver-fips",
        "a vendor's rebuild, whose builds are its own listing's rather than the rebuilt \
         add-on's",
    ),
    (
        "vpc-cni",
        "an Amazon EKS-managed add-on whose build line runs to the newest cluster version",
    ),
];

/// A Kubernetes version the published calendar does not carry at all, so no build
/// names it.
const UNPUBLISHED_VERSION: &str = "1.11";

/// Every Kubernetes version the published calendar carries, newest first, read out
/// of `DescribeClusterVersions` with `includeAll` so the out-of-support rows a
/// published build still names are part of the table.
async fn published_calendar(router: &MultiServiceRouter) -> Vec<String> {
    let versions = calendar_cluster_versions(router, true).await;
    assert!(
        versions.len() > 3,
        "setup DescribeClusterVersions: expected the published calendar, got {versions:?}"
    );
    versions
}

/// The one record a name-filtered listing reports for `addon_name`, unfiltered by
/// Kubernetes version — the add-on's whole published build table.
async fn published_record(router: &MultiServiceRouter, addon_name: &str) -> serde_json::Value {
    let answer = describe_addon_versions(
        router,
        &format!("addonName={}&maxResults=100", encode_label(addon_name)),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "setup {addon_name}: expected HTTP 200, got {answer:?}"
    );
    let listed = addons(&answer);
    assert_eq!(
        listed.len(),
        1,
        "setup {addon_name}: a name-filtered listing reports that add-on alone, got {:?}",
        answer.body["addons"]
    );
    listed[0].clone()
}

/// The builds of one record, by `addonVersion`.
fn builds_by_version(record: &serde_json::Value) -> BTreeMap<String, serde_json::Value> {
    versions_of(record)
        .iter()
        .map(|build| (string_member(build, "addonVersion"), build.clone()))
        .collect()
}

// ---------------------------------------------------------------------------
// RULE: the filter selects builds and rewrites none — a kept build is the
// catalog's own record, whole compatibility set and flags included; a version no
// build supports keeps nothing.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_version_filter_selects_published_builds_and_rewrites_none() {
    let router = emulator();
    let calendar = published_calendar(&router).await;

    // The discriminating case must actually occur, or the table says nothing about
    // it: an add-on and a cluster version for which the catalog publishes a build
    // the newest line dropped.
    let mut versions_without_a_flagged_build = 0_usize;
    let mut kept_builds = 0_usize;

    for (addon_name, kind) in ADDONS {
        let record = published_record(&router, addon_name).await;
        let whole = builds_by_version(&record);
        assert!(
            !whole.is_empty(),
            "setup {addon_name} ({kind}): the catalog must publish builds, got {record:?}"
        );

        for cluster_version in calendar.iter().chain([UNPUBLISHED_VERSION.to_string()].iter()) {
            let case = format!("{addon_name} on {cluster_version}");
            let answer = describe_addon_versions(
                &router,
                &format!(
                    "addonName={}&kubernetesVersion={}&maxResults=100",
                    encode_label(addon_name),
                    encode_label(cluster_version)
                ),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case}: expected HTTP 200, got {answer:?}"
            );

            // What the catalog's own table says the answer must carry.
            let expected: BTreeSet<String> = whole
                .iter()
                .filter(|(_, build)| {
                    supported_minors(build)
                        .iter()
                        .any(|named| named == cluster_version)
                })
                .map(|(version, _)| version.clone())
                .collect();
            let listed = addons(&answer);
            if expected.is_empty() {
                assert!(
                    listed.is_empty(),
                    "case {case} ({kind}): no published build names this version, so the \
                     listing keeps nothing, got {:?}",
                    answer.body["addons"]
                );
                continue;
            }
            assert_eq!(
                listed.len(),
                1,
                "case {case}: the add-on asked for is reported once, got {:?}",
                answer.body["addons"]
            );
            let reported = builds_by_version(&listed[0]);
            assert_eq!(
                reported.keys().cloned().collect::<BTreeSet<String>>(),
                expected,
                "case {case} ({kind}): expected the published builds that support this version, \
                 got {:?}",
                reported.keys().collect::<Vec<&String>>()
            );
            for (version, build) in &reported {
                let build_case = format!("{case}/{version}");
                let published = whole.get(version).unwrap_or_else(|| {
                    panic!("case {build_case}: a kept build is one the catalog publishes")
                });
                assert_eq!(
                    build, published,
                    "case {build_case}: a filter selects builds, it does not rewrite one — \
                     expected the catalog's own record {published:?}, got {build:?}"
                );
                kept_builds += 1;
            }
            if !reported.values().any(build_is_flagged_default) {
                versions_without_a_flagged_build += 1;
            }
        }
    }

    assert!(
        kept_builds > ADDONS.len(),
        "setup: the filtered listings must keep builds to assert about, got {kept_builds}"
    );
    assert!(
        versions_without_a_flagged_build > 0,
        "setup: the table must cover a cluster version the catalog publishes a build for but \
         whose default build does not support it, got {versions_without_a_flagged_build}"
    );
}

// ---------------------------------------------------------------------------
// RULE: a build the listing publishes is a build the rest of the catalog
// resolves — the per-build reads answer for every `addonVersion` the listing
// names, so the version a client reads out of the listing is one it can go on to
// use, whichever of an add-on's published builds it picks.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_published_build_resolves_through_the_per_build_read() {
    let router = emulator();
    let mut resolved = 0_usize;

    for (addon_name, kind) in ADDONS {
        let record = published_record(&router, addon_name).await;
        let builds = versions_of(&record);
        assert!(
            !builds.is_empty(),
            "setup {addon_name} ({kind}): the catalog must publish builds, got {record:?}"
        );
        for build in &builds {
            let version = string_member(build, "addonVersion");
            let case = format!("{addon_name}/{version} ({kind})");
            let answer = describe_addon_configuration(&router, addon_name, &version).await;
            assert_eq!(
                answer.status, 200,
                "case {case}: a build the listing publishes must resolve through the per-build \
                 read, got {answer:?}"
            );
            assert_eq!(
                answer.body["addonName"],
                serde_json::json!(addon_name),
                "case {case}: the read answers about the add-on asked for, got {:?}",
                answer.body["addonName"]
            );
            assert_eq!(
                answer.body["addonVersion"],
                serde_json::json!(version),
                "case {case}: the read answers about the build asked for, got {:?}",
                answer.body["addonVersion"]
            );
            resolved += 1;
        }
    }

    assert!(
        resolved > ADDONS.len(),
        "setup: the table must cover add-ons with several published builds, got {resolved}"
    );
}
