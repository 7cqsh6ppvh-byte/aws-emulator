// SPDX-License-Identifier: CC0-1.0

//! `ReEncrypt` across the ASYMMETRIC schemes, driven over the wire through the shared
//! [`super::harness`].
//!
//! The rule under test: each half of a `ReEncrypt` runs under the scheme ITS own key
//! performs and the algorithm its own member names — the source half opens the ciphertext
//! with the private half of an asymmetric `SourceKeyId` under `SourceEncryptionAlgorithm`,
//! or with the material that sealed a symmetric key's envelope, and the destination half
//! seals the recovered plaintext to the public half of an asymmetric `DestinationKeyId`
//! under `DestinationEncryptionAlgorithm`, or into a fresh envelope — so the plaintext
//! survives the move whichever pair of schemes the two halves are, and the answer reports
//! each half's key by ARN, each half's algorithm, and a key material id only for the half
//! that is a symmetric encryption key.
//!
//! The tables differ along what the rule generalises over: which half is asymmetric
//! (source, destination, both), the key spec of the asymmetric key (`RSA_2048`, `RSA_3072`,
//! `RSA_4096`), the encryption algorithm (`RSAES_OAEP_SHA_1`, `RSAES_OAEP_SHA_256`), and
//! the length of the plaintext that is moved — including the longest each scheme carries.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::harness::{
    b64, call, create_key, error_code, error_message, failure, is_lower_hex, ok, router, text,
    unb64, REGION,
};

/// The operation under test.
const OPERATION: &str = "ReEncrypt";

/// The only `EncryptionAlgorithmSpec` a symmetric encryption KMS key performs
/// (`smithy_query(query="doc",shape="ReEncryptRequest",member="DestinationEncryptionAlgorithm")`).
const SYMMETRIC_DEFAULT: &str = "SYMMETRIC_DEFAULT";

/// The length of a `BackingKeyIdType`: 64 characters matching `^[a-f0-9]+$`
/// (`smithy_query(query="operation",operation="ReEncrypt")`).
const KEY_MATERIAL_ID_LEN: usize = 64;

/// One RSA encryption scheme a KMS key pair performs, with the longest plaintext it
/// carries.
struct Scheme {
    key_spec: &'static str,
    algorithm: &'static str,
    /// The documented ceiling for this key spec and algorithm: "RSA_2048 RSAES_OAEP_SHA_1:
    /// 214 bytes RSAES_OAEP_SHA_256: 190 bytes RSA_3072 RSAES_OAEP_SHA_1: 342 bytes
    /// RSAES_OAEP_SHA_256: 318 bytes RSA_4096 RSAES_OAEP_SHA_1: 470 bytes
    /// RSAES_OAEP_SHA_256: 446 bytes" (`smithy_query(query="doc",shape="Encrypt")`).
    ceiling: usize,
}

/// Every RSA encryption scheme the model advertises, each with the ceiling the operation
/// documents for it — the rows a case about an asymmetric half runs over. `SM2PKE` is the
/// one encryption scheme no library reachable from here performs and is left to
/// `re_encrypt`'s refusal table.
const SCHEMES: &[Scheme] = &[
    Scheme {
        key_spec: "RSA_2048",
        algorithm: "RSAES_OAEP_SHA_256",
        ceiling: 190,
    },
    Scheme {
        key_spec: "RSA_2048",
        algorithm: "RSAES_OAEP_SHA_1",
        ceiling: 214,
    },
    Scheme {
        key_spec: "RSA_3072",
        algorithm: "RSAES_OAEP_SHA_256",
        ceiling: 318,
    },
    Scheme {
        key_spec: "RSA_4096",
        algorithm: "RSAES_OAEP_SHA_1",
        ceiling: 470,
    },
];

/// A deterministic plaintext of `len` bytes, so a case names the length it is about and no
/// row depends on a value drawn at random.
fn plaintext(len: usize) -> Vec<u8> {
    (0..len).map(|index| (index % 251) as u8).collect()
}

/// Create a key of `key_spec` for encryption and decryption, answering its key id and ARN.
async fn encryption_key(router: &MultiServiceRouter, key_spec: &str) -> (String, String) {
    let metadata = create_key(
        router,
        &json!({"KeySpec": key_spec, "KeyUsage": "ENCRYPT_DECRYPT"}),
    )
    .await;
    (
        text(key_spec, &metadata, "KeyId"),
        text(key_spec, &metadata, "Arn"),
    )
}

/// Seal `bytes` under `key_id` with `algorithm`, requiring success, and answer the
/// `CiphertextBlob`. A symmetric key is reached by passing [`SYMMETRIC_DEFAULT`].
async fn encrypt(
    router: &MultiServiceRouter,
    case: &str,
    key_id: &str,
    algorithm: &str,
    bytes: &[u8],
) -> Vec<u8> {
    let sealed = ok(
        router,
        "Encrypt",
        &json!({"KeyId": key_id, "Plaintext": b64(bytes), "EncryptionAlgorithm": algorithm}),
    )
    .await;
    unb64(case, &sealed, "CiphertextBlob")
}

/// Open `blob` under `key_id` and `algorithm`, requiring success, and answer the recovered
/// plaintext.
async fn decrypt(
    router: &MultiServiceRouter,
    case: &str,
    blob: &[u8],
    key_id: &str,
    algorithm: &str,
) -> Vec<u8> {
    let opened = ok(
        router,
        "Decrypt",
        &json!({"CiphertextBlob": b64(blob), "KeyId": key_id,
                "EncryptionAlgorithm": algorithm}),
    )
    .await;
    unb64(case, &opened, "Plaintext")
}

/// Assert `member` of `answer` is a `BackingKeyIdType` — 64 lowercase hexadecimal
/// characters — which is what a half performed by a symmetric encryption key reports.
fn assert_key_material_id(case: &str, answer: &Value, member: &str) {
    let value = text(case, answer, member);
    assert!(
        value.len() == KEY_MATERIAL_ID_LEN && is_lower_hex(&value),
        "case {case}: expected {member} to be {KEY_MATERIAL_ID_LEN} lowercase hex \
         characters, got {value:?}"
    );
}

/// Assert `answer` carries no `member`: a key material id "is present only when the
/// operation uses a symmetric encryption KMS key", so a half performed by a key pair
/// reports none.
fn assert_no_key_material_id(case: &str, answer: &Value, member: &str) {
    assert!(
        answer.get(member).is_none_or(Value::is_null),
        "case {case}: expected no {member} for an asymmetric half, got {answer}"
    );
}

/// A ciphertext made under an asymmetric key's public half moves onto a symmetric
/// destination key, and the moved ciphertext opens to the plaintext that went in.
///
/// The rows are every RSA scheme crossed with the lengths of plaintext it carries: one
/// byte, a middling value, and the longest the scheme admits.
#[tokio::test]
async fn an_asymmetric_source_ciphertext_moves_onto_a_symmetric_key() {
    let (router, (symmetric_id, symmetric_arn)) = router_with_a_symmetric_key().await;

    for scheme in SCHEMES {
        let (source_id, source_arn) = encryption_key(&router, scheme.key_spec).await;

        for length in [1, 32, scheme.ceiling] {
            let case = format!(
                "{} under {} moving {length} bytes",
                scheme.key_spec, scheme.algorithm
            );
            let bytes = plaintext(length);
            let sealed = encrypt(&router, &case, &source_id, scheme.algorithm, &bytes).await;

            let answer = ok(
                &router,
                OPERATION,
                &json!({"CiphertextBlob": b64(&sealed), "SourceKeyId": source_id,
                        "SourceEncryptionAlgorithm": scheme.algorithm,
                        "DestinationKeyId": symmetric_id}),
            )
            .await;

            // Each half is reported by its own key's ARN and its own algorithm.
            assert_eq!(
                (
                    text(&case, &answer, "SourceKeyId"),
                    text(&case, &answer, "KeyId"),
                    text(&case, &answer, "SourceEncryptionAlgorithm"),
                    text(&case, &answer, "DestinationEncryptionAlgorithm"),
                ),
                (
                    source_arn.clone(),
                    symmetric_arn.clone(),
                    scheme.algorithm.to_string(),
                    SYMMETRIC_DEFAULT.to_string(),
                ),
                "case {case}: expected each half reported by its own key and algorithm, \
                 got {answer}"
            );
            assert_no_key_material_id(&case, &answer, "SourceKeyMaterialId");
            assert_key_material_id(&case, &answer, "DestinationKeyMaterialId");

            // The move changed the ciphertext and nothing else: the destination key opens
            // it to exactly the plaintext the source ciphertext carried.
            let moved = unb64(&case, &answer, "CiphertextBlob");
            assert_ne!(
                moved, sealed,
                "case {case}: expected the move to produce a new ciphertext, got the input \
                 back"
            );
            let opened = decrypt(&router, &case, &moved, &symmetric_id, SYMMETRIC_DEFAULT).await;
            assert_eq!(
                opened, bytes,
                "case {case}: expected {length} bytes back through the move, got {} bytes",
                opened.len()
            );

            // The source ciphertext was not consumed: it still opens under its own key.
            let again = decrypt(&router, &case, &sealed, &source_id, scheme.algorithm).await;
            assert_eq!(
                again, bytes,
                "case {case}: a ReEncrypt must leave the source ciphertext as it was"
            );
        }
    }
}

/// A ciphertext a symmetric key sealed moves onto an asymmetric destination key, and the
/// moved ciphertext opens under that key's private half.
///
/// The rows are every RSA scheme, crossed with the lengths of plaintext it carries.
#[tokio::test]
async fn a_symmetric_ciphertext_moves_onto_an_asymmetric_key() {
    let (router, (symmetric_id, symmetric_arn)) = router_with_a_symmetric_key().await;

    for scheme in SCHEMES {
        let (destination_id, destination_arn) = encryption_key(&router, scheme.key_spec).await;

        for length in [1, 32, scheme.ceiling] {
            let case = format!(
                "onto {} under {} moving {length} bytes",
                scheme.key_spec, scheme.algorithm
            );
            let bytes = plaintext(length);
            let sealed = encrypt(&router, &case, &symmetric_id, SYMMETRIC_DEFAULT, &bytes).await;

            let answer = ok(
                &router,
                OPERATION,
                &json!({"CiphertextBlob": b64(&sealed), "DestinationKeyId": destination_id,
                        "DestinationEncryptionAlgorithm": scheme.algorithm}),
            )
            .await;

            assert_eq!(
                (
                    text(&case, &answer, "SourceKeyId"),
                    text(&case, &answer, "KeyId"),
                    text(&case, &answer, "SourceEncryptionAlgorithm"),
                    text(&case, &answer, "DestinationEncryptionAlgorithm"),
                ),
                (
                    symmetric_arn.clone(),
                    destination_arn.clone(),
                    SYMMETRIC_DEFAULT.to_string(),
                    scheme.algorithm.to_string(),
                ),
                "case {case}: expected each half reported by its own key and algorithm, \
                 got {answer}"
            );
            assert_key_material_id(&case, &answer, "SourceKeyMaterialId");
            assert_no_key_material_id(&case, &answer, "DestinationKeyMaterialId");

            let moved = unb64(&case, &answer, "CiphertextBlob");
            let opened = decrypt(&router, &case, &moved, &destination_id, scheme.algorithm).await;
            assert_eq!(
                opened, bytes,
                "case {case}: expected {length} bytes back through the move, got {} bytes",
                opened.len()
            );
        }
    }
}

/// Both halves asymmetric: a ciphertext made under one key pair's public half moves onto
/// another's, under each half's own algorithm.
///
/// The rows pair each scheme with the next one in the table, so the two halves differ in
/// key spec and in digest, and the plaintext moved is the longest the narrower of the two
/// carries.
#[tokio::test]
async fn an_asymmetric_ciphertext_moves_onto_another_key_pair() {
    let router = router();

    for (index, source_scheme) in SCHEMES.iter().enumerate() {
        let destination_scheme = &SCHEMES[(index + 1) % SCHEMES.len()];
        let case = format!(
            "{} under {} onto {} under {}",
            source_scheme.key_spec,
            source_scheme.algorithm,
            destination_scheme.key_spec,
            destination_scheme.algorithm
        );
        let (source_id, source_arn) = encryption_key(&router, source_scheme.key_spec).await;
        let (destination_id, destination_arn) =
            encryption_key(&router, destination_scheme.key_spec).await;

        let length = source_scheme.ceiling.min(destination_scheme.ceiling);
        let bytes = plaintext(length);
        let sealed = encrypt(&router, &case, &source_id, source_scheme.algorithm, &bytes).await;

        let answer = ok(
            &router,
            OPERATION,
            &json!({"CiphertextBlob": b64(&sealed), "SourceKeyId": source_id,
                    "SourceEncryptionAlgorithm": source_scheme.algorithm,
                    "DestinationKeyId": destination_id,
                    "DestinationEncryptionAlgorithm": destination_scheme.algorithm}),
        )
        .await;

        assert_eq!(
            (
                text(&case, &answer, "SourceKeyId"),
                text(&case, &answer, "KeyId"),
                text(&case, &answer, "SourceEncryptionAlgorithm"),
                text(&case, &answer, "DestinationEncryptionAlgorithm"),
            ),
            (
                source_arn.clone(),
                destination_arn.clone(),
                source_scheme.algorithm.to_string(),
                destination_scheme.algorithm.to_string(),
            ),
            "case {case}: expected each half reported by its own key and algorithm, got \
             {answer}"
        );
        assert_no_key_material_id(&case, &answer, "SourceKeyMaterialId");
        assert_no_key_material_id(&case, &answer, "DestinationKeyMaterialId");

        let moved = unb64(&case, &answer, "CiphertextBlob");
        let opened = decrypt(
            &router,
            &case,
            &moved,
            &destination_id,
            destination_scheme.algorithm,
        )
        .await;
        assert_eq!(
            opened, bytes,
            "case {case}: expected {length} bytes back through the move, got {} bytes",
            opened.len()
        );
    }
}

/// A request whose asymmetric half cannot serve it is refused for what is wrong with it,
/// and nothing is produced.
///
/// The rows differ in which half is wrong and why: a source algorithm the ciphertext was
/// not made under, a source algorithm the source key spec does not advertise, a source key
/// that did not make the ciphertext, and a plaintext longer than the destination scheme
/// carries.
#[tokio::test]
async fn a_request_an_asymmetric_half_cannot_serve_is_refused() {
    let (router, (symmetric_id, _)) = router_with_a_symmetric_key().await;
    let (rsa_id, _) = encryption_key(&router, "RSA_2048").await;
    let (other_rsa_id, _) = encryption_key(&router, "RSA_2048").await;

    let bytes = plaintext(32);
    let sealed = encrypt(&router, "setup", &rsa_id, "RSAES_OAEP_SHA_256", &bytes).await;
    let symmetric_blob = encrypt(
        &router,
        "setup",
        &symmetric_id,
        SYMMETRIC_DEFAULT,
        &plaintext(1024),
    )
    .await;

    // (case, the request, the expected HTTP status, the expected wire error code)
    let rows: Vec<(&str, Value, u16, &str)> = vec![
        (
            "a SourceEncryptionAlgorithm the ciphertext was not made under",
            json!({"CiphertextBlob": b64(&sealed), "SourceKeyId": rsa_id,
                   "SourceEncryptionAlgorithm": "RSAES_OAEP_SHA_1",
                   "DestinationKeyId": symmetric_id}),
            400,
            "InvalidCiphertextException",
        ),
        (
            "a SourceEncryptionAlgorithm the source key spec does not advertise",
            json!({"CiphertextBlob": b64(&sealed), "SourceKeyId": rsa_id,
                   "SourceEncryptionAlgorithm": "SM2PKE",
                   "DestinationKeyId": symmetric_id}),
            400,
            "InvalidKeyUsageException",
        ),
        (
            "a SourceKeyId naming another key pair",
            json!({"CiphertextBlob": b64(&sealed), "SourceKeyId": other_rsa_id,
                   "SourceEncryptionAlgorithm": "RSAES_OAEP_SHA_256",
                   "DestinationKeyId": symmetric_id}),
            400,
            "InvalidCiphertextException",
        ),
        (
            "a SourceEncryptionContext under an asymmetric source algorithm",
            json!({"CiphertextBlob": b64(&sealed), "SourceKeyId": rsa_id,
                   "SourceEncryptionAlgorithm": "RSAES_OAEP_SHA_256",
                   "SourceEncryptionContext": {"from": "rsa"},
                   "DestinationKeyId": symmetric_id}),
            400,
            "InvalidKeyUsageException",
        ),
        (
            "a plaintext longer than the destination scheme carries",
            json!({"CiphertextBlob": b64(&symmetric_blob), "DestinationKeyId": rsa_id,
                   "DestinationEncryptionAlgorithm": "RSAES_OAEP_SHA_256"}),
            400,
            "ValidationException",
        ),
    ];

    for (case, request, expected_status, expected_code) in rows {
        let (status, code) = failure(&router, OPERATION, &request).await;
        assert_eq!(
            (status, code.as_str()),
            (expected_status, expected_code),
            "case {case:?}: expected HTTP {expected_status} {expected_code}, got {status} \
             {code}"
        );
    }

    // The ceiling refusal names the algorithm, the key spec and the bound, so the caller
    // learns what will fit — the sentence `Encrypt` words for the same bound.
    let (_, payload) = call(
        &router,
        REGION,
        OPERATION,
        &json!({"CiphertextBlob": b64(&symmetric_blob), "DestinationKeyId": rsa_id,
                "DestinationEncryptionAlgorithm": "RSAES_OAEP_SHA_256"}),
    )
    .await;
    assert_eq!(
        error_message(&payload),
        "Algorithm RSAES_OAEP_SHA_256 and key spec RSA_2048 cannot encrypt data larger \
         than 190 bytes.",
        "case the ceiling refusal: expected the documented bound, got {payload}"
    );
    assert_eq!(
        error_code(&payload),
        "ValidationException",
        "case the ceiling refusal: expected a malformed-request refusal, got {payload}"
    );

    // Nothing above moved any state: the asymmetric ciphertext the refused requests handed
    // in still opens under its own key.
    let opened = decrypt(
        &router,
        "after the refusals",
        &sealed,
        &rsa_id,
        "RSAES_OAEP_SHA_256",
    )
    .await;
    assert_eq!(
        opened, bytes,
        "a refused ReEncrypt must leave the input ciphertext exactly as it was"
    );
}

/// A router carrying one symmetric encryption key, with that key's id and ARN — the
/// counterpart every row above moves a ciphertext to or from.
async fn router_with_a_symmetric_key() -> (MultiServiceRouter, (String, String)) {
    let router = router();
    let key = encryption_key(&router, "SYMMETRIC_DEFAULT").await;
    (router, key)
}
