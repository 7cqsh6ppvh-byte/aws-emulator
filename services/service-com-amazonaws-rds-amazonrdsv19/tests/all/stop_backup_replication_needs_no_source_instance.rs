// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ONE thing `StopDBInstanceAutomatedBackupsReplication` resolves:
//! the replication of automated backups INTO the Region the call was made to, read off the
//! request's `SourceDBInstanceArn` alone.
//!
//! The rule under test: an operation that acts on a relationship the Region of the call holds
//! resolves that relationship and nothing else, so the presence or absence of the other
//! resource the request only NAMES changes no answer — a request that names a relationship
//! this Region holds is served, and one that names none is refused the state the relationship's
//! absence is, `InvalidDBInstanceStateFault` (awsQuery code `InvalidDBInstanceState`, HTTP
//! 400), worded over the ARN the request carried.
//!
//! Two sides of that one rule are what the tests below pin, each a case no sibling suite can
//! state:
//!
//! * a replication in force is STOPPED even though the source DB instance its ARN names has
//!   since been deleted — the destination Region's record is what the stop acts on, so nothing
//!   about the source instance is read;
//! * a Region that DOES hold replications still refuses an ARN that names none of them,
//!   whether that ARN names an instance that never existed or one that exists and replicates
//!   into another Region, and the replications it holds survive the refusals.
//!
//! Every call goes over the wire through `db_instances::emulator`, as a real awsQuery form
//! POST carrying the SigV4 credential scope the router keys on — each call signed for the
//! Region it belongs to, which is what makes a source Region and a destination Region two
//! Regions of one emulator — and the assertions read the XML the emulator answers with.
//!
//! Nothing here waits out a span: every state a transition this service owes leads to is
//! reached by polling a REPORTING call through `lifecycle_poll_loops::poll_until`.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instance_automated_backup_replication::{
    available_instance, describe_backups_of, start_replication, stop_replication, the_backup,
};
use crate::db_instances::{call_in, emulator, expect_error, expect_ok, optional_text, text};
use crate::lifecycle_poll_loops::poll_until;

/// The account id every generated emulator presents, which the ARN forms below are built with.
const ACCOUNT: &str = "000000000000";

/// The `awsQueryError` code of `InvalidDBInstanceStateFault`, as the model publishes it.
const INVALID_STATE: &str = "InvalidDBInstanceState";

/// The status a replicated automated backup reports once it has its first snapshot.
const ACTIVE: &str = "active";

/// The status it reports "after backup replication is stopped".
const RETAINED: &str = "retained";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// A DB instance ARN of this service's own form, as `SourceDBInstanceArn` documents one
/// (`arn:aws:rds:us-west-2:123456789012:db:mydatabase`).
fn db_instance_arn(region: &str, identifier: &str) -> String {
    format!("arn:aws:rds:{region}:{ACCOUNT}:db:{identifier}")
}

/// The sentence a stop that names no replication into the Region of the call is refused with:
/// fixed text around the one variable part, the request's `SourceDBInstanceArn`.
fn not_replicating(source_arn: &str) -> String {
    format!("DB Instance {source_arn} is not replicating to the current region.")
}

/// Start a replication of `source_arn`'s backups into `destination` and poll them to `active`,
/// so the stop under test acts on a replication fully in force.
async fn replication_in_force(
    router: &MultiServiceRouter,
    case: &str,
    destination: &str,
    source_arn: &str,
    resource_id: &str,
) {
    expect_ok(
        case,
        start_replication(router, destination, source_arn, &[]).await,
    );
    poll_until(
        case,
        "the replicated backups reaching active",
        || describe_backups_of(router, destination, resource_id),
        |status, body| status == 200 && optional_text(body, "Status").as_deref() == Some(ACTIVE),
    )
    .await;
}

/// `DeleteDBInstance` in `region`, polled until that Region reports the instance no more — the
/// removal being a transition the clock owes rather than one the call completes.
async fn delete_instance(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    identifier: &str,
) {
    expect_ok(
        case,
        call_in(
            router,
            region,
            "DeleteDBInstance",
            &params![
                "DBInstanceIdentifier" => identifier,
                "SkipFinalSnapshot" => true,
                "DeleteAutomatedBackups" => true,
            ],
        )
        .await,
    );
    let describe = params!["DBInstanceIdentifier" => identifier];
    poll_until(
        case,
        &format!("{identifier} being gone from {region}"),
        || call_in(router, region, "DescribeDBInstances", &describe),
        |status, _| status == 404,
    )
    .await;
}

/// RULE: the stop resolves the replication of the Region of the call and nothing else, so a
/// replication in force is served even when the source DB instance its ARN names no longer
/// exists — and the backups it had taken are retained by the Region that held it.
#[tokio::test]
async fn a_stop_serves_a_replication_whose_source_instance_is_gone() {
    let router = emulator();
    let source_region = "us-west-2";
    let destination = "us-east-1";
    let identifier = "emu-stop-needs-no-src";

    let case = "a replication whose source instance is then deleted";
    let (resource_id, source_arn) =
        available_instance(&router, case, source_region, identifier, "postgres", 1).await;
    replication_in_force(&router, case, destination, &source_arn, &resource_id).await;
    delete_instance(&router, case, source_region, identifier).await;

    let stopped = expect_ok(case, stop_replication(&router, destination, &source_arn).await);
    assert_eq!(
        text(&the_backup(case, &stopped), "Status"),
        RETAINED,
        "case {case:?}: the stop must serve and retain the backups it had taken, got {stopped}"
    );
    let reported = expect_ok(
        case,
        describe_backups_of(&router, destination, &resource_id).await,
    );
    assert_eq!(
        text(&the_backup(case, &reported), "Status"),
        RETAINED,
        "case {case:?}: the destination Region keeps reporting the retained backups, got \
         {reported}"
    );

    // And the second stop of the same ARN, the replication now gone, is the refusal — the one
    // answer for "nothing to stop here", whatever became of the source instance.
    let case = "a repeat stop after the source instance was deleted";
    let refused = expect_error(
        case,
        stop_replication(&router, destination, &source_arn).await,
        400,
        INVALID_STATE,
    );
    assert_eq!(
        text(&refused, "Message"),
        not_replicating(&source_arn),
        "case {case:?}: the refusal must name the ARN the request carried, got {refused}"
    );
}

/// RULE (the other side): a Region that holds replications of its own still refuses an ARN
/// that names none of them — an instance that never existed as much as one that exists and
/// replicates elsewhere — and the replications it does hold are untouched by those refusals.
#[tokio::test]
async fn a_region_holding_replications_refuses_an_arn_that_names_none_of_them() {
    let router = emulator();
    let destination = "eu-west-1";

    // What this Region DOES hold: one replication in force, from an instance in another Region.
    let case = "the replication this Region holds";
    let (held_id, held) = available_instance(
        &router,
        case,
        "us-west-2",
        "emu-stop-needs-no-src-held",
        "mysql",
        2,
    )
    .await;
    replication_in_force(&router, case, destination, &held, &held_id).await;

    // An instance that exists and replicates into ANOTHER Region than the call.
    let case = "an instance replicating into another Region";
    let (elsewhere_id, elsewhere) = available_instance(
        &router,
        case,
        "us-west-2",
        "emu-stop-needs-no-src-elsewhere",
        "mariadb",
        1,
    )
    .await;
    replication_in_force(&router, case, "sa-east-1", &elsewhere, &elsewhere_id).await;

    // The rows differ in what the ARN names: an instance no Region holds, one that exists and
    // replicates into another Region, and the HELD source addressed from the wrong destination.
    let table: &[(&str, &str, String)] = &[
        (
            "an instance that was never created",
            destination,
            db_instance_arn("us-west-2", "emu-stop-needs-no-src-ghost"),
        ),
        (
            "an instance that was never created, in the Region of the call",
            destination,
            db_instance_arn(destination, "emu-stop-needs-no-src-ghost-local"),
        ),
        (
            "an instance that exists and replicates into another Region",
            destination,
            elsewhere.clone(),
        ),
        (
            "the held source, addressed from a Region holding no replication of it",
            "ap-northeast-1",
            held.clone(),
        ),
    ];
    for (case, request_region, source_arn) in table {
        let refused = expect_error(
            case,
            stop_replication(&router, request_region, source_arn).await,
            400,
            INVALID_STATE,
        );
        assert_eq!(
            text(&refused, "Message"),
            not_replicating(source_arn),
            "case {case:?}: the refusal must name the ARN the request carried, got {refused}"
        );
    }

    // The replications those refusals walked past are still in force, each stopped by the
    // Region that holds it.
    for (case, region, source_arn, resource_id) in [
        (
            "the replication this Region holds, after the refusals",
            destination,
            &held,
            &held_id,
        ),
        (
            "the replication another Region holds, after the refusals",
            "sa-east-1",
            &elsewhere,
            &elsewhere_id,
        ),
    ] {
        let stopped = expect_ok(case, stop_replication(&router, region, source_arn).await);
        assert_eq!(
            text(&the_backup(case, &stopped), "Status"),
            RETAINED,
            "case {case:?}: the Region holding the replication stops it, got {stopped}"
        );
        let reported = expect_ok(
            case,
            describe_backups_of(&router, region, resource_id).await,
        );
        assert_eq!(
            text(&the_backup(case, &reported), "Status"),
            RETAINED,
            "case {case:?}: that Region keeps reporting the retained backups, got {reported}"
        );
    }
}
