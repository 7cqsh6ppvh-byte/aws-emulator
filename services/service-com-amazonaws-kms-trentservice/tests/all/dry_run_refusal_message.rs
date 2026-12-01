// SPDX-License-Identifier: CC0-1.0

//! What a `DryRun` request is refused WITH, driven over the wire through the shared
//! [`super::harness`].
//!
//! The rule under test: an operation that takes `DryRun` checks the request exactly as a
//! real call and then refuses it with `DryRunOperationException` carrying the one sentence
//! KMS answers for that error class — "The request would have succeeded, but the DryRun
//! option is set." — fixed text with no variable parts, which is NOT the exception shape's
//! own documentation ("the request was rejected because the DryRun parameter was
//! specified", `smithy_query(query="doc",shape="DryRunOperationException")`, which is
//! API-reference prose). Nothing is produced or consumed by the refused call.
//!
//! The table differs along what the rule generalises over: the operation, and so the
//! member carrying the switch, the key the call runs on (symmetric encryption, asymmetric
//! signing, HMAC, key agreement) and whether the operation is a cryptographic one, a data
//! key one or a grant one — every operation of this service that takes `DryRun` and is not
//! already covered by a suite of its own (`key_encapsulation` drives `Encapsulate` and
//! `Decapsulate`).

use serde_json::{json, Value};

use super::harness::{
    b64, call, create_key, error_code, error_message, ok, principal, router, text, unb64, REGION,
};

/// The whole of the message KMS words for this refusal: fixed text, no variable parts.
const DRY_RUN_MESSAGE: &str = "The request would have succeeded, but the DryRun option is set.";

/// The documentation of the `DryRunOperationException` SHAPE, which is prose about the
/// error class rather than the message the wire carries — the text a client must never be
/// handed for this refusal.
const SHAPE_DOCUMENTATION: &str =
    "The request was rejected because the DryRun parameter was specified.";

/// A deterministic message of `len` bytes, so no row depends on a value drawn at random.
fn message(len: usize) -> Vec<u8> {
    (0..len).map(|index| (index % 251) as u8).collect()
}

/// Every operation that takes `DryRun` refuses a request it would otherwise have served
/// with the same sentence, and the request it refused is left unserved.
#[tokio::test]
async fn every_dry_run_is_refused_with_the_one_sentence_kms_words() {
    let router = router();
    let payload = message(64);

    // One key per kind of cryptographic operation in the table, so each row runs on a key
    // that can actually serve it.
    let symmetric = create_key(&router, &json!({"Description": "dry run"})).await;
    let symmetric_id = text("setup", &symmetric, "KeyId");
    let symmetric_arn = text("setup", &symmetric, "Arn");
    let signing = create_key(
        &router,
        &json!({"KeySpec": "ECC_NIST_P256", "KeyUsage": "SIGN_VERIFY"}),
    )
    .await;
    let signing_id = text("setup", &signing, "KeyId");
    let hmac = create_key(
        &router,
        &json!({"KeySpec": "HMAC_256", "KeyUsage": "GENERATE_VERIFY_MAC"}),
    )
    .await;
    let hmac_id = text("setup", &hmac, "KeyId");
    let agreement = create_key(
        &router,
        &json!({"KeySpec": "ECC_NIST_P256", "KeyUsage": "KEY_AGREEMENT"}),
    )
    .await;
    let agreement_id = text("setup", &agreement, "KeyId");
    let peer = create_key(
        &router,
        &json!({"KeySpec": "ECC_NIST_P256", "KeyUsage": "KEY_AGREEMENT"}),
    )
    .await;
    let peer_id = text("setup", &peer, "KeyId");

    // The products a row needs to present something real: a ciphertext, a signature, a
    // MAC, a peer public key and a grant.
    let sealed = ok(
        &router,
        "Encrypt",
        &json!({"KeyId": symmetric_id, "Plaintext": b64(&payload)}),
    )
    .await;
    let blob = text("setup", &sealed, "CiphertextBlob");
    let signed = ok(
        &router,
        "Sign",
        &json!({"KeyId": signing_id, "Message": b64(&payload), "MessageType": "RAW",
                "SigningAlgorithm": "ECDSA_SHA_256"}),
    )
    .await;
    let signature = text("setup", &signed, "Signature");
    let maced = ok(
        &router,
        "GenerateMac",
        &json!({"KeyId": hmac_id, "Message": b64(&payload),
                "MacAlgorithm": "HMAC_SHA_256"}),
    )
    .await;
    let mac = text("setup", &maced, "Mac");
    let published = ok(&router, "GetPublicKey", &json!({"KeyId": peer_id})).await;
    let peer_public_key = text("setup", &published, "PublicKey");
    let grantee = principal("role/DryRunGrantee");
    let granted = ok(
        &router,
        "CreateGrant",
        &json!({"KeyId": symmetric_id, "GranteePrincipal": grantee,
                "Operations": ["Encrypt", "RetireGrant"]}),
    )
    .await;
    let grant_id = text("setup", &granted, "GrantId");

    // (the operation, its request with the switch set)
    let rows: Vec<(&str, Value)> = vec![
        (
            "Encrypt",
            json!({"KeyId": symmetric_id, "Plaintext": b64(&payload), "DryRun": true}),
        ),
        ("Decrypt", json!({"CiphertextBlob": blob, "DryRun": true})),
        (
            "ReEncrypt",
            json!({"CiphertextBlob": blob, "DestinationKeyId": symmetric_id,
                   "DryRun": true}),
        ),
        (
            "GenerateDataKey",
            json!({"KeyId": symmetric_id, "KeySpec": "AES_256", "DryRun": true}),
        ),
        (
            "GenerateDataKeyWithoutPlaintext",
            json!({"KeyId": symmetric_id, "KeySpec": "AES_256", "DryRun": true}),
        ),
        (
            "GenerateDataKeyPair",
            json!({"KeyId": symmetric_id, "KeyPairSpec": "ECC_NIST_P256", "DryRun": true}),
        ),
        (
            "GenerateDataKeyPairWithoutPlaintext",
            json!({"KeyId": symmetric_id, "KeyPairSpec": "ECC_NIST_P256", "DryRun": true}),
        ),
        (
            "Sign",
            json!({"KeyId": signing_id, "Message": b64(&payload), "MessageType": "RAW",
                   "SigningAlgorithm": "ECDSA_SHA_256", "DryRun": true}),
        ),
        (
            "Verify",
            json!({"KeyId": signing_id, "Message": b64(&payload), "MessageType": "RAW",
                   "Signature": signature, "SigningAlgorithm": "ECDSA_SHA_256",
                   "DryRun": true}),
        ),
        (
            "GenerateMac",
            json!({"KeyId": hmac_id, "Message": b64(&payload),
                   "MacAlgorithm": "HMAC_SHA_256", "DryRun": true}),
        ),
        (
            "VerifyMac",
            json!({"KeyId": hmac_id, "Message": b64(&payload), "Mac": mac,
                   "MacAlgorithm": "HMAC_SHA_256", "DryRun": true}),
        ),
        (
            "DeriveSharedSecret",
            json!({"KeyId": agreement_id, "KeyAgreementAlgorithm": "ECDH",
                   "PublicKey": peer_public_key, "DryRun": true}),
        ),
        (
            "CreateGrant",
            json!({"KeyId": symmetric_id, "GranteePrincipal": grantee,
                   "Operations": ["Decrypt"], "DryRun": true}),
        ),
        (
            "RetireGrant",
            json!({"KeyId": symmetric_arn, "GrantId": grant_id, "DryRun": true}),
        ),
        (
            "RevokeGrant",
            json!({"KeyId": symmetric_id, "GrantId": grant_id, "DryRun": true}),
        ),
    ];

    for (operation, request) in rows {
        let (status, body) = call(&router, REGION, operation, &request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "DryRunOperationException"),
            "case {operation}: expected the dry-run refusal, got {status} with {body}"
        );
        let answered = error_message(&body);
        assert_eq!(
            answered, DRY_RUN_MESSAGE,
            "case {operation}: expected {DRY_RUN_MESSAGE:?}, got {answered:?}"
        );
        assert_ne!(
            answered, SHAPE_DOCUMENTATION,
            "case {operation}: the shape's documentation is not the wire message, got \
             {answered:?}"
        );
    }

    // Nothing the dry runs touched was produced or consumed: the ciphertext still opens,
    // the grant the rows asked to retire and revoke is still held, and no grant was
    // created by the refused `CreateGrant`.
    let opened = ok(
        &router,
        "Decrypt",
        &json!({"CiphertextBlob": blob, "KeyId": symmetric_id}),
    )
    .await;
    assert_eq!(
        unb64("after the dry runs", &opened, "Plaintext"),
        payload,
        "a dry run must consume nothing: the ciphertext still opens"
    );
    let listed = ok(&router, "ListGrants", &json!({"KeyId": symmetric_id})).await;
    let grants = listed["Grants"].as_array().cloned().unwrap_or_default();
    let held: Vec<String> = grants
        .iter()
        .map(|grant| text("after the dry runs", grant, "GrantId"))
        .collect();
    assert_eq!(
        held,
        vec![grant_id],
        "a dry run must write nothing: the one grant created outside the table is all the \
         key holds, got {listed}"
    );
}
