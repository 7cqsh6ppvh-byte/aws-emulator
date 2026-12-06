// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the CAPABILITY ELEMENTS this front door publishes on a record of its
//! engine-version and orderable-option catalogs for the engines it answers from its OWN
//! tables (`service_common::rds_front_door_catalog_elements`).
//!
//! The sibling suite `front_door_catalog_elements.rs` holds the same seam to the engine whose
//! own control plane publishes a capability catalog, whose records are answered from that
//! catalog instead; this one is about every other engine of the door.
//!
//! The rule under test: an engine-version record and an orderable DB instance option each
//! carry, beside the members the model declares, the elements the recorded wire of this door
//! renders on that record — `MinorEngineVersion`, `SupportsRDSProxy` and `SupportsCluster` on
//! every engine-version record (plus `SupportsEnhancedBinlog` and
//! `SupportsChangeDataCaptureStreams` on a record of an engine whose storage a cluster
//! manages, whatever its own server keeps), the two version components and the two upgrade
//! capabilities on each UPGRADE TARGET of a record of an engine whose own control plane states
//! the line a release belongs to, and `SupportsOptimizedReads`,
//! `SupportsOptimizedWrites` and
//! `RequiresCustomProcessorFeatures` on every option — each answered for the engine, the
//! engine version and the instance class the record itself names, and each a definite boolean
//! rather than an absence a client cannot read.
//!
//! The tables span what that rule generalises over:
//!
//! * the engines this one front door serves — the engines whose DB instance owns its storage
//!   (MySQL, MariaDB, PostgreSQL, Oracle, SQL Server, Db2), both Aurora editions, and the
//!   graph engine of a sibling control plane — over EVERY version each of them publishes
//!   rather than one row;
//! * the engine VERSION dimension of a version-scoped capability: each published bound of the
//!   release the capability arrives in, one release below it and one above;
//! * the CLASS dimension of a class-scoped capability: a general-purpose, a memory-optimized
//!   and a compute-optimized class with local NVMe SSD storage, the same families without it,
//!   a burstable class, and the serverless capacity class of a cluster engine.
//!
//! Every call goes over the wire through the router the production emulator mounts, as a real
//! awsQuery form POST, so every assertion reads the XML the emulator itself produced.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_ok, optional_text, subtrees, text};

/// Assert one element of `record` reports `expected`, naming the case and what was read.
fn assert_element(case: &str, record: &str, element: &str, expected: &str) {
    let reported = optional_text(record, element);
    assert_eq!(
        reported.as_deref(),
        Some(expected),
        "case {case:?}: expected {element} {expected:?}, got {reported:?} in {record}"
    );
}

/// Assert `record` reports no `element` at all.
fn assert_no_element(case: &str, record: &str, element: &str) {
    let reported = optional_text(record, element);
    assert_eq!(
        reported, None,
        "case {case:?}: this record carries no {element}, got {reported:?} in {record}"
    );
}

/// Every engine-version record this front door publishes for `engine`, deprecated releases
/// included, optionally narrowed to one version.
async fn engine_versions(
    router: &MultiServiceRouter,
    case: &str,
    engine: &str,
    version: Option<&str>,
) -> Vec<String> {
    let mut params: Vec<(&str, &str)> = vec![
        ("Engine", engine),
        ("IncludeAll", "true"),
        ("MaxRecords", "100"),
    ];
    if let Some(version) = version {
        params.push(("EngineVersion", version));
    }
    let body = expect_ok(case, call(router, "DescribeDBEngineVersions", &params).await);
    let found = subtrees(&body, "DBEngineVersion");
    assert!(
        !found.is_empty(),
        "case {case:?}: this service publishes versions for this engine, got {body}"
    );
    found
}

/// Every orderable option of one `(engine, version, class)` combination — one per storage
/// type the combination is ordered with.
async fn options(
    router: &MultiServiceRouter,
    case: &str,
    engine: &str,
    version: &str,
    class: &str,
) -> Vec<String> {
    let body = expect_ok(
        case,
        call(
            router,
            "DescribeOrderableDBInstanceOptions",
            &[
                ("Engine", engine),
                ("EngineVersion", version),
                ("DBInstanceClass", class),
                ("MaxRecords", "100"),
            ],
        )
        .await,
    );
    let found = subtrees(&body, "OrderableDBInstanceOption");
    assert!(
        !found.is_empty(),
        "case {case:?}: this combination is one this service offers, got {body}"
    );
    found
}

/// One engine of the engine-version table: whether a DB proxy can front its versions, and
/// whether its storage is a CLUSTER's (which is where the binary-log elements are rendered).
struct EngineRow {
    /// Why this row is in the table.
    case: &'static str,
    engine: &'static str,
    /// What `SupportsRDSProxy` must report for every version of it.
    ///
    /// Source: the engines "Amazon RDS Proxy" publishes — Aurora MySQL, Aurora PostgreSQL,
    /// RDS for MariaDB, RDS for Microsoft SQL Server, RDS for MySQL and RDS for PostgreSQL.
    rds_proxy: bool,
    /// Whether this engine's storage is managed by its CLUSTER, so its versions carry the
    /// two binary-log elements — the Aurora editions, and the graph engine of a sibling
    /// control plane, whose instances are members of a cluster that owns their storage.
    cluster_engine: bool,
}

/// The engines the rule generalises over: each family this one front door publishes versions
/// for, including one engine of each sibling control plane it serves.
const ENGINES: &[EngineRow] = &[
    EngineRow {
        case: "RDS for MySQL",
        engine: "mysql",
        rds_proxy: true,
        cluster_engine: false,
    },
    EngineRow {
        case: "RDS for MariaDB",
        engine: "mariadb",
        rds_proxy: true,
        cluster_engine: false,
    },
    EngineRow {
        case: "RDS for PostgreSQL",
        engine: "postgres",
        rds_proxy: true,
        cluster_engine: false,
    },
    EngineRow {
        case: "RDS for Microsoft SQL Server",
        engine: "sqlserver-se",
        rds_proxy: true,
        cluster_engine: false,
    },
    EngineRow {
        case: "RDS for Oracle, which no DB proxy fronts",
        engine: "oracle-se2",
        rds_proxy: false,
        cluster_engine: false,
    },
    EngineRow {
        case: "RDS for Db2, which no DB proxy fronts",
        engine: "db2-se",
        rds_proxy: false,
        cluster_engine: false,
    },
    EngineRow {
        case: "Aurora MySQL-Compatible Edition",
        engine: "aurora-mysql",
        rds_proxy: true,
        cluster_engine: true,
    },
    EngineRow {
        case: "Aurora PostgreSQL-Compatible Edition",
        engine: "aurora-postgresql",
        rds_proxy: true,
        cluster_engine: true,
    },
    EngineRow {
        case: "the graph engine of a sibling control plane",
        engine: "neptune",
        rds_proxy: false,
        // Its instances are members of a cluster that owns their storage, so its records
        // carry the two binary-log elements — both unsupported, since its server keeps no
        // binary log.
        cluster_engine: true,
    },
];

/// Every engine-version record of every engine carries the minor version of its own release
/// and the capability elements of its engine — and the two binary-log elements exactly where
/// the door publishes them.
#[tokio::test]
async fn every_engine_version_record_carries_the_elements_the_door_publishes() {
    let router = emulator();

    for row in ENGINES {
        let records = engine_versions(&router, row.case, row.engine, None).await;
        for record in &records {
            let version = text(record, "EngineVersion");
            let major = text(record, "MajorEngineVersion");
            let case = format!("{} {version}", row.case);

            // `MinorEngineVersion` is the release WITHIN the record's own line: the record's
            // two version members are the two halves of one string, so the element is read
            // back off the record it was reported on rather than compared to a literal.
            let expected_minor = version
                .strip_prefix(&format!("{major}."))
                .unwrap_or_else(|| {
                    panic!("case {case:?}: {version} must name its own line {major}")
                });
            assert_element(&case, record, "MinorEngineVersion", expected_minor);
            assert!(
                !expected_minor.is_empty(),
                "case {case:?}: a release within a line is never empty, got {record}"
            );

            assert_element(
                &case,
                record,
                "SupportsRDSProxy",
                if row.rds_proxy { "true" } else { "false" },
            );
            // No engine version this front door publishes is deployed as a cluster of its
            // own: an instance of a cluster engine is a MEMBER of its cluster, which the
            // declared `SupportsGlobalDatabases`/`SupportsDBClusterGroup` report instead.
            assert_element(&case, record, "SupportsCluster", "false");

            // The binary-log elements are published on a record of an engine whose storage a
            // cluster manages and on no other.
            for element in ["SupportsEnhancedBinlog", "SupportsChangeDataCaptureStreams"] {
                if row.cluster_engine {
                    let reported = optional_text(record, element);
                    assert!(
                        matches!(reported.as_deref(), Some("true" | "false")),
                        "case {case:?}: expected {element} as a boolean, got {reported:?} \
                         in {record}"
                    );
                } else {
                    assert_no_element(&case, record, element);
                }
            }
        }
    }
}

/// One release of a cluster engine and the binary-log capabilities it publishes.
struct BinlogRow {
    /// Why this row is in the table.
    case: &'static str,
    engine: &'static str,
    version: &'static str,
    /// What `SupportsEnhancedBinlog` and `SupportsChangeDataCaptureStreams` must report.
    ///
    /// Source: "Setting up Aurora MySQL enhanced binary log", which publishes the enhanced
    /// binary log from Aurora MySQL version 3.03.1; a change-data-capture stream is read off
    /// that same log, and neither an Aurora PostgreSQL version nor a release of the graph
    /// engine has a binary log at all.
    offered: bool,
}

/// The release dimension of the two binary-log capabilities: a release of the line that
/// predates them, the first published release of the line that offers them, a later release
/// of that line, an engine of the other Aurora edition, which offers neither at any release,
/// and two releases of the graph engine, whose cluster keeps no binary log at all.
const BINLOG_RELEASES: &[BinlogRow] = &[
    BinlogRow {
        case: "an Aurora MySQL 5.7 release, which predates the capability",
        engine: "aurora-mysql",
        version: "5.7.mysql_aurora.2.11.6",
        offered: false,
    },
    BinlogRow {
        case: "the earliest Aurora MySQL 3 release this catalogue publishes",
        engine: "aurora-mysql",
        version: "8.0.mysql_aurora.3.05.2",
        offered: true,
    },
    BinlogRow {
        case: "the current Aurora MySQL 3 release",
        engine: "aurora-mysql",
        version: "8.0.mysql_aurora.3.10.3",
        offered: true,
    },
    BinlogRow {
        case: "an Aurora PostgreSQL release, which has no binary log",
        engine: "aurora-postgresql",
        version: "16.4",
        offered: false,
    },
    BinlogRow {
        case: "the current Aurora PostgreSQL release",
        engine: "aurora-postgresql",
        version: "17.9",
        offered: false,
    },
    BinlogRow {
        case: "the oldest release of the graph engine, whose server keeps no binary log",
        engine: "neptune",
        version: "1.1.1.0",
        offered: false,
    },
    BinlogRow {
        case: "the current release of the graph engine",
        engine: "neptune",
        version: "1.4.8.0",
        offered: false,
    },
];

/// A cluster engine's version reports the binary-log capabilities of its own release.
#[tokio::test]
async fn a_cluster_engine_version_reports_the_binary_log_capabilities_of_its_release() {
    let router = emulator();

    for row in BINLOG_RELEASES {
        let records = engine_versions(&router, row.case, row.engine, Some(row.version)).await;
        let expected = if row.offered { "true" } else { "false" };
        for record in &records {
            let case = format!("{} ({})", row.case, text(record, "EngineVersion"));
            assert_element(&case, record, "SupportsEnhancedBinlog", expected);
            assert_element(&case, record, "SupportsChangeDataCaptureStreams", expected);
        }
    }
}

/// The engine whose own published numbering states the LINE a release belongs to, so each
/// upgrade target of one of its records carries that line and the release within it.
const GRAPH_ENGINE: &str = "neptune";

/// The two upgrade capabilities an upgrade target of that engine reports, and what each of
/// them reports.
///
/// Sources: that control plane upgrades a cluster IN PLACE and restores a snapshot on the
/// version the snapshot holds, so no target is reached by upgrading a snapshot; and a global
/// database of it is upgraded cluster by cluster, so no target is reached by one upgrade of the
/// global database.
const GRAPH_TARGET_FLAGS: [(&str, &str); 2] = [
    ("SupportsSnapshotUpgrade", "false"),
    ("SupportsGlobalMinorVersionUpgrade", "false"),
];

/// Every upgrade target of a graph-engine record states the TARGET's own release: the line it
/// belongs to and the release within that line, which recompose into the version the target
/// names, plus the two upgrade capabilities of reaching it.
#[tokio::test]
async fn an_upgrade_target_of_the_graph_engine_states_its_own_release() {
    let router = emulator();

    // Every release the engine publishes, and every target of each of them, rather than one
    // row: the elements are the TARGET's own, so each of them is read back against the
    // version that target names.
    let records = engine_versions(&router, GRAPH_ENGINE, GRAPH_ENGINE, None).await;
    let mut targets_seen = 0usize;
    for record in &records {
        let version = text(record, "EngineVersion");
        for target in subtrees(record, "UpgradeTarget") {
            targets_seen += 1;
            let target_version = text(&target, "EngineVersion");
            let case = format!("{GRAPH_ENGINE} {version} -> {target_version}");
            let major = text(&target, "MajorEngineVersion");
            let minor = text(&target, "MinorEngineVersion");
            assert_eq!(
                format!("{major}.{minor}"),
                target_version,
                "case {case:?}: the two version components are the two halves of the \
                 target's own version, got {major:?} and {minor:?} in {target}"
            );
            for (element, expected) in GRAPH_TARGET_FLAGS {
                assert_element(&case, &target, element, expected);
            }
        }
    }
    assert!(
        targets_seen > 0,
        "case \"the graph engine\": its catalogue publishes upgrade paths, so the report must \
         carry upgrade targets to read, got none in {records:?}"
    );
}

/// One orderable combination and the optimization elements it reports.
struct OptionRow {
    /// Why this row is in the table.
    case: &'static str,
    engine: &'static str,
    version: &'static str,
    class: &'static str,
    /// What `SupportsOptimizedReads` must report.
    ///
    /// Source: "Improving query performance for RDS for MySQL with Amazon RDS Optimized
    /// Reads" (and the MariaDB and PostgreSQL pages beside it), which publishes the feature
    /// for those three engines on the general-purpose and memory-optimized classes that
    /// carry local NVMe SSD storage.
    optimized_reads: bool,
    /// What `SupportsOptimizedWrites` must report.
    ///
    /// Source: "Improving write performance with Amazon RDS Optimized Writes", which
    /// publishes the feature for RDS for MySQL version 8.0.30 and higher and RDS for MariaDB
    /// version 10.6 and higher, on the class families whose host carries it.
    optimized_writes: bool,
}

/// The class and release dimensions of the two optimizations, crossed with their
/// complements.
const OPTIONS: &[OptionRow] = &[
    OptionRow {
        case: "a memory-optimized class with local NVMe storage",
        engine: "mysql",
        version: "8.0.39",
        class: "db.r5d.8xlarge",
        optimized_reads: true,
        optimized_writes: true,
    },
    OptionRow {
        case: "a general-purpose class with local NVMe storage",
        engine: "postgres",
        version: "16.4",
        class: "db.m5d.4xlarge",
        optimized_reads: true,
        // PostgreSQL publishes Optimized Reads and not Optimized Writes.
        optimized_writes: false,
    },
    OptionRow {
        case: "a compute-optimized class with local NVMe storage",
        engine: "mysql",
        version: "8.0.39",
        class: "db.c6gd.12xlarge",
        optimized_reads: false,
        optimized_writes: false,
    },
    OptionRow {
        case: "a memory-optimized class without local NVMe storage",
        engine: "mysql",
        version: "8.0.39",
        class: "db.r5.12xlarge",
        optimized_reads: false,
        optimized_writes: true,
    },
    OptionRow {
        case: "a burstable class",
        engine: "mysql",
        version: "8.0.39",
        class: "db.t4g.large",
        optimized_reads: false,
        optimized_writes: false,
    },
    OptionRow {
        case: "one release below the published Optimized Writes floor",
        engine: "mysql",
        version: "8.0.28",
        class: "db.r5d.8xlarge",
        optimized_reads: true,
        optimized_writes: false,
    },
    OptionRow {
        case: "the published Optimized Writes floor",
        engine: "mysql",
        version: "8.0.30",
        class: "db.r5d.8xlarge",
        optimized_reads: true,
        optimized_writes: true,
    },
    OptionRow {
        case: "the published MariaDB Optimized Writes floor",
        engine: "mariadb",
        version: "10.6.20",
        class: "db.r5d.8xlarge",
        optimized_reads: true,
        optimized_writes: true,
    },
    OptionRow {
        case: "an engine that publishes neither optimization",
        engine: "db2-se",
        version: "11.5.11.0.sb00000000.r1",
        class: "db.r5d.8xlarge",
        optimized_reads: false,
        optimized_writes: false,
    },
    OptionRow {
        case: "the serverless capacity class of a cluster engine",
        engine: "aurora-postgresql",
        version: "16.6",
        class: "db.serverless",
        optimized_reads: false,
        optimized_writes: false,
    },
    OptionRow {
        case: "a provisioned class of a cluster engine, whose storage the cluster manages",
        engine: "aurora-mysql",
        version: "8.0.mysql_aurora.3.10.3",
        class: "db.r6g.large",
        optimized_reads: false,
        optimized_writes: false,
    },
];

/// Every option of a combination reports the two optimizations of that combination, and every
/// option reports that an order of it needs no processor features supplied.
#[tokio::test]
async fn every_orderable_option_reports_the_optimizations_of_its_combination() {
    let router = emulator();

    for row in OPTIONS {
        let found = options(&router, row.case, row.engine, row.version, row.class).await;
        for option in &found {
            let case = format!("{} on {}", row.case, text(option, "StorageType"));
            assert_element(
                &case,
                option,
                "SupportsOptimizedReads",
                if row.optimized_reads { "true" } else { "false" },
            );
            assert_element(
                &case,
                option,
                "SupportsOptimizedWrites",
                if row.optimized_writes { "true" } else { "false" },
            );
            // Processor features are what a caller MAY choose from the option's own
            // `AvailableProcessorFeatures`; no create of this front door requires them.
            assert_element(&case, option, "RequiresCustomProcessorFeatures", "false");
        }
    }
}

/// The elements of one catalogue record never appear on the other, and the record a CUSTOM
/// engine version operation answers with carries the engine-version elements too — the
/// elements are the SHAPE's, so every operation that reports that shape reports them.
#[tokio::test]
async fn the_elements_belong_to_the_shape_rather_than_to_one_report() {
    let router = emulator();

    let versions = engine_versions(&router, "an engine-version record", "mysql", Some("8.0.39"))
        .await;
    for record in &versions {
        for element in [
            "SupportsOptimizedReads",
            "SupportsOptimizedWrites",
            "RequiresCustomProcessorFeatures",
        ] {
            assert_no_element("an engine-version record", record, element);
        }
    }
    let options = options(
        &router,
        "an orderable option",
        "mysql",
        "8.0.39",
        "db.m5d.4xlarge",
    )
    .await;
    for option in &options {
        for element in ["MinorEngineVersion", "SupportsRDSProxy", "SupportsCluster"] {
            assert_no_element("an orderable option", option, element);
        }
    }

    // A CUSTOM engine version is answered through the same shape: the create's own record
    // carries the elements, and so does the entry the catalogue read lists it as.
    let case = "a custom engine version of RDS Custom for SQL Server";
    let created = expect_ok(
        case,
        call(
            &router,
            "CreateCustomDBEngineVersion",
            &[
                ("Engine", "custom-sqlserver-ee"),
                ("EngineVersion", "15.00.4249.2.my_cev1"),
                ("KMSKeyId", "11111111-2222-3333-4444-555555555555"),
                ("ImageId", "ami-0abcdef1234567890"),
            ],
        )
        .await,
    );
    assert_element(case, &created, "MinorEngineVersion", "4249.2.my_cev1");
    // RDS Custom gives the customer the host: no DB proxy fronts such an engine, and the
    // instance is not deployed as a cluster.
    assert_element(case, &created, "SupportsRDSProxy", "false");
    assert_element(case, &created, "SupportsCluster", "false");
}
