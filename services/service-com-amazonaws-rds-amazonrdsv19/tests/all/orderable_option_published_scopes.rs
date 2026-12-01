// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the capability members of an orderable DB instance option whose
//! published scope is a (engine, DB instance class, storage type) TRIPLE rather than the
//! engine or the class alone, and for the CLUSTER-level engine defaults of the Aurora MySQL
//! release lines.
//!
//! The rules under test:
//!
//! 1. `OutpostCapable` — "whether a DB instance supports RDS on Outposts" — is reported true
//!    exactly where all three of the published Outposts scopes hold: the engine is one RDS on
//!    Outposts runs, the DB instance class is of a generation an Outpost rack offers, and the
//!    option is ordered with the storage type an Outpost volume is provisioned on. An option
//!    outside any one of the three reports it FALSE rather than leaving it absent.
//! 2. `SupportsClusters` — "whether DB instances can be configured as a Multi-AZ DB cluster" —
//!    is answered the same way, over that deployment's own three published scopes: the MySQL
//!    and PostgreSQL engines, the class families that carry local NVMe SSD storage, and the
//!    storage types the deployment is provisioned on. An instance of a CLUSTER engine is only
//!    ever a member of its cluster, so every option of one reports it true whatever it is
//!    ordered with.
//! 3. A DB cluster parameter group family publishes the cluster parameters ITS OWN release
//!    line carries, each with the engine's published description text: a parameter the engine
//!    introduced in a later line is absent from the earlier line's defaults, and the report is
//!    in parameter-name order, so the family's own set decides what sits at each index.
//!
//! Each rule is asserted over a TABLE spanning what it generalises over — every class purpose
//! and both halves of each scope, including engines, classes and families no issue cited — and
//! every call goes over the wire through the router the production emulator mounts
//! (`crate::db_instances::emulator`), as a real awsQuery form POST.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_ok, optional_text, subtrees, text};
use crate::engine_default_parameters::reported;

/// The orderable-options report.
const OPTIONS_ACTION: &str = "DescribeOrderableDBInstanceOptions";

/// The cluster engine-default report.
const CLUSTER_DEFAULTS_ACTION: &str = "DescribeEngineDefaultClusterParameters";

/// Every `<OrderableDBInstanceOption>` the report answers for one engine and class, as
/// `(StorageType, the option's XML)`.
async fn options_by_storage_type(
    router: &MultiServiceRouter,
    case: &str,
    engine: &str,
    class: &str,
) -> Vec<(String, String)> {
    // "Default: 100 Constraints: Minimum 20, maximum 1000" — the widest page the member
    // admits, so one call carries every option of the class.
    let params: Vec<(&str, &str)> = vec![
        ("Engine", engine),
        ("DBInstanceClass", class),
        ("MaxRecords", "1000"),
    ];
    let body = expect_ok(case, call(router, OPTIONS_ACTION, &params).await);
    let found: Vec<(String, String)> = subtrees(&body, "OrderableDBInstanceOption")
        .into_iter()
        .map(|option| (text(&option, "StorageType"), option))
        .collect();
    assert!(
        !found.is_empty(),
        "case {case:?}: the class is one this service offers for this engine, so it must be \
         reported, got {body}"
    );
    found
}

/// One (engine, class) row and the value a capability member takes on each storage type an
/// option of it is ordered with.
struct ScopedCapability {
    /// Why this row is in the table.
    case: &'static str,
    engine: &'static str,
    class: &'static str,
    /// `(StorageType, the value the member must report for an option ordered with it)`. Every
    /// type the row's engine publishes is listed, so a row states the member over the whole
    /// storage dimension rather than over one type.
    expected: &'static [(&'static str, &'static str)],
}

/// The rows for `OutpostCapable`.
///
/// Source: the "Working with Amazon RDS on Amazon Web Services Outposts" section of the Amazon
/// RDS User Guide, which publishes the engines RDS on Outposts runs (Amazon RDS for MySQL,
/// PostgreSQL and Microsoft SQL Server), the `db.m5` and `db.r5` DB instance class generations
/// an Outpost rack offers, and General Purpose SSD `gp2` as the storage a DB instance on an
/// Outpost is provisioned on. The rows cross each scope with its complement: an Outposts class
/// on a type that is not Outposts storage, a class of another generation, an engine the
/// section does not list, and an engine whose cluster manages the storage.
const OUTPOST_ROWS: &[ScopedCapability] = &[
    ScopedCapability {
        case: "the general-purpose Outposts generation of an engine Outposts runs",
        engine: "mysql",
        class: "db.m5.12xlarge",
        expected: &[("gp2", "true"), ("gp3", "false"), ("io1", "false"), ("io2", "false")],
    },
    ScopedCapability {
        case: "the memory-optimized Outposts generation of an engine Outposts runs",
        engine: "mysql",
        class: "db.r5.4xlarge",
        expected: &[("gp2", "true"), ("gp3", "false"), ("io1", "false"), ("io2", "false")],
    },
    ScopedCapability {
        // A class of the same purpose and a LATER generation: the rack offers the published
        // generations and no other.
        case: "a later general-purpose generation of an engine Outposts runs",
        engine: "mysql",
        class: "db.m6i.large",
        expected: &[("gp2", "false"), ("gp3", "false"), ("io1", "false"), ("io2", "false")],
    },
    ScopedCapability {
        case: "a compute-optimized class of an engine Outposts runs",
        engine: "mysql",
        class: "db.c6gd.12xlarge",
        expected: &[("gp2", "false"), ("gp3", "false"), ("io1", "false"), ("io2", "false")],
    },
    ScopedCapability {
        case: "an Outposts generation of the PostgreSQL engine",
        engine: "postgres",
        class: "db.r5.large",
        expected: &[("gp2", "true"), ("gp3", "false"), ("io1", "false"), ("io2", "false")],
    },
    ScopedCapability {
        case: "an Outposts generation of a SQL Server edition",
        engine: "sqlserver-se",
        class: "db.m5.2xlarge",
        expected: &[("gp2", "true"), ("gp3", "false"), ("io1", "false"), ("io2", "false")],
    },
    ScopedCapability {
        // An engine the Outposts section does not list, on a class and a storage type that
        // would otherwise qualify.
        case: "an Outposts generation of an engine Outposts does not run",
        engine: "mariadb",
        class: "db.m5.large",
        expected: &[("gp2", "false"), ("gp3", "false"), ("io1", "false"), ("io2", "false")],
    },
    ScopedCapability {
        case: "an Outposts generation of the Db2 engine",
        engine: "db2-se",
        class: "db.r5.large",
        expected: &[("gp2", "false"), ("gp3", "false"), ("io1", "false"), ("io2", "false")],
    },
    ScopedCapability {
        // A CLUSTER engine: its storage is the cluster's, so no volume of the instance is
        // provisioned on an Outpost at all.
        case: "an Outposts generation of a cluster engine",
        engine: "aurora-mysql",
        class: "db.r5.xlarge",
        expected: &[("aurora", "false"), ("aurora-iopt1", "false")],
    },
];

/// The rows for `SupportsClusters`.
///
/// Source: the "Multi-AZ DB cluster deployments" section of the Amazon RDS User Guide, which
/// publishes that deployment for Amazon RDS for MySQL and PostgreSQL, on the class families
/// that carry the instance's own local NVMe SSD storage, provisioned on General Purpose SSD
/// `gp3` or either Provisioned IOPS SSD type. The rows cross the class scope with its
/// complement (a local-NVMe class of each purpose beside the same family without local
/// storage, and a burstable class), and the storage scope with its complement (`gp2`).
const MULTI_AZ_CLUSTER_ROWS: &[ScopedCapability] = &[
    ScopedCapability {
        case: "a compute-optimized class with local NVMe storage",
        engine: "mysql",
        class: "db.c6gd.12xlarge",
        expected: &[("gp2", "false"), ("gp3", "true"), ("io1", "true"), ("io2", "true")],
    },
    ScopedCapability {
        case: "a memory-optimized class with local NVMe storage",
        engine: "mysql",
        class: "db.r5d.8xlarge",
        expected: &[("gp2", "false"), ("gp3", "true"), ("io1", "true"), ("io2", "true")],
    },
    ScopedCapability {
        case: "a general-purpose class with local NVMe storage",
        engine: "postgres",
        class: "db.m5d.4xlarge",
        expected: &[("gp2", "false"), ("gp3", "true"), ("io1", "true"), ("io2", "true")],
    },
    ScopedCapability {
        case: "a memory-optimized class without local NVMe storage",
        engine: "mysql",
        class: "db.r5.12xlarge",
        expected: &[("gp2", "false"), ("gp3", "false"), ("io1", "false"), ("io2", "false")],
    },
    ScopedCapability {
        case: "a burstable class",
        engine: "mysql",
        class: "db.t4g.medium",
        expected: &[("gp2", "false"), ("gp3", "false"), ("io1", "false"), ("io2", "false")],
    },
    ScopedCapability {
        case: "a local-NVMe class of an engine that backs no Multi-AZ DB cluster",
        engine: "oracle-se2",
        class: "db.r5d.4xlarge",
        expected: &[("gp2", "false"), ("gp3", "false"), ("io1", "false"), ("io2", "false")],
    },
    ScopedCapability {
        case: "a cluster engine, whose instance is only ever a cluster member",
        engine: "aurora-postgresql",
        class: "db.r6g.large",
        expected: &[("aurora", "true"), ("aurora-iopt1", "true")],
    },
];

/// Every option of a row reports `member` as the row states it for the storage type that
/// option is ordered with, and reports it on every type the engine publishes.
async fn assert_scoped_capability(
    router: &MultiServiceRouter,
    rows: &[ScopedCapability],
    member: &str,
) {
    for row in rows {
        let case = format!("{}: {member} of {} on {}", row.case, row.engine, row.class);
        let found = options_by_storage_type(router, &case, row.engine, row.class).await;
        for (storage_type, option) in &found {
            let Some((_, expected)) = row
                .expected
                .iter()
                .find(|(named, _)| named.eq_ignore_ascii_case(storage_type))
            else {
                panic!(
                    "case {case:?}: the row states {member} for every storage type the engine \
                     publishes, got the unlisted type {storage_type:?}"
                );
            };
            let reported = optional_text(option, member);
            assert_eq!(
                reported.as_deref(),
                Some(*expected),
                "case {case:?}: expected {member} {expected:?} on {storage_type:?}, got \
                 {reported:?} in {option}"
            );
        }
        assert!(
            row.expected
                .iter()
                .all(|(named, _)| found.iter().any(|(reported, _)| reported == named)),
            "case {case:?}: every storage type the row states must be reported, got {:?}",
            found
                .iter()
                .map(|(storage_type, _)| storage_type.clone())
                .collect::<Vec<String>>()
        );
    }
}

/// `OutpostCapable` follows the engine, the class generation and the option's own storage
/// type, and is reported on every option.
#[tokio::test]
async fn outpost_capability_follows_the_published_outposts_scope() {
    let router = emulator();
    assert_scoped_capability(&router, OUTPOST_ROWS, "OutpostCapable").await;
}

/// `SupportsClusters` follows the engine, the class's local storage and the option's own
/// storage type, and is reported on every option.
#[tokio::test]
async fn multi_az_db_cluster_capability_follows_the_published_deployment_scope() {
    let router = emulator();
    assert_scoped_capability(&router, MULTI_AZ_CLUSTER_ROWS, "SupportsClusters").await;
}

/// One cluster parameter and the published text the family reports for it.
struct PublishedCluster {
    /// The DB cluster parameter group family the entry is read through.
    family: &'static str,
    /// `ParameterName`.
    name: &'static str,
    /// `Description`, as the engine's own published list writes it.
    description: &'static str,
}

/// The entries: the Aurora MySQL binary-log replication parameters of the 5.7-compatible
/// line, whose published description text each report carries byte for byte, and the same
/// engine's hash-join switch, which the 8.0-compatible line publishes.
///
/// Source: the cluster-level rows of the Aurora MySQL parameter list in the Amazon Aurora
/// User Guide, whose `Description` column is the text the API reports.
const PUBLISHED_CLUSTER_PARAMETERS: &[PublishedCluster] = &[
    PublishedCluster {
        family: "aurora-mysql5.7",
        name: "aurora_binlog_read_buffer_size",
        description: "Read buffer size used by master dump thread when the switch \
                      aurora_binlog_use_large_read_buffer is ON.",
    },
    PublishedCluster {
        family: "aurora-mysql5.7",
        name: "aurora_binlog_replication_max_yield_seconds",
        description: "For Aurora MySQL versions between 2.04.5 - 2.04.8 and between 2.05 - \
                      2.08.* (inclusive), the maximum accepted value is 45. You can tune it \
                      to a higher value on 2.04.9 and later versions of 2.04.*, and on 2.09 \
                      and later versions. This parameter works only when the parameter \
                      aurora_binlog_use_large_read_buffer is set to 1.",
    },
    PublishedCluster {
        family: "aurora-mysql5.7",
        name: "aurora_binlog_use_large_read_buffer",
        description: "Switch for turning on the feature of replication improvement. When it \
                      is ON, aurora_binlog_read_buffer_size (see below) is used by master \
                      dump thread for binlog replication; otherwise default buffer size (8K) \
                      is used instead.",
    },
    PublishedCluster {
        family: "aurora-mysql5.7",
        name: "aurora_enable_repl_bin_log_filtering",
        description: "Enable filtering of replication records that are unusable by Aurora \
                      replicas on the master.",
    },
    PublishedCluster {
        // The 8.0-compatible line's own entry, which the line BELOW must not publish.
        family: "aurora-mysql8.0",
        name: "aurora_disable_hash_join",
        description: "Turns off the hash join optimization for the DB cluster.",
    },
];

/// The cluster parameters a family publishes, paged to exhaustion so the assertions see the
/// whole published set rather than its first page.
async fn cluster_defaults_of(
    router: &MultiServiceRouter,
    case: &str,
    family: &str,
) -> Vec<crate::engine_default_parameters::Reported> {
    let mut collected = Vec::new();
    let mut marker: Option<String> = None;
    // The published set is far shorter than this, so a report that kept issuing tokens would
    // be a pagination defect rather than a long catalog: the bound names it instead of
    // spinning.
    for _ in 0..50 {
        let mut params: Vec<(&str, String)> =
            vec![("DBParameterGroupFamily", family.to_string())];
        if let Some(marker) = &marker {
            params.push(("Marker", marker.clone()));
        }
        let body = expect_ok(case, call(router, CLUSTER_DEFAULTS_ACTION, &params).await);
        collected.extend(reported(&body));
        marker = optional_text(&body, "Marker");
        if marker.is_none() {
            return collected;
        }
    }
    panic!("case {case:?}: the report must end within 50 pages, got {marker:?}")
}

/// A family reports its engine's published description for every parameter it carries, and
/// reports it in parameter-name order.
#[tokio::test]
async fn a_cluster_family_publishes_the_engines_own_parameter_text() {
    let router = emulator();

    for entry in PUBLISHED_CLUSTER_PARAMETERS {
        let case = format!("{} of {}", entry.name, entry.family);
        let published = cluster_defaults_of(&router, &case, entry.family).await;
        let names: Vec<&str> = published.iter().map(|row| row.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(
            names, sorted,
            "case {case:?}: the report is in parameter-name order"
        );
        let found = published
            .iter()
            .find(|row| row.name == entry.name)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the family's own line carries this parameter, so it must \
                     be reported, got {names:?}"
                )
            });
        assert_eq!(
            found.description.as_deref(),
            Some(entry.description),
            "case {case:?}: expected the engine's published description, got {:?}",
            found.description
        );
    }
}

/// A parameter a later release line of the engine introduced is not published by an EARLIER
/// line's family: the hash-join switch is the 8.0-compatible line's, so the 5.7-compatible
/// family's defaults do not carry it and the parameters around it sit at the indices its
/// absence leaves them.
#[tokio::test]
async fn an_earlier_cluster_family_does_not_publish_a_later_lines_parameter() {
    let router = emulator();

    // (family, whether the family's line carries the hash-join switch).
    for (family, carried) in [("aurora-mysql5.7", false), ("aurora-mysql8.0", true)] {
        let case = format!("aurora_disable_hash_join in {family}");
        let published = cluster_defaults_of(&router, &case, family).await;
        let names: Vec<String> = published.iter().map(|row| row.name.clone()).collect();
        assert_eq!(
            names.iter().any(|name| name == "aurora_disable_hash_join"),
            carried,
            "case {case:?}: expected carried {carried}, got {names:?}"
        );
    }

    // The head of the 5.7-compatible line's published set, in the order the report answers:
    // the binary-log replication parameters, with the replication filter immediately after
    // the large-read-buffer switch.
    let case = "the head of the aurora-mysql5.7 cluster defaults";
    let published = cluster_defaults_of(&router, case, "aurora-mysql5.7").await;
    let head: Vec<String> = published
        .iter()
        .take(4)
        .map(|row| row.name.clone())
        .collect();
    assert_eq!(
        head,
        vec![
            "aurora_binlog_read_buffer_size".to_string(),
            "aurora_binlog_replication_max_yield_seconds".to_string(),
            "aurora_binlog_use_large_read_buffer".to_string(),
            "aurora_enable_repl_bin_log_filtering".to_string(),
        ],
        "case {case:?}: expected the published head of this family's cluster defaults"
    );
}
