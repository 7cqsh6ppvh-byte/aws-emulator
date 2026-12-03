// SPDX-License-Identifier: CC0-1.0

//! The packages the SERVICE publishes, which every account sees beside the ones
//! it created itself.
//!
//! `DescribePackages` "describes all packages available to Amazon ES" — not "the
//! packages this account created" — so the plugin packages the service publishes
//! for a domain to take are part of the set every package READ answers from: a
//! client discovers an installable plugin by listing it, reads its versions with
//! `GetPackageVersionHistory` to pick a `PackageVersion`, and then associates one
//! with a domain.
//!
//! WHICH packages those are is NOT this surface's to decide. A package is ONE
//! resource of the service, published through TWO API versions — the 2015-01-01
//! Elasticsearch surface this crate serves and the 2021-01-01 OpenSearch surface
//! (`service-com-amazonaws-opensearch-amazonopensearchservice`) — exactly as a
//! domain is ([`super::opensearch_surface`]). So the catalog is read from the one
//! place that states it ([`opensearch::published_packages`]) and only RENAMED into
//! the 2015-01-01 vocabulary here: the two surfaces cannot publish two different
//! catalogs for one service, and a row added there is published by both.
//!
//! What this surface publishes of a package is what its own model declares. A
//! `PackageDetails` here carries no engine version, no plugin properties, no
//! package configuration and no owner, so those are dropped rather than reported
//! under names this model does not carry — and because a ZIP plugin package is
//! built against ONE engine release, one plugin is as many packages as there are
//! releases it is published for, each with its own `PackageID`, which is what this
//! surface distinguishes them by.
//!
//! A published package is the SERVICE's resource, not the account's, so nothing
//! here is inserted into the store: every answer about one is projected from the
//! same read-only catalog row on each call, so two reads of it agree, no read of
//! it writes, and it is the same package in every Region.

use super::*;

use ::service_com_amazonaws_opensearch_amazonopensearchservice::state as opensearch;

/// One published package as the record every package operation of THIS surface
/// answers from.
///
/// The content of a published package is held by the service rather than in a
/// caller's bucket, so it names no Amazon S3 source; it is published already in
/// place, so no copy is owed it and the status every read reports is
/// [`PACKAGE_STATUS_AVAILABLE`] — which is what [`Package::available_at`] in the
/// past states, rather than a second status field beside the computed one.
fn projected(published: &opensearch::Package) -> Package {
    Package {
        package_id: published.package_id.clone(),
        package_name: published.package_name.clone(),
        // `PackageType` carries the SERVICE's value for the package: this model's
        // enum lists only `TXT-DICTIONARY` ("currently supports only
        // TXT-DICTIONARY", the member's own doc), while the service publishes
        // plugin packages on this wire too, so the stored value is reported as it
        // is rather than clamped to the enum this surface's snapshot declares.
        package_type: published.package_type.clone(),
        package_description: published.description.clone(),
        source: PackageSource::default(),
        created_at: published.created_at,
        last_updated_at: published.updated_at,
        available_at: published.created_at,
        versions: published
            .versions
            .iter()
            .map(|revision| PackageVersionRecord {
                // The version's label comes from the surface that numbers it, so
                // one version of one package is named the same on both — the two
                // spellings are one form, written once per surface.
                version: opensearch::package_version_label(revision.version),
                commit_message: revision.commit_message.clone(),
                created_at: revision.created_at,
            })
            .collect(),
    }
}

/// The published catalog as this surface's records, derived ONCE and held for the
/// life of the process.
///
/// The rows are immutable reference data, so their projection is the same on every
/// call: deriving it once is what keeps a package read — which resolves an id
/// against the whole catalog — from re-projecting every row per request, the reason
/// the surface that states the rows derives its own records once too
/// (`opensearch::state`'s `published_catalog`).
///
/// In the order the CATALOG publishes its packages, which is the order the surface
/// that states the rows reports them in: a package is ONE resource of the service
/// published through two API versions, so the two surfaces cannot publish one catalog
/// in two sequences. That order is a property of the rows rather than of how they were
/// written, so it is stable across reads and a pagination token can name a place in it.
fn published_catalog() -> &'static [Package] {
    static CATALOG: ::std::sync::OnceLock<Vec<Package>> = ::std::sync::OnceLock::new();
    CATALOG.get_or_init(|| {
        opensearch::published_packages()
            .iter()
            .map(projected)
            .collect()
    })
}

/// The whole published catalog as this surface's records, in the order the catalog
/// publishes them.
pub fn published_packages() -> Vec<Package> {
    published_catalog().to_vec()
}

/// The published package carrying `package_id`, if the catalog publishes one.
///
/// Resolved against the records above rather than against the source rows, so a
/// read of one published package answers from the same projection a listing of
/// them does.
pub fn published_package(package_id: &str) -> Option<Package> {
    published_catalog()
        .iter()
        .find(|package| package.package_id == package_id)
        .cloned()
}

/// The syntax a `PackageDetails$PackageName` has to satisfy on THIS surface, as
/// its member declares it.
const PACKAGE_NAME_PATTERN: &str = r"^[a-z][a-z0-9\-]+$";

/// [`PACKAGE_NAME_PATTERN`] compiled once, as the pattern is a constant rather
/// than anything a request carries.
static PACKAGE_NAME: ::std::sync::LazyLock<::regex::Regex> = ::std::sync::LazyLock::new(|| {
    ::regex::Regex::new(PACKAGE_NAME_PATTERN).expect("the package name syntax is a valid expression")
});

/// The length `PackageDetails$PackageName` is declared with here, as an inclusive
/// range: `@length(3, 28)`.
const PACKAGE_NAME_CHARS: ::std::ops::RangeInclusive<usize> = 3..=28;

/// The longest `PackageDetails$PackageDescription` this surface reports one
/// through: `@length(0, 1024)`.
const MAX_PACKAGE_DESCRIPTION_CHARS: usize = 1024;

/// Whether every published package satisfies the constraints THIS surface's
/// `PackageDetails` declares for the members it reports one through:
///
/// ```text
/// smithy_query(query="shape",shape="PackageDetails",model_path="services/service-com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015/smithy-model/com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015.json")
/// ```
///
/// The catalog is stated for the OTHER surface, whose own members are wider (a
/// package name there is `@length(3, 256)`), so this is the one check that a row
/// it gains is a row this surface can publish at all. Held by this crate's
/// published-catalog suite.
pub fn catalog_fits_this_surface() -> bool {
    published_packages().iter().all(|package| {
        PACKAGE_NAME_CHARS.contains(&package.package_name.chars().count())
            && PACKAGE_NAME.is_match(&package.package_name)
            && package
                .package_description
                .as_ref()
                .is_none_or(|description| {
                    description.chars().count() <= MAX_PACKAGE_DESCRIPTION_CHARS
                })
    })
}
