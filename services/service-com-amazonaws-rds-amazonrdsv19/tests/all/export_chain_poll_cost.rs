// SPDX-License-Identifier: CC0-1.0

//! What the snapshot-export chain COSTS a client that drives it with poll loops: how many of
//! its own poll intervals the documented provision → snapshot → export sequence makes it wait.
//!
//! The rules this suite pins:
//!
//! * A status transition this service owes becomes due a bounded span after the call that
//!   starts it, and a resource PROVISIONED FROM another resource of this service is owed that
//!   span from the instant its SOURCE became ready rather than from the call that asked for
//!   it. So the span is charged once per dependency level: a derived resource created from a
//!   source that has been settled for longer than a span is already in its terminal status
//!   when the FIRST read after its create arrives, and the client that polls it waits for
//!   nothing at all. That is what lets a client drive a whole chain — a DB instance, a
//!   snapshot of it, a copy of that snapshot — with reporting calls alone in bounded time,
//!   whatever its own poll interval is.
//! * The one progression charged from its OWN call is an export task's: "the progress status
//!   of the export task" is what `DescribeExportTasks` is polled for, so the read a client
//!   issues straight after `StartExportTask` reports one of the non-terminal statuses
//!   `ExportTask$Status` publishes — never a terminal one — and the clock then takes the task
//!   to `COMPLETE` with all of its progress and an end time, with every object it wrote
//!   already in the destination bucket at the instant that status is reported.
//!
//! The rows span the derived levels this service provisions: a DB snapshot taken of a settled
//! DB instance, the copy of a settled DB snapshot, and a DB cluster snapshot taken of a
//! settled DB cluster.
//!
//! Each row settles its source, and then a WARM-UP derivative of that source, through poll
//! loops over reporting calls before the row's own resource is created — a loop only a
//! transition the clock already owed can end, so the span the source owes has demonstrably
//! elapsed by then. Nothing here sleeps and no assertion is on how fast the host runs.
//!
//! Amazon S3, IAM and KMS are mounted beside this service on ONE engine, exactly as the
//! assembled router mounts them, so the export below resolves its destination, role and key
//! against the services that own them and the objects it wrote are listed through Amazon S3's
//! own `ListObjectsV2`.

use service_com_amazonaws_rds_amazonrdsv19::state as st;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, expect_ok, optional_text, text, REGION};
use crate::lifecycle_poll_loops::poll_until;
use crate::rds_s3_integration::{create_bucket, emulator, export_role_policy, kms, role, s3};

/// The master user every source below is created with, and its password — test credentials,
/// and the only place in this suite they appear.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";

/// The statuses an export task is still UNDER WAY in, as `ExportTask$Status` publishes them
/// ("CANCELED CANCELING COMPLETE FAILED IN_PROGRESS STARTING"): the two a task that has
/// neither stopped nor been asked to stop reports. AWS publishes these values, so they are
/// written out here rather than read from the crate under test.
const UNDER_WAY: [&str; 2] = ["STARTING", "IN_PROGRESS"];

/// The statuses an export task has STOPPED in, likewise written out here.
const STOPPED: [&str; 3] = ["CANCELED", "COMPLETE", "FAILED"];

/// The suffix every data object of an export carries: one GZIP-compressed Apache Parquet part
/// file per exported table.
const PARQUET_SUFFIX: &str = ".gz.parquet";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// Which derived level of the chain a row is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Derivative {
    /// A DB snapshot taken of a DB instance.
    SnapshotOfInstance,
    /// The copy of a DB snapshot, which is derived from that snapshot.
    CopyOfSnapshot,
    /// A DB cluster snapshot taken of a DB cluster.
    SnapshotOfCluster,
}

/// One row: the source to settle, and the derivative taken of it twice — once to prove the
/// source's span has elapsed, once to be read exactly once.
struct Row {
    case: &'static str,
    derivative: Derivative,
    /// The DB instance or DB cluster the row provisions and settles first.
    source: &'static str,
    /// The engine that source runs.
    engine: &'static str,
    /// The derivative taken first and polled to its terminal status.
    warm_up: &'static str,
    /// The derivative the assertion reads ONCE.
    read_once: &'static str,
}

/// The derived levels of the chain, one row each.
const ROWS: &[Row] = &[
    Row {
        case: "a DB snapshot of a settled DB instance",
        derivative: Derivative::SnapshotOfInstance,
        source: "emu-cost-instance",
        engine: "mysql",
        warm_up: "emu-cost-instance-first",
        read_once: "emu-cost-instance-second",
    },
    Row {
        case: "the copy of a settled DB snapshot",
        derivative: Derivative::CopyOfSnapshot,
        source: "emu-cost-copy-source",
        engine: "postgres",
        warm_up: "emu-cost-copy-first",
        read_once: "emu-cost-copy-second",
    },
    Row {
        case: "a DB cluster snapshot of a settled DB cluster",
        derivative: Derivative::SnapshotOfCluster,
        source: "emu-cost-cluster",
        engine: "aurora-mysql",
        warm_up: "emu-cost-cluster-first",
        read_once: "emu-cost-cluster-second",
    },
];

/// Provision the row's source and poll it — with reporting calls alone — to the status its
/// derivatives are taken from. Answers the identifier of the resource the derivative is taken
/// OF, which for the copy row is the settled snapshot rather than the instance.
async fn settled_source(router: &MultiServiceRouter, row: &Row) -> String {
    match row.derivative {
        Derivative::SnapshotOfCluster => {
            expect_ok(
                row.case,
                call(
                    router,
                    "CreateDBCluster",
                    &params![
                        "DBClusterIdentifier" => row.source,
                        "Engine" => row.engine,
                        "MasterUsername" => MASTER_USER,
                        "MasterUserPassword" => MASTER_PASSWORD,
                    ],
                )
                .await,
            );
            let request = params!["DBClusterIdentifier" => row.source];
            poll_until(
                row.case,
                "the source DB cluster becoming available",
                || call(router, "DescribeDBClusters", &request),
                |status, body| {
                    status == 200 && text(body, "Status") == st::DB_CLUSTER_STATUS_AVAILABLE
                },
            )
            .await;
            row.source.to_string()
        }
        Derivative::SnapshotOfInstance | Derivative::CopyOfSnapshot => {
            expect_ok(
                row.case,
                call(
                    router,
                    "CreateDBInstance",
                    &params![
                        "DBInstanceIdentifier" => row.source,
                        "Engine" => row.engine,
                        "DBInstanceClass" => "db.t3.micro",
                        "AllocatedStorage" => 20,
                        "MasterUsername" => MASTER_USER,
                        "MasterUserPassword" => MASTER_PASSWORD,
                    ],
                )
                .await,
            );
            let request = params!["DBInstanceIdentifier" => row.source];
            poll_until(
                row.case,
                "the source DB instance becoming available",
                || call(router, "DescribeDBInstances", &request),
                |status, body| {
                    status == 200
                        && text(body, "DBInstanceStatus") == st::DB_INSTANCE_STATUS_AVAILABLE
                },
            )
            .await;
            if row.derivative == Derivative::SnapshotOfInstance {
                return row.source.to_string();
            }
            // The copy's own source: a DB snapshot of that instance, polled to the status a
            // copy is made from.
            let snapshot = format!("{}-snapshot", row.source);
            expect_ok(
                row.case,
                call(
                    router,
                    "CreateDBSnapshot",
                    &params![
                        "DBInstanceIdentifier" => row.source,
                        "DBSnapshotIdentifier" => snapshot,
                    ],
                )
                .await,
            );
            let request = params!["DBSnapshotIdentifier" => snapshot];
            poll_until(
                row.case,
                "the snapshot the copy is made from becoming available",
                || call(router, "DescribeDBSnapshots", &request),
                |status, body| {
                    status == 200 && text(body, "Status") == st::SNAPSHOT_STATUS_AVAILABLE
                },
            )
            .await;
            snapshot
        }
    }
}

/// Take `derivative` of `source` — the call a client makes for the row's level.
async fn take_derivative(
    router: &MultiServiceRouter,
    row: &Row,
    source: &str,
    derivative: &str,
) -> String {
    let (action, request): (&str, Vec<(&str, String)>) = match row.derivative {
        Derivative::SnapshotOfInstance => (
            "CreateDBSnapshot",
            params![
                "DBInstanceIdentifier" => source,
                "DBSnapshotIdentifier" => derivative,
            ]
            .to_vec(),
        ),
        Derivative::CopyOfSnapshot => (
            "CopyDBSnapshot",
            params![
                "SourceDBSnapshotIdentifier" => source,
                "TargetDBSnapshotIdentifier" => derivative,
            ]
            .to_vec(),
        ),
        Derivative::SnapshotOfCluster => (
            "CreateDBClusterSnapshot",
            params![
                "DBClusterIdentifier" => source,
                "DBClusterSnapshotIdentifier" => derivative,
            ]
            .to_vec(),
        ),
    };
    expect_ok(row.case, call(router, action, &request).await)
}

/// ONE read of `derivative` — the reporting call a client's poll loop makes first.
async fn read_derivative(
    router: &MultiServiceRouter,
    row: &Row,
    derivative: &str,
) -> (u16, String) {
    match row.derivative {
        Derivative::SnapshotOfCluster => {
            call(
                router,
                "DescribeDBClusterSnapshots",
                &params!["DBClusterSnapshotIdentifier" => derivative],
            )
            .await
        }
        Derivative::SnapshotOfInstance | Derivative::CopyOfSnapshot => {
            call(
                router,
                "DescribeDBSnapshots",
                &params!["DBSnapshotIdentifier" => derivative],
            )
            .await
        }
    }
}

/// Rule: a resource provisioned from a source that has been settled for longer than a span is
/// reported in its terminal status by the FIRST read after its create — the span it was owed
/// runs from the readiness of the source it waited on, not from the call that asked for it —
/// so a client driving the chain pays no poll interval of its own for a derived level.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_derivative_of_a_settled_source_is_terminal_at_its_first_read() {
    for row in ROWS {
        // One emulator per row, so no row can see another's resources.
        let (router, _engine) = emulator();
        let source = settled_source(&router, row).await;

        // The warm-up derivative, polled to its terminal status: this loop cannot end before
        // the span the source owes its derivatives has elapsed, which is what makes the single
        // read below an assertion about the RULE and not about how fast the host runs.
        take_derivative(&router, row, &source, row.warm_up).await;
        let warm_up = row.warm_up;
        let (_settled, _polls) = poll_until(
            row.case,
            "the warm-up derivative becoming available",
            || read_derivative(&router, row, warm_up),
            |status, body| status == 200 && text(body, "Status") == st::SNAPSHOT_STATUS_AVAILABLE,
        )
        .await;

        // And now the row's own derivative, read exactly ONCE.
        take_derivative(&router, row, &source, row.read_once).await;
        let (status, body) = read_derivative(&router, row, row.read_once).await;
        assert_eq!(
            status, 200,
            "case {:?}: the first read of the derivative must be served, got HTTP {status} \
             with {body}",
            row.case
        );
        let reported = text(&body, "Status");
        assert_eq!(
            reported,
            st::SNAPSHOT_STATUS_AVAILABLE,
            "case {:?}: the first read after the create must report {:?} for a derivative of a \
             source settled longer ago than a span, got {reported:?} in {body}",
            row.case,
            st::SNAPSHOT_STATUS_AVAILABLE
        );
    }
}

/// Rule: an export task's progression is charged from the call that started it, so the read a
/// client issues straight after `StartExportTask` reports a status the task is still under way
/// in; the clock then takes it to `COMPLETE` with all of its progress and an end time, and
/// every object the export wrote is in the destination bucket at that instant.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_export_task_is_under_way_at_its_first_read_and_settles_with_its_objects_written() {
    const INSTANCE: &str = "emu-cost-export-source";
    const SNAPSHOT: &str = "emu-cost-export-snapshot";
    const TASK: &str = "emu-cost-export-task";
    const BUCKET: &str = "emu-cost-export-bucket";
    const PREFIX: &str = "exports";
    let case = "the export of a settled DB snapshot";

    let (router, _engine) = emulator();
    expect_ok(
        case,
        call(
            &router,
            "CreateDBInstance",
            &params![
                "DBInstanceIdentifier" => INSTANCE,
                "Engine" => "mysql",
                "DBInstanceClass" => "db.t3.micro",
                "AllocatedStorage" => 20,
                "MasterUsername" => MASTER_USER,
                "MasterUserPassword" => MASTER_PASSWORD,
            ],
        )
        .await,
    );
    let describe_instance = params!["DBInstanceIdentifier" => INSTANCE];
    poll_until(
        case,
        "the source DB instance becoming available",
        || call(&router, "DescribeDBInstances", &describe_instance),
        |status, body| {
            status == 200 && text(body, "DBInstanceStatus") == st::DB_INSTANCE_STATUS_AVAILABLE
        },
    )
    .await;
    expect_ok(
        case,
        call(
            &router,
            "CreateDBSnapshot",
            &params![
                "DBInstanceIdentifier" => INSTANCE,
                "DBSnapshotIdentifier" => SNAPSHOT,
            ],
        )
        .await,
    );
    let describe_snapshot = params!["DBSnapshotIdentifier" => SNAPSHOT];
    let (settled_snapshot, _polls) = poll_until(
        case,
        "the exported DB snapshot becoming available",
        || call(&router, "DescribeDBSnapshots", &describe_snapshot),
        |status, body| status == 200 && text(body, "Status") == st::SNAPSHOT_STATUS_AVAILABLE,
    )
    .await;
    let source_arn = text(&settled_snapshot, "DBSnapshotArn");

    // The destination, each part held by the service that owns it.
    create_bucket(&router, BUCKET, REGION).await;
    let key_id = kms(&router)
        .create_key()
        .description("the export's encryption key")
        .send()
        .await
        .expect("the emulated KMS creates the export key")
        .key_metadata()
        .map(|metadata| metadata.key_id().to_string())
        .expect("the created key reports its id");
    let role_arn = role(
        &router,
        "emu-cost-export-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        Some(export_role_policy(BUCKET)),
    )
    .await;

    let started = expect_ok(
        case,
        call(
            &router,
            "StartExportTask",
            &params![
                "ExportTaskIdentifier" => TASK,
                "SourceArn" => source_arn,
                "S3BucketName" => BUCKET,
                "S3Prefix" => PREFIX,
                "IamRoleArn" => role_arn,
                "KmsKeyId" => key_id,
            ],
        )
        .await,
    );
    let accepted = text(&started, "Status");
    assert!(
        UNDER_WAY.contains(&accepted.as_str()),
        "case {case:?}: an accepted export reports a status it is still under way in \
         ({UNDER_WAY:?}), got {accepted:?} in {started}"
    );

    // The FIRST read a polling client makes: the task has not stopped, and it reports neither
    // the progress nor the end time a finished export reports.
    let first = expect_ok(
        case,
        call(
            &router,
            "DescribeExportTasks",
            &params!["ExportTaskIdentifier" => TASK],
        )
        .await,
    );
    let reported = text(&first, "Status");
    assert!(
        UNDER_WAY.contains(&reported.as_str()),
        "case {case:?}: the read issued straight after the start must report a status the \
         export is still under way in ({UNDER_WAY:?}), got {reported:?} in {first}"
    );
    let progress = text(&first, "PercentProgress");
    assert_ne!(
        progress,
        st::COMPLETE_PERCENT_PROGRESS.to_string(),
        "case {case:?}: an export still under way has not exported all of its source, got \
         PercentProgress {progress:?} in {first}"
    );
    assert_eq!(
        optional_text(&first, "TaskEndTime"),
        None,
        "case {case:?}: an export that has not stopped carries no end time, got {first}"
    );

    // And the clock takes it to the terminal status a client polls for.
    let describe_task = params!["ExportTaskIdentifier" => TASK];
    let (settled, _polls) = poll_until(
        case,
        "the export task reaching a status it has stopped in",
        || call(&router, "DescribeExportTasks", &describe_task),
        |status, body| status == 200 && STOPPED.contains(&text(body, "Status").as_str()),
    )
    .await;
    let status = text(&settled, "Status");
    assert_eq!(
        status, "COMPLETE",
        "case {case:?}: an export that was performed stops at \"COMPLETE\", got {status:?} in \
         {settled}"
    );
    assert_eq!(
        text(&settled, "PercentProgress"),
        st::COMPLETE_PERCENT_PROGRESS.to_string(),
        "case {case:?}: a completed export reports all of its progress, got {settled}"
    );
    assert!(
        optional_text(&settled, "TaskEndTime").is_some(),
        "case {case:?}: an export that has stopped reports when it stopped, got {settled}"
    );
    assert_eq!(
        optional_text(&settled, "FailureCause"),
        None,
        "case {case:?}: an export that completed carries no failure cause, got {settled}"
    );

    // The objects are in the bucket at the instant that status is reported: the two files an
    // export writes about itself, and a Parquet part for a table the source's storage holds.
    // A snapshot of a freshly created MySQL instance carries the server's own stored schema,
    // so its tables are what this export wrote.
    let under = format!("{PREFIX}/{TASK}/");
    let keys: Vec<String> = s3(&router)
        .list_objects_v2()
        .bucket(BUCKET)
        .prefix(&under)
        .send()
        .await
        .expect("Amazon S3 lists the destination bucket")
        .contents()
        .iter()
        .filter_map(|object| object.key().map(str::to_string))
        .collect();
    assert!(
        keys.contains(&format!("{under}export_info_{TASK}.json")),
        "case {case:?}: a completed export writes the file that says what it exported under \
         {under}, got {keys:?}"
    );
    assert!(
        keys.iter()
            .any(|key| key.starts_with(&format!("{under}export_tables_info_{TASK}_from_1_to_"))),
        "case {case:?}: a completed export writes the per-table file under {under}, got {keys:?}"
    );
    let server_schema = format!("{under}mysql/mysql.");
    assert!(
        keys.iter()
            .any(|key| key.starts_with(&server_schema) && key.ends_with(PARQUET_SUFFIX)),
        "case {case:?}: a completed export writes a Parquet part per exported table, under \
         <prefix>/<task>/<database>/<database>.<table>/, got {keys:?}"
    );
}
