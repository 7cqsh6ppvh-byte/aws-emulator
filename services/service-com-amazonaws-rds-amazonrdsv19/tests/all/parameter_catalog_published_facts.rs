// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the FACTS a published parameter entry carries: the text that describes
//! it, where its value comes from, the earliest engine version it applies from, and whether a
//! caller may modify it.
//!
//! Every call goes over the wire through `db_instances::emulator`, the one mounting helper this
//! test target has, as a real awsQuery form POST carrying the SigV4 credential scope the router
//! keys on, so every assertion reads the XML the emulator itself produced.
//!
//! The rule under test: every entry of a DB parameter group family's published list reports the
//! facts the managed service publishes for that entry —
//!
//! * `Description` "provides a description of the parameter": the published sentence as
//!   written, never a paraphrase composed here;
//! * `Source` is "the source of the parameter value": `system` for a value the managed service
//!   itself supplies (one read off the engine installation it owns, or one its own default
//!   parameter group pins) and `engine-default` for a value the engine's own build settles;
//! * `MinimumEngineVersion` is "the earliest engine version to which the parameter can apply":
//!   the release the service publishes the entry as applicable from, which for a parameter it
//!   exposed later than the engine introduced the variable is the LATER release;
//! * `IsModifiable` says whether a caller may modify it, which is false only for a parameter
//!   the service RESERVES — an entry the engine reads at startup is still modifiable, and
//!   `ApplyType` `static` is what reports that the change waits for the engine to come up
//!   again.
//!
//! The rows are LITERALS, written from the managed service's own published parameter list, so a
//! drift in this service's catalog fails this test instead of moving with it. They span what the
//! rule generalises over: both apply types, three data types, both published sources, an entry
//! with no version claim and two that carry one, and both reserved and modifiable entries —
//! including entries the issue that filed this suite did not cite. Each row is read through BOTH
//! readers of one catalog (the family's own engine-default report and the listing of a group of
//! that family) and across the families that share the vocabulary, since the facts belong to the
//! published list rather than to one caller's request.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    APPLY_METHOD_IMMEDIATE, APPLY_METHOD_PENDING_REBOOT, APPLY_TYPE_DYNAMIC, APPLY_TYPE_STATIC,
    PARAMETER_SOURCE_ENGINE_DEFAULT, PARAMETER_SOURCE_SYSTEM, PARAMETER_SOURCE_USER,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_error, expect_ok, optional_text, REGION};
use crate::db_parameters::{create_group, modify_in};
use crate::engine_default_parameters::{reported, Reported};

/// The error code Amazon RDS answers a parameter a caller may not set with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The error code it answers a method the parameter's apply type does not admit with.
const INVALID_PARAMETER_COMBINATION: &str = "InvalidParameterCombination";

/// The families that share the MySQL parameter vocabulary: two release lines of the engine
/// itself, the Aurora MySQL engine that runs the same vocabulary and the MariaDB engine that
/// runs it under its own release numbering. One published list, so each of them reports the
/// same facts for the entries below.
const MYSQL_FAMILIES: [&str; 4] = ["mysql5.7", "mysql8.0", "aurora-mysql8.0", "mariadb10.11"];

/// One row of the fact table: the case, the parameter, its apply type, the published
/// `Description`, the `Source` its value comes from, the `MinimumEngineVersion` it reports
/// (`None` where it applies to every release this service serves) and whether a caller may
/// modify it.
struct Fact {
    case: &'static str,
    name: &'static str,
    apply_type: &'static str,
    description: &'static str,
    source: &'static str,
    minimum_engine_version: Option<&'static str>,
    modifiable: bool,
}

const FACTS: &[Fact] = &[
    Fact {
        case: "an entry whose value the engine's own build settles",
        name: "binlog_checksum",
        apply_type: APPLY_TYPE_DYNAMIC,
        description: "When enabled, this variable causes the master to write a checksum for \
                      each event in the binary log.",
        source: PARAMETER_SOURCE_ENGINE_DEFAULT,
        minimum_engine_version: None,
        modifiable: true,
    },
    Fact {
        case: "another engine-settled entry of the same vocabulary",
        name: "binlog_error_action",
        apply_type: APPLY_TYPE_DYNAMIC,
        description: "Controls what happens when the server cannot write to the binary log.",
        source: PARAMETER_SOURCE_ENGINE_DEFAULT,
        minimum_engine_version: None,
        modifiable: true,
    },
    Fact {
        case: "an entry whose value the service's own defaults pin",
        name: "binlog_format",
        apply_type: APPLY_TYPE_DYNAMIC,
        // Published without a closing period, as the list writes it.
        description: "Row-based, Statement-based or Mixed replication",
        source: PARAMETER_SOURCE_SYSTEM,
        minimum_engine_version: None,
        modifiable: true,
    },
    Fact {
        case: "a service-supplied size, which the issue did not cite",
        name: "binlog_cache_size",
        apply_type: APPLY_TYPE_DYNAMIC,
        description: "The size of the cache to hold the SQL statements for the binary log \
                      during a transaction.",
        source: PARAMETER_SOURCE_SYSTEM,
        minimum_engine_version: None,
        modifiable: true,
    },
    Fact {
        case: "an entry that names the release it applies from",
        name: "binlog_group_commit_sync_no_delay_count",
        apply_type: APPLY_TYPE_DYNAMIC,
        description: "The maximum number of transactions to wait for before aborting the \
                      current delay as specified by binlog-group-commit-sync-delay.",
        source: PARAMETER_SOURCE_ENGINE_DEFAULT,
        minimum_engine_version: Some("5.7.5"),
        modifiable: true,
    },
    Fact {
        case: "a static entry the service exposed later than the engine introduced it",
        name: "binlog_gtid_simple_recovery",
        apply_type: APPLY_TYPE_STATIC,
        description: "Controls how binary logs are iterated during GTID recovery",
        source: PARAMETER_SOURCE_ENGINE_DEFAULT,
        // Later than the engine's own introduction of the variable (5.7.6): the release the
        // service publishes it as applicable from is the one reported.
        minimum_engine_version: Some("5.7.23"),
        // Static, and still modifiable: the change waits for the reboot the apply type asks
        // for rather than being refused.
        modifiable: true,
    },
    Fact {
        case: "a reserved entry whose value the service reads off its own installation",
        name: "basedir",
        apply_type: APPLY_TYPE_STATIC,
        description: "The MySQL installation base directory.",
        source: PARAMETER_SOURCE_SYSTEM,
        minimum_engine_version: None,
        modifiable: false,
    },
    Fact {
        case: "a reserved entry the issue did not cite",
        name: "allow-suspicious-udfs",
        apply_type: APPLY_TYPE_STATIC,
        description: "Controls whether user-defined functions that have only an xxx symbol \
                      for the main function can be loaded",
        source: PARAMETER_SOURCE_ENGINE_DEFAULT,
        minimum_engine_version: None,
        modifiable: false,
    },
];

/// The cluster-level list, which names no value the managed service supplies: the entry below
/// is published at both levels, and only the DB-parameter list reports it under `system`.
const CLUSTER_FAMILY: &str = "aurora-mysql8.0";

/// Every `<Parameter>` the report `action` carries for the resource named by `key`, paginated
/// to the end.
async fn every_row(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    key: (&str, &str),
) -> Vec<Reported> {
    let mut found: Vec<Reported> = Vec::new();
    let mut marker: Option<String> = None;
    // The longest list this service publishes is well inside eight pages of 100; the loop is
    // bounded so a marker that never clears cannot hang the test.
    for _ in 0..8 {
        let mut params: Vec<(String, String)> = vec![
            (key.0.to_string(), key.1.to_string()),
            ("MaxRecords".to_string(), "100".to_string()),
        ];
        if let Some(marker) = &marker {
            params.push(("Marker".to_string(), marker.clone()));
        }
        let body = expect_ok(case, call(router, action, &params).await);
        found.extend(reported(&body));
        marker = optional_text(&body, "Marker");
        if marker.is_none() {
            return found;
        }
    }
    panic!("case {case:?}: paging did not terminate after {} rows", found.len());
}

/// The row named `name`, or a panic naming what was reported instead.
fn row<'a>(case: &str, rows: &'a [Reported], name: &str) -> &'a Reported {
    rows.iter().find(|row| row.name == name).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected {name} among the reported parameters, got {:?}",
            rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>()
        )
    })
}

/// The facts a row reports, in the order the table above declares them.
fn facts(found: &Reported) -> (Option<&str>, Option<&str>, Option<&str>, Option<&str>) {
    (
        found.apply_type.as_deref(),
        found.description.as_deref(),
        found.source.as_deref(),
        found.is_modifiable.as_deref(),
    )
}

/// Every named entry reports the published facts of its family, at the family level and in the
/// listing of a group of that family alike.
#[tokio::test]
async fn each_published_entry_reports_the_facts_its_family_publishes() {
    let router = emulator();

    for (index, family) in MYSQL_FAMILIES.into_iter().enumerate() {
        let family_case = format!("family {family}");
        let group = create_group(
            &router,
            &family_case,
            &format!("emu-catalog-facts-{index}"),
            family,
        )
        .await;
        let defaults = every_row(
            &router,
            &family_case,
            "DescribeEngineDefaultParameters",
            ("DBParameterGroupFamily", family),
        )
        .await;
        let listed = every_row(
            &router,
            &family_case,
            "DescribeDBParameters",
            ("DBParameterGroupName", &group),
        )
        .await;

        for fact in FACTS {
            let case = format!("{family}: {} ({})", fact.case, fact.name);
            for (level, rows) in [
                ("the family's own engine-default report", &defaults),
                ("the listing of a group of that family", &listed),
            ] {
                let found = row(&case, rows, fact.name);
                assert_eq!(
                    facts(found),
                    (
                        Some(fact.apply_type),
                        Some(fact.description),
                        Some(fact.source),
                        Some(if fact.modifiable { "true" } else { "false" }),
                    ),
                    "case {case:?}: {level} must report the facts the published list carries, \
                     got {found:?}"
                );
                assert_eq!(
                    found.minimum_engine_version.as_deref(),
                    fact.minimum_engine_version,
                    "case {case:?}: {level} must report MinimumEngineVersion {:?}, got {:?}",
                    fact.minimum_engine_version,
                    found.minimum_engine_version
                );
            }
        }
    }
}

/// `IsModifiable` is backed by what a write to the parameter DOES: an entry the service does
/// not reserve is set and read back as the caller's own value — a static one under the reboot
/// its apply type asks for, and refused only for the method that apply type does not admit —
/// while a reserved entry is refused whatever method it is asked for.
#[tokio::test]
async fn a_modifiable_entry_can_be_set_and_a_reserved_one_cannot() {
    let router = emulator();
    let family = "mysql5.7";
    let group = create_group(&router, "backing IsModifiable", "emu-catalog-write", family).await;

    for fact in FACTS {
        let case = format!("{family}: {} ({})", fact.case, fact.name);
        // A value inside every published domain of the entries above: each is a boolean, a
        // string value of its own enumeration or an integer, so the row names what to write.
        let value = match fact.name {
            "binlog_checksum" => "NONE",
            "binlog_error_action" => "IGNORE_ERROR",
            "binlog_format" => "ROW",
            "binlog_cache_size" => "65536",
            "binlog_group_commit_sync_no_delay_count" => "16",
            "binlog_gtid_simple_recovery" => "0",
            "basedir" => "/tmp/mysql",
            "allow-suspicious-udfs" => "1",
            other => panic!("case {case:?}: the table must name a value to write for {other}"),
        };
        // A static parameter takes only the reboot method ("changes to static parameters
        // require a reboot ... before the change can take effect"), a dynamic one either.
        let method = if fact.apply_type == APPLY_TYPE_STATIC {
            APPLY_METHOD_PENDING_REBOOT
        } else {
            APPLY_METHOD_IMMEDIATE
        };
        let answered = modify_in(&router, REGION, &group, &[(fact.name, value, Some(method))]).await;

        if !fact.modifiable {
            let refused = expect_error(&case, answered, 400, INVALID_PARAMETER_VALUE);
            assert!(
                refused.contains(fact.name),
                "case {case:?}: the refusal names the parameter it is about, got {refused}"
            );
            continue;
        }

        expect_ok(&case, answered);
        let stored = every_row(
            &router,
            &case,
            "DescribeDBParameters",
            ("DBParameterGroupName", &group),
        )
        .await;
        let found = row(&case, &stored, fact.name);
        assert_eq!(
            (found.value.as_deref(), found.source.as_deref()),
            (Some(value), Some(PARAMETER_SOURCE_USER)),
            "case {case:?}: a value the caller set is read back as the caller's, got {found:?}"
        );

        // The apply type decides the METHOD, not whether the parameter may be set at all: a
        // static entry is refused the immediate method and a dynamic one takes both.
        let both_methods = modify_in(
            &router,
            REGION,
            &group,
            &[(fact.name, value, Some(APPLY_METHOD_IMMEDIATE))],
        )
        .await;
        if fact.apply_type == APPLY_TYPE_STATIC {
            expect_error(&case, both_methods, 400, INVALID_PARAMETER_COMBINATION);
        } else {
            expect_ok(&case, both_methods);
        }
    }
}

/// The CLUSTER-parameter list of the same vocabulary answers its OWN level's source for an
/// entry published at both: the engine's own default here, however the DB-parameter list of a
/// family sources it (the cluster-level entries the managed service supplies the value of are
/// its write-forwarding pair, asserted in `crate::static_catalog_member_presence`).
#[tokio::test]
async fn the_cluster_parameter_list_reports_the_engines_own_source() {
    let router = emulator();
    let case = format!("the cluster list of {CLUSTER_FAMILY}");
    let cluster_rows = every_row(
        &router,
        &case,
        "DescribeEngineDefaultClusterParameters",
        ("DBParameterGroupFamily", CLUSTER_FAMILY),
    )
    .await;
    let shared = row(&case, &cluster_rows, "binlog_format");
    assert_eq!(
        shared.source.as_deref(),
        Some(PARAMETER_SOURCE_ENGINE_DEFAULT),
        "case {case:?}: a cluster-level entry carries the engine's own source, got {shared:?}"
    );

    // And the same name in the DB-parameter list of a family of that vocabulary is the one the
    // service supplies, so the two levels are told apart rather than sharing one answer.
    let family_rows = every_row(
        &router,
        &case,
        "DescribeEngineDefaultParameters",
        ("DBParameterGroupFamily", CLUSTER_FAMILY),
    )
    .await;
    let instance_level = row(&case, &family_rows, "binlog_format");
    assert_eq!(
        instance_level.source.as_deref(),
        Some(PARAMETER_SOURCE_SYSTEM),
        "case {case:?}: the DB-parameter list reports the value the service supplies, got \
         {instance_level:?}"
    );
}
