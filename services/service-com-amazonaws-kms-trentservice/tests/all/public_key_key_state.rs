// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH key states let `GetPublicKey` report an asymmetric KMS
//! key's public half, driven over the wire through the shared [`super::harness`].
//!
//! The rule under test: `GetPublicKey` REPORTS the public half an asymmetric KMS key
//! publishes and uses the private half for nothing, so a key the account has DISABLED
//! still answers it — disabling withholds the key material from the operations that USE
//! the key, not the material the key already publishes — while a key that holds no
//! readable key material at all (awaiting deletion, awaiting imported key material) is
//! refused with `KMSInvalidStateException` naming the state the key is in.
//!
//! Three suites assert it over TABLES rather than one call:
//!
//! 1. the published answer is the same before a disable, while disabled, and after the
//!    key is enabled again, over every `KeyUsage` an asymmetric key pair can carry and
//!    several `KeySpec`s under each;
//! 2. the other half of the rule: while the key is disabled, every operation that
//!    performs cryptography WITH the key is still refused, and the public half is still
//!    published;
//! 3. the key states in which the key holds no readable key material, with the sentence
//!    the refusal carries.
//!
//! What a `GetPublicKey` answer CONTAINS for each spec is [`super::public_key`]'s rule;
//! this suite is about the key states that answer it at all.

use serde_json::{json, Value};

use super::harness::{
    b64, call, create_key, describe, ok, refused, router, text, unb64, REGION,
};

/// One row of the key-state table: an asymmetric `KeySpec`, the `KeyUsage` the key is
/// created with, and the one algorithm list that usage selects
/// (`smithy_query(query="operation",operation="GetPublicKey")`).
struct PairCase {
    key_spec: &'static str,
    key_usage: &'static str,
    algorithms_member: &'static str,
}

/// Rows spanning the key pairs a disable can be observed on: every `KeyUsage` an
/// asymmetric key pair carries (signing, encrypting, key agreement), over both families
/// of key material, and at more than one modulus size and curve — the `KeySpec` and
/// `KeyUsage` pairs of `smithy_query(query="doc",shape="CreateKeyRequest",member="KeyUsage")`.
const PAIR_CASES: &[PairCase] = &[
    PairCase {
        key_spec: "RSA_2048",
        key_usage: "SIGN_VERIFY",
        algorithms_member: "SigningAlgorithms",
    },
    PairCase {
        key_spec: "RSA_3072",
        key_usage: "ENCRYPT_DECRYPT",
        algorithms_member: "EncryptionAlgorithms",
    },
    PairCase {
        key_spec: "ECC_NIST_P256",
        key_usage: "SIGN_VERIFY",
        algorithms_member: "SigningAlgorithms",
    },
    PairCase {
        key_spec: "ECC_NIST_P384",
        key_usage: "KEY_AGREEMENT",
        algorithms_member: "KeyAgreementAlgorithms",
    },
    PairCase {
        key_spec: "ECC_NIST_EDWARDS25519",
        key_usage: "SIGN_VERIFY",
        algorithms_member: "SigningAlgorithms",
    },
];

/// The public key `GetPublicKey` publishes for an identifier, requiring success.
async fn published(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> Value {
    let (status, answer) = call(router, REGION, "GetPublicKey", &json!({"KeyId": identifier})).await;
    assert_eq!(
        status, 200,
        "case {case}: expected the public half to be published, got {status} with {answer}"
    );
    answer
}

/// The `KeyState` `DescribeKey` reports for an identifier.
async fn key_state(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> String {
    text(case, &describe(router, identifier).await, "KeyState")
}

/// Rule: the published public half of an asymmetric KMS key does not depend on whether
/// the key is enabled — the answer before a disable, while disabled and after an enable
/// is the same answer, member for member.
#[tokio::test]
async fn a_disabled_asymmetric_key_publishes_the_same_public_half() {
    let router = router();

    for row in PAIR_CASES {
        let case = format!("{} {}", row.key_spec, row.key_usage);
        let metadata = create_key(
            &router,
            &json!({"KeySpec": row.key_spec, "KeyUsage": row.key_usage}),
        )
        .await;
        let key_id = text(&case, &metadata, "KeyId");
        let key_arn = text(&case, &metadata, "Arn");

        let enabled = published(&router, &case, &key_id).await;
        assert_eq!(
            enabled["KeyId"], json!(key_arn),
            "case {case}: the answer names the key by its ARN, got {enabled}"
        );
        assert_eq!(
            enabled["KeySpec"], json!(row.key_spec),
            "case {case}: expected KeySpec {}, got {enabled}", row.key_spec
        );
        assert_eq!(
            enabled["KeyUsage"], json!(row.key_usage),
            "case {case}: expected KeyUsage {}, got {enabled}", row.key_usage
        );
        assert!(
            enabled[row.algorithms_member]
                .as_array()
                .is_some_and(|algorithms| !algorithms.is_empty()),
            "case {case}: expected a non-empty {}, got {enabled}", row.algorithms_member
        );
        assert!(
            !unb64(&case, &enabled, "PublicKey").is_empty(),
            "case {case}: expected the published public key, got {enabled}"
        );

        // Disabling the key withholds its key material from the operations that USE it;
        // the material it publishes is unchanged, so the answer is too — including the
        // deprecated `CustomerMasterKeySpec`, which "has the same value" as `KeySpec`.
        ok(&router, "DisableKey", &json!({"KeyId": key_id})).await;
        assert_eq!(
            key_state(&router, &case, &key_id).await,
            "Disabled",
            "case {case}: the key must be disabled for this row"
        );
        let disabled = published(&router, &case, &key_arn).await;
        assert_eq!(
            disabled, enabled,
            "case {case}: a disabled key publishes the same public half, got {disabled}"
        );

        // Reporting it is only a report: the key state the next caller sees is the one
        // the disable left.
        assert_eq!(
            key_state(&router, &case, &key_id).await,
            "Disabled",
            "case {case}: publishing the public half must leave the key state alone"
        );

        // And enabling the key again changes nothing about the public half either.
        ok(&router, "EnableKey", &json!({"KeyId": key_id})).await;
        let re_enabled = published(&router, &case, &key_id).await;
        assert_eq!(
            re_enabled, enabled,
            "case {case}: an enabled key publishes the same public half, got {re_enabled}"
        );
    }
}

/// Rule, the other half: while the key is disabled every operation that performs
/// cryptography WITH the key is refused — the key material is withheld from those — and
/// the public half is published all the same.
#[tokio::test]
async fn a_disabled_key_refuses_the_operations_that_use_it_and_still_publishes() {
    let router = router();

    // A signing key, an encryption key and a key-agreement key, each disabled after the
    // one request that needs its enabled state to produce an input for the rows below.
    let signing = create_key(
        &router,
        &json!({"KeySpec": "ECC_NIST_P256", "KeyUsage": "SIGN_VERIFY"}),
    )
    .await;
    let signing_key_id = text("signing", &signing, "KeyId");
    let message = b64(b"a message to sign");
    let signature = text(
        "signing",
        &ok(
            &router,
            "Sign",
            &json!({"KeyId": signing_key_id, "Message": message,
                    "SigningAlgorithm": "ECDSA_SHA_256"}),
        )
        .await,
        "Signature",
    );

    let encrypting = create_key(
        &router,
        &json!({"KeySpec": "RSA_2048", "KeyUsage": "ENCRYPT_DECRYPT"}),
    )
    .await;
    let encrypting_key_id = text("encrypting", &encrypting, "KeyId");
    let ciphertext = text(
        "encrypting",
        &ok(
            &router,
            "Encrypt",
            &json!({"KeyId": encrypting_key_id, "Plaintext": b64(b"a plaintext"),
                    "EncryptionAlgorithm": "RSAES_OAEP_SHA_256"}),
        )
        .await,
        "CiphertextBlob",
    );

    let agreeing = create_key(
        &router,
        &json!({"KeySpec": "ECC_NIST_P256", "KeyUsage": "KEY_AGREEMENT"}),
    )
    .await;
    let agreeing_key_id = text("agreeing", &agreeing, "KeyId");
    // A peer public key on the same curve, so the row is refused for the key state and
    // for nothing else.
    let peer = create_key(
        &router,
        &json!({"KeySpec": "ECC_NIST_P256", "KeyUsage": "KEY_AGREEMENT"}),
    )
    .await;
    let peer_public_key = text(
        "agreeing",
        &published(&router, "agreeing", &text("agreeing", &peer, "KeyId")).await,
        "PublicKey",
    );

    for key_id in [&signing_key_id, &encrypting_key_id, &agreeing_key_id] {
        ok(&router, "DisableKey", &json!({"KeyId": key_id})).await;
    }

    // Rows: an operation KMS performs WITH one of these keys, which the disabled state
    // refuses. They span signing, verifying, encrypting, decrypting and agreeing — so
    // both the private half and the public half as KMS USES them.
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "Sign",
            &signing_key_id,
            json!({"KeyId": signing_key_id, "Message": message,
                   "SigningAlgorithm": "ECDSA_SHA_256"}),
        ),
        (
            "Verify",
            &signing_key_id,
            json!({"KeyId": signing_key_id, "Message": message, "Signature": signature,
                   "SigningAlgorithm": "ECDSA_SHA_256"}),
        ),
        (
            "Encrypt",
            &encrypting_key_id,
            json!({"KeyId": encrypting_key_id, "Plaintext": b64(b"a plaintext"),
                   "EncryptionAlgorithm": "RSAES_OAEP_SHA_256"}),
        ),
        (
            "Decrypt",
            &encrypting_key_id,
            json!({"CiphertextBlob": ciphertext, "KeyId": encrypting_key_id,
                   "EncryptionAlgorithm": "RSAES_OAEP_SHA_256"}),
        ),
        (
            "DeriveSharedSecret",
            &agreeing_key_id,
            json!({"KeyId": agreeing_key_id, "KeyAgreementAlgorithm": "ECDH",
                   "PublicKey": peer_public_key}),
        ),
    ];

    for (operation, key_id, request) in rows {
        let (status, code, _message) = refused(&router, REGION, operation, &request).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "DisabledException"),
            "case {operation} on a disabled key: expected HTTP 400 DisabledException, got \
             {status} {code}"
        );
        // The same key, in the same state, still publishes its public half.
        let answer = published(&router, operation, key_id).await;
        assert!(
            answer["PublicKey"].is_string(),
            "case {operation} on a disabled key: expected the public half to still be \
             published, got {answer}"
        );
    }
}

/// Rule, continued: a key state in which the key holds no readable key material refuses
/// the report with `KMSInvalidStateException`, whose message names the key and the state
/// it is in.
#[tokio::test]
async fn a_key_holding_no_readable_material_refuses_to_publish() {
    let router = router();

    let awaiting_deletion = create_key(
        &router,
        &json!({"KeySpec": "RSA_2048", "KeyUsage": "SIGN_VERIFY"}),
    )
    .await;
    let awaiting_deletion_key_id = text("pending deletion", &awaiting_deletion, "KeyId");
    let awaiting_deletion_arn = text("pending deletion", &awaiting_deletion, "Arn");
    ok(
        &router,
        "ScheduleKeyDeletion",
        &json!({"KeyId": awaiting_deletion_key_id, "PendingWindowInDays": 7}),
    )
    .await;

    let awaiting_material = create_key(
        &router,
        &json!({"KeySpec": "RSA_2048", "KeyUsage": "SIGN_VERIFY", "Origin": "EXTERNAL"}),
    )
    .await;
    let awaiting_material_key_id = text("pending import", &awaiting_material, "KeyId");
    let awaiting_material_arn = text("pending import", &awaiting_material, "Arn");

    // Rows: the key state the key is in, the identifier the request names, and the
    // sentence KMS words that state's refusal with — "<key arn> is <the state, as
    // prose>."
    let rows: Vec<(&str, &str, String)> = vec![
        (
            "a key awaiting deletion",
            &awaiting_deletion_key_id,
            format!("{awaiting_deletion_arn} is pending deletion."),
        ),
        (
            "a key awaiting imported key material",
            &awaiting_material_key_id,
            format!("{awaiting_material_arn} is pending import."),
        ),
    ];

    for (case, identifier, expected_message) in rows {
        let (status, code, message) = refused(
            &router,
            REGION,
            "GetPublicKey",
            &json!({"KeyId": identifier}),
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "KMSInvalidStateException"),
            "case {case}: expected HTTP 400 KMSInvalidStateException, got {status} {code}"
        );
        assert_eq!(
            message, expected_message,
            "case {case}: expected the refusal to name the key and its state"
        );
    }
}
