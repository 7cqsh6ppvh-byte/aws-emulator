// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests pinning WHAT a KMS key being `Disabled` withholds, driven over the
//! wire through the shared [`super::harness`].
//!
//! The rule under test: disabling a KMS key withholds its key material from the
//! operations that USE it — those are refused `DisabledException`, whose message names
//! the key by its ARN and the state it is in — and from nothing else, so every operation
//! that only REPORTS the key goes on answering, including `GetPublicKey`, which publishes
//! the public half an asymmetric key pair publishes anyway and uses the private half for
//! nothing.
//!
//! Four suites assert it over tables rather than one call, each spanning a dimension the
//! rule generalises over:
//!
//! 1. the `KeySpec` of the key pair — every family of asymmetric key material this
//!    service mints, with the one algorithm list its `KeyUsage` selects;
//! 2. the FORM of the identifier the request names the key by — key id, key ARN, alias
//!    name and alias ARN, which `GetPublicKey` accepts
//!    (`smithy_query(query="doc",shape="GetPublicKeyRequest",member="KeyId")`);
//! 3. the operations that USE the key material, each refused with the sentence that
//!    refusal carries, while the public half is published all the same;
//! 4. the other reporting operations of a key, which the disabled state leaves alone too.
//!
//! What a `GetPublicKey` answer CONTAINS for each spec is [`super::public_key`]'s rule,
//! and which key states refuse the report at all is [`super::public_key_key_state`]'s;
//! this suite is about what the DISABLED state does and does not withhold.

use serde_json::{json, Value};

use super::harness::{
    alias_arn, b64, call, create_alias, create_key, describe, ok, refused, router, text, unb64,
    REGION,
};

/// One row of the key-spec table: an asymmetric `KeySpec`, the `KeyUsage` the key is
/// created with, the one algorithm list that usage selects in the answer, and the
/// algorithms that list names — each list "appears in the response only when the KeyUsage
/// of the public key is" the matching one
/// (`smithy_query(query="operation",operation="GetPublicKey")`), so the three lists the
/// usage does not select are absent.
struct SpecCase {
    key_spec: &'static str,
    key_usage: &'static str,
    algorithms_member: &'static str,
    algorithms: &'static [&'static str],
}

/// Every algorithm list a `GetPublicKey` answer can carry
/// (`smithy_query(query="operation",operation="GetPublicKey")`), so a row can assert the
/// ones its usage does NOT select are absent.
const ALGORITHM_MEMBERS: &[&str] = &[
    "EncryptionAlgorithms",
    "SigningAlgorithms",
    "KeyAgreementAlgorithms",
    "EncapsulationAlgorithms",
];

/// Rows spanning the asymmetric key material a KMS key can hold, from the `KeySpec`
/// values this service mints (`smithy_query(query="shape",shape="KeySpec")`): the largest
/// RSA modulus, the largest NIST curve, the SECG curve, an SM2 pair under each of the two
/// usages it carries, and an ML-KEM encapsulation pair — none of them the pair the
/// recorded case named, which was an `ECC_NIST_P256` signing key. The ML-DSA specs are
/// left out because no key of theirs publishes a public half at all yet, whatever its key
/// state ([`super::public_key::ml_dsa_keys_have_no_published_public_key`]).
const SPEC_CASES: &[SpecCase] = &[
    SpecCase {
        key_spec: "RSA_4096",
        key_usage: "ENCRYPT_DECRYPT",
        algorithms_member: "EncryptionAlgorithms",
        algorithms: &["RSAES_OAEP_SHA_1", "RSAES_OAEP_SHA_256"],
    },
    SpecCase {
        key_spec: "ECC_NIST_P521",
        key_usage: "SIGN_VERIFY",
        algorithms_member: "SigningAlgorithms",
        algorithms: &["ECDSA_SHA_512"],
    },
    SpecCase {
        key_spec: "ECC_SECG_P256K1",
        key_usage: "SIGN_VERIFY",
        algorithms_member: "SigningAlgorithms",
        algorithms: &["ECDSA_SHA_256"],
    },
    SpecCase {
        key_spec: "SM2",
        key_usage: "ENCRYPT_DECRYPT",
        algorithms_member: "EncryptionAlgorithms",
        algorithms: &["SM2PKE"],
    },
    SpecCase {
        key_spec: "SM2",
        key_usage: "KEY_AGREEMENT",
        algorithms_member: "KeyAgreementAlgorithms",
        algorithms: &["ECDH"],
    },
    SpecCase {
        key_spec: "ML_KEM_512",
        key_usage: "ENCAPSULATE_DECAPSULATE",
        algorithms_member: "EncapsulationAlgorithms",
        algorithms: &[ML_KEM],
    },
];

/// The one key-encapsulation mechanism the model declares
/// (`smithy_query(query="shape",shape="EncapsulationAlgorithmSpec")`).
const ML_KEM: &str = "ML_KEM";

/// The public key `GetPublicKey` publishes for an identifier, requiring success.
async fn published(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> Value {
    let (status, answer) = call(router, REGION, "GetPublicKey", &json!({"KeyId": identifier})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the public half to be published, got {status} with {answer}"
    );
    answer
}

/// Disable the key an identifier names and assert the state a later reader sees is the
/// one the disable left: `KeyState` `Disabled`, `Enabled` false.
async fn disable(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    identifier: &str,
) {
    ok(router, "DisableKey", &json!({"KeyId": identifier})).await;
    assert_disabled(router, case, identifier).await;
}

/// Assert `DescribeKey` reports the key an identifier names as disabled.
async fn assert_disabled(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    identifier: &str,
) {
    let metadata = describe(router, identifier).await;
    assert_eq!(
        (
            metadata["KeyState"].clone(),
            metadata["Enabled"].clone()
        ),
        (json!("Disabled"), json!(false)),
        "case {case:?}: expected the key to read as disabled, got {metadata}"
    );
}

/// Rule: the public half an asymmetric KMS key publishes does not depend on whether the
/// key is enabled — for every family of asymmetric key material, the answer while the key
/// is disabled is the answer it gave while enabled, member for member.
#[tokio::test]
async fn every_asymmetric_key_spec_publishes_its_public_half_while_disabled() {
    let router = router();

    for row in SPEC_CASES {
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
            enabled["KeyId"],
            json!(key_arn),
            "case {case:?}: the answer names the key by its ARN, got {enabled}"
        );
        assert_eq!(
            enabled["KeySpec"],
            json!(row.key_spec),
            "case {case:?}: expected KeySpec {:?}, got {enabled}",
            row.key_spec
        );
        assert_eq!(
            enabled["KeyUsage"],
            json!(row.key_usage),
            "case {case:?}: expected KeyUsage {:?}, got {enabled}",
            row.key_usage
        );
        assert_eq!(
            enabled[row.algorithms_member],
            json!(row.algorithms),
            "case {case:?}: expected {} {:?}, got {enabled}",
            row.algorithms_member,
            row.algorithms
        );
        for member in ALGORITHM_MEMBERS
            .iter()
            .filter(|member| **member != row.algorithms_member)
        {
            assert_eq!(
                enabled[member], Value::Null,
                "case {case:?}: {member} is not the list this KeyUsage selects, so the answer \
                 must not carry it, got {enabled}"
            );
        }
        assert!(
            !unb64(&case, &enabled, "PublicKey").is_empty(),
            "case {case:?}: expected the published public key, got {enabled}"
        );

        disable(&router, &case, &key_id).await;
        let disabled = published(&router, &case, &key_arn).await;
        assert_eq!(
            disabled, enabled,
            "case {case:?}: a disabled key publishes the same public half, got {disabled}"
        );

        // Publishing it is only a report: the key state the next caller sees is the one
        // the disable left.
        assert_disabled(&router, &case, &key_id).await;
    }
}

/// Rule, over the identifier: which FORM the request names the disabled key by does not
/// change the answer — a key id, the key ARN, an alias of the key and that alias's ARN
/// all publish the one public half, the same one the key published while enabled.
#[tokio::test]
async fn a_disabled_key_publishes_its_public_half_under_every_identifier_form() {
    let router = router();

    let case = "identifier forms";
    let metadata = create_key(
        &router,
        &json!({"KeySpec": "ECC_NIST_P384", "KeyUsage": "SIGN_VERIFY"}),
    )
    .await;
    let key_id = text(case, &metadata, "KeyId");
    let key_arn = text(case, &metadata, "Arn");
    let alias = format!("alias/published-while-disabled-{key_id}");
    create_alias(&router, case, &alias, &key_id).await;

    let enabled = published(&router, case, &key_id).await;
    disable(&router, case, &key_id).await;

    for (form, identifier) in [
        ("key id", &key_id),
        ("key ARN", &key_arn),
        ("alias name", &alias),
        ("alias ARN", &alias_arn(REGION, &alias)),
    ] {
        let form_case = format!("{case}: {form} {identifier}");
        let answer = published(&router, &form_case, identifier).await;
        assert_eq!(
            answer, enabled,
            "case {form_case:?}: every identifier form of a disabled key publishes the same \
             public half, got {answer}"
        );
    }
}

/// Rule, the half the disabled state DOES withhold: an operation that performs
/// cryptography with the key is refused `DisabledException`, whose message names the key
/// by its ARN and the state it is in — and the same key, in the same state, publishes its
/// public half all the same.
#[tokio::test]
async fn a_disabled_key_refuses_the_use_of_its_material_naming_its_arn() {
    let router = router();

    // Each key is used once while it is still enabled, to produce the input the refused
    // row below needs, so that row is refused for the key state and for nothing else.
    let signing = create_key(
        &router,
        &json!({"KeySpec": "ECC_NIST_P521", "KeyUsage": "SIGN_VERIFY"}),
    )
    .await;
    let signing_key_id = text("signing", &signing, "KeyId");
    let signing_arn = text("signing", &signing, "Arn");
    let message = b64(b"a message to sign");
    let signature = text(
        "signing",
        &ok(
            &router,
            "Sign",
            &json!({"KeyId": signing_key_id, "Message": message,
                    "SigningAlgorithm": "ECDSA_SHA_512"}),
        )
        .await,
        "Signature",
    );

    let encrypting = create_key(
        &router,
        &json!({"KeySpec": "RSA_3072", "KeyUsage": "ENCRYPT_DECRYPT"}),
    )
    .await;
    let encrypting_key_id = text("encrypting", &encrypting, "KeyId");
    let encrypting_arn = text("encrypting", &encrypting, "Arn");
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

    let encapsulating = create_key(
        &router,
        &json!({"KeySpec": "ML_KEM_768", "KeyUsage": "ENCAPSULATE_DECAPSULATE"}),
    )
    .await;
    let encapsulating_key_id = text("encapsulating", &encapsulating, "KeyId");
    let encapsulating_arn = text("encapsulating", &encapsulating, "Arn");
    let encapsulated = text(
        "encapsulating",
        &ok(
            &router,
            "Encapsulate",
            &json!({"KeyId": encapsulating_key_id, "EncapsulationAlgorithm": ML_KEM}),
        )
        .await,
        "SharedSecretCiphertextBlob",
    );

    let agreeing = create_key(
        &router,
        &json!({"KeySpec": "SM2", "KeyUsage": "KEY_AGREEMENT"}),
    )
    .await;
    let agreeing_key_id = text("agreeing", &agreeing, "KeyId");
    let agreeing_arn = text("agreeing", &agreeing, "Arn");
    // A peer public key on the same curve, read from a second key of the same spec.
    let peer = create_key(
        &router,
        &json!({"KeySpec": "SM2", "KeyUsage": "KEY_AGREEMENT"}),
    )
    .await;
    let peer_public_key = text(
        "agreeing",
        &published(&router, "agreeing", &text("agreeing", &peer, "KeyId")).await,
        "PublicKey",
    );

    for (case, key_id) in [
        ("signing", &signing_key_id),
        ("encrypting", &encrypting_key_id),
        ("encapsulating", &encapsulating_key_id),
        ("agreeing", &agreeing_key_id),
    ] {
        disable(&router, case, key_id).await;
    }

    // Rows: an operation KMS performs WITH one of these keys, the key it names, and the
    // ARN the refusal of that key must carry. They span signing, verifying, encrypting,
    // decrypting, encapsulating, decapsulating and agreeing — the private half and the
    // public half as KMS itself uses them.
    let rows: Vec<(&str, &str, &str, Value)> = vec![
        (
            "Sign",
            &signing_key_id,
            &signing_arn,
            json!({"KeyId": signing_key_id, "Message": message,
                   "SigningAlgorithm": "ECDSA_SHA_512"}),
        ),
        (
            "Verify",
            &signing_key_id,
            &signing_arn,
            json!({"KeyId": signing_key_id, "Message": message, "Signature": signature,
                   "SigningAlgorithm": "ECDSA_SHA_512"}),
        ),
        (
            "Encrypt",
            &encrypting_key_id,
            &encrypting_arn,
            json!({"KeyId": encrypting_key_id, "Plaintext": b64(b"a plaintext"),
                   "EncryptionAlgorithm": "RSAES_OAEP_SHA_256"}),
        ),
        (
            "Decrypt",
            &encrypting_key_id,
            &encrypting_arn,
            json!({"CiphertextBlob": ciphertext, "KeyId": encrypting_key_id,
                   "EncryptionAlgorithm": "RSAES_OAEP_SHA_256"}),
        ),
        (
            "Encapsulate",
            &encapsulating_key_id,
            &encapsulating_arn,
            json!({"KeyId": encapsulating_key_id, "EncapsulationAlgorithm": ML_KEM}),
        ),
        (
            "Decapsulate",
            &encapsulating_key_id,
            &encapsulating_arn,
            json!({"KeyId": encapsulating_key_id, "SharedSecretCiphertextBlob": encapsulated,
                   "EncapsulationAlgorithm": ML_KEM}),
        ),
        (
            "DeriveSharedSecret",
            &agreeing_key_id,
            &agreeing_arn,
            json!({"KeyId": agreeing_key_id, "KeyAgreementAlgorithm": "ECDH",
                   "PublicKey": peer_public_key}),
        ),
    ];

    for (operation, key_id, key_arn, request) in rows {
        let (status, code, message) = refused(&router, REGION, operation, &request).await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (
                400,
                "DisabledException",
                format!("{key_arn} is disabled.").as_str()
            ),
            "case {operation:?} on a disabled key: expected the refusal to name the key and \
             its state, got {status} {code} {message:?}"
        );
        // The same key, in the same state, still publishes its public half.
        let answer = published(
            &router,
            &format!("the key {operation:?} was refused on"),
            key_id,
        )
        .await;
        assert!(
            answer["PublicKey"].is_string(),
            "case {operation:?} on a disabled key: expected the public half to still be \
             published, got {answer}"
        );
    }
}

/// Rule, one level up: the disabled state withholds the key MATERIAL, so every operation
/// that only REPORTS the key — its metadata, its policy, the names its policy is served
/// under, its tags, the grants on it, and the public half it publishes — answers exactly
/// as it did while the key was enabled, and leaves the key state where the disable left it.
#[tokio::test]
async fn a_disabled_key_goes_on_answering_the_operations_that_only_report_it() {
    let router = router();

    let case = "reporting operations";
    let metadata = create_key(
        &router,
        &json!({"KeySpec": "RSA_2048", "KeyUsage": "SIGN_VERIFY",
                "Tags": [{"TagKey": "owner", "TagValue": "platform"}]}),
    )
    .await;
    let key_id = text(case, &metadata, "KeyId");

    // Rows: an operation of this key that performs no cryptography with it, and the
    // request that reads it.
    let rows: Vec<(&str, Value)> = vec![
        ("DescribeKey", json!({"KeyId": key_id})),
        (
            "GetKeyPolicy",
            json!({"KeyId": key_id, "PolicyName": "default"}),
        ),
        ("ListKeyPolicies", json!({"KeyId": key_id})),
        ("ListResourceTags", json!({"KeyId": key_id})),
        ("ListGrants", json!({"KeyId": key_id})),
        ("GetPublicKey", json!({"KeyId": key_id})),
    ];

    let mut enabled_answers = Vec::new();
    for (operation, request) in &rows {
        let (status, answer) = call(&router, REGION, operation, request).await;
        assert_eq!(
            status, 200,
            "case {operation:?} on an enabled key: expected the report to be served, got \
             {status} with {answer}"
        );
        enabled_answers.push(answer);
    }

    disable(&router, case, &key_id).await;

    for ((operation, request), enabled) in rows.iter().zip(enabled_answers) {
        let (status, answer) = call(&router, REGION, operation, request).await;
        assert_eq!(
            status, 200,
            "case {operation:?} on a disabled key: expected the report to be served, got \
             {status} with {answer}"
        );
        if *operation != "DescribeKey" {
            // `DescribeKey` is the one row that REPORTS the key state, so its answer is
            // the one the disable is expected to have changed.
            assert_eq!(
                answer, enabled,
                "case {operation:?}: disabling the key must not change what it reports, got \
                 {answer}"
            );
        }
        assert_disabled(&router, &format!("{case}: after {operation}"), &key_id).await;
    }
}
