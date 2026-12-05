// SPDX-License-Identifier: CC0-1.0

//! Which DESTINATION an export role's grant covers: `StartExportTask` judges the role for
//! the bucket the REQUEST names.
//!
//! The rule under test: **Amazon RDS decides a snapshot export by judging the role
//! `IamRoleArn` names for each call the export makes on the destination `S3BucketName`
//! names, against every identity policy IAM holds for that role — inline policies and
//! attached managed policies alike — and in the order the export makes those calls, the
//! bucket-location read first ("include the following required actions ...
//! s3:GetBucketLocation", `StartExportTask$IamRoleArn`). A grant written about ANOTHER
//! bucket's resources covers no call on this one, so the export is refused on the start call
//! with the modelled `IamRoleMissingPermissionsFault` (HTTP 400, awsQueryError code
//! `IamRoleMissingPermissions`) naming that first call, and no task is recorded.**
//!
//! The rows span what the rule generalises over: WHERE the role's grant lives (an inline
//! policy, an attached managed policy, no policy at all) and WHICH destination the request
//! names (another bucket that exists, and the one the role is granted on) — with the granted
//! export as the control, so the table cannot pass against a handler that refuses every
//! request.
//!
//! What is NEW here is the ATTACHED MANAGED POLICY as a spelling of the role's grant, refused
//! and accepted: `rds_s3_integration`'s
//! `the_missing_permissions_refusal_carries_the_service_s_own_sentence` already drives the
//! inline grant written about another bucket and the role carrying no policy at all, with this
//! same sentence. Those two rows are kept here deliberately, as the ENDS of this table's own
//! axis — a table whose axis is where IAM holds the grant cannot leave out the form that was
//! already covered, or it stops spanning the axis — and nothing about them is asserted
//! differently there. The neighbouring axes belong to the suites that own them:
//! `export_destination_access` the destination's own policy and the roles IAM resolves nothing
//! for, `export_destination_resolution_order` when the destination's own condition outranks the
//! role's, and `core/router/tests/all/rds_s3_export_grant_on_an_authenticating_router.rs` the
//! same decision on a router that verifies every signature.
//!
//! Every call goes over the wire as a real awsQuery form POST, with IAM, AWS KMS and Amazon
//! S3 mounted beside this service on ONE engine exactly as the assembled router mounts them,
//! so the role, its policies and the destinations are the ones those services really hold.

use crate::db_instances::{call, expect_error, expect_ok, text, texts, REGION};
use crate::lifecycle_poll_loops::poll_until;
use crate::rds_s3_integration::{
    available_instance, create_bucket, emulator, export_role_policy, iam, kms, role,
};
use service_com_amazonaws_rds_amazonrdsv19::state as st;
use smithy_server_runtime::MultiServiceRouter;

/// The destination the roles below are granted the export's calls on.
const GRANTED_BUCKET: &str = "emu-scope-granted";

/// A destination that EXISTS and that no role below is granted anything on.
const OTHER_BUCKET: &str = "emu-scope-elsewhere";

/// The S3 action an export's FIRST call on its destination is authorized by, which is the
/// call a refusal names ("s3:GetBucketLocation", `StartExportTask$IamRoleArn`), written out
/// here so the table pins the wording rather than the code under test.
const BUCKET_LOCATION: &str = "s3:GetBucketLocation";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The sentence the missing-permissions refusal carries: the role, the call that failed and
/// the destination.
fn missing_permissions(role_arn: &str, action: &str, bucket: &str) -> String {
    format!("The IAM role {role_arn} isn't authorized to call {action} on the S3 bucket {bucket}.")
}

/// Where the role of one row carries its grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grant {
    /// An inline policy IAM holds for the role.
    Inline,
    /// A managed policy attached to it, whose document IAM reports through the policy's
    /// default version.
    Attached,
    /// Nothing at all: a role IAM holds that carries no identity policy.
    None,
}

/// One row: which role the export runs as, which destination it names, and whether that is
/// the bucket the role's grant was written about.
struct Row {
    case: &'static str,
    identifier: &'static str,
    grant: Grant,
    bucket: &'static str,
    /// `Some(action)` for a row that must be refused naming that call, `None` for the
    /// control that must be accepted.
    refused_on: Option<&'static str>,
}

/// The rows: where the grant lives, crossed with which destination is named.
const ROWS: &[Row] = &[
    Row {
        case: "an inline grant on another bucket",
        identifier: "emu-scope-inline-elsewhere",
        grant: Grant::Inline,
        bucket: OTHER_BUCKET,
        refused_on: Some(BUCKET_LOCATION),
    },
    Row {
        case: "an attached managed grant on another bucket",
        identifier: "emu-scope-managed-elsewhere",
        grant: Grant::Attached,
        bucket: OTHER_BUCKET,
        refused_on: Some(BUCKET_LOCATION),
    },
    Row {
        case: "a role carrying no identity policy, on the granted bucket",
        identifier: "emu-scope-bare-granted",
        grant: Grant::None,
        bucket: GRANTED_BUCKET,
        refused_on: Some(BUCKET_LOCATION),
    },
    Row {
        case: "the control: an inline grant on the bucket the export names",
        identifier: "emu-scope-inline-granted",
        grant: Grant::Inline,
        bucket: GRANTED_BUCKET,
        refused_on: None,
    },
    Row {
        case: "the control: an attached managed grant on the bucket the export names",
        identifier: "emu-scope-managed-granted",
        grant: Grant::Attached,
        bucket: GRANTED_BUCKET,
        refused_on: None,
    },
];

/// Everything the rows need: the snapshot every export reads, the key they are encrypted
/// under, and the three roles IAM holds.
struct Fixture {
    router: MultiServiceRouter,
    snapshot_arn: String,
    key_arn: String,
    inline_role: String,
    managed_role: String,
    bare_role: String,
}

impl Fixture {
    /// The `IamRoleArn` a row passes.
    fn role(&self, grant: Grant) -> &str {
        match grant {
            Grant::Inline => &self.inline_role,
            Grant::Attached => &self.managed_role,
            Grant::None => &self.bare_role,
        }
    }
}

/// Stand the fixture up: an available DB instance, a snapshot of it, the two destinations,
/// the encryption key, and the roles whose grant — where they carry one — is written about
/// [`GRANTED_BUCKET`] only.
async fn fixture() -> Fixture {
    let (router, _engine) = emulator();
    let instance = "emu-scope-source";
    available_instance(&router, instance, "mysql").await;

    let snapshot = "emu-scope-snapshot";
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
    let (reported, _) = poll_until(
        "snapshot the source",
        "the DB snapshot",
        || call(&router, "DescribeDBSnapshots", &described),
        |status, body| status == 200 && body.contains("<Status>available</Status>"),
    )
    .await;
    // The `SourceArn` every export passes is the ARN the service itself reports for the
    // snapshot, so this suite carries no idea of its own about that form.
    let snapshot_arn = text(&reported, "DBSnapshotArn");

    for bucket in [GRANTED_BUCKET, OTHER_BUCKET] {
        create_bucket(&router, bucket, REGION).await;
    }
    let created = kms(&router)
        .create_key()
        .description("the export's encryption key")
        .send()
        .await
        .expect("the emulated AWS KMS creates the export key");
    let key_arn = created
        .key_metadata()
        .and_then(|metadata| metadata.arn())
        .expect("the created key reports its ARN")
        .to_string();

    let inline_role = role(
        &router,
        "emu-scope-inline-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        Some(export_role_policy(GRANTED_BUCKET)),
    )
    .await;
    let bare_role = role(
        &router,
        "emu-scope-bare-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        None,
    )
    .await;
    let managed_role = role(
        &router,
        "emu-scope-managed-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        None,
    )
    .await;
    let policy = iam(&router)
        .create_policy()
        .policy_name("emu-scope-export-to-s3")
        .policy_document(export_role_policy(GRANTED_BUCKET))
        .send()
        .await
        .expect("the emulated IAM creates the managed policy");
    let policy_arn = policy
        .policy()
        .and_then(|policy| policy.arn())
        .expect("the created policy reports its ARN")
        .to_string();
    iam(&router)
        .attach_role_policy()
        .role_name("emu-scope-managed-role")
        .policy_arn(&policy_arn)
        .send()
        .await
        .expect("the emulated IAM attaches the managed policy");

    Fixture {
        snapshot_arn,
        key_arn,
        inline_role,
        managed_role,
        bare_role,
        router,
    }
}

/// Every row: a grant written about another bucket — or no grant at all — is the modelled
/// missing-permissions fault naming the bucket-location read, and the grant written about the
/// destination the request names is accepted.
#[tokio::test]
async fn an_export_role_is_judged_for_the_destination_the_request_names() {
    let fixture = fixture().await;

    for row in ROWS {
        let case = row.case;
        let role = fixture.role(row.grant).to_string();
        let answered = call(
            &fixture.router,
            "StartExportTask",
            &params![
                "ExportTaskIdentifier" => row.identifier,
                "SourceArn" => fixture.snapshot_arn,
                "S3BucketName" => row.bucket,
                "IamRoleArn" => role,
                "KmsKeyId" => fixture.key_arn,
            ],
        )
        .await;

        let Some(action) = row.refused_on else {
            let body = expect_ok(case, answered);
            assert_eq!(
                text(&body, "ExportTaskIdentifier"),
                row.identifier,
                "case {case:?}: the accepted export reports its own identifier, got {body}"
            );
            assert_eq!(
                text(&body, "S3Bucket"),
                row.bucket,
                "case {case:?}: the accepted export names the destination it was started \
                 for, got {body}"
            );
            // An acceptance is a task that was RECORDED, not an echo of the request: it is
            // read back through the reporting call, which is what a client polls.
            let reported = expect_ok(
                case,
                call(
                    &fixture.router,
                    "DescribeExportTasks",
                    &params!["ExportTaskIdentifier" => row.identifier],
                )
                .await,
            );
            assert_eq!(
                texts(&reported, "ExportTaskIdentifier"),
                vec![row.identifier.to_string()],
                "case {case:?}: the accepted export is the task reported under its own \
                 identifier, got {reported}"
            );
            assert_eq!(
                text(&reported, "S3Bucket"),
                row.bucket,
                "case {case:?}: the reported task names the destination it was started for, \
                 got {reported}"
            );
            continue;
        };

        let body = expect_error(case, answered, 400, "IamRoleMissingPermissions");
        let message = text(&body, "Message");
        let expected = missing_permissions(&role, action, row.bucket);
        assert_eq!(
            message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?} in {body}"
        );
        let kind = text(&body, "Type");
        assert_eq!(
            kind, "Sender",
            "case {case:?}: expected a Sender fault, got {kind:?} in {body}"
        );
        // A refused export records nothing: the region holds no task under the identifier.
        let reported = expect_ok(
            case,
            call(
                &fixture.router,
                "DescribeExportTasks",
                &params!["ExportTaskIdentifier" => row.identifier],
            )
            .await,
        );
        assert!(
            texts(&reported, "ExportTaskIdentifier").is_empty(),
            "case {case:?}: a refused export records no task, got {reported}"
        );
    }
}
