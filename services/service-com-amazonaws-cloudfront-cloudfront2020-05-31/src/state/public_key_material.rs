// SPDX-License-Identifier: CC0-1.0

//! The KEY MATERIAL a public key carries, read by the crates that own its formats.
//!
//! `PublicKeyConfig$EncodedKey` is "the public key that you can use with signed URLs and
//! signed cookies, or with field-level encryption" — a PUBLIC key in the PEM envelope RFC 7468
//! gives an X.509 `SubjectPublicKeyInfo`, which is what `openssl … -pubout` writes. So the
//! material a caller submits is DECODED here, once, and what decides whether it is such a key
//! is the decode succeeding: the PEM envelope is split by the crate that owns that format and
//! the structure inside it by the one that owns `SubjectPublicKeyInfo` — no scan of the text,
//! and nothing that is not a public key gets through.
//!
//! The ALGORITHM of the key inside that envelope is not an admission condition: the model
//! states none, the documentation states none, and the recorded service admits a key of an
//! algorithm other than RSA ([`is_admitted_public_key_material`]). What is an admission
//! condition is the WIDTH of an RSA key, the one algorithm whose key width CloudFront
//! documents a requirement for ([`PUBLIC_KEY_RSA_MODULUS_BITS`]).
//!
//! The one reading, for both of the things this service does with the material: the create
//! that ADMITS it and the RSA uses that need the key itself — the signature verification
//! ([`rsa_public_key_bits`]) and the field-level encryption ([`rsa_public_key_spki_der`]) —
//! read the same bytes the same way, so a key the control plane stored is a key the edge can
//! verify a signed URL against.

/// The RSA public key `encoded_key` carries, as the PKCS#1 `RSAPublicKey` DER a verifier
/// takes, or `None` when the material is not an RSA public key at all.
///
/// The envelope is split by the crate that owns the PEM format and the structure inside it
/// decoded by the one that owns `SubjectPublicKeyInfo`, whose algorithm has to be RSA for the
/// verification that calls this: a `SubjectPublicKeyInfo` of another algorithm carries no RSA
/// key, and neither does any other structure — a PRIVATE key's `PrivateKeyInfo` included, which
/// is a different structure under a different label. The bits inside are then decoded as the RSA
/// public key they claim to be, so material whose envelope and header are right but whose key is
/// not a readable RSA key is no more an RSA public key than material with no envelope at all.
pub fn rsa_public_key_bits(encoded_key: &str) -> Option<Vec<u8>> {
    decoded_public_key(encoded_key)?.rsa_pkcs1_der
}

/// The same RSA public key as the X.509 `SubjectPublicKeyInfo` DER an ENCRYPTION takes — the
/// structure the PEM envelope carries as its own contents — or `None` when the material is not
/// an RSA public key at all.
///
/// The same single reading as [`rsa_public_key_bits`], handed over in the other encoding: the
/// field-level encryption of a request body encrypts under this key
/// (`crate::service::edge::field_level_encryption`), so the material a create ADMITTED is the
/// material an encryption uses.
pub fn rsa_public_key_spki_der(encoded_key: &str) -> Option<Vec<u8>> {
    let decoded = decoded_public_key(encoded_key)?;
    decoded.rsa_pkcs1_der.is_some().then_some(decoded.spki_der)
}

/// One decoded `EncodedKey`: the public key the PEM envelope carries, in the encodings this
/// crate's uses of a public key take.
struct DecodedPublicKey {
    /// The X.509 `SubjectPublicKeyInfo` DER the PEM envelope carried.
    spki_der: Vec<u8>,
    /// The PKCS#1 `RSAPublicKey` DER inside it, for the material whose algorithm IS RSA, and
    /// `None` for a key of any other algorithm.
    rsa_pkcs1_der: Option<Vec<u8>>,
    /// How many bits wide the RSA modulus inside it is — the key's SIZE — for the material
    /// whose algorithm IS RSA, and `None` for a key of any other algorithm.
    rsa_modulus_bits: Option<usize>,
}

/// `encoded_key` decoded, or `None` when it is not a PEM-enveloped `SubjectPublicKeyInfo`
/// public key at all.
///
/// An RSA `SubjectPublicKeyInfo` is decoded one step further, as the PKCS#1 key it claims to
/// carry: material naming `rsaEncryption` whose key the crate that owns PKCS#1 cannot read is
/// no public key. A `SubjectPublicKeyInfo` of any other algorithm is as far as the decode goes
/// — this crate holds no reader for every algorithm's key — so what is read of it is the
/// structure and that it carries a key at all.
fn decoded_public_key(encoded_key: &str) -> Option<DecodedPublicKey> {
    use ::x509_cert::der::Decode as _;

    let block = ::pem::parse(encoded_key).ok()?;
    let info = ::x509_cert::spki::SubjectPublicKeyInfoRef::from_der(block.contents()).ok()?;
    let bits = info.subject_public_key.raw_bytes();
    if bits.is_empty() {
        return None;
    }
    let mut decoded = DecodedPublicKey {
        spki_der: block.contents().to_vec(),
        rsa_pkcs1_der: None,
        rsa_modulus_bits: None,
    };
    if info.algorithm.oid == RSA_ENCRYPTION_OID {
        let key = ::pkcs1::RsaPublicKey::from_der(bits).ok()?;
        decoded.rsa_pkcs1_der = Some(bits.to_vec());
        decoded.rsa_modulus_bits = Some(magnitude_bits(key.modulus.as_bytes()));
    }
    Some(decoded)
}

/// How many bits wide the unsigned integer `magnitude` is: the position of its highest set bit,
/// so the width is the key's own rather than the length the encoding happens to take.
///
/// The bytes are the canonical magnitude the DER integer the modulus arrived in hands over — no
/// leading zero octet, so the first octet is the one carrying the top bit.
fn magnitude_bits(magnitude: &[u8]) -> usize {
    let Some((highest, below)) = magnitude.split_first() else {
        return 0;
    };
    8 * below.len() + 8 - usize::try_from(highest.leading_zeros()).unwrap_or_default()
}

/// How many bits wide the RSA key `encoded_key` carries is, or `None` when the material is not
/// an RSA public key at all.
///
/// The width is the modulus's own ([`magnitude_bits`]), taken from the same single decode every
/// other reading of the material takes, so the SIZE this service judges RSA material by is the
/// size of the key a verifier would use.
pub fn rsa_public_key_modulus_bits(encoded_key: &str) -> Option<usize> {
    decoded_public_key(encoded_key)?.rsa_modulus_bits
}

/// The one width of RSA key CloudFront takes as `EncodedKey`.
///
/// `EncodedKey` is "the public key that you can use with signed URLs and signed cookies, or with
/// field-level encryption", and the CloudFront Developer Guide states one requirement for a
/// signer's key pair ("Create key pairs for your signers"): it is an RSA key pair "in
/// base64-encoded PEM format" and "it must be a 2048-bit key pair". The member carries no
/// `@length` and no `@pattern` in the model, so the requirement is not refused before a handler
/// runs and the upload path checks it itself, with the one refusal CloudFront states for
/// material it cannot take ([`invalid_encoded_key`]).
pub const PUBLIC_KEY_RSA_MODULUS_BITS: usize = 2048;

/// Whether `encoded_key` is material CloudFront admits as a public key: a public key in the
/// PEM `SubjectPublicKeyInfo` envelope `EncodedKey` carries one in, whose RSA key — if that is
/// the algorithm it names — is of the width a signer's key pair has
/// ([`PUBLIC_KEY_RSA_MODULUS_BITS`]).
///
/// The decode is what answers the first half ([`decoded_public_key`]): material that does not
/// decode as such a public key — a private key's PEM, a certificate, base64 that is not a key,
/// an envelope around nothing, or text that is no PEM at all — is not one. The WIDTH it measures
/// answers the second, for the one algorithm CloudFront documents a key size for: an RSA key
/// narrower or wider than a signer's key pair is a key no signed URL of this account could be
/// verified against, so it is no more admissible than material that is no key at all — which is
/// why CloudFront refuses the empty, the unreadable and the out-of-limits material with one
/// sentence.
///
/// The ALGORITHM is NOT read: a key of another algorithm is a key the model, the documentation
/// and the recorded service all take, so it is admitted on the same decode as an RSA one. Which
/// of this service's own uses can USE such a key is a separate question, answered by the readers
/// above returning `None` for it.
pub fn is_admitted_public_key_material(encoded_key: &str) -> bool {
    let Some(decoded) = decoded_public_key(encoded_key) else {
        return false;
    };
    decoded
        .rsa_modulus_bits
        .is_none_or(|bits| bits == PUBLIC_KEY_RSA_MODULUS_BITS)
}

/// The algorithm an RSA key's `SubjectPublicKeyInfo` names: `rsaEncryption`
/// (`1.2.840.113549.1.1.1`, PKCS#1), the one algorithm whose key this crate reads further than
/// the envelope.
const RSA_ENCRYPTION_OID: ::x509_cert::der::asn1::ObjectIdentifier =
    ::x509_cert::der::asn1::ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");

/// The modelled `InvalidArgument` (HTTP 400) for `EncodedKey` material that is not a public key
/// CloudFront takes.
///
/// FIXED service text ([`INVALID_ENCODED_KEY_MESSAGE`]): what the refusal states is the RULE
/// the member broke, so none of the material a caller submitted belongs in it — which matters
/// most here, the material of a rejected upload being whatever the caller pasted.
pub fn invalid_encoded_key() -> crate::ops::types::InvalidArgument {
    crate::ops::types::InvalidArgument {
        message: Some(INVALID_ENCODED_KEY_MESSAGE.to_string()),
    }
}

/// The sentence CloudFront refuses `EncodedKey` material it cannot take with, on the wire: it
/// states the condition of the member — material that is empty, that is not a readable public
/// key, or that is of a size outside the limits — and carries nothing of the request.
pub const INVALID_ENCODED_KEY_MESSAGE: &str =
    "Your request contains empty/invalid/out of limits RSA Encoded Key";
