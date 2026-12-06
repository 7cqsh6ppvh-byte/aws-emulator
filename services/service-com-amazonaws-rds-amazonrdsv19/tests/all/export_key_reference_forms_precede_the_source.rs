// SPDX-License-Identifier: CC0-1.0

//! WHICH SPELLING of `StartExportTask`'s `KmsKeyId` the export's key is judged from — and the
//! key's own condition decided ahead of the export's SOURCE whichever spelling the request
//! wrote.
//!
//! Every call goes over the wire as a real awsQuery form POST, with Amazon S3, IAM and KMS
//! mounted beside this service on ONE engine exactly as the assembled router mounts them, so
//! the key is one KMS really holds, the role one IAM really holds and the destination one
//! Amazon S3 really holds.
//!
//! RULE: `KmsKeyId` names ONE KMS key in any of the spellings the member publishes — "the key
//! ARN, key ID, alias ARN, or alias name" — so the export's key is resolved THROUGH KMS from
//! whichever of them the request carried, and a reference KMS answers nothing usable for (it
//! holds no key under the reference, the reference reaches no key of any account, or the key
//! the reference resolves to is not enabled) is refused with the modelled
//! `KMSKeyNotAccessibleFault` (HTTP 400, awsQuery code `KMSKeyNotAccessibleFault`), worded as
//! the key's own absence and echoing the reference exactly as the request wrote it, BEFORE
//! `SourceArn` is resolved against this Region's snapshots and clusters. A reference that DOES
//! resolve to a usable key leaves the source to answer: the not-found fault of the source's
//! own resource type (HTTP 404) for a source this Region holds nothing under, and the recorded
//! export for the source it holds.
//!
//! The rows span what the rule generalises over: every spelling of a reference KMS resolves
//! nothing under (key ARN, bare key id, alias name, alias ARN), BOTH ARN spellings whose
//! account segment is no account id, so that no account's permission reaches what they
//! address, BOTH spellings of an alias whose target key KMS holds DISABLED — the condition the
//! key spellings are pinned for by [`crate::export_key_condition_precedes_the_source`], which
//! the alias spellings reach only through KMS's own alias resolution — and every spelling of
//! the ONE usable key this fixture created, each crossed with a source this Region holds
//! nothing under and the source it does hold.
//!
//! [`crate::kms_key_reference_no_account_reaches`] pins the same reading of a key reference on
//! the other paths that take one.
//!
//! Sources: `smithy_query(query="operation", operation="StartExportTask")` for the faults,
//! their HTTP statuses and their awsQuery codes;
//! `smithy_query(query="doc", shape="StartExportTaskMessage", member="KmsKeyId")` for the
//! spellings a key reference takes ("the key ARN, key ID, alias ARN, or alias name").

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
fn key_not_accessible(reference: &str) -> String {
    format!("The KMS key {reference} doesn't exist or is disabled.")
}

/// The sentence a DB snapshot source this Region holds nothing under is refused with.
fn snapshot_not_found(identifier: &str) -> String {
    format!("DBSnapshot {identifier} not found.")
}

/// The alias name every row that names an alias of the USABLE key writes.
const USABLE_ALIAS: &str = "alias/emu-key-form-usable";

/// The alias name every row that names an alias of the DISABLED key writes.
const DISABLED_ALIAS: &str = "alias/emu-key-form-disabled";

/// An alias name this account holds no alias under, for the rows whose reference resolves to
/// nothing at all.
const ABSENT_ALIAS: &str = "alias/emu-key-form-absent";

/// A key ARN KMS holds nothing under.
fn absent_key_arn() -> String {
    format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/7c1f4ab8-2d60-4e3a-9f51-0b8ad2c6e417")
}

/// A bare key id KMS holds nothing under — the other spelling that names a key directly.
const ABSENT_KEY_ID: &str = "5d2b90e4-71c3-4a08-8e6d-3f9c15b7d204";

/// The ARN form of the alias `alias_name`, which is the fourth spelling `KmsKeyId` admits.
fn alias_arn(alias_name: &str) -> String {
    format!("arn:aws:kms:{REGION}:{ACCOUNT}:{alias_name}")
}

/// What stands where an account id does in the references whose account segment names no
/// account: an account id is exactly twelve decimal digits (`AccountIdType`'s modelled
/// pattern), so this is none.
const NO_ACCOUNT: &str = "not-an-account";

/// A key ARN whose account segment names no account at all, so no account's permission can
/// cover the key it addresses.
fn unaccounted_key_arn() -> String {
    format!("arn:aws:kms:{REGION}:{NO_ACCOUNT}:key/7c1f4ab8-2d60-4e3a-9f51-0b8ad2c6e417")
}

/// The same in the ALIAS spelling: the alias of the key this fixture really created, carried
/// under an account segment that names no account.
fn unaccounted_alias_arn() -> String {
    format!("arn:aws:kms:{REGION}:{NO_ACCOUNT}:{USABLE_ALIAS}")
}

/// The identifier the absent source carries, so the source's own sentence has something to
/// name.
const ABSENT_SNAPSHOT: &str = "emu-key-form-nosnap";

/// Everything the table needs.
struct Fixture {
    router: MultiServiceRouter,
    /// A destination this Region's object store really holds.
    bucket: String,
    /// The ARN of the DB snapshot this fixture really took.
    snapshot_arn: String,
    /// The ENABLED key this emulator's KMS holds, by its id and by its ARN.
    usable_key_id: String,
    usable_key_arn: String,
    /// A role the export principal can assume that is granted the export's calls.
    role_arn: String,
}

/// Which spelling of which key one row writes into `KmsKeyId`.
#[derive(Clone, Copy)]
enum Reference {
    /// A key ARN KMS holds nothing under.
    AbsentKeyArn,
    /// A bare key id KMS holds nothing under.
    AbsentKeyId,
    /// An alias name this account holds no alias under.
    AbsentAliasName,
    /// The ARN of that same absent alias.
    AbsentAliasArn,
    /// A key ARN whose account segment names no account.
    UnaccountedKeyArn,
    /// An alias ARN whose account segment names no account.
    UnaccountedAliasArn,
    /// An alias name pointing at a key KMS holds DISABLED.
    DisabledAliasName,
    /// The ARN of that alias.
    DisabledAliasArn,
    /// The usable key, by its ARN.
    UsableKeyArn,
    /// The usable key, by its bare id.
    UsableKeyId,
    /// The usable key, by an alias name pointing at it.
    UsableAliasName,
    /// The usable key, by that alias's ARN.
    UsableAliasArn,
}

impl Reference {
    /// Whether KMS resolves this reference to a key the export CAN be encrypted under, which
    /// is what decides whether the key or the source answers the request.
    fn is_usable(self) -> bool {
        matches!(
            self,
            Reference::UsableKeyArn
                | Reference::UsableKeyId
                | Reference::UsableAliasName
                | Reference::UsableAliasArn
        )
    }
}

/// Which source one row names.
#[derive(Clone, Copy)]
enum Source {
    /// A DB snapshot this Region holds nothing under.
    Absent,
    /// The DB snapshot this fixture really took.
    Held,
}

impl Fixture {
    /// The `KmsKeyId` one row passes, in the spelling that row is about.
    fn reference(&self, reference: Reference) -> String {
        match reference {
            Reference::AbsentKeyArn => absent_key_arn(),
            Reference::AbsentKeyId => ABSENT_KEY_ID.to_string(),
            Reference::AbsentAliasName => ABSENT_ALIAS.to_string(),
            Reference::AbsentAliasArn => alias_arn(ABSENT_ALIAS),
            Reference::UnaccountedKeyArn => unaccounted_key_arn(),
            Reference::UnaccountedAliasArn => unaccounted_alias_arn(),
            Reference::DisabledAliasName => DISABLED_ALIAS.to_string(),
            Reference::DisabledAliasArn => alias_arn(DISABLED_ALIAS),
            Reference::UsableKeyArn => self.usable_key_arn.clone(),
            Reference::UsableKeyId => self.usable_key_id.clone(),
            Reference::UsableAliasName => USABLE_ALIAS.to_string(),
            Reference::UsableAliasArn => alias_arn(USABLE_ALIAS),
        }
    }

    /// The `SourceArn` one row passes.
    fn source(&self, source: Source) -> String {
        match source {
            Source::Absent => format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:{ABSENT_SNAPSHOT}"),
            Source::Held => self.snapshot_arn.clone(),
        }
    }
}

/// What the rule requires of one row: the status, the awsQuery code and the exact message, or
/// `None` for the rows that have to be ACCEPTED.
type Expected = Option<(u16, &'static str, String)>;

/// The answer one row earns: the key's own fault whenever the reference resolves to nothing
/// usable, else the source's own fault, else acceptance.
fn expected(fixture: &Fixture, reference: Reference, source: Source) -> Expected {
    if !reference.is_usable() {
        return Some((
            400,
            "KMSKeyNotAccessibleFault",
            key_not_accessible(&fixture.reference(reference)),
        ));
    }
    match source {
        Source::Absent => Some((404, "DBSnapshotNotFound", snapshot_not_found(ABSENT_SNAPSHOT))),
        Source::Held => None,
    }
}

/// Stand the fixture up: an available DB instance, an available snapshot of it, the
/// destination bucket, the two keys with an alias apiece, and the export role.
async fn fixture() -> Fixture {
    let (router, _engine) = emulator();
    let instance = "emu-key-form-instance";
    available_instance(&router, instance, "mysql").await;

    let snapshot = "emu-key-form-snapshot";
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

    let bucket = "emu-key-form-destination".to_string();
    create_bucket(&router, &bucket, REGION).await;

    let usable = kms(&router)
        .create_key()
        .description("the export's encryption key")
        .send()
        .await
        .expect("the emulated KMS creates the export key");
    let usable = usable
        .key_metadata()
        .expect("the created key reports its metadata");
    let usable_key_id = usable.key_id().to_string();
    let usable_key_arn = usable
        .arn()
        .expect("the created key reports its ARN")
        .to_string();
    point_alias(&router, USABLE_ALIAS, &usable_key_id).await;

    let disabled_key_id = kms(&router)
        .create_key()
        .description("a key the export may not encrypt under")
        .send()
        .await
        .expect("the emulated KMS creates the second key")
        .key_metadata()
        .map(|metadata| metadata.key_id().to_string())
        .expect("the created key reports its id");
    point_alias(&router, DISABLED_ALIAS, &disabled_key_id).await;
    kms(&router)
        .disable_key()
        .key_id(&disabled_key_id)
        .send()
        .await
        .expect("the emulated KMS disables the key");

    let role_arn = role(
        &router,
        "emu-key-form-export-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        Some(export_role_policy("*")),
    )
    .await;

    Fixture {
        bucket,
        snapshot_arn: format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:{snapshot}"),
        usable_key_id,
        usable_key_arn,
        role_arn,
        router,
    }
}

/// Point `alias_name` at `key_id` through KMS's own `CreateAlias`, so the alias spellings
/// below are ones that service really resolves.
async fn point_alias(router: &MultiServiceRouter, alias_name: &str, key_id: &str) {
    kms(router)
        .create_alias()
        .alias_name(alias_name)
        .target_key_id(key_id)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("the emulated KMS points {alias_name} at the key: {error}")
        });
}

/// Make one call and judge it against what the rule requires, and against the task record: a
/// refused export records nothing, and an accepted one is readable back as the export of the
/// source it named.
async fn drive(
    fixture: &Fixture,
    case: &str,
    identifier: &str,
    reference: Reference,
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
            "KmsKeyId" => fixture.reference(reference),
        ],
    )
    .await;
    let described = params!["ExportTaskIdentifier" => identifier];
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
                call(&fixture.router, "DescribeExportTasks", &described).await,
            );
            assert!(
                texts(&reported, "ExportTaskIdentifier").is_empty(),
                "case {case:?}: a refused export records no task, got {reported}"
            );
        }
        None => {
            let body = expect_ok(case, answered);
            let answered_identifier = text(&body, "ExportTaskIdentifier");
            assert_eq!(
                answered_identifier, identifier,
                "case {case:?}: expected the accepted export to report its own identifier, got \
                 {answered_identifier:?} in {body}"
            );
            // The record the start wrote is what every later read answers from, so the
            // accepted export is read back through the reporting operation.
            let read_back = expect_ok(
                case,
                call(&fixture.router, "DescribeExportTasks", &described).await,
            );
            let stored_source = text(&read_back, "SourceArn");
            assert_eq!(
                stored_source,
                fixture.source(source),
                "case {case:?}: expected the recorded task to name the source it exported, got \
                 {stored_source:?} in {read_back}"
            );
        }
    }
}

/// Every key reference the first axis spans, with the case text each contributes.
const REFERENCES: [(Reference, &str); 12] = [
    (
        Reference::AbsentKeyArn,
        "a key ARN KMS holds nothing under",
    ),
    (Reference::AbsentKeyId, "a key id KMS holds nothing under"),
    (
        Reference::AbsentAliasName,
        "an alias name this account holds no alias under",
    ),
    (
        Reference::AbsentAliasArn,
        "the ARN of that absent alias",
    ),
    (
        Reference::UnaccountedKeyArn,
        "a key ARN whose account segment names no account",
    ),
    (
        Reference::UnaccountedAliasArn,
        "an alias ARN whose account segment names no account",
    ),
    (
        Reference::DisabledAliasName,
        "an alias name pointing at a key KMS holds disabled",
    ),
    (
        Reference::DisabledAliasArn,
        "the ARN of that alias",
    ),
    (Reference::UsableKeyArn, "the usable key's ARN"),
    (Reference::UsableKeyId, "the usable key's id"),
    (
        Reference::UsableAliasName,
        "an alias name pointing at the usable key",
    ),
    (Reference::UsableAliasArn, "the ARN of that alias"),
];

/// Both sources the second axis spans, with the case text each contributes.
const SOURCES: [(Source, &str); 2] = [
    (Source::Absent, "a DB snapshot that was never created"),
    (Source::Held, "the snapshot this Region holds"),
];

/// RULE: whichever spelling `KmsKeyId` carries, the key it resolves to is what decides the
/// request — its own fault ahead of the source when KMS resolves nothing usable for it, and
/// the source's answer when it does.
#[tokio::test]
async fn the_key_a_reference_resolves_to_is_judged_before_the_source() {
    let fixture = fixture().await;
    for (reference_index, (reference, reference_case)) in REFERENCES.iter().enumerate() {
        for (source_index, (source, source_case)) in SOURCES.iter().enumerate() {
            let case = format!("{reference_case}, beside {source_case}");
            let identifier = format!("emu-key-form-{reference_index}-{source_index}");
            let expected = expected(&fixture, *reference, *source);
            drive(&fixture, &case, &identifier, *reference, *source, expected).await;
        }
    }
}
