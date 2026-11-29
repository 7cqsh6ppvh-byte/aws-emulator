// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the INVENTORY the graph engine's two catalog reads publish through
//! this one `rds` front door: which releases a version can be upgraded to, and which DB
//! instance classes a cluster member of that engine can be ordered in.
//!
//! This front door serves three control planes (`src/service.rs`): Amazon RDS, Amazon
//! DocumentDB and Amazon Neptune publish one wire identity, so a graph client's catalog
//! reads land here. The two rules these tables pin:
//!
//! 1. an engine-version entry's `ValidUpgradeTarget` names the releases that version can be
//!    upgraded to IN PLACE, which for this engine is its own line's later releases (a minor
//!    upgrade) and the releases of the line published NEXT (a major upgrade) — a line two
//!    steps on is reached by taking the step between them first, so it is named by no
//!    target;
//! 2. the classes an option is offered in are the ones that engine's own control plane
//!    publishes, each line in its own published sizes — so a class of a published line is
//!    reported as orderable and a size that line does not publish is reported in no option.
//!
//! Both rules are asserted over tables whose rows differ along what each rule generalises
//! over: every published major-version line (the first, the middle ones and the latest,
//! which has no line after it), and the class lines of both processor vendors, in their
//! smallest size, their largest size, and a size one line publishes while its neighbours do
//! not.
//!
//! What an offered option CARRIES for this engine — its licence model, its zones, the
//! cluster-member and capability members, and one option per published storage type and
//! release — is the sibling [`crate::graph_engine_published_classes`] suite's table; this one
//! pins the SIZES each line is offered in, and the one capability member a catalog answers
//! only where its own control plane publishes it.
//!
//! The harness (`emulator`, `call`, `expect_ok` and the element readers) is the
//! [`crate::db_instances`] suite's, the engine-version reader is
//! [`crate::db_engine_versions::all_versions_of`] and the option reader
//! [`crate::orderable_db_instance_options`]'s, reused rather than copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_engine_versions::all_versions_of;
use crate::db_instances::{call, emulator, expect_ok, optional_text, subtrees, text};
use crate::orderable_db_instance_options::options;

/// The engine these tables are about: the graph engine of the Amazon Neptune control plane
/// this front door serves.
const ENGINE: &str = "neptune";

/// One engine-version entry of [`ENGINE`], as the catalog read reports it.
struct Release {
    /// `EngineVersion`.
    version: String,
    /// `MajorEngineVersion` — the published line this release belongs to.
    line: String,
    /// `(EngineVersion, IsMajorVersionUpgrade)` of each `ValidUpgradeTarget` entry.
    targets: Vec<(String, String)>,
}

/// Every release [`ENGINE`] publishes, in the order the catalog read reports them.
///
/// The report itself is read through the one helper the catalogue suites share
/// ([`all_versions_of`], which pages the report to exhaustion); this projection adds the one
/// thing those suites do not read, each entry's upgrade targets.
async fn published_releases(router: &MultiServiceRouter) -> Vec<Release> {
    all_versions_of(router, ENGINE)
        .await
        .iter()
        .map(|version| Release {
            version: version.engine_version.clone(),
            line: version.major_engine_version.clone(),
            targets: subtrees(&version.xml, "UpgradeTarget")
                .iter()
                .map(|target| {
                    (
                        text(target, "EngineVersion"),
                        text(target, "IsMajorVersionUpgrade"),
                    )
                })
                .collect(),
        })
        .collect()
}

/// The published lines, in the order the catalog reports their releases.
fn published_lines(releases: &[Release]) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for release in releases {
        if lines.last() != Some(&release.line) {
            lines.push(release.line.clone());
        }
    }
    lines
}

#[tokio::test]
async fn an_upgrade_target_of_the_graph_engine_steps_one_published_line_at_a_time() {
    let router = emulator();
    let releases = published_releases(&router).await;
    let lines = published_lines(&releases);
    assert!(
        lines.len() >= 3,
        "expected the engine to publish several major-version lines to step through, got \
         {lines:?}"
    );

    // Each row of this table is one published line, which is the axis the rule generalises
    // over: the first line, every middle one, and the latest, which has no line after it.
    for (position, line) in lines.iter().enumerate() {
        let next = lines.get(position + 1);
        let of_line: Vec<&Release> = releases
            .iter()
            .filter(|release| &release.line == line)
            .collect();
        assert!(
            !of_line.is_empty(),
            "case {line:?}: a published line reports its own releases"
        );

        for release in &of_line {
            let case = format!("{ENGINE} {}", release.version);
            for (target, is_major) in &release.targets {
                let target_line = releases
                    .iter()
                    .find(|published| &published.version == target)
                    .map(|published| published.line.clone())
                    .unwrap_or_else(|| {
                        panic!(
                            "case {case:?}: an upgrade target must be a release this catalog \
                             publishes, got {target:?}"
                        )
                    });
                let reachable = &target_line == line || Some(&target_line) == next;
                assert!(
                    reachable,
                    "case {case:?}: an upgrade moves within this line or onto the line \
                     published next ({next:?}), so {target} of line {target_line} must not \
                     be offered"
                );
                let expected_major = (&target_line != line).to_string();
                assert_eq!(
                    is_major, &expected_major,
                    "case {case:?}: the target {target} is in line {target_line}, so \
                     IsMajorVersionUpgrade must be {expected_major}, got {is_major}"
                );
            }

            // The step onto the next line is OFFERED where there is one: an upgrade planner
            // reads this chain to get off a line, so a release of a line that is not the
            // latest names at least one release of the line after it.
            if let Some(next) = next {
                let steps_on = release
                    .targets
                    .iter()
                    .filter(|(target, _)| {
                        releases
                            .iter()
                            .any(|published| &published.version == target && &published.line == next)
                    })
                    .count();
                assert!(
                    steps_on > 0,
                    "case {case:?}: expected an upgrade onto the next published line {next}, \
                     got targets {:?}",
                    release.targets
                );
            } else {
                let major_targets: Vec<&(String, String)> = release
                    .targets
                    .iter()
                    .filter(|(_, is_major)| is_major == "true")
                    .collect();
                assert!(
                    major_targets.is_empty(),
                    "case {case:?}: the latest published line has no line after it, so no \
                     major-version upgrade is offered, got {major_targets:?}"
                );
            }
        }
    }

    // The last release of the last line is the end of the chain: nothing to upgrade to.
    let last = releases
        .last()
        .expect("the engine publishes at least one release");
    assert!(
        last.targets.is_empty(),
        "case {:?}: the newest release has no upgrade target, got {:?}",
        last.version,
        last.targets
    );
}

/// One DB instance class row: (case, the class, whether the engine's class list publishes
/// it).
///
/// The rows span the axis this suite is about and the sibling
/// [`crate::graph_engine_published_classes`] suite is not: the SIZES each published line is
/// offered in. Two lines of the same vendor stop at different sizes, so a size one of them
/// publishes is no class of the other, and a size no line of this engine publishes is a class
/// of none. Only `db.r7i.12xlarge` was cited by the issue that prompted them; what each
/// offered option CARRIES (the licence model, the zones, the cluster-member and capability
/// members, one option per published storage type and release) is that sibling suite's table
/// and is not restated here.
const CLASS_ROWS: &[(&str, &str, bool)] = &[
    ("the smallest size of the current Intel line", "db.r7i.large", true),
    ("the class the issue cited", "db.r7i.12xlarge", true),
    (
        "the largest size of the current Intel line",
        "db.r7i.48xlarge",
        true,
    ),
    ("the largest size of the earlier Intel line", "db.r6i.32xlarge", true),
    ("the largest size of the Graviton line", "db.r7g.16xlarge", true),
    // `32xlarge` is a size the earlier Intel line publishes and the current one does not,
    // and `48xlarge` is the other way round: a line is offered in ITS OWN sizes.
    (
        "a size the current Intel line does not publish",
        "db.r7i.32xlarge",
        false,
    ),
    (
        "a size the earlier Intel line does not publish",
        "db.r6i.48xlarge",
        false,
    ),
    (
        "a size the Graviton line does not publish",
        "db.r7g.48xlarge",
        false,
    ),
];

#[tokio::test]
async fn every_class_line_the_graph_engine_publishes_is_orderable_in_its_own_sizes() {
    let router = emulator();

    for (case, class, published) in CLASS_ROWS {
        let body = expect_ok(
            case,
            call(
                &router,
                "DescribeOrderableDBInstanceOptions",
                &[
                    ("Engine", ENGINE.to_string()),
                    ("DBInstanceClass", (*class).to_string()),
                    ("MaxRecords", "1000".to_string()),
                ],
            )
            .await,
        );
        let offered = options(&body);
        if !*published {
            assert!(
                offered.is_empty(),
                "case {case:?}: {class} is no size this line of the engine's own class list \
                 publishes, so it must be offered in no option, got {} of them",
                offered.len()
            );
            continue;
        }
        assert!(
            !offered.is_empty(),
            "case {case:?}: {class} is a class this engine's control plane publishes, so it \
             must be reported as orderable"
        );
        for option in &offered {
            assert_eq!(
                option.engine, ENGINE,
                "case {case:?}: every option is of the engine asked for, got {}",
                option.xml
            );
            assert_eq!(
                option.db_instance_class, *class,
                "case {case:?}: DBInstanceClass narrows the report, got {}",
                option.xml
            );
        }
    }
}

/// One engine row for the member a catalog publishes only where its own control plane models
/// it: (case, the engine, a class of it, whether an option of it carries
/// `SupportsStorageAutoscaling`).
///
/// The rows span the two kinds of control plane this one front door serves: its OWN engines,
/// whose option shape models the member (an Aurora cluster engine, whose storage is the
/// cluster's, and an engine whose DB instance owns its storage), and the engines of the two
/// SIBLING control planes, whose own option shapes model no such member
/// (`smithy_query(query="shape",shape="OrderableDBInstanceOption")` on the Amazon Neptune and
/// Amazon DocumentDB models). Only the graph engine was cited by the issue that prompted
/// them.
const STORAGE_AUTOSCALING_ROWS: &[(&str, &str, &str, bool)] = &[
    ("the graph engine", ENGINE, "db.r7i.12xlarge", false),
    ("the graph engine on its burstable class", ENGINE, "db.t3.medium", false),
    ("the document engine", "docdb", "db.r5.large", false),
    (
        "this door's own cluster engine",
        "aurora-postgresql",
        "db.serverless",
        true,
    ),
    (
        "this door's own engine whose instance owns its storage",
        "postgres",
        "db.m5.large",
        true,
    ),
];

#[tokio::test]
async fn an_option_publishes_storage_autoscaling_only_where_its_control_plane_models_it() {
    let router = emulator();

    for (case, engine, class, publishes) in STORAGE_AUTOSCALING_ROWS {
        let body = expect_ok(
            case,
            call(
                &router,
                "DescribeOrderableDBInstanceOptions",
                &[
                    ("Engine", (*engine).to_string()),
                    ("DBInstanceClass", (*class).to_string()),
                    ("MaxRecords", "1000".to_string()),
                ],
            )
            .await,
        );
        let offered = options(&body);
        assert!(
            !offered.is_empty(),
            "case {case:?}: {class} is a class this engine is offered in, so it must be \
             reported"
        );
        for option in &offered {
            let reported = optional_text(&option.xml, "SupportsStorageAutoscaling");
            if *publishes {
                assert!(
                    reported.is_some(),
                    "case {case:?}: this control plane's option publishes the member, so it \
                     must be reported for the storage type an order names, got {}",
                    option.xml
                );
            } else {
                assert_eq!(
                    reported, None,
                    "case {case:?}: this control plane's catalog publishes no storage \
                     autoscaling at all, so the member is absent rather than false, got {}",
                    option.xml
                );
            }
        }
    }
}
