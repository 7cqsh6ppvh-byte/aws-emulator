// SPDX-License-Identifier: CC0-1.0

//! The committed `Cargo.lock` carries every crate rooted on disk in this repository.
//!
//! A release build resolves with `--locked`, which lets cargo write nothing: a crate of this
//! checkout that the lock holds no `[[package]]` for is a record cargo would have to add, so
//! it answers `cannot update the lock file ... because --locked was passed` before a single
//! crate compiles — a commit whose crates all build locally and whose platform build never
//! reaches a compiler.
//!
//! The sibling suites pair the lock with the crates the root manifest LISTS:
//! `workspace_lockfile_covers_every_manifest` by name, `..._records_each_member_dependency` by
//! edges, `..._records_each_member_version` by version. This one enumerates the crates from
//! the DIRECTORIES instead, which is the complete set: cargo takes a path dependency rooted
//! inside the workspace as a member whether or not `members` names it (`services/common` and
//! the vendored framework are members on those terms alone), so a crate reached only that way
//! is paired with the lock here and nowhere else. The two enumerations agreeing is what makes
//! the lock the resolve cargo would compute rather than the resolve the root manifest's list
//! describes.
//!
//! It reads the committed files and the directory names only; it resolves nothing, spawns
//! nothing and reaches no network. Every reading comes from
//! `workspace_lockfile_covers_every_manifest`, which owns the one reader of each format and
//! the one walk of a crate-holding directory — `lock_entries` for the lock's records,
//! `crate_manifests_under` for the manifests of crates the `members` array does not list —
//! and the lock's source-free records from `source_free_entries`, so this suite adds no
//! second reader or walk. The check itself is a function over those records, driven once over
//! the committed lock and once over a synthetic one, so it is known to REPORT what it is here
//! to catch rather than only to pass on the tree as it stands.

use std::collections::BTreeMap;

use crate::workspace_lockfile_covers_every_manifest::{
    committed_lock, crate_manifests_under, lock_entries, package_name, LockEntry,
};
use crate::workspace_lockfile_records_each_member_dependency::{
    source_free_entries, LEAST_EXPECTED_PACKAGES,
};

/// How many crates a walk of this repository must find before a check over them means
/// anything: it holds one per emulated service beside the framework's own, so a smaller
/// number is a walk that stopped early rather than a tree that is in order.
const LEAST_EXPECTED_CRATES: usize = 400;

/// The directories this repository roots its crates in: the service crates, the assembled
/// router beside the embedded library, and the vendored framework.
const CRATE_ROOTS: [&str; 3] = ["services", "core", "vendor"];

/// Every crate rooted on disk in this repository, as the workspace-relative path of its
/// manifest and that manifest's text.
///
/// A directory holding no `Cargo.toml` roots no crate and is left out by the shared walk, so
/// a model or data directory beside the crates is not reported as one.
fn crates_on_disk() -> Vec<(String, String)> {
    CRATE_ROOTS
        .into_iter()
        .flat_map(crate_manifests_under)
        .collect()
}

/// One report per way the lock does not carry the crate `manifest` defines: a manifest that
/// names no `[package]`, which leaves nothing to pair, and a crate name the lock holds no
/// `[[package]]` built out of this checkout for — the record cargo would have to add, and so
/// the lock a `--locked` build refuses.
fn lock_coverage_reports(
    manifest_path: &str,
    manifest: &str,
    locked: &BTreeMap<String, LockEntry>,
) -> Vec<String> {
    let Some(name) = package_name(manifest) else {
        return vec![format!(
            "case {manifest_path:?}: expected the manifest of a crate on disk to name a \
             [package], got none"
        )];
    };
    if locked.contains_key(&name) {
        return Vec::new();
    }
    vec![format!(
        "case {manifest_path:?}: expected Cargo.lock to carry the crate {name:?} as a \
         [[package]] built out of this checkout, got none, so a --locked build cannot resolve \
         this manifest"
    )]
}

#[test]
fn every_crate_on_disk_is_carried_by_the_committed_lock() {
    // The cases are the crates of this repository, which differ along where they are rooted
    // (`services/`, `core/`, `vendor/`) and along how cargo reaches each — the root manifest's
    // `members` list, or a path dependency of a member.
    let crates = crates_on_disk();
    assert!(
        crates.len() > LEAST_EXPECTED_CRATES,
        "expected one crate per service beside the framework's own under {CRATE_ROOTS:?}, read \
         {} of them",
        crates.len()
    );
    let entries = lock_entries(&committed_lock());
    assert!(
        entries.len() > LEAST_EXPECTED_PACKAGES,
        "expected Cargo.lock to carry the workspace's packages, read {} of them",
        entries.len()
    );
    let locked = source_free_entries(&entries);
    let mut reports = Vec::new();
    for (manifest_path, manifest) in &crates {
        reports.extend(lock_coverage_reports(manifest_path, manifest, &locked));
    }
    assert!(
        reports.is_empty(),
        "expected the committed lock to carry every crate on disk, got {} it does not, so the \
         release build cannot resolve with --locked: {reports:#?}",
        reports.len()
    );
}

/// A lock holding two crates built out of a checkout — so no source and no checksum — beside a
/// registry crate of the same name as one of the names a manifest below declares, which is not
/// a record of a crate of this checkout.
const SYNTHETIC_LOCK: &str = r#"
version = 4

[[package]]
name = "member-crate"
version = "0.1.0"
dependencies = [
 "registry-crate",
]

[[package]]
name = "path-dependency-crate"
version = "0.1.0"

[[package]]
name = "registry-crate"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "1111"
"#;

#[test]
fn a_crate_on_disk_the_lock_does_not_carry_is_reported() {
    let locked = source_free_entries(&lock_entries(SYNTHETIC_LOCK));
    // Rows differ along where the crate is rooted, whether the lock carries a record built out
    // of the checkout for it, and whether the manifest states a package at all — the forms a
    // walk of the directories meets, stated here rather than placed on disk.
    let cases = [
        (
            "a crate the lock carries",
            "[package]\nname = \"member-crate\"\nversion.workspace = true\n",
            0,
        ),
        (
            "a path-dependency crate the lock carries",
            "[package]\nname = \"path-dependency-crate\"\nversion = \"0.1.0\"\n",
            0,
        ),
        (
            "a crate the lock does not carry — the defect a new crate brings",
            "[package]\nname = \"absent-crate\"\nversion.workspace = true\n",
            1,
        ),
        (
            "a crate whose name the lock carries only as a registry package",
            "[package]\nname = \"registry-crate\"\nversion = \"1.2.3\"\n",
            1,
        ),
        (
            "a manifest naming no package",
            "[dependencies]\nregistry-crate = \"1\"\n",
            1,
        ),
        (
            "a manifest whose name key sits outside the [package] table",
            "[dependencies]\nname = \"member-crate\"\n",
            1,
        ),
    ];
    for case in &cases {
        let (name, manifest, expected) = case;
        let reports = lock_coverage_reports(name, manifest, &locked);
        assert_eq!(
            reports.len(),
            *expected,
            "case {name:?}: expected {expected} report(s), got {reports:#?}"
        );
    }
}

#[test]
fn the_walk_reaches_the_crates_of_every_root() {
    let crates = crates_on_disk();
    // One row per root the repository keeps crates in, each named by a crate rooted there, so
    // a walk that skipped a whole root is reported rather than passing on the crates of the
    // others. Each is a crate the root manifest's `members` array does not list, which is the
    // half of the set this suite is here for.
    let cases = [
        ("the shared service crate", "services/common/Cargo.toml"),
        ("the assembled router", "core/router/Cargo.toml"),
        ("the vendored engine", "vendor/engine/Cargo.toml"),
    ];
    for (case, expected) in cases {
        let found = crates
            .iter()
            .any(|(manifest_path, _)| manifest_path == expected);
        assert!(
            found,
            "case {case:?}: expected the walk to reach {expected:?}, got {} crates without it",
            crates.len()
        );
    }
    for (manifest_path, manifest) in &crates {
        assert!(
            package_name(manifest).is_some(),
            "case {manifest_path:?}: expected every manifest the walk answers to name a \
             [package]"
        );
    }
}
