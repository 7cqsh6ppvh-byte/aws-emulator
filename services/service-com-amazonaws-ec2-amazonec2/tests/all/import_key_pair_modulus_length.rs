// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the MODULUS LENGTH an `ImportKeyPair` takes, driven over the wire the
//! service actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body
//! carries `Action=ImportKeyPair`, answered with XML (README.md / OPERATIONS.md "Wire
//! protocol").
//!
//! The rule under test: an `ssh-rsa` public key imports at ANY modulus length inside the bounds
//! the key requirements publish, not only at the three lengths they list — "supported lengths:
//! 1024, 2048, and 4096" (Amazon EC2 User Guide, "Create a key pair and import the public key
//! to Amazon EC2") being the FLOOR and the CEILING of what EC2 reads — and the pair it mints
//! reports `KeyType` `rsa` with "the MD5 public key fingerprint as specified in section 4 of
//! RFC4716" (`KeyPairInfo$KeyFingerprint`) of that key. A modulus outside those bounds is
//! material EC2 cannot read: `InvalidKey.Format`.
//!
//! The rows differ along the one thing that rule generalises over — the key's modulus length:
//! each published bound, lengths between them that no published list names, a length one byte
//! inside each bound and one byte outside it, and lengths far outside on both sides. Each
//! accepted row reads back through `DescribeKeyPairs` under the same id, type and fingerprint,
//! so the import is not merely answered but stored.
//!
//! The key material, the expected fingerprint and the call itself come from
//! [`super::import_key_pair`]'s builders, so a length here is the only thing that varies and
//! the expected fingerprint is still computed from the DER the User Guide's own verification
//! command prints rather than from the handler's encoder.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, error_code, error_message};
use super::import_key_pair::{expected_rsa_fingerprint, import_params, openssh_line, rsa_blob};
use super::wire::{child_text, document, is_long_id, param};

/// The Region every call here is signed for. A key pair carries no Region member, so the Region
/// only selects the ec2Query envelope.
const REGION: &str = "us-east-1";

/// How far one row's length sits from a bound it is just outside or just inside: one byte of
/// modulus, which is the smallest step [`rsa_blob`] builds a key in.
const ONE_BYTE_OF_MODULUS: usize = 8;

/// The floor of what an import reads, as the crate states it.
fn floor_bits() -> usize {
    ec2::state::MIN_IMPORTABLE_RSA_KEY_BITS
}

/// The ceiling of what an import reads, as the crate states it.
fn ceiling_bits() -> usize {
    ec2::state::MAX_IMPORTABLE_RSA_KEY_BITS
}

/// The lengths an import must TAKE, each with the case naming it: both published bounds, one
/// byte inside each of them, and the lengths between them that no published list names
/// (including the 1536- and 3072-bit keys `ssh-keygen -b` writes).
fn accepted_lengths() -> Vec<(String, usize)> {
    vec![
        ("the published floor".to_string(), floor_bits()),
        (
            "one byte inside the floor".to_string(),
            floor_bits() + ONE_BYTE_OF_MODULUS,
        ),
        ("a length no list names (1536)".to_string(), 1536),
        ("the length most tools default to (2048)".to_string(), 2048),
        ("a length no list names (3072)".to_string(), 3072),
        (
            "one byte inside the ceiling".to_string(),
            ceiling_bits() - ONE_BYTE_OF_MODULUS,
        ),
        ("the published ceiling".to_string(), ceiling_bits()),
    ]
}

/// The lengths an import must REFUSE: one byte outside each bound, and far outside both.
fn refused_lengths() -> Vec<(String, usize)> {
    vec![
        ("one byte below the floor".to_string(), floor_bits() - ONE_BYTE_OF_MODULUS),
        ("far below the floor".to_string(), 512),
        (
            "one byte above the ceiling".to_string(),
            ceiling_bits() + ONE_BYTE_OF_MODULUS,
        ),
        ("far above the ceiling".to_string(), 8192),
    ]
}

/// One `ImportKeyPair` of the key of `bits` bits seeded by `seed`, as the status and body it
/// answered.
async fn import_rsa(
    router: &MultiServiceRouter,
    key_name: &str,
    bits: usize,
    seed: u8,
) -> (u16, String) {
    let material = openssh_line("ssh-rsa", &rsa_blob(bits, seed), "owner@example.com");
    super::ec2_query::call(
        router,
        REGION,
        "ImportKeyPair",
        &import_params(key_name, &material, &[]),
    )
    .await
}

#[tokio::test]
async fn an_rsa_key_of_any_length_within_the_published_bounds_is_imported() {
    let (router, _engine) = super::ec2_query::emulator();

    for (index, (case, bits)) in accepted_lengths().into_iter().enumerate() {
        let seed = 11u8.wrapping_add(index as u8);
        let key_name = format!("imported-{bits}");
        let (status, body) = import_rsa(&router, &key_name, bits, seed).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected a {bits}-bit key to be imported, got {status} with body \
             {body}"
        );

        let expected_fingerprint = expected_rsa_fingerprint(bits, seed);
        let reported_fingerprint = element(&body, "keyFingerprint").unwrap_or_default();
        assert_eq!(
            reported_fingerprint, expected_fingerprint,
            "case {case:?}: expected the MD5 of the key's DER SubjectPublicKeyInfo, got \
             {reported_fingerprint:?}"
        );
        let key_pair_id = element(&body, "keyPairId").unwrap_or_default();
        assert!(
            is_long_id(ec2::state::KEY_PAIR_ID_PREFIX, &key_pair_id),
            "case {case:?}: expected a key-<17 hex> id, got {key_pair_id:?}"
        );

        // The pair is STORED, not merely answered: the read reports the same id, the same
        // fingerprint and the key type the material decides.
        let (status, described) = super::ec2_query::call(
            &router,
            REGION,
            "DescribeKeyPairs",
            &[param("KeyName.1", &key_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the imported pair to be described, got {status} with body \
             {described}"
        );
        let parsed = document(&case, &described);
        let pair = super::import_key_pair::described_pair(&case, &parsed);
        for (member, expected) in [
            ("keyPairId", key_pair_id.clone()),
            ("keyName", key_name.clone()),
            ("keyFingerprint", expected_fingerprint.clone()),
            ("keyType", ec2::state::KEY_TYPE_RSA.to_string()),
        ] {
            let actual = child_text(pair, member);
            assert_eq!(
                actual.as_deref(),
                Some(expected.as_str()),
                "case {case:?}: expected <{member}> to be {expected:?}, got {actual:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_rsa_key_outside_the_published_bounds_is_not_material_the_import_reads() {
    let (router, _engine) = super::ec2_query::emulator();

    for (index, (case, bits)) in refused_lengths().into_iter().enumerate() {
        let seed = 61u8.wrapping_add(index as u8);
        let key_name = format!("refused-{bits}");
        let (status, body) = import_rsa(&router, &key_name, bits, seed).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected a {bits}-bit key to be refused, got {status} with body \
             {body}"
        );
        assert_eq!(
            error_code(&body),
            ec2::state::INVALID_KEY_FORMAT,
            "case {case:?}: expected {code}, got {body}",
            code = ec2::state::INVALID_KEY_FORMAT
        );
        assert_eq!(
            error_message(&body),
            ec2::state::UNREADABLE_PUBLIC_KEY_MESSAGE,
            "case {case:?}: expected the sentence EC2 words unreadable material with, got \
             {actual:?}",
            actual = error_message(&body)
        );

        // A refused import stored nothing: the name resolves to no key pair.
        let (status, described) = super::ec2_query::call(
            &router,
            REGION,
            "DescribeKeyPairs",
            &[param("KeyName.1", &key_name)],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a refused import must store nothing, got {status} with body \
             {described}"
        );
    }
}
