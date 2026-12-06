// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the elements this front door publishes on a record of one RESOURCE it
//! serves — a DB CLUSTER and a DB CLUSTER SNAPSHOT
//! (`service_common::rds_front_door_catalog_elements`).
//!
//! The sibling suites `front_door_capability_elements.rs` and `front_door_catalog_elements.rs`
//! hold the same seam for the records of this door's published CATALOGS, whose elements are
//! facts about an engine release; this one is about the records of a resource, whose elements
//! are facts about the resource itself.
//!
//! The rules under test:
//!
//! * Every DB cluster record this door answers with — whichever operation answers with it —
//!   carries, beside the members the model declares, `DocdbAnalyticsEnabled` as a definite
//!   `false` (no operation of any view of this door takes a member that turns the analytics
//!   engine on); and the record a cluster READ reports carries `DBActivityStreamStatus` with
//!   the state of that cluster's own database activity stream, which is `stopped` for a cluster
//!   no stream was ever started on and follows the stream from a start and a stop on.
//! * Every DB cluster snapshot record of a snapshot this service HOLDS carries
//!   `FullSnapshotSizeInBytes`: the full size, in bytes, of the data that snapshot holds, as
//!   this service measured it when the copy was taken — zero for a snapshot of a cluster that
//!   held no data, a positive count for one taken off a cluster with rows in it, and the same
//!   number on every record of that one snapshot.
//! * An element of one record never appears on the other: what carries an element is the
//!   RECORD, not the call that reported it.
//!
//! The tables span what those rules generalise over: the two cluster TYPES `CreateDBCluster`
//! documents (Aurora DB clusters and Multi-AZ DB clusters), the engines of all three control
//! planes this one door serves, the three operations that answer with a cluster (create,
//! describe, modify) and the two that answer with a cluster snapshot it holds (create,
//! describe), a cluster with no data and a cluster whose storage holds rows, and a stream that
//! is stopped, started and stopped again.
//!
//! Every call goes over the wire through the router the production emulator mounts, as a real
//! awsQuery form POST, so every assertion reads the XML the emulator itself produced.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_cluster_engine_endpoint::MULTI_AZ_SETTINGS;
use crate::db_cluster_snapshot_restore::cluster_endpoint;
use crate::db_clusters::the_cluster;
use crate::db_instance_engine_endpoint::{DATABASE, MASTER_PASSWORD, MASTER_USER};
use crate::db_instances::{call, emulator, expect_ok, optional_text, subtrees, text};
use crate::db_snapshot_restore::{fill_ledger, session_on};
use crate::lifecycle_poll_loops::poll_until;

/// The status a cluster that has finished being created, and a snapshot that has been taken,
/// report.
const AVAILABLE: &str = "available";

/// The `ActivityStreamStatus` of a resource no database activity stream was ever started on,
/// as the value list `DBCluster$ActivityStreamStatus` publishes spells it.
const STOPPED: &str = "stopped";

/// The `ActivityStreamStatus` a stream asked to start as soon as possible settles on.
const STARTED: &str = "started";

/// A KMS key the activity stream is encrypted under: a key ID, one of the forms the member
/// takes ("the key ARN, key ID, alias ARN, or alias name for the KMS key"). A customer
/// managed key, because a database activity stream cannot use the default RDS key.
const STREAM_KEY: &str = "11223344-5566-7788-99aa-bbccddeeff00";

/// One row of the cluster table: a cluster of one engine, created the way that engine's own
/// control plane requires.
struct ClusterCase {
    /// Why this row is in the table.
    case: &'static str,
    identifier: &'static str,
    engine: &'static str,
    /// The parameters the create carries beyond `DBClusterIdentifier` and `Engine`.
    extra: &'static [(&'static str, &'static str)],
}

/// The master credential the two engines that require one are created with.
const MASTER: &[(&str, &str)] = &[
    ("MasterUsername", "emuadmin"),
    ("MasterUserPassword", "pw1-Secret"),
];

/// The clusters the rule is read over: one of each engine this one door serves, across both
/// cluster types.
const CLUSTERS: &[ClusterCase] = &[
    ClusterCase {
        case: "a graph cluster of the Amazon Neptune control plane",
        identifier: "emu-doorrec-neptune",
        engine: "neptune",
        extra: &[],
    },
    ClusterCase {
        case: "an Aurora MySQL cluster",
        identifier: "emu-doorrec-aurora-mysql",
        engine: "aurora-mysql",
        extra: &[],
    },
    ClusterCase {
        case: "an Aurora PostgreSQL cluster",
        identifier: "emu-doorrec-aurora-postgresql",
        engine: "aurora-postgresql",
        extra: &[],
    },
    ClusterCase {
        case: "a document cluster of the Amazon DocumentDB control plane",
        identifier: "emu-doorrec-docdb",
        engine: "docdb",
        extra: MASTER,
    },
    ClusterCase {
        case: "a Multi-AZ DB cluster, the other cluster type",
        identifier: "emu-doorrec-multiaz",
        engine: "postgres",
        extra: MULTI_AZ_SETTINGS,
    },
];

/// Create one row's cluster and answer with the `<DBCluster>` the create reported.
async fn create_cluster(router: &MultiServiceRouter, row: &ClusterCase) -> String {
    let mut params: Vec<(&str, String)> = vec![
        ("DBClusterIdentifier", row.identifier.to_string()),
        ("Engine", row.engine.to_string()),
    ];
    params.extend(
        row.extra
            .iter()
            .map(|(name, value)| (*name, (*value).to_string())),
    );
    let answered = expect_ok(row.case, call(router, "CreateDBCluster", &params).await);
    the_cluster(row.case, &answered)
}

/// Poll `DescribeDBClusters` for `identifier` until the cluster reports [`AVAILABLE`], and
/// answer with its `<DBCluster>`.
async fn cluster_once_available(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> String {
    let (body, _polls) = poll_until(
        case,
        &format!("the cluster {identifier} reaching {AVAILABLE}"),
        || async { call(router, "DescribeDBClusters", &[("DBClusterIdentifier", identifier)]).await },
        |status, body| status == 200 && text(body, "Status") == AVAILABLE,
    )
    .await;
    the_cluster(case, &body)
}

/// Poll `DescribeDBClusters` until the cluster's activity stream reports `expected`, and
/// answer with its `<DBCluster>`.
async fn cluster_once_stream_is(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
    expected: &str,
) -> String {
    let (body, _polls) = poll_until(
        case,
        &format!("the activity stream of {identifier} reaching {expected}"),
        || async { call(router, "DescribeDBClusters", &[("DBClusterIdentifier", identifier)]).await },
        |status, body| status == 200 && text(body, "ActivityStreamStatus") == expected,
    )
    .await;
    the_cluster(case, &body)
}

/// The one `<DBClusterSnapshot>` subtree a response carries.
fn the_snapshot(case: &str, body: &str) -> String {
    let found = subtrees(body, "DBClusterSnapshot");
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one DBClusterSnapshot, got {body}"
    );
    found.into_iter().next().expect("checked just above")
}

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

/// The elements a DB cluster record carries whichever answer it is part of, plus the
/// activity-stream element where the door renders one: the record a cluster READ reports
/// carries the cluster's own stream state, read back against the record's own modelled
/// `ActivityStreamStatus` so the door's element and the modelled member can never disagree,
/// and the record a cluster-changing call answers with carries none.
fn assert_cluster_elements(case: &str, envelope: &str, record: &str, is_the_cluster_read: bool) {
    let case = format!("{case} ({envelope})");
    // No operation of any view of this door takes a member that turns the analytics engine
    // on, so every cluster reports it off — a definite value rather than an absence.
    assert_element(&case, record, "DocdbAnalyticsEnabled", "false");
    if is_the_cluster_read {
        let modelled = text(record, "ActivityStreamStatus");
        assert_element(&case, record, "DBActivityStreamStatus", &modelled);
    } else {
        assert_no_element(&case, record, "DBActivityStreamStatus");
    }
    // A snapshot's element belongs to the snapshot's record alone.
    assert_no_element(&case, record, "FullSnapshotSizeInBytes");
}

/// RULE: every DB cluster record this door answers with carries the analytics flag off, and
/// the record a cluster READ reports carries the state of that cluster's own database activity
/// stream — `stopped` for a cluster no stream was started on.
#[tokio::test]
async fn every_db_cluster_record_carries_the_elements_the_door_publishes() {
    let router = emulator();

    for row in CLUSTERS {
        // The create's own record, answered while the cluster is still being created.
        let created = create_cluster(&router, row).await;
        assert_cluster_elements(row.case, "CreateDBCluster", &created, false);

        // The record a reader polls, once the cluster has settled.
        let described = cluster_once_available(&router, row.case, row.identifier).await;
        assert_cluster_elements(row.case, "DescribeDBClusters", &described, true);
        assert_element(row.case, &described, "DBActivityStreamStatus", STOPPED);

        // The post-modify view, which is the authoritative record of the cluster after a
        // change: a client that diffs it against the describe above must see the same
        // members.
        let modified = expect_ok(
            row.case,
            call(
                &router,
                "ModifyDBCluster",
                &[
                    ("DBClusterIdentifier", row.identifier),
                    ("DeletionProtection", "true"),
                    ("ApplyImmediately", "true"),
                ],
            )
            .await,
        );
        let modified = the_cluster(row.case, &modified);
        assert_cluster_elements(row.case, "ModifyDBCluster", &modified, false);
    }
}

/// RULE: the activity-stream element reports the stream the cluster HOLDS, so it moves with a
/// start and a stop instead of standing at one value.
#[tokio::test]
async fn the_activity_stream_element_follows_the_stream_the_cluster_holds() {
    let router = emulator();

    let case = "an Aurora PostgreSQL cluster whose activity stream is started and stopped";
    let identifier = "emu-doorrec-stream";
    let row = ClusterCase {
        case,
        identifier,
        engine: "aurora-postgresql",
        extra: &[],
    };
    create_cluster(&router, &row).await;
    let available = cluster_once_available(&router, case, identifier).await;
    assert_element(case, &available, "DBActivityStreamStatus", STOPPED);
    let arn = text(&available, "DBClusterArn");

    expect_ok(
        case,
        call(
            &router,
            "StartActivityStream",
            &[
                ("ResourceArn", arn.as_str()),
                ("Mode", "async"),
                ("KmsKeyId", STREAM_KEY),
                ("ApplyImmediately", "true"),
            ],
        )
        .await,
    );
    let started = cluster_once_stream_is(&router, case, identifier, STARTED).await;
    assert_element(case, &started, "DBActivityStreamStatus", STARTED);

    expect_ok(
        case,
        call(
            &router,
            "StopActivityStream",
            &[("ResourceArn", arn.as_str()), ("ApplyImmediately", "true")],
        )
        .await,
    );
    let stopped = cluster_once_stream_is(&router, case, identifier, STOPPED).await;
    assert_element(case, &stopped, "DBActivityStreamStatus", STOPPED);
}

/// Poll `DescribeDBClusterSnapshots` until the snapshot reports [`AVAILABLE`], and answer with
/// its `<DBClusterSnapshot>`.
async fn snapshot_once_taken(router: &MultiServiceRouter, case: &str, snapshot: &str) -> String {
    let (body, _polls) = poll_until(
        case,
        &format!("the snapshot {snapshot} reaching {AVAILABLE}"),
        || async {
            call(
                router,
                "DescribeDBClusterSnapshots",
                &[("DBClusterSnapshotIdentifier", snapshot)],
            )
            .await
        },
        |status, body| status == 200 && text(body, "Status") == AVAILABLE,
    )
    .await;
    the_snapshot(case, &body)
}

/// The size element of one snapshot record, as the number it reports.
fn reported_size(case: &str, envelope: &str, record: &str) -> i64 {
    let reported = optional_text(record, "FullSnapshotSizeInBytes");
    let text = reported.clone().unwrap_or_else(|| {
        panic!("case {case:?} ({envelope}): a snapshot reports its full size, got {record}")
    });
    text.parse().unwrap_or_else(|_| {
        panic!(
            "case {case:?} ({envelope}): expected a count of bytes, got {reported:?} in {record}"
        )
    })
}

/// RULE: a DB cluster snapshot record reports the full size, in bytes, of the data it holds —
/// zero for a snapshot of a cluster that held none, a positive count for one taken off a
/// cluster with rows in it — and every record of that one snapshot reports the same number.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cluster_snapshot_record_reports_the_size_of_the_data_it_holds() {
    let router = emulator();

    // A cluster whose storage holds rows, written over this cluster's own engine endpoint, so
    // the size the snapshot reports is one this service measured rather than a constant.
    let case = "a snapshot of a cluster whose storage holds rows";
    let with_rows = "emu-doorrec-rows";
    let mut params: Vec<(&str, String)> = vec![
        ("DBClusterIdentifier", with_rows.to_string()),
        ("Engine", "aurora-postgresql".to_string()),
        ("MasterUsername", MASTER_USER.to_string()),
        ("MasterUserPassword", MASTER_PASSWORD.to_string()),
        ("DatabaseName", DATABASE.to_string()),
    ];
    expect_ok(case, call(&router, "CreateDBCluster", &params).await);
    let available = cluster_once_available(&router, case, with_rows).await;
    let endpoint = cluster_endpoint(case, &available);
    let mut session = session_on(&endpoint, case).await;
    fill_ledger(&mut session, case).await;

    // Taken AFTER the rows were written, so what it holds is data with a size.
    let snapshot = format!("{with_rows}-s1");
    let taken = expect_ok(
        case,
        call(
            &router,
            "CreateDBClusterSnapshot",
            &[
                ("DBClusterIdentifier", with_rows),
                ("DBClusterSnapshotIdentifier", snapshot.as_str()),
            ],
        )
        .await,
    );
    let taken = the_snapshot(case, &taken);
    let at_create = reported_size(case, "CreateDBClusterSnapshot", &taken);
    assert!(
        at_create > 0,
        "case {case:?}: a snapshot of a cluster holding rows reports the bytes they take, \
         got {at_create} in {taken}"
    );
    // An element of a snapshot's record belongs to that record alone.
    assert_no_element(case, &taken, "DocdbAnalyticsEnabled");

    let read_back = snapshot_once_taken(&router, case, &snapshot).await;
    let at_read = reported_size(case, "DescribeDBClusterSnapshots", &read_back);
    assert_eq!(
        at_read, at_create,
        "case {case:?}: the copy never changes after it was taken, so every record of it \
         reports one size; got {at_read} after {at_create} in {read_back}"
    );

    // A cluster that held no data at all: the size is a definite zero, not an absence a
    // client's arithmetic cannot use.
    let case = "a snapshot of a graph cluster that held no data";
    let empty = "emu-doorrec-empty";
    params = vec![
        ("DBClusterIdentifier", empty.to_string()),
        ("Engine", "neptune".to_string()),
    ];
    expect_ok(case, call(&router, "CreateDBCluster", &params).await);
    cluster_once_available(&router, case, empty).await;
    let snapshot = format!("{empty}-s1");
    let taken = expect_ok(
        case,
        call(
            &router,
            "CreateDBClusterSnapshot",
            &[
                ("DBClusterIdentifier", empty),
                ("DBClusterSnapshotIdentifier", snapshot.as_str()),
            ],
        )
        .await,
    );
    let taken = the_snapshot(case, &taken);
    assert_element(case, &taken, "FullSnapshotSizeInBytes", "0");
    let read_back = snapshot_once_taken(&router, case, &snapshot).await;
    assert_element(case, &read_back, "FullSnapshotSizeInBytes", "0");
}
