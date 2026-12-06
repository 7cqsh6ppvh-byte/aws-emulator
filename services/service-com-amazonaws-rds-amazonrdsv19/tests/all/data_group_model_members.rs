// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the members the data-group and DB-cluster-group slice of this
//! service's model declares on resources this service already serves.
//!
//! The rules under test:
//!
//! * whether a DB cluster can be a member of a DB CLUSTER GROUP is a fact about its ENGINE —
//!   a DB cluster group takes one engine for every member cluster, out of the two
//!   `CreateDBClusterGroup$Engine` admits (`aurora-mysql`, `aurora-postgresql`) — so
//!   `DBEngineVersion$SupportsDBClusterGroup` is reported true for every version of an Aurora
//!   engine and false for every other engine this front door serves, while an ORDERABLE
//!   OPTION, which reports a capability only where the engine publishes the facility it names,
//!   carries `OrderableDBInstanceOption$SupportsDBClusterGroup` true on an Aurora option and
//!   carries no such member at all on an option of an engine whose clusters no DB cluster
//!   group admits;
//! * whether a cluster can hold a DATA GROUP is a fact about its engine VERSION, which is
//!   where the model states it (`UpgradeTarget$SupportsDataGroups` is "whether the target
//!   engine VERSION supports data groups"), and no version this catalogue publishes offers
//!   the capability yet — the recorded wire answers an Aurora PostgreSQL version 'false' for
//!   it — so `DBEngineVersion$SupportsDataGroups` and `UpgradeTarget$SupportsDataGroups` are
//!   reported false on every version and every upgrade target of every engine, Aurora
//!   included, and never left out;
//! * `CustomDataGroupPresent` says whether a resource "contains data groups that you
//!   created", so a DB cluster that holds none, a snapshot of it and its automated backup
//!   each report that they contain none;
//! * `DataRules` is stored request data of a zero-ETL integration: the create persists the
//!   JSON string it carried, every report of the integration reads it back, a modification
//!   carrying new rules replaces it (and is a modification in its own right), and an
//!   integration created without rules reports none;
//! * an integration's `IntegrationCreateTime` and `CreateTime` are both "the time when the
//!   integration was created", so both report the one instant, and the members for an error
//!   an integration has not had (`ErrorMessage`) and for statistics no target of this
//!   service publishes (`Statistics`) are reported by nothing;
//! * a member whose resource this service holds none of is refused rather than ignored:
//!   `ModifyDBCluster$DBClusterGroupUpgradeWave` can be set "only for a DB cluster that
//!   belongs to a DB cluster group" and is held to its published range (1 to 10) first, and
//!   a restore's `DataGroupRestoreConfigurations` names "the data group in the source DB
//!   cluster snapshot or automated backup", which a source holding no data group has none of;
//! * the event `SourceType` values the model declares are the ones a read may narrow by and
//!   a subscription may name, the new ones included, and nothing outside that set is.
//!
//! Each rule is asserted over a TABLE spanning what it generalises over: the engines of
//! both Aurora editions, of two engines whose instance owns its storage and of each sibling
//! control plane this front door serves; every version and every upgrade target the
//! catalogue publishes for them rather than one row; an integration created with data rules
//! and one created without; and each published bound of the upgrade wave plus one value past
//! it on either side.
//!
//! Every call goes over the wire as a real awsQuery form POST through the router the
//! production emulator mounts, so every assertion reads the XML the emulator itself
//! produced. Nothing waits for a fixed span: each stage is reached by polling a REPORTING
//! call through the poll loop this test target shares.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_cluster_snapshot_envelope_members::cluster_once_available;
use crate::db_instances::{
    call, emulator, expect_error, expect_ok, optional_text, subtrees, text, REGION,
};
use crate::lifecycle_poll_loops::poll_until;

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// An Amazon Redshift namespace ARN, the kind of target `CreateIntegration$TargetArn` takes.
const REDSHIFT_TARGET_ARN: &str =
    "arn:aws:redshift-serverless:us-west-2:000000000000:namespace/zero-etl";

/// The Query API error code a value outside a member's own domain earns.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The Query API error code a request whose members cannot stand as given earns.
const INVALID_PARAMETER_COMBINATION: &str = "InvalidParameterCombination";

/// One engine of the capability table: whether a DB cluster of it joins DB cluster groups.
struct EngineCase {
    case: &'static str,
    engine: &'static str,
    /// What `SupportsDBClusterGroup` must report for it.
    holds_data_groups: bool,
}

/// The class the capability rule generalises over: both Aurora editions, two engines whose
/// DB INSTANCE owns its storage, and one engine of each sibling control plane this front
/// door serves.
const ENGINE_CASES: &[EngineCase] = &[
    EngineCase {
        case: "Aurora MySQL-Compatible Edition",
        engine: "aurora-mysql",
        holds_data_groups: true,
    },
    EngineCase {
        case: "Aurora PostgreSQL-Compatible Edition",
        engine: "aurora-postgresql",
        holds_data_groups: true,
    },
    EngineCase {
        case: "RDS for MySQL",
        engine: "mysql",
        holds_data_groups: false,
    },
    EngineCase {
        case: "RDS for PostgreSQL",
        engine: "postgres",
        holds_data_groups: false,
    },
    EngineCase {
        case: "RDS for Oracle",
        engine: "oracle-se2",
        holds_data_groups: false,
    },
    EngineCase {
        case: "the document engine of a sibling control plane",
        engine: "docdb",
        holds_data_groups: false,
    },
    EngineCase {
        case: "the graph engine of a sibling control plane",
        engine: "neptune",
        holds_data_groups: false,
    },
];

/// Assert one boolean member of `envelope` reports `expected`.
fn assert_flag(case: &str, envelope: &str, member: &str, expected: bool) {
    let reported = optional_text(envelope, member);
    assert_eq!(
        reported.as_deref(),
        Some(if expected { "true" } else { "false" }),
        "case {case:?}: expected {member} {expected}, got {reported:?} in {envelope}"
    );
}

#[tokio::test]
async fn every_engine_version_reports_the_data_group_capabilities_of_its_engine() {
    let router = emulator();

    for row in ENGINE_CASES {
        let body = expect_ok(
            row.case,
            call(
                &router,
                "DescribeDBEngineVersions",
                &[
                    ("Engine", row.engine),
                    ("IncludeAll", "true"),
                    ("MaxRecords", "100"),
                ],
            )
            .await,
        );
        let entries = subtrees(&body, "DBEngineVersion");
        assert!(
            !entries.is_empty(),
            "case {:?}: this service publishes versions for {}, got none in {body}",
            row.case,
            row.engine
        );
        let mut targets_seen = 0usize;
        for entry in &entries {
            let case = format!("{} {}", row.case, text(entry, "EngineVersion"));
            // The DATA GROUP capability is the VERSION's, and no version this catalogue
            // publishes offers it — so it is reported, and reported false, on every version
            // of every engine. The DB CLUSTER GROUP capability beside it is the ENGINE's.
            assert_flag(&case, entry, "SupportsDataGroups", false);
            assert_flag(&case, entry, "SupportsDBClusterGroup", row.holds_data_groups);
            // Every upgrade target reports the capability of the version it would leave the
            // caller running, which is a version of this same engine.
            for target in subtrees(entry, "UpgradeTarget") {
                targets_seen += 1;
                let case = format!("{case} upgrading to {}", text(&target, "EngineVersion"));
                assert_flag(&case, &target, "SupportsDataGroups", false);
            }
        }
        assert!(
            targets_seen > 0 || entries.len() == 1,
            "case {:?}: an engine with several published versions has upgrade paths to \
             read, got none in {body}",
            row.case
        );
    }
}

#[tokio::test]
async fn every_orderable_option_reports_the_db_cluster_group_capability_of_its_engine() {
    let router = emulator();

    for row in ENGINE_CASES {
        let body = expect_ok(
            row.case,
            call(
                &router,
                "DescribeOrderableDBInstanceOptions",
                &[("Engine", row.engine), ("MaxRecords", "100")],
            )
            .await,
        );
        let options = subtrees(&body, "OrderableDBInstanceOption");
        assert!(
            !options.is_empty(),
            "case {:?}: this service offers options for {}, got none in {body}",
            row.case,
            row.engine
        );
        for option in &options {
            let case = format!(
                "{} on {} {}",
                row.case,
                text(option, "DBInstanceClass"),
                text(option, "StorageType")
            );
            // The capability is reported where the engine admits a DB cluster group, and the
            // member is ABSENT where it admits none: an option reports a capability of a
            // facility that engine's own control plane publishes, not `false` about one it
            // has no form of.
            let expected = row.holds_data_groups.then_some("true");
            let reported = optional_text(option, "SupportsDBClusterGroup");
            assert_eq!(
                reported.as_deref(),
                expected,
                "case {case:?}: expected SupportsDBClusterGroup {expected:?}, got \
                 {reported:?} in {option}"
            );
        }
    }
}

/// One row of the integration table: the data rules the create carries, and the ones a
/// later modification replaces them with.
struct IntegrationCase {
    case: &'static str,
    name: &'static str,
    /// `DataRules` the create carries, or `None` for a create that names none.
    created_with: Option<&'static str>,
    /// `DataRules` the modification carries.
    modified_to: &'static str,
}

/// The class the data-rules rule generalises over: an integration created WITH rules and one
/// created without, each then given new rules by a modification that names no other member.
const INTEGRATION_CASES: &[IntegrationCase] = &[
    IntegrationCase {
        case: "an integration created with data rules",
        name: "dg-rules-created",
        created_with: Some(r#"{"rules":[{"include":"sales.public.*"}]}"#),
        modified_to: r#"{"rules":[{"include":"sales.public.orders"}]}"#,
    },
    IntegrationCase {
        case: "an integration created without data rules",
        name: "dg-rules-absent",
        created_with: None,
        modified_to: r#"{"rules":[{"exclude":"staging.*.*"}]}"#,
    },
];

/// `DescribeIntegrations` naming one integration.
async fn describe_integration(router: &MultiServiceRouter, identifier: &str) -> (u16, String) {
    call(
        router,
        "DescribeIntegrations",
        &[("IntegrationIdentifier", identifier)],
    )
    .await
}

/// Poll `DescribeIntegrations` until the integration reports `active`, answering the body.
async fn integration_once_active(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> String {
    let (body, _polls) = poll_until(
        case,
        &format!("integration {identifier} reporting active"),
        || describe_integration(router, identifier),
        |http, body| http == 200 && optional_text(body, "Status").as_deref() == Some("active"),
    )
    .await;
    body
}

/// Assert the members an integration of this service reports about its data rules and the
/// time of its creation, whichever response carries it.
fn assert_integration_members(case: &str, envelope: &str, data_rules: Option<&str>) {
    let reported = optional_text(envelope, "DataRules");
    assert_eq!(
        reported.as_deref(),
        data_rules,
        "case {case:?}: expected DataRules {data_rules:?}, got {reported:?} in {envelope}"
    );
    // Both members are "the time when the integration was created", so one instant answers
    // both: a client reading either reads the same creation time.
    let created = text(envelope, "CreateTime");
    let integration_created = optional_text(envelope, "IntegrationCreateTime");
    assert_eq!(
        integration_created.as_deref(),
        Some(created.as_str()),
        "case {case:?}: expected IntegrationCreateTime to be the creation time {created:?}, \
         got {integration_created:?} in {envelope}"
    );
    let error_message = optional_text(envelope, "ErrorMessage");
    assert_eq!(
        error_message, None,
        "case {case:?}: no error occurred for this integration, so nothing may report one, \
         got {error_message:?} in {envelope}"
    );
    let statistics = subtrees(envelope, "Statistics");
    assert!(
        statistics.is_empty(),
        "case {case:?}: replication statistics are reported only for an Amazon S3 Tables \
         target, so nothing may report them, got {statistics:?} in {envelope}"
    );
}

#[tokio::test]
async fn an_integration_carries_the_data_rules_it_was_created_or_modified_with() {
    let router = emulator();

    // One source DB cluster for every row: `SourceArn` is "the ARN of the database to use as
    // the source for replication", and a cluster that is up can be the source of several.
    let source = "dg-rules-source";
    expect_ok(
        source,
        call(
            &router,
            "CreateDBCluster",
            &[("DBClusterIdentifier", source), ("Engine", "aurora-mysql")],
        )
        .await,
    );
    cluster_once_available(&router, source, source).await;
    let source_arn = format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster:{source}");

    for row in INTEGRATION_CASES {
        let mut params: Vec<(&str, &str)> = vec![
            ("IntegrationName", row.name),
            ("SourceArn", source_arn.as_str()),
            ("TargetArn", REDSHIFT_TARGET_ARN),
        ];
        if let Some(rules) = row.created_with {
            params.push(("DataRules", rules));
        }
        let created = expect_ok(row.case, call(&router, "CreateIntegration", &params).await);
        assert_integration_members(
            &format!("{} (create)", row.case),
            &created,
            row.created_with,
        );

        // The create's answer and the report of the same integration cannot disagree: the
        // rules the create persisted are what the next read carries.
        let reported = integration_once_active(&router, row.case, row.name).await;
        assert_integration_members(
            &format!("{} (describe)", row.case),
            &reported,
            row.created_with,
        );

        // New data rules are a modification in their own right — the request names no other
        // member — and they replace what the record held.
        let modified = expect_ok(
            row.case,
            call(
                &router,
                "ModifyIntegration",
                &[
                    ("IntegrationIdentifier", row.name),
                    ("DataRules", row.modified_to),
                ],
            )
            .await,
        );
        assert_integration_members(
            &format!("{} (modify)", row.case),
            &modified,
            Some(row.modified_to),
        );
        let settled = integration_once_active(&router, row.case, row.name).await;
        assert_integration_members(
            &format!("{} (describe after the modification)", row.case),
            &settled,
            Some(row.modified_to),
        );
    }
}

#[tokio::test]
async fn a_cluster_its_snapshot_and_its_automated_backup_hold_no_data_group() {
    let router = emulator();

    let cluster = "dg-present-cluster";
    let case = "an aurora-postgresql cluster that holds no data group";
    let created = expect_ok(
        case,
        call(
            &router,
            "CreateDBCluster",
            &[
                ("DBClusterIdentifier", cluster),
                ("Engine", "aurora-postgresql"),
            ],
        )
        .await,
    );
    assert_flag(
        &format!("{case} (create)"),
        &created,
        "CustomDataGroupPresent",
        false,
    );
    let ready = cluster_once_available(&router, case, cluster).await;
    assert_flag(
        &format!("{case} (describe)"),
        &ready,
        "CustomDataGroupPresent",
        false,
    );

    // A snapshot of that cluster contains what the cluster holds, so it contains no data
    // group either.
    let snapshot = "dg-present-snapshot";
    let taken = expect_ok(
        case,
        call(
            &router,
            "CreateDBClusterSnapshot",
            &[
                ("DBClusterIdentifier", cluster),
                ("DBClusterSnapshotIdentifier", snapshot),
            ],
        )
        .await,
    );
    assert_flag(
        "the snapshot (create)",
        &taken,
        "CustomDataGroupPresent",
        false,
    );
    let describe_snapshot = [("DBClusterSnapshotIdentifier", snapshot)];
    let (snapshot_body, _polls) = poll_until(
        case,
        &format!("snapshot {snapshot} reporting available"),
        || call(&router, "DescribeDBClusterSnapshots", &describe_snapshot),
        |http, body| http == 200 && optional_text(body, "Status").as_deref() == Some("available"),
    )
    .await;
    assert_flag(
        "the snapshot (describe)",
        &snapshot_body,
        "CustomDataGroupPresent",
        false,
    );

    // And so does the automated backup of the same cluster.
    let backups = expect_ok(
        case,
        call(
            &router,
            "DescribeDBClusterAutomatedBackups",
            &[("DBClusterIdentifier", cluster)],
        )
        .await,
    );
    let reported = subtrees(&backups, "DBClusterAutomatedBackup");
    assert_eq!(
        reported.len(),
        1,
        "case {case:?}: the cluster retains one automated backup, got {backups}"
    );
    assert_flag(
        "the automated backup",
        &reported[0],
        "CustomDataGroupPresent",
        false,
    );
}

#[tokio::test]
async fn the_members_of_a_resource_this_service_holds_none_of_are_refused() {
    let router = emulator();

    let cluster = "dg-refusal-cluster";
    let case = "a cluster that belongs to no DB cluster group";
    expect_ok(
        case,
        call(
            &router,
            "CreateDBCluster",
            &[
                ("DBClusterIdentifier", cluster),
                ("Engine", "aurora-postgresql"),
            ],
        )
        .await,
    );
    let ready = cluster_once_available(&router, case, cluster).await;
    let maintenance_window = text(&ready, "PreferredMaintenanceWindow");

    // `DBClusterGroupUpgradeWave`: "must be a value from 1 to 10", and settable "only for a
    // DB cluster that belongs to a DB cluster group". Each published bound, one value past
    // it on either side, and one value inside the range: the range decides first, and a
    // value inside it is still refused, because this cluster is a member of no group.
    let rows: [(&str, &str, &str); 5] = [
        ("one below the published floor", "0", INVALID_PARAMETER_VALUE),
        ("one above the published ceiling", "11", INVALID_PARAMETER_VALUE),
        ("the published floor", "1", INVALID_PARAMETER_COMBINATION),
        ("the published ceiling", "10", INVALID_PARAMETER_COMBINATION),
        ("a wave inside the range", "4", INVALID_PARAMETER_COMBINATION),
    ];
    for (row, wave, code) in rows {
        expect_error(
            row,
            call(
                &router,
                "ModifyDBCluster",
                &[
                    ("DBClusterIdentifier", cluster),
                    ("DBClusterGroupUpgradeWave", wave),
                ],
            )
            .await,
            400,
            code,
        );
    }

    // `DataGroupRestoreConfigurations` names "the data group in the source DB cluster
    // snapshot or automated backup": a restore of a source that contains none names a data
    // group that is not there, under either spelling the Query API takes for a list member.
    let snapshot = "dg-refusal-snapshot";
    expect_ok(
        case,
        call(
            &router,
            "CreateDBClusterSnapshot",
            &[
                ("DBClusterIdentifier", cluster),
                ("DBClusterSnapshotIdentifier", snapshot),
            ],
        )
        .await,
    );
    // A `DataGroupIdentifier` of the form the member's own pattern requires, so the value is
    // refused for the data group it names rather than for its shape.
    let data_group = "dg-1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
    // The snapshot has to be one a restore can read at all: a snapshot still being taken is
    // refused for its own state, whatever else the request carries.
    let describe_snapshot = [("DBClusterSnapshotIdentifier", snapshot)];
    poll_until(
        case,
        &format!("snapshot {snapshot} reporting available"),
        || call(&router, "DescribeDBClusterSnapshots", &describe_snapshot),
        |http, body| http == 200 && optional_text(body, "Status").as_deref() == Some("available"),
    )
    .await;
    for spelling in [
        "DataGroupRestoreConfigurations.DataGroupRestoreConfiguration.1.DataGroupIdentifier",
        "DataGroupRestoreConfigurations.member.1.DataGroupIdentifier",
    ] {
        expect_error(
            spelling,
            call(
                &router,
                "RestoreDBClusterFromSnapshot",
                &[
                    ("DBClusterIdentifier", "dg-refusal-restored"),
                    ("SnapshotIdentifier", snapshot),
                    ("Engine", "aurora-postgresql"),
                    (spelling, data_group),
                ],
            )
            .await,
            400,
            INVALID_PARAMETER_VALUE,
        );
    }

    // Nothing was written by any of those refusals: the cluster still carries what its
    // create gave it, and the restore created no cluster.
    let unchanged = cluster_once_available(&router, case, cluster).await;
    assert_eq!(
        text(&unchanged, "PreferredMaintenanceWindow"),
        maintenance_window,
        "case {case:?}: the refusals changed nothing, got {unchanged}"
    );
    expect_error(
        "the cluster the refused restore would have created",
        call(
            &router,
            "DescribeDBClusters",
            &[("DBClusterIdentifier", "dg-refusal-restored")],
        )
        .await,
        404,
        "DBClusterNotFoundFault",
    );
}

#[tokio::test]
async fn the_event_source_types_the_model_declares_are_read_but_not_all_subscribed() {
    let router = emulator();

    // The values the model's `SourceType` enum declares for the resources this slice added,
    // beside one it declared before, and a value it declares none of. The enum types a
    // `DescribeEvents` READ, so every one of them narrows that read; a SUBSCRIPTION takes
    // only the source types `CreateEventSubscriptionMessage$SourceType` names, which the
    // enum-only ones are not among, so a subscription on one of those is refused.
    let topic = format!("arn:aws:sns:{REGION}:{ACCOUNT}:dg-events");
    let declared = [
        ("db-cluster-group", false),
        ("db-cluster-group-snapshot", false),
        ("data-group", false),
        ("integration-s3tables", false),
        ("db-cluster", true),
    ];
    for (index, (source_type, subscribable)) in declared.iter().enumerate() {
        expect_ok(
            source_type,
            call(&router, "DescribeEvents", &[("SourceType", source_type)]).await,
        );
        let name = format!("dg-source-type-{index}");
        let answer = call(
            &router,
            "CreateEventSubscription",
            &[
                ("SubscriptionName", name.as_str()),
                ("SnsTopicArn", topic.as_str()),
                ("SourceType", source_type),
            ],
        )
        .await;
        if *subscribable {
            let created = expect_ok(source_type, answer);
            assert_eq!(
                text(&created, "SourceType"),
                *source_type,
                "case {source_type:?}: expected the subscription to carry the source type it \
                 was created with, got {created}"
            );
        } else {
            expect_error(
                &format!("a source type only a read may narrow by ({source_type})"),
                answer,
                400,
                INVALID_PARAMETER_VALUE,
            );
        }
    }

    let outside = "data-widget";
    expect_error(
        "a source type the model declares none of (read)",
        call(&router, "DescribeEvents", &[("SourceType", outside)]).await,
        400,
        INVALID_PARAMETER_VALUE,
    );
    expect_error(
        "a source type the model declares none of (subscribe)",
        call(
            &router,
            "CreateEventSubscription",
            &[
                ("SubscriptionName", "dg-source-type-outside"),
                ("SnsTopicArn", topic.as_str()),
                ("SourceType", outside),
            ],
        )
        .await,
        400,
        INVALID_PARAMETER_VALUE,
    );
}
