// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SOURCE `StopDBInstanceAutomatedBackupsReplication` RESOLVES: the
//! DB instance its `SourceDBInstanceArn` names, looked for in the Region that ARN carries
//! before the Region of the call is asked what it holds.
//!
//! The rule under test: an operation that names its subject by an ARN resolves that resource
//! in the Region the ARN carries BEFORE it judges the resource's state, so a name that
//! resolves to nothing is refused the modelled not-found fault and only a resource that
//! EXISTS has its state judged. For this operation that is `DBInstanceNotFoundFault`
//! (awsQuery code `DBInstanceNotFound`, HTTP 404), worded `Requested DB Instance
//! <identifier> not found in source region <region>` — the identifier the ARN carries and the
//! Region it was looked for in, with no terminal period — ahead of
//! `InvalidDBInstanceStateFault` (awsQuery code `InvalidDBInstanceState`, HTTP 400), worded
//! `DB Instance <SourceDBInstanceArn> is not replicating to the current region.`, which is
//! the answer for an instance that is there and replicates nothing into the Region of the
//! call.
//!
//! The rows span what the rule generalises over: the Region the ARN points at against the
//! Region of the call, an identifier that exists in ANOTHER Region than the ARN names (so the
//! Region the sentence reports is the ARN's), an ARN with no Region segment at all, the casing
//! of the ARN's Region and of its identifier, and the identifier's own shape. The rows on the
//! other side of the precedence keep it honest: an instance that EXISTS and replicates
//! nothing here — addressed cross-Region, addressed by a Region-less ARN from its own Region,
//! and addressed by an ARN cased differently from the stored name — is still the state fault,
//! a replication that IS in force here is SERVED and retains the backups it had taken, and a
//! value that is no DB instance ARN at all is still the parameter refusal it always was.
//!
//! Every call goes over the wire through `db_instances::emulator`, as a real awsQuery form
//! POST carrying the SigV4 credential scope the router keys on, and the assertions read the
//! XML the emulator answers with.
//!
//! Nothing here waits out a span: the one state a transition this service owes leads to is
//! reached by polling a REPORTING call through `lifecycle_poll_loops::poll_until`.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instance_automated_backup_replication::{
    available_instance, describe_backups_of, start_replication, stop_replication, the_backup,
};
use crate::db_instances::{emulator, expect_error, expect_ok, optional_text, text};
use crate::lifecycle_poll_loops::poll_until;

/// The account id every generated emulator presents, which the ARN forms below are built with.
const ACCOUNT: &str = "000000000000";

/// The `awsQueryError` code of `DBInstanceNotFoundFault`, as the model publishes it — the code
/// a stop whose source DB instance does not exist answers.
const NOT_FOUND: &str = "DBInstanceNotFound";

/// The `awsQueryError` code of `InvalidDBInstanceStateFault`, the refusal a stop that has
/// nothing to stop for an instance that EXISTS answers.
const INVALID_STATE: &str = "InvalidDBInstanceState";

/// The Query API error code Amazon RDS answers a value a parameter does not accept with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The status a replicated automated backup reports once it has its first snapshot.
const ACTIVE: &str = "active";

/// The status it reports "after backup replication is stopped".
const RETAINED: &str = "retained";

/// A DB instance ARN of this service's own form, as `SourceDBInstanceArn` documents one.
fn db_instance_arn(region: &str, identifier: &str) -> String {
    format!("arn:aws:rds:{region}:{ACCOUNT}:db:{identifier}")
}

/// The sentence a stop whose source DB instance cannot be found is refused with: the
/// identifier the ARN carried and the Region it was looked for in, with no terminal period.
fn source_not_found(identifier: &str, source_region: &str) -> String {
    format!("Requested DB Instance {identifier} not found in source region {source_region}")
}

/// The sentence a stop that has nothing to stop is refused with: fixed text around the ARN
/// the request carried.
fn not_replicating(source_arn: &str) -> String {
    format!("DB Instance {source_arn} is not replicating to the current region.")
}

/// One row: a `SourceDBInstanceArn` that resolves to no DB instance, the Region the stop is
/// made to, and the two variable parts the refusal must name.
struct UnresolvableSource {
    case: &'static str,
    /// The Region the stop is made to — the destination whose replication it would stop.
    request_region: &'static str,
    source_arn: String,
    /// The identifier the sentence must name.
    identifier: &'static str,
    /// The Region the sentence must name — the one the source was looked for in.
    source_region: &'static str,
}

/// RULE: a stop whose `SourceDBInstanceArn` names an instance the Region that ARN carries does
/// not hold is refused HTTP 404 `DBInstanceNotFound`, naming the identifier the ARN carried and
/// the Region it was looked for in — before any replication state of the Region of the call is
/// read.
#[tokio::test]
async fn a_stop_whose_source_db_instance_does_not_exist_is_refused_not_found() {
    let router = emulator();

    // An instance that DOES exist, addressed below by an ARN naming another Region: the Region
    // the sentence reports is the ARN's, not whichever Region the identifier is in.
    let case = "the instance that exists";
    let (_, exists_west) =
        available_instance(&router, case, "us-west-2", "emu-stop-src-exists", "postgres", 1).await;
    assert_eq!(
        exists_west,
        db_instance_arn("us-west-2", "emu-stop-src-exists"),
        "case {case:?}: the instance must report the ARN form the rows are built with, got \
         {exists_west}"
    );

    let table: &[UnresolvableSource] = &[
        UnresolvableSource {
            case: "a source west of the call that was never created",
            request_region: "us-east-1",
            source_arn: db_instance_arn("us-west-2", "emu-stop-src-ghost"),
            identifier: "emu-stop-src-ghost",
            source_region: "us-west-2",
        },
        UnresolvableSource {
            case: "the same identifier, in another source Region",
            request_region: "us-east-1",
            source_arn: db_instance_arn("eu-central-1", "emu-stop-src-ghost"),
            identifier: "emu-stop-src-ghost",
            source_region: "eu-central-1",
        },
        UnresolvableSource {
            // The identifier DOES exist — in us-west-2 — so a sentence that reported where the
            // instance is, or that dropped the Region, would differ here.
            case: "an existing identifier addressed by an ARN naming another Region",
            request_region: "us-east-1",
            source_arn: db_instance_arn("ap-southeast-2", "emu-stop-src-exists"),
            identifier: "emu-stop-src-exists",
            source_region: "ap-southeast-2",
        },
        UnresolvableSource {
            // An ARN with an EMPTY Region segment names no Region other than the one the
            // request was signed for, so that is where its source is looked for.
            case: "a source ARN carrying no Region segment",
            request_region: "ca-central-1",
            source_arn: format!("arn:aws:rds::{ACCOUNT}:db:emu-stop-src-region-less"),
            identifier: "emu-stop-src-region-less",
            source_region: "ca-central-1",
        },
        UnresolvableSource {
            // A Region is addressed by its published lowercase id, which is the Region the
            // lookup consulted and so the Region the sentence names.
            case: "a source ARN whose Region segment is upper-cased",
            request_region: "us-east-1",
            source_arn: db_instance_arn("EU-WEST-1", "emu-stop-src-cased"),
            identifier: "emu-stop-src-cased",
            source_region: "eu-west-1",
        },
        UnresolvableSource {
            // The identifier is the one the request asked for, reproduced as it spelled it.
            case: "a source ARN whose identifier is upper-cased",
            request_region: "us-east-1",
            source_arn: db_instance_arn("us-east-2", "EMU-STOP-SRC-SHOUTED"),
            identifier: "EMU-STOP-SRC-SHOUTED",
            source_region: "us-east-2",
        },
        UnresolvableSource {
            case: "a one-label identifier",
            request_region: "sa-east-1",
            source_arn: db_instance_arn("us-east-2", "db"),
            identifier: "db",
            source_region: "us-east-2",
        },
        UnresolvableSource {
            case: "a long identifier carrying digits and hyphens",
            request_region: "eu-west-3",
            source_arn: db_instance_arn(
                "ap-northeast-1",
                "emu-stop-0123456789-abcdefghij-probe-x9z",
            ),
            identifier: "emu-stop-0123456789-abcdefghij-probe-x9z",
            source_region: "ap-northeast-1",
        },
    ];

    for row in table {
        let expected = source_not_found(row.identifier, row.source_region);
        let refused = expect_error(
            row.case,
            stop_replication(&router, row.request_region, &row.source_arn).await,
            404,
            NOT_FOUND,
        );
        assert_eq!(
            text(&refused, "Message"),
            expected,
            "case {:?}: expected {expected:?}, got {refused}",
            row.case
        );
    }
}

/// RULE (the other side of the precedence): a stop whose source instance IS resolved and that
/// names no replication into the Region of the call is refused the state fault, with the
/// sentence over the ARN the request carried — the resolution folding the case of both halves
/// of the ARN, as every name this service resolves against stored state is folded.
#[tokio::test]
async fn a_stop_whose_source_exists_and_replicates_nothing_here_is_refused_the_state_fault() {
    let router = emulator();

    // One source in another Region than the call, and one in the Region of the call itself.
    let case = "a source that exists and replicates nothing";
    let (_, idle) =
        available_instance(&router, case, "us-west-2", "emu-stop-src-idle", "mysql", 2).await;
    let case = "a source in the Region the stop is made to";
    let (_, local) =
        available_instance(&router, case, "us-east-1", "emu-stop-src-local", "mariadb", 1).await;

    let table: &[(&str, &str, String)] = &[
        (
            "a source that exists and replicates nothing anywhere",
            "us-east-1",
            idle.clone(),
        ),
        (
            "the same source, named by an ARN whose identifier is upper-cased",
            "us-east-1",
            db_instance_arn("us-west-2", "EMU-STOP-SRC-IDLE"),
        ),
        (
            "the same source, named by an ARN whose Region segment is upper-cased",
            "us-east-1",
            db_instance_arn("US-WEST-2", "emu-stop-src-idle"),
        ),
        (
            // A Region-less ARN is RESOLVED in the Region of the call, so an instance that
            // does exist there is found and judged rather than reported missing.
            "a source in the Region of the call, named by a Region-less ARN",
            "us-east-1",
            format!("arn:aws:rds::{ACCOUNT}:db:emu-stop-src-local"),
        ),
        (
            "the same source, named by the ARN it reports",
            "us-east-1",
            local.clone(),
        ),
    ];

    for (case, request_region, source_arn) in table {
        let expected = not_replicating(source_arn);
        let refused = expect_error(
            case,
            stop_replication(&router, request_region, source_arn).await,
            400,
            INVALID_STATE,
        );
        assert_eq!(
            text(&refused, "Message"),
            expected,
            "case {case:?}: expected {expected:?}, got {refused}"
        );
    }

    // The control on the other side of the rule: a replication into the Region of the call IS
    // stopped there, and the backups it had taken are retained — so the refusals above are the
    // questions this operation answers and not a blanket refusal.
    let case = "a source replicating into the Region of the call";
    let (resource_id, replicating) = available_instance(
        &router,
        case,
        "eu-west-1",
        "emu-stop-src-replicating",
        "postgres",
        3,
    )
    .await;
    expect_ok(
        case,
        start_replication(&router, "us-east-1", &replicating, &[]).await,
    );
    poll_until(
        case,
        "the replicated backups reaching active",
        || describe_backups_of(&router, "us-east-1", &resource_id),
        |status, body| status == 200 && optional_text(body, "Status").as_deref() == Some(ACTIVE),
    )
    .await;
    let served = expect_ok(
        case,
        stop_replication(&router, "us-east-1", &replicating).await,
    );
    assert_eq!(
        text(&the_backup(case, &served), "Status"),
        RETAINED,
        "case {case:?}: the stop retains the backups it had taken, got {served}"
    );
}

/// RULE (the other side of the member's own reading): a value that is not the ARN of a DB
/// instance states no source at all, so it is still the parameter refusal — the faults over
/// state and existence are the answers for an ARN this operation COULD read, not for one it
/// could not.
#[tokio::test]
async fn a_stop_whose_arn_names_no_db_instance_is_refused_for_the_parameter() {
    let router: MultiServiceRouter = emulator();
    for named in [
        "emu-stop-bare-identifier",
        &format!("arn:aws:rds:us-west-2:{ACCOUNT}:cluster:emu-stop-cluster"),
        &format!("arn:aws:ec2:us-west-2:{ACCOUNT}:instance:i-0123456789abcdef0"),
    ] {
        let case = format!("a stop whose SourceDBInstanceArn is {named}");
        let refused = expect_error(
            &case,
            stop_replication(&router, "us-east-1", named).await,
            400,
            INVALID_PARAMETER_VALUE,
        );
        assert_eq!(
            text(&refused, "Message"),
            format!(
                "The parameter SourceDBInstanceArn must name the ARN of a DB instance; got \
                 {named}."
            ),
            "case {case:?}: the refusal must state what the member accepts, got {refused}"
        );
    }
}
