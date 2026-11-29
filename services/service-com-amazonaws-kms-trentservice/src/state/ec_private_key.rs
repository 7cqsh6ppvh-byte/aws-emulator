// SPDX-License-Identifier: CC0-1.0

//! The DER form an ELLIPTIC-CURVE private key of this service is encoded in.
//!
//! "The private key is a DER-encoded PKCS8 `PrivateKeyInfo`, as specified in RFC 5958"
//! (`smithy_query(query="doc",shape="GenerateDataKeyPair")`), whose `privateKey` carries
//! the SEC1 `ECPrivateKey` of RFC 5915. Two of that inner structure's fields are
//! OPTIONAL — the named-curve `parameters` and the `publicKey` point — and KMS answers
//! with BOTH present: the recorded `GenerateDataKeyPair` response for an elliptic-curve
//! `KeyPairSpec` carries a private key of that form, where the library this crate
//! generates pairs with omits the parameters (they are already in the PKCS#8 algorithm
//! identifier, so either form decodes to the same key).
//!
//! So the one generator every key pair of this service comes from
//! ([`super::generate_key_pair`]) finishes an elliptic-curve pair through
//! [`with_named_curve_parameters`], and the structures come from the maintained SEC1,
//! PKCS#8 and DER crates rather than from bytes laid out here.

/// The same PKCS#8 `PrivateKeyInfo` as `pkcs8`, with the named curve of its algorithm
/// identifier also carried in the SEC1 `ECPrivateKey` inside it.
///
/// The transformation is curve-agnostic: the curve is read from the algorithm identifier
/// the encoder already wrote, so every elliptic curve this service generates a pair on
/// passes through this one function and no curve is named here. A key whose inner
/// structure already carries the parameters is re-encoded to itself.
///
/// `None` means the bytes are not a PKCS#8 `PrivateKeyInfo` holding a SEC1
/// `ECPrivateKey` whose algorithm identifier names a curve — the caller then reports a
/// server error rather than a private key in a form it did not mean to answer with.
pub fn with_named_curve_parameters(pkcs8: &[u8]) -> Option<Vec<u8>> {
    use ::pkcs8::der::{asn1::OctetStringRef, Decode, Encode};
    use ::sec1::{EcParameters, EcPrivateKey};

    let info = ::pkcs8::PrivateKeyInfoRef::from_der(pkcs8).ok()?;
    let curve = info.algorithm.parameters_oid().ok()?;
    let inner = EcPrivateKey::from_der(info.private_key.as_bytes()).ok()?;
    let with_parameters = EcPrivateKey {
        parameters: Some(EcParameters::NamedCurve(curve)),
        ..inner
    }
    .to_der()
    .ok()?;
    ::pkcs8::PrivateKeyInfoRef {
        algorithm: info.algorithm,
        private_key: OctetStringRef::new(&with_parameters).ok()?,
        public_key: info.public_key,
    }
    .to_der()
    .ok()
}
