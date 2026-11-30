// SPDX-License-Identifier: CC0-1.0

//! The ONE derivation of an OpenSSH Ed25519 key pair's PUBLIC half from its private seed.
//!
//! An Ed25519 public key is not a value a file carries beside the private one — it is
//! COMPUTED from the 32 secret bytes (RFC 8032 section 5.1.5) — so a key pair generated
//! here or read back from a seed has exactly one public half, whatever container the seed
//! travelled in. Every service of this workspace that hands out, records or re-reads
//! OpenSSH Ed25519 key material derives that half through this module, with the
//! cryptography library this workspace already generates key material with, so no two of
//! them can disagree about the public key of one seed.
//!
//! What is returned are the OpenSSH key-format crate's own types, so a caller writes the
//! same PEM private key, one-line public key and fingerprint it always did; only the curve
//! arithmetic lives here.

use ::aws_lc_rs::signature::KeyPair as _;

/// How many bytes an Ed25519 private key is: the 32-octet seed of RFC 8032 section
/// 5.1.5.
pub const SEED_BYTES: usize = 32;

/// How many bytes an Ed25519 public key is: the 32-octet encoding of RFC 8032 section
/// 5.1.2.
pub const PUBLIC_KEY_BYTES: usize = 32;

/// The PUBLIC half of the Ed25519 key pair whose private half is `seed`.
///
/// `None` only when the library refuses the seed, which is not a statement about the
/// scheme: every 32-byte string is a valid Ed25519 private key.
#[must_use]
pub fn public_key_bytes(seed: &[u8; SEED_BYTES]) -> Option<[u8; PUBLIC_KEY_BYTES]> {
    let pair = ::aws_lc_rs::signature::Ed25519KeyPair::from_seed_unchecked(seed).ok()?;
    pair.public_key().as_ref().try_into().ok()
}

/// The OpenSSH Ed25519 key pair whose private half is `seed`, its public half derived
/// from it by [`public_key_bytes`].
#[must_use]
pub fn keypair_from_seed(seed: &[u8; SEED_BYTES]) -> Option<::ssh_key::private::Ed25519Keypair> {
    Some(::ssh_key::private::Ed25519Keypair {
        private: ::ssh_key::private::Ed25519PrivateKey::from_bytes(seed),
        public: ::ssh_key::public::Ed25519PublicKey(public_key_bytes(seed)?),
    })
}

/// A FRESH OpenSSH Ed25519 key pair: 32 bytes drawn from the operating system's own
/// entropy, and the public half those bytes determine.
#[must_use]
pub fn generate_keypair() -> Option<::ssh_key::private::Ed25519Keypair> {
    let mut seed = [0u8; SEED_BYTES];
    ::getrandom::fill(&mut seed).ok()?;
    keypair_from_seed(&seed)
}

/// A fresh Ed25519 key as the OpenSSH PRIVATE KEY a caller is handed or a service keeps —
/// [`generate_keypair`] in the container the key formats carry a private key in.
#[must_use]
pub fn generate_private_key() -> Option<::ssh_key::PrivateKey> {
    Some(::ssh_key::PrivateKey::from(generate_keypair()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Ed25519 key-pair test vector of RFC 8032 section 7.1 ("TEST 1"), the
    /// standard's own: the secret key (the seed), and the public key those 32 bytes
    /// determine. It is what pins the derivation here to Ed25519 rather than to some
    /// other use of 32 secret bytes.
    const RFC_8032_SEED: [u8; SEED_BYTES] = [
        0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec,
        0x2c, 0xc4, 0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03,
        0x1c, 0xae, 0x7f, 0x60,
    ];
    /// That vector's public key.
    const RFC_8032_PUBLIC_KEY: [u8; PUBLIC_KEY_BYTES] = [
        0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64,
        0x07, 0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68,
        0xf7, 0x07, 0x51, 0x1a,
    ];

    /// The second Ed25519 key-pair vector of that same section ("TEST 2"), so the
    /// derivation is checked on more than one of the standard's rows.
    const RFC_8032_SECOND_SEED: [u8; SEED_BYTES] = [
        0x4c, 0xcd, 0x08, 0x9b, 0x28, 0xff, 0x96, 0xda, 0x9d, 0xb6, 0xc3, 0x46, 0xec, 0x11,
        0x4e, 0x0f, 0x5b, 0x8a, 0x31, 0x9f, 0x35, 0xab, 0xa6, 0x24, 0xda, 0x8c, 0xf6, 0xed,
        0x4f, 0xb8, 0xa6, 0xfb,
    ];
    /// That second vector's public key.
    const RFC_8032_SECOND_PUBLIC_KEY: [u8; PUBLIC_KEY_BYTES] = [
        0x3d, 0x40, 0x17, 0xc3, 0xe8, 0x43, 0x89, 0x5a, 0x92, 0xb7, 0x0a, 0xa7, 0x4d, 0x1b,
        0x7e, 0xbc, 0x9c, 0x98, 0x2c, 0xcf, 0x2e, 0xc4, 0x96, 0x8c, 0xc0, 0xcd, 0x55, 0xf1,
        0x2a, 0xf4, 0x66, 0x0c,
    ];

    /// The public half of a seed is the one RFC 8032 states for it, and the key pair
    /// built from that seed carries it beside the seed it was built from.
    #[test]
    fn derives_the_rfc_8032_public_keys() {
        for (case, seed, expected) in [
            ("RFC 8032 section 7.1 TEST 1", RFC_8032_SEED, RFC_8032_PUBLIC_KEY),
            (
                "RFC 8032 section 7.1 TEST 2",
                RFC_8032_SECOND_SEED,
                RFC_8032_SECOND_PUBLIC_KEY,
            ),
        ] {
            let derived = public_key_bytes(&seed).expect("the vector's seed is a key");
            assert_eq!(
                derived, expected,
                "case {case}: the public key the standard states, got {derived:?}"
            );
            let keypair = keypair_from_seed(&seed).expect("the vector's seed is a key");
            assert_eq!(
                keypair.public.0, expected,
                "case {case}: the key pair's public half, got {:?}",
                keypair.public.0
            );
            assert_eq!(
                keypair.private.to_bytes(),
                seed,
                "case {case}: the key pair keeps the seed it was built from"
            );
        }
    }

    /// Two generated key pairs are two keys, and each one's public half matches its own
    /// seed — so a generated pair is a key pair rather than a pair of unrelated halves.
    #[test]
    fn generates_distinct_key_pairs_whose_halves_match() {
        let first = generate_keypair().expect("a key pair generates");
        let second = generate_keypair().expect("a second key pair generates");
        assert_ne!(
            first.private.to_bytes(),
            second.private.to_bytes(),
            "two draws are two keys, got {:?} twice",
            first.private.to_bytes()
        );
        for (case, keypair) in [("the first", &first), ("the second", &second)] {
            let expected =
                public_key_bytes(&keypair.private.to_bytes()).expect("a generated seed is a key");
            assert_eq!(
                keypair.public.0, expected,
                "case {case}: the public half of its own seed, got {:?}",
                keypair.public.0
            );
        }
    }

    /// A generated key in the OpenSSH private-key container round-trips: what is read back
    /// is the same key pair, and its public key writes the one-line public key OpenSSH
    /// publishes for an Ed25519 key.
    #[test]
    fn a_generated_key_round_trips_through_the_openssh_container() {
        let key = generate_private_key().expect("an Ed25519 private key generates");
        let container = key
            .to_openssh(::ssh_key::LineEnding::LF)
            .expect("an Ed25519 key encodes as an OpenSSH private key");
        let read = ::ssh_key::PrivateKey::from_openssh(&*container)
            .expect("the container reads back as a private key");
        assert_eq!(
            read.key_data(),
            key.key_data(),
            "the container must carry the key it was written from"
        );
        let line = key
            .public_key()
            .to_openssh()
            .expect("the public half writes an OpenSSH line");
        assert!(
            line.starts_with("ssh-ed25519 "),
            "an Ed25519 public key names its own algorithm, got {line:?}"
        );
    }
}
