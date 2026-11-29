// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `ModifyDBSnapshot`, the operation that upgrades a manual DB
//! snapshot's engine version.
//!
//! Every call goes over the wire through `db_instances::emulator`, the one mounting helper
//! this test target has, as a real awsQuery form POST. The snapshots the calls act on are
//! taken over the wire too, by `CreateDBSnapshot` and by an instance's own automated backup,
//! so every assertion reads state this emulator computed.
//!
//! The rule under test: `ModifyDBSnapshot` "updates a manual DB snapshot with a new engine
//! version", and `EngineVersion` is "the engine version to UPGRADE the DB snapshot to" — so
//! the only target it serves is a LATER release of that snapshot's own engine than the
//! release the snapshot records. A target that is no later release — an earlier build, an
//! earlier major version, or the build the snapshot already carries — is refused with the
//! Query API's `InvalidParameterCombination` at HTTP 400, in the sentence Amazon RDS words
//! that refusal with, and leaves the snapshot's `EngineVersion` and its `Status` exactly as
//! they stood. A target that IS a later release is applied: the snapshot reports the new
//! version, carries the status it has while the upgrade is outstanding, and the clock puts it
//! back to `available`.
//!
//! The tables span what the rule generalises over: the snapshot's own engine (the two engine
//! families whose releases are numbered differently), the DIRECTION and DISTANCE of the move
//! (an earlier minor, an earlier major, the same build, a later minor and a later major), the
//! FORM the target takes (a full release and a bare major version, which resolves to that
//! family's own build), and the snapshot's state (one the service took for an instance's
//! automated backups, which is no manual snapshot at all).

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{
    call, emulator, expect_error, expect_ok, optional_text, subtrees, text, REGION,
};
use crate::lifecycle_poll_loops::poll_until;

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// One engine the table below is replayed against: an instance of `engine` created at
/// `engine_version`, which is the release every snapshot of it records.
///
/// The versions are releases this service PUBLISHES for that engine
/// (`DescribeDBEngineVersions`, the catalogue in
/// `crate::ops::describe_db_engine_versions::CATALOG`), so each row names a build a client
/// could really have pinned — and the two engines number their releases differently
/// (`15.13` against `8.0.30`), which is why the rule is exercised on both.
struct EngineCase {
    case: &'static str,
    instance: &'static str,
    engine: &'static str,
    engine_version: &'static str,
    /// The targets refused, each with the value the request carries.
    refused: &'static [(&'static str, &'static str)],
    /// The targets served, each with the value the request carries and the release the
    /// snapshot must report afterwards — the same string for a full release, and the family's
    /// own build for a bare major version, which is why this is read as a PREFIX of the
    /// reported release.
    served: &'static [(&'static str, &'static str, &'static str)],
}

const ENGINE_CASES: &[EngineCase] = &[
    EngineCase {
        case: "a PostgreSQL snapshot",
        instance: "emu-mds-postgres",
        engine: "postgres",
        engine_version: "15.13",
        refused: &[
            ("an earlier build of the same major version", "15.12"),
            ("the build the snapshot already carries", "15.13"),
            ("a build of an earlier major version", "13.22"),
        ],
        served: &[
            ("a later build of the same major version", "15.14", "15.14"),
            ("a build of a later major version", "16.9", "16.9"),
            // A bare major version resolves to that family's own build, so what the
            // snapshot reports is a release of 17 rather than the string the request sent.
            ("a later major version named on its own", "17", "17."),
        ],
    },
    EngineCase {
        case: "a MySQL snapshot",
        instance: "emu-mds-mysql",
        engine: "mysql",
        engine_version: "8.0.30",
        refused: &[
            ("an earlier build of the same major version", "8.0.25"),
            ("the build the snapshot already carries", "8.0.30"),
        ],
        served: &[
            ("a later build of the same major version", "8.0.40", "8.0.40"),
            ("a build of a later major version", "8.4.3", "8.4.3"),
        ],
    },
];

/// Create the DB instance of `row` at its own engine version and poll it to `available`.
async fn available_instance(router: &MultiServiceRouter, row: &EngineCase) {
    expect_ok(
        row.case,
        call(
            router,
            "CreateDBInstance",
            &params![
                "DBInstanceIdentifier" => row.instance,
                "Engine" => row.engine,
                "EngineVersion" => row.engine_version,
                "DBInstanceClass" => "db.t3.micro",
                "AllocatedStorage" => 20,
            ],
        )
        .await,
    );
    let read = params!["DBInstanceIdentifier" => row.instance];
    poll_until(
        row.case,
        "the DB instance reaching available",
        || call(router, "DescribeDBInstances", &read),
        |status, body| {
            status == 200 && optional_text(body, "DBInstanceStatus").as_deref() == Some("available")
        },
    )
    .await;
}

/// Take a snapshot of `instance` under `snapshot`, without waiting for it.
async fn take_a_snapshot(router: &MultiServiceRouter, case: &str, instance: &str, snapshot: &str) {
    expect_ok(
        case,
        call(
            router,
            "CreateDBSnapshot",
            &params![
                "DBInstanceIdentifier" => instance,
                "DBSnapshotIdentifier" => snapshot,
            ],
        )
        .await,
    );
}

/// The `<DBSnapshot>` of `snapshot`, polled for until it reports `available`: being taken is
/// a change the clock owes, so the loop waits for the CONDITION rather than for any span of
/// time.
async fn available_snapshot(router: &MultiServiceRouter, case: &str, snapshot: &str) -> String {
    let read = params!["DBSnapshotIdentifier" => snapshot];
    let (body, _) = poll_until(
        case,
        "the DB snapshot reaching available",
        || call(router, "DescribeDBSnapshots", &read),
        |status, body| {
            status == 200 && optional_text(body, "Status").as_deref() == Some("available")
        },
    )
    .await;
    body
}

/// `DescribeDBSnapshots` for `snapshot`, as the `(EngineVersion, Status)` it reports.
async fn reported(router: &MultiServiceRouter, case: &str, snapshot: &str) -> (String, String) {
    let body = expect_ok(
        case,
        call(
            router,
            "DescribeDBSnapshots",
            &params!["DBSnapshotIdentifier" => snapshot],
        )
        .await,
    );
    (text(&body, "EngineVersion"), text(&body, "Status"))
}

/// `ModifyDBSnapshot(DBSnapshotIdentifier=snapshot, EngineVersion=target)`.
async fn modify(
    router: &MultiServiceRouter,
    snapshot: &str,
    target: &str,
) -> (u16, String) {
    call(
        router,
        "ModifyDBSnapshot",
        &params![
            "DBSnapshotIdentifier" => snapshot,
            "EngineVersion" => target,
        ],
    )
    .await
}

/// The refusal sentence Amazon RDS words a target that is no upgrade with: its fixed text,
/// the release the snapshot records and the release the request named.
fn no_upgrade_sentence(from: &str, to: &str) -> String {
    format!("You can't upgrade the DB snapshot from the engine version {from} to {to}.")
}

#[tokio::test]
async fn a_target_that_is_no_later_release_is_refused_and_changes_nothing() {
    for row in ENGINE_CASES {
        // Each row gets its own emulator, so one row's snapshots cannot be read as another's.
        let router = emulator();
        available_instance(&router, row).await;
        // Every snapshot of the row is taken FIRST and polled afterwards: each is one change
        // the clock owes, and they are owed at the same instant, so the row waits once.
        let snapshots: Vec<String> = (0..row.refused.len())
            .map(|at| format!("{}-refused-{at}", row.instance))
            .collect();
        for snapshot in &snapshots {
            take_a_snapshot(&router, row.case, row.instance, snapshot).await;
        }
        for snapshot in &snapshots {
            available_snapshot(&router, row.case, snapshot).await;
        }

        for ((named, target), snapshot) in row.refused.iter().zip(&snapshots) {
            let case = format!("{} — {named}", row.case);
            let refused = expect_error(
                &case,
                modify(&router, snapshot, target).await,
                400,
                "InvalidParameterCombination",
            );
            assert_eq!(
                text(&refused, "Message"),
                no_upgrade_sentence(row.engine_version, target),
                "case {case:?}: expected the sentence a refused snapshot upgrade carries, \
                 got {refused}"
            );
            // A refused call wrote nothing: the snapshot still records the release it was
            // taken at and is still available to be restored.
            let after = reported(&router, &case, snapshot).await;
            assert_eq!(
                (after.0.as_str(), after.1.as_str()),
                (row.engine_version, "available"),
                "case {case:?}: a refused upgrade must leave the snapshot as it stood, \
                 got {after:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_later_release_is_applied_and_reported_by_the_describe() {
    for row in ENGINE_CASES {
        let router = emulator();
        available_instance(&router, row).await;
        let snapshots: Vec<String> = (0..row.served.len())
            .map(|at| format!("{}-served-{at}", row.instance))
            .collect();
        for snapshot in &snapshots {
            take_a_snapshot(&router, row.case, row.instance, snapshot).await;
        }
        for snapshot in &snapshots {
            available_snapshot(&router, row.case, snapshot).await;
        }

        for ((named, target, expected), snapshot) in row.served.iter().zip(&snapshots) {
            let case = format!("{} — {named}", row.case);
            let answered = expect_ok(&case, modify(&router, snapshot, target).await);
            let envelope = subtrees(&answered, "DBSnapshot")
                .into_iter()
                .next()
                .unwrap_or_else(|| panic!("case {case:?}: the answer must carry the snapshot"));
            let version = text(&envelope, "EngineVersion");
            assert!(
                version.starts_with(expected),
                "case {case:?}: expected the upgraded snapshot to report a release of \
                 {expected:?}, got {version:?} in {answered}"
            );
            // The upgrade is work the snapshot has to go through, so it leaves `available`
            // for as long as that work is outstanding — and the clock puts it back.
            assert_eq!(
                text(&envelope, "Status"),
                "upgrading",
                "case {case:?}: expected the status of a snapshot being upgraded, \
                 got {answered}"
            );
            let settled = available_snapshot(&router, &case, snapshot).await;
            assert_eq!(
                text(&settled, "EngineVersion"),
                version,
                "case {case:?}: the describe must report the release the upgrade wrote, \
                 got {settled}"
            );
        }
    }
}

#[tokio::test]
async fn the_operation_refuses_what_it_cannot_resolve_or_upgrade() {
    let case = "what the operation cannot resolve";
    let router = emulator();
    let row = &ENGINE_CASES[0];
    available_instance(&router, row).await;
    take_a_snapshot(&router, case, row.instance, "emu-mds-guards").await;
    let described = available_snapshot(&router, case, "emu-mds-guards").await;
    let arn = text(&described, "DBSnapshotArn");

    // An identifier that names no snapshot of this Region is the modelled 404, whichever
    // form it takes — a name nothing was ever taken under, the source instance's own
    // identifier, and an ARN of another Region.
    for (named, identifier) in [
        ("a snapshot never taken", "emu-mds-never".to_string()),
        ("the source DB instance's identifier", row.instance.to_string()),
        ("an ARN naming another Region", arn.replace(REGION, "eu-west-1")),
    ] {
        let refused = expect_error(
            named,
            modify(&router, &identifier, "16.9").await,
            404,
            // The wire code is the shape's `awsQueryError` code, which drops the `Fault`
            // suffix (`smithy_query`: `DBSnapshotNotFound`).
            "DBSnapshotNotFound",
        );
        assert!(
            text(&refused, "Message").contains(&identifier),
            "case {named:?}: the refusal must name the snapshot it did not find, got {refused}"
        );
    }

    // A target this service publishes no release for names no version of the engine at all,
    // which is the Query API's refusal for members that cannot hold together: the snapshot's
    // engine and that version.
    for (named, target) in [
        ("a version of another engine", "8.0.40"),
        ("a version nothing publishes", "99.9"),
    ] {
        expect_error(
            named,
            modify(&router, "emu-mds-guards", target).await,
            400,
            "InvalidParameterCombination",
        );
    }

    // An option group that resolves to nothing names no option group at all, and this
    // operation models no fault for it: the Query API's parameter-value refusal, in the
    // sentence this service words a missing option group with.
    let refused = expect_error(
        "an option group that was never created",
        call(
            &router,
            "ModifyDBSnapshot",
            &params![
                "DBSnapshotIdentifier" => "emu-mds-guards",
                "OptionGroupName" => "emu-mds-absent-group",
            ],
        )
        .await,
        400,
        "InvalidParameterValue",
    );
    assert_eq!(
        text(&refused, "Message"),
        "Specified OptionGroupName: emu-mds-absent-group not found.",
        "the refusal must name the option group it did not find, got {refused}"
    );

    // Every refusal above left the snapshot as it stood.
    let after = reported(&router, case, "emu-mds-guards").await;
    assert_eq!(
        (after.0.as_str(), after.1.as_str()),
        (row.engine_version, "available"),
        "case {case:?}: a refused call must write nothing, got {after:?}"
    );

    // An option group that DOES resolve is identified with the snapshot, which the describe
    // reports: the member the request carried is state, not an answer of its own.
    expect_ok(
        "an option group of the snapshot's own engine family",
        call(
            &router,
            "CreateOptionGroup",
            &params![
                "OptionGroupName" => "emu-mds-group",
                "EngineName" => row.engine,
                "MajorEngineVersion" => "15",
                "OptionGroupDescription" => "the modify-snapshot suite's option group",
            ],
        )
        .await,
    );
    let answered = expect_ok(
        "the option group identified with the snapshot",
        call(
            &router,
            "ModifyDBSnapshot",
            &params![
                "DBSnapshotIdentifier" => "emu-mds-guards",
                "OptionGroupName" => "emu-mds-group",
            ],
        )
        .await,
    );
    assert_eq!(
        text(&answered, "OptionGroupName"),
        "emu-mds-group",
        "the answer must report the option group the call identified, got {answered}"
    );
    let read_back = expect_ok(
        case,
        call(
            &router,
            "DescribeDBSnapshots",
            &params!["DBSnapshotIdentifier" => "emu-mds-guards"],
        )
        .await,
    );
    assert_eq!(
        text(&read_back, "OptionGroupName"),
        "emu-mds-group",
        "the describe must report the option group the modify stored, got {read_back}"
    );
}

#[tokio::test]
async fn a_snapshot_whose_state_does_not_allow_an_upgrade_is_refused() {
    let case = "a snapshot whose state does not allow an upgrade";
    let router = emulator();
    // `BackupRetentionPeriod` above zero keeps automated backups, which is what gives this
    // instance a snapshot the SERVICE took rather than one a caller asked for.
    expect_ok(
        case,
        call(
            &router,
            "CreateDBInstance",
            &params![
                "DBInstanceIdentifier" => "emu-mds-state",
                "Engine" => "postgres",
                "EngineVersion" => "15.13",
                "DBInstanceClass" => "db.t3.micro",
                "AllocatedStorage" => 20,
                "BackupRetentionPeriod" => 1,
            ],
        )
        .await,
    );
    let read = params!["DBInstanceIdentifier" => "emu-mds-state"];
    poll_until(
        case,
        "the DB instance reaching available",
        || call(&router, "DescribeDBInstances", &read),
        |status, body| {
            status == 200 && optional_text(body, "DBInstanceStatus").as_deref() == Some("available")
        },
    )
    .await;

    // A snapshot the SERVICE took for the instance's automated backups is not the account's
    // to upgrade: this operation updates a MANUAL DB snapshot. Which snapshot that is, and
    // when it exists, is the clock's — so the suite reads for the CONDITION rather than
    // assuming any span has passed.
    let automated_read = params![
        "DBInstanceIdentifier" => "emu-mds-state",
        "SnapshotType" => "automated",
    ];
    let (automated, _) = poll_until(
        case,
        "the instance's automated snapshot being taken",
        || call(&router, "DescribeDBSnapshots", &automated_read),
        |status, body| status == 200 && !subtrees(body, "DBSnapshot").is_empty(),
    )
    .await;
    let taken_by_the_service = text(&automated, "DBSnapshotIdentifier");
    let refused = expect_error(
        "a snapshot the service took itself",
        modify(&router, &taken_by_the_service, "16.9").await,
        400,
        "InvalidDBSnapshotState",
    );
    assert!(
        text(&refused, "Message").contains("automated"),
        "the refusal must say the snapshot is an automated one, got {refused}"
    );
}
