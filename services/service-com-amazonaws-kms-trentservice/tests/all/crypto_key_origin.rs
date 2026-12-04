// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the origin every KMS cryptographic answer reports, driven over
//! the wire through the shared [`super::harness`].
//!
//! The rule under test: a successful cryptographic operation reports where the key
//! material that served it comes from — the `OriginType` of the KMS key the request
//! resolved to — and it is the SAME value `DescribeKey` reports as `KeyMetadata.Origin`
//! for that key, because both are projections of one stored key record. A key KMS
//! generated the material for therefore reports `AWS_KMS`, the documented default ("The
//! default is AWS_KMS, which means that KMS creates the key material",
//! `smithy_query(query="doc",shape="CreateKeyRequest",member="Origin")`), while a key
//! whose material was IMPORTED reports `EXTERNAL`. An operation that names TWO keys
//! reports one origin per key.
//!
//! `Decrypt`, `DeriveSharedSecret`, `GenerateDataKeyPair` and `CreateGrant` carry the same
//! member and have their own suites (`decrypt_key_origin.rs`, `key_agreement.rs`,
//! `data_key_pair_key_origin.rs`, `grant_read_projection.rs`); this suite covers the rest
//! of the cryptographic surface: data-key generation without the plaintext, data-key-pair
//! generation without the plaintext, re-encryption (both halves), MAC generation and
//! verification, signing and signature verification, and the public-key report.
//!
//! The assertions are made over TABLES whose rows differ in where the serving key's
//! material comes from (KMS-generated, imported), in the key's spec and usage, and in how
//! the request names the key (key id, key ARN, alias) — the member belongs to the
//! response, not to one request shape.
//!
//! One more test here is about the MODEL rather than the wire: the snapshot in
//! `smithy-model/` is kept exactly as shipped and does NOT declare an origin member for
//! any of these operations (it declares `KeyOrigin` on `DeriveSharedSecretResponse` only),
//! which is why each `src/ops/<operation>.rs` declares the member schema itself; the last
//! test pins that, so a refreshed snapshot that adds the member is noticed instead of
//! being shadowed.

use serde_json::{json, Value};
use service_com_amazonaws_kms_trentservice::state::random_bytes;
use smithy_server_runtime::MultiServiceRouter;

use super::harness::{b64, create_alias, create_key, describe, ok, router, text, unb64, wrap};

/// Every `OriginType` the model declares
/// (`smithy_query(query="shape",shape="OriginType")`), which is the set a reported origin
/// must come from.
const ORIGIN_TYPE_VALUES: &[&str] = &["AWS_KMS", "EXTERNAL", "AWS_CLOUDHSM", "EXTERNAL_KEY_STORE"];

/// How many bytes of key material a symmetric encryption KMS key takes, which is what an
/// import of such a key has to carry.
const SYMMETRIC_MATERIAL_LEN: usize = 32;

/// A KMS key whose material was IMPORTED, which is what makes its origin `EXTERNAL`:
/// created with `Origin: EXTERNAL`, then given 32 bytes of symmetric material wrapped
/// under the public key `GetParametersForImport` hands out. Returns its key id.
async fn key_with_imported_material(router: &MultiServiceRouter, case: &str) -> String {
    let metadata = create_key(router, &json!({"Origin": "EXTERNAL"})).await;
    let key_id = text(case, &metadata, "KeyId");
    let parameters = ok(
        router,
        "GetParametersForImport",
        &json!({
            "KeyId": key_id,
            "WrappingAlgorithm": "RSAES_OAEP_SHA_256",
            "WrappingKeySpec": "RSA_2048",
        }),
    )
    .await;
    let wrapping_key = unb64(case, &parameters, "PublicKey");
    let import_token = text(case, &parameters, "ImportToken");
    let material = random_bytes(SYMMETRIC_MATERIAL_LEN)
        .unwrap_or_else(|| panic!("case {case}: the platform produces entropy"));
    let wrapped = wrap(case, &wrapping_key, "RSAES_OAEP_SHA_256", &material);
    ok(
        router,
        "ImportKeyMaterial",
        &json!({
            "KeyId": key_id,
            "ImportToken": import_token,
            "EncryptedKeyMaterial": b64(&wrapped),
            "ExpirationModel": "KEY_MATERIAL_DOES_NOT_EXPIRE",
        }),
    )
    .await;
    key_id
}

/// The origin `DescribeKey` reports for a key, which is what every answer below must
/// report for the same key.
async fn origin_of(router: &MultiServiceRouter, case: &str, key_id: &str) -> String {
    text(case, &describe(router, key_id).await, "Origin")
}

/// Assert `answer` reports `expected` under `member`, and that the value is one of the
/// modelled `OriginType` values.
fn assert_origin(case: &str, answer: &Value, member: &str, expected: &str) {
    let reported = answer[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: expected a {member} member in {answer}"));
    assert_eq!(
        reported, expected,
        "case {case}: the answer must report the origin DescribeKey reports ({expected}), got \
         {reported}"
    );
    assert!(
        ORIGIN_TYPE_VALUES.contains(&reported),
        "case {case}: the reported origin must be a modelled OriginType, got {reported}"
    );
}

/// Every data-key and data-key-pair generation reports the sealing key's origin, however
/// the request names that key — `AWS_KMS` for a key KMS made the material for, `EXTERNAL`
/// for one whose material was imported.
#[tokio::test]
async fn data_key_generation_reports_the_origin_describe_key_reports() {
    let router = router();

    let generated = text(
        "setup",
        &create_key(&router, &json!({"Description": "kms generated"})).await,
        "KeyId",
    );
    let imported = key_with_imported_material(&router, "setup").await;

    for (key_case, key_id, expected) in [
        ("a key KMS generated the material for", &generated, "AWS_KMS"),
        ("a key whose material was imported", &imported, "EXTERNAL"),
    ] {
        let reported_by_describe = origin_of(&router, key_case, key_id).await;
        assert_eq!(
            reported_by_describe, expected,
            "case {key_case}: DescribeKey must report {expected}, got {reported_by_describe}"
        );
        let key_arn = text(key_case, &describe(&router, key_id).await, "Arn");
        let alias = format!("alias/crypto-origin-{key_id}");
        create_alias(&router, key_case, &alias, key_id).await;

        for (form, identifier) in [
            ("by key id", key_id.as_str()),
            ("by key ARN", key_arn.as_str()),
            ("by alias", alias.as_str()),
        ] {
            for (operation, request) in [
                (
                    "GenerateDataKey",
                    json!({"KeyId": identifier, "KeySpec": "AES_256"}),
                ),
                (
                    "GenerateDataKeyWithoutPlaintext",
                    json!({"KeyId": identifier, "NumberOfBytes": 32}),
                ),
                (
                    "GenerateDataKeyPairWithoutPlaintext",
                    json!({"KeyId": identifier, "KeyPairSpec": "ECC_NIST_P256"}),
                ),
            ] {
                let case = format!("{key_case} / {operation} / {form}");
                let answer = ok(&router, operation, &request).await;
                assert_origin(&case, &answer, "KeyOrigin", &reported_by_describe);
                assert_eq!(
                    answer["KeyId"],
                    json!(key_arn),
                    "case {case}: the answer must name the sealing key by its ARN, got {answer}"
                );
            }
        }
    }
}

/// `ReEncrypt` names two keys, so it reports two origins: the key that OPENED the
/// ciphertext and the key that re-wrapped it, each the origin `DescribeKey` reports for
/// that key.
#[tokio::test]
async fn re_encrypt_reports_the_origin_of_each_half() {
    let router = router();

    let generated = text(
        "setup",
        &create_key(&router, &json!({"Description": "kms generated"})).await,
        "KeyId",
    );
    let imported = key_with_imported_material(&router, "setup").await;

    // Rows: which key sealed the ciphertext and which key re-wraps it, so each half is
    // seen carrying both origins — including a hop from a key to itself.
    for (source, destination) in [
        (&generated, &imported),
        (&imported, &generated),
        (&generated, &generated),
        (&imported, &imported),
    ] {
        let source_origin = origin_of(&router, "re-encrypt", source).await;
        let destination_origin = origin_of(&router, "re-encrypt", destination).await;
        let sealed = ok(
            &router,
            "Encrypt",
            &json!({"KeyId": source, "Plaintext": b64(b"a plaintext to move")}),
        )
        .await;
        let ciphertext = text("re-encrypt", &sealed, "CiphertextBlob");
        let case = format!("a hop from a {source_origin} key to a {destination_origin} key");
        let answer = ok(
            &router,
            "ReEncrypt",
            &json!({"CiphertextBlob": ciphertext, "DestinationKeyId": destination}),
        )
        .await;
        assert_origin(&case, &answer, "SourceKeyOrigin", &source_origin);
        assert_origin(&case, &answer, "DestinationKeyOrigin", &destination_origin);
    }
}

/// Every MAC, signing and public-key answer reports the serving key's origin, over the
/// key specs each of those operations runs on.
#[tokio::test]
async fn mac_and_signature_answers_report_the_serving_key_s_origin() {
    let router = router();
    let message = b64(b"a message the rows carry");

    // Rows: one key per spec these operations serve — the HMAC specs
    // (`smithy_query(query="shape",shape="KeySpec")`) with the single MAC algorithm each
    // supports, and two signing specs with an algorithm each.
    let hmac_rows = [
        ("HMAC_256", "HMAC_SHA_256"),
        ("HMAC_384", "HMAC_SHA_384"),
        ("HMAC_512", "HMAC_SHA_512"),
    ];
    for (key_spec, algorithm) in hmac_rows {
        let key_id = text(
            "setup",
            &create_key(
                &router,
                &json!({"KeySpec": key_spec, "KeyUsage": "GENERATE_VERIFY_MAC"}),
            )
            .await,
            "KeyId",
        );
        let expected = origin_of(&router, key_spec, &key_id).await;
        let generated = ok(
            &router,
            "GenerateMac",
            &json!({"KeyId": &key_id, "Message": &message, "MacAlgorithm": algorithm}),
        )
        .await;
        assert_origin(
            &format!("GenerateMac on a {key_spec} key"),
            &generated,
            "KeyOrigin",
            &expected,
        );
        let verified = ok(
            &router,
            "VerifyMac",
            &json!({"KeyId": &key_id, "Message": &message, "MacAlgorithm": algorithm,
                    "Mac": text("setup", &generated, "Mac")}),
        )
        .await;
        assert_origin(
            &format!("VerifyMac on a {key_spec} key"),
            &verified,
            "KeyOrigin",
            &expected,
        );
    }

    let signing_rows = [
        ("ECC_NIST_P256", "ECDSA_SHA_256"),
        ("RSA_2048", "RSASSA_PSS_SHA_256"),
    ];
    for (key_spec, algorithm) in signing_rows {
        let key_id = text(
            "setup",
            &create_key(
                &router,
                &json!({"KeySpec": key_spec, "KeyUsage": "SIGN_VERIFY"}),
            )
            .await,
            "KeyId",
        );
        let expected = origin_of(&router, key_spec, &key_id).await;
        let signed = ok(
            &router,
            "Sign",
            &json!({"KeyId": &key_id, "Message": &message, "SigningAlgorithm": algorithm}),
        )
        .await;
        assert_origin(
            &format!("Sign on a {key_spec} key"),
            &signed,
            "KeyOrigin",
            &expected,
        );
        let verified = ok(
            &router,
            "Verify",
            &json!({"KeyId": &key_id, "Message": &message, "SigningAlgorithm": algorithm,
                    "Signature": text("setup", &signed, "Signature")}),
        )
        .await;
        assert_origin(
            &format!("Verify on a {key_spec} key"),
            &verified,
            "KeyOrigin",
            &expected,
        );
        let public = ok(&router, "GetPublicKey", &json!({"KeyId": &key_id})).await;
        assert_origin(
            &format!("GetPublicKey on a {key_spec} key"),
            &public,
            "KeyOrigin",
            &expected,
        );
    }
}

/// The model snapshot is untouched: it declares no origin member on any of these response
/// shapes, which is why each handler declares the member itself — and it still declares
/// `KeyOrigin` on `DeriveSharedSecretResponse`, which is where the wording and the
/// `OriginType` target come from.
///
/// This pins the REASON the members are written locally. If a refreshed snapshot ever
/// declares one of them, this test fails, and the local declaration should give way to the
/// modelled member rather than the two drifting apart.
#[test]
fn the_model_snapshot_declares_no_origin_member_on_these_responses() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("smithy-model/com-amazonaws-kms-trentservice.json");
    let model: Value = serde_json::from_str(
        &std::fs::read_to_string(&path).expect("the model snapshot is readable"),
    )
    .expect("the model snapshot is JSON");
    let shapes = &model["shapes"];

    // (the response shape, the member names it must not declare).
    let responses = [
        ("GenerateDataKeyResponse", &["KeyOrigin"][..]),
        ("GenerateDataKeyWithoutPlaintextResponse", &["KeyOrigin"][..]),
        (
            "GenerateDataKeyPairWithoutPlaintextResponse",
            &["KeyOrigin"][..],
        ),
        ("GenerateMacResponse", &["KeyOrigin"][..]),
        ("VerifyMacResponse", &["KeyOrigin"][..]),
        ("SignResponse", &["KeyOrigin"][..]),
        ("VerifyResponse", &["KeyOrigin"][..]),
        ("GetPublicKeyResponse", &["KeyOrigin"][..]),
        (
            "ReEncryptResponse",
            &["SourceKeyOrigin", "DestinationKeyOrigin"][..],
        ),
    ];
    for (shape, unmodelled) in responses {
        let members = shapes[format!("com.amazonaws.kms#{shape}")]["members"]
            .as_object()
            .unwrap_or_else(|| panic!("{shape} declares members"));
        for member in unmodelled {
            assert!(
                !members.contains_key(*member),
                "the snapshot must be as shipped: {shape} declares no {member}, got {:?}",
                members.keys().collect::<Vec<_>>()
            );
        }
    }

    // The shape that DOES declare the member, and the enum both would target.
    assert_eq!(
        shapes["com.amazonaws.kms#DeriveSharedSecretResponse"]["members"]["KeyOrigin"]["target"],
        json!("com.amazonaws.kms#OriginType"),
        "the published KeyOrigin member must still be declared as it was"
    );
    let mut origins: Vec<&str> = shapes["com.amazonaws.kms#OriginType"]["members"]
        .as_object()
        .expect("OriginType declares members")
        .keys()
        .map(String::as_str)
        .collect();
    origins.sort_unstable();
    let mut published = ORIGIN_TYPE_VALUES.to_vec();
    published.sort_unstable();
    assert_eq!(
        origins, published,
        "OriginType must keep exactly its published values, got {origins:?}"
    );
}
