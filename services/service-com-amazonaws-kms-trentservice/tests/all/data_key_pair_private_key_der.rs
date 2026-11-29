// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the DER form the private half of a data key pair comes back in,
//! driven over the wire through the shared [`super::harness`].
//!
//! The rule under test: "the private key is a DER-encoded PKCS8 PrivateKeyInfo, as
//! specified in RFC 5958"
//! (`smithy_query(query="doc",shape="GenerateDataKeyPair")`), and for an ELLIPTIC-CURVE
//! `KeyPairSpec` the SEC1 `ECPrivateKey` inside it carries BOTH of that structure's
//! optional fields — the named-curve `parameters` and the `publicKey` point — the curve
//! being the one the response's own `PublicKey` names and the point being that public
//! key's own. A spec whose private key has no SEC1 structure (RSA, Edwards25519, ML-KEM)
//! is untouched by the rule: its private key is the plain PKCS#8 of its own algorithm.
//!
//! The assertions are made over a TABLE whose rows are EVERY `DataKeyPairSpec` value, so
//! the rows differ in the curve (four NIST/SECG curves and SM2) and in the key-pair
//! family the rule does NOT reach (RSA at each modulus size, Edwards25519, each ML-KEM
//! parameter set) — crossed, for every curve, with the KMS key that seals the pair and
//! with how the request names it. Nothing here asserts the key's random bytes: what is
//! asserted is the structure around them, and that the two halves of one answer agree.

use pkcs8::PrivateKeyInfoRef;
use sec1::{EcParameters, EcPrivateKey};
use serde_json::{json, Value};
use service_com_amazonaws_kms_trentservice::ops::types::DATA_KEY_PAIR_SPEC_VALUES;
use spki::der::{asn1::ObjectIdentifier, Decode, Encode};
use spki::SubjectPublicKeyInfoRef;

use super::harness::{create_alias, create_key, ok, router, text, unb64};

/// The operation under test.
const OPERATION: &str = "GenerateDataKeyPair";

/// `id-ecPublicKey`, the algorithm an elliptic-curve `SubjectPublicKeyInfo` and the
/// PKCS#8 `PrivateKeyInfo` of the same pair name the key by (RFC 5480 §2.1.1), whose
/// `parameters` field carries the named curve. An SM2 key is named by the same
/// identifier, with the SM2 curve as its parameters.
const EC_PUBLIC_KEY_OID: &str = "1.2.840.10045.2.1";

/// Every `DataKeyPairSpec` whose private half is an elliptic-curve key, i.e. one whose
/// PKCS#8 `privateKey` is a SEC1 `ECPrivateKey`
/// (`smithy_query(query="shape",shape="DataKeyPairSpec")`: the `ECC_NIST_P*` curves,
/// `ECC_SECG_P256K1` and `SM2`; `ECC_NIST_EDWARDS25519` is an Edwards curve, whose
/// private key is a `CurvePrivateKey` octet string instead).
const CURVE_SPECS: &[&str] = &[
    "ECC_NIST_P256",
    "ECC_NIST_P384",
    "ECC_NIST_P521",
    "ECC_SECG_P256K1",
    "SM2",
];

/// A `GenerateDataKeyPair` request for `spec` against `identifier`.
fn request(spec: &str, identifier: &str) -> Value {
    json!({"KeyId": identifier, "KeyPairSpec": spec})
}

/// The curve the public key in the answer names, and the public point it carries: the
/// two values the private half has to agree with.
fn public_half(case: &str, answer: &Value) -> (ObjectIdentifier, Vec<u8>) {
    let spki_der = unb64(case, answer, "PublicKey");
    let spki = SubjectPublicKeyInfoRef::from_der(&spki_der)
        .unwrap_or_else(|error| panic!("case {case}: the PublicKey is an X.509 SPKI: {error}"));
    assert_eq!(
        spki.algorithm.oid.to_string(),
        EC_PUBLIC_KEY_OID,
        "case {case}: an elliptic-curve public key is named by {EC_PUBLIC_KEY_OID}, got {}",
        spki.algorithm.oid
    );
    let curve = spki
        .algorithm
        .parameters_oid()
        .unwrap_or_else(|error| panic!("case {case}: the SPKI names its curve: {error}"));
    let point = spki
        .subject_public_key
        .as_bytes()
        .unwrap_or_else(|| panic!("case {case}: the SPKI public key is whole bytes"))
        .to_vec();
    (curve, point)
}

/// The named curve a SEC1 `ECPrivateKey`'s optional `parameters` field carries, or
/// `None` when the field is absent.
fn named_curve(parameters: Option<EcParameters>) -> Option<ObjectIdentifier> {
    parameters.map(|EcParameters::NamedCurve(curve)| curve)
}

/// Assert the private half of `answer` is the PKCS#8 of an elliptic-curve key on the
/// curve its public half names, carrying that curve and that public point inside its
/// SEC1 structure.
fn assert_curve_private_key(case: &str, answer: &Value) {
    let (curve, point) = public_half(case, answer);
    let pkcs8 = unb64(case, answer, "PrivateKeyPlaintext");
    let info = PrivateKeyInfoRef::from_der(&pkcs8).unwrap_or_else(|error| {
        panic!("case {case}: the PrivateKeyPlaintext is a PKCS#8 PrivateKeyInfo: {error}")
    });
    assert_eq!(
        info.algorithm.oid.to_string(),
        EC_PUBLIC_KEY_OID,
        "case {case}: an elliptic-curve private key is named by {EC_PUBLIC_KEY_OID}, got {}",
        info.algorithm.oid
    );
    let named = info
        .algorithm
        .parameters_oid()
        .unwrap_or_else(|error| panic!("case {case}: the PKCS#8 names its curve: {error}"));
    assert_eq!(
        named, curve,
        "case {case}: the private key must be on the curve its public half names ({curve}), \
         got {named}"
    );

    let inner = EcPrivateKey::from_der(info.private_key.as_bytes()).unwrap_or_else(|error| {
        panic!("case {case}: the PKCS#8 privateKey is a SEC1 ECPrivateKey: {error}")
    });
    let carried = named_curve(inner.parameters);
    assert_eq!(
        carried,
        Some(curve),
        "case {case}: the SEC1 private key must carry its named curve ({curve}), got \
         {carried:?}"
    );
    let public_key = inner.public_key.map(<[u8]>::to_vec);
    assert_eq!(
        public_key,
        Some(point.clone()),
        "case {case}: the SEC1 private key must carry the answer's own public point, got \
         {public_key:?}"
    );

    // The structure is exactly those three fields: re-encoding the scalar with the curve
    // and the point gives back the very bytes the answer carried.
    let reencoded = EcPrivateKey {
        private_key: inner.private_key,
        parameters: Some(EcParameters::NamedCurve(curve)),
        public_key: Some(point.as_slice()),
    }
    .to_der()
    .unwrap_or_else(|error| panic!("case {case}: the SEC1 private key re-encodes: {error}"));
    assert_eq!(
        reencoded,
        info.private_key.as_bytes(),
        "case {case}: the SEC1 private key must carry exactly its scalar, its curve and \
         its public point"
    );
    assert!(
        !inner.private_key.is_empty(),
        "case {case}: the SEC1 private key must carry a private scalar"
    );
}

/// For every elliptic-curve `DataKeyPairSpec`, the private half carries its curve and
/// its public point; for every other spec the private half is the plain PKCS#8 of its
/// own algorithm, with no SEC1 structure inside it.
#[tokio::test]
async fn an_elliptic_curve_private_key_carries_its_curve_and_its_public_point() {
    let router = router();
    let metadata = create_key(&router, &json!({"Description": "private key DER"})).await;
    let key_id = text("setup", &metadata, "KeyId");

    for spec in DATA_KEY_PAIR_SPEC_VALUES {
        let answer = ok(&router, OPERATION, &request(spec, &key_id)).await;
        assert_eq!(
            answer["KeyPairSpec"],
            json!(spec),
            "case {spec}: the answer must report the spec that was asked for, got {answer}"
        );

        if CURVE_SPECS.contains(spec) {
            assert_curve_private_key(spec, &answer);
            continue;
        }

        // A spec the rule does not reach: the private key is still a PKCS#8
        // `PrivateKeyInfo`, of an algorithm that is not `id-ecPublicKey`, and nothing
        // was spliced into it.
        let pkcs8 = unb64(spec, &answer, "PrivateKeyPlaintext");
        let info = PrivateKeyInfoRef::from_der(&pkcs8).unwrap_or_else(|error| {
            panic!("case {spec}: the PrivateKeyPlaintext is a PKCS#8 PrivateKeyInfo: {error}")
        });
        assert_ne!(
            info.algorithm.oid.to_string(),
            EC_PUBLIC_KEY_OID,
            "case {spec}: this spec names no elliptic-curve key pair, yet its private key \
             carries the elliptic-curve algorithm identifier"
        );
        assert!(
            EcPrivateKey::from_der(info.private_key.as_bytes()).is_err(),
            "case {spec}: this spec's private key must carry no SEC1 ECPrivateKey"
        );
    }
}

/// The form is the private key's own, not one key's or one request's: it holds for every
/// sealing key and however the request names it.
#[tokio::test]
async fn the_private_key_form_is_the_same_whichever_key_seals_it() {
    let router = router();

    // Two keys and an alias on the first, so the rows differ in the key that seals the
    // pair and in the identifier that resolves to it.
    let first = create_key(&router, &json!({"Description": "first"})).await;
    let second = create_key(&router, &json!({"Description": "second"})).await;
    let first_id = text("setup", &first, "KeyId");
    let first_arn = text("setup", &first, "Arn");
    let second_id = text("setup", &second, "KeyId");
    let alias = "alias/data-key-pair-private-key-der";
    create_alias(&router, "setup", alias, &first_id).await;

    for (form, identifier) in [
        ("by key id", first_id.as_str()),
        ("by key ARN", first_arn.as_str()),
        ("by alias", alias),
        ("another key by key id", second_id.as_str()),
    ] {
        for spec in CURVE_SPECS {
            let case = format!("{spec} / {form}");
            let answer = ok(&router, OPERATION, &request(spec, identifier)).await;
            assert_curve_private_key(&case, &answer);
        }
    }
}
