// SPDX-License-Identifier: CC0-1.0

//! The ORDER `StartExportTask` resolves the SOURCE it would read in.
//!
//! One rule, asserted over a table: `SourceArn` is "the Amazon Resource Name (ARN) of the
//! snapshot or cluster to export to Amazon S3", so the export's source is resolved against
//! this Region's stored resources BEFORE the destination bucket or the export role is probed —
//! a value this Region holds no such resource for is refused with the not-found fault of the
//! ARN's own resource type (HTTP 404: `DBSnapshotNotFound`, `DBClusterSnapshotNotFoundFault`,
//! `DBClusterNotFoundFault`) whatever destination or role the request carries, and a value that
//! names no exportable Amazon RDS resource at all is refused as the parameter it is. Nothing
//! about a bucket or a role the request DID supply is reported for a request whose source is
//! the broken part.
//!
//! The ONE condition decided ahead of the source is the encryption KEY's own: recorded
//! behaviour answers a request whose `KmsKeyId` resolves to nothing usable with
//! `KMSKeyNotAccessibleFault` even where the source resolves to nothing either, so a key the
//! export could never be encrypted under is reported whatever `SourceArn` names.
//!
//! The rows differ along what the rule generalises over: the KIND of source the ARN names and
//! the identifier it carries (two DB snapshots, two DB cluster snapshots — one of them
//! upper-cased, since the sentence names the identifier in the spelling the request wrote —
//! two DB clusters, and a value that is no Amazon RDS ARN), crossed with every OTHER thing the
//! request can carry that this operation also refuses: a key KMS holds nothing under, a key it
//! holds disabled, a destination name no bucket can carry, a well-formed destination the
//! object store holds nothing under, an `IamRoleArn` IAM resolves no role for, a role the
//! export principal cannot assume, a role granted none of the export's calls — and nothing
//! wrong at all.
//!
//! The controls keep every neighbouring rule where it is: the same eight conditions against a
//! source this Region really HOLDS are each answered with their own fault, and the request
//! whose source, key, destination and role all resolve is ACCEPTED — so no row's answer can be
//! read off one axis alone.
//!
//! Sources: `smithy_query(query="operation", operation="StartExportTask")` for the faults,
//! their HTTP statuses and their awsQuery codes, and
//! `smithy_query(query="doc", shape="StartExportTaskMessage", member="SourceArn")` for what the
//! member names.
//!
//! Every call goes over the wire as a real awsQuery form POST, with Amazon S3, IAM and KMS
//! mounted beside this service on ONE engine exactly as the assembled router mounts them, so
//! the key is one KMS really holds, the role one IAM really holds and the destination one
//! Amazon S3 really holds.

use crate::db_instances::{call, expect_error, expect_ok, text, texts, REGION};
use crate::lifecycle_poll_loops::poll_until;
use crate::rds_s3_integration::{
    available_instance, create_bucket, emulator, export_role_policy, kms, role,
};
use service_com_amazonaws_rds_amazonrdsv19::state as st;
use smithy_server_runtime::MultiServiceRouter;

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The sentence the export's source not-found faults carry for a SNAPSHOT source, spelled out
/// here so the table pins the wording rather than the code under test: the resource the ARN
/// named and the identifier it carried, which is the only variable part.
fn snapshot_not_found(resource: &str, identifier: &str) -> String {
    format!("{resource} {identifier} not found.")
}

/// The sentence the same fault carries for a DB CLUSTER source, which Amazon RDS words its
/// own way on this operation.
fn cluster_not_found(identifier: &str) -> String {
    format!("DB cluster {identifier} was not found.")
}

/// The sentence a `SourceArn` that names no exportable Amazon RDS resource is refused with.
fn not_an_export_source(source_arn: &str) -> String {
    format!(
        "The parameter SourceArn must name the ARN of a DB snapshot, DB cluster snapshot or \
         DB cluster to export; got {source_arn}."
    )
}

/// The sentence a key the export cannot be encrypted under carries.
fn key_not_accessible(key_id: &str) -> String {
    format!("The KMS key {key_id} doesn't exist or is disabled.")
}

/// The sentence the export's key fault carries where its GRANT could not be created at all,
/// naming the key KMS resolved the request's reference to.
fn grant_not_created(key: &str) -> String {
    format!(
        "The specified KMS key [{key}] does not exist, is not enabled or you do not have \
         permissions to access it."
    )
}

/// The sentence `InvalidS3BucketFault` carries for a destination the export cannot be run to.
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

/// The sentence `IamRoleMissingPermissionsFault` carries: the role, the call that failed and
/// the destination.
fn missing_permissions(role_arn: &str, action: &str, bucket: &str) -> String {
    format!("The IAM role {role_arn} isn't authorized to call {action} on the S3 bucket {bucket}.")
}

/// A key ARN KMS holds nothing under, for the rows whose encryption key resolves to no key.
fn absent_key_arn() -> String {
    format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/7c0a1f42-9b33-4e51-8d64-0f1c2b3a4d55")
}

/// A well-formed role ARN of this account IAM holds no role under.
fn absent_role_arn() -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/emu-source-order-no-such-role")
}

/// A destination name no Amazon S3 bucket can carry (an underscore, which the published
/// general purpose bucket naming rules exclude).
const MALFORMED_BUCKET: &str = "emu_source_order_destination";

/// A well-formed destination name this Region's object store holds nothing under.
const ABSENT_BUCKET: &str = "emu-source-order-no-such-bucket";

/// The S3 call the export makes FIRST on its destination, which a role granted nothing there
/// is reported against.
const FIRST_DESTINATION_CALL: &str = "s3:GetBucketLocation";

/// Which source one row's `SourceArn` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// A DB snapshot ARN this Region holds no snapshot under, carrying this identifier.
    AbsentSnapshot(&'static str),
    /// A DB cluster snapshot ARN this Region holds nothing under.
    AbsentClusterSnapshot(&'static str),
    /// A DB cluster ARN this Region holds no cluster under.
    AbsentCluster(&'static str),
    /// A value that is no Amazon RDS ARN of an exportable resource at all.
    NoRdsArn,
    /// The DB snapshot this fixture really took: the control axis.
    HeldSnapshot,
}

/// What ELSE the row's request carries that this operation also refuses — the answers the rule
/// says a request whose SOURCE does not resolve must not be given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AlsoBroken {
    /// Nothing: the key, the destination and the role all resolve.
    Nothing,
    /// A `KmsKeyId` KMS holds no key under.
    KeyAbsent,
    /// A key KMS holds, DISABLED.
    KeyDisabled,
    /// An `S3BucketName` that is no bucket name at all.
    BucketMalformed,
    /// A well-formed `S3BucketName` the object store holds nothing under.
    BucketAbsent,
    /// An `IamRoleArn` IAM resolves no role for.
    RoleAbsent,
    /// A role IAM holds that the export principal cannot assume.
    RoleUntrusting,
    /// A role the export can assume, granted none of the export's calls.
    RoleUnprivileged,
}

/// Every condition the second axis spans, with the case text each contributes.
const ALSO_BROKEN: [(AlsoBroken, &str); 8] = [
    (AlsoBroken::Nothing, "nothing else broken"),
    (AlsoBroken::KeyAbsent, "a key KMS holds nothing under"),
    (AlsoBroken::KeyDisabled, "a key KMS holds disabled"),
    (AlsoBroken::BucketMalformed, "a destination that is no bucket name"),
    (AlsoBroken::BucketAbsent, "a destination the store holds nothing under"),
    (AlsoBroken::RoleAbsent, "a role IAM resolves nothing for"),
    (AlsoBroken::RoleUntrusting, "a role the export cannot assume"),
    (AlsoBroken::RoleUnprivileged, "a role granted none of the export's calls"),
];

/// Every source the first axis spans, with the case text each contributes.
const SOURCES: [(Source, &str); 7] = [
    (
        Source::AbsentSnapshot("emu-source-order-nosnap"),
        "a DB snapshot this Region holds nothing under",
    ),
    (
        Source::AbsentSnapshot("emu-source-order-nosnap-7a3f21"),
        "another DB snapshot identifier this Region holds nothing under",
    ),
    (
        Source::AbsentClusterSnapshot("emu-source-order-nocluster-snap"),
        "a DB cluster snapshot this Region holds nothing under",
    ),
    (
        Source::AbsentClusterSnapshot("EMU-SOURCE-ORDER-NOCLUSTER-SNAP-2"),
        "a DB cluster snapshot identifier written in upper case",
    ),
    (
        Source::AbsentCluster("emu-source-order-nocluster"),
        "a DB cluster this Region holds nothing under",
    ),
    (
        Source::AbsentCluster("emu-source-order-nocluster-9f12"),
        "another DB cluster identifier this Region holds nothing under",
    ),
    (
        Source::NoRdsArn,
        "a value that is no Amazon RDS ARN of an exportable resource",
    ),
];

/// A value that is no Amazon RDS ARN of a source an export reads: a DB INSTANCE, which no
/// export reads.
fn no_rds_arn() -> String {
    format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:emu-source-order-instance")
}

/// Everything the table needs: the snapshot the controls export, the destination bucket, the
/// keys and the roles the rows name.
struct Fixture {
    router: MultiServiceRouter,
    /// A destination this Region's object store really holds.
    bucket: String,
    /// The ARN of the DB snapshot this fixture really took.
    snapshot_arn: String,
    /// An ENABLED key this emulator's KMS holds, by its ARN.
    key_arn: String,
    /// A key it holds DISABLED, by its id.
    disabled_key: String,
    /// A role the export principal can assume that is granted the export's calls on the
    /// destination.
    role_arn: String,
    /// A role IAM holds that is trusted by another service principal.
    untrusting_role: String,
    /// A role the export can assume, carrying no identity policy at all.
    unprivileged_role: String,
}

impl Fixture {
    /// The `SourceArn` one row passes.
    fn source_arn(&self, source: Source) -> String {
        match source {
            Source::AbsentSnapshot(identifier) => {
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:{identifier}")
            }
            Source::AbsentClusterSnapshot(identifier) => {
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster-snapshot:{identifier}")
            }
            Source::AbsentCluster(identifier) => {
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster:{identifier}")
            }
            Source::NoRdsArn => no_rds_arn(),
            Source::HeldSnapshot => self.snapshot_arn.clone(),
        }
    }

    /// The `S3BucketName`, `IamRoleArn` and `KmsKeyId` one row passes.
    fn destination_key_and_role(&self, broken: AlsoBroken) -> (String, String, String) {
        let bucket = match broken {
            AlsoBroken::BucketMalformed => MALFORMED_BUCKET.to_string(),
            AlsoBroken::BucketAbsent => ABSENT_BUCKET.to_string(),
            _ => self.bucket.clone(),
        };
        let key = match broken {
            AlsoBroken::KeyAbsent => absent_key_arn(),
            AlsoBroken::KeyDisabled => self.disabled_key.clone(),
            _ => self.key_arn.clone(),
        };
        let role_arn = match broken {
            AlsoBroken::RoleAbsent => absent_role_arn(),
            AlsoBroken::RoleUntrusting => self.untrusting_role.clone(),
            AlsoBroken::RoleUnprivileged => self.unprivileged_role.clone(),
            _ => self.role_arn.clone(),
        };
        (bucket, key, role_arn)
    }

    /// The parameters of one `StartExportTask` call.
    fn request(
        &self,
        identifier: &str,
        source: Source,
        broken: AlsoBroken,
    ) -> [(&'static str, String); 5] {
        let (bucket, key, role_arn) = self.destination_key_and_role(broken);
        params![
            "ExportTaskIdentifier" => identifier,
            "SourceArn" => self.source_arn(source),
            "S3BucketName" => bucket,
            "IamRoleArn" => role_arn,
            "KmsKeyId" => key,
        ]
    }
}

/// What the rule requires for one row: the status, the awsQuery code and the exact message,
/// or `None` for the row that has to be ACCEPTED.
type Expected = Option<(u16, &'static str, String)>;

/// The answer the SOURCE of a row decides, for every source this Region resolves nothing for.
fn source_refusal(fixture: &Fixture, source: Source) -> Expected {
    let named = fixture.source_arn(source);
    match source {
        Source::AbsentSnapshot(identifier) => Some((
            404,
            "DBSnapshotNotFound",
            snapshot_not_found("DBSnapshot", identifier),
        )),
        Source::AbsentClusterSnapshot(identifier) => Some((
            404,
            "DBClusterSnapshotNotFoundFault",
            snapshot_not_found("DBClusterSnapshot", identifier),
        )),
        Source::AbsentCluster(identifier) => Some((
            404,
            "DBClusterNotFoundFault",
            cluster_not_found(identifier),
        )),
        Source::NoRdsArn => Some((400, "InvalidParameterValue", not_an_export_source(&named))),
        // The control axis: a source this Region HOLDS leaves the rest of the request to
        // answer.
        Source::HeldSnapshot => None,
    }
}

/// The answer the rest of the request decides, for a row whose source resolves.
fn other_refusal(fixture: &Fixture, broken: AlsoBroken) -> Expected {
    let (bucket, key, role_arn) = fixture.destination_key_and_role(broken);
    match broken {
        AlsoBroken::Nothing => None,
        AlsoBroken::KeyAbsent | AlsoBroken::KeyDisabled => Some((
            400,
            "KMSKeyNotAccessibleFault",
            key_not_accessible(&key),
        )),
        AlsoBroken::BucketMalformed | AlsoBroken::BucketAbsent => {
            Some((400, "InvalidS3BucketFault", invalid_bucket(&bucket)))
        }
        // An `IamRoleArn` IAM resolves no role for leaves the export's KMS grant with no
        // principal to be created for, which this operation answers as the key fault in its
        // generic wording naming the key the reference resolved to.
        AlsoBroken::RoleAbsent => Some((
            400,
            "KMSKeyNotAccessibleFault",
            grant_not_created(&fixture.key_arn),
        )),
        AlsoBroken::RoleUntrusting => Some((404, "IamRoleNotFound", role_not_found(&role_arn))),
        AlsoBroken::RoleUnprivileged => Some((
            400,
            "IamRoleMissingPermissions",
            missing_permissions(&role_arn, FIRST_DESTINATION_CALL, &bucket),
        )),
    }
}

/// What one row requires, over both axes: the KEY's own condition is answered first, then the
/// SOURCE, then everything else the request carries.
fn expected_answer(fixture: &Fixture, source: Source, broken: AlsoBroken) -> Expected {
    if matches!(broken, AlsoBroken::KeyAbsent | AlsoBroken::KeyDisabled) {
        return other_refusal(fixture, broken);
    }
    match source {
        Source::HeldSnapshot => other_refusal(fixture, broken),
        named => source_refusal(fixture, named),
    }
}

/// Stand the fixture up: an available DB instance, an available snapshot of it, the
/// destination bucket, the two keys and the three roles.
async fn fixture() -> Fixture {
    let (router, _engine) = emulator();
    let instance = "emu-source-order-instance";
    available_instance(&router, instance, "mysql").await;

    let snapshot = "emu-source-order-snapshot";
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

    let bucket = "emu-source-order-destination".to_string();
    create_bucket(&router, &bucket, REGION).await;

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
    let disabled_key = kms(&router)
        .create_key()
        .description("a key the export may not encrypt under")
        .send()
        .await
        .expect("the emulated KMS creates the second key")
        .key_metadata()
        .map(|metadata| metadata.key_id().to_string())
        .expect("the created key reports its id");
    kms(&router)
        .disable_key()
        .key_id(&disabled_key)
        .send()
        .await
        .expect("the emulated KMS disables the key");

    let role_arn = role(
        &router,
        "emu-source-order-export-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        Some(export_role_policy("*")),
    )
    .await;
    // Trusted by the Amazon RDS service principal rather than by the EXPORT one: a role IAM
    // holds that the export cannot act as.
    let untrusting_role = role(
        &router,
        "emu-source-order-untrusting-role",
        st::RDS_SERVICE_PRINCIPAL,
        Some(export_role_policy("*")),
    )
    .await;
    let unprivileged_role = role(
        &router,
        "emu-source-order-bare-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        None,
    )
    .await;

    Fixture {
        bucket,
        snapshot_arn: format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:{snapshot}"),
        key_arn,
        disabled_key,
        role_arn,
        untrusting_role,
        unprivileged_role,
        router,
    }
}

/// Make one call and judge it against what the rule requires: the status, the awsQuery
/// `<Code>` and the exact `<Message>` of a refusal, or the identifier an accepted export
/// reports.
async fn drive(
    fixture: &Fixture,
    case: &str,
    identifier: &str,
    source: Source,
    broken: AlsoBroken,
    expected: Expected,
) {
    let answered = call(
        &fixture.router,
        "StartExportTask",
        &fixture.request(identifier, source, broken),
    )
    .await;
    match expected {
        Some((status, code, message)) => {
            let body = expect_error(case, answered, status, code);
            let answered_message = text(&body, "Message");
            assert_eq!(
                answered_message, message,
                "case {case:?}: expected the message {message:?}, got {answered_message:?} in \
                 {body}"
            );
            let kind = text(&body, "Type");
            assert_eq!(
                kind, "Sender",
                "case {case:?}: expected a Sender fault, got {kind:?} in {body}"
            );
            // A refused export records nothing: the Region holds no task under the identifier.
            let reported = expect_ok(
                case,
                call(
                    &fixture.router,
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
        None => {
            let body = expect_ok(case, answered);
            let reported = text(&body, "ExportTaskIdentifier");
            assert_eq!(
                reported, identifier,
                "case {case:?}: expected the accepted export to report its own identifier, got \
                 {reported:?} in {body}"
            );
        }
    }
}

/// Rule: a `SourceArn` this Region resolves no exportable resource for is refused with that
/// resource type's own not-found fault, whatever destination or role the request carries —
/// the encryption key's own condition being the one answered ahead of it.
#[tokio::test]
async fn an_unresolvable_export_source_is_answered_before_the_bucket_and_role() {
    let fixture = fixture().await;
    for (source_index, (source, source_case)) in SOURCES.iter().enumerate() {
        for (broken_index, (broken, broken_case)) in ALSO_BROKEN.iter().enumerate() {
            let case = format!("{source_case}, with {broken_case}");
            let identifier = format!("emu-source-order-{source_index}-{broken_index}");
            let expected = expected_answer(&fixture, *source, *broken);
            drive(&fixture, &case, &identifier, *source, *broken, expected).await;
        }
    }
}

/// The controls: against a source this Region really HOLDS, each of the same eight conditions
/// is answered with its own fault, and the request with nothing wrong is accepted — so the
/// table above cannot pass against a handler that answers every request with the source.
#[tokio::test]
async fn a_source_that_resolves_leaves_the_rest_of_the_request_to_answer() {
    let fixture = fixture().await;
    for (index, (broken, broken_case)) in ALSO_BROKEN.iter().enumerate() {
        let case = format!("a source this Region holds, with {broken_case}");
        let identifier = format!("emu-source-order-control-{index}");
        let expected = expected_answer(&fixture, Source::HeldSnapshot, *broken);
        drive(
            &fixture,
            &case,
            &identifier,
            Source::HeldSnapshot,
            *broken,
            expected,
        )
        .await;
    }
}
