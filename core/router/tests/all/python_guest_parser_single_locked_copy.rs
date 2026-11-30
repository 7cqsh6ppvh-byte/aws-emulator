// SPDX-License-Identifier: CC0-1.0

//! ONE copy of the Python guest's PARSER crates in this workspace, below the first release the
//! interpreter taken here cannot be compiled against — because a workspace that does not
//! compile serves no request at all, and the platform build that discovers it is one nobody can
//! rerun locally.
//!
//! Two service crates run caller-supplied Python in this process and reach the interpreter
//! through `services/python-guest-substrate`. That substrate pins the parser's AST crates
//! EXACTLY (`rustpython-ruff_* = "=0.16.5"`) and says why: the bytecode compiler of the
//! interpreter line taken here is written against the 0.16.5 AST, and 0.16.10 renamed fields it
//! uses, so a resolution free to walk that line forward stops the whole workspace at compile
//! time. The compiler's own edge is a CARET requirement on the same crates
//! (`rustpython-codegen` 0.6.0 declares `rustpython-ruff_python_ast@0.16.5` and
//! `rustpython-ruff_text_size@0.16.5`, read with `cargo info rustpython-codegen@0.6.0 -v`),
//! which admits every later 0.16.x including the renamed one: a requirement in a manifest here
//! binds only the edge that manifest declares, so the exact pins — and, for the crates no
//! manifest here declares, the committed lock alone — are what hold the whole graph on the
//! release the interpreter can be built with.
//!
//! This is the same shape of drift that took the platform build down over the guest's
//! arithmetic, which `python_guest_arithmetic_single_locked_copy` pins with a `rust-version`
//! ceiling; the parser crates are pinned for a compile ceiling instead, and are the other
//! family the substrate pins for that one reason. So this suite pins two things on the
//! committed files: the lock holds exactly ONE copy of each parser crate, below the first
//! release the interpreter cannot be compiled against, and no manifest here carries a
//! requirement that would admit one of those releases. Neither half stands in for the other —
//! the manifests state the edges this workspace declares, and the committed lock is the only
//! place the edges it does not declare are stated at all.
//!
//! Each check is a function over text, driven once over the committed files and once over
//! synthetic ones, so it is known to REPORT the states it is there to catch rather than only to
//! pass on the tree as it stands. It reads files only; it resolves nothing, starts no router and
//! reaches no network.
//!
//! The lock and manifest readers, and the two checks themselves, come from
//! `workspace_lockfile_covers_every_manifest`, which owns the ONE reading of "how many copies,
//! at which release" in this target; this suite brings the crates, the bound and the release it
//! refuses.

use std::collections::{BTreeMap, BTreeSet};

use crate::workspace_lockfile_covers_every_manifest::{
    lock_and_resolved_manifests, locked_copy_reports, locked_packages, locked_release,
    pinned_requirement_reports, workspace_dependency_table, Declared, ReleaseBound,
};

/// The first release of the parser the interpreter taken here cannot be compiled against: from
/// it on, the AST crates carry the renamed fields the bytecode compiler of that line uses by
/// their former names, which is a compile error in a crate no code here owns.
///
/// Source: the rationale the substrate's own manifest states on the pins
/// (`services/python-guest-substrate/Cargo.toml`, the `rustpython-ruff_*` block), whose release
/// is a published one (`cargo info rustpython-ruff_python_ast@0.16.10`).
const FIRST_UNCOMPILABLE: &str = "0.16.10";

/// The bound this suite holds the parser's locked release to: below the first release the
/// interpreter cannot be compiled against.
const BOUND: ReleaseBound = ReleaseBound::Below(FIRST_UNCOMPILABLE);

/// The crates the Python guest's parser is made of, as the lock names them: RustPython's forks
/// of the AST, the parser over it, and the three support crates both are built out of.
///
/// Source: the `rustpython-ruff_*` block of `services/python-guest-substrate/Cargo.toml`, which
/// declares each of them, and the locked `[[package]]` dependency lists of the AST and parser
/// crates, which name the support crates.
const PARSER_CRATES: [&str; 5] = [
    "rustpython-ruff_python_ast",
    "rustpython-ruff_python_parser",
    "rustpython-ruff_python_trivia",
    "rustpython-ruff_source_file",
    "rustpython-ruff_text_size",
];

/// The crate the compiler's own caret edge is declared on, used to label the synthetic rows
/// below.
const DECLARED_CRATE: &str = "rustpython-ruff_python_ast";

/// Every manifest that states the release of the parser this workspace takes: the crate the
/// execution substrate is contained in, and the two services that embed an interpreter of their
/// own. Each is checked to be declaring, so no check here can pass by reading no requirement at
/// all.
const PINNING_MANIFESTS: [&str; 3] = [
    "services/python-guest-substrate/Cargo.toml",
    "services/service-com-amazonaws-lambda-awsgirapiservice/Cargo.toml",
    "services/service-com-amazonaws-lambdamicrovms-lambdamicrovms/Cargo.toml",
];

/// RULE: the committed lock carries exactly ONE copy of each crate of the Python guest's
/// parser, each below the first release the interpreter taken here cannot be compiled against —
/// so no resolve here puts a release in the build that stops the workspace at compile time.
///
/// The rows are the five crates that parser is made of.
#[test]
fn the_lock_carries_one_copy_of_the_guest_parser_below_the_uncompilable_release() {
    let (locked, _, _) = lock_and_resolved_manifests();
    for name in PARSER_CRATES {
        let reports = locked_copy_reports(&locked, name, name, BOUND);
        assert!(
            reports.is_empty(),
            "case {name:?}: expected one locked copy of {name:?} below {FIRST_UNCOMPILABLE}, got \
             {} report(s): {reports:#?}",
            reports.len()
        );
    }
}

/// RULE: every manifest in this workspace that requires the guest parser accepts the locked copy
/// and refuses the releases the interpreter cannot be compiled against — so no edge this
/// workspace declares itself can walk the parser forward, and the release the lock records for
/// the edges it does not declare is the one its own manifests agree on.
///
/// Checked over every crate the workspace resolves from — the members the root manifest lists
/// and every crate directory under `services/` — in every dependency table each declares, with
/// `workspace = true` read through the root table it defers to.
#[test]
fn every_manifest_requiring_the_guest_parser_refuses_the_uncompilable_release() {
    let (locked, root_manifest, manifests) = lock_and_resolved_manifests();
    let workspace_deps = workspace_dependency_table(&root_manifest);

    let mut declaring: BTreeSet<&str> = BTreeSet::new();
    let mut reports = Vec::new();
    for (manifest_path, text) in &manifests {
        for name in PARSER_CRATES {
            // Each crate paired with ITS OWN locked release, so a manifest requiring one of the
            // siblings is read against the release that sibling is locked at rather than against
            // another crate's. A crate the lock carries no copy of is reported by the copy check
            // above, which is the one reading of that state.
            let Some(version) = locked_release(&locked, name) else {
                continue;
            };
            let (declared, manifest_reports) = pinned_requirement_reports(
                manifest_path,
                text,
                &workspace_deps,
                &[name],
                &version,
                FIRST_UNCOMPILABLE,
            );
            if declared > 0 {
                declaring.insert(manifest_path.as_str());
            }
            reports.extend(manifest_reports);
        }
    }

    assert!(
        reports.is_empty(),
        "expected every manifest requiring the guest parser to refuse {FIRST_UNCOMPILABLE} and \
         accept the release its crate is locked at, got {} report(s): {reports:#?}",
        reports.len()
    );
    // Not vacuous, and not satisfied by the lock alone: each crate that reaches the interpreter
    // states the release of the parser it is built against, so there are requirements to check.
    for manifest in PINNING_MANIFESTS {
        assert!(
            declaring.contains(manifest),
            "case {manifest:?}: expected it to state the release of the guest parser it is built \
             against, got the declaring manifests {declaring:?}"
        );
    }
}

/// RULE: the same — stated as the reader, over synthetic locks that each break the rule one way,
/// so the check above is known to fail on a second copy and on a release the interpreter cannot
/// be compiled against rather than only to pass on the tree as it stands.
#[test]
fn a_second_or_uncompilable_locked_copy_of_the_parser_is_reported() {
    // (case, the `[[package]]` entries of a synthetic lock, how many reports it owes)
    let cases = [
        (
            "one copy at the release the substrate pins",
            "[[package]]\nname = \"rustpython-ruff_python_ast\"\nversion = \"0.16.5\"\n",
            0,
        ),
        (
            "one copy at the last patch below the uncompilable release",
            "[[package]]\nname = \"rustpython-ruff_python_ast\"\nversion = \"0.16.9\"\n",
            0,
        ),
        (
            "two copies, both below the uncompilable release",
            "[[package]]\nname = \"rustpython-ruff_python_ast\"\nversion = \"0.16.5\"\n\
             [[package]]\nname = \"rustpython-ruff_python_ast\"\nversion = \"0.16.9\"\n",
            1,
        ),
        (
            "the second copy a caret edge resolves on its own",
            "[[package]]\nname = \"rustpython-ruff_python_ast\"\nversion = \"0.16.5\"\n\
             [[package]]\nname = \"rustpython-ruff_python_ast\"\nversion = \"0.16.10\"\n",
            2,
        ),
        (
            "one copy, at the first uncompilable release",
            "[[package]]\nname = \"rustpython-ruff_python_ast\"\nversion = \"0.16.10\"\n",
            1,
        ),
        (
            "one copy, written in a form no release comparison can read",
            "[[package]]\nname = \"rustpython-ruff_python_ast\"\nversion = \"0.16.5-rc.1\"\n",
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
        let reports = locked_copy_reports(&locked_packages(lock), name, DECLARED_CRATE, BOUND);
        assert_eq!(
            reports.len(),
            expected,
            "case {name:?}: expected {expected} report(s), got {reports:#?}"
        );
    }
}

/// RULE: the same bound, stated as the release comparison the checks make, over releases
/// spanning it in both directions.
///
/// The rows matter past the arithmetic suite's: this bound's patch component is two digits, so a
/// release compared as TEXT rather than as numbers would read the last patch below the bound as
/// being past it. They are the release the substrate pins, a patch on either side of the bound,
/// the bound itself, and a step past it in each component a release is written in.
#[test]
fn the_release_comparison_spans_the_uncompilable_bound() {
    // (case, the release, whether a build here may carry it)
    let cases = [
        ("the release the substrate pins", "0.16.5", true),
        ("a patch older than the pinned one", "0.16.4", true),
        ("the last patch below the bound", "0.16.9", true),
        ("the first uncompilable release", "0.16.10", false),
        ("one patch past the first uncompilable", "0.16.11", false),
        ("one minor past the first uncompilable", "0.17.0", false),
        ("one major past the first uncompilable", "1.0.0", false),
    ];
    for case in cases {
        let (name, release, allowed) = case;
        assert_eq!(
            BOUND.admits(release),
            Some(allowed),
            "case {name:?}: expected release {release:?} below {FIRST_UNCOMPILABLE} to be allowed \
             = {allowed}, got {:?}",
            BOUND.admits(release)
        );
    }
    // A release that is not written as numbers is reported unreadable rather than supported, so
    // no check above can pass on one.
    assert_eq!(
        BOUND.admits("not-a-release"),
        None,
        "case \"an unreadable release\": expected no comparison at all, got {:?}",
        BOUND.admits("not-a-release")
    );
}

/// RULE: the same — stated as the reader, over synthetic manifests, so the check above is known
/// to fail on a requirement that admits a release the interpreter cannot be compiled against.
///
/// The rows span the declaration forms this tree uses: the exact pin the substrate carries, an
/// inline table, a dev-dependency, a renamed dependency, a declaration deferring to the root
/// table, a crate that is not the parser — and the CARET form the interpreter's own bytecode
/// compiler declares, which a manifest here may not take because it admits every later patch of
/// the line, the renamed one included.
#[test]
fn a_manifest_requirement_admitting_the_uncompilable_parser_is_reported() {
    let workspace_deps: BTreeMap<String, Declared> = [(
        DECLARED_CRATE.to_string(),
        Declared {
            req: Some("0.16.5".to_string()),
            ..Declared::default()
        },
    )]
    .into_iter()
    .collect();
    // (case, the manifest, how many requirements it declares, how many reports it owes)
    let cases = [
        (
            "the exact pin the substrate carries",
            "[dependencies]\nrustpython-ruff_python_ast = \"=0.16.5\"\n",
            1,
            0,
        ),
        (
            "an exact pin in an inline table with features",
            "[dependencies]\nrustpython-ruff_python_ast = { version = \"=0.16.5\", features = \
             [\"serde\"] }\n",
            1,
            0,
        ),
        (
            "a sibling crate of the parser, pinned exactly",
            "[dependencies]\nrustpython-ruff_text_size = \"=0.16.5\"\n",
            1,
            0,
        ),
        (
            "the caret form the bytecode compiler declares",
            "[dependencies]\nrustpython-ruff_python_ast = \"0.16.5\"\n",
            1,
            1,
        ),
        (
            "a caret requirement naming only the minor",
            "[dependencies]\nrustpython-ruff_python_ast = \"0.16\"\n",
            1,
            1,
        ),
        (
            "an exact pin spelling only the minor, which the renamed line also satisfies",
            "[dependencies]\nrustpython-ruff_python_ast = \"=0.16\"\n",
            1,
            1,
        ),
        (
            "a requirement on the uncompilable release itself",
            "[dependencies]\nrustpython-ruff_python_ast = \"=0.16.10\"\n",
            1,
            2,
        ),
        (
            "a dev-dependency walking the line forward",
            "[dev-dependencies]\nrustpython-ruff_python_ast = { version = \"0.16\" }\n",
            1,
            1,
        ),
        (
            "the parser under another key",
            "[dependencies]\nast = { version = \"0.16\", package = \
             \"rustpython-ruff_python_ast\" }\n",
            1,
            1,
        ),
        (
            "a declaration deferred to the root table",
            "[dependencies]\nrustpython-ruff_python_ast = { workspace = true }\n",
            1,
            1,
        ),
        (
            "a crate that is not the parser",
            "[dependencies]\nserde = \"1\"\n",
            0,
            0,
        ),
    ];
    for case in cases {
        let (name, manifest, declared, expected) = case;
        let (counted, reports) = pinned_requirement_reports(
            name,
            manifest,
            &workspace_deps,
            &PARSER_CRATES,
            "0.16.5",
            FIRST_UNCOMPILABLE,
        );
        assert_eq!(
            counted, declared,
            "case {name:?}: expected {declared} requirement(s) on the guest parser, got {counted}"
        );
        assert_eq!(
            reports.len(),
            expected,
            "case {name:?}: expected {expected} report(s), got {reports:#?}"
        );
    }
}
