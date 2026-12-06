// SPDX-License-Identifier: CC0-1.0

//! What a `Decrypt` whose `KeyId` is not the key that can open its ciphertext is refused
//! with — and which of the two the refusal is about.
//!
//! The rule under test: which key opens a ciphertext follows from the CIPHERTEXT. A
//! ciphertext a symmetric encryption key sealed carries "metadata that it adds to the
//! symmetric ciphertext blob", so it names its own key, and the request's `KeyId` is only an
//! assertion about it — "if you identify a different KMS key, the `Decrypt` operation throws
//! an `IncorrectKeyException`"
//! (`smithy_query(query="doc",shape="DecryptRequest",member="KeyId")`) — so every identifier
//! that is not that key earns that one refusal, whatever else it is, and the caller is told
//! nothing further about what it named. Bytes carrying no such metadata were produced
//! outside KMS under the public half of a key pair, where `KeyId` is "required" and is the
//! only reference to a key there is: there a missing identifier is reported as the missing
//! key it names, and a key that could not have produced those bytes leaves the bytes
//! themselves as what is wrong.
//!
//! The tables differ along what the rule generalises over: the FORM of the ciphertext (an
//! envelope of this endpoint, or bytes that are none) and what the identifier names — another
//! key, an alias of another key, a key of a usage that cannot decrypt, an identifier of no
//! key, an alias of no key, an identifier that is no key identifier at all, and the key that
//! can actually open the bytes.

use serde_json::{json, Value};

use super::harness::{
    alias_arn, b64, call, create_alias, create_key, error_code, error_message, ok, text, unb64,
    REGION,
};

/// The whole of the message KMS words the wrong-key refusal with: fixed text that names
/// NEITHER key, since the answer is only that the key the caller named cannot perform this
/// operation on this ciphertext.
const INCORRECT_KEY_MESSAGE: &str =
    "The key ID in the request does not identify a CMK that can perform this operation.";

/// Bytes no key of this endpoint sealed, and no key pair of it produced: the `CiphertextBlob`
/// of a request whose bytes carry no metadata at all.
fn opaque(len: usize) -> Vec<u8> {
    (0..len).map(|index| (index % 253) as u8).collect()
}

/// A ciphertext a symmetric key sealed names that key, so every identifier that is not it is
/// the wrong-key refusal — and the key that sealed it opens it however it is named.
#[tokio::test]
async fn an_identifier_that_is_not_the_sealing_key_is_the_wrong_key_refusal() {
    let router = super::harness::router();
    let payload = b"sealed under one key".to_vec();

    let sealing = create_key(&router, &json!({"Description": "sealing"})).await;
    let sealing_id = text("setup", &sealing, "KeyId");
    let sealing_arn = text("setup", &sealing, "Arn");
    let other = create_key(&router, &json!({"Description": "another"})).await;
    let other_id = text("setup", &other, "KeyId");
    let signing = create_key(
        &router,
        &json!({"KeySpec": "ECC_NIST_P256", "KeyUsage": "SIGN_VERIFY"}),
    )
    .await;
    let signing_id = text("setup", &signing, "KeyId");
    create_alias(&router, "setup", "alias/decrypt-sealing", &sealing_id).await;
    create_alias(&router, "setup", "alias/decrypt-other", &other_id).await;

    let sealed = ok(
        &router,
        "Encrypt",
        &json!({"KeyId": sealing_id, "Plaintext": b64(&payload)}),
    )
    .await;
    let blob = text("setup", &sealed, "CiphertextBlob");
    let account = engine::emulator_account_id();

    // Identifiers that are not the key the ciphertext names.
    let wrong: Vec<(&str, String)> = vec![
        ("another key of this account", other_id.clone()),
        ("the ARN of another key", text("setup", &other, "Arn")),
        ("an alias of another key", "alias/decrypt-other".to_string()),
        (
            "the alias ARN of another key",
            alias_arn(REGION, "alias/decrypt-other"),
        ),
        ("a key that cannot decrypt at all", signing_id.clone()),
        (
            "an identifier of the form KMS issues that names no key",
            "00000000-0000-4000-8000-000000000000".to_string(),
        ),
        (
            "a key ARN of this Region that names no key",
            format!("arn:aws:kms:{REGION}:{account}:key/00000000-0000-4000-8000-000000000000"),
        ),
        ("an alias nothing created", "alias/decrypt-absent".to_string()),
        (
            "an identifier that is no key identifier at all",
            format!("arn:aws:kms:{REGION}:{account}:thing/abc"),
        ),
    ];
    for (case, identifier) in wrong {
        let (status, body) = call(
            &router,
            REGION,
            "Decrypt",
            &json!({"CiphertextBlob": blob, "KeyId": identifier}),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "IncorrectKeyException"),
            "case {case}: expected HTTP 400 IncorrectKeyException, got {status} with {body}"
        );
        let answered = error_message(&body);
        assert_eq!(
            answered, INCORRECT_KEY_MESSAGE,
            "case {case}: expected {INCORRECT_KEY_MESSAGE:?}, got {answered:?}"
        );
        assert!(
            !answered.contains(&sealing_id) && !answered.contains(&identifier),
            "case {case}: the refusal names neither key, got {answered:?}"
        );
    }

    // Every way of naming the key that DID seal it opens it, as does naming no key at all.
    let named: Vec<(&str, Value)> = vec![
        ("no KeyId at all", json!({"CiphertextBlob": blob})),
        (
            "the sealing key by id",
            json!({"CiphertextBlob": blob, "KeyId": sealing_id}),
        ),
        (
            "the sealing key by ARN",
            json!({"CiphertextBlob": blob, "KeyId": sealing_arn}),
        ),
        (
            "the sealing key by alias",
            json!({"CiphertextBlob": blob, "KeyId": "alias/decrypt-sealing"}),
        ),
    ];
    for (case, request) in named {
        let opened = ok(&router, "Decrypt", &request).await;
        assert_eq!(
            unb64(case, &opened, "Plaintext"),
            payload,
            "case {case}: expected the plaintext back, got {opened}"
        );
    }
}

/// Bytes carrying no metadata of this endpoint are a ciphertext for the key the REQUEST
/// names, so the refusal is about whichever of the two the request got wrong: the key, when
/// the identifier names none, and the ciphertext, when it names one.
#[tokio::test]
async fn bytes_naming_no_key_are_judged_against_the_key_the_request_names() {
    let router = super::harness::router();
    let symmetric = create_key(&router, &json!({"Description": "symmetric"})).await;
    let symmetric_id = text("setup", &symmetric, "KeyId");
    let pair = create_key(
        &router,
        &json!({"KeySpec": "RSA_2048", "KeyUsage": "ENCRYPT_DECRYPT"}),
    )
    .await;
    let pair_id = text("setup", &pair, "KeyId");
    let absent = "00000000-0000-4000-8000-000000000000";
    let account = engine::emulator_account_id();
    let foreign = opaque(256);

    // (the case, the request, the error class, the message when the class carries one)
    let rows: Vec<(&str, Value, &str, Option<String>)> = vec![
        (
            // Nothing names a key: the bytes are no ciphertext this endpoint can open.
            "no KeyId at all",
            json!({"CiphertextBlob": b64(&foreign)}),
            "InvalidCiphertextException",
            None,
        ),
        (
            "a KeyId that names no key of this account",
            json!({"CiphertextBlob": b64(&foreign), "KeyId": absent}),
            "NotFoundException",
            Some(format!(
                "Key 'arn:aws:kms:{REGION}:{account}:key/{absent}' does not exist"
            )),
        ),
        (
            "an alias that names no key of this account",
            json!({"CiphertextBlob": b64(&foreign), "KeyId": "alias/decrypt-nothing"}),
            "NotFoundException",
            Some(format!(
                "Alias arn:aws:kms:{REGION}:{account}:alias/decrypt-nothing is not found."
            )),
        ),
        (
            // The key exists and seals its ciphertexts into an envelope, so these bytes
            // are not its ciphertext: what is wrong is the ciphertext.
            "a symmetric encryption key, which seals an envelope",
            json!({"CiphertextBlob": b64(&foreign), "KeyId": symmetric_id}),
            "InvalidCiphertextException",
            None,
        ),
        (
            // The key pair does receive bytes with no metadata — these are just not its
            // ciphertext.
            "a key pair, under an algorithm its spec advertises",
            json!({"CiphertextBlob": b64(&foreign), "KeyId": pair_id,
                   "EncryptionAlgorithm": "RSAES_OAEP_SHA_256"}),
            "InvalidCiphertextException",
            None,
        ),
    ];

    for (case, request, expected, message) in rows {
        let (status, body) = call(&router, REGION, "Decrypt", &request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, expected),
            "case {case}: expected HTTP 400 {expected}, got {status} with {body}"
        );
        let answered = error_message(&body);
        match message {
            Some(message) => assert_eq!(
                answered, message,
                "case {case}: expected {message:?}, got {answered:?}"
            ),
            // The ciphertext refusal states nothing: a caller presenting bytes KMS cannot
            // open is not told which of the ciphertext, the key and the encryption context
            // did not agree.
            None => assert!(
                answered.is_empty(),
                "case {case}: this refusal carries no message, got {answered:?}"
            ),
        }
    }

    // The control: a ciphertext the key pair's public half DID produce opens under the
    // private half this endpoint holds, which is the path the rows above walk past.
    let payload = b"encrypted to a public key".to_vec();
    let sealed = ok(
        &router,
        "Encrypt",
        &json!({"KeyId": pair_id, "Plaintext": b64(&payload),
                "EncryptionAlgorithm": "RSAES_OAEP_SHA_256"}),
    )
    .await;
    let opened = ok(
        &router,
        "Decrypt",
        &json!({"CiphertextBlob": text("setup", &sealed, "CiphertextBlob"),
                "KeyId": pair_id, "EncryptionAlgorithm": "RSAES_OAEP_SHA_256"}),
    )
    .await;
    assert_eq!(
        unb64("a ciphertext of this key pair", &opened, "Plaintext"),
        payload,
        "case a ciphertext of this key pair: expected the plaintext back, got {opened}"
    );
}
