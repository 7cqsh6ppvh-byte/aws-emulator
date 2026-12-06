// SPDX-License-Identifier: CC0-1.0

//! What the paths that take a `KmsKeyId` / `KMSKeyId` answer for a key reference KMS itself
//! refuses — the refusal for a reference NO ACCOUNT can reach among them, which is the one
//! that says nothing about whether a key of that name exists.
//!
//! Every call goes over the wire as a real awsQuery form POST, with KMS mounted beside this
//! service on ONE engine exactly as the assembled router mounts them, so what is decided
//! about the key is what that service answered about it.
//!
//! RULE: a key reference names a key a resource may be encrypted under only when KMS ANSWERS
//! that it does, so EVERY refusal KMS states about the reference leaves the resource
//! unencryptable — it holds no key or alias the reference names, the reference is no
//! well-formed KMS ARN, and the reference addresses a resource no permission of this caller's
//! covers (what KMS answers for an ARN whose account segment is not an account id, so that no
//! account's policy can reach it). Each is the modelled `KMSKeyNotAccessibleFault` (HTTP 400,
//! awsQuery code `KMSKeyNotAccessibleFault`) naming the reference exactly as the request wrote
//! it, answered ahead of the resources the request names and creating nothing. A reference KMS
//! DOES resolve leaves each operation to answer for what it names next.
//!
//! The rows span what the rule generalises over: the operations that take a key reference and
//! differ in what else they resolve — a zero-ETL integration, which also names a source
//! database, and a custom engine version, which names none — crossed with the reasons KMS
//! refuses a reference (a key ARN of this account it holds no key under, and both ARN
//! spellings whose account segment is no account id), plus the reference that resolves.
//!
//! Sources: `smithy_query(query="operation", operation="CreateIntegration")` and
//! `smithy_query(query="operation", operation="CreateCustomDBEngineVersion")` for the faults,
//! their HTTP statuses and their awsQuery codes;
//! `smithy_query(query="doc", shape="CreateIntegrationMessage", member="KMSKeyId")` for what a
//! key reference names.

use crate::db_instances::{call, expect_error, expect_ok, text, texts, REGION};
use crate::rds_s3_integration::{emulator, kms};
use smithy_server_runtime::MultiServiceRouter;

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// What stands where an account id does in the references no account reaches: an account id is
/// exactly twelve decimal digits, so this is none of one.
const NO_ACCOUNT: &str = "not-an-account";

/// The alias name this fixture points at the one usable key.
const USABLE_ALIAS: &str = "alias/emu-key-noaccount-usable";

/// The key id the absent-key row writes, which is a well-formed one KMS holds nothing under.
const ABSENT_KEY_ID: &str = "2a6f8c40-91de-4b73-85ac-0e1d7b46f2c9";

/// The sentence these creates answer `KMSKeyNotAccessibleFault` with: the reference echoed
/// exactly as the request wrote it is its only variable part.
fn key_not_accessible(reference: &str) -> String {
    format!(
        "The specified KMS key [{reference}] does not exist, is not enabled or you do not have \
         permissions to access it."
    )
}

/// The DB cluster the integration rows name as their source, which this Region holds nothing
/// under: once the key resolves, that source is what the request is refused for.
const ABSENT_CLUSTER: &str = "emu-key-noaccount-cluster";

/// The sentence that absent source is refused with.
fn cluster_not_found(identifier: &str) -> String {
    format!("RDS DB cluster {identifier} does not exist")
}

/// Why one row's key reference is not usable, or that it is.
#[derive(Clone, Copy)]
enum Reference {
    /// A key ARN of this account KMS holds no key under.
    AbsentKeyArn,
    /// A key ARN whose account segment is no account id.
    UnaccountedKeyArn,
    /// An alias ARN whose account segment is no account id, naming an alias that otherwise
    /// resolves.
    UnaccountedAliasArn,
    /// The key this fixture created, by its ARN.
    Usable,
}

/// Which operation one row calls.
#[derive(Clone, Copy)]
enum Path {
    /// `CreateIntegration`, which names a source database beside its key.
    Integration,
    /// `CreateCustomDBEngineVersion`, which names no other resource.
    CustomEngineVersion,
}

/// The engine family the custom-engine-version rows create a CEV of, and the name form that
/// engine documents for one (*major*.*minor*.*customized_string*).
const CEV_ENGINE: &str = "sqlserver-dev-ee";

/// The member both of these operations name their key under, which is one of the two
/// spellings the model uses for a key reference.
const KEY_MEMBER: &str = "KMSKeyId";

impl Path {
    /// The awsQuery action.
    fn action(self) -> &'static str {
        match self {
            Path::Integration => "CreateIntegration",
            Path::CustomEngineVersion => "CreateCustomDBEngineVersion",
        }
    }

    /// The name the row tagged `tag` asks this operation to create.
    fn created_name(self, tag: &str) -> String {
        match self {
            Path::Integration => format!("emu-key-noaccount-int-{tag}"),
            Path::CustomEngineVersion => format!("15.00.4385.2.noacct_{tag}"),
        }
    }

    /// The request members beyond the key.
    fn params(self, tag: &str) -> Vec<(&'static str, String)> {
        match self {
            Path::Integration => vec![
                ("IntegrationName", self.created_name(tag)),
                (
                    "SourceArn",
                    format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster:{ABSENT_CLUSTER}"),
                ),
                (
                    "TargetArn",
                    format!(
                        "arn:aws:redshift:{REGION}:{ACCOUNT}:namespace/emu-key-noaccount-target"
                    ),
                ),
            ],
            Path::CustomEngineVersion => vec![
                ("Engine", CEV_ENGINE.to_string()),
                ("EngineVersion", self.created_name(tag)),
            ],
        }
    }

    /// Whether the report that would hold what this row asked for names it.
    async fn is_recorded(self, router: &MultiServiceRouter, tag: &str) -> bool {
        let (describe, member, params): (_, _, Vec<(&str, String)>) = match self {
            Path::Integration => ("DescribeIntegrations", "IntegrationName", vec![]),
            Path::CustomEngineVersion => (
                "DescribeDBEngineVersions",
                "EngineVersion",
                vec![
                    ("Engine", CEV_ENGINE.to_string()),
                    ("EngineVersion", self.created_name(tag)),
                ],
            ),
        };
        let body = expect_ok(describe, call(router, describe, &params).await);
        texts(&body, member)
            .iter()
            .any(|held| held == &self.created_name(tag))
    }

    /// What a request whose KEY resolved earns next: the refusal of the source it names, or
    /// `None` where it names nothing else and is accepted.
    fn once_the_key_resolves(self) -> Option<(u16, &'static str, String)> {
        match self {
            Path::Integration => Some((
                404,
                "DBClusterNotFoundFault",
                cluster_not_found(ABSENT_CLUSTER),
            )),
            Path::CustomEngineVersion => None,
        }
    }
}

/// Everything the table needs.
struct Fixture {
    router: MultiServiceRouter,
    /// The ARN of the ENABLED key this emulator's KMS holds.
    usable_key_arn: String,
}

impl Fixture {
    /// The key reference one row writes into the operation's key member.
    fn reference(&self, reference: Reference) -> String {
        match reference {
            Reference::AbsentKeyArn => {
                format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/{ABSENT_KEY_ID}")
            }
            Reference::UnaccountedKeyArn => {
                format!("arn:aws:kms:{REGION}:{NO_ACCOUNT}:key/{ABSENT_KEY_ID}")
            }
            Reference::UnaccountedAliasArn => {
                format!("arn:aws:kms:{REGION}:{NO_ACCOUNT}:{USABLE_ALIAS}")
            }
            Reference::Usable => self.usable_key_arn.clone(),
        }
    }

    /// What the rule requires of one row: the status, the awsQuery code and the exact message,
    /// or `None` for a row that has to be ACCEPTED.
    fn expected(&self, path: Path, reference: Reference) -> Option<(u16, &'static str, String)> {
        match reference {
            Reference::Usable => path.once_the_key_resolves(),
            _ => Some((
                400,
                "KMSKeyNotAccessibleFault",
                key_not_accessible(&self.reference(reference)),
            )),
        }
    }
}

/// Stand the fixture up: one enabled key, with an alias pointing at it.
async fn fixture() -> Fixture {
    let (router, _engine) = emulator();
    let created = kms(&router)
        .create_key()
        .description("the key these rows name")
        .send()
        .await
        .expect("the emulated KMS creates the key");
    let metadata = created
        .key_metadata()
        .expect("the created key reports its metadata");
    let usable_key_arn = metadata
        .arn()
        .expect("the created key reports its ARN")
        .to_string();
    kms(&router)
        .create_alias()
        .alias_name(USABLE_ALIAS)
        .target_key_id(metadata.key_id())
        .send()
        .await
        .expect("the emulated KMS points the alias at the key");
    Fixture {
        router,
        usable_key_arn,
    }
}

/// Every key reference the first axis spans, with the case text each contributes.
const REFERENCES: [(Reference, &str); 4] = [
    (
        Reference::AbsentKeyArn,
        "a key ARN this account holds no key under",
    ),
    (
        Reference::UnaccountedKeyArn,
        "a key ARN whose account segment is no account id",
    ),
    (
        Reference::UnaccountedAliasArn,
        "an alias ARN whose account segment is no account id",
    ),
    (Reference::Usable, "the key this account holds enabled"),
];

/// Both paths the second axis spans, with the case text each contributes.
const PATHS: [(Path, &str); 2] = [
    (Path::Integration, "CreateIntegration"),
    (Path::CustomEngineVersion, "CreateCustomDBEngineVersion"),
];

/// RULE: every refusal KMS states about a key reference is the key's own fault, answered
/// before what the request names next and creating nothing.
#[tokio::test]
async fn a_key_reference_kms_refuses_is_the_fault_every_path_answers() {
    let fixture = fixture().await;
    for (reference_index, (reference, reference_case)) in REFERENCES.iter().enumerate() {
        for (path, path_case) in PATHS.iter() {
            let case = format!("{path_case} with {reference_case}");
            let tag = format!("r{reference_index}");
            let mut params = path.params(&tag);
            params.push((KEY_MEMBER, fixture.reference(*reference)));
            let answered = call(&fixture.router, path.action(), &params).await;
            match fixture.expected(*path, *reference) {
                Some((status, code, message)) => {
                    let body = expect_error(&case, answered, status, code);
                    let stated = text(&body, "Message");
                    assert_eq!(
                        stated, message,
                        "case {case:?}: expected the message {message:?}, got {stated:?} in {body}"
                    );
                    let kind = text(&body, "Type");
                    assert_eq!(
                        kind, "Sender",
                        "case {case:?}: expected a Sender fault, got {kind:?} in {body}"
                    );
                    assert!(
                        !path.is_recorded(&fixture.router, &tag).await,
                        "case {case:?}: a refused create records nothing, but {:?} is reported",
                        path.created_name(&tag)
                    );
                }
                None => {
                    expect_ok(&case, answered);
                    // The record the accepted create wrote is what its own report answers
                    // from, so the row reads it back through that report.
                    assert!(
                        path.is_recorded(&fixture.router, &tag).await,
                        "case {case:?}: expected {:?} to be reported after an accepted create",
                        path.created_name(&tag)
                    );
                }
            }
        }
    }
}
