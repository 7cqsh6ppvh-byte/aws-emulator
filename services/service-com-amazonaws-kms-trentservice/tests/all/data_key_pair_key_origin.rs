// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the origin `GenerateDataKeyPair` reports, driven over the wire
//! through the shared [`super::harness`].
//!
//! The rule under test: a successful `GenerateDataKeyPair` reports where the key material
//! that sealed the private key comes from — the `OriginType` of the KMS key the `KeyId`
//! resolved to — and it is the SAME value `DescribeKey` reports as
//! `KeyMetadata.Origin` for that key, because both are projections of one stored key
//! record. A key KMS generated the material for therefore reports `AWS_KMS`, the
//! documented default ("The default is AWS_KMS, which means that KMS creates the key
//! material", `smithy_query(query="doc",shape="CreateKeyRequest",member="Origin")`),
//! while a key whose material was IMPORTED reports `EXTERNAL`.
//!
//! The assertions are made over a TABLE whose rows differ in where the sealing key's
//! material comes from (KMS-generated, imported), in the requested `KeyPairSpec`, in how
//! the request names the key (key id, key ARN, alias), and in the encryption context the
//! private key is sealed under — the member belongs to the response, not to one request
//! shape.
//!
//! One more test here is about the MODEL rather than the wire: the snapshot in
//! `smithy-model/` is kept exactly as shipped and does NOT declare this member for
//! `GenerateDataKeyPair` (it declares it on `DeriveSharedSecretResponse` only), which is
//! why `src/ops/generate_data_key_pair.rs` declares the member schema itself; the last
//! test pins that, so a refreshed snapshot that adds the member is noticed instead of
//! being shadowed.

use serde_json::{json, Value};
use service_com_amazonaws_kms_trentservice::state::random_bytes;
use smithy_server_runtime::MultiServiceRouter;

use super::harness::{
    b64, create_alias, create_key, describe, ok, router, text, unb64, wrap,
};

/// The operation under test.
const OPERATION: &str = "GenerateDataKeyPair";

/// Every `OriginType` the model declares (`smithy_query(query="shape",shape="OriginType")`),
/// which is the set a reported origin must come from.
const ORIGIN_TYPE_VALUES: &[&str] = &["AWS_KMS", "EXTERNAL", "AWS_CLOUDHSM", "EXTERNAL_KEY_STORE"];

/// How many bytes of key material a symmetric encryption KMS key takes, which is what an
/// import of such a key has to carry.
const SYMMETRIC_MATERIAL_LEN: usize = 32;

/// The `KeyPairSpec`s the rows ask for: an elliptic curve, an Edwards curve, an RSA
/// modulus and a key-encapsulation parameter set, so the reported origin is the sealing
/// KEY's and has nothing to do with the pair that was generated
/// (`smithy_query(query="shape",shape="DataKeyPairSpec")`).
const SPECS: &[&str] = &["ECC_NIST_P256", "ECC_NIST_EDWARDS25519", "RSA_2048", "ML_KEM_512"];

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

/// Every successful `GenerateDataKeyPair` reports the sealing key's origin, and it is
/// exactly the origin `DescribeKey` reports for that key — `AWS_KMS` for a key KMS made
/// the material for, `EXTERNAL` for one whose material was imported.
#[tokio::test]
async fn the_answer_reports_the_origin_describe_key_reports_for_the_sealing_key() {
    let router = router();

    // Rows: how the sealing key came by its material, and the origin that follows from
    // it. The expected value is read from `DescribeKey` rather than written here, so the
    // two projections of the one key record are compared against each other.
    let generated = text(
        "setup",
        &create_key(&router, &json!({"Description": "kms generated"})).await,
        "KeyId",
    );
    let explicit = text(
        "setup",
        &create_key(&router, &json!({"Origin": "AWS_KMS", "Description": "explicit"})).await,
        "KeyId",
    );
    let imported = key_with_imported_material(&router, "setup").await;
    let keys = [
        ("a key KMS generated the material for", &generated, "AWS_KMS"),
        ("a key created with an explicit AWS_KMS origin", &explicit, "AWS_KMS"),
        ("a key whose material was imported", &imported, "EXTERNAL"),
    ];

    for (key_case, key_id, expected) in keys {
        let metadata = describe(&router, key_id).await;
        let key_arn = text(key_case, &metadata, "Arn");
        let reported_by_describe = text(key_case, &metadata, "Origin");
        assert_eq!(
            reported_by_describe, expected,
            "case {key_case}: DescribeKey must report {expected}, got {reported_by_describe}"
        );
        let alias = format!("alias/data-key-pair-origin-{}", key_id);
        create_alias(&router, key_case, &alias, key_id).await;

        for spec in SPECS {
            for (form, identifier) in [
                ("by key id", key_id.as_str()),
                ("by key ARN", key_arn.as_str()),
                ("by alias", alias.as_str()),
            ] {
                for (context_case, context) in [
                    ("no encryption context", None),
                    (
                        "an encryption context",
                        Some(json!({"purpose": "origin", "kms": "probe"})),
                    ),
                ] {
                    let case = format!("{key_case} / {spec} / {form} / {context_case}");
                    let mut request = json!({"KeyId": identifier, "KeyPairSpec": spec});
                    if let Some(context) = context {
                        request["EncryptionContext"] = context;
                    }
                    let answer = ok(&router, OPERATION, &request).await;

                    let reported = answer["KeyOrigin"].as_str().unwrap_or_else(|| {
                        panic!("case {case}: expected a KeyOrigin member in {answer}")
                    });
                    assert_eq!(
                        reported, reported_by_describe,
                        "case {case}: the answer must report the origin DescribeKey reports \
                         ({reported_by_describe}), got {reported}"
                    );
                    assert!(
                        ORIGIN_TYPE_VALUES.contains(&reported),
                        "case {case}: the reported origin must be a modelled OriginType, got \
                         {reported}"
                    );
                    assert_eq!(
                        answer["KeyId"],
                        json!(key_arn),
                        "case {case}: the answer must name the sealing key by its ARN, got \
                         {answer}"
                    );
                }
            }
        }
    }
}

/// The model snapshot is untouched: it does NOT declare
/// `GenerateDataKeyPairResponse$KeyOrigin`, which is why
/// `src/ops/generate_data_key_pair.rs` declares that member itself — and it still
/// declares the member on `DeriveSharedSecretResponse`, which is where the wording and
/// the `OriginType` target come from.
///
/// This pins the REASON the member is written locally. If a refreshed snapshot ever
/// declares it on `GenerateDataKeyPairResponse`, this test fails, and the local
/// declaration should give way to the modelled member rather than the two drifting
/// apart.
#[test]
fn the_model_snapshot_does_not_declare_the_data_key_pair_key_origin_member() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("smithy-model/com-amazonaws-kms-trentservice.json");
    let model: Value = serde_json::from_str(
        &std::fs::read_to_string(&path).expect("the model snapshot is readable"),
    )
    .expect("the model snapshot is JSON");
    let shapes = &model["shapes"];

    // `GenerateDataKeyPairResponse` carries exactly its seven published members.
    let members = shapes["com.amazonaws.kms#GenerateDataKeyPairResponse"]["members"]
        .as_object()
        .expect("GenerateDataKeyPairResponse declares members");
    let mut declared: Vec<&str> = members.keys().map(String::as_str).collect();
    declared.sort_unstable();
    assert_eq!(
        declared,
        vec![
            "CiphertextForRecipient",
            "KeyId",
            "KeyMaterialId",
            "KeyPairSpec",
            "PrivateKeyCiphertextBlob",
            "PrivateKeyPlaintext",
            "PublicKey",
        ],
        "the snapshot must be as shipped: GenerateDataKeyPairResponse declares its seven \
         published members and no KeyOrigin, got {declared:?}"
    );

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
