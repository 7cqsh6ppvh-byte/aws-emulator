// SPDX-License-Identifier: CC0-1.0

//! The committed `Cargo.lock` holds ONE `[[package]]` per locked package.
//!
//! A lock is a list of resolved packages, each identified by its name, its version and the
//! source it comes from. Cargo keys the resolve on that identity, so a lock carrying the
//! identity twice is not a resolve it can read at all: every cargo command over the workspace —
//! `build`, `test`, `metadata` — stops at
//! `failed to parse lock file ... package <name> is specified twice in the lockfile`, before a
//! single crate compiles. A merge that brings the same new member in from two branches writes
//! exactly that, and the duplicate records are byte-identical, so nothing in the text looks
//! wrong until cargo refuses it.
//!
//! The sibling suites pair the lock with the manifests — `..._covers_every_manifest` by name,
//! `..._records_each_member_dependency` by edges, `..._records_each_member_version` by version,
//! `..._carries_every_crate_on_disk` by the crates on disk, `..._is_closed_over_its_edges` by
//! its own edges. Each of those asks whether a record is PRESENT and reads the lock through
//! `BTreeMap`s keyed by crate name, which collapse repeated records and so cannot see one twice.
//! This suite asks the complementary question — whether a record is present more than once —
//! over the whole list `lock_entries` answers, in file order.
//!
//! It reads the committed file only; it resolves nothing, spawns nothing and reaches no
//! network. The lock is read through the one reader of that format,
//! `workspace_lockfile_covers_every_manifest::lock_entries`, so this suite adds no second
//! parser. The check is a function over those records, driven once over the committed lock and
//! once over synthetic ones, so it is known to REPORT a duplicate rather than only to pass on
//! the tree as it stands.

use std::collections::BTreeMap;

use crate::workspace_lockfile_covers_every_manifest::{committed_lock, lock_entries, LockEntry};
use crate::workspace_lockfile_records_each_member_dependency::LEAST_EXPECTED_PACKAGES;

/// A locked package's identity: the name, the version and the source cargo resolves it from
/// (absent for a crate built out of this checkout). Two records of the same identity are the
/// one package specified twice; the same name at two versions, or at one version from two
/// sources, are different packages and legitimate.
type PackageIdentity = (String, String, Option<String>);

fn identity(entry: &LockEntry) -> PackageIdentity {
    (
        entry.name.clone(),
        entry.version.clone(),
        entry.source.clone(),
    )
}

/// One report per locked package identity more than one `[[package]]` of `entries` carries,
/// naming the identity, how many records carry it and their positions in the file, in record
/// order.
fn duplicate_reports(entries: &[LockEntry]) -> Vec<String> {
    let mut positions: BTreeMap<PackageIdentity, Vec<usize>> = BTreeMap::new();
    for (position, entry) in entries.iter().enumerate() {
        positions.entry(identity(entry)).or_default().push(position);
    }
    positions
        .into_iter()
        .filter(|(_, records)| records.len() > 1)
        .map(|((name, version, source), records)| {
            format!(
                "case {name:?} {version:?} from {source:?}: expected Cargo.lock to carry one \
                 [[package]] for a locked package, got {} of them, at records {records:?}, so \
                 cargo cannot parse the lock at all",
                records.len()
            )
        })
        .collect()
}

#[test]
fn the_committed_lock_names_each_package_once() {
    let entries = lock_entries(&committed_lock());
    assert!(
        entries.len() > LEAST_EXPECTED_PACKAGES,
        "expected Cargo.lock to carry the workspace's packages, read {} of them",
        entries.len()
    );
    let reports = duplicate_reports(&entries);
    assert!(
        reports.is_empty(),
        "expected every locked package to be specified once, got {} specified more than once, \
         so no cargo command over this workspace can read the lock: {reports:#?}",
        reports.len()
    );
}

/// A lock whose records differ along what makes a package identity: two versions of one crate,
/// one version of one crate from two sources, a crate of this checkout beside a registry crate
/// of the same name, and a member with no source at all. None of it is a duplicate.
const DISTINCT_PACKAGES_LOCK: &str = r#"
version = 4

[[package]]
name = "member-crate"
version = "0.1.0"
dependencies = [
 "registry-crate",
]

[[package]]
name = "registry-crate"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "1111"

[[package]]
name = "registry-crate"
version = "2.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "2222"

[[package]]
name = "registry-crate"
version = "1.2.3"
source = "git+https://example.invalid/registry-crate?tag=v1.2.3"

[[package]]
name = "member-crate"
version = "0.2.0"
"#;

/// The same lock with the member's record written twice, byte for byte — what a merge that
/// brings one new crate in from two branches leaves behind.
const MEMBER_TWICE_LOCK: &str = r#"
version = 4

[[package]]
name = "member-crate"
version = "0.1.0"
dependencies = [
 "registry-crate",
]

[[package]]
name = "member-crate"
version = "0.1.0"
dependencies = [
 "registry-crate",
]

[[package]]
name = "registry-crate"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "1111"
"#;

/// A registry crate specified twice, and a second crate specified three times, so a lock
/// holding more than one duplicate is reported once per duplicated identity rather than once in
/// total.
const SEVERAL_DUPLICATES_LOCK: &str = r#"
version = 4

[[package]]
name = "registry-crate"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "1111"

[[package]]
name = "registry-crate"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "1111"

[[package]]
name = "member-crate"
version = "0.1.0"

[[package]]
name = "member-crate"
version = "0.1.0"

[[package]]
name = "member-crate"
version = "0.1.0"
"#;

#[test]
fn a_package_specified_twice_is_reported() {
    // The rows differ along how many identities repeat and how many records each repeats over,
    // and along which part of the identity distinguishes the records that do NOT repeat
    // (version, source, both) — the forms a merged lock takes, stated here rather than written
    // over the committed file.
    let cases = [
        ("every package distinct", DISTINCT_PACKAGES_LOCK, 0),
        ("a member specified twice", MEMBER_TWICE_LOCK, 1),
        ("two identities duplicated", SEVERAL_DUPLICATES_LOCK, 2),
        ("a lock with no packages", "version = 4\n", 0),
    ];
    for (case, lock, expected) in cases {
        let reports = duplicate_reports(&lock_entries(lock));
        assert_eq!(
            reports.len(),
            expected,
            "case {case:?}: expected {expected} report(s), got {reports:#?}"
        );
    }
}

#[test]
fn a_report_names_the_duplicated_package_and_its_records() {
    let reports = duplicate_reports(&lock_entries(SEVERAL_DUPLICATES_LOCK));
    // Each row is a duplicated identity of the lock above with the count of records carrying
    // it, so the report a failure prints names the package to delete and how many copies of it
    // there are.
    let cases = [("member-crate", "0.1.0", 3), ("registry-crate", "1.2.3", 2)];
    for (name, version, records) in cases {
        let report = reports
            .iter()
            .find(|report| report.contains(name))
            .unwrap_or_else(|| {
                panic!("case {name:?}: expected a report naming it, got {reports:#?}")
            });
        assert!(
            report.contains(version) && report.contains(&format!("got {records} of them")),
            "case {name:?}: expected the report to name version {version:?} and {records} \
             records, got {report:?}"
        );
    }
}
