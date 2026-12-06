// SPDX-License-Identifier: CC0-1.0

//! The upgrade-compatibility TABLE this service publishes: the rows
//! `GetCompatibleKafkaVersions` answers with when a caller names no cluster.
//!
//! A published table, not a computed one. The model gives the answer a list of
//! `CompatibleKafkaVersion{sourceVersion, targetVersions}` and fixes nothing about
//! its CONTENT, so what the service publishes under each source is recorded
//! behaviour — like the version catalog itself
//! ([`crate::state::KAFKA_VERSION_CATALOG`]) and the valid-value lists the create
//! refusals advertise. It is served row for row, in published order, each row
//! carrying its OWN target list: the table publishes a source on as many rows as
//! the service publishes paths off it, two rows of one source carry two different
//! lists, and the rows are not ordered by release — three facts no rule over the
//! catalog can produce, which is why the table is recorded rather than derived.
//!
//! It is NOT the answer about ONE cluster's version. A cluster-scoped call asks
//! what the service would install on the cluster it names, which is the one
//! derivation behind that answer and behind the admission gate of an in-place
//! version update ([`crate::state::compatible_target_versions`]) — a question about
//! a version, not a row of a published table, and one this table cannot answer
//! because it publishes more than one row for a source.
//!
//! Every version named here, as a source or as a target, is one the catalog
//! publishes ([`crate::state::catalogued_kafka_versions`], which
//! [`published_matrix_names_catalogued_versions`] holds this table to), so a
//! version string reaching it that the catalog does not publish names no broker
//! software. The converse does NOT hold and is recorded as such: the service
//! publishes no row at all for one version its catalog carries, while publishing
//! several for others, which is one more reason the table is recorded rather than
//! projected from that catalog.

use super::*;

/// One ROW of the published upgrade-compatibility table: a source version
/// together with the target versions the service publishes under it on that row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompatibilityMatrixRow {
    /// The version a cluster this row is about runs, as the catalog spells it.
    pub source_version: &'static str,
    /// The versions this row publishes as upgrades of that source — in the order
    /// the service publishes them, which is the row's own order and not a sort.
    pub target_versions: &'static [&'static str],
}

/// One published row, written as the table below reads: the source, then the
/// targets published under it.
const fn published_row(
    source_version: &'static str,
    target_versions: &'static [&'static str],
) -> CompatibilityMatrixRow {
    CompatibilityMatrixRow {
        source_version,
        target_versions,
    }
}

/// The target list the service publishes under every legacy ZooKeeper-mode source
/// it still carries a path off: the same four versions, whichever of those
/// sources is asked about.
///
/// Named once because the published table repeats it row for row, rather than
/// because a rule derives it: the rows that carry it are written out below like
/// every other row.
const LEGACY_UPGRADE_TARGETS: &[&str] = &["3.6.0", "3.7.x", "3.8.x", "3.9.x"];

/// The upgrade-compatibility table Amazon MSK publishes to a caller that names no
/// cluster, ROW FOR ROW and in published order.
///
/// Recorded from the service's own answer. The rows are neither sorted nor
/// derived: the table publishes several rows for one source (each with its own
/// target list) and none at all for another the catalog carries, orders its rows
/// the way the service publishes them rather than by release, and publishes target
/// lists whose own order is not a sort either (the newest KRaft target the service
/// installs is named first on the KRaft rows) — facts a rule over the catalog
/// cannot produce, which is why the table is recorded here.
///
/// A client reads this table to pick the version it then passes to
/// `UpdateClusterKafkaVersion`, so a row it loses is an upgrade path a client
/// cannot discover and a row it gains is one the real service would refuse.
pub const PUBLISHED_COMPATIBILITY_MATRIX: &[CompatibilityMatrixRow] = &[
    published_row("3.9.x", &["3.9.x.kraft"]),
    published_row("3.9.x.kraft", &["4.1.x.kraft", "4.0.x.kraft"]),
    published_row("3.8.x", &["3.9.x"]),
    published_row("3.8.link", &[]),
    published_row(
        "3.7.x.kraft",
        &["4.1.x.kraft", "3.8.x.kraft", "3.9.x.kraft", "4.0.x.kraft"],
    ),
    published_row("2.4.1.1", LEGACY_UPGRADE_TARGETS),
    published_row("3.3.2", LEGACY_UPGRADE_TARGETS),
    published_row("3.5.1", LEGACY_UPGRADE_TARGETS),
    published_row("3.6.0", &["3.7.x", "3.8.x", "3.9.x"]),
    published_row("3.1.1", LEGACY_UPGRADE_TARGETS),
    published_row("3.2.0", LEGACY_UPGRADE_TARGETS),
    published_row("4.2.x.kraft", &[]),
    published_row("3.3.1", LEGACY_UPGRADE_TARGETS),
    published_row("3.4.0", LEGACY_UPGRADE_TARGETS),
    published_row("2.1.0", LEGACY_UPGRADE_TARGETS),
    published_row("2.2.1", LEGACY_UPGRADE_TARGETS),
    published_row("3.9.x.kraft", &["4.2.x.kraft"]),
    published_row("2.4.1", LEGACY_UPGRADE_TARGETS),
    published_row("2.5.1", LEGACY_UPGRADE_TARGETS),
    published_row("2.6.1", LEGACY_UPGRADE_TARGETS),
    published_row("2.6.2", LEGACY_UPGRADE_TARGETS),
    published_row("2.6.3", LEGACY_UPGRADE_TARGETS),
    published_row("2.7.1", LEGACY_UPGRADE_TARGETS),
    published_row("2.7.2", LEGACY_UPGRADE_TARGETS),
    published_row("2.6.0", LEGACY_UPGRADE_TARGETS),
    published_row("2.8.0", LEGACY_UPGRADE_TARGETS),
    published_row("2.7.0", LEGACY_UPGRADE_TARGETS),
    published_row("3.6.0", &["3.9.x", "3.8.x"]),
    published_row("2.3.1", LEGACY_UPGRADE_TARGETS),
    published_row("2.8.1", LEGACY_UPGRADE_TARGETS),
    published_row("4.2.x.kraft", &[]),
    published_row("2.8.2.tiered", LEGACY_UPGRADE_TARGETS),
    published_row("4.0.x.kraft", &["4.1.x.kraft"]),
    published_row("4.1.x.kraft", &[]),
    published_row("3.8.x.kraft", &["4.1.x.kraft", "3.9.x.kraft", "4.0.x.kraft"]),
    published_row("3.7.x", &["3.8.x", "3.9.x"]),
    published_row("3.8.x", &["3.9.x"]),
    published_row("3.9.x", &["3.9.x.kraft"]),
    published_row("1.1.1", &[]),
];

/// The published table, for the one reader that projects it
/// (`GetCompatibleKafkaVersions` with no `ClusterArn`).
///
/// A function rather than the constant itself so the publication stays one name
/// even if the table ever has to be assembled, exactly as the version catalog's
/// own readers are functions over [`crate::state::KAFKA_VERSION_CATALOG`].
pub fn published_compatibility_matrix() -> &'static [CompatibilityMatrixRow] {
    PUBLISHED_COMPATIBILITY_MATRIX
}

/// Whether every version the published table names — as a source or as a target —
/// is one the catalog publishes.
///
/// The half of the agreement between the two publications that HOLDS: a version
/// string here that the catalog does not publish names no broker software, so no
/// cluster could be running it or be upgraded onto it. The other half does not: the
/// service publishes no row for every catalogued version, which is recorded in the
/// table above rather than repaired. Read by this module's own test, which is where
/// a table edited out of step with the catalog is caught.
pub fn published_matrix_names_catalogued_versions() -> bool {
    PUBLISHED_COMPATIBILITY_MATRIX.iter().all(|row| {
        kafka_version_index(row.source_version).is_some()
            && row
                .target_versions
                .iter()
                .all(|target| kafka_version_index(target).is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The published rows whose source is `version`, in published order — none when
    /// the table publishes no path off it.
    fn matrix_rows_for(version: &str) -> Vec<&'static CompatibilityMatrixRow> {
        PUBLISHED_COMPATIBILITY_MATRIX
            .iter()
            .filter(|row| row.source_version == version)
            .collect()
    }

    /// RULE: every version the published table names is one the catalog
    /// publishes, so no row names broker software the service does not publish.
    #[test]
    fn the_published_table_names_only_catalogued_versions() {
        for row in PUBLISHED_COMPATIBILITY_MATRIX {
            assert!(
                kafka_version_index(row.source_version).is_some(),
                "case {:?}: the catalog publishes no row for this source",
                row.source_version
            );
            for target in row.target_versions {
                assert!(
                    kafka_version_index(target).is_some(),
                    "case {:?}: the catalog publishes no row for target {target:?}",
                    row.source_version
                );
            }
        }
        assert!(
            published_matrix_names_catalogued_versions(),
            "case \"the whole table\": every version named must be a catalogued one"
        );
    }

    /// RULE: the table publishes a source on as many rows as it publishes paths
    /// off it, each row with its own target list — so a repeated source is not a
    /// duplicate row to be folded away.
    #[test]
    fn a_source_published_twice_carries_its_own_target_list_on_each_row() {
        // `(the source, how many rows it is published on, whether those rows
        // differ in their target lists)`, from the published table.
        let rows: Vec<(&str, usize, bool)> = vec![
            ("3.9.x.kraft", 2, true),
            ("3.6.0", 2, true),
            ("3.9.x", 2, false),
            ("3.8.x", 2, false),
            ("4.2.x.kraft", 2, false),
            ("1.1.1", 1, false),
            // A version the catalog publishes and the table carries no row for.
            ("3.6.0.1", 0, false),
        ];
        for (source, published_on, lists_differ) in rows {
            let published: Vec<&CompatibilityMatrixRow> = matrix_rows_for(source);
            assert_eq!(
                published.len(),
                published_on,
                "case {source:?}: expected {published_on} published row(s), got {published:?}"
            );
            let differ = published
                .windows(2)
                .any(|pair| pair[0].target_versions != pair[1].target_versions);
            assert_eq!(
                differ, lists_differ,
                "case {source:?}: expected the rows' target lists to differ={lists_differ}, got \
                 {published:?}"
            );
        }
    }
}
