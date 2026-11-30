// SPDX-License-Identifier: CC0-1.0

//! ONE copy of the Edwards25519 implementation in this workspace, at or past the release
//! whose scalar multiplication is correct on every backend it can be built with.
//!
//! Three service crates compute over that curve: Amazon EC2 reads an imported Ed25519
//! public key as a point, AWS KMS produces and checks the prehashed signature scheme, and
//! Lightsail issues an OpenSSH certificate under an Ed25519 authority. Each reaches the
//! curve through the signature crate above it (`ed25519-dalek`), and what the process
//! actually links is decided by the committed `Cargo.lock`: the `4` line of
//! `curve25519-dalek` can answer a scalar multiplication on an attacker-chosen point
//! incorrectly on its AVX-512 backend and has no release that fixes it (the advisory
//! `cargo audit` reports against it, RUSTSEC-2026-0620, is fixed in 5.1.0), and the `2`
//! line of `ed25519-dalek` resolves nothing else. A SECOND copy would put that line back
//! into the build beside the fixed one — an optional dependency of another crate's feature
//! is enough, with no manifest here naming either crate.
//!
//! So this suite pins two things on the committed files: the lock holds exactly one copy
//! of each, at or past those releases, and no manifest asks for a requirement that would
//! admit an earlier one. Each check is a function over text, driven once over the committed
//! files and once over synthetic ones, so it is known to REPORT the states it is there to
//! catch rather than only to pass on the tree as it stands.
//!
//! It reads files only; it resolves nothing, starts no router and reaches no network. The
//! lock and manifest readers, and the two checks themselves, come from
//! `workspace_lockfile_covers_every_manifest`, which already pairs these files;
//! `sql_engine_single_locked_copy` and `python_guest_integer_arithmetic_single_locked_copy`
//! state the same rule for the SQL engine and the Python guest's arithmetic through the
//! same pair of readings, so this suite brings only the crates, the bound and the refused
//! release.

use std::collections::{BTreeMap, BTreeSet};

use crate::workspace_lockfile_covers_every_manifest::{
    committed_lock, locked_copy_reports, locked_packages, pinned_requirement_reports,
    root_and_member_manifests, workspace_dependency_table, Declared, Locked, ReleaseBound,
};

/// The name the lock knows the signature crate by: the one the service crates declare.
const SIGNATURE_CRATE: &str = "ed25519-dalek";

/// The name the lock knows the curve implementation by. No manifest in this workspace
/// declares it — the signature crate pulls it in — so the lock entry is the only place it
/// can be pinned.
const CURVE_CRATE: &str = "curve25519-dalek";

/// One crate the Edwards25519 computations here are built out of: the lowest release a
/// build of this workspace may link, and a release it must NOT link.
#[derive(Debug)]
struct CurveCrate {
    case: &'static str,
    name: &'static str,
    floor: &'static str,
    refused: &'static str,
}

/// The two crates, as the lock names them. The curve floor is the release that fixes the
/// incorrect scalar multiplication, and the refused release is the newest of the line that
/// carries it; the signature floor is the lowest release that resolves that curve release,
/// and the refused release is the newest of the line that cannot.
const CURVE_CRATES: [CurveCrate; 2] = [
    CurveCrate {
        case: "the curve implementation",
        name: CURVE_CRATE,
        floor: "5.1.0",
        refused: "4.1.3",
    },
    CurveCrate {
        case: "the signature crate above it",
        name: SIGNATURE_CRATE,
        floor: "3.0.0",
        refused: "2.2.0",
    },
];

/// The bound this suite holds each crate's locked release to: the release it is pinned at,
/// and everything past it.
fn bound(crate_pin: &CurveCrate) -> ReleaseBound {
    ReleaseBound::AtOrPast(crate_pin.floor)
}

/// The committed lock's packages, the root `[workspace.dependencies]` table a member's
/// `workspace = true` defers to, and the manifest text of every member under `services/` —
/// the crates that declare the signature crate themselves.
fn lock_and_service_manifests() -> (Locked, BTreeMap<String, Declared>, Vec<(String, String)>) {
    let (root_manifest, members) = root_and_member_manifests();
    let manifests = members
        .into_iter()
        .filter(|(manifest, _)| manifest.starts_with("services/"))
        .collect();
    (
        locked_packages(&committed_lock()),
        workspace_dependency_table(&root_manifest),
        manifests,
    )
}

/// RULE: the committed lock carries exactly ONE copy of the curve implementation and one of
/// the signature crate above it, each at or past the release this workspace pins — so no
/// build here links the line whose scalar multiplication can be incorrect.
///
/// The rows are the two crates every Edwards25519 computation here is built out of.
#[test]
fn the_lock_carries_one_copy_of_the_curve_at_or_past_its_pinned_release() {
    let (locked, _, _) = lock_and_service_manifests();
    for crate_pin in &CURVE_CRATES {
        let reports = locked_copy_reports(&locked, crate_pin.case, crate_pin.name, bound(crate_pin));
        assert!(
            reports.is_empty(),
            "case {:?}: expected one locked copy of {:?} at or past {}, got {} report(s): \
             {reports:#?}",
            crate_pin.case,
            crate_pin.name,
            crate_pin.floor,
            reports.len()
        );
    }
}

/// RULE: the same — stated as the reader, over synthetic locks that each break the rule one
/// way, so the check above is known to fail on a second copy and on an older one rather
/// than only to pass on the tree as it stands.
#[test]
fn a_second_or_older_locked_copy_is_reported() {
    let crate_pin = &CURVE_CRATES[0];
    // (case, the `[[package]]` entries of a synthetic lock, how many reports it owes)
    let cases = [
        (
            "one copy at the pinned release",
            "[[package]]\nname = \"curve25519-dalek\"\nversion = \"5.1.0\"\n",
            0,
        ),
        (
            "one copy past the pinned release",
            "[[package]]\nname = \"curve25519-dalek\"\nversion = \"5.2.0\"\n",
            0,
        ),
        (
            "two copies, both at or past it",
            "[[package]]\nname = \"curve25519-dalek\"\nversion = \"5.1.0\"\n\
             [[package]]\nname = \"curve25519-dalek\"\nversion = \"5.2.0\"\n",
            1,
        ),
        (
            // The state this suite exists to catch: a feature of another crate pulling the
            // line the fix replaced back in beside the fixed one.
            "two copies, one of them the line the fix replaced",
            "[[package]]\nname = \"curve25519-dalek\"\nversion = \"5.1.0\"\n\
             [[package]]\nname = \"curve25519-dalek\"\nversion = \"4.1.3\"\n",
            2,
        ),
        (
            "one copy, below the pinned release",
            "[[package]]\nname = \"curve25519-dalek\"\nversion = \"4.1.3\"\n",
            1,
        ),
        (
            "no copy at all",
            "[[package]]\nname = \"serde\"\nversion = \"1.0.0\"\n",
            1,
        ),
    ];
    for case in cases {
        let (name, lock, expected) = case;
        let reports = locked_copy_reports(
            &locked_packages(lock),
            crate_pin.case,
            crate_pin.name,
            bound(crate_pin),
        );
        assert_eq!(
            reports.len(),
            expected,
            "case {name:?}: expected {expected} report(s), got {reports:#?}"
        );
    }
}

/// RULE: the same bound, stated as the release comparison the check makes, over releases
/// spanning it in both directions.
///
/// The rows are, for each floor: the floor itself, one step past it in each of the three
/// components a release is written in, one step below it, and the release this suite refuses.
#[test]
fn the_release_comparison_spans_the_pinned_bound() {
    // (case, the floor, the release, whether a build may link it)
    let cases = [
        ("the curve floor itself", "5.1.0", "5.1.0", true),
        ("one patch past the curve floor", "5.1.0", "5.1.1", true),
        ("one minor past the curve floor", "5.1.0", "5.2.0", true),
        ("one major past the curve floor", "5.1.0", "6.0.0", true),
        ("one patch below the curve floor", "5.1.0", "5.0.9", false),
        ("the newest curve release that carried it", "5.1.0", "4.1.3", false),
        ("the signature floor itself", "3.0.0", "3.0.0", true),
        ("one patch past the signature floor", "3.0.0", "3.0.1", true),
        ("one minor past the signature floor", "3.0.0", "3.1.0", true),
        ("one major past the signature floor", "3.0.0", "4.0.0", true),
        ("one minor below the signature floor", "3.0.0", "2.9.0", false),
        ("the newest signature release of that line", "3.0.0", "2.2.0", false),
    ];
    for case in cases {
        let (name, floor, release, allowed) = case;
        let bound = ReleaseBound::AtOrPast(floor);
        assert_eq!(
            bound.admits(release),
            Some(allowed),
            "case {name:?}: expected release {release:?} against the floor {floor:?} to be \
             allowed = {allowed}, got {:?}",
            bound.admits(release)
        );
    }
    // A release that is not written as numbers is reported unreadable rather than
    // acceptable, so no check above can pass on one.
    assert_eq!(
        ReleaseBound::AtOrPast("5.1.0").admits("not-a-release"),
        None,
        "case \"an unreadable release\": expected no comparison at all, got {:?}",
        ReleaseBound::AtOrPast("5.1.0").admits("not-a-release")
    );
}

/// RULE: every service crate that declares the signature crate requires the locked copy and
/// no earlier release — so a manifest cannot quietly take the build back to the line that
/// resolves the curve release this workspace refuses.
///
/// Checked for every dependency table a manifest declares it in (`[dependencies]` and
/// `[dev-dependencies]` both), against the single locked version the check above pins, with a
/// `workspace = true` declaration read through the root table it defers to.
#[test]
fn every_service_manifest_requires_the_pinned_signature_release() {
    let (locked, workspace_deps, manifests) = lock_and_service_manifests();
    let locked_version = locked
        .get(SIGNATURE_CRATE)
        .and_then(|versions| versions.first())
        .unwrap_or_else(|| panic!("expected Cargo.lock to carry {SIGNATURE_CRATE:?}"))
        .clone();
    let refused = CURVE_CRATES[1].refused;

    let mut declaring: BTreeSet<&str> = BTreeSet::new();
    let mut reports = Vec::new();
    for (manifest_path, text) in &manifests {
        let (declared, manifest_reports) = pinned_requirement_reports(
            manifest_path,
            text,
            &workspace_deps,
            &[SIGNATURE_CRATE],
            &locked_version,
            refused,
        );
        if declared > 0 {
            declaring.insert(manifest_path.as_str());
        }
        reports.extend(manifest_reports);
    }

    assert!(
        reports.is_empty(),
        "expected every service manifest declaring {SIGNATURE_CRATE} to require the pinned \
         release, got {} report(s): {reports:#?}",
        reports.len()
    );
    // Not vacuous: the services that compute over this curve declare the signature crate.
    // Amazon EC2 reads an imported public key as a point, and AWS KMS produces and checks
    // the prehashed scheme.
    assert!(
        declaring.len() >= 2,
        "expected at least the 2 services that compute over this curve to declare \
         {SIGNATURE_CRATE}, got {} ({declaring:?})",
        declaring.len()
    );
}

/// RULE: the same — stated as the reader, over synthetic manifests, so the check above is
/// known to fail on a requirement that admits the line the pin replaced.
///
/// The rows span the declaration forms the tree uses: a bare requirement, an inline table
/// with features spread over several lines, a dev-dependency, an exact pin, a renamed
/// dependency, and a declaration deferred to a root table that does not declare it, which
/// resolves to nothing to read here.
#[test]
fn a_manifest_requirement_admitting_the_replaced_line_is_reported() {
    // (case, the manifest, how many requirements it declares, how many reports it owes)
    let cases = [
        (
            "a bare requirement at the pin",
            "[dependencies]\ned25519-dalek = \"3\"\n",
            1,
            0,
        ),
        (
            "an inline table with features spread over several lines",
            "[dependencies]\ned25519-dalek = { version = \"3\", features = [\n  \"hazmat\",\n] }\n",
            1,
            0,
        ),
        (
            "the same crate in two tables",
            "[dependencies]\ned25519-dalek = \"3\"\n\n[dev-dependencies]\ned25519-dalek = \"3\"\n",
            2,
            0,
        ),
        (
            "an exact pin on the locked release",
            "[dependencies]\ned25519-dalek = \"=3.0.0\"\n",
            1,
            0,
        ),
        (
            "the line the pin replaced",
            "[dependencies]\ned25519-dalek = \"2\"\n",
            1,
            2,
        ),
        (
            "a dev-dependency on the line the pin replaced",
            "[dev-dependencies]\ned25519-dalek = { version = \"2\", features = [\"hazmat\"] }\n",
            1,
            2,
        ),
        (
            "the signature crate under another key",
            "[dependencies]\neddsa = { version = \"2\", package = \"ed25519-dalek\" }\n",
            1,
            2,
        ),
        (
            "a crate that is not the signature crate",
            "[dependencies]\nring = \"0.17\"\n",
            0,
            0,
        ),
        (
            // A declaration deferred to a root `[workspace.dependencies]` table that does
            // not declare it resolves to nothing to read here, so it is counted as no
            // requirement rather than reported as one without a version: the unresolvable
            // state is `every_dependency_a_workspace_manifest_declares_is_locked`'s to
            // report.
            "the signature crate deferred to a root table that does not declare it",
            "[dependencies]\ned25519-dalek = { workspace = true }\n",
            0,
            0,
        ),
    ];
    for case in cases {
        let (name, manifest, declared, expected) = case;
        let (counted, reports) = pinned_requirement_reports(
            name,
            manifest,
            &BTreeMap::new(),
            &[SIGNATURE_CRATE],
            "3.0.0",
            "2.2.0",
        );
        assert_eq!(
            counted, declared,
            "case {name:?}: expected {declared} requirement(s) on the signature crate, got \
             {counted}"
        );
        assert_eq!(
            reports.len(),
            expected,
            "case {name:?}: expected {expected} report(s), got {reports:#?}"
        );
    }
}
