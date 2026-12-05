// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SENTENCE `ModifyDBSnapshot` refuses an unresolvable DB snapshot
//! with.
//!
//! Every call goes over the wire through `db_instances::emulator`, the one mounting helper
//! this test target has, as a real awsQuery form POST, and the snapshot the control row acts
//! on is taken over the wire by `CreateDBSnapshot` — so every assertion reads an answer this
//! emulator computed from its own store.
//!
//! The rule under test: Amazon RDS words `DBSnapshotNotFoundFault` per FRONT DOOR — the
//! model fixes no message for the fault, its shape documentation being the error-class
//! statement alone ("DBSnapshotIdentifier doesn't refer to an existing DB snapshot") — and
//! the front door that upgrades a manual DB snapshot's engine version states that the
//! snapshot the request NAMED could not be found: the fixed text `Could not find snapshot
//! with name ` followed by the `DBSnapshotIdentifier` the request carried, in the spelling
//! the caller wrote it in rather than the key the lookup folds it to. The status and the wire
//! code are the model's (`smithy_query` for `ModifyDBSnapshot`: `DBSnapshotNotFoundFault`,
//! `httpError` 404, `awsQueryError` code `DBSnapshotNotFound`).
//!
//! The table spans what the rule generalises over: the FORM the unresolvable reference takes
//! (a bare identifier, an ARN of this Region, an ARN of another Region), its SPELLING (lower
//! case and mixed case, which the lookup folds but the sentence must not), its LENGTH (one
//! character and a long name), and what it names INSTEAD of a snapshot (the source DB
//! instance's own identifier). The control row upgrades a snapshot that IS stored, so the
//! rows above fail for absence rather than because this front door refuses everything.
//!
//! The second test pins the OTHER half of the per-front-door rule: the snapshot front doors
//! that answer the `<type> not found: <id>` form keep it, so the sentence this one answers
//! cannot be turned into a crate-wide rename.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_error, expect_ok, optional_text, text, REGION};
use crate::lifecycle_poll_loops::poll_until;

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The DB instance the snapshot below is taken from, and the release it runs.
const INSTANCE: &str = "emu-mdsnf-postgres";
const ENGINE: &str = "postgres";
const ENGINE_VERSION: &str = "15.13";

/// The snapshot the control row upgrades, and a later release of the same engine to move it
/// to — both builds this service publishes for that engine (`DescribeDBEngineVersions`).
const SNAPSHOT: &str = "emu-mdsnf-snap";
const LATER_VERSION: &str = "16.9";

/// The canonical account id every generated emulator presents, which the ARN rows are
/// written against.
const ACCOUNT: &str = "000000000000";

/// The wire error `<Code>` of `DBSnapshotNotFoundFault`: the shape's `awsQueryError` code,
/// which drops the `Fault` suffix (`smithy_query`: `DBSnapshotNotFound`).
const SNAPSHOT_NOT_FOUND: &str = "DBSnapshotNotFound";

/// The fixed text of the sentence this front door refuses an unresolvable snapshot with.
const NOT_FOUND_FIXED_TEXT: &str = "Could not find snapshot with name ";

/// The sentence `ModifyDBSnapshot` answers for the snapshot `named`.
fn upgrade_not_found(named: &str) -> String {
    format!("{NOT_FOUND_FIXED_TEXT}{named}")
}

/// The sentence the snapshot front doors that word the fault the OTHER way answer: the
/// `<type> not found: <id>` form.
fn report_not_found(named: &str) -> String {
    format!("DBSnapshot not found: {named}")
}

/// `ModifyDBSnapshot` naming `snapshot` and asking for `LATER_VERSION`.
async fn upgrade(router: &MultiServiceRouter, snapshot: &str) -> (u16, String) {
    call(
        router,
        "ModifyDBSnapshot",
        &params![
            "DBSnapshotIdentifier" => snapshot,
            "EngineVersion" => LATER_VERSION,
        ],
    )
    .await
}

/// Create [`INSTANCE`], poll it to `available`, take [`SNAPSHOT`] of it and poll that to
/// `available` — both transitions are changes this service's clock owes, so each loop waits
/// for the CONDITION rather than for any span of time.
async fn a_stored_snapshot(router: &MultiServiceRouter) {
    let case = "seed the snapshot the control row upgrades";
    expect_ok(
        case,
        call(
            router,
            "CreateDBInstance",
            &params![
                "DBInstanceIdentifier" => INSTANCE,
                "Engine" => ENGINE,
                "EngineVersion" => ENGINE_VERSION,
                "DBInstanceClass" => "db.t3.micro",
                "AllocatedStorage" => 20,
            ],
        )
        .await,
    );
    let read_instance = params!["DBInstanceIdentifier" => INSTANCE];
    poll_until(
        case,
        "the DB instance reaching available",
        || call(router, "DescribeDBInstances", &read_instance),
        |status, body| {
            status == 200 && optional_text(body, "DBInstanceStatus").as_deref() == Some("available")
        },
    )
    .await;
    expect_ok(
        case,
        call(
            router,
            "CreateDBSnapshot",
            &params![
                "DBInstanceIdentifier" => INSTANCE,
                "DBSnapshotIdentifier" => SNAPSHOT,
            ],
        )
        .await,
    );
    let read_snapshot = params!["DBSnapshotIdentifier" => SNAPSHOT];
    poll_until(
        case,
        "the DB snapshot reaching available",
        || call(router, "DescribeDBSnapshots", &read_snapshot),
        |status, body| {
            status == 200 && optional_text(body, "Status").as_deref() == Some("available")
        },
    )
    .await;
}

#[tokio::test]
async fn the_upgrade_words_an_unresolvable_snapshot_as_the_service_does() {
    let router = emulator();
    a_stored_snapshot(&router).await;

    for (named, identifier) in [
        ("a snapshot never taken", "emu-mdsnf-never".to_string()),
        (
            "the same name in mixed case, which the lookup folds",
            "EMU-MDSNF-Never-Mixed".to_string(),
        ),
        ("a one-character identifier", "x".to_string()),
        (
            "a long identifier",
            format!("emu-mdsnf-{}", "absent-snapshot-".repeat(4)),
        ),
        (
            "the source DB instance's own identifier",
            INSTANCE.to_string(),
        ),
        (
            "an ARN of this Region naming no snapshot",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:emu-mdsnf-absent"),
        ),
        (
            "an ARN of another Region naming the stored snapshot",
            format!("arn:aws:rds:eu-west-1:{ACCOUNT}:snapshot:{SNAPSHOT}"),
        ),
    ] {
        let refused = expect_error(
            named,
            upgrade(&router, &identifier).await,
            404,
            SNAPSHOT_NOT_FOUND,
        );
        let message = text(&refused, "Message");
        assert_eq!(
            message,
            upgrade_not_found(&identifier),
            "case {named:?}: expected {:?}, got {message:?}",
            upgrade_not_found(&identifier)
        );
    }

    // The control: the snapshot this region DOES hold is upgraded, so the rows above are
    // refused for absence rather than because this front door refuses every request.
    let answered = expect_ok("the stored snapshot is upgraded", upgrade(&router, SNAPSHOT).await);
    let reported = text(&answered, "EngineVersion");
    assert_eq!(
        reported, LATER_VERSION,
        "case \"the stored snapshot is upgraded\": expected the release the upgrade asked \
         for, got {reported:?} in {answered}"
    );
}

#[tokio::test]
async fn the_reporting_snapshot_front_doors_keep_their_own_not_found_sentence() {
    let router = emulator();

    // The front doors that word this fault the other way: the report of a snapshot, the
    // report of its attributes and its deletion. Each is driven on identifiers of its own so
    // no row can pass on a value baked into a handler.
    for (action, identifier) in [
        ("DescribeDBSnapshots", "emu-mdsnf-no-report"),
        ("DescribeDBSnapshotAttributes", "emu-mdsnf-no-attributes"),
        ("DeleteDBSnapshot", "emu-mdsnf-no-deletion"),
        ("DescribeDBSnapshots", "EMU-MDSNF-No-Report-Mixed"),
    ] {
        let case = format!("{action} of the absent {identifier}");
        let refused = expect_error(
            &case,
            call(
                &router,
                action,
                &params!["DBSnapshotIdentifier" => identifier],
            )
            .await,
            404,
            SNAPSHOT_NOT_FOUND,
        );
        let message = text(&refused, "Message");
        assert_eq!(
            message,
            report_not_found(identifier),
            "case {case:?}: expected {:?}, got {message:?}",
            report_not_found(identifier)
        );
    }
}
