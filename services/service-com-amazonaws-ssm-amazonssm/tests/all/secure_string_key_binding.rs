// SPDX-License-Identifier: CC0-1.0

//! WHICH KMS key a stored `SecureString` is opened under, and WHAT the stored bytes are.
//!
//! The rules under test:
//!
//! * **a `SecureString` version is encrypted under the key its own put resolved, and the
//!   stored ciphertext records that key — so which key opens a version is settled by the
//!   write and never re-resolved by a read.** Moving the alias a put named to another key
//!   therefore changes nothing about the versions already written: every one of them keeps
//!   reading back, each under the key that encrypted it, while the `KeyId` the parameter
//!   reports stays the identifier the put supplied.
//! * **a `KeyId` naming a key that performs no symmetric encryption — an asymmetric key, an
//!   HMAC key — is refused as the client-side `InvalidKeyId` it is, and nothing is stored.**
//! * **an ADVANCED parameter's value is stored as an envelope that carries its own data key
//!   wrapped for the chosen key, so only that key opens the value**, while a value small
//!   enough for one KMS cryptographic operation is stored as the ciphertext that operation
//!   answered.
//!
//! The tables span what the rules generalise over: the tier (and with it the form the
//! stored value takes), how many versions the parameter holds and whether each was written
//! before or after the alias moved, which version a read names, the key spec and key usage
//! a refused `KeyId` names, and the size of the value an envelope carries.
//!
//! KMS is mounted BESIDE Systems Manager on one engine, so every key and alias a case uses
//! is one KMS's own operations created, and what the wrapped data key opens to is asked of
//! KMS's own `Decrypt` rather than of this service. The envelope is read off the stored
//! bytes here the way a client reading the message format reads it, so a layout this
//! service invented could not pass.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, error_code, error_message, REGION};

/// The alias every row of the retarget table names its key by.
const ALIAS: &str = "alias/moving-target";

/// The message-type byte a version-1 envelope carries: customer authenticated encrypted
/// data, the one type that message format defines.
const ENVELOPE_MESSAGE_TYPE: u8 = 0x80;

/// The message format version an envelope's first byte states.
const ENVELOPE_VERSION: u8 = 1;

/// The key provider the envelope's one data key is wrapped by.
const ENVELOPE_KEY_PROVIDER: &str = "aws-kms";

/// How many bytes of per-message identifier a version-1 envelope carries.
const ENVELOPE_MESSAGE_ID_BYTES: usize = 16;

/// The error code both the read and the write model for a key that cannot serve the
/// request.
const INVALID_KEY_ID: &str = "InvalidKeyId";

/// An emulator holding Systems Manager and KMS on one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are not what this suite is about; the credential scope the requests carry
    // is still what each service reads its Region and caller from.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
        engine,
    ));
    router
}

/// One KMS call, as `(status, body)`.
async fn kms(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("kms.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("TrentService.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20240101/{REGION}/kms/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=0000"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a valid test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// A KMS call that must succeed.
async fn kms_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, response) = kms(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: KMS {operation} {body} must succeed, got {status} with {response}"
    );
    response
}

/// Create a key with `attributes` and answer `(key id, key ARN)`.
async fn create_key(
    router: &MultiServiceRouter,
    case: &str,
    attributes: &Value,
) -> (String, String) {
    let mut body = attributes.clone();
    body["Description"] = json!(case);
    let created = kms_ok(router, case, "CreateKey", &body).await;
    let metadata = &created["KeyMetadata"];
    let key_id = metadata["KeyId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateKey reports a KeyId, got {created}"))
        .to_string();
    let arn = metadata["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateKey reports an Arn, got {created}"))
        .to_string();
    (key_id, arn)
}

/// The key ARN `identifier` resolves to right now, asked of `DescribeKey` so a case pins
/// what an alias points at instead of assuming it.
async fn resolved_key_arn(router: &MultiServiceRouter, case: &str, identifier: &str) -> String {
    let described = kms_ok(router, case, "DescribeKey", &json!({ "KeyId": identifier })).await;
    described["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: DescribeKey reports an Arn, got {described}"))
        .to_string()
}

/// A `SecureString` put, as `(status, body)`.
async fn put_secure(
    router: &MultiServiceRouter,
    name: &str,
    value: &str,
    key_id: Option<&str>,
    tier: &str,
    overwrite: bool,
) -> (u16, Value) {
    let mut body = json!({
        "Name": name,
        "Type": "SecureString",
        "Value": value,
        "Tier": tier,
    });
    if let Some(key_id) = key_id {
        body["KeyId"] = json!(key_id);
    }
    if overwrite {
        body["Overwrite"] = json!(true);
    }
    call(router, "PutParameter", &body).await
}

/// A `SecureString` put that must succeed, answering the version it created.
async fn put_secure_ok(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    value: &str,
    key_id: Option<&str>,
    tier: &str,
    overwrite: bool,
) -> i64 {
    let (status, response) = put_secure(router, name, value, key_id, tier, overwrite).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the put of {name} must succeed, got {status} with {response}"
    );
    response["Version"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: a served put answers a Version, got {response}"))
}

/// The value `GetParameter` reports for `name`, decrypted or not as `with_decryption` says.
async fn read_value(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    with_decryption: bool,
) -> String {
    let (status, response) = call(
        router,
        "GetParameter",
        &json!({ "Name": name, "WithDecryption": with_decryption }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the read of {name} must succeed, got {status} with {response}"
    );
    response["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a read reports a Value, got {response}"))
        .to_string()
}

/// Every value `GetParameterHistory` reports for `name`, decrypted, in the order it reports
/// them.
async fn history_values(router: &MultiServiceRouter, case: &str, name: &str) -> Vec<String> {
    let (status, response) = call(
        router,
        "GetParameterHistory",
        &json!({ "Name": name, "WithDecryption": true }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the history of {name} must succeed, got {status} with {response}"
    );
    response["Parameters"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: a history reports Parameters, got {response}"))
        .iter()
        .map(|entry| {
            entry["Value"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a history entry carries a Value, got {entry}"))
                .to_string()
        })
        .collect()
}

/// The `KeyId` `DescribeParameters` reports for `name`.
async fn reported_key_id(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, response) = call(
        router,
        "DescribeParameters",
        &json!({ "ParameterFilters": [{ "Key": "Name", "Values": [name] }] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the describe of {name} must succeed, got {status} with {response}"
    );
    response["Parameters"]
        .as_array()
        .and_then(|reported| reported.first())
        .and_then(|entry| entry["KeyId"].as_str())
        .unwrap_or_else(|| panic!("case {case:?}: a describe reports a KeyId, got {response}"))
        .to_string()
}

/// One row of the retarget table: the parameter it writes, the tier it writes it at, and the
/// values written before and after the alias moved.
struct RetargetRow {
    case: &'static str,
    name: &'static str,
    tier: &'static str,
    before: Vec<String>,
    after: Vec<String>,
}

/// RULE: a version is encrypted under the key its own put resolved, so moving the alias the
/// put named leaves every stored version readable — each under the key that encrypted it.
#[tokio::test]
async fn a_securestring_version_stays_on_the_key_that_encrypted_it_after_the_alias_moves() {
    let router = emulator();
    let (first_key, first_arn) = create_key(&router, "the key the alias starts on", &json!({})).await;
    let (second_key, second_arn) = create_key(&router, "the key the alias moves to", &json!({})).await;
    kms_ok(
        &router,
        "the alias",
        "CreateAlias",
        &json!({ "AliasName": ALIAS, "TargetKeyId": first_key }),
    )
    .await;
    assert_eq!(
        resolved_key_arn(&router, "before the move", ALIAS).await,
        first_arn,
        "the alias must start on the first key"
    );

    // The rows span what the rule generalises over: the tier (and with it the form the
    // stored value takes), how many versions were written before the alias moved, and
    // whether any were written after it. Each row carries the name it writes, because a
    // parameter name is held to its own character set.
    let rows: Vec<RetargetRow> = vec![
        RetargetRow {
            case: "a standard parameter with one version, all of it before the move",
            name: "/retarget/standard-one",
            tier: "Standard",
            before: vec!["only".to_string()],
            after: Vec::new(),
        },
        RetargetRow {
            case: "a standard parameter with versions on both sides of the move",
            name: "/retarget/standard-both",
            tier: "Standard",
            before: vec!["first".to_string(), "second".to_string()],
            after: vec!["third".to_string()],
        },
        RetargetRow {
            case: "an advanced parameter with one version, all of it before the move",
            name: "/retarget/advanced-one",
            tier: "Advanced",
            before: vec!["k".repeat(5_000)],
            after: Vec::new(),
        },
        RetargetRow {
            case: "an advanced parameter with versions on both sides of the move",
            name: "/retarget/advanced-both",
            tier: "Advanced",
            before: vec!["first".to_string(), "k".repeat(4_999)],
            after: vec!["third".to_string()],
        },
    ];

    for RetargetRow {
        case,
        name,
        tier,
        before,
        after,
    } in rows
    {
        let name = name.to_string();
        // Put the alias back where the row starts, so each row sees the same move.
        kms_ok(
            &router,
            case,
            "UpdateAlias",
            &json!({ "AliasName": ALIAS, "TargetKeyId": first_key }),
        )
        .await;
        for (written, value) in before.iter().enumerate() {
            let version =
                put_secure_ok(&router, case, &name, value, Some(ALIAS), tier, written > 0).await;
            assert_eq!(
                version,
                i64::try_from(written + 1).expect("a row writes few versions"),
                "case {case:?}: expected version {}, got {version}",
                written + 1
            );
        }

        // The move itself, confirmed through KMS before anything is read back.
        kms_ok(
            &router,
            case,
            "UpdateAlias",
            &json!({ "AliasName": ALIAS, "TargetKeyId": second_key }),
        )
        .await;
        assert_eq!(
            resolved_key_arn(&router, case, ALIAS).await,
            second_arn,
            "case {case:?}: the alias must now resolve to the second key"
        );

        for (written, value) in after.iter().enumerate() {
            let expected = before.len() + written + 1;
            let version = put_secure_ok(&router, case, &name, value, Some(ALIAS), tier, true).await;
            assert_eq!(
                version,
                i64::try_from(expected).expect("a row writes few versions"),
                "case {case:?}: expected version {expected}, got {version}"
            );
        }

        let written: Vec<String> = before.iter().chain(after.iter()).cloned().collect();
        let latest = written
            .last()
            .expect("every row writes at least one version")
            .clone();
        let read = read_value(&router, case, &name, true).await;
        assert_eq!(
            read, latest,
            "case {case:?}: expected the latest value back after the move, got {} characters",
            read.len()
        );

        // Every version, each under the key that encrypted it: the ones written before the
        // move under the first key and the ones after it under the second.
        let reported = history_values(&router, case, &name).await;
        assert_eq!(
            reported, written,
            "case {case:?}: expected every stored version back, got {} entries",
            reported.len()
        );
        for (written_at, value) in written.iter().enumerate() {
            let selector = format!("{name}:{}", written_at + 1);
            let read = read_value(&router, case, &selector, true).await;
            assert_eq!(
                &read, value,
                "case {case:?}: expected version {} back, got {} characters",
                written_at + 1,
                read.len()
            );
        }

        // What the parameter REPORTS is still the identifier the put supplied: the move
        // changes which key the alias names, not what the parameter was written with.
        let key_id = reported_key_id(&router, case, &name).await;
        assert_eq!(
            key_id, ALIAS,
            "case {case:?}: expected the supplied identifier to be reported, got {key_id:?}"
        );
    }
}

/// RULE: a `KeyId` naming a key that performs no symmetric encryption is refused as the
/// client-side `InvalidKeyId` it is, and nothing is stored — while the symmetric encryption
/// key beside it is served.
#[tokio::test]
async fn a_key_that_performs_no_symmetric_encryption_refuses_the_put() {
    let router = emulator();

    // The rows span the key specs and usages KMS creates
    // (`smithy_query(query="shape", shape="KeySpec")`,
    // `smithy_query(query="shape", shape="KeyUsageType")`): the asymmetric encryption
    // specs, an asymmetric signing spec, an HMAC spec, and the symmetric encryption key
    // the whole set admits.
    let rows: Vec<(&str, &str, Value, bool)> = vec![
        (
            "an RSA_2048 key",
            "/key-spec/rsa-2048",
            json!({ "KeySpec": "RSA_2048", "KeyUsage": "ENCRYPT_DECRYPT" }),
            false,
        ),
        (
            "an RSA_4096 key",
            "/key-spec/rsa-4096",
            json!({ "KeySpec": "RSA_4096", "KeyUsage": "ENCRYPT_DECRYPT" }),
            false,
        ),
        (
            "an elliptic-curve signing key",
            "/key-spec/ecc-sign",
            json!({ "KeySpec": "ECC_NIST_P256", "KeyUsage": "SIGN_VERIFY" }),
            false,
        ),
        (
            "an HMAC key",
            "/key-spec/hmac",
            json!({ "KeySpec": "HMAC_256", "KeyUsage": "GENERATE_VERIFY_MAC" }),
            false,
        ),
        (
            "a symmetric encryption key",
            "/key-spec/symmetric",
            json!({ "KeySpec": "SYMMETRIC_DEFAULT", "KeyUsage": "ENCRYPT_DECRYPT" }),
            true,
        ),
    ];

    for (case, name, attributes, served) in rows {
        let (key_id, _arn) = create_key(&router, case, &attributes).await;
        let name = name.to_string();
        let (status, response) =
            put_secure(&router, &name, "seal-me", Some(&key_id), "Standard", false).await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: the put must succeed, got {status} with {response}"
            );
            let read = read_value(&router, case, &name, true).await;
            assert_eq!(
                read, "seal-me",
                "case {case:?}: expected the sealed value back, got {read:?}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: the put must be refused, got {status} with {response}"
        );
        assert_eq!(
            error_code(&response),
            INVALID_KEY_ID,
            "case {case:?}: expected {INVALID_KEY_ID}, got {response}"
        );
        let stated = error_message(&response);
        assert_eq!(
            stated,
            service_com_amazonaws_ssm_amazonssm::state::secure_string::UNUSABLE_KEY_SPEC_MESSAGE,
            "case {case:?}: expected the service's own sentence, got {stated:?}"
        );
        // Nothing of a refused put is stored: the name holds no parameter at all.
        let (status, response) = call(&router, "GetParameter", &json!({ "Name": name })).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a refused put leaves no parameter, got {status} with {response}"
        );
        assert_eq!(
            error_code(&response),
            "ParameterNotFound",
            "case {case:?}: expected ParameterNotFound, got {response}"
        );
    }
}

/// The one wrapped data key an advanced parameter's stored envelope carries, read off the
/// stored bytes the way a client reading that message format reads them.
struct ReadEnvelope {
    /// The message format version the first byte states.
    version: u8,
    /// The message type the second byte states.
    message_type: u8,
    /// The key provider the data key is wrapped by.
    provider_id: String,
    /// The provider info, which for the key service's provider is the key's own ARN.
    provider_info: String,
    /// The wrapped data key itself.
    encrypted_data_key: Vec<u8>,
}

/// A cursor over the stored bytes, so a field is taken once and a short message fails the
/// case instead of being read past.
struct Reading<'bytes> {
    bytes: &'bytes [u8],
    at: usize,
    case: String,
}

impl Reading<'_> {
    fn take(&mut self, length: usize) -> Vec<u8> {
        let end = self.at + length;
        assert!(
            end <= self.bytes.len(),
            "case {:?}: the envelope must carry {length} bytes at offset {}, got {} in all",
            self.case,
            self.at,
            self.bytes.len()
        );
        let taken = self.bytes[self.at..end].to_vec();
        self.at = end;
        taken
    }

    fn byte(&mut self) -> u8 {
        self.take(1)[0]
    }

    fn be_u16(&mut self) -> usize {
        let taken = self.take(2);
        usize::from(u16::from_be_bytes([taken[0], taken[1]]))
    }

    fn field(&mut self) -> Vec<u8> {
        let length = self.be_u16();
        self.take(length)
    }

    fn text(&mut self) -> String {
        let field = self.field();
        String::from_utf8(field)
            .unwrap_or_else(|_| panic!("case {:?}: a named field is text", self.case))
    }
}

/// Read the envelope `bytes` carries.
fn read_envelope(case: &str, bytes: &[u8]) -> ReadEnvelope {
    let mut reading = Reading {
        bytes,
        at: 0,
        case: case.to_string(),
    };
    let version = reading.byte();
    let message_type = reading.byte();
    let _algorithm_suite = reading.be_u16();
    let _message_id = reading.take(ENVELOPE_MESSAGE_ID_BYTES);
    let _encryption_context = reading.field();
    let keys = reading.be_u16();
    assert_eq!(
        keys, 1,
        "case {case:?}: expected one wrapped data key, got {keys}"
    );
    let provider_id = reading.text();
    let provider_info = reading.text();
    let encrypted_data_key = reading.field();
    ReadEnvelope {
        version,
        message_type,
        provider_id,
        provider_info,
        encrypted_data_key,
    }
}

/// RULE: an advanced parameter's stored value is an envelope stating the version-1 message
/// type, carrying one data key wrapped for the chosen key — and ONLY that key opens the
/// data key — while a standard parameter's stored value is the ciphertext one KMS
/// cryptographic operation answered. Either way the value reads back decrypted.
#[tokio::test]
async fn an_advanced_securestring_is_an_envelope_only_the_chosen_key_opens() {
    let router = emulator();
    let (key_id, key_arn) = create_key(&router, "the parameter's key", &json!({})).await;
    let (other_key, _other_arn) = create_key(&router, "another key", &json!({})).await;

    // The rows span what the rule generalises over: the tier, which decides the form, and
    // the size of the value the form carries.
    let rows: Vec<(&str, &str, &str, String)> = vec![
        (
            "an advanced parameter",
            "/envelope/advanced-small",
            "Advanced",
            "sealed".to_string(),
        ),
        (
            "an advanced parameter past one KMS operation's reach",
            "/envelope/advanced-large",
            "Advanced",
            "k".repeat(5_000),
        ),
        (
            "a standard parameter",
            "/envelope/standard-small",
            "Standard",
            "sealed".to_string(),
        ),
        (
            "a standard parameter at some size",
            "/envelope/standard-large",
            "Standard",
            "k".repeat(3_000),
        ),
    ];

    for (case, name, tier, value) in rows {
        let name = name.to_string();
        put_secure_ok(&router, case, &name, &value, Some(&key_id), tier, false).await;

        // The value reads back whichever form it was stored in.
        let read = read_value(&router, case, &name, true).await;
        assert_eq!(
            read, value,
            "case {case:?}: expected the value back, got {} characters",
            read.len()
        );

        // What the store HOLDS is the form, reported by the read that decrypts nothing.
        let stored = read_value(&router, case, &name, false).await;
        let bytes = ::aws_smithy_types::base64::decode(&stored)
            .unwrap_or_else(|_| panic!("case {case:?}: a stored value is base64, got {stored:?}"));
        if tier != "Advanced" {
            assert_ne!(
                bytes.get(1).copied(),
                Some(ENVELOPE_MESSAGE_TYPE),
                "case {case:?}: a standard parameter is no envelope, got {:?}",
                bytes.get(..2)
            );
            continue;
        }

        let envelope = read_envelope(case, &bytes);
        assert_eq!(
            envelope.version, ENVELOPE_VERSION,
            "case {case:?}: expected message version {ENVELOPE_VERSION}, got {}",
            envelope.version
        );
        assert_eq!(
            envelope.message_type, ENVELOPE_MESSAGE_TYPE,
            "case {case:?}: expected message type {ENVELOPE_MESSAGE_TYPE:#x}, got {:#x}",
            envelope.message_type
        );
        assert_eq!(
            envelope.provider_id, ENVELOPE_KEY_PROVIDER,
            "case {case:?}: expected the key service's provider, got {:?}",
            envelope.provider_id
        );
        assert_eq!(
            envelope.provider_info, key_arn,
            "case {case:?}: expected the chosen key to be named, got {:?}",
            envelope.provider_info
        );

        // The data key is one KMS opens under the chosen key, under the encryption context
        // the parameter's ciphertext is bound to — and under NO other key.
        let parameter_arn =
            service_com_amazonaws_ssm_amazonssm::state::parameter_arn(REGION, &name);
        let blob = ::aws_smithy_types::base64::encode(&envelope.encrypted_data_key);
        let context = json!({ "PARAMETER_ARN": parameter_arn });
        let opened = kms_ok(
            &router,
            case,
            "Decrypt",
            &json!({
                "CiphertextBlob": blob,
                "KeyId": key_id,
                "EncryptionContext": context,
            }),
        )
        .await;
        assert_eq!(
            opened["KeyId"].as_str(),
            Some(key_arn.as_str()),
            "case {case:?}: expected the chosen key to have opened the data key, got {opened}"
        );
        let (status, refused) = kms(
            &router,
            "Decrypt",
            &json!({
                "CiphertextBlob": blob,
                "KeyId": other_key,
                "EncryptionContext": context,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: another key must open nothing, got {status} with {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "IncorrectKeyException",
            "case {case:?}: expected the wrong-key refusal, got {refused}"
        );
    }
}
