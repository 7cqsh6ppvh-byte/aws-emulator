// SPDX-License-Identifier: CC0-1.0

//! WHICH KMS key a resource of this service may be configured with, end to end over the
//! wire (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through the
//! real `MultiServiceRouter` with KMS mounted beside EventBridge on one engine — so the key
//! is read where its own handlers wrote it and the outcome is asserted where a client sees
//! it: in the refusal, and in what the resource reports back afterwards.
//!
//! The RULE asserted here: a resource that names a `KmsKeyIdentifier` has its data
//! encrypted under that key by EventBridge, which does that by having a data key generated
//! under it — and only a symmetric encryption KMS key can produce one. So an identifier
//! that resolves, directly or through an alias, to a key of any other kind (an asymmetric
//! key pair, an HMAC key, a key encapsulation pair) is refused with HTTP 400
//! `ValidationException` naming the KMS resource the identifier names, and the resource is
//! left exactly as it was: not created by a refused create, and still on its current key
//! after a refused update. "The identifier can be the key Amazon Resource Name (ARN),
//! KeyId, key alias, or key alias ARN"
//! (`smithy_query(query="doc",shape="CreateEventBusRequest",member="KmsKeyIdentifier")`),
//! so every spelling of one identifier earns the same verdict and an alias of a symmetric
//! key is accepted where an alias of any other key is not.
//!
//! The tables span the class rather than the recorded case: the rows differ along the kind
//! of key the identifier resolves to (one per key family the KMS `KeySpec` enum carries,
//! under each key usage that family admits), along which of the four spellings the request
//! names it by, and along which writer of a `KmsKeyIdentifier` is called — the two writers
//! of an event bus's key, of an archive's and of a connection's, which is everywhere the
//! rule holds.
//!
//! The harness (the router with EventBridge, KMS and the target services on one engine) is
//! `tests/all/target_dispatch.rs`'s.

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::SERVICE_PRINCIPAL;

use crate::target_dispatch::{emulator, events, rpc, Emulator, REGION};

/// The actions the EventBridge user guide's key policy for an encrypted resource lists,
/// which is the statement an account writes such a key with. Every key below carries it, so
/// the key's POLICY never decides any row here: the kind of key does.
const RESOURCE_KEY_ACTIONS: [&str; 4] = [
    "kms:DescribeKey",
    "kms:GenerateDataKey",
    "kms:Decrypt",
    "kms:ReEncrypt*",
];

/// The account every ARN below belongs to.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The ARN of the bus `name` in the Region every call here is signed for.
fn bus_arn(name: &str) -> String {
    format!("arn:aws:events:{REGION}:{}:event-bus/{name}", account())
}

/// One KMS call (`awsJson1_1`, `TrentService.<Operation>`) that must answer 200.
async fn kms(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = rpc(emulator, "kms", "TrentService", "1.1", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: KMS {operation} answered {status}: {answered}"
    );
    answered
}

/// The statement every key policy carries beside the one admitting this service: the account
/// root's authority over its own key, which is what `CreateKey` writes and what the lockout
/// safety check of `PutKeyPolicy` requires of a replacement.
fn root_statement() -> Value {
    json!({
        "Sid": "Enable IAM policies",
        "Effect": "Allow",
        "Principal": { "AWS": format!("arn:aws:iam::{}:root", account()) },
        "Action": "kms:*",
        "Resource": "*",
    })
}

/// The key policy every key below carries: the root's own authority, and this service's use
/// of the key for the actions an encrypted resource needs.
fn key_policy() -> String {
    json!({
        "Version": "2012-10-17",
        "Id": "key-default",
        "Statement": [
            root_statement(),
            {
                "Effect": "Allow",
                "Principal": { "Service": SERVICE_PRINCIPAL },
                "Action": RESOURCE_KEY_ACTIONS,
                "Resource": "*",
            },
        ],
    })
    .to_string()
}

/// One kind of KMS key a `KmsKeyIdentifier` may resolve to: the `KeySpec` and `KeyUsage` it
/// is created with, and whether EventBridge may encrypt under it.
struct KeyKind {
    case: &'static str,
    key_spec: &'static str,
    /// `None` for the one spec whose usage is optional, so the default is exercised too.
    key_usage: Option<&'static str>,
    /// Whether this is a SYMMETRIC ENCRYPTION key: the only kind a data key can be
    /// generated under.
    symmetric: bool,
}

/// One row per key family the KMS `KeySpec` enum carries, under a usage that family admits.
///
/// Source: `smithy_query(query="shape",shape="KeySpec")` and
/// `smithy_query(query="shape",shape="KeyUsageType")` on
/// `services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json`
/// — the AES family, the RSA pairs under each of their two usages, the elliptic-curve pairs,
/// the SM2 pair, the HMAC family and the ML-KEM encapsulation pairs. Only the first is a
/// symmetric encryption key.
fn key_kinds() -> Vec<KeyKind> {
    vec![
        KeyKind {
            case: "a symmetric encryption key",
            key_spec: "SYMMETRIC_DEFAULT",
            key_usage: None,
            symmetric: true,
        },
        KeyKind {
            case: "an RSA pair for encryption",
            key_spec: "RSA_2048",
            key_usage: Some("ENCRYPT_DECRYPT"),
            symmetric: false,
        },
        KeyKind {
            case: "an RSA pair for signing",
            key_spec: "RSA_4096",
            key_usage: Some("SIGN_VERIFY"),
            symmetric: false,
        },
        KeyKind {
            case: "an elliptic-curve pair for signing",
            key_spec: "ECC_NIST_P384",
            key_usage: Some("SIGN_VERIFY"),
            symmetric: false,
        },
        KeyKind {
            case: "an elliptic-curve pair for deriving shared secrets",
            key_spec: "ECC_NIST_P256",
            key_usage: Some("KEY_AGREEMENT"),
            symmetric: false,
        },
        KeyKind {
            case: "an SM2 pair for encryption",
            key_spec: "SM2",
            key_usage: Some("ENCRYPT_DECRYPT"),
            symmetric: false,
        },
        KeyKind {
            case: "an HMAC key",
            key_spec: "HMAC_256",
            key_usage: Some("GENERATE_VERIFY_MAC"),
            symmetric: false,
        },
        KeyKind {
            case: "a longer HMAC key",
            key_spec: "HMAC_512",
            key_usage: Some("GENERATE_VERIFY_MAC"),
            symmetric: false,
        },
        KeyKind {
            case: "a key encapsulation pair",
            key_spec: "ML_KEM_512",
            key_usage: Some("ENCAPSULATE_DECAPSULATE"),
            symmetric: false,
        },
    ]
}

/// A key of `kind`, carrying the policy that admits this service and an alias pointing at
/// it — answered as the four spellings a `KmsKeyIdentifier` may name it by.
async fn given_key(emulator: &Emulator, kind: &KeyKind, alias_suffix: usize) -> Vec<(String, String)> {
    let case = kind.case;
    let mut request = json!({ "KeySpec": kind.key_spec, "Policy": key_policy() });
    if let Some(key_usage) = kind.key_usage {
        request["KeyUsage"] = json!(key_usage);
    }
    let created = kms(emulator, case, "CreateKey", &request).await;
    let key_arn = created["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no KeyMetadata.Arn in {created}"))
        .to_string();
    let key_id = created["KeyMetadata"]["KeyId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no KeyMetadata.KeyId in {created}"))
        .to_string();
    let alias = format!("alias/resource-key-{alias_suffix}");
    kms(
        emulator,
        case,
        "CreateAlias",
        &json!({ "AliasName": alias, "TargetKeyId": key_arn }),
    )
    .await;
    let alias_arn = format!("arn:aws:kms:{REGION}:{}:{alias}", account());
    vec![
        ("the key ARN".to_string(), key_arn),
        ("the key id".to_string(), key_id),
        ("the key alias".to_string(), alias),
        ("the key alias ARN".to_string(), alias_arn),
    ]
}

/// The sentence a configuration naming a key EventBridge cannot encrypt under is refused
/// with: the KMS resource the identifier names, in the ARN spelling
/// ([`reported_identifier`]), and the property of the key that fails.
fn not_symmetric_message(identifier: &str) -> String {
    format!(
        "Parameter {} is not valid. Reason: Specified KMS Key is not symmetric.",
        reported_identifier(identifier)
    )
}

/// The identifier a resource reports back for `identifier`: the ARN of the KMS resource it
/// names, since "the identifier can be the key Amazon Resource Name (ARN), KeyId, key
/// alias, or key alias ARN" and only the ARN says which account and Region the key is in.
fn reported_identifier(identifier: &str) -> String {
    if identifier.starts_with("arn:") {
        return identifier.to_string();
    }
    let resource = if identifier.starts_with("alias/") {
        identifier.to_string()
    } else {
        format!("key/{identifier}")
    };
    format!("arn:aws:kms:{REGION}:{}:{resource}", account())
}

/// The customer managed key the bus `name` reports itself on, or `None` for a bus on the
/// Amazon Web Services owned key — and for a bus a refused create never brought into being,
/// whose absence is asserted in the words a read of a missing bus answers.
async fn described_bus_key(emulator: &Emulator, case: &str, name: &str) -> Option<String> {
    let (status, body) = events(emulator, "DescribeEventBus", &json!({ "Name": name })).await;
    if status != 200 {
        assert_eq!(
            body["__type"],
            json!("ResourceNotFoundException"),
            "case {case:?}: expected the bus to be missing, got {status}: {body}"
        );
        assert_eq!(
            body["message"],
            json!(format!("Event bus {name} does not exist.")),
            "case {case:?}: expected the missing-bus sentence, got {body}"
        );
        return None;
    }
    body["KmsKeyIdentifier"].as_str().map(str::to_string)
}

/// Both writers of an event bus's `KmsKeyIdentifier` admit exactly the keys EventBridge can
/// encrypt under — asserted over every key kind, in each of the four spellings one
/// identifier may be named by.
#[tokio::test]
async fn an_event_bus_is_configured_only_on_a_symmetric_encryption_key() {
    let emulator = emulator();
    // The key the update leg's bus starts on, so a refused update has a key to read back.
    let symmetric = given_key(&emulator, &key_kinds()[0], 0).await[0].1.clone();
    let mut bus = 0;
    for (index, kind) in key_kinds().iter().enumerate() {
        let spellings = given_key(&emulator, kind, index + 1).await;
        for (spelling, identifier) in &spellings {
            for writer in ["CreateEventBus", "UpdateEventBus"] {
                bus += 1;
                let name = format!("keyed-bus-{bus}");
                let case = format!("{writer} on {} named by {spelling}", kind.case);
                let case = case.as_str();

                // The update leg's bus exists already, on a key this service may use.
                if writer == "UpdateEventBus" {
                    let (status, created) = events(
                        &emulator,
                        "CreateEventBus",
                        &json!({ "Name": name, "KmsKeyIdentifier": symmetric }),
                    )
                    .await;
                    assert_eq!(
                        status, 200,
                        "case {case:?}: the bus on the symmetric key answered {status}: {created}"
                    );
                }

                let request = json!({ "Name": name, "KmsKeyIdentifier": identifier });
                let (status, answered) = events(&emulator, writer, &request).await;
                let reported = described_bus_key(&emulator, case, &name).await;
                if kind.symmetric {
                    assert_eq!(
                        status, 200,
                        "case {case:?}: the configuration must be accepted, got {status}: \
                         {answered}"
                    );
                    let expected = reported_identifier(identifier);
                    assert_eq!(
                        reported.as_deref(),
                        Some(expected.as_str()),
                        "case {case:?}: expected the bus on {expected:?}, got {reported:?}"
                    );
                } else {
                    assert_eq!(
                        status, 400,
                        "case {case:?}: the configuration must be refused, got {status}: \
                         {answered}"
                    );
                    assert_eq!(
                        answered["__type"],
                        json!("ValidationException"),
                        "case {case:?}: expected ValidationException, got {answered}"
                    );
                    let expected = not_symmetric_message(identifier);
                    assert_eq!(
                        answered["message"],
                        json!(expected),
                        "case {case:?}: expected the message {expected:?}, got {answered}"
                    );
                    let expected = (writer == "UpdateEventBus").then(|| symmetric.clone());
                    assert_eq!(
                        reported, expected,
                        "case {case:?}: a refused configuration must leave the bus as it was, \
                         got {reported:?}"
                    );
                }
            }
        }
    }
}

/// Pointing the alias at a symmetric encryption key instead lets the IDENTICAL configuration
/// through, with nothing about the bus or the request changed in between — so the decision
/// is a fact of the key the identifier resolves to and not of the call.
#[tokio::test]
async fn an_alias_of_a_symmetric_key_lets_the_same_configuration_through() {
    let case = "an alias pointing first at an RSA pair and then at a symmetric key";
    let emulator = emulator();
    let kinds = key_kinds();
    let asymmetric = given_key(&emulator, &kinds[1], 0).await[0].1.clone();
    let symmetric = given_key(&emulator, &kinds[0], 1).await[0].1.clone();
    let alias = "alias/re-pointed";
    kms(
        &emulator,
        case,
        "CreateAlias",
        &json!({ "AliasName": alias, "TargetKeyId": asymmetric }),
    )
    .await;

    let name = "alias-keyed-bus";
    let request = json!({ "Name": name, "KmsKeyIdentifier": alias });
    let (status, refused) = events(&emulator, "CreateEventBus", &request).await;
    assert_eq!(
        status, 400,
        "case {case:?}: the first configuration must be refused, got {status}: {refused}"
    );
    let expected = not_symmetric_message(alias);
    assert_eq!(
        refused["message"],
        json!(expected),
        "case {case:?}: expected the message {expected:?}, got {refused}"
    );
    assert!(
        described_bus_key(&emulator, case, name).await.is_none(),
        "case {case:?}: the refused create must have created no bus"
    );

    // "The new target KMS key must be the same type and have the same key usage as the
    // current target KMS key" (KMS's own `UpdateAlias`), so the alias is pointed at the
    // symmetric key by being written afresh rather than moved across key types.
    kms(
        &emulator,
        case,
        "DeleteAlias",
        &json!({ "AliasName": alias }),
    )
    .await;
    kms(
        &emulator,
        case,
        "CreateAlias",
        &json!({ "AliasName": alias, "TargetKeyId": symmetric }),
    )
    .await;

    let (status, created) = events(&emulator, "CreateEventBus", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the identical configuration must be accepted once the alias points at \
         a symmetric key, got {status}: {created}"
    );
    let reported = described_bus_key(&emulator, case, name).await;
    let expected = reported_identifier(alias);
    assert_eq!(
        reported.as_deref(),
        Some(expected.as_str()),
        "case {case:?}: expected the bus on {expected:?}, got {reported:?}"
    );
}

/// The key the archive `name` reports itself on, or `None` for an archive a refused create
/// never brought into being.
async fn described_archive_key(emulator: &Emulator, case: &str, name: &str) -> Option<String> {
    let (status, body) = events(
        emulator,
        "DescribeArchive",
        &json!({ "ArchiveName": name }),
    )
    .await;
    if status != 200 {
        assert_eq!(
            body["__type"],
            json!("ResourceNotFoundException"),
            "case {case:?}: expected the archive to be missing, got {status}: {body}"
        );
        return None;
    }
    body["KmsKeyIdentifier"].as_str().map(str::to_string)
}

/// Both writers of an ARCHIVE's `KmsKeyIdentifier` follow the same rule: an archive is
/// sealed by a data key generated under its key, so only a symmetric encryption key will do.
#[tokio::test]
async fn an_archive_is_configured_only_on_a_symmetric_encryption_key() {
    let emulator = emulator();
    let source = "archived-bus";
    let (status, created) = events(&emulator, "CreateEventBus", &json!({ "Name": source })).await;
    assert_eq!(
        status, 200,
        "the archive's source bus answered {status}: {created}"
    );
    let symmetric = given_key(&emulator, &key_kinds()[0], 0).await[0].1.clone();
    let mut archive = 0;
    for (index, kind) in key_kinds().iter().enumerate() {
        let key = given_key(&emulator, kind, index + 1).await[0].1.clone();
        for writer in ["CreateArchive", "UpdateArchive"] {
            archive += 1;
            let name = format!("keyed-archive-{archive}");
            let case = format!("{writer} on {}", kind.case);
            let case = case.as_str();

            if writer == "UpdateArchive" {
                let (status, created) = events(
                    &emulator,
                    "CreateArchive",
                    &json!({
                        "ArchiveName": name,
                        "EventSourceArn": bus_arn(source),
                        "KmsKeyIdentifier": symmetric,
                    }),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the archive on the symmetric key answered {status}: {created}"
                );
            }

            let request = if writer == "CreateArchive" {
                json!({
                    "ArchiveName": name,
                    "EventSourceArn": bus_arn(source),
                    "KmsKeyIdentifier": key,
                })
            } else {
                json!({ "ArchiveName": name, "KmsKeyIdentifier": key })
            };
            let (status, answered) = events(&emulator, writer, &request).await;
            let reported = described_archive_key(&emulator, case, &name).await;
            if kind.symmetric {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the configuration must be accepted, got {status}: {answered}"
                );
                assert_eq!(
                    reported.as_deref(),
                    Some(key.as_str()),
                    "case {case:?}: expected the archive on {key:?}, got {reported:?}"
                );
            } else {
                assert_eq!(
                    status, 400,
                    "case {case:?}: the configuration must be refused, got {status}: {answered}"
                );
                let expected = not_symmetric_message(&key);
                assert_eq!(
                    answered["message"],
                    json!(expected),
                    "case {case:?}: expected the message {expected:?}, got {answered}"
                );
                let expected = (writer == "UpdateArchive").then(|| symmetric.clone());
                assert_eq!(
                    reported, expected,
                    "case {case:?}: a refused configuration must leave the archive as it was, \
                     got {reported:?}"
                );
            }
        }
    }
}

/// The key the connection `name` reports itself on, or `None` for a connection a refused
/// create never brought into being.
async fn described_connection_key(emulator: &Emulator, case: &str, name: &str) -> Option<String> {
    let (status, body) = events(emulator, "DescribeConnection", &json!({ "Name": name })).await;
    if status != 200 {
        assert_eq!(
            body["__type"],
            json!("ResourceNotFoundException"),
            "case {case:?}: expected the connection to be missing, got {status}: {body}"
        );
        return None;
    }
    body["KmsKeyIdentifier"].as_str().map(str::to_string)
}

/// Both writers of a CONNECTION's `KmsKeyIdentifier` follow the same rule, and word the
/// refusal the way every refusal of a connection call is worded: the failing call, then why.
#[tokio::test]
async fn a_connection_is_configured_only_on_a_symmetric_encryption_key() {
    let emulator = emulator();
    let symmetric = given_key(&emulator, &key_kinds()[0], 0).await[0].1.clone();
    let mut connection = 0;
    for (index, kind) in key_kinds().iter().enumerate() {
        let key = given_key(&emulator, kind, index + 1).await[0].1.clone();
        for (writer, verb) in [("CreateConnection", "create"), ("UpdateConnection", "update")] {
            connection += 1;
            let name = format!("keyed-connection-{connection}");
            let case = format!("{writer} on {}", kind.case);
            let case = case.as_str();
            let credentials = json!({
                "ApiKeyAuthParameters": { "ApiKeyName": "x-api-key", "ApiKeyValue": "sekrit" },
            });

            if writer == "UpdateConnection" {
                let (status, created) = events(
                    &emulator,
                    "CreateConnection",
                    &json!({
                        "Name": name,
                        "AuthorizationType": "API_KEY",
                        "AuthParameters": credentials,
                        "KmsKeyIdentifier": symmetric,
                    }),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the connection on the symmetric key answered {status}: \
                     {created}"
                );
            }

            let request = if writer == "CreateConnection" {
                json!({
                    "Name": name,
                    "AuthorizationType": "API_KEY",
                    "AuthParameters": credentials,
                    "KmsKeyIdentifier": key,
                })
            } else {
                json!({ "Name": name, "KmsKeyIdentifier": key })
            };
            let (status, answered) = events(&emulator, writer, &request).await;
            let reported = described_connection_key(&emulator, case, &name).await;
            if kind.symmetric {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the configuration must be accepted, got {status}: {answered}"
                );
                assert_eq!(
                    reported.as_deref(),
                    Some(key.as_str()),
                    "case {case:?}: expected the connection on {key:?}, got {reported:?}"
                );
            } else {
                assert_eq!(
                    status, 400,
                    "case {case:?}: the configuration must be refused, got {status}: {answered}"
                );
                let expected = format!(
                    "Failed to {verb} the connection(s). {}",
                    not_symmetric_message(&key)
                );
                assert_eq!(
                    answered["message"],
                    json!(expected),
                    "case {case:?}: expected the message {expected:?}, got {answered}"
                );
                let expected = (writer == "UpdateConnection").then(|| symmetric.clone());
                assert_eq!(
                    reported, expected,
                    "case {case:?}: a refused configuration must leave the connection as it \
                     was, got {reported:?}"
                );
            }
        }
    }
}
