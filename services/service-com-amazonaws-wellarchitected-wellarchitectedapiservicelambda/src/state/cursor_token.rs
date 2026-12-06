// SPDX-License-Identifier: CC0-1.0

//! The OPAQUE value every paginated read of this service hands a `NextToken` out as.
//!
//! `NextToken` is "The token to use to retrieve the next set of results"
//! (`smithy_query(query="shape", shape="NextToken")` → `@pattern(^[A-Za-z0-9+\/=_-]+$)`),
//! and that is all the model says about it: a client does not parse a token, it hands the
//! value back as it was given. So the resume point a page carries is the SERVER's own
//! bookkeeping, and the token is the sealed form of it — the cursor sealed with an AEAD and
//! rendered in base64, so that
//!
//! * a token is a FUNCTION of the position it names, and of nothing else: one position in
//!   one enumeration is ONE token, handed out again unchanged on every later call and by
//!   every other instance of this service, and openable by all of them. That is what a
//!   continuation token is for — a caller caches one to resume an enumeration later,
//!   compares the token of this page with the token of the last to tell the pages apart, or
//!   records a call and replays it — and none of that works for a value drawn from
//!   per-mint entropy or sealed under a key one run of the emulator invented;
//! * the token discloses nothing readable: the resume key — a `WorkloadId`, a `QuestionId`,
//!   a lens catalog key — is not legible in a value a client stores, logs or hands to a
//!   third party, which an encoding (hex, base64) of the cursor document would be;
//! * only a value this module's own encoder writes opens: the authentication tag and the
//!   nonce the cursor derives are what say so, so a token altered since it was handed out —
//!   and a cursor document a caller wrote and encoded in some other form — opens to nothing
//!   and is refused as unparsable. A caller that reproduced this encoding exactly could mint
//!   one, and nothing rests on it not doing so: what a cursor carries is a position in an
//!   enumeration the request itself scopes, never anything a later handler trusts about who
//!   is asking or what they may see;
//! * nothing is written while a page is served: the whole cursor travels in the token, so
//!   a reporting operation needs no server-side token table.
//!
//! The sealing is an ENCODING of the position, deliberately deterministic and deliberately
//! not a secret: the key is derived from a constant of this module ([`CURSOR_KEY_LABEL`]),
//! so it is the same key in every instance and every run, and it keeps nothing from anyone —
//! what a token carries is the caller's own resume point, a value the page that handed the
//! token out reported to that same caller. What the sealing buys is a token of ONE form,
//! stable for a position and unreadable as a resume key, and nothing beyond that is claimed
//! for it. The token is in no response but the `NextToken` it was minted for, no log and no
//! file.
//!
//! The AEAD and the base64 coder are the maintained `aes-gcm` and `base64` crates, and the
//! digests are `sha2`'s; nothing here hand-rolls any of them.

/// The nonce width AES-GCM takes, and therefore the width of an envelope's first field.
const CURSOR_NONCE_LEN: usize = 12;

/// The width of the authentication tag `aes-gcm` appends to a sealed payload — one of the
/// two fields that make a value this service's encoder did not write undecodable.
const CURSOR_TAG_LEN: usize = 16;

/// What the key a cursor is sealed under is derived from: one constant of this service,
/// naming what it seals.
///
/// A constant rather than per-run entropy, because a token names a POSITION: the same
/// position has to be the same token whenever and wherever it is handed out, and a token a
/// caller kept has to keep opening — including after a restart, and in another instance of
/// this service than the one that minted it. A key drawn per process would make a position's
/// token a per-run value and would strand every token the run before it handed out.
const CURSOR_KEY_LABEL: &[u8] = b"wellarchitected/next-token/cursor/v1";

/// The AEAD a cursor is sealed with, keyed by the digest of [`CURSOR_KEY_LABEL`].
fn cursor_cipher() -> &'static ::aes_gcm::Aes256Gcm {
    use ::aes_gcm::KeyInit;
    use ::sha2::{Digest, Sha256};

    static CIPHER: ::std::sync::OnceLock<::aes_gcm::Aes256Gcm> = ::std::sync::OnceLock::new();
    CIPHER.get_or_init(|| {
        let secret: [u8; 32] = Sha256::digest(CURSOR_KEY_LABEL).into();
        ::aes_gcm::Aes256Gcm::new(::aes_gcm::Key::<::aes_gcm::Aes256Gcm>::from_slice(&secret))
    })
}

/// The coder a sealed cursor is rendered with: base64 over the URL-safe alphabet
/// (`A-Za-z0-9-_`) with its `=` padding.
///
/// URL-safe rather than standard, because a `NextToken` travels in the query string of the
/// reads that bind it there and a `+` in a query component decodes to a space; every
/// character of this alphabet, the padding included, is inside `NextToken`'s own
/// `@pattern(^[A-Za-z0-9+\/=_-]+$)`.
fn cursor_coder() -> &'static ::base64::engine::general_purpose::GeneralPurpose {
    &::base64::engine::general_purpose::URL_SAFE
}

/// The nonce the cursor document `document` is sealed under: the leading bytes of the
/// document's own digest.
///
/// A nonce DERIVED from what it seals rather than drawn fresh, so that sealing is a function
/// of the cursor — the property the whole module rests on — while two different cursors are
/// still sealed under two different nonces, which is what a key used more than once needs.
/// Two equal cursors share a nonce by construction, and that is the point: they share the
/// plaintext too, so the envelope they produce is the one value both of them have to be.
fn cursor_nonce(document: &[u8]) -> [u8; CURSOR_NONCE_LEN] {
    use ::sha2::{Digest, Sha256};

    let digest = Sha256::digest(document);
    let mut nonce = [0u8; CURSOR_NONCE_LEN];
    nonce.copy_from_slice(&digest[..CURSOR_NONCE_LEN]);
    nonce
}

/// The `NextToken` the cursor `cursor` is handed out as: the nonce its document derives, the
/// sealed document and its authentication tag, rendered with [`cursor_coder`].
///
/// Sealing a cursor this small cannot fail; a failure would leave an envelope no
/// [`open_cursor`] accepts, so the page after it would be refused rather than served from a
/// cursor nobody sealed.
pub(super) fn seal_cursor(cursor: &::serde_json::Value) -> String {
    use ::aes_gcm::aead::Aead;
    use ::base64::Engine as _;

    let document = cursor.to_string();
    let nonce = cursor_nonce(document.as_bytes());
    let sealed = cursor_cipher()
        .encrypt(::aes_gcm::Nonce::from_slice(&nonce), document.as_bytes())
        .unwrap_or_default();
    let mut envelope: Vec<u8> = Vec::with_capacity(nonce.len() + sealed.len());
    envelope.extend_from_slice(&nonce);
    envelope.extend_from_slice(&sealed);
    cursor_coder().encode(envelope)
}

/// The cursor `token` carries, or `None` when `token` is not a value this service's encoder
/// writes: not base64 of the coder's own alphabet, too short to hold an envelope, altered
/// since it was handed out, or carrying a nonce the cursor inside it does not derive — the
/// authentication tag and that nonce are what tell all of those apart from a token this
/// service minted.
///
/// A caller holding a token can therefore do exactly one thing with it: send it back as it
/// was handed out. Every other value is a bad request rather than a resume point.
pub(super) fn open_cursor(token: &str) -> Option<::serde_json::Value> {
    use ::aes_gcm::aead::Aead;
    use ::base64::Engine as _;

    let envelope = cursor_coder().decode(token).ok()?;
    if envelope.len() <= CURSOR_NONCE_LEN + CURSOR_TAG_LEN {
        return None;
    }
    let (nonce, sealed) = envelope.split_at(CURSOR_NONCE_LEN);
    let opened = cursor_cipher()
        .decrypt(::aes_gcm::Nonce::from_slice(nonce), sealed)
        .ok()?;
    // The nonce a cursor derives is the only nonce this service seals that cursor under, so
    // an envelope pairing a cursor with any other nonce is not one [`seal_cursor`] wrote.
    if cursor_nonce(&opened) != *nonce {
        return None;
    }
    ::serde_json::from_slice(&opened).ok()
}
