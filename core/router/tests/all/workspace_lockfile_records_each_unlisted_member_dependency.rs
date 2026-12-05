// SPDX-License-Identifier: CC0-1.0

//! The committed `Cargo.lock` records the dependencies of the members the root manifest's
//! `members` array does not list.
//!
//! Cargo takes a path dependency rooted inside the workspace as a MEMBER whether or not
//! `members` names it, so `services/common` — the crate the shared concerns of every service
//! live in, and the manifest a new third-party crate is most often declared in — and
//! `services/python-guest-substrate` are resolved into the committed lock exactly as the listed
//! members are: one `[[package]]` apiece, carrying an edge per dependency they declare,
//! dev-dependencies included, because an unlisted member's tests are built from this workspace
//! too.
//!
//! RULE: every manifest cargo resolves as a workspace member is paired with the committed lock —
//! each dependency it declares carried at a version its requirement accepts and listed among its
//! package's edges — whether or not the root manifest's `members` array names it.
//!
//! The sibling suites read one half of that set each and leave this half unread:
//! `workspace_lockfile_covers_every_manifest` and `..._records_each_member_dependency` pair the
//! manifests the `members` array LISTS, `workspace_lockfile_is_closed_over_its_edges` pairs the
//! `vendor/` path dependencies the root manifest EXCLUDES from the workspace (whose
//! dev-dependencies cargo therefore never resolves), and
//! `workspace_lockfile_carries_every_crate_on_disk` pairs every crate on disk by NAME alone. A
//! dependency added to an unlisted member without refreshing the lock is carried by none of
//! them: the crate it names is already locked for some other member, so the lock covers the
//! name, while the EDGE from the unlisted member to it is missing — and that is a lock cargo
//! has to write, so the platform build stops before a crate compiles with
//! `cannot update the lock file ... because --locked was passed`. This suite closes that half,
//! so such a dependency fails here, in the workspace's own tests, instead of in a platform
//! build nobody can rerun locally.
//!
//! It reads the two committed files only; it resolves nothing, spawns nothing and reaches no
//! network. Every reading comes from the suites that own it — `lock_entries` and the manifest
//! readers from `workspace_lockfile_covers_every_manifest`, the lock-coverage and edge pairings
//! from it and from `workspace_lockfile_records_each_member_dependency` — so this suite states
//! the set of manifests and adds no second copy of the rule over them. Each check is driven
//! once over the committed files and once over synthetic ones, so it is known to REPORT what it
//! is here to catch rather than only to pass on the tree as it stands.

use std::collections::BTreeSet;

use crate::workspace_lockfile_covers_every_manifest::{
    committed_lock, crate_manifests_under, lock_entries, locked_packages,
    root_and_member_manifests, unlocked_dependencies, workspace_dependency_table,
};
use crate::workspace_lockfile_records_each_member_dependency::{
    edge_reports, optional_dependency_reports, source_free_entries, LEAST_EXPECTED_PACKAGES,
};

/// Where this repository roots the crates cargo resolves as workspace MEMBERS: the service
/// crates and the assembled router beside the embedded library. A crate rooted here is a member
/// on the strength of its path alone, listed or not — unlike `vendor/`, which the root manifest
/// excludes from the workspace.
const MEMBER_CRATE_ROOTS: [&str; 2] = ["services", "core"];

/// How many dependencies the unlisted members must be found to declare before a check over them
/// means anything: the shared service crate alone declares a crate per shared concern, so a
/// smaller number is a reader that read the manifests and not their declarations.
const LEAST_EXPECTED_DECLARATIONS: usize = 50;

/// The root manifest's text and the manifest of every crate cargo resolves as a member that the
/// root manifest's `members` array does not list, as the workspace-relative path to read it by
/// and its text.
fn root_and_unlisted_member_manifests() -> (String, Vec<(String, String)>) {
    let (root_manifest, listed) = root_and_member_manifests();
    let listed: BTreeSet<String> = listed.into_iter().map(|(path, _)| path).collect();
    let manifests = MEMBER_CRATE_ROOTS
        .into_iter()
        .flat_map(crate_manifests_under)
        .filter(|(path, _)| !listed.contains(path))
        .collect();
    (root_manifest, manifests)
}

#[test]
fn the_walk_reaches_every_member_the_root_manifest_does_not_list() {
    let (_root_manifest, manifests) = root_and_unlisted_member_manifests();
    let read: BTreeSet<&str> = manifests.iter().map(|(path, _)| path.as_str()).collect();
    // The members cargo resolves on the strength of their path, each reached as a path
    // dependency of a listed member, and — the rows that differ the other way — two manifests
    // the `members` array does list, which the sibling suites pair and this one must leave to
    // them.
    let cases = [
        ("the shared service crate", "services/common/Cargo.toml", true),
        (
            "the contained Python substrate",
            "services/python-guest-substrate/Cargo.toml",
            true,
        ),
        ("a listed service crate", "services/service-com-amazonaws-abusesignal-abusereportapi/Cargo.toml", false),
        ("the listed router", "core/router/Cargo.toml", false),
    ];
    for (case, manifest, expected) in cases {
        assert_eq!(
            read.contains(manifest),
            expected,
            "case {case:?}: expected the walk of {MEMBER_CRATE_ROOTS:?} to read {manifest:?} = \
             {expected}, got the {} manifests {read:?}",
            read.len()
        );
    }
}

#[test]
fn every_dependency_an_unlisted_member_declares_is_locked() {
    let (root_manifest, manifests) = root_and_unlisted_member_manifests();
    let workspace_deps = workspace_dependency_table(&root_manifest);
    let locked = locked_packages(&committed_lock());
    assert!(
        locked.len() > LEAST_EXPECTED_PACKAGES,
        "expected Cargo.lock to carry the workspace's packages, read {} of them",
        locked.len()
    );
    let mut checked = 0usize;
    let mut reports = Vec::new();
    for (manifest, text) in &manifests {
        let (declared, unlocked) =
            unlocked_dependencies(manifest, text, &workspace_deps, &locked);
        checked += declared;
        reports.extend(unlocked);
    }
    assert!(
        reports.is_empty(),
        "expected every dependency the unlisted members declare to be locked, got {} that are \
         not, so the release build cannot resolve with --locked: {reports:#?}",
        reports.len()
    );
    assert!(
        checked > LEAST_EXPECTED_DECLARATIONS,
        "expected the unlisted members' declarations to be read, counted {checked} across {} \
         manifests",
        manifests.len()
    );
}

#[test]
fn every_dependency_an_unlisted_member_declares_is_an_edge_of_its_locked_package() {
    let (root_manifest, manifests) = root_and_unlisted_member_manifests();
    let workspace_deps = workspace_dependency_table(&root_manifest);
    let locked = source_free_entries(&lock_entries(&committed_lock()));
    let mut reports = Vec::new();
    for (manifest, text) in &manifests {
        reports.extend(edge_reports(manifest, text, &workspace_deps, &locked));
    }
    assert!(
        reports.is_empty(),
        "expected the lock's edges for each unlisted member to be exactly the dependencies it \
         declares, got {} that differ, so the release build cannot resolve with --locked: \
         {reports:#?}",
        reports.len()
    );
    assert!(
        manifests.len() > 1,
        "expected the walk of {MEMBER_CRATE_ROOTS:?} to reach the members the `members` array \
         does not list, read {} of them",
        manifests.len()
    );
}

#[test]
fn no_unlisted_member_declares_an_optional_dependency() {
    let (_root_manifest, manifests) = root_and_unlisted_member_manifests();
    let mut reports = Vec::new();
    for (manifest, text) in &manifests {
        reports.extend(optional_dependency_reports(manifest, text));
    }
    assert!(
        reports.is_empty(),
        "expected no unlisted member to declare an optional dependency, which the edge pairing \
         above cannot read as an edge, got {} that do: {reports:#?}",
        reports.len()
    );
}

/// A lock holding one unlisted member, the two registry crates its own code is built against —
/// one of them reached under the name an alias renames it to — and the registry crate only its
/// tests are built against, which is an edge of the same package because cargo resolves an
/// unlisted member's dev-dependencies.
const SYNTHETIC_LOCK: &str = r#"
version = 4

[[package]]
name = "unlisted-member"
version = "0.1.0"
dependencies = [
 "locked-crate",
 "renamed-crate",
 "test-only-crate",
]

[[package]]
name = "locked-crate"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "1111"

[[package]]
name = "renamed-crate"
version = "0.4.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "2222"

[[package]]
name = "test-only-crate"
version = "2.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "3333"
"#;

/// The root `[workspace.dependencies]` table the synthetic manifests below defer to, which
/// renames one of the locked crates the way this workspace's own root table renames the
/// vendored framework.
const SYNTHETIC_ROOT: &str = "[workspace.dependencies]\n\
                              locked-crate = \"1\"\n\
                              alias = { version = \"0.4\", package = \"renamed-crate\" }\n\
                              test-only-crate = \"2\"\n";

/// The `[package]` table of the synthetic unlisted member, so each row below states only the
/// dependencies it declares.
const SYNTHETIC_PACKAGE: &str = "[package]\nname = \"unlisted-member\"\nversion = \"0.1.0\"\n\n";

#[test]
fn a_dependency_of_an_unlisted_member_the_lock_does_not_carry_is_reported() {
    let workspace_deps = workspace_dependency_table(SYNTHETIC_ROOT);
    let locked = locked_packages(SYNTHETIC_LOCK);
    // Rows differ along which table the declaration sits in, how it names the crate, and how the
    // lock fails it: not carried at all, carried at a version the requirement refuses, or
    // deferred to a root table that does not declare it.
    let cases = [
        (
            "every dependency, the test-only one among them",
            format!(
                "{SYNTHETIC_PACKAGE}[dependencies]\nlocked-crate = \"1\"\n\
                 alias = {{ workspace = true }}\n\n\
                 [dev-dependencies]\ntest-only-crate = {{ workspace = true }}\n"
            ),
            3,
            0,
        ),
        (
            "a dependency the lock does not carry",
            format!("{SYNTHETIC_PACKAGE}[dependencies]\nabsent-crate = \"1\"\n"),
            1,
            1,
        ),
        (
            "a dev-dependency the lock does not carry",
            format!("{SYNTHETIC_PACKAGE}[dev-dependencies]\nabsent-crate = \"1\"\n"),
            1,
            1,
        ),
        (
            "a build-dependency the lock does not carry",
            format!("{SYNTHETIC_PACKAGE}[build-dependencies]\nabsent-crate = \"1\"\n"),
            1,
            1,
        ),
        (
            "a platform-specific dependency the lock does not carry",
            format!(
                "{SYNTHETIC_PACKAGE}[target.'cfg(unix)'.dependencies]\nabsent-crate = \"1\"\n"
            ),
            1,
            1,
        ),
        (
            "a dependency the lock carries at no accepted version",
            format!("{SYNTHETIC_PACKAGE}[dependencies]\nlocked-crate = \"2\"\n"),
            1,
            1,
        ),
        (
            "a dependency deferred to a root table that does not declare it",
            format!("{SYNTHETIC_PACKAGE}[dependencies]\nabsent-crate = {{ workspace = true }}\n"),
            1,
            1,
        ),
        (
            "two dependencies the lock does not carry",
            format!(
                "{SYNTHETIC_PACKAGE}[dependencies]\nabsent-crate = \"1\"\n\
                 another-absent-crate = \"2\"\n"
            ),
            2,
            2,
        ),
    ];
    for case in &cases {
        let (name, manifest, expected_declared, expected) = case;
        let (declared, reports) =
            unlocked_dependencies(name, manifest, &workspace_deps, &locked);
        assert_eq!(
            declared, *expected_declared,
            "case {name:?}: expected {expected_declared} declaration(s) to be read, got \
             {declared}"
        );
        assert_eq!(
            reports.len(),
            *expected,
            "case {name:?}: expected {expected} report(s), got {reports:#?}"
        );
    }
}

#[test]
fn an_edge_of_an_unlisted_member_the_lock_omits_or_keeps_is_reported() {
    let workspace_deps = workspace_dependency_table(SYNTHETIC_ROOT);
    let locked = source_free_entries(&lock_entries(SYNTHETIC_LOCK));
    let whole_edge_list = "[dependencies]\nlocked-crate = \"1\"\nalias = { workspace = true }\n\n\
                           [dev-dependencies]\ntest-only-crate = \"2\"\n";
    // Each manifest names `unlisted-member`, whose locked edges are `locked-crate`,
    // `renamed-crate` and `test-only-crate`, so the rows differ in which of those the manifest
    // declares, in which table, and in whether it declares one the lock has no edge for. The
    // second row is what an unlisted member turns on: its dev-dependency IS an edge, so dropping
    // one leaves the lock with an edge nothing declares.
    let cases = [
        (
            "the whole edge list, the test-only edge among it",
            format!("{SYNTHETIC_PACKAGE}{whole_edge_list}"),
            0,
        ),
        (
            "the test-only edge declared by no table",
            format!(
                "{SYNTHETIC_PACKAGE}[dependencies]\nlocked-crate = \"1\"\n\
                 alias = {{ workspace = true }}\n"
            ),
            1,
        ),
        (
            "an edge left out of the manifest",
            format!(
                "{SYNTHETIC_PACKAGE}[dependencies]\nlocked-crate = \"1\"\n\n\
                 [dev-dependencies]\ntest-only-crate = \"2\"\n"
            ),
            1,
        ),
        (
            "the whole edge list, and a declaration the lock has no edge for",
            format!("{SYNTHETIC_PACKAGE}{whole_edge_list}absent-crate = \"1\"\n"),
            1,
        ),
        (
            "an alias left under the name the manifest uses",
            format!(
                "{SYNTHETIC_PACKAGE}[dependencies]\nlocked-crate = \"1\"\nrenamed-crate = \"0.4\"\n\n\
                 [dev-dependencies]\ntest-only-crate = \"2\"\n"
            ),
            0,
        ),
        (
            "an unlisted member the lock does not carry",
            format!("[package]\nname = \"absent-member\"\n\n{whole_edge_list}"),
            1,
        ),
    ];
    for case in &cases {
        let (name, manifest, expected) = case;
        let reports = edge_reports(name, manifest, &workspace_deps, &locked);
        assert_eq!(
            reports.len(),
            *expected,
            "case {name:?}: expected {expected} report(s), got {reports:#?}"
        );
    }
}
