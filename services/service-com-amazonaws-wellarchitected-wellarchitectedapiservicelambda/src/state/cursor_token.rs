// SPDX-License-Identifier: CC0-1.0

//! The OPAQUE value every paginated read of this service hands a `NextToken` out as.
//!
//! `NextToken` is "The token to use to retrieve the next set of results"
//! (`smithy_query(query="shape", shape="NextToken")` → `@pattern(^[A-Za-z0-9+\/=_-]+$)`),
//! and that is all the model says about it: a client does not parse a token, it hands the
//! value back as it was given. So the resume point a page carries is the SERVER's own
//! bookkeeping, and the token is the sealed form of it — the cursor sealed with an AEAD
//! keyed for the lifetime of the process and rendered in base64, so that
//!
//! * the token discloses nothing: the resume key — a `WorkloadId`, a `QuestionId`, a lens
//!   catalog key — is not readable in a value a client stores, logs or hands to a third
//!   party, which an encoding (hex, base64) of the cursor document would be;
//! * only a token this service ISSUED resumes an enumeration: the AEAD's authentication
//!   tag is what says so, so a value a caller composed itself — including one that would
//!   decode to a well-formed cursor — opens to nothing and is refused as unparsable;
//! * nothing is written while a page is served: the whole cursor travels in the token, so
//!   a reporting operation needs no server-side token table.
//!
//! The AEAD and the base64 coder are the maintained `aes-gcm` and `base64` crates; nothing
//! here hand-rolls either. The key never leaves this module: it is not a caller's
//! credential, and it is in no response, no log and no file.

/// The nonce width AES-GCM takes, and therefore the width of an envelope's first field.
const CURSOR_NONCE_LEN: usize = 12;

/// The width of the authentication tag `aes-gcm` appends to a sealed payload — the field
/// that makes a token unforgeable.
const CURSOR_TAG_LEN: usize = 16;

/// The AEAD a cursor is sealed with, keyed once for the lifetime of the process.
///
/// A key per process is what the token's two properties need: tokens are handed out and
/// handed back inside one run of the emulator, and a key nothing else knows is what makes a
/// token this service did not mint impossible to mint.
fn cursor_cipher() -> &'static ::aes_gcm::Aes256Gcm {
    use ::aes_gcm::KeyInit;

    static CIPHER: ::std::sync::OnceLock<::aes_gcm::Aes256Gcm> = ::std::sync::OnceLock::new();
    CIPHER.get_or_init(|| {
        let secret = cursor_entropy();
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

/// 256 fresh bits, for the key a token is sealed under.
///
/// Three sources hashed together with SHA-256 (the `sha2` crate this crate already mints
/// its ids with): the OS-seeded randomness a `RandomState` draws, the system clock in
/// nanoseconds, and a process-wide counter, so two draws in the same nanosecond differ.
fn cursor_entropy() -> [u8; 32] {
    use ::sha2::{Digest, Sha256};
    use ::std::collections::hash_map::RandomState;
    use ::std::hash::BuildHasher;

    static SEQUENCE: ::std::sync::atomic::AtomicU64 = ::std::sync::atomic::AtomicU64::new(0);
    let sequence = SEQUENCE.fetch_add(1, ::std::sync::atomic::Ordering::Relaxed);
    let nanos = ::std::time::SystemTime::now()
        .duration_since(::std::time::UNIX_EPOCH)
        .map_or(0u128, |elapsed| elapsed.as_nanos());
    let seeded = RandomState::new().hash_one(sequence);
    let mut hasher = Sha256::new();
    hasher.update(seeded.to_le_bytes());
    hasher.update(nanos.to_le_bytes());
    hasher.update(sequence.to_le_bytes());
    hasher.finalize().into()
}

/// The `NextToken` the cursor `cursor` is handed out as: a fresh nonce, the sealed cursor
/// and its authentication tag, rendered with [`cursor_coder`].
///
/// A fresh nonce per mint, so two pages that stop at the same item hand out two different
/// tokens: the token is a value to send back, not an identity to compare. Sealing a cursor
/// this small cannot fail; a failure would leave an envelope no [`open_cursor`] accepts, so
/// the page after it would be refused rather than served from a cursor nobody sealed.
pub(super) fn seal_cursor(cursor: &::serde_json::Value) -> String {
    use ::aes_gcm::aead::Aead;
    use ::base64::Engine as _;

    let entropy = cursor_entropy();
    let nonce = &entropy[..CURSOR_NONCE_LEN];
    let sealed = cursor_cipher()
        .encrypt(
            ::aes_gcm::Nonce::from_slice(nonce),
            cursor.to_string().as_bytes(),
        )
        .unwrap_or_default();
    let mut envelope: Vec<u8> = Vec::with_capacity(nonce.len() + sealed.len());
    envelope.extend_from_slice(nonce);
    envelope.extend_from_slice(&sealed);
    cursor_coder().encode(envelope)
}

/// The cursor `token` carries, or `None` when `token` is not a token this service issued:
/// not base64 of the coder's own alphabet, too short to hold an envelope, sealed under
/// another key, or altered since it was handed out — the authentication tag is what tells
/// all of those apart from a token this service minted.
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
    ::serde_json::from_slice(&opened).ok()
}
