// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal `StartExportTask` answers when the encryption KEY is unusable and some OTHER
//! input of the same request is broken too.
//!
//! RULE: `KmsKeyId` is "the ID of the Amazon Web Services KMS key to use to encrypt the data
//! exported to Amazon S3", so an export that could not be encrypted under the key it names
//! cannot run at all — the key's OWN condition (the Region holds nothing under the reference,
//! or holds it disabled) is answered with the modelled `KMSKeyNotAccessibleFault` (HTTP 400,
//! awsQuery code `KMSKeyNotAccessibleFault`), worded as that key's own absence, AHEAD of every
//! condition that is decided from this service's stored state or from another service's answer:
//! the export source, the destination bucket, the export role and the task identifier. A
//! request whose key IS usable still earns each of those conditions' own fault, with its own
//! status, code and sentence, so neither input hides the other.
//!
//! The rows span what the rule generalises over — the other broken input is, in turn, the
//! SOURCE this Region holds nothing under, a destination whose NAME no bucket can carry, a
//! well-formed destination the object store holds nothing under, a destination that exists in
//! ANOTHER Region, a role this account's IAM resolves nothing for, a role that does not trust
//! the export principal, a role granted nothing on the destination, an identifier an export is
//! already running under, and three of them broken at once — crossed with WHY the key is
//! unusable (the Region holds nothing under the reference, written as a key ARN and as a bare
//! key id, and the Region holds the key disabled).
//!
//! Every row is driven TWICE: once with the unusable key, which must earn the key's own fault,
//! and once with the usable key this fixture created, which must earn the other input's fault.
//! The second call is what keeps the rows honest — a row that is not really broken would pass
//! the first assertion against a handler that refuses everything.
//!
//! Every call goes over the wire as a real awsQuery form POST, with Amazon S3, IAM and KMS
//! mounted beside this service on ONE engine exactly as the assembled router mounts them, so
//! the key is one KMS really holds, the role one IAM really holds and the destination one
//! Amazon S3 really holds.
//!
//! Sources: `smithy_query(query="operation", operation="StartExportTask")` for the faults this
//! operation binds, their HTTP statuses and their awsQuery codes.

use crate::db_instances::{call, expect_error, expect_ok, text, texts, REGION};
use crate::lifecycle_poll_loops::poll_until;
use crate::rds_s3_integration::{
    available_instance, create_bucket, emulator, export_role_policy, kms, role,
};
use service_com_amazonaws_rds_amazonrdsv19::state as st;
use smithy_server_runtime::MultiServiceRouter;

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// A second Region, for the row whose destination exists outside the export's own.
const OTHER_REGION: &str = "eu-west-1";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The sentence the key's own condition is refused with: the key reference echoed exactly as
/// the request wrote it is its only variable part.
fn key_not_accessible(key_id: &str) -> String {
    format!("The KMS key {key_id} doesn't exist or is disabled.")
}

/// The other sentence this fault carries — the grant that is created FOR the export role could
/// not be created, because the role resolves to nothing. It names the KEY the reference
/// resolved to, and the row below pins that the key's own absence is NOT worded this way.
fn grant_not_created(key: &str) -> String {
    format!(
        "The specified KMS key [{key}] does not exist, is not enabled or you do not have \
         permissions to access it."
    )
}

/// A key ARN KMS holds nothing under.
fn absent_key_arn() -> String {
    format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/7c1e4a93-20bd-4e8f-ae51-0b6d93f2c417")
}

/// A bare key id KMS holds nothing under — the other form `KmsKeyId` admits.
const ABSENT_KEY_ID: &str = "9d2a6fb1-4c37-48ea-bb05-1e7f3a6c9d24";

/// Why the key one row names is unusable.
#[derive(Clone, Copy)]
enum UnusableKey {
    /// A key ARN KMS holds nothing under.
    AbsentArn,
    /// A bare key id KMS holds nothing under.
    AbsentId,
    /// A key KMS holds DISABLED, named by its id.
    Disabled,
}

/// What a row passes as `SourceArn`.
#[derive(Clone, Copy)]
enum Source {
    /// The DB snapshot this fixture really took.
    Held,
    /// A DB snapshot that was never created.
    Absent,
}

/// What a row passes as `S3BucketName`.
#[derive(Clone, Copy)]
enum Bucket {
    /// The destination this Region's object store really holds.
    Held,
    /// A name outside Amazon S3's general-purpose bucket naming rules, which no bucket can
    /// carry in any account.
    MalformedName,
    /// A well-formed name the object store holds no bucket under.
    AbsentHere,
    /// A bucket that EXISTS, in another Region.
    InAnotherRegion,
}

/// What a row passes as `IamRoleArn`.
#[derive(Clone, Copy)]
enum Role {
    /// The export role this fixture created: assumable and granted the export's calls.
    Export,
    /// A well-formed role ARN of this account IAM holds no role under.
    AbsentInIam,
    /// A role IAM holds whose trust policy omits the export principal.
    Untrusted,
    /// A role the export may assume that is granted nothing on the destination.
    Unprivileged,
}

/// Which `ExportTaskIdentifier` a row names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Identifier {
    /// One this Region holds no task under.
    Fresh,
    /// The identifier the fixture's accepted export is already running under.
    AlreadyRunning,
}

/// One row: the other broken input, and the fault it earns once the key is usable.
struct Row {
    case: &'static str,
    identifier: &'static str,
    which_identifier: Identifier,
    key: UnusableKey,
    source: Source,
    bucket: Bucket,
    role: Role,
    /// The status and awsQuery code the row earns under the USABLE key.
    with_usable_key: (u16, &'static str),
}

/// The rows: one per condition that is decided from stored state or from another service's
/// answer, plus one request broken in three ways at once.
const ROWS: &[Row] = &[
    Row {
        case: "a DB snapshot source that was never created",
        identifier: "emu-key-rank-source",
        which_identifier: Identifier::Fresh,
        key: UnusableKey::AbsentArn,
        source: Source::Absent,
        bucket: Bucket::Held,
        role: Role::Export,
        with_usable_key: (404, "DBSnapshotNotFound"),
    },
    Row {
        case: "a destination whose name no bucket can carry",
        identifier: "emu-key-rank-bucket-name",
        which_identifier: Identifier::Fresh,
        key: UnusableKey::AbsentId,
        source: Source::Held,
        bucket: Bucket::MalformedName,
        role: Role::Export,
        with_usable_key: (400, "InvalidS3BucketFault"),
    },
    Row {
        case: "a destination the object store holds nothing under",
        identifier: "emu-key-rank-bucket-absent",
        which_identifier: Identifier::Fresh,
        key: UnusableKey::Disabled,
        source: Source::Held,
        bucket: Bucket::AbsentHere,
        role: Role::Export,
        with_usable_key: (400, "InvalidS3BucketFault"),
    },
    Row {
        case: "a destination that exists in another Region",
        identifier: "emu-key-rank-bucket-region",
        which_identifier: Identifier::Fresh,
        key: UnusableKey::AbsentArn,
        source: Source::Held,
        bucket: Bucket::InAnotherRegion,
        role: Role::Export,
        with_usable_key: (400, "InvalidParameterValue"),
    },
    Row {
        case: "a role ARN this account's IAM resolves no role for",
        identifier: "emu-key-rank-role-absent",
        which_identifier: Identifier::Fresh,
        key: UnusableKey::AbsentId,
        source: Source::Held,
        bucket: Bucket::Held,
        role: Role::AbsentInIam,
        with_usable_key: (400, "KMSKeyNotAccessibleFault"),
    },
    Row {
        case: "a role whose trust policy omits the export principal",
        identifier: "emu-key-rank-role-trust",
        which_identifier: Identifier::Fresh,
        key: UnusableKey::Disabled,
        source: Source::Held,
        bucket: Bucket::Held,
        role: Role::Untrusted,
        with_usable_key: (404, "IamRoleNotFound"),
    },
    Row {
        case: "a role granted nothing on the destination",
        identifier: "emu-key-rank-role-permissions",
        which_identifier: Identifier::Fresh,
        key: UnusableKey::AbsentArn,
        source: Source::Held,
        bucket: Bucket::Held,
        role: Role::Unprivileged,
        with_usable_key: (400, "IamRoleMissingPermissions"),
    },
    Row {
        case: "an identifier an export is already running under",
        identifier: ACCEPTED_IDENTIFIER,
        which_identifier: Identifier::AlreadyRunning,
        key: UnusableKey::AbsentId,
        source: Source::Held,
        bucket: Bucket::Held,
        role: Role::Export,
        with_usable_key: (400, "ExportTaskAlreadyExists"),
    },
    Row {
        case: "a source, a destination and a role broken at once",
        identifier: "emu-key-rank-everything",
        which_identifier: Identifier::Fresh,
        key: UnusableKey::Disabled,
        source: Source::Absent,
        bucket: Bucket::AbsentHere,
        role: Role::Untrusted,
        // Once the key is usable the source answers, because an export is judged against the
        // data it would read before the destination it would write or the identity it would
        // run as.
        with_usable_key: (404, "DBSnapshotNotFound"),
    },
];

/// The identifier the fixture's accepted export runs under, which one row names again.
const ACCEPTED_IDENTIFIER: &str = "emu-key-rank-accepted";

/// The identifier of the DB snapshot no row ever creates.
const ABSENT_SNAPSHOT: &str = "emu-key-rank-no-such-snapshot";

/// A well-formed destination name the object store holds nothing under.
const ABSENT_BUCKET: &str = "emu-key-rank-no-such-bucket";

/// A destination name outside Amazon S3's general-purpose bucket naming rules: those names are
/// lowercase, so an uppercase one names no bucket in any account.
const MALFORMED_BUCKET: &str = "EMU-Key-Rank-Destination";

/// Everything the table needs.
struct Fixture {
    router: MultiServiceRouter,
    /// A destination this Region's object store really holds.
    bucket: String,
    /// A destination the object store holds in ANOTHER Region.
    elsewhere_bucket: String,
    /// The ARN of the DB snapshot this fixture really took.
    snapshot_arn: String,
    /// An ENABLED key this emulator's KMS holds, by its ARN.
    key_arn: String,
    /// A key it holds DISABLED, by its id.
    disabled_key: String,
    /// A role the export can assume that is granted the export's calls.
    role_arn: String,
    /// A role IAM holds that does not trust the export principal.
    untrusted_role_arn: String,
    /// A role the export can assume that is granted nothing on the destination.
    unprivileged_role_arn: String,
}

impl Fixture {
    /// The unusable `KmsKeyId` one row passes.
    fn unusable_key(&self, key: UnusableKey) -> String {
        match key {
            UnusableKey::AbsentArn => absent_key_arn(),
            UnusableKey::AbsentId => ABSENT_KEY_ID.to_string(),
            UnusableKey::Disabled => self.disabled_key.clone(),
        }
    }

    /// The `SourceArn` one row passes.
    fn source(&self, source: Source) -> String {
        match source {
            Source::Held => self.snapshot_arn.clone(),
            Source::Absent => {
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:{ABSENT_SNAPSHOT}")
            }
        }
    }

    /// The `S3BucketName` one row passes.
    fn bucket(&self, bucket: Bucket) -> String {
        match bucket {
            Bucket::Held => self.bucket.clone(),
            Bucket::MalformedName => MALFORMED_BUCKET.to_string(),
            Bucket::AbsentHere => ABSENT_BUCKET.to_string(),
            Bucket::InAnotherRegion => self.elsewhere_bucket.clone(),
        }
    }

    /// The `IamRoleArn` one row passes.
    fn role(&self, role: Role) -> String {
        match role {
            Role::Export => self.role_arn.clone(),
            Role::AbsentInIam => format!("arn:aws:iam::{ACCOUNT}:role/emu-key-rank-no-such-role"),
            Role::Untrusted => self.untrusted_role_arn.clone(),
            Role::Unprivileged => self.unprivileged_role_arn.clone(),
        }
    }

    /// One `StartExportTask` call's parameters.
    fn request(&self, row: &Row, key_id: &str) -> [(&'static str, String); 5] {
        params![
            "ExportTaskIdentifier" => row.identifier,
            "SourceArn" => self.source(row.source),
            "S3BucketName" => self.bucket(row.bucket),
            "IamRoleArn" => self.role(row.role),
            "KmsKeyId" => key_id,
        ]
    }
}

/// Stand the fixture up: an available DB instance, an available snapshot of it, the two
/// destinations, the two keys, the three roles, and the accepted export one row names again.
async fn fixture() -> Fixture {
    let (router, _engine) = emulator();
    let instance = "emu-key-rank-instance";
    available_instance(&router, instance, "mysql").await;

    let snapshot = "emu-key-rank-snapshot";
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

    let bucket = "emu-key-rank-destination".to_string();
    create_bucket(&router, &bucket, REGION).await;
    let elsewhere_bucket = "emu-key-rank-elsewhere".to_string();
    create_bucket(&router, &elsewhere_bucket, OTHER_REGION).await;

    let key_arn = kms(&router)
        .create_key()
        .description("the export's encryption key")
        .send()
        .await
        .expect("the emulated KMS creates the export key")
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

    // Granted the export's calls on EVERY bucket, so the destination rows carry nothing about
    // the role's own authorization.
    let role_arn = role(
        &router,
        "emu-key-rank-export-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        Some(export_role_policy("*")),
    )
    .await;
    let untrusted_role_arn = role(
        &router,
        "emu-key-rank-untrusted-role",
        st::RDS_SERVICE_PRINCIPAL,
        Some(export_role_policy("*")),
    )
    .await;
    let unprivileged_role_arn = role(
        &router,
        "emu-key-rank-unprivileged-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        None,
    )
    .await;

    let fixture = Fixture {
        bucket,
        elsewhere_bucket,
        snapshot_arn: format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:{snapshot}"),
        key_arn,
        disabled_key,
        role_arn,
        untrusted_role_arn,
        unprivileged_role_arn,
        router,
    };

    // The export the already-running row names again: a request that is broken in no way at
    // all, so the identifier really is taken.
    let accepted = expect_ok(
        "the accepted export",
        call(
            &fixture.router,
            "StartExportTask",
            &params![
                "ExportTaskIdentifier" => ACCEPTED_IDENTIFIER,
                "SourceArn" => fixture.snapshot_arn,
                "S3BucketName" => fixture.bucket,
                "IamRoleArn" => fixture.role_arn,
                "KmsKeyId" => fixture.key_arn,
            ],
        )
        .await,
    );
    assert_eq!(
        text(&accepted, "ExportTaskIdentifier"),
        ACCEPTED_IDENTIFIER,
        "the accepted export reports the identifier it was started under, got {accepted}"
    );

    fixture
}

/// The key reference a row's refusal has to name, and the sentence it has to carry: the
/// reference exactly as the request wrote it.
fn expected_key_message(fixture: &Fixture, row: &Row) -> String {
    key_not_accessible(&fixture.unusable_key(row.key))
}

/// RULE: the key's own condition is answered ahead of every condition decided from stored
/// state or from another service's answer, and a usable key leaves each of those to answer
/// with its own status, code and sentence.
#[tokio::test]
async fn an_unusable_export_key_outranks_every_other_broken_input() {
    let fixture = fixture().await;

    for row in ROWS {
        let case = row.case;

        // The unusable key: the key's own fault, in the key's own sentence, whatever else the
        // request got wrong.
        let unusable = fixture.unusable_key(row.key);
        let body = expect_error(
            case,
            call(
                &fixture.router,
                "StartExportTask",
                &fixture.request(row, &unusable),
            )
            .await,
            400,
            "KMSKeyNotAccessibleFault",
        );
        let message = text(&body, "Message");
        let expected = expected_key_message(&fixture, row);
        assert_eq!(
            message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?} in {body}"
        );
        // And the refusal names the broken KEY and nothing else: the other broken inputs are
        // not reported at all.
        for named in [
            ABSENT_SNAPSHOT,
            ABSENT_BUCKET,
            MALFORMED_BUCKET,
            "emu-key-rank-no-such-role",
        ] {
            assert!(
                !message.contains(named),
                "case {case:?}: the key's refusal names only the key, but {message:?} \
                 mentions {named:?}"
            );
        }

        // The same request with the key this Region really holds enabled: the other broken
        // input answers, in its own class.
        let (status, code) = row.with_usable_key;
        let other = call(
            &fixture.router,
            "StartExportTask",
            &fixture.request(row, &fixture.key_arn),
        )
        .await;
        let other_body = expect_error(case, other, status, code);
        let other_message = text(&other_body, "Message");
        assert_ne!(
            other_message, expected,
            "case {case:?}: a usable key leaves the other input to answer, but the refusal \
             still carried the key's own sentence in {other_body}"
        );
        // The one row whose other broken input is ALSO this fault keeps the other sentence it
        // carries: the grant that is created for the export role could not be created, naming
        // the key the request's reference resolved to.
        if matches!(row.role, Role::AbsentInIam) {
            let grant = grant_not_created(&fixture.key_arn);
            assert_eq!(
                other_message, grant,
                "case {case:?}: expected the grant sentence {grant:?}, got \
                 {other_message:?} in {other_body}"
            );
        }

        // Nothing of either refused export is recorded — except where the row named the
        // identifier the fixture's accepted export already holds, which stays exactly one task.
        let reported = expect_ok(
            case,
            call(
                &fixture.router,
                "DescribeExportTasks",
                &params!["ExportTaskIdentifier" => row.identifier],
            )
            .await,
        );
        let recorded = texts(&reported, "ExportTaskIdentifier");
        let wanted: Vec<String> = if row.which_identifier == Identifier::AlreadyRunning {
            vec![ACCEPTED_IDENTIFIER.to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            recorded, wanted,
            "case {case:?}: expected the region to hold {wanted:?} under this identifier, got \
             {recorded:?} in {reported}"
        );
    }
}
