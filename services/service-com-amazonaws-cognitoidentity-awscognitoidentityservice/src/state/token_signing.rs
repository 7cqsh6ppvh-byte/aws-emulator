// SPDX-License-Identifier: CC0-1.0

//! The keys this service SIGNS the OpenID Connect tokens it mints with, and the key set it
//! publishes for them.
//!
//! Amazon Cognito Identity vends an OpenID Connect token — `GetOpenIdToken` and
//! `GetOpenIdTokenForDeveloperIdentity` each answer one — and such a token is a SIGNED JWS:
//! its relying party is `sts:AssumeRoleWithWebIdentity`, and every consumer that verifies a
//! JWT reads `alg` and `kid` out of the header, finds that key in the issuer's published key
//! set and checks the signature over `base64url(header) '.' base64url(claims)` (RFC 7515
//! §5.2). A token whose header names the unsecured algorithm of RFC 7519 §6, or whose third
//! segment is empty, is one no issuer signed: a verifier rejects it, so the flow cannot be
//! completed against one.
//!
//! The issuer is the SERVICE ([`super::OIDC_TOKEN_ISSUER`]) rather than any one pool or
//! identity — every token this service mints names that one issuer — but the signing identity
//! behind it is per REGION: a token is minted for an identity of one identity pool, a pool
//! lives in the Region its `REGION:GUID` id names, and the `kid` of a vended token names the
//! Region whose key signed it. So this module holds one key pair per Region a token has been
//! minted in, each generated the first time that Region is asked for and standing for the
//! life of the process, and publishes the PUBLIC half of every one of them as the key set
//! ([`token_key_set`]) a verifier in this same process checks a token against.
//!
//! What a signing key IS — the key pair, the `kid` that names it, the public JWK a key set
//! publishes and the compact serialization a signed token travels in — is the workspace's one
//! JOSE signing seam ([`::service_common::jws_signing`]), beside the reading that verifies
//! such a token, so none of it is laid out here. What this module decides is only which
//! algorithm this issuer signs under, which media type its header names and that it holds one
//! key per Region.
//!
//! An in-process COMPUTATION over data: it opens no listener, spawns nothing, reads nothing
//! off the host and no private parameter leaves it.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use ::service_common::jws_signing::SigningKey;

/// The `alg` of every token this service signs, and of the JWK it publishes for the key that
/// signed it: RSASSA-PKCS1-v1_5 using SHA-512 (RFC 7518 §3.3), named by the seam that signs
/// under it. An Amazon Cognito Identity token is signed with an RSA key whose public half the
/// issuer publishes, and the JOSE header of a recorded token names that digest width, so it
/// is the one this issuer signs under.
pub const TOKEN_SIGNING_ALGORITHM: &str = ::service_common::jws_signing::RS512;

/// The `typ` the JOSE header of every token this service signs carries: this issuer names
/// its signed assertion by the media type of a JWS (RFC 7515 §4.1.9 reads `typ` as the media
/// type of the complete object), which is what the header of a recorded token names — not the
/// `JWT` an issuer whose token is read as a JWT names.
pub const TOKEN_HEADER_TYPE: &str = ::service_common::jws_signing::JWS_HEADER_TYPE;

/// The most REGIONS this service holds a signing key for at once.
///
/// Not an AWS quota: THIS emulator's own ceiling on a store that grows by one key pair per
/// Region a token has been minted in. The Region is the one the identity pool the token is for
/// lives in, which the pool's creator's credential scope named, so the store is bounded here
/// rather than by what a caller asks for. It is far above the Regions AWS publishes, so no
/// legitimate caller meets it; a mint that would need a key past it signs nothing and its
/// caller answers its own server error rather than handing out a token no key signed.
pub const MAX_TOKEN_SIGNING_REGIONS: usize = 64;

/// The signing keys this issuer holds, one per Region, keyed by that Region.
///
/// Generating a key pair is CPU-bound work measured in milliseconds, so it is done ONCE per
/// Region — never per request — and a Region whose key could not be generated holds none, in
/// which case no token of it is signed and none is issued.
static SIGNING_KEYS: OnceLock<Mutex<BTreeMap<String, SigningKey>>> = OnceLock::new();

/// The store above, locked. A lock poisoned by a panic elsewhere is read through rather than
/// propagated: the keys behind it are immutable once inserted, so what it holds is intact,
/// and a token is still signed by the key the issuer already published.
fn held_keys() -> MutexGuard<'static, BTreeMap<String, SigningKey>> {
    SIGNING_KEYS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// What the `kid` of every key signing for `region` starts with: the Region itself, which is
/// what a relying party reads a vended token's signing Region out of the header by.
#[must_use]
pub fn kid_prefix(region: &str) -> String {
    format!("{region}-")
}

/// The key this service signs the tokens of `region` with, generated on first use, or `None`
/// when no key could be generated at all and when this process already holds keys for
/// [`MAX_TOKEN_SIGNING_REGIONS`] Regions.
fn signing_key(region: &str) -> Option<SigningKey> {
    let mut held = held_keys();
    if let Some(key) = held.get(region) {
        return Some(key.clone());
    }
    if held.len() >= MAX_TOKEN_SIGNING_REGIONS {
        return None;
    }
    let key = SigningKey::generate(TOKEN_SIGNING_ALGORITHM)?.with_kid_prefix(&kid_prefix(region));
    held.insert(region.to_string(), key.clone());
    Some(key)
}

/// The JSON Web Key Set (RFC 7517 §5) this issuer publishes for the tokens it mints: the
/// PUBLIC half of every key it holds and nothing private, through the shared rendering of
/// that document ([`::service_common::jws_signing::key_set`]).
///
/// A verifier holding this document checks a token this service minted exactly as RFC 7515
/// §5.2 defines ([`::service_common::jwt::verify`]), which is what makes the signature on a
/// vended token worth anything — whichever Region's key signed it, each entry being found by
/// the `kid` the token's own header names.
#[must_use]
pub fn token_key_set() -> ::serde_json::Value {
    ::service_common::jws_signing::key_set(held_keys().values())
}

/// `claims` as a compact JWS signed with the key of `region`: the header names the algorithm,
/// the `kid` a verifier finds that key by in [`token_key_set`] — which names the Region — and
/// the media type this issuer names its assertions by ([`TOKEN_HEADER_TYPE`]).
///
/// `None` when nothing could be signed, so a token is either SIGNED or not issued — a third
/// segment that is not a signature is a token no issuer vended, and the caller answers its
/// own server error rather than handing one out.
#[must_use]
pub fn signed_token(region: &str, claims: &::serde_json::Value) -> Option<String> {
    signing_key(region)?.signed_compact_jws_typed(claims, TOKEN_HEADER_TYPE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a token this service mints is a signed JWS — three segments, a header naming a
    /// real signing algorithm and the key of the Region it was signed for, and a signature
    /// that verifies against the key set this issuer publishes.
    ///
    /// The rows differ along the two things the signature is computed over and named by: the
    /// claim set signed, and the Region whose key signs it.
    #[test]
    fn a_minted_token_verifies_against_the_published_key_set() {
        for (case, region, claims) in [
            (
                "the claims of a vend",
                "us-east-1",
                ::serde_json::json!({"sub": "us-east-1:id-1"}),
            ),
            ("an empty claim set", "us-east-1", ::serde_json::json!({})),
            (
                "another Region's key",
                "eu-west-3",
                ::serde_json::json!({"sub": "eu-west-3:id-1"}),
            ),
        ] {
            let token = signed_token(region, &claims)
                .unwrap_or_else(|| panic!("case {case:?}: nothing was signed"));
            let segments: Vec<&str> = token.split('.').collect();
            assert_eq!(
                segments.len(),
                3,
                "case {case:?}: a compact JWS has three segments, got {token:?}"
            );
            assert!(
                !segments[2].is_empty(),
                "case {case:?}: a signed JWS carries a signature, got {token:?}"
            );
            let read = ::service_common::jwt::read(&token)
                .unwrap_or_else(|defect| panic!("case {case:?}: it does not read: {defect}"));
            let kid = read.header.get("kid").and_then(::serde_json::Value::as_str);
            assert!(
                kid.is_some_and(|kid| kid.starts_with(&kid_prefix(region))),
                "case {case:?}: expected a kid naming {region}, got {:?}",
                read.header
            );
            let verified = ::service_common::jwt::verify(&token, &token_key_set())
                .unwrap_or_else(|defect| panic!("case {case:?}: it does not verify: {defect}"));
            assert_eq!(
                verified.algorithm, TOKEN_SIGNING_ALGORITHM,
                "case {case:?}: expected {TOKEN_SIGNING_ALGORITHM}, got {:?}",
                verified.algorithm
            );
            assert_eq!(
                verified.claims,
                *claims.as_object().expect("a claim set is a JSON object"),
                "case {case:?}: expected the claims as signed, got {:?}",
                verified.claims
            );
        }
    }

    /// RULE: the key set publishes the PUBLIC half alone — no private RSA parameter is in it
    /// — one entry per Region a token has been minted in, under the `kid` the tokens it
    /// signed name.
    #[test]
    fn the_published_key_set_carries_no_private_parameter() {
        let region = "ap-south-1";
        let token = signed_token(region, &::serde_json::json!({"sub": "probe"}))
            .expect("case \"the key set\": a token is signed");
        let published = token_key_set();
        let keys = published["keys"]
            .as_array()
            .unwrap_or_else(|| panic!("case \"the key set\": expected keys, got {published}"));
        assert!(
            !keys.is_empty(),
            "case \"the key set\": an issuer that signs publishes its key, got {published}"
        );
        for key in keys {
            for parameter in ["d", "p", "q", "dp", "dq", "qi", "oth"] {
                assert!(
                    key.get(parameter).is_none(),
                    "case {parameter:?}: a published entry carries no private parameter, got \
                     {published}"
                );
            }
        }
        let header = ::service_common::jwt::read(&token)
            .expect("case \"the key set\": the token reads as a compact JWS")
            .header;
        let named = header.get("kid").and_then(::serde_json::Value::as_str);
        assert!(
            keys.iter()
                .any(|key| key.get("kid").and_then(::serde_json::Value::as_str) == named),
            "case \"the key set\": expected the key the token names to be published, got \
             {published}"
        );
    }

    /// RULE: one Region's key signs that Region's tokens alone — two Regions are two keys,
    /// each named by its own Region, and asking for the same Region twice answers the key it
    /// already published rather than a fresh one (a relying party that fetched the key set
    /// keeps finding the key that signed the tokens it holds).
    #[test]
    fn each_region_signs_with_its_own_key_and_keeps_it() {
        let regions = ["us-west-2", "eu-central-1"];
        let mut named: Vec<String> = Vec::new();
        for region in regions {
            let first = signed_token(region, &::serde_json::json!({"sub": "probe"}))
                .unwrap_or_else(|| panic!("case {region:?}: nothing was signed"));
            let again = signed_token(region, &::serde_json::json!({"sub": "probe-2"}))
                .unwrap_or_else(|| panic!("case {region:?}: nothing was signed twice"));
            let kid_of = |token: &str| {
                ::service_common::jwt::read(token)
                    .unwrap_or_else(|defect| panic!("case {region:?}: it does not read: {defect}"))
                    .header
                    .get("kid")
                    .and_then(::serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            let (first, again) = (kid_of(&first), kid_of(&again));
            assert_eq!(
                first, again,
                "case {region:?}: a Region keeps the key it published, got {first:?} then \
                 {again:?}"
            );
            named.push(first);
        }
        assert_ne!(
            named[0], named[1],
            "case \"two Regions\": each Region names its own key, got {named:?}"
        );
    }
}
