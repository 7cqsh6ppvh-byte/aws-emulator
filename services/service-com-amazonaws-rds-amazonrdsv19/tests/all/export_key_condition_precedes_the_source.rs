// SPDX-License-Identifier: CC0-1.0

//! WHICH of `StartExportTask`'s two unresolvable inputs is reported when both are broken: the
//! encryption KEY's own condition is decided before the export's SOURCE is resolved.
//!
//! Every call goes over the wire as a real awsQuery form POST, with Amazon S3, IAM and KMS
//! mounted beside this service on ONE engine exactly as the assembled router mounts them, so
//! the key is one KMS really holds, the role one IAM really holds and the destination one
//! Amazon S3 really holds.
//!
//! RULE: `KmsKeyId` is "the ID of the Amazon Web Services KMS key to use to encrypt the data
//! exported to Amazon S3", and an export that could not be encrypted under the key it names
//! cannot run whatever else the request carries — so a key the Region holds nothing usable
//! under is refused with the modelled `KMSKeyNotAccessibleFault` (HTTP 400, awsQuery code
//! `KMSKeyNotAccessibleFault`), worded as the key's own absence, BEFORE `SourceArn` is resolved
//! against this Region's snapshots and clusters. A request whose key IS usable still earns the
//! not-found fault of the source ARN's own resource type (HTTP 404), so neither input hides the
//! other.
//!
//! The rows span what the rule generalises over: WHY the key resolves to nothing usable (KMS
//! holds nothing under the reference, and KMS holds it DISABLED), the FORM of the reference the
//! request wrote (a key ARN and a bare key id — the sentence echoes it as written), and which
//! kind of source the request named beside it (a DB snapshot, a DB cluster snapshot and a DB
//! cluster this Region holds nothing under, and the snapshot it really holds).
//!
//! Sources: `smithy_query(query="operation", operation="StartExportTask")` for the faults,
//! their HTTP statuses and their awsQuery codes.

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

/// The sentence the key's own condition is refused with: the key reference echoed exactly as
/// the request wrote it is its only variable part.
fn key_not_accessible(key_id: &str) -> String {
    format!("The KMS key {key_id} doesn't exist or is disabled.")
}

/// The sentence a snapshot source this Region holds nothing under is refused with.
fn snapshot_not_found(resource: &str, identifier: &str) -> String {
    format!("{resource} {identifier} not found.")
}

/// The sentence a DB CLUSTER source this Region holds no cluster under is refused with.
fn cluster_not_found(identifier: &str) -> String {
    format!("DB cluster {identifier} was not found.")
}

/// A key ARN KMS holds nothing under.
fn absent_key_arn() -> String {
    format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/3f8d1c02-5a77-4b19-9e42-7c5b1d8e0a31")
}

/// A bare key id KMS holds nothing under — the other form `KmsKeyId` admits, so the sentence
/// is pinned over both.
const ABSENT_KEY_ID: &str = "41b7e2c6-0d94-4a5f-8b3e-6c2f9a71d508";

/// Everything the table needs.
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
    /// A role the export principal can assume that is granted the export's calls.
    role_arn: String,
}

/// Which key one row names.
#[derive(Clone, Copy)]
enum Key {
    /// A key ARN KMS holds nothing under.
    AbsentArn,
    /// A bare key id KMS holds nothing under.
    AbsentId,
    /// A key KMS holds DISABLED, named by its id.
    Disabled,
    /// The enabled key this fixture created, named by its ARN.
    Usable,
}

/// Which source one row names.
#[derive(Clone, Copy)]
enum Source {
    AbsentSnapshot,
    AbsentClusterSnapshot,
    AbsentCluster,
    HeldSnapshot,
}

/// The identifier each absent source carries, so the sentence has something to name.
const ABSENT_SNAPSHOT: &str = "emu-key-first-nosnap";
const ABSENT_CLUSTER_SNAPSHOT: &str = "emu-key-first-nocluster-snap";
const ABSENT_CLUSTER: &str = "emu-key-first-nocluster";

impl Fixture {
    /// The `KmsKeyId` one row passes.
    fn key(&self, key: Key) -> String {
        match key {
            Key::AbsentArn => absent_key_arn(),
            Key::AbsentId => ABSENT_KEY_ID.to_string(),
            Key::Disabled => self.disabled_key.clone(),
            Key::Usable => self.key_arn.clone(),
        }
    }

    /// The `SourceArn` one row passes.
    fn source(&self, source: Source) -> String {
        match source {
            Source::AbsentSnapshot => {
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:{ABSENT_SNAPSHOT}")
            }
            Source::AbsentClusterSnapshot => {
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster-snapshot:{ABSENT_CLUSTER_SNAPSHOT}")
            }
            Source::AbsentCluster => {
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster:{ABSENT_CLUSTER}")
            }
            Source::HeldSnapshot => self.snapshot_arn.clone(),
        }
    }
}

/// What the rule requires of one row: the status, the awsQuery code and the exact message, or
/// `None` for the row that has to be ACCEPTED.
type Expected = Option<(u16, &'static str, String)>;

/// The answer one row earns: the key's own fault whenever the key is unusable, else the
/// source's own fault, else acceptance.
fn expected(fixture: &Fixture, key: Key, source: Source) -> Expected {
    if !matches!(key, Key::Usable) {
        return Some((
            400,
            "KMSKeyNotAccessibleFault",
            key_not_accessible(&fixture.key(key)),
        ));
    }
    match source {
        Source::AbsentSnapshot => Some((
            404,
            "DBSnapshotNotFound",
            snapshot_not_found("DBSnapshot", ABSENT_SNAPSHOT),
        )),
        Source::AbsentClusterSnapshot => Some((
            404,
            "DBClusterSnapshotNotFoundFault",
            snapshot_not_found("DBClusterSnapshot", ABSENT_CLUSTER_SNAPSHOT),
        )),
        Source::AbsentCluster => Some((
            404,
            "DBClusterNotFoundFault",
            cluster_not_found(ABSENT_CLUSTER),
        )),
        Source::HeldSnapshot => None,
    }
}

/// Stand the fixture up: an available DB instance, an available snapshot of it, the
/// destination bucket, the two keys and the export role.
async fn fixture() -> Fixture {
    let (router, _engine) = emulator();
    let instance = "emu-key-first-instance";
    available_instance(&router, instance, "mysql").await;

    let snapshot = "emu-key-first-snapshot";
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

    let bucket = "emu-key-first-destination".to_string();
    create_bucket(&router, &bucket, REGION).await;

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

    let role_arn = role(
        &router,
        "emu-key-first-export-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        Some(export_role_policy("*")),
    )
    .await;

    Fixture {
        bucket,
        snapshot_arn: format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:{snapshot}"),
        key_arn,
        disabled_key,
        role_arn,
        router,
    }
}

/// Make one call and judge it against what the rule requires, and against the task record: a
/// refused export records nothing.
async fn drive(
    fixture: &Fixture,
    case: &str,
    identifier: &str,
    key: Key,
    source: Source,
    expected: Expected,
) {
    let answered = call(
        &fixture.router,
        "StartExportTask",
        &params![
            "ExportTaskIdentifier" => identifier,
            "SourceArn" => fixture.source(source),
            "S3BucketName" => fixture.bucket,
            "IamRoleArn" => fixture.role_arn,
            "KmsKeyId" => fixture.key(key),
        ],
    )
    .await;
    match expected {
        Some((status, code, message)) => {
            let body = expect_error(case, answered, status, code);
            let stated = text(&body, "Message");
            assert_eq!(
                stated, message,
                "case {case:?}: expected the message {message:?}, got {stated:?} in {body}"
            );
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

/// Every key condition the first axis spans, with the case text each contributes.
const KEYS: [(Key, &str); 4] = [
    (Key::AbsentArn, "a key ARN KMS holds nothing under"),
    (Key::AbsentId, "a key id KMS holds nothing under"),
    (Key::Disabled, "a key KMS holds disabled"),
    (Key::Usable, "the key KMS holds enabled"),
];

/// Every source the second axis spans, with the case text each contributes.
const SOURCES: [(Source, &str); 4] = [
    (Source::AbsentSnapshot, "a DB snapshot that was never created"),
    (
        Source::AbsentClusterSnapshot,
        "a DB cluster snapshot that was never created",
    ),
    (Source::AbsentCluster, "a DB cluster that was never created"),
    (Source::HeldSnapshot, "the snapshot this Region holds"),
];

/// RULE: the key's own condition is answered ahead of the source, and a usable key leaves the
/// source to answer.
#[tokio::test]
async fn an_unusable_export_key_is_answered_before_the_source_is_resolved() {
    let fixture = fixture().await;
    for (key_index, (key, key_case)) in KEYS.iter().enumerate() {
        for (source_index, (source, source_case)) in SOURCES.iter().enumerate() {
            let case = format!("{key_case}, beside {source_case}");
            let identifier = format!("emu-key-first-{key_index}-{source_index}");
            let expected = expected(&fixture, *key, *source);
            drive(&fixture, &case, &identifier, *key, *source, expected).await;
        }
    }
}
