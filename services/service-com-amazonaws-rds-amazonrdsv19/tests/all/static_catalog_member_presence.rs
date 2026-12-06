// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH members RDS's static reference catalogs carry, and where each
//! published value comes from: the capability members an orderable DB instance option reports
//! about its engine, and the CLUSTER-level engine defaults of the MySQL-compatible cluster
//! engines.
//!
//! The rules under test, each asserted over a TABLE spanning the class it generalises over
//! rather than over one request:
//!
//! 1. An orderable option reports a capability member only where the option's ENGINE
//!    publishes the facility that member names, and carries no such member at all where the
//!    engine publishes no form of it — the reading `SupportsStorageAutoscaling` already gets
//!    on an engine whose cluster owns the storage. Two members of the shape are scoped that
//!    way: a DB engine mode is named at a cluster's create and is "Valid for Cluster Type:
//!    Aurora DB clusters only" (`CreateDBClusterMessage$EngineMode`), so only an Aurora
//!    option reports `SupportedEngineModes`; and a DB cluster group takes one engine for
//!    every member cluster, out of the two `CreateDBClusterGroup$Engine` admits
//!    (`aurora-mysql`, `aurora-postgresql`), so only an Aurora option reports
//!    `SupportsDBClusterGroup`. The members that are facts about every orderable combination
//!    are reported either way, which is what keeps this rule from reading as "report less".
//! 2. The CLUSTER-level defaults of a MySQL-compatible family are that family's published
//!    list in ascending `ParameterName` order — asserted as the LITERAL head of each release
//!    line, so a drift in the catalog fails here instead of moving with it — and the page's
//!    `Marker` names the LAST parameter that page served.
//! 3. `Parameter$Source` is "the source of the parameter value", so a cluster-level entry
//!    bounding a facility the managed service runs AROUND the engine (the connections its
//!    write-forwarding layer opens) is reported under `system` and every entry whose value
//!    the engine's own build settles under `engine-default`; and an entry published at BOTH
//!    levels carries ONE published record, whichever level reports it.
//!
//! Every call goes over the wire: the service is mounted on a `MultiServiceRouter` exactly as
//! the production router mounts it (`crate::db_instances::emulator`), each request is a real
//! awsQuery form POST carrying the SigV4 credential scope the router keys on, and every
//! assertion reads the XML the emulator answered with.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    encode_marker, PARAMETER_SOURCE_ENGINE_DEFAULT, PARAMETER_SOURCE_SYSTEM,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_ok, optional_text, subtrees, text, texts};
use crate::engine_default_parameters::{reported, Reported};

/// The orderable-options report.
const OPTIONS_ACTION: &str = "DescribeOrderableDBInstanceOptions";

/// The cluster engine-default report.
const CLUSTER_DEFAULTS_ACTION: &str = "DescribeEngineDefaultClusterParameters";

/// The per-instance engine-default report, which publishes the same record for a parameter
/// both levels carry.
const INSTANCE_DEFAULTS_ACTION: &str = "DescribeEngineDefaultParameters";

// ---------------------------------------------------------------------------
// Rule 1: a capability member is reported where its engine publishes the facility
// ---------------------------------------------------------------------------

/// One row of the member-presence table: an engine, a class of it, and whether that engine
/// publishes the two engine-scoped facilities.
struct PresenceRow {
    case: &'static str,
    engine: &'static str,
    /// The class to narrow the report to, or `None` to read every class of the engine.
    class: Option<&'static str>,
    /// Whether an option of this engine reports `SupportedEngineModes` and
    /// `SupportsDBClusterGroup` at all: both facilities are published for the Aurora engines
    /// and for no other engine this front door serves.
    publishes_cluster_facilities: bool,
}

/// The rows: both Aurora editions (the engines that publish a DB engine mode and a DB
/// cluster group), two engines whose DB INSTANCE owns its storage, a core-licensed engine,
/// and one engine of each sibling control plane this one front door serves — whose own
/// option shapes declare neither member at all.
const PRESENCE_ROWS: &[PresenceRow] = &[
    PresenceRow {
        case: "Aurora MySQL on a family-and-size class",
        engine: "aurora-mysql",
        class: Some("db.r6g.large"),
        publishes_cluster_facilities: true,
    },
    PresenceRow {
        case: "Aurora PostgreSQL on the serverless capacity class",
        engine: "aurora-postgresql",
        class: Some("db.serverless"),
        publishes_cluster_facilities: true,
    },
    PresenceRow {
        case: "RDS for MySQL on a class with local NVMe storage",
        engine: "mysql",
        class: Some("db.c6gd.12xlarge"),
        publishes_cluster_facilities: false,
    },
    PresenceRow {
        case: "RDS for PostgreSQL on a class without local NVMe storage",
        engine: "postgres",
        class: Some("db.m6i.large"),
        publishes_cluster_facilities: false,
    },
    PresenceRow {
        case: "RDS for Oracle on a memory-optimized class",
        engine: "oracle-se2",
        class: Some("db.r5d.4xlarge"),
        publishes_cluster_facilities: false,
    },
    PresenceRow {
        case: "RDS for MariaDB, over every class it is offered on",
        engine: "mariadb",
        class: None,
        publishes_cluster_facilities: false,
    },
    PresenceRow {
        case: "the document engine of a sibling control plane",
        engine: "docdb",
        class: None,
        publishes_cluster_facilities: false,
    },
    PresenceRow {
        case: "the graph engine of a sibling control plane",
        engine: "neptune",
        class: None,
        publishes_cluster_facilities: false,
    },
];

/// The members an option reports whatever its engine is: the identity of the combination and
/// the capabilities every orderable combination is an answer about. Asserted on every row, so
/// the rule above cannot be satisfied by reporting less.
const MEMBERS_OF_EVERY_OPTION: [&str; 10] = [
    "Engine",
    "EngineVersion",
    "DBInstanceClass",
    "LicenseModel",
    "StorageType",
    "MultiAZCapable",
    "ReadReplicaCapable",
    "Vpc",
    "SupportsStorageEncryption",
    "SupportsClusters",
];

/// The two members whose presence is the ENGINE's: see this module's header for where each
/// facility is published.
const ENGINE_SCOPED_MEMBERS: [&str; 2] = ["SupportedEngineModes", "SupportsDBClusterGroup"];

/// Every option the report answers for one engine, optionally narrowed to one class.
async fn options(
    router: &MultiServiceRouter,
    case: &str,
    engine: &str,
    class: Option<&str>,
) -> Vec<String> {
    // "Default: 100 Constraints: Minimum 20, maximum 1000" — the widest page the member
    // admits, so one call carries the options of the engine rather than a window onto them.
    let mut params: Vec<(&str, &str)> = vec![("Engine", engine), ("MaxRecords", "1000")];
    if let Some(class) = class {
        params.push(("DBInstanceClass", class));
    }
    let body = expect_ok(case, call(router, OPTIONS_ACTION, &params).await);
    let found = subtrees(&body, "OrderableDBInstanceOption");
    assert!(
        !found.is_empty(),
        "case {case:?}: this service offers this engine, so it must report options, got {body}"
    );
    found
}

#[tokio::test]
async fn an_option_reports_an_engine_scoped_capability_only_where_its_engine_publishes_it() {
    let router = emulator();

    for row in PRESENCE_ROWS {
        let found = options(&router, row.case, row.engine, row.class).await;
        for option in &found {
            let case = format!(
                "{}: {} on {} {}",
                row.case,
                row.engine,
                text(option, "DBInstanceClass"),
                text(option, "StorageType")
            );
            for member in MEMBERS_OF_EVERY_OPTION {
                assert!(
                    optional_text(option, member).is_some(),
                    "case {case:?}: {member} is a fact about every orderable combination, so \
                     every option reports it, got {option}"
                );
            }
            for member in ENGINE_SCOPED_MEMBERS {
                let reported = subtrees(option, member);
                assert_eq!(
                    !reported.is_empty(),
                    row.publishes_cluster_facilities,
                    "case {case:?}: {member} is reported where the engine publishes the \
                     facility it names and is absent where it publishes none, so it must be \
                     {} here, got {reported:?} in {option}",
                    match row.publishes_cluster_facilities {
                        true => "reported",
                        false => "absent",
                    }
                );
            }
        }
    }
}

/// An Aurora option reports the engine mode its VERSION is offered in rather than an empty
/// list: the member is present on exactly the engines of rule 1 and carries the mode the
/// engine-version catalogue publishes for that release.
#[tokio::test]
async fn an_aurora_option_reports_the_engine_mode_its_version_is_offered_in() {
    let router = emulator();

    for engine in ["aurora-mysql", "aurora-postgresql"] {
        let case = format!("the engine modes of {engine}");
        for option in options(&router, &case, engine, None).await {
            let case = format!("{case} {}", text(&option, "EngineVersion"));
            let modes = subtrees(&option, "SupportedEngineModes");
            assert_eq!(
                modes.len(),
                1,
                "case {case:?}: the engine modes are reported once, got {option}"
            );
            let members = texts(&modes[0], "member");
            assert!(
                members.iter().any(|mode| mode == "provisioned"),
                "case {case:?}: every published release of this engine is offered in the \
                 provisioned engine mode, got {members:?} in {option}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Rules 2 and 3: the CLUSTER-level defaults of a MySQL-compatible family
// ---------------------------------------------------------------------------

/// The smallest page `MaxRecords` admits ("Constraints: Minimum 20, maximum 100"), which is
/// the window each head below is read through.
const PAGE: usize = 20;

/// The first page of the cluster-level defaults of a family of Aurora MySQL's 5.7 line, in
/// the ascending `ParameterName` order the report is paginated in.
///
/// The entries are LITERALS, written from the cluster-level rows of that engine's published
/// parameter list: the `aurora_` settings of its binary-log replication and its write
/// forwarding, the role ARNs of its Amazon S3 and machine-learning integrations, and the
/// server system variables that apply to every instance of the cluster at once. A parameter
/// the engine introduced in a later release LINE is not in this family's list, which is why
/// the 8.0 head below opens on a different name.
const HEAD_5_7: [&str; PAGE] = [
    "aurora_binlog_read_buffer_size",
    "aurora_binlog_replication_max_yield_seconds",
    "aurora_binlog_use_large_read_buffer",
    "aurora_enable_repl_bin_log_filtering",
    "aurora_enable_replica_log_compression",
    "aurora_full_double_precision_in_json",
    "aurora_fwd_master_idle_timeout",
    "aurora_fwd_master_max_connections_pct",
    "aurora_load_from_s3_role",
    "aurora_parallel_query",
    "aurora_select_into_s3_role",
    "aurora_tmpdir_upgrade",
    "aurora_tmptable_enable_per_table_limit",
    "auto_increment_increment",
    "auto_increment_offset",
    "autocommit",
    "aws_default_comprehend_role",
    "aws_default_lambda_role",
    "aws_default_s3_role",
    "aws_default_sagemaker_role",
];

/// The same page for a family of the 8.0 line: the same published order with the entries that
/// line added in it — the hash-join switch, the enhanced binary log and the 8.0 spelling of
/// the write-forwarding pair — which pushes the page's end earlier in the alphabet.
const HEAD_8_0: [&str; PAGE] = [
    "activate_all_roles_on_login",
    "aurora_binlog_read_buffer_size",
    "aurora_binlog_replication_max_yield_seconds",
    "aurora_binlog_use_large_read_buffer",
    "aurora_disable_hash_join",
    "aurora_enable_repl_bin_log_filtering",
    "aurora_enable_replica_log_compression",
    "aurora_enhanced_binlog",
    "aurora_full_double_precision_in_json",
    "aurora_fwd_master_idle_timeout",
    "aurora_fwd_master_max_connections_pct",
    "aurora_fwd_writer_idle_timeout",
    "aurora_fwd_writer_max_connections_pct",
    "aurora_load_from_s3_role",
    "aurora_parallel_query",
    "aurora_select_into_s3_role",
    "aurora_tmpdir_upgrade",
    "aurora_tmptable_enable_per_table_limit",
    "auto_increment_increment",
    "auto_increment_offset",
];

/// The cluster parameters whose value the managed SERVICE supplies rather than the engine's
/// own build, and which a report therefore sources `system`: the connections the service's
/// WRITE FORWARDING layer opens are bounded by this pair, under the name each release line
/// publishes it as. Every other cluster-level entry runs at the engine's own default and is
/// sourced `engine-default`.
///
/// Source: recorded behaviour of the cluster-level defaults of a MySQL-compatible family.
/// `pub(crate)` with the reader below because the sibling parameter suites assert the same
/// `Source` on the same entries, wherever a cluster-level parameter is reported.
pub(crate) const SERVICE_SUPPLIED_CLUSTER_PARAMETERS: [&str; 4] = [
    "aurora_fwd_master_idle_timeout",
    "aurora_fwd_master_max_connections_pct",
    "aurora_fwd_writer_idle_timeout",
    "aurora_fwd_writer_max_connections_pct",
];

/// The `Source` a cluster-level report carries for the published parameter `name`.
pub(crate) fn cluster_source(name: &str) -> &'static str {
    if SERVICE_SUPPLIED_CLUSTER_PARAMETERS.contains(&name) {
        PARAMETER_SOURCE_SYSTEM
    } else {
        PARAMETER_SOURCE_ENGINE_DEFAULT
    }
}

/// One cluster-default page of `family`, asserted to answer 200: the parameters and the
/// `Marker`.
async fn cluster_page(
    router: &MultiServiceRouter,
    case: &str,
    family: &str,
    page_size: Option<usize>,
) -> (Vec<Reported>, Option<String>) {
    let mut params: Vec<(&str, String)> =
        vec![("DBParameterGroupFamily", family.to_string())];
    if let Some(page_size) = page_size {
        params.push(("MaxRecords", page_size.to_string()));
    }
    let body = expect_ok(case, call(router, CLUSTER_DEFAULTS_ACTION, &params).await);
    (reported(&body), optional_text(&body, "Marker"))
}

#[tokio::test]
async fn a_mysql_cluster_familys_defaults_open_on_its_own_release_lines_head() {
    let router = emulator();

    // One row per release line of the Aurora engine, plus the RDS engine that runs the same
    // server in a Multi-AZ DB cluster and so publishes the same vocabulary at its own line.
    for (family, head) in [
        ("aurora-mysql5.7", HEAD_5_7),
        ("aurora-mysql8.0", HEAD_8_0),
        ("mysql8.0", HEAD_8_0),
    ] {
        let case = format!("the cluster defaults of {family}");
        let (page, marker) = cluster_page(&router, &case, family, Some(PAGE)).await;
        let names: Vec<String> = page.iter().map(|row| row.name.clone()).collect();
        assert_eq!(
            names,
            head.iter().map(|name| (*name).to_string()).collect::<Vec<String>>(),
            "case {case:?}: expected the published head of this family's list, in its own \
             order, got {names:?}"
        );
        // The `Marker` names the LAST record the page served, so a caller resumes beyond it.
        assert_eq!(
            marker.as_deref(),
            Some(encode_marker(head[PAGE - 1]).as_str()),
            "case {case:?}: expected the token naming {:?}, got {marker:?}",
            head[PAGE - 1]
        );
    }
}

#[tokio::test]
async fn every_cluster_level_entry_is_sourced_where_its_value_comes_from() {
    let router = emulator();

    for family in ["aurora-mysql5.7", "aurora-mysql8.0", "mysql8.0"] {
        let case = format!("the cluster defaults of {family}");
        let (rows, _) = cluster_page(&router, &case, family, None).await;
        assert!(
            !rows.is_empty(),
            "case {case:?}: this family publishes cluster-level defaults"
        );
        let mut supplied = 0usize;
        let mut engine = 0usize;
        for row in &rows {
            let expected = cluster_source(&row.name);
            assert_eq!(
                row.source.as_deref(),
                Some(expected),
                "case {case:?}: expected {} sourced {expected:?}, got {row:?}",
                row.name
            );
            match expected {
                PARAMETER_SOURCE_SYSTEM => supplied += 1,
                _ => engine += 1,
            }
        }
        assert!(
            supplied > 0 && engine > 0,
            "case {case:?}: this family publishes entries of both sources, got {supplied} \
             service-supplied and {engine} engine-default rows"
        );
    }
}

/// A parameter published at BOTH levels carries ONE published record: the cluster-level
/// report of the server system variable every instance of the cluster shares answers the same
/// columns the per-instance report of the same family does.
#[tokio::test]
async fn a_parameter_published_at_both_levels_carries_one_published_record() {
    let router = emulator();

    // The server system variables the cluster level publishes because they apply to every
    // instance of the cluster at once, and which the engine's per-instance list carries the
    // same record for. (`binlog_format` is NOT one of them: the managed service pins a
    // format of its own on a DB parameter group, which is a different published record from
    // the cluster-level entry and is sourced accordingly.)
    for name in ["autocommit", "auto_increment_increment", "auto_increment_offset"] {
        for family in ["aurora-mysql5.7", "aurora-mysql8.0"] {
            let case = format!("{name} of {family}");
            let (cluster_rows, _) = cluster_page(&router, &case, family, None).await;
            let body = expect_ok(
                &case,
                call(
                    &router,
                    INSTANCE_DEFAULTS_ACTION,
                    &[
                        ("DBParameterGroupFamily", family),
                        ("MaxRecords", "100"),
                        ("Filters.Filter.1.Name", "parameter-name"),
                        ("Filters.Filter.1.Values.Value.1", name),
                    ],
                )
                .await,
            );
            let instance_rows = reported(&body);
            let cluster = row(&case, &cluster_rows, name);
            let instance = row(&case, &instance_rows, name);
            assert_eq!(
                (
                    cluster.value.as_deref(),
                    cluster.apply_type.as_deref(),
                    cluster.data_type.as_deref(),
                    cluster.allowed_values.as_deref(),
                    cluster.description.as_deref(),
                ),
                (
                    instance.value.as_deref(),
                    instance.apply_type.as_deref(),
                    instance.data_type.as_deref(),
                    instance.allowed_values.as_deref(),
                    instance.description.as_deref(),
                ),
                "case {case:?}: one parameter has one published record, got {cluster:?} at \
                 the cluster level and {instance:?} at the instance level"
            );
        }
    }
}

/// The row `name` out of `rows`.
fn row<'a>(case: &str, rows: &'a [Reported], name: &str) -> &'a Reported {
    rows.iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the published parameter {name} in {:?}",
                rows.iter().map(|row| row.name.clone()).collect::<Vec<String>>()
            )
        })
}
