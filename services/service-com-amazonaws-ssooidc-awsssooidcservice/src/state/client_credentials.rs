// SPDX-License-Identifier: CC0-1.0

//! The FORM of the credential pair a client registration is issued, and the key the
//! secret of such a pair is authenticated under.
//!
//! IAM Identity Center OIDC vends the two members of a registration's credential in two
//! DIFFERENT forms, and the registration pair this service's own model carries in its
//! `CreateToken` examples is what states them
//! (`smithy_query(query="operation",operation="CreateToken")`, `smithy.api#examples`,
//! whose `clientId`/`clientSecret` are a `RegisterClient`-issued pair):
//!
//! * the `clientId` begins with [`CLIENT_ID_PREFIX`] and its body carries the Region the
//!   registration was made in, base64url-encoded behind a few random bytes — so a tool
//!   reading a persisted registration recognises an Identity Center client id, and a
//!   registration replayed against another Region's endpoint is detectable
//!   ([`client_id_names_region`]);
//! * the `clientSecret` is a long base64url secret whose tail is the base64url of its
//!   compact-JWS protected header (RFC 7515 §4), naming the key the secret was
//!   authenticated under and the MAC algorithm that authenticated it
//!   ([`client_secret_protected_header`]).
//!
//! So neither member has the other's shape, and neither has the shape of the generic
//! opaque value this service draws its device codes and its tokens as
//! ([`super::mint_opaque_value`]). Each minter lives here beside the READER of the form
//! it mints, so what is minted and what the form is said to be cannot drift apart.
//!
//! An in-process computation over random bytes and the Region the request was addressed
//! to: it opens no listener, reaches no network and reads nothing off the host.

use std::time::SystemTime;

use ::service_common::jwt::{decode_base64url, encode_base64url};

use super::{epoch_seconds, random_bytes};

/// The character every client id IAM Identity Center OIDC issues begins with, and the one
/// part of the value a reader can recognise without decoding anything.
pub const CLIENT_ID_PREFIX: &str = "_";

/// How many random bytes a client id's body carries AHEAD of the Region tag, as the
/// recorded form lays the body out: the body decodes to these bytes followed by the
/// Region's own.
const CLIENT_ID_LEADING_BYTES: usize = 4;

/// How many random bytes the id carries BEHIND the Region-tagged body, encoded as a
/// segment of its own: the part of the value that identifies the registration.
const CLIENT_ID_TRAILING_BYTES: usize = 11;

/// The `alg` the protected header of a client secret names, and the MAC the secret's
/// authenticator is computed under: HMAC with SHA-384 (RFC 7518 §3.2), the algorithm the
/// recorded header of a registration secret carries.
pub const CLIENT_SECRET_ALGORITHM: &str = "HS384";

/// What the `kid` of a client-secret key begins with, the epoch second the key was created
/// following it: the form the recorded header names its key by.
const CLIENT_SECRET_KEY_ID_PREFIX: &str = "key-";

/// How wide a client-secret key is: the digest width its MAC is computed with, so the key
/// is as wide as the authenticator it produces.
const CLIENT_SECRET_KEY_BYTES: usize = ::ring::digest::SHA384_OUTPUT_LEN;

/// How many bytes of nonce travel inside a secret, ahead of its authenticator: what makes
/// the value unguessable to anybody who does not hold the key, and what the authenticator
/// is recomputable over.
const CLIENT_SECRET_NONCE_BYTES: usize = 16;

/// How many bytes the authenticator inside a secret is: the MAC's full digest width,
/// carried whole rather than truncated.
const CLIENT_SECRET_AUTHENTICATOR_BYTES: usize = ::ring::digest::SHA384_OUTPUT_LEN;

/// A fresh client id for a registration made in `region`.
///
/// [`CLIENT_ID_PREFIX`], then the base64url of [`CLIENT_ID_LEADING_BYTES`] random bytes
/// followed by the Region's own bytes, then the base64url of the rest of the random body.
/// The Region travels INSIDE the value rather than beside it, which is what lets a holder
/// of two ids tell that they were registered at two different regional endpoints.
pub fn mint_client_id(region: &str) -> String {
    let mut tagged = random_bytes(CLIENT_ID_LEADING_BYTES);
    tagged.extend_from_slice(region.as_bytes());
    format!(
        "{CLIENT_ID_PREFIX}{}{}",
        encode_base64url(&tagged),
        encode_base64url(&random_bytes(CLIENT_ID_TRAILING_BYTES))
    )
}

/// Whether `client_id` is a client id of a registration made in `region`: it carries the
/// prefix, and its body decodes to that Region's own bytes behind the random ones the form
/// puts ahead of them.
///
/// The reader of [`mint_client_id`]: a value of any other form — one of another Region,
/// one no prefix, one too short to carry the tag — names this Region not at all.
pub fn client_id_names_region(client_id: &str, region: &str) -> bool {
    let Some(body) = client_id.strip_prefix(CLIENT_ID_PREFIX) else {
        return false;
    };
    let tagged = base64url_length(CLIENT_ID_LEADING_BYTES + region.len());
    let Some(segment) = body.get(..tagged) else {
        return false;
    };
    decode_base64url(segment).is_some_and(|bytes| {
        bytes
            .get(CLIENT_ID_LEADING_BYTES..)
            .is_some_and(|tag| tag == region.as_bytes())
    })
}

/// The compact-JWS protected header `client_secret` ends in, as the JSON object it
/// encodes: the `kid` of the key that secret was authenticated under and the `alg` that
/// authenticated it.
///
/// The reader of [`ClientSecretKey::mint_secret`]. `None` for a value carrying no such
/// header, which is any value this service did not mint as a client secret.
pub fn client_secret_protected_header(client_secret: &str) -> Option<::serde_json::Value> {
    let material =
        base64url_length(CLIENT_SECRET_NONCE_BYTES + CLIENT_SECRET_AUTHENTICATOR_BYTES);
    let header = decode_base64url(client_secret.get(material..)?)?;
    ::serde_json::from_slice::<::serde_json::Value>(&header)
        .ok()
        .filter(::serde_json::Value::is_object)
}

/// How many characters the unpadded base64url of `bytes` bytes is (RFC 7515 §2): four
/// characters per three bytes, the last group carrying only the characters its own bytes
/// need.
fn base64url_length(bytes: usize) -> usize {
    (bytes * 4).div_ceil(3)
}

/// The credential pair one registration is issued: two values of two different forms,
/// neither of which is a function of the other.
#[derive(Clone)]
pub struct ClientCredentials {
    /// The `clientId`, the half of the pair a later call names the registration by.
    pub client_id: String,
    /// The `clientSecret`, which is `@sensitive`: reported to the caller that registered
    /// and to nobody else.
    pub client_secret: String,
}

/// Prints the pair without its secret: a debug line can become a log line.
impl std::fmt::Debug for ClientCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientCredentials")
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

/// The key one store authenticates the client secrets it mints under.
///
/// Drawn from the random source this service draws every opaque value from when the first
/// registration needs it, held only in memory and reported to nobody: what leaves this
/// process is a secret the key authenticated, never the key. Its `kid` is what the
/// protected header of every secret minted under it names, so two secrets of one emulator
/// name one key — as the recorded header does.
pub(super) struct ClientSecretKey {
    /// The secret material the authenticator of a secret is computed under.
    material: Vec<u8>,
    /// The `kid` a protected header names this key by: [`CLIENT_SECRET_KEY_ID_PREFIX`] and
    /// the epoch second the key was created.
    kid: String,
}

/// Names the key, never its material: a debug line can become a log line.
impl std::fmt::Debug for ClientSecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientSecretKey")
            .field("kid", &self.kid)
            .finish_non_exhaustive()
    }
}

impl ClientSecretKey {
    /// A fresh key, created at `created_at` — the instant its `kid` names it by.
    pub(super) fn new(created_at: SystemTime) -> Self {
        Self {
            material: random_bytes(CLIENT_SECRET_KEY_BYTES),
            kid: format!("{CLIENT_SECRET_KEY_ID_PREFIX}{}", epoch_seconds(created_at)),
        }
    }

    /// The secret the registration `client_id` is issued: the base64url of a fresh nonce
    /// and the authenticator this key computes over that nonce and the client id, then the
    /// base64url of the protected header stating how it was computed.
    ///
    /// The nonce travels inside the secret, so the authenticator it carries is one this
    /// key can recompute from the secret and the client id alone, and two registrations
    /// are never issued one secret.
    ///
    /// Drawn until the value is one no reader can take for a client ID: the base64url of a
    /// random leading byte is any character of the alphabet, [`CLIENT_ID_PREFIX`] among
    /// them, so a draw that happened to begin with that prefix is DRAWN AGAIN rather than
    /// handed out. That is what makes the two members of a pair structurally distinct for
    /// every registration rather than for almost all of them, and the redraw is over fresh
    /// nonce bytes, so the secret it returns is as unguessable as any other.
    pub(super) fn mint_secret(&self, client_id: &str) -> String {
        loop {
            let secret = self.draw_secret(client_id);
            if !secret.starts_with(CLIENT_ID_PREFIX) {
                return secret;
            }
        }
    }

    /// One draw of the value [`Self::mint_secret`] hands out.
    fn draw_secret(&self, client_id: &str) -> String {
        let nonce = random_bytes(CLIENT_SECRET_NONCE_BYTES);
        let mut authenticated = nonce.clone();
        authenticated.extend_from_slice(client_id.as_bytes());
        let key = ::ring::hmac::Key::new(::ring::hmac::HMAC_SHA384, &self.material);
        let authenticator = ::ring::hmac::sign(&key, &authenticated);
        let mut material = nonce;
        material.extend_from_slice(authenticator.as_ref());
        format!(
            "{}{}",
            encode_base64url(&material),
            encode_base64url(self.protected_header().as_bytes())
        )
    }

    /// The compact-JWS protected header every secret minted under this key carries.
    ///
    /// Written out member by member rather than serialized from a map, because the ORDER
    /// the members appear in is part of the form the secret's tail carries: the `kid`
    /// first, the `alg` behind it. Neither value can hold a character JSON escapes — the
    /// `kid` is the prefix above and a number, the `alg` a constant.
    fn protected_header(&self) -> String {
        format!(
            r#"{{"kid":"{}","alg":"{CLIENT_SECRET_ALGORITHM}"}}"#,
            self.kid
        )
    }
}
