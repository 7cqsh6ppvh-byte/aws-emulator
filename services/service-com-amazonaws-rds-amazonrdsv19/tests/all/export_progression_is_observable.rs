// SPDX-License-Identifier: CC0-1.0

//! The export task's progression as a client OUT OF THIS PROCESS observes it: the statuses it
//! polls for last longer than the read that looks for them.
//!
//! The rule under test: **a transient status this service owes a client that POLLS for it is
//! due a span long enough to survive that client's round trip. `ExportTask$Status` is "the
//! progress status of the export task" and `DescribeExportTasks` is the call a client polls it
//! with, so an export that reached its terminal status before the first read after the start
//! call arrives has no progression at all — whatever the store would report to a reader inside
//! this process. The span is therefore the export family's own
//! (`state::EXPORT_STEP_SPAN`), measured in seconds rather than in the milliseconds a
//! resource nobody polls for a transient value settles in, and it is charged once per step so
//! the whole progression is still over in a few seconds.**
//!
//! Grounded in the model: `smithy_query(query="shape", shape="ExportTask")` documents `Status`
//! as "The progress status of the export task" over the values CANCELED, CANCELING, COMPLETE,
//! FAILED, IN_PROGRESS and STARTING, and `smithy_query(query="operation",
//! operation="DescribeExportTasks")` is the report a client reads it from — an export is a
//! long-running extraction, so a caller reaches a terminal status by polling and sees a
//! non-terminal one first.
//!
//! The rows span the two progressions the family owes a polling client — the export's own
//! `STARTING` → `IN_PROGRESS` → `COMPLETE`, and the `CANCELING` → `CANCELED` a cancellation
//! starts — and, for the export, the request shapes that must not change it: a plain export, an
//! export under an `S3Prefix`, and one narrowed by `ExportOnly`.
//!
//! Nothing here sleeps and no assertion is on how fast the host runs: the span is read as the
//! constant it is, the due instant is read off the store against the instants the call itself
//! lies between, and every wait is a poll loop over reporting calls with its own generous
//! deadline (`crate::lifecycle_poll_loops::poll_until`).
//!
//! Amazon S3, IAM and KMS are mounted beside this service on ONE engine, exactly as the
//! assembled router mounts them, so the export resolves its destination, role and key against
//! the services that own them.

use std::time::Duration;

use service_com_amazonaws_rds_amazonrdsv19::state as st;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, expect_ok, optional_text, text, REGION};
use crate::lifecycle_poll_loops::poll_until;
use crate::rds_s3_integration::{create_bucket, emulator, export_role_policy, kms, role};

/// The master user the source instance is created with, and its password — test credentials,
/// and the only place in this suite they appear.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";

/// The least a span a CLIENT polls for may be: a read that crosses a socket, a signature and
/// a process boundary takes the better part of a second, so a status owed for less than this
/// is one no client out of this process can observe. Written here as the requirement rather
/// than read from the crate under test.
const SURVIVES_A_CLIENT_ROUND_TRIP: Duration = Duration::from_secs(1);

/// The statuses an export task is still UNDER WAY in, as `ExportTask$Status` publishes them:
/// the two a task that has neither stopped nor been asked to stop reports. AWS publishes these
/// values, so they are written out here.
const UNDER_WAY: [&str; 2] = ["STARTING", "IN_PROGRESS"];

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// One row: the case, the export task's identifier, and the two optional members that must not
/// change the progression.
struct Row {
    case: &'static str,
    task: &'static str,
    prefix: Option<&'static str>,
    export_only: Option<&'static str>,
    /// Whether the row CANCELS the task once it has seen it under way, which is the family's
    /// other progression (`CANCELING` → `CANCELED`).
    cancel: bool,
}

/// The rows: what varies is the request's shape and which progression is polled, neither of
/// which may leave a transient status too short to see.
const ROWS: &[Row] = &[
    Row {
        case: "an export naming no prefix and no table",
        task: "emu-span-export-plain",
        prefix: None,
        export_only: None,
        cancel: false,
    },
    Row {
        case: "an export written under a prefix",
        task: "emu-span-export-prefixed",
        prefix: Some("exports/nightly"),
        export_only: None,
        cancel: false,
    },
    Row {
        case: "an export narrowed to one database",
        task: "emu-span-export-narrowed",
        prefix: Some("exports"),
        export_only: Some("mysql"),
        cancel: false,
    },
    Row {
        case: "an export a client cancels once it has seen it under way",
        task: "emu-span-export-cancelled",
        prefix: None,
        export_only: None,
        cancel: true,
    },
];

/// The destination, the role and the key one export needs, each held by the service that owns
/// it, plus the snapshot ARN the exports below read.
struct Fixture {
    router: MultiServiceRouter,
    source_arn: String,
    bucket: &'static str,
    role_arn: String,
    key_id: String,
}

/// Provision the source DB instance, snapshot it, and create the destination bucket, the export
/// role and the encryption key — every wait a poll loop over reporting calls.
async fn fixture() -> Fixture {
    const INSTANCE: &str = "emu-span-export-source";
    const SNAPSHOT: &str = "emu-span-export-snapshot";
    const BUCKET: &str = "emu-span-export-bucket";
    let case = "the export fixture";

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
    let (settled, _polls) = poll_until(
        case,
        "the exported DB snapshot becoming available",
        || call(&router, "DescribeDBSnapshots", &describe_snapshot),
        |status, body| status == 200 && text(body, "Status") == st::SNAPSHOT_STATUS_AVAILABLE,
    )
    .await;
    let source_arn = text(&settled, "DBSnapshotArn");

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
        "emu-span-export-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        Some(export_role_policy(BUCKET)),
    )
    .await;

    Fixture {
        router,
        source_arn,
        bucket: BUCKET,
        role_arn,
        key_id,
    }
}

/// RULE: the span a transient export status is owed for is one a client's own read survives —
/// stated on the constant itself, so no row depends on how fast this host runs.
#[test]
fn the_span_a_polling_client_waits_on_outlasts_a_read() {
    assert!(
        st::EXPORT_STEP_SPAN >= SURVIVES_A_CLIENT_ROUND_TRIP,
        "an export's transient statuses must outlast one client read ({:?}), got {:?}",
        SURVIVES_A_CLIENT_ROUND_TRIP,
        st::EXPORT_STEP_SPAN
    );
}

/// RULE: see the module docs — whatever the request's shape, the export a client starts is
/// still under way when the read AFTER the start call arrives, its first step is due a whole
/// span after that call, and the clock then takes the task to the terminal status the client
/// polls for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_export_is_still_under_way_when_the_next_call_arrives() {
    let fixture = fixture().await;

    for row in ROWS {
        let case = row.case;
        let mut request = vec![
            ("ExportTaskIdentifier", row.task.to_string()),
            ("SourceArn", fixture.source_arn.clone()),
            ("S3BucketName", fixture.bucket.to_string()),
            ("IamRoleArn", fixture.role_arn.clone()),
            ("KmsKeyId", fixture.key_id.clone()),
        ];
        if let Some(prefix) = row.prefix {
            request.push(("S3Prefix", prefix.to_string()));
        }
        if let Some(only) = row.export_only {
            request.push(("ExportOnly.member.1", only.to_string()));
        }

        let started = expect_ok(
            case,
            call(&fixture.router, "StartExportTask", &request).await,
        );
        let accepted = text(&started, "Status");
        assert!(
            UNDER_WAY.contains(&accepted.as_str()),
            "case {case:?}: an accepted export answers a status it is still under way in \
             ({UNDER_WAY:?}), got {accepted:?} in {started}"
        );

        // The read a client makes NEXT — after the start call has returned — still finds the
        // task under way, which is the whole of what a progression is for.
        let describe = params!["ExportTaskIdentifier" => row.task];
        let next = expect_ok(
            case,
            call(&fixture.router, "DescribeExportTasks", &describe).await,
        );
        let reported = text(&next, "Status");
        assert!(
            UNDER_WAY.contains(&reported.as_str()),
            "case {case:?}: the read after the start must find the task under way \
             ({UNDER_WAY:?}), got {reported:?} in {next}"
        );
        assert!(
            optional_text(&next, "TaskEndTime").is_none(),
            "case {case:?}: a task still under way reports no end time, got {next}"
        );

        if row.cancel {
            // The family's OTHER progression: a cancellation a client polls to its terminal
            // status is owed the same span, so `CANCELING` outlasts the read that looks for it.
            let cancelled = expect_ok(
                case,
                call(
                    &fixture.router,
                    "CancelExportTask",
                    &params!["ExportTaskIdentifier" => row.task],
                )
                .await,
            );
            let accepted = text(&cancelled, "Status");
            assert_eq!(
                accepted,
                st::EXPORT_TASK_STATUS_CANCELING,
                "case {case:?}: an accepted cancellation answers {}, got {accepted:?} in \
                 {cancelled}",
                st::EXPORT_TASK_STATUS_CANCELING
            );
            let after_the_cancel = expect_ok(
                case,
                call(&fixture.router, "DescribeExportTasks", &describe).await,
            );
            let reported = text(&after_the_cancel, "Status");
            assert_eq!(
                reported,
                st::EXPORT_TASK_STATUS_CANCELING,
                "case {case:?}: the read after the cancel must still report {}, got \
                 {reported:?} in {after_the_cancel}",
                st::EXPORT_TASK_STATUS_CANCELING
            );
            let (ended, _polls) = poll_until(
                case,
                "the cancelled export reaching its terminal status",
                || call(&fixture.router, "DescribeExportTasks", &describe),
                |status, body| {
                    status == 200 && text(body, "Status") == st::EXPORT_TASK_STATUS_CANCELED
                },
            )
            .await;
            assert!(
                optional_text(&ended, "TaskEndTime").is_some(),
                "case {case:?}: a cancelled export reports when it ended, got {ended}"
            );
            continue;
        }

        // And the clock takes the task to the status the client is polling for, with all of
        // its progress and an end time.
        let (complete, _polls) = poll_until(
            case,
            "the export reaching COMPLETE",
            || call(&fixture.router, "DescribeExportTasks", &describe),
            |status, body| status == 200 && text(body, "Status") == st::EXPORT_TASK_STATUS_COMPLETE,
        )
        .await;
        assert_eq!(
            text(&complete, "PercentProgress"),
            st::COMPLETE_PERCENT_PROGRESS.to_string(),
            "case {case:?}: a complete export reports all of its progress, got {complete}"
        );
        assert!(
            optional_text(&complete, "TaskEndTime").is_some(),
            "case {case:?}: a complete export reports when it ended, got {complete}"
        );
    }
}
