// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the capability elements this front door publishes on a record of
//! its engine-version and orderable-option catalogs that no view's model declares.
//!
//! The rule under test: a record of one of those two published catalogs carries, for an
//! engine whose OWN control plane publishes a capability catalog, every capability that
//! catalog holds — including the ones no model of this door declares, which the recorded
//! wire of such a catalog read carries on every record. The values are the engine's own
//! fixed facts, read from the one shared catalog both views answer from
//! (`service_common::docdb_engine_catalog`), so the element is published with the same
//! answer wherever it appears; and an engine of THIS door's own control plane, whose
//! capabilities its own model declares members for, gains none of them.
//!
//! The tables span what the rule generalises over:
//!
//! * every published release of the document engine, not just the one the issue that
//!   prompted this suite cited — so the per-release element (`MinorEngineVersion`) is read
//!   on a release whose minor component is `0`, on later patches of the same line, and on
//!   each major line the engine publishes;
//! * every upgrade target of each of those releases, where the same two version components
//!   are the TARGET's own rather than the record's;
//! * orderable options across the instance families and sizes that engine is offered in
//!   (an Intel line, three Graviton lines, a burstable one) crossed with both storage types
//!   it can be ordered with;
//! * and, as the control, the engines of this door's own control plane — a DB instance
//!   engine and an Aurora cluster engine — plus the graph engine of the other sibling
//!   control plane, which publish no such catalog: a record of one of them is answered from
//!   the capability's own published scope instead (`front_door_capability_elements.rs` holds
//!   that half), and the elements the door publishes on the UPGRADE TARGETS of a record stay
//!   with the engines whose own control plane states the line a release belongs to.
//!
//! Every call goes over the wire through the router the production emulator mounts
//! (`crate::db_instances::emulator`).

use crate::db_instances::{call, emulator, expect_ok, optional_text, subtrees, text};

/// The engine whose own control plane publishes the capability catalog these elements are
/// read from, as its `Engine` member spells it.
const DOCUMENT_ENGINE: &str = "docdb";

/// The elements published on an ENGINE-VERSION record of that engine, each with the value
/// the engine's capability set holds: this engine publishes no DB proxy and no DB instance
/// cluster of its own (a reader of its cluster is another member of that cluster), so both
/// flags are `false` on every release.
const VERSION_FLAGS: [(&str, bool); 2] = [("SupportsRDSProxy", false), ("SupportsCluster", false)];

/// The element published on each UPGRADE TARGET of such a record, with the value that
/// capability set holds: this engine upgrades a CLUSTER in place and publishes no snapshot
/// upgrade, so it is `false` on every target, a major-version one included.
const TARGET_FLAGS: [(&str, bool); 1] = [("SupportsSnapshotUpgrade", false)];

/// The elements published on an ORDERABLE OPTION of that engine, each with the value the
/// engine's option capability set holds: optimized reads and optimized writes are features
/// of other engines of the same door, and no class this engine is offered in requires
/// custom processor features.
const OPTION_FLAGS: [(&str, bool); 3] = [
    ("SupportsOptimizedReads", false),
    ("SupportsOptimizedWrites", false),
    ("RequiresCustomProcessorFeatures", false),
];

/// An engine of this door's own control plane, or of the other sibling one, whose records
/// gain none of the elements above — the rule is scoped to the engine whose control plane
/// publishes the catalog they are read from — each with a class it is offered on, so the
/// option half of the control reads a real option, and whether its own UPGRADE TARGETS state
/// the line a release belongs to: the graph engine's version IS its line plus its release, so
/// its targets carry the two version components and the snapshot upgrade from its OWN
/// numbering (`front_door_capability_elements.rs` and the graph-engine suite hold that half),
/// while a target of this door's own engines carries neither.
const OTHER_ENGINES: [(&str, &str, bool); 3] = [
    ("mysql", "db.m6gd.8xlarge", false),
    ("aurora-postgresql", "db.r6g.2xlarge", false),
    ("neptune", "db.serverless", true),
];

/// The instance classes an option is read for, spanning the families and sizes the document
/// engine is offered in — the two smallest and the largest of the Intel line, a size of each
/// Graviton line (the NVMe-backed one included) and the one burstable size.
const OPTION_CLASSES: [&str; 7] = [
    "db.r5.large",
    "db.r5.xlarge",
    "db.r5.24xlarge",
    "db.r6g.2xlarge",
    "db.r6gd.4xlarge",
    "db.r7g.16xlarge",
    "db.t3.medium",
];

/// The `major.minor` line and the minor component of a release, read off the release NUMBER
/// itself rather than from the catalog the handler answers from: `3.6.0` is minor `0` of line
/// `3.6`, `8.0.1` minor `1` of line `8.0`.
fn version_components(version: &str) -> (String, String) {
    let mut fields = version.split('.');
    let major = fields.next().expect("a release carries a major component");
    let line = fields.next().expect("a release carries a line component");
    let minor = fields
        .next()
        .expect("a release of this engine carries a minor component");
    (format!("{major}.{line}"), minor.to_string())
}

/// Every `<DBEngineVersion>` record this front door publishes for `engine`.
async fn engine_versions(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    engine: &str,
) -> Vec<String> {
    let body = expect_ok(
        case,
        call(
            router,
            "DescribeDBEngineVersions",
            &[
                ("Engine", engine.to_string()),
                ("MaxRecords", "100".to_string()),
            ],
        )
        .await,
    );
    let records = subtrees(&body, "DBEngineVersion");
    assert!(
        !records.is_empty(),
        "case {case:?}: {engine} publishes engine versions, so the report must carry them, \
         got {body}"
    );
    records
}

/// Every `<OrderableDBInstanceOption>` this front door publishes for `engine` on `class`.
async fn options(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    engine: &str,
    class: &str,
) -> Vec<String> {
    let body = expect_ok(
        case,
        call(
            router,
            "DescribeOrderableDBInstanceOptions",
            &[
                ("Engine", engine.to_string()),
                ("DBInstanceClass", class.to_string()),
                ("MaxRecords", "100".to_string()),
            ],
        )
        .await,
    );
    let published = subtrees(&body, "OrderableDBInstanceOption");
    assert!(
        !published.is_empty(),
        "case {case:?}: {engine} is offered on {class}, so the report must carry its \
         options, got {body}"
    );
    published
}

#[tokio::test]
async fn an_engine_version_record_publishes_its_own_minor_release_and_capability_flags() {
    let router = emulator();

    let records = engine_versions(&router, DOCUMENT_ENGINE, DOCUMENT_ENGINE).await;
    let mut lines: Vec<String> = Vec::new();
    for record in &records {
        let version = text(record, "EngineVersion");
        let case = format!("{DOCUMENT_ENGINE} {version}");
        let (line, minor) = version_components(&version);
        lines.push(line.clone());
        let reported = text(record, "MinorEngineVersion");
        assert_eq!(
            reported, minor,
            "case {case:?}: expected MinorEngineVersion {minor:?} — the release's own minor \
             component — got {reported:?} in {record}"
        );
        // The line the release belongs to is the modelled member beside it, and the two
        // have to agree about the same release.
        let reported_line = text(record, "MajorEngineVersion");
        assert_eq!(
            reported_line, line,
            "case {case:?}: expected MajorEngineVersion {line:?}, got {reported_line:?}"
        );
        for (member, expected) in VERSION_FLAGS {
            let reported = text(record, member);
            assert_eq!(
                reported,
                expected.to_string(),
                "case {case:?}: expected {member} {expected}, got {reported:?} in {record}"
            );
        }
    }
    // The rows really did span the engine's major lines and more than one release of one of
    // them, so the per-release element was read on a release whose minor is not `0`.
    lines.sort_unstable();
    lines.dedup();
    assert!(
        lines.len() >= 3 && records.len() > lines.len(),
        "the report must publish several lines and several releases of one of them for this \
         rule to be tested, got {} records over {lines:?}",
        records.len()
    );
}

#[tokio::test]
async fn every_upgrade_target_publishes_the_targets_own_release_and_snapshot_upgrade() {
    let router = emulator();

    let mut checked = 0usize;
    for record in engine_versions(&router, DOCUMENT_ENGINE, DOCUMENT_ENGINE).await {
        let from = text(&record, "EngineVersion");
        for target in subtrees(&record, "UpgradeTarget") {
            let version = text(&target, "EngineVersion");
            let case = format!("{DOCUMENT_ENGINE} {from} -> {version}");
            let (line, minor) = version_components(&version);
            let reported = (
                text(&target, "MajorEngineVersion"),
                text(&target, "MinorEngineVersion"),
            );
            assert_eq!(
                reported,
                (line.clone(), minor.clone()),
                "case {case:?}: a target reports the TARGET's own release components \
                 ({line:?}, {minor:?}), got {reported:?} in {target}"
            );
            for (member, expected) in TARGET_FLAGS {
                let reported = text(&target, member);
                assert_eq!(
                    reported,
                    expected.to_string(),
                    "case {case:?}: expected {member} {expected}, got {reported:?} in {target}"
                );
            }
            checked += 1;
        }
    }
    assert!(
        checked > 0,
        "the published releases of this engine have upgrade targets, so this rule must have \
         read some, read {checked}"
    );
}

#[tokio::test]
async fn an_orderable_option_publishes_the_engines_own_capability_flags() {
    let router = emulator();

    for class in OPTION_CLASSES {
        let published = options(&router, class, DOCUMENT_ENGINE, class).await;
        // One option per storage type the engine is ordered with, so the elements are read
        // on each of them rather than on one option of the class.
        let mut storage_types: Vec<String> = published
            .iter()
            .map(|option| text(option, "StorageType"))
            .collect();
        storage_types.sort_unstable();
        storage_types.dedup();
        assert!(
            storage_types.len() > 1,
            "case {class:?}: the class is offered once per storage type, got {storage_types:?}"
        );
        for option in &published {
            let case = format!("{DOCUMENT_ENGINE} {class} {}", text(option, "StorageType"));
            for (member, expected) in OPTION_FLAGS {
                let reported = text(option, member);
                assert_eq!(
                    reported,
                    expected.to_string(),
                    "case {case:?}: expected {member} {expected}, got {reported:?} in {option}"
                );
            }
        }
    }
}

/// An engine this door answers from its OWN tables carries none of the elements that are a
/// document-engine record's: an upgrade target of one carries no version components and no
/// snapshot upgrade, because the capability catalog those are read from is not its engine's.
/// The graph engine of the other sibling control plane is the one exception, and it is
/// asserted here too: its own published numbering states the line a release belongs to, so
/// its targets carry those elements read from THAT control plane.
///
/// The elements such a record DOES carry — the capability's own published scope, answered for
/// its engine, release and class — are the subject of `front_door_capability_elements.rs`;
/// what is asserted here is that each of them is answered at all, so a record of one catalog
/// is never served the other's projection.
#[tokio::test]
async fn an_engine_of_another_catalog_carries_no_upgrade_target_elements() {
    let router = emulator();

    for (engine, class, targets_state_their_line) in OTHER_ENGINES {
        for option in options(&router, engine, engine, class).await {
            let case = format!("{engine} {class}");
            for (member, _) in OPTION_FLAGS {
                let reported = optional_text(&option, member);
                assert!(
                    matches!(reported.as_deref(), Some("true" | "false")),
                    "case {case:?}: expected {member} answered for this combination, got \
                     {reported:?} in {option}"
                );
            }
        }
        // The engine-version records of this door's own engines, and of the graph engine of
        // the other sibling control plane: each answers the version elements for itself, and
        // an upgrade target carries the elements of a release's own line exactly where the
        // control plane that publishes the engine states that line.
        for record in engine_versions(&router, engine, engine).await {
            let case = format!("{engine} {}", text(&record, "EngineVersion"));
            for (member, _) in VERSION_FLAGS {
                let reported = optional_text(&record, member);
                assert!(
                    matches!(reported.as_deref(), Some("true" | "false")),
                    "case {case:?}: expected {member} answered for this engine, got \
                     {reported:?} in {record}"
                );
            }
            for target in subtrees(&record, "UpgradeTarget") {
                for (member, _) in TARGET_FLAGS {
                    let reported = optional_text(&target, member);
                    assert_eq!(
                        reported.is_some(),
                        targets_state_their_line,
                        "case {case:?}: {member} is published on an upgrade target of an \
                         engine whose control plane states a release's line and on no other, \
                         got {reported:?} in {target}"
                    );
                }
                for member in ["MajorEngineVersion", "MinorEngineVersion"] {
                    let reported = optional_text(&target, member);
                    assert_eq!(
                        reported.is_some(),
                        targets_state_their_line,
                        "case {case:?}: {member} is published on an upgrade target of an \
                         engine whose control plane states a release's line and on no other, \
                         got {reported:?} in {target}"
                    );
                }
            }
        }
    }
}
