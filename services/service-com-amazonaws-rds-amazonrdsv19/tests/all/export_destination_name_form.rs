// SPDX-License-Identifier: CC0-1.0

//! A destination name Amazon S3 holds no bucket under IN ANY ACCOUNT, and when
//! `StartExportTask` answers it.
//!
//! One rule, asserted over a table: `S3BucketName` is "the name of the Amazon S3 bucket to
//! export the snapshot or cluster data to", so a value outside Amazon S3's published
//! general-purpose bucket naming rules names no destination anywhere and is decided from the
//! REQUEST alone — the modelled `InvalidS3BucketFault` (HTTP 400) carrying the sentence that
//! fault words a destination the export cannot be run to, whatever the `IamRoleArn` is and
//! before any service is asked anything about it. That is what separates it from a
//! WELL-FORMED name this Region's object store happens to hold nothing under: that one is a
//! question for the object store, and the one role question Amazon RDS answers ahead of the
//! destination — whether the export principal can assume the role at all — is answered first
//! for it (`IamRoleNotFoundFault`, HTTP 404), which
//! [`crate::export_destination_resolution_order`] pins over the destination's own conditions.
//!
//! The rows differ along what the rule generalises over: WHICH published naming rule the value
//! breaks, crossed with what the role is (one the export principal can assume and that is
//! granted the export's calls on every bucket, and one IAM holds that it cannot assume at
//! all). The control row is the well-formed absent name with the same unassumable role, which
//! is answered for the ROLE — so no row's answer can be read off one axis alone.
//!
//! Sources: `smithy_query(query="operation", operation="StartExportTask")` for the fault, its
//! HTTP 400 and its awsQuery code `InvalidS3BucketFault`;
//! `smithy_query(query="doc", shape="StartExportTaskMessage", member="S3BucketName")` for what
//! the member names; and the *General purpose bucket naming rules* of the Amazon S3 User
//! Guide, which `service_common::s3_bucket_name` states sentence by sentence, for the forms
//! below.
//!
//! Every call goes over the wire as a real awsQuery form POST, with Amazon S3, IAM and KMS
//! mounted beside this service on ONE engine exactly as the assembled router mounts them, so
//! the destination is a bucket Amazon S3 really holds (or really does not) and the role is one
//! IAM really holds.

use crate::db_instances::{call, expect_error, expect_ok, text, texts, REGION};
use crate::lifecycle_poll_loops::poll_until;
use crate::rds_s3_integration::{
    available_instance, create_bucket, emulator, export_role_policy, kms, role,
};
use service_com_amazonaws_rds_amazonrdsv19::state as st;

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The sentence `InvalidS3BucketFault` carries for a destination the export cannot be run to
/// at all, spelled out here so the table pins the wording rather than the code under test.
fn invalid_bucket(bucket: &str) -> String {
    format!(
        "The S3 bucket {bucket} isn't valid. Either it isn't located in the current AWS \
         Region or it doesn't exist."
    )
}

/// The sentence `IamRoleNotFoundFault` carries for a role the export principal cannot assume.
fn role_not_found(role_arn: &str) -> String {
    format!(
        "The principal {} isn't allowed to assume the IAM role {role_arn} or the IAM role \
         {role_arn} doesn't exist.",
        st::EXPORT_SERVICE_PRINCIPAL
    )
}

/// One value `S3BucketName` may carry, and which published rule it breaks. Each entry is one
/// sentence of the *General purpose bucket naming rules*; none of them is the value the
/// reported requests carried.
const MALFORMED_NAMES: [(&str, &str); 7] = [
    ("uppercase letters", "Emu-Order-Destination"),
    ("an underscore", "emu_order_destination"),
    ("two adjacent periods", "emu..order"),
    ("a leading hyphen", "-emu-order-destination"),
    ("a trailing period", "emu-order-destination."),
    ("the form of an IP address", "192.168.5.4"),
    ("a reserved prefix", "xn--emu-order"),
];

/// A WELL-FORMED name this Region's object store holds nothing under: the control the rule is
/// drawn against, since this one is a question for the object store rather than for the
/// request.
const ABSENT_NAME: &str = "emu-name-form-no-such-bucket";

/// Rule: a value that is no general-purpose bucket name is the destination's own fault, from
/// the request alone, whatever the role is — where a well-formed name the store holds nothing
/// under is answered after the role's trust.
#[tokio::test]
async fn a_value_that_is_no_bucket_name_is_the_destinations_own_fault_whatever_the_role_is() {
    let (router, _engine) = emulator();
    let instance = "emu-name-form-source";
    available_instance(&router, instance, "mysql").await;

    let snapshot = "emu-name-form-snapshot";
    expect_ok(
        "snapshot the source",
        call(
            &router,
            "CreateDBSnapshot",
            &params![
                "DBInstanceIdentifier" => instance,
                "DBSnapshotIdentifier" => snapshot,
            ],
        )
        .await,
    );
    // The snapshot is `creating` when the call answers and an export reads one that is
    // available: wait for that CONDITION rather than for a span.
    let described = params!["DBSnapshotIdentifier" => snapshot];
    poll_until(
        "snapshot the source",
        "the DB snapshot",
        || call(&router, "DescribeDBSnapshots", &described),
        |status, body| status == 200 && body.contains("<Status>available</Status>"),
    )
    .await;
    let snapshot_arn = format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:{snapshot}");

    // A bucket this Region really holds, so the granted role below allows the export's calls
    // on SOMETHING and no row is refused for a grant it is missing.
    let held = "emu-name-form-destination";
    create_bucket(&router, held, REGION).await;

    let created = kms(&router)
        .create_key()
        .description("the export's encryption key")
        .send()
        .await
        .expect("the emulated KMS creates the export key");
    let key_arn = created
        .key_metadata()
        .and_then(|metadata| metadata.arn())
        .expect("the created key reports its ARN")
        .to_string();

    // The two roles the rows cross the names with: one the export principal can assume and
    // that is granted the export's calls on every bucket, and one IAM holds that is trusted by
    // another service principal, so the export cannot act as it at all.
    let assumable = role(
        &router,
        "emu-name-form-open-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        Some(export_role_policy("*")),
    )
    .await;
    let untrusting = role(
        &router,
        "emu-name-form-untrusting-role",
        st::RDS_SERVICE_PRINCIPAL,
        Some(export_role_policy("*")),
    )
    .await;

    // Every malformed name against BOTH roles, and then the well-formed absent name against
    // the role that cannot be assumed — the control that shows the two conditions are decided
    // at different points.
    let mut rows: Vec<(String, String, &String, &str, bool)> = Vec::new();
    for (index, (why, name)) in MALFORMED_NAMES.iter().enumerate() {
        rows.push((
            format!("a name carrying {why}, with a role the export can assume"),
            format!("emu-name-form-open-{index}"),
            &assumable,
            name,
            true,
        ));
        rows.push((
            format!("a name carrying {why}, with a role the export cannot assume"),
            format!("emu-name-form-untrusting-{index}"),
            &untrusting,
            name,
            true,
        ));
    }
    rows.push((
        "a well-formed name this Region holds no bucket under, with a role the export cannot \
         assume"
            .to_string(),
        "emu-name-form-absent".to_string(),
        &untrusting,
        ABSENT_NAME,
        false,
    ));

    for (case, identifier, role_arn, bucket, from_the_request) in &rows {
        let answered = call(
            &router,
            "StartExportTask",
            &params![
                "ExportTaskIdentifier" => identifier,
                "SourceArn" => snapshot_arn,
                "S3BucketName" => bucket,
                "IamRoleArn" => role_arn,
                "KmsKeyId" => key_arn,
            ],
        )
        .await;

        let (status, code, expected_message) = if *from_the_request {
            (400, "InvalidS3BucketFault", invalid_bucket(bucket))
        } else {
            (404, "IamRoleNotFound", role_not_found(role_arn))
        };
        let body = expect_error(case, answered, status, code);
        let message = text(&body, "Message");
        assert_eq!(
            message, expected_message,
            "case {case:?}: expected the message {expected_message:?}, got {message:?} in {body}"
        );
        // A refused export records nothing: the Region holds no task under the identifier.
        let reported = expect_ok(
            case,
            call(
                &router,
                "DescribeExportTasks",
                &params!["ExportTaskIdentifier" => identifier],
            )
            .await,
        );
        assert!(
            texts(&reported, "ExportTaskIdentifier").is_empty(),
            "case {case:?}: a refused export records no task, got {reported}"
        );
    }
}
