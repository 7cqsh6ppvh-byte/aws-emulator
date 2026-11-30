// SPDX-License-Identifier: CC0-1.0

//! The PUBLIC half of a generated Ed25519 key pair, end-to-end over the `ec2Query` wire.
//!
//! RULE: an Ed25519 key pair's public key is not a value carried beside the private one —
//! it is COMPUTED from the 32 secret bytes (RFC 8032 §5.1.5). So whatever container
//! `CreateKeyPair` hands the private half back in, the public key this service stores and
//! reports for that pair is the public key those very bytes determine, and the
//! fingerprint it publishes is that key's own: "for ED25519 key pairs, the key fingerprint
//! is the base64-encoded SHA-256 digest, which is the default for OpenSSH"
//! (`KeyPair$KeyFingerprint`).
//!
//! That is what a caller relies on: the private key it was handed signs for the public key
//! an instance was launched with. A public half that merely travelled beside the private
//! one would satisfy a container round-trip and still be the wrong key.
//!
//! Each row is a distinct input along what the rule generalises over — the private-key
//! FORMAT the secret bytes travel in, including the format a request names none for
//! ("Default: pem", `CreateKeyPairRequest$KeyFormat`) — and the derivation every row is
//! checked against is computed here by the curve crate, independently of the handler.

use smithy_server_runtime::MultiServiceRouter;

use ::base64::Engine as _;

use super::ec2_query::element;
use super::import_key_pair::expected_ed25519_fingerprint;
use super::key_pairs::putty_blob;
use super::wire::param;

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The modelled `KeyType` of an Edwards25519 key pair
/// (`smithy_query(query="shape",shape="KeyType")`).
const KEY_TYPE: &str = "ed25519";

/// The algorithm name an Ed25519 SSH public key carries inside itself (RFC 8709 §4).
const SSH_ED25519: &str = "ssh-ed25519";

/// How many bytes an Ed25519 private key is: the 32-octet seed of RFC 8032 §5.1.5.
const SEED_BYTES: usize = 32;

/// One row: the `KeyFormat` the request asks the private half in, or `None` for a request
/// that names none.
struct FormatCase {
    /// What this row is, named in every assertion.
    case: &'static str,
    /// The `KeyFormat` member value, or `None` to send none at all.
    key_format: Option<&'static str>,
    /// Whether the private half arrives as the PuTTY file rather than the PEM container.
    putty: bool,
}

/// The rows: the two formats a private half can be asked in, plus the one a request that
/// names no format gets — "Default: pem" (`CreateKeyPairRequest$KeyFormat`).
const FORMAT_CASES: &[FormatCase] = &[
    FormatCase {
        case: "no key format at all, which is the pem default",
        key_format: None,
        putty: false,
    },
    FormatCase {
        case: "the pem format named",
        key_format: Some("pem"),
        putty: false,
    },
    FormatCase {
        case: "the ppk format named",
        key_format: Some("ppk"),
        putty: true,
    },
];

/// The emulator the tests drive, as [`super::ec2_query::emulator`] builds it.
fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// The PUBLIC half of the Ed25519 key whose private half is `seed`, computed here by the
/// curve crate — the independent side of the rule, so nothing in this suite asks the code
/// under test what the public key of a seed is.
fn derived_public_key(seed: &[u8; SEED_BYTES]) -> [u8; SEED_BYTES] {
    ::ed25519_dalek::SigningKey::from_bytes(seed)
        .verifying_key()
        .to_bytes()
}

/// The 32 secret bytes `material` carries, read out of the container the row asked for.
///
/// The PEM container is the `OPENSSH PRIVATE KEY` block, read by the key-format crate; the
/// PuTTY file's `Private-Lines` block carries the scalar as one SSH `mpint`, which is a
/// 32-bit big-endian length and a two's-complement big-endian integer (RFC 4251 §5), so
/// its value is right-aligned into the seed.
fn seed_of(case: &str, material: &str, putty: bool) -> [u8; SEED_BYTES] {
    if !putty {
        let private = ::ssh_key::PrivateKey::from_openssh(material).unwrap_or_else(|error| {
            panic!("case {case:?}: expected an OpenSSH private key, got {error}: {material}")
        });
        let keypair = private
            .key_data()
            .ed25519()
            .unwrap_or_else(|| panic!("case {case:?}: expected an Ed25519 private key"));
        return keypair.private.to_bytes();
    }

    let blob = putty_blob(case, material, "Private");
    assert!(
        blob.len() > 4,
        "case {case:?}: expected a length-prefixed private blob, got {blob:?}"
    );
    let length = u32::from_be_bytes([blob[0], blob[1], blob[2], blob[3]]) as usize;
    assert_eq!(
        blob.len(),
        4 + length,
        "case {case:?}: expected the blob to carry its declared {length} bytes, got {}",
        blob.len()
    );
    let value = &blob[4..];
    let trimmed = &value[value.iter().position(|byte| *byte != 0).unwrap_or(value.len())..];
    assert!(
        trimmed.len() <= SEED_BYTES,
        "case {case:?}: expected at most {SEED_BYTES} significant bytes, got {trimmed:?}"
    );
    let mut seed = [0u8; SEED_BYTES];
    seed[SEED_BYTES - trimmed.len()..].copy_from_slice(trimmed);
    seed
}

/// One member of the single key pair a `DescribeKeyPairs` body reports.
fn described(case: &str, body: &str, name: &str) -> String {
    use super::wire::{child, child_text, document};

    let parsed = document(case, body);
    let record = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "keyPairId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no key pair (no <keyPairId>) in {body}"));
    child_text(record, name)
        .unwrap_or_else(|| panic!("case {case:?}: no <{name}> on the key pair in {body}"))
}

/// The one member of a create response, or a panic naming the case.
fn created(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// RULE: whatever container the private half travels in, the stored public key is the
/// public key the private bytes determine, reported under the pair's own name, and the
/// published fingerprint is the base64 SHA-256 digest of that key's blob.
#[tokio::test]
async fn the_stored_public_key_is_derived_from_the_private_bytes() {
    let router = emulator();
    let mut seeds: Vec<[u8; SEED_BYTES]> = Vec::new();

    for row in FORMAT_CASES {
        let case = row.case;
        let key_name = format!("derivation-{}", seeds.len());
        let mut params = vec![param("KeyName", &key_name), param("KeyType", KEY_TYPE)];
        if let Some(key_format) = row.key_format {
            params.push(param("KeyFormat", key_format));
        }
        let (status, body) =
            super::ec2_query::call(&router, REGION, "CreateKeyPair", &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateKeyPair, got {status} with {body}"
        );

        let material = created(case, &body, "keyMaterial");
        let fingerprint = created(case, &body, "keyFingerprint");
        let key_pair_id = created(case, &body, "keyPairId");

        // The secret bytes the caller was handed, and the public key THEY determine.
        let seed = seed_of(case, &material, row.putty);
        let derived = derived_public_key(&seed);
        let expected = ::ssh_key::PublicKey::new(
            ::ssh_key::public::KeyData::Ed25519(::ssh_key::public::Ed25519PublicKey(derived)),
            key_name.clone(),
        );

        let (read_status, read_body) = super::ec2_query::call(
            &router,
            REGION,
            "DescribeKeyPairs",
            &[
                param("KeyPairId.1", &key_pair_id),
                param("IncludePublicKey", "true"),
            ],
        )
        .await;
        assert_eq!(
            read_status, 200,
            "case {case:?}: expected HTTP 200 from DescribeKeyPairs, got {read_body}"
        );
        let reported = described(case, &read_body, "publicKey");
        let parsed = ::ssh_key::PublicKey::from_openssh(&reported).unwrap_or_else(|error| {
            panic!("case {case:?}: expected an OpenSSH public key, got {error}: {reported}")
        });

        assert_eq!(
            parsed.algorithm().as_str(),
            SSH_ED25519,
            "case {case:?}: expected an {SSH_ED25519} public key, got {reported:?}"
        );
        assert_eq!(
            parsed.key_data(),
            expected.key_data(),
            "case {case:?}: expected the public key the private bytes determine, got \
             {reported:?}"
        );
        assert_eq!(
            reported,
            expected
                .to_openssh()
                .expect("the derived key writes an OpenSSH line"),
            "case {case:?}: expected the derived key as the whole reported line"
        );

        // "For ED25519 key pairs, the key fingerprint is the base64-encoded SHA-256
        // digest" (`KeyPair$KeyFingerprint`) — of the DERIVED key's own blob, so the
        // published value is chained to the private bytes too.
        let blob = expected
            .to_bytes()
            .expect("the derived key encodes as an SSH public key blob");
        assert_eq!(
            fingerprint,
            expected_ed25519_fingerprint(&blob),
            "case {case:?}: expected the fingerprint of the derived public key, got \
             {fingerprint}"
        );
        assert_eq!(
            described(case, &read_body, "keyFingerprint"),
            fingerprint,
            "case {case:?}: a read must report the fingerprint the create answered"
        );

        // A key pair is a fresh key: no row repeats another row's secret bytes, and no
        // row's bytes are the all-zero seed a placeholder would be.
        assert_ne!(
            seed, [0u8; SEED_BYTES],
            "case {case:?}: expected real secret bytes"
        );
        assert!(
            !seeds.contains(&seed),
            "case {case:?}: expected a key of its own, got one this suite already saw"
        );
        seeds.push(seed);
    }

    assert_eq!(
        seeds.len(),
        FORMAT_CASES.len(),
        "expected one key pair per row, got {}",
        seeds.len()
    );
}

/// RULE, the other way round: the bytes reported as the public key are a point on the
/// curve — a key a client can verify a signature with — for a key pair asked for in any
/// format.
#[tokio::test]
async fn the_reported_public_key_is_a_point_on_the_curve() {
    let router = emulator();

    for (index, row) in FORMAT_CASES.iter().enumerate() {
        let case = row.case;
        let key_name = format!("on-curve-{index}");
        let mut params = vec![param("KeyName", &key_name), param("KeyType", KEY_TYPE)];
        if let Some(key_format) = row.key_format {
            params.push(param("KeyFormat", key_format));
        }
        let (status, body) =
            super::ec2_query::call(&router, REGION, "CreateKeyPair", &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateKeyPair, got {status} with {body}"
        );
        let key_pair_id = created(case, &body, "keyPairId");

        let (read_status, read_body) = super::ec2_query::call(
            &router,
            REGION,
            "DescribeKeyPairs",
            &[
                param("KeyPairId.1", &key_pair_id),
                param("IncludePublicKey", "true"),
            ],
        )
        .await;
        assert_eq!(
            read_status, 200,
            "case {case:?}: expected HTTP 200 from DescribeKeyPairs, got {read_body}"
        );
        let reported = described(case, &read_body, "publicKey");
        let body_base64 = reported
            .split_whitespace()
            .nth(1)
            .unwrap_or_else(|| panic!("case {case:?}: expected a key body in {reported:?}"));
        let blob = ::base64::engine::general_purpose::STANDARD
            .decode(body_base64)
            .unwrap_or_else(|error| {
                panic!("case {case:?}: the key body must be base64 ({error}): {reported}")
            });
        // The blob is `string "ssh-ed25519"` then `string <32 key bytes>` (RFC 8709 §4):
        // 4 + 11 + 4 + 32 bytes.
        assert_eq!(
            blob.len(),
            4 + SSH_ED25519.len() + 4 + SEED_BYTES,
            "case {case:?}: expected an ssh-ed25519 key blob, got {blob:?}"
        );
        let key_bytes: [u8; SEED_BYTES] = blob[blob.len() - SEED_BYTES..]
            .try_into()
            .expect("the last 32 bytes of the blob");
        let verifying = ::ed25519_dalek::VerifyingKey::from_bytes(&key_bytes);
        assert!(
            verifying.is_ok(),
            "case {case:?}: expected the reported bytes to encode a point on the curve, got \
             {verifying:?}"
        );
    }
}
