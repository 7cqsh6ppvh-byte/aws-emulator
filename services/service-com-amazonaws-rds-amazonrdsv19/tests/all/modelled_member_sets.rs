// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the MEMBER SET each resource envelope of this service carries.
//!
//! The rule under test: a response names the members the service's Smithy model declares
//! for the shape it answers with — every declared member of the resource is reported, and a
//! name that is neither declared by the model nor published by the front door itself is
//! reported by nothing.
//!
//! The second half of that sentence is the one qualification. Three of the shapes below are
//! records of this door's published CATALOGS rather than projections of a stored resource,
//! and the recorded wire of a catalog read carries, on every record, elements no model of
//! this door declares a member for (`service_common::rds_front_door_catalog_elements`,
//! pinned by `front_door_catalog_elements.rs` and `front_door_capability_elements.rs`).
//! Those names are therefore asserted in BOTH directions here: present on a record the door
//! publishes them on, and absent on a record it does not — the two binary-log elements on an
//! engine whose storage a CLUSTER manages and on no other, and the upgrade-target elements on
//! a record of an engine whose own control plane publishes the line a release belongs to.
//! A name no projection publishes at all stays absent everywhere.
//!
//! The DB CLUSTER, DB CLUSTER SNAPSHOT and DB INSTANCE records are the projections of a stored
//! resource the door publishes such an element on: the Data API HTTP endpoint flag on an
//! instance, which no model of the door declares on the instance shape and the recorded wire
//! renders on every instance envelope; on a cluster the analytics flag the recorded wire
//! renders on every cluster envelope beside the activity-stream state it renders on the record
//! a cluster READ reports and on no other answer; and on a snapshot the full size of the data
//! it holds. Each is asserted here in both directions; what the instance's flag reports is
//! pinned by `db_instance_data_api_endpoint_element.rs` and what the cluster's and the
//! snapshot's report by `front_door_resource_record_elements.rs`.
//!
//! The table spans what that rule generalises over: the six shapes whose declared member
//! set this service projects from its own state or from its reference catalogue
//! (`DBEngineVersion` and the `UpgradeTarget` nested in it, `OrderableDBInstanceOption`,
//! `DBCluster`, `DBInstance` and `DBClusterSnapshot`), across engines whose DB INSTANCE
//! owns its storage and engines whose CLUSTER manages it, and — for the engine-version and
//! orderable-option catalogues — over every entry the report answers rather than one row.
//!
//! Every call goes over the wire through the router the production emulator mounts
//! (`crate::db_instances::emulator`), as a real awsQuery form POST, so every assertion
//! reads the XML the emulator itself produced.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_cluster_snapshot_envelope_members::cluster_once_available;
use crate::db_clusters::the_cluster;
use crate::db_instances::{call, emulator, expect_ok, subtrees, text, texts};

/// One shape's member set, as the table reads it off an envelope.
struct MemberSet {
    /// Why this row is in the table.
    case: &'static str,
    /// Members the shape DECLARES, so the envelope must name each of them.
    declared: &'static [&'static str],
    /// Names neither the model declares nor the front door publishes on this shape, so the
    /// envelope must name none of them.
    undeclared: &'static [&'static str],
}

/// The engine whose own control plane publishes the capability catalog the front-door
/// elements below are read from, as its `Engine` member spells it.
const DOCUMENT_ENGINE: &str = "docdb";

/// The other engine of a sibling control plane this door serves, whose published version IS
/// the line a release belongs to plus the release within it.
const GRAPH_ENGINE: &str = "neptune";

/// The engines of this door whose storage a CLUSTER manages, which is where the two
/// binary-log elements are published: both Aurora editions, and the graph engine of a sibling
/// control plane, whose instances are members of a cluster that owns their storage.
const CLUSTER_ENGINES: [&str; 3] = ["aurora-mysql", "aurora-postgresql", "neptune"];

/// The elements the FRONT DOOR publishes on an engine-version record of EVERY engine it
/// serves though `DBEngineVersion` declares no member for them; see this module's header.
const FRONT_DOOR_VERSION_ELEMENTS: &[&str] =
    &["MinorEngineVersion", "SupportsRDSProxy", "SupportsCluster"];

/// The elements it publishes on an engine-version record of an engine whose storage a CLUSTER
/// manages, and on no other: a binary log is a MySQL mechanism and a change-data-capture
/// stream is read off one.
const FRONT_DOOR_CLUSTER_VERSION_ELEMENTS: &[&str] =
    &["SupportsEnhancedBinlog", "SupportsChangeDataCaptureStreams"];

/// The same, on each upgrade target of a record of an engine whose own control plane
/// publishes the LINE a release belongs to — the document engine, whose shared catalog carries
/// it, and the graph engine, whose version IS its line plus its release.
const FRONT_DOOR_TARGET_ELEMENTS: &[&str] = &[
    "MajorEngineVersion",
    "MinorEngineVersion",
    "SupportsSnapshotUpgrade",
];

/// The one target element published on the GRAPH engine's targets alone: whether a global
/// database's clusters can be moved to that target in one request.
const FRONT_DOOR_GRAPH_TARGET_ELEMENTS: &[&str] = &["SupportsGlobalMinorVersionUpgrade"];

/// The same, on an orderable option of every engine it serves.
const FRONT_DOOR_OPTION_ELEMENTS: &[&str] = &[
    "SupportsOptimizedReads",
    "SupportsOptimizedWrites",
    "RequiresCustomProcessorFeatures",
];

/// The same, on a DB INSTANCE record: the Data API HTTP endpoint flag, which the door
/// publishes on an instance record of every engine. What it REPORTS — the endpoint off, for
/// every instance, because the endpoint is a DB cluster's — is pinned by
/// `db_instance_data_api_endpoint_element.rs`.
const FRONT_DOOR_INSTANCE_ELEMENTS: &[&str] = &["HttpEndpointEnabled"];

/// The same, on a DB CLUSTER record: the analytics flag the door publishes on every cluster
/// record of every engine, which no model of the door declares a member for.
const FRONT_DOOR_CLUSTER_ELEMENTS: &[&str] = &["DocdbAnalyticsEnabled"];

/// The same, on the cluster record a cluster READ reports from the stored cluster and on no
/// other answer: the activity-stream state the door renders beside the modelled
/// `ActivityStreamStatus` under its own internal name.
const FRONT_DOOR_CLUSTER_READ_ELEMENTS: &[&str] = &["DBActivityStreamStatus"];

/// The same, on a DB CLUSTER SNAPSHOT record: the full size of the data the snapshot holds.
/// What it REPORTS is pinned by `front_door_resource_record_elements.rs`.
const FRONT_DOOR_SNAPSHOT_ELEMENTS: &[&str] = &["FullSnapshotSizeInBytes"];

/// `DBEngineVersion`: the identity and family of a version, and the capability flags a
/// client gates on. The undeclared names are the ones no projection of this service
/// publishes at all, so no entry of the catalogue and no custom engine version may report
/// them — the elements the front door itself publishes are asserted separately, in both
/// directions ([`FRONT_DOOR_VERSION_ELEMENTS`],
/// [`FRONT_DOOR_CLUSTER_VERSION_ELEMENTS`]).
///
/// Source: `smithy_query(query="shape", shape="DBEngineVersion")`.
const ENGINE_VERSION: MemberSet = MemberSet {
    case: "an engine-version entry",
    declared: &[
        "Engine",
        "EngineVersion",
        "MajorEngineVersion",
        "DBParameterGroupFamily",
        "DBEngineDescription",
        "DBEngineVersionDescription",
        "Status",
        "SupportsLogExportsToCloudwatchLogs",
        "SupportsReadReplica",
        "SupportsGlobalDatabases",
        "SupportsIntegrations",
        "SupportsCertificateRotationWithoutRestart",
        "SupportsDataGroups",
        "SupportsDBClusterGroup",
    ],
    // Every name this shape's own records are checked against is either declared by the
    // model or published by the door, so there is none left to assert absent here.
    undeclared: &[],
};

/// `UpgradeTarget`: what a version can be upgraded to, how that upgrade is classified, and
/// the capabilities the caller would be running afterwards.
///
/// Source: `smithy_query(query="shape", shape="UpgradeTarget")`.
const UPGRADE_TARGET: MemberSet = MemberSet {
    case: "an upgrade target of an engine-version entry",
    declared: &[
        "Engine",
        "EngineVersion",
        "Description",
        "AutoUpgrade",
        "IsMajorVersionUpgrade",
        "SupportsGlobalDatabases",
        "SupportsParallelQuery",
        "SupportsDataGroups",
    ],
    undeclared: &[],
};

/// `OrderableDBInstanceOption`: one orderable combination and the capabilities it offers.
///
/// `SupportsDBClusterGroup` and `SupportedEngineModes` are NOT in this set: each names a
/// facility only some engines of this front door publish, and an option reports such a member
/// only for an engine that publishes it, so the presence of those two is asserted per engine
/// (`crate::static_catalog_member_presence`, `crate::data_group_model_members`) rather than
/// for every option here.
///
/// Source: `smithy_query(query="shape", shape="OrderableDBInstanceOption")`.
const ORDERABLE_OPTION: MemberSet = MemberSet {
    case: "an orderable DB instance option",
    declared: &[
        "Engine",
        "EngineVersion",
        "DBInstanceClass",
        "StorageType",
        "SupportsClusters",
        "SupportsDedicatedLogVolume",
        "SupportsAdditionalStorageVolumes",
        "SupportsHttpEndpoint",
    ],
    undeclared: &[],
};

/// `DBCluster`: the cluster envelope every operation that answers with a cluster carries.
///
/// The two names the door publishes on a cluster record rather than the model declaring them
/// are asserted separately, in both directions ([`FRONT_DOOR_CLUSTER_ELEMENTS`],
/// [`FRONT_DOOR_CLUSTER_READ_ELEMENTS`]); the undeclared name below is one neither the model
/// nor the door carries on this shape.
///
/// Source: `smithy_query(query="shape", shape="DBCluster")`.
const DB_CLUSTER: MemberSet = MemberSet {
    case: "a DB cluster envelope",
    declared: &[
        "DBClusterIdentifier",
        "Engine",
        "EngineVersion",
        "Status",
        "ActivityStreamStatus",
        "HttpEndpointEnabled",
        "VPCNetworkingEnabled",
        "InternetAccessGatewayEnabled",
        "StorageEncryptionType",
        "CustomDataGroupPresent",
    ],
    undeclared: &["GlobalClusterResourceId"],
};

/// `DBInstance`: the instance envelope every operation that answers with an instance
/// carries. The Data API HTTP endpoint is a DB CLUSTER's and the shape declares no member for
/// it on an instance, so the flag the recorded wire renders on an instance record is one the
/// front door itself publishes ([`FRONT_DOOR_INSTANCE_ELEMENTS`]) rather than a declared
/// member — and the undeclared names below are ones neither the model nor the door carries on
/// this shape: the capability flag an orderable option declares and the input a cluster's
/// create takes.
///
/// Source: `smithy_query(query="shape", shape="DBInstance")`.
const DB_INSTANCE: MemberSet = MemberSet {
    case: "a DB instance envelope",
    declared: &[
        "DBInstanceIdentifier",
        "Engine",
        "DBInstanceStatus",
        "DBInstanceClass",
        "VPCNetworkingEnabled",
    ],
    undeclared: &["SupportsHttpEndpoint", "EnableHttpEndpoint"],
};

/// `DBClusterSnapshot`: the snapshot envelope every operation that answers with a cluster
/// snapshot carries.
///
/// Source: `smithy_query(query="shape", shape="DBClusterSnapshot")`.
const CLUSTER_SNAPSHOT: MemberSet = MemberSet {
    case: "a DB cluster snapshot envelope",
    declared: &[
        "DBClusterSnapshotIdentifier",
        "DBClusterIdentifier",
        "Engine",
        "Status",
        "SnapshotType",
        "StorageEncryptionType",
        "CustomDataGroupPresent",
    ],
    undeclared: &[],
};

/// Assert one envelope carries every declared member of its shape and no undeclared name.
fn assert_member_set(case: &str, set: &MemberSet, envelope: &str) {
    let case = format!("{case}: {}", set.case);
    for member in set.declared {
        assert!(
            !texts(envelope, member).is_empty(),
            "case {case:?}: the model declares {member}, so the envelope must report it, \
             got {envelope}"
        );
    }
    for member in set.undeclared {
        let found = texts(envelope, member);
        assert!(
            found.is_empty(),
            "case {case:?}: neither the model nor the front door names {member} on this \
             shape, so nothing may report it, got {found:?} in {envelope}"
        );
    }
}

/// Assert one envelope carries each of the front door's own `elements` exactly when
/// `publishes` — whether this envelope is a record the door publishes them on; see this
/// module's header.
fn assert_front_door_elements(case: &str, elements: &[&str], publishes: bool, envelope: &str) {
    for element in elements {
        let found = texts(envelope, element);
        assert_eq!(
            !found.is_empty(),
            publishes,
            "case {case:?}: the front door publishes {element} on the records this rule \
             names and on no other, so it must be {} here, got {found:?} in {envelope}",
            match publishes {
                true => "reported",
                false => "absent",
            }
        );
    }
}

/// Every entry `DescribeDBEngineVersions` answers for `engine`, deprecated ones included.
async fn engine_versions(router: &MultiServiceRouter, case: &str, engine: &str) -> Vec<String> {
    let body = expect_ok(
        case,
        call(
            router,
            "DescribeDBEngineVersions",
            &[
                ("Engine", engine),
                ("IncludeAll", "true"),
                ("MaxRecords", "100"),
            ],
        )
        .await,
    );
    subtrees(&body, "DBEngineVersion")
}

/// An engine-version entry names every member `DBEngineVersion` declares and every element
/// the front door publishes on it, and nothing else — and so does every upgrade target
/// nested in it.
#[tokio::test]
async fn an_engine_version_entry_names_the_members_the_model_and_the_door_carry() {
    let router = emulator();

    // Engines whose DB instance owns its storage beside engines whose cluster manages it,
    // and one engine of each sibling control plane this one front door serves.
    let mut targets_seen = 0usize;
    for engine in [
        "mysql",
        "postgres",
        "oracle-se2",
        "aurora-mysql",
        "aurora-postgresql",
        "docdb",
        "neptune",
    ] {
        let case = format!("{engine} versions");
        let entries = engine_versions(&router, &case, engine).await;
        assert!(
            !entries.is_empty(),
            "case {case:?}: this service publishes versions for this engine, got none"
        );
        // The binary-log elements are published on a version of an engine whose storage a
        // CLUSTER manages, so which of the two front-door element sets a record carries is
        // the engine's.
        for entry in &entries {
            let case = format!("{engine} {}", text(entry, "EngineVersion"));
            assert_member_set(&case, &ENGINE_VERSION, entry);
            assert_front_door_elements(&case, FRONT_DOOR_VERSION_ELEMENTS, true, entry);
            assert_front_door_elements(
                &case,
                FRONT_DOOR_CLUSTER_VERSION_ELEMENTS,
                CLUSTER_ENGINES.contains(&engine),
                entry,
            );
            for target in subtrees(entry, "UpgradeTarget") {
                targets_seen += 1;
                assert_member_set(&case, &UPGRADE_TARGET, &target);
                assert_front_door_elements(
                    &case,
                    FRONT_DOOR_TARGET_ELEMENTS,
                    engine == DOCUMENT_ENGINE || engine == GRAPH_ENGINE,
                    &target,
                );
                assert_front_door_elements(
                    &case,
                    FRONT_DOOR_GRAPH_TARGET_ELEMENTS,
                    engine == GRAPH_ENGINE,
                    &target,
                );
            }
        }
    }
    assert!(
        targets_seen > 0,
        "case \"every engine\": the catalogue publishes upgrade paths, so the report must \
         carry upgrade targets to read, got none"
    );
}

/// An orderable DB instance option names every member `OrderableDBInstanceOption` declares
/// and every element the front door publishes on it, and nothing else.
#[tokio::test]
async fn an_orderable_option_names_the_members_the_model_and_the_door_carry() {
    let router = emulator();

    // A class with local NVMe storage and one without, on an engine whose instance owns its
    // storage; the serverless capacity class of a cluster engine; and an engine of a
    // sibling control plane.
    for (engine, class) in [
        ("mysql", "db.m5d.large"),
        ("postgres", "db.m6i.large"),
        ("aurora-postgresql", "db.serverless"),
        ("docdb", "db.r5.large"),
    ] {
        let case = format!("{engine} on {class}");
        let body = expect_ok(
            &case,
            call(
                &router,
                "DescribeOrderableDBInstanceOptions",
                &[
                    ("Engine", engine),
                    ("DBInstanceClass", class),
                    ("MaxRecords", "100"),
                ],
            )
            .await,
        );
        let options = subtrees(&body, "OrderableDBInstanceOption");
        assert!(
            !options.is_empty(),
            "case {case:?}: this class is one this service offers for this engine, so it \
             must be reported, got {body}"
        );
        for option in &options {
            assert_member_set(&case, &ORDERABLE_OPTION, option);
            assert_front_door_elements(&case, FRONT_DOOR_OPTION_ELEMENTS, true, option);
        }
    }
}

/// A DB cluster, a DB instance and a DB cluster snapshot each name only the members their
/// own shape declares, on the create's answer and on the read that polls it alike.
#[tokio::test]
async fn a_cluster_an_instance_and_a_snapshot_name_only_the_members_the_model_declares() {
    let router = emulator();

    // A cluster of an engine whose cluster manages its storage, with the Data API endpoint
    // asked for so the member that reports it carries a value of its own.
    let cluster = "emu-mms-cluster";
    let case = "an aurora-mysql cluster with the Data API on";
    let created = the_cluster(
        case,
        &expect_ok(
            case,
            call(
                &router,
                "CreateDBCluster",
                &[
                    ("DBClusterIdentifier", cluster),
                    ("Engine", "aurora-mysql"),
                    ("MasterUsername", "clusteradmin"),
                    ("MasterUserPassword", "a-strong-password-1"),
                    ("EnableHttpEndpoint", "true"),
                ],
            )
            .await,
        ),
    );
    assert_member_set(&format!("{case} (create)"), &DB_CLUSTER, &created);
    assert_front_door_elements(
        &format!("{case} (create)"),
        FRONT_DOOR_CLUSTER_ELEMENTS,
        true,
        &created,
    );
    // The create answers with the record it has just written, which carries no stream state:
    // the door renders that element on the cluster READ alone.
    assert_front_door_elements(
        &format!("{case} (create)"),
        FRONT_DOOR_CLUSTER_READ_ELEMENTS,
        false,
        &created,
    );
    let ready = cluster_once_available(&router, case, cluster).await;
    assert_member_set(&format!("{case} (describe)"), &DB_CLUSTER, &ready);
    assert_front_door_elements(
        &format!("{case} (describe)"),
        FRONT_DOOR_CLUSTER_ELEMENTS,
        true,
        &ready,
    );
    assert_front_door_elements(
        &format!("{case} (describe)"),
        FRONT_DOOR_CLUSTER_READ_ELEMENTS,
        true,
        &ready,
    );

    // A DB instance of an engine that owns its own storage, which is the envelope the Data
    // API member is NOT declared on.
    let instance = "emu-mms-instance";
    let instance_case = "a standalone postgres instance";
    let created = expect_ok(
        instance_case,
        call(
            &router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", instance),
                ("Engine", "postgres"),
                ("DBInstanceClass", "db.m6i.large"),
            ],
        )
        .await,
    );
    let created = crate::db_instances::the_instance(instance_case, &created);
    assert_member_set(
        &format!("{instance_case} (create)"),
        &DB_INSTANCE,
        &created,
    );
    assert_front_door_elements(
        &format!("{instance_case} (create)"),
        FRONT_DOOR_INSTANCE_ELEMENTS,
        true,
        &created,
    );

    // A snapshot of the cluster above, read off the create that took it.
    let snapshot = "emu-mms-cluster-s1";
    let snapshot_case = "a snapshot of the aurora-mysql cluster";
    let taken = expect_ok(
        snapshot_case,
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
    let taken = subtrees(&taken, "DBClusterSnapshot");
    assert_eq!(
        taken.len(),
        1,
        "case {snapshot_case:?}: the create answers with the one snapshot it took, got \
         {taken:?}"
    );
    assert_member_set(
        &format!("{snapshot_case} (create)"),
        &CLUSTER_SNAPSHOT,
        &taken[0],
    );
    assert_front_door_elements(
        &format!("{snapshot_case} (create)"),
        FRONT_DOOR_SNAPSHOT_ELEMENTS,
        true,
        &taken[0],
    );
    // Each record carries its OWN elements: the cluster's are not on the snapshot, and the
    // snapshot's not on the cluster.
    assert_front_door_elements(
        &format!("{snapshot_case} (create)"),
        FRONT_DOOR_CLUSTER_ELEMENTS,
        false,
        &taken[0],
    );
    assert_front_door_elements(
        &format!("{case} (describe)"),
        FRONT_DOOR_SNAPSHOT_ELEMENTS,
        false,
        &ready,
    );
}
