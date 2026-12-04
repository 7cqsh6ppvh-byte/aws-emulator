// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the REFERENCE a member that names a DB instance carries, on the two
//! reports whose member publishes both of its forms: `DescribeDBInstances`
//! (`DBInstanceIdentifier` is "the user-supplied instance identifier or the Amazon Resource
//! Name (ARN) of the DB instance ... This parameter isn't case-sensitive") and
//! `DescribeValidDBInstanceModifications` ("the customer identifier or the ARN of your DB
//! instance").
//!
//! RULE: such a member names the one DB instance the value addresses in the Region the request
//! was signed for — by identifier, matched without regard to case, or by the ARN this service
//! mints for that instance, read as an ARN (its service, its `db` resource type and its Region
//! all have to agree) rather than by its last field — and a value that addresses no such
//! instance is the modelled `DBInstanceNotFoundFault` (HTTP 404, `DBInstanceNotFound`) whose
//! sentence carries the value the request sent, whole and in the caller's own spelling.
//!
//! The table spans what that rule generalises over: both published forms of a reference that
//! RESOLVES, each in several spellings, and — for one that resolves to nothing — the ARN field
//! that disagrees (resource type, service, Region, account, an empty resource name) beside a
//! bare identifier nothing holds, so a value whose last field is the stored instance's name is
//! not thereby that instance.
//!
//! The refusal CLASS of a value that names no resource at all is
//! `ApplyPendingMaintenanceAction`'s own, and the sibling suites
//! `all/maintenance_action_absent_resource.rs` and `all/maintenance_action_unknown_resource.rs`
//! own it.
//!
//! Every call goes over the wire through `db_instances::emulator`, the one mounting helper this
//! test target has, as a real awsQuery form POST, so every assertion reads the XML the emulator
//! itself produced.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{
    call, emulator, expect_error, expect_ok, text, the_instance, REGION,
};
use crate::lifecycle_poll_loops::{poll_until, read_instance};

/// The instance every reference below addresses.
const INSTANCE: &str = "emu-arn-ref-primary";

/// A second instance of the same Region, so a reference that resolves is shown to select ONE
/// instance rather than to report whatever the Region holds.
const OTHER_INSTANCE: &str = "emu-arn-ref-secondary";

/// The status a created DB instance settles in, which every reference below is read against.
const AVAILABLE: &str = "available";

/// The wire error code the modelled `DBInstanceNotFoundFault` renders with.
const DB_INSTANCE_NOT_FOUND: &str = "DBInstanceNotFound";

/// The sentence `DescribeDBInstances` answers a reference that addresses no instance with:
/// `DBInstance <value> not found.`, the value as the request sent it.
fn report_not_found(named: &str) -> String {
    format!("DBInstance {named} not found.")
}

/// The sentence `DescribeValidDBInstanceModifications` answers the same miss with, which is
/// that operation's own: `DBInstance not found: <value>`.
fn modifications_not_found(named: &str) -> String {
    format!("DBInstance not found: {named}")
}

/// Create `identifier` and poll `DescribeDBInstances` until it reports `available`, answering
/// the `<DBInstance>` it settled on.
async fn create_available_instance(router: &MultiServiceRouter, identifier: &str) -> String {
    expect_ok(
        identifier,
        call(
            router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", identifier),
                ("Engine", "postgres"),
                ("DBInstanceClass", "db.t3.micro"),
            ],
        )
        .await,
    );
    let (body, _polls) = poll_until(
        identifier,
        &format!("{identifier} reaching {AVAILABLE}"),
        || read_instance(router, identifier),
        |status, body| {
            status == 200
                && text(&the_instance(identifier, body), "DBInstanceStatus") == AVAILABLE
        },
    )
    .await;
    the_instance(identifier, &body)
}

/// `DescribeDBInstances` for one reference, as the one `<DBInstance>` it reports.
async fn reported_through(router: &MultiServiceRouter, case: &str, named: &str) -> String {
    let body = expect_ok(case, read_instance(router, named).await);
    the_instance(case, &body)
}

/// Replace the field at `index` of the ARN `arn` (colon-separated) with `value`.
fn with_field(arn: &str, index: usize, value: &str) -> String {
    let mut fields: Vec<String> = arn.splitn(6, ':').map(str::to_string).collect();
    fields[index] = value.to_string();
    fields.join(":")
}

/// Every form of the stored instance's own reference addresses that one instance, and the
/// envelope it answers is the same whichever form the request used.
#[tokio::test]
async fn an_instance_is_reported_through_both_published_forms_of_its_reference() {
    let router = emulator();
    let created = create_available_instance(&router, INSTANCE).await;
    create_available_instance(&router, OTHER_INSTANCE).await;

    let arn = text(&created, "DBInstanceArn");
    assert_eq!(
        arn,
        with_field(&arn, 3, REGION),
        "the ARN this service mints names the Region the request was signed for, got {arn:?}"
    );
    let resource_id = text(&created, "DbiResourceId");

    // (case, the reference as sent)
    let rows = [
        ("the identifier itself", INSTANCE.to_string()),
        (
            "the identifier in upper case, which the member is not sensitive to",
            INSTANCE.to_ascii_uppercase(),
        ),
        ("the identifier in mixed case", INSTANCE.replace("emu", "Emu")),
        ("the ARN of the instance", arn.clone()),
        (
            "the ARN with its resource name in mixed case",
            with_field(&arn, 5, &format!("db:{}", INSTANCE.replace("emu", "EMU"))),
        ),
    ];

    for (case, named) in &rows {
        let reported = reported_through(&router, case, named).await;
        assert_eq!(
            text(&reported, "DBInstanceIdentifier"),
            INSTANCE,
            "case {case:?}: expected the one instance the reference names, got {reported}"
        );
        assert_eq!(
            text(&reported, "DBInstanceArn"),
            arn,
            "case {case:?}: expected the instance's own ARN, got {reported}"
        );
        assert_eq!(
            text(&reported, "DbiResourceId"),
            resource_id,
            "case {case:?}: every form of the reference must reach the same record, got \
             {reported}"
        );
        assert_eq!(
            text(&reported, "DBInstanceStatus"),
            AVAILABLE,
            "case {case:?}: expected the status the instance settled in, got {reported}"
        );
    }

    // The same reference serves the report of what a modification could change on it, whose
    // member publishes the same two forms.
    for (case, named) in &rows {
        let body = expect_ok(
            case,
            call(
                &router,
                "DescribeValidDBInstanceModifications",
                &[("DBInstanceIdentifier", named.as_str())],
            )
            .await,
        );
        assert!(
            !body.is_empty() && body.contains("StorageType"),
            "case {case:?}: expected the modifications report of the instance the reference \
             names, got {body}"
        );
    }
}

/// A value that addresses no instance of this Region is the modelled not-found fault, worded
/// over the value the request sent — however near that value comes to the stored instance's own
/// reference.
#[tokio::test]
async fn a_reference_that_addresses_no_instance_is_refused_over_the_value_as_sent() {
    let router = emulator();
    let created = create_available_instance(&router, INSTANCE).await;
    let arn = text(&created, "DBInstanceArn");

    // (case, the reference as sent) — each one names no DB instance of this Region, and the
    // ARN rows differ from the stored instance's own ARN in ONE field apiece.
    let rows = [
        (
            "a bare identifier nothing was created under",
            "emu-arn-ref-absent".to_string(),
        ),
        (
            "that identifier in mixed case",
            "EMU-Arn-Ref-Absent".to_string(),
        ),
        (
            "a DB instance ARN naming no stored instance",
            with_field(&arn, 5, "db:emu-arn-ref-absent"),
        ),
        (
            "the stored instance's ARN under another Region",
            with_field(&arn, 3, "eu-west-1"),
        ),
        (
            "the stored instance's name under the DB cluster resource type",
            with_field(&arn, 5, &format!("cluster:{INSTANCE}")),
        ),
        (
            "the stored instance's name under a DB snapshot resource type",
            with_field(&arn, 5, &format!("snapshot:{INSTANCE}")),
        ),
        (
            "the stored instance's name under another service",
            with_field(&arn, 2, "ec2"),
        ),
        (
            "an ARN whose account field is no account id",
            with_field(&arn, 4, "not-an-account"),
        ),
        (
            "the stored instance's ARN under another account",
            with_field(&arn, 4, "210987654321"),
        ),
        (
            "an ARN carrying no Region at all",
            with_field(&arn, 3, ""),
        ),
        (
            "an ARN whose resource name is empty",
            with_field(&arn, 5, "db:"),
        ),
    ];

    for (case, named) in &rows {
        let body = expect_error(
            case,
            read_instance(&router, named).await,
            404,
            DB_INSTANCE_NOT_FOUND,
        );
        let message = text(&body, "Message");
        assert_eq!(
            message,
            report_not_found(named),
            "case {case:?}: expected the value the request sent, got {message:?}"
        );

        let body = expect_error(
            case,
            call(
                &router,
                "DescribeValidDBInstanceModifications",
                &[("DBInstanceIdentifier", named.as_str())],
            )
            .await,
            404,
            DB_INSTANCE_NOT_FOUND,
        );
        let message = text(&body, "Message");
        assert_eq!(
            message,
            modifications_not_found(named),
            "case {case:?}: expected the value the request sent, got {message:?}"
        );
    }

    // None of those refusals changed anything: the instance is still reported through its own
    // ARN afterwards.
    let reported = reported_through(&router, "the stored instance, afterwards", &arn).await;
    assert_eq!(
        text(&reported, "DBInstanceIdentifier"),
        INSTANCE,
        "expected the stored instance to still be reported by its ARN, got {reported}"
    );
}
