// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the `KeyMaterialId` a `DeleteImportedKeyMaterial` success
//! reports, driven over the wire through the shared [`super::harness`].
//!
//! The rule under test: the member "identifies the deleted key material"
//! (`smithy_query(query="operation",operation="DeleteImportedKeyMaterial")`), so it is
//! answered exactly when the call deleted material KMS identifies — a present value is
//! that material's own `KeyMaterialId`, the 64 lowercase hexadecimal characters
//! `BackingKeyIdResponseType` allows — and it is ABSENT from the answer when the call
//! deleted no identified material, rather than being answered as the empty string, which
//! identifies nothing and no request member accepts.
//!
//! The rows span what the rule generalises over: whether the key held material at all,
//! whether the request named the material by id or named none, whether the material was
//! the version the key encrypts under or one only waiting for a rotation, and whether
//! the key's material is of a kind KMS gives a `KeyMaterialId` at all — a symmetric
//! encryption key's material has one, an asymmetric key pair's does not.

use serde_json::{json, Value};

use service_com_amazonaws_kms_trentservice::state::random_bytes;

use super::harness::{
    b64, create_key, describe, is_lower_hex, ok, router, text, unb64, wrap,
};

/// How many bytes of key material a symmetric encryption KMS key takes.
const SYMMETRIC_MATERIAL_LEN: usize = 32;

/// How many characters a `KeyMaterialId` has: `BackingKeyIdType` is
/// `@length(64, 64) @pattern("^[a-f0-9]+$")`
/// (`smithy_query(query="shape",shape="BackingKeyIdType")`).
const KEY_MATERIAL_ID_LEN: usize = 64;

/// The wrapping a row imports under. One is enough here: which wrapping carried the
/// material is [`super::imported_key_material`]'s concern, not this rule's.
const WRAPPING_ALGORITHM: &str = "RSA_AES_KEY_WRAP_SHA_256";

/// Import `material` into the key `key_id`, through the parameters that key's own
/// `GetParametersForImport` answers.
async fn import(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    key_id: &str,
    material: &[u8],
    import_type: Option<&str>,
) {
    let parameters = ok(
        router,
        "GetParametersForImport",
        &json!({
            "KeyId": key_id,
            "WrappingAlgorithm": WRAPPING_ALGORITHM,
            "WrappingKeySpec": "RSA_2048",
        }),
    )
    .await;
    let wrapping_key = unb64(case, &parameters, "PublicKey");
    let import_token = text(case, &parameters, "ImportToken");
    let wrapped = wrap(case, &wrapping_key, WRAPPING_ALGORITHM, material);
    let mut request = json!({
        "KeyId": key_id,
        "ImportToken": import_token,
        "EncryptedKeyMaterial": b64(&wrapped),
        "ExpirationModel": "KEY_MATERIAL_DOES_NOT_EXPIRE",
    });
    if let Some(import_type) = import_type {
        request["ImportType"] = json!(import_type);
    }
    ok(router, "ImportKeyMaterial", &request).await;
}

/// Delete the imported key material of `key_id`, naming `key_material_id` when one is
/// given, and answer the whole success body.
async fn delete(
    router: &smithy_server_runtime::MultiServiceRouter,
    key_id: &str,
    key_material_id: Option<&str>,
) -> Value {
    let mut request = json!({"KeyId": key_id});
    if let Some(key_material_id) = key_material_id {
        request["KeyMaterialId"] = json!(key_material_id);
    }
    ok(router, "DeleteImportedKeyMaterial", &request).await
}

/// Assert the answer names the key by its ARN and reports exactly `expected` for the
/// `KeyMaterialId` member — `None` meaning the member is absent from the body.
fn assert_identifies(case: &str, answer: &Value, key_arn: &str, expected: Option<&str>) {
    assert_eq!(
        answer["KeyId"], json!(key_arn),
        "case {case}: the answer names the key by its ARN, got {answer}"
    );
    match expected {
        Some(expected) => {
            let reported = text(case, answer, "KeyMaterialId");
            assert_eq!(
                reported, expected,
                "case {case}: expected the deleted material's own identifier, got {answer}"
            );
            assert!(
                reported.len() == KEY_MATERIAL_ID_LEN && is_lower_hex(&reported),
                "case {case}: a KeyMaterialId is {KEY_MATERIAL_ID_LEN} lowercase hexadecimal \
                 characters, got {reported:?}"
            );
        }
        None => assert!(
            answer.get("KeyMaterialId").is_none(),
            "case {case}: a call that deleted no identified material must omit the member, \
             got {answer}"
        ),
    }
}

/// A key with no key material of its own, created for `key_spec` to be given material.
async fn external_key(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    key_spec: &str,
    key_usage: &str,
) -> (String, String) {
    let metadata = create_key(
        router,
        &json!({"Origin": "EXTERNAL", "KeySpec": key_spec, "KeyUsage": key_usage}),
    )
    .await;
    (
        text(case, &metadata, "KeyId"),
        text(case, &metadata, "Arn"),
    )
}

/// Rule: a delete that took identified key material away names it; one that took none
/// away names nothing at all.
#[tokio::test]
async fn a_delete_identifies_the_key_material_it_deleted_and_only_then() {
    let router = router();
    let case = "a symmetric key's imported material";
    let (key_id, key_arn) = external_key(&router, case, "SYMMETRIC_DEFAULT", "ENCRYPT_DECRYPT").await;

    // A key that has never been given material has none to delete, so the call is
    // served — "this operation makes the specified KMS key temporarily unusable", which
    // is the state the key is already in — and identifies nothing.
    let never = delete(&router, &key_id, None).await;
    assert_identifies("a key that was never given material", &never, &key_arn, None);

    // Material the key encrypts under IS identified, so deleting it names it.
    let material = random_bytes(SYMMETRIC_MATERIAL_LEN).expect("entropy");
    import(&router, case, &key_id, &material, None).await;
    let current = text(case, &describe(&router, &key_id).await, "CurrentKeyMaterialId");
    let deleted = delete(&router, &key_id, None).await;
    assert_identifies(case, &deleted, &key_arn, Some(&current));
    assert_eq!(
        text(case, &describe(&router, &key_id).await, "KeyState"),
        "PendingImport",
        "case {case}: the key is left waiting for key material again"
    );

    // And a SECOND delete finds nothing: the key already has no imported key material,
    // so the call is served and identifies nothing rather than naming the empty string.
    let again = delete(&router, &key_id, None).await;
    assert_identifies("a second delete", &again, &key_arn, None);

    // Naming the material explicitly is the same rule: the request may name the
    // version it deletes, and the answer names what it deleted.
    import(&router, case, &key_id, &material, None).await;
    let by_name = delete(&router, &key_id, Some(&current)).await;
    assert_identifies("a delete naming the material", &by_name, &key_arn, Some(&current));
}

/// Rule, continued: material that is only WAITING for a rotation is identified too, and
/// deleting it by name names it while leaving the material the key encrypts under.
#[tokio::test]
async fn a_delete_of_material_waiting_for_a_rotation_identifies_it() {
    let router = router();
    let case = "material waiting for a rotation";
    let (key_id, key_arn) = external_key(&router, case, "SYMMETRIC_DEFAULT", "ENCRYPT_DECRYPT").await;

    let current_material = random_bytes(SYMMETRIC_MATERIAL_LEN).expect("entropy");
    import(&router, case, &key_id, &current_material, None).await;
    let current = text(case, &describe(&router, &key_id).await, "CurrentKeyMaterialId");

    let waiting_material = random_bytes(SYMMETRIC_MATERIAL_LEN).expect("entropy");
    import(
        &router,
        case,
        &key_id,
        &waiting_material,
        Some("NEW_KEY_MATERIAL"),
    )
    .await;
    let waiting = text(
        case,
        &ok(
            &router,
            "ListKeyRotations",
            &json!({"KeyId": key_id, "IncludeKeyMaterial": "ALL_KEY_MATERIAL"}),
        )
        .await["Rotations"]
            .as_array()
            .and_then(|rotations| {
                rotations
                    .iter()
                    .find(|entry| entry["KeyMaterialState"].as_str() == Some("PENDING_ROTATION"))
                    .cloned()
            })
            .unwrap_or(Value::Null),
        "KeyMaterialId",
    );
    assert_ne!(
        waiting, current,
        "case {case}: the waiting material is a version of its own"
    );

    let deleted = delete(&router, &key_id, Some(&waiting)).await;
    assert_identifies(case, &deleted, &key_arn, Some(&waiting));
    let described = describe(&router, &key_id).await;
    assert_eq!(
        text(case, &described, "CurrentKeyMaterialId"),
        current,
        "case {case}: the material the key encrypts under is left alone, got {described}"
    );
}

/// Rule, continued: key material of a kind KMS reports no `KeyMaterialId` for is
/// deleted without being identified — the member is absent even though material was
/// deleted, because there is no identifier to answer.
#[tokio::test]
async fn a_delete_of_material_that_has_no_identifier_names_none() {
    let router = router();
    let case = "an asymmetric key's imported private key";
    let (key_id, key_arn) = external_key(&router, case, "ECC_NIST_P256", "SIGN_VERIFY").await;

    // The private key of a key pair of the key's own spec, generated by the library that
    // implements the curve rather than written out here.
    let pair = aws_lc_rs::signature::EcdsaKeyPair::generate(
        &aws_lc_rs::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
    )
    .expect("an EC key pair generates");
    let private_key = pair
        .to_pkcs8v1()
        .expect("the private key encodes")
        .as_ref()
        .to_vec();
    import(&router, case, &key_id, &private_key, None).await;
    let described = describe(&router, &key_id).await;
    assert!(
        described.get("CurrentKeyMaterialId").is_none(),
        "case {case}: KMS reports no KeyMaterialId for this kind of material, got {described}"
    );

    let deleted = delete(&router, &key_id, None).await;
    assert_identifies(case, &deleted, &key_arn, None);
    // The material really was deleted, which is what makes the absent member a report of
    // the identifier rather than a report of the deletion.
    assert_eq!(
        text(case, &describe(&router, &key_id).await, "KeyState"),
        "PendingImport",
        "case {case}: the key is left waiting for key material again"
    );
}
