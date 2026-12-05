// SPDX-License-Identifier: CC0-1.0

//! The form an `APIKey` VALUE takes and what it decrypts back to.
//!
//! The CAPTCHA application integration a key is copied INTO — the URL a client loads it
//! from, and the integration this emulator serves there — is
//! [`super::captcha_integration`]'s.
//!
//! An API key is "the generated, encrypted API key" a client "can copy for use in
//! its JavaScript CAPTCHA integration" (`APIKeySummary$APIKey`); the key "contains a
//! set of token domains" (`CreateAPIKey`'s own doc), and `GetDecryptedAPIKey`
//! "returns your API key in decrypted form" so a caller "can check the token domains
//! that you have defined for the key". So the value is an ENCODING OVER THE KEY'S
//! DEFINITION, sealed under a key only this service holds: the key's definition — the
//! scope it was minted in, the set of token domains it was minted over and the instant
//! it was minted at — is written into a document, the document is encrypted, and the
//! encrypted document IS the key value. Decrypting a key therefore recovers the
//! definition from the value itself, which is what "in decrypted form" names and what
//! lets a caller check the token domains defined for a key by holding the key.
//!
//! Two consequences this module keeps:
//!
//! * a key's WIDTH follows the definition it encodes, because the sealed document
//!   carries the token domains themselves — a key minted over one short domain is
//!   narrower than one minted over five long ones, and nothing is padded out to the
//!   widest definition the model would allow. The only fixed part is the sealing
//!   itself ([`API_KEY_ENVELOPE_OVERHEAD_LEN`]: the nonce in front of the ciphertext
//!   and the authentication tag behind it);
//! * a key is still UNPREDICTABLE and unforgeable: every document carries the key's
//!   own fresh identifier, so two mints over one definition are two different values,
//!   and the authentication tag over the whole document is what says a value handed
//!   back is one this service sealed rather than one a client wrote itself.
//!
//! The key's record beside it ([`ApiKeyEntry`]) holds the same definition as stored
//! state, which is what `ListAPIKeys` enumerates and what says which scope HOLDS a
//! key; the value is what carries the definition to whoever holds the key.

use super::*;

/// The nonce an API key's envelope carries, in bytes: the width AES-GCM is
/// specified at.
const API_KEY_NONCE_LEN: usize = 12;

/// The authentication tag AES-GCM appends to the ciphertext, in bytes.
const API_KEY_TAG_LEN: usize = 16;

/// Everything an envelope carries BESIDES the sealed document: the nonce in front of
/// the ciphertext and the authentication tag behind it.
///
/// The one fixed part of a key's width. Everything else a key carries is the document
/// of its own definition, so a key is this many bytes plus the definition it encodes.
pub const API_KEY_ENVELOPE_OVERHEAD_LEN: usize = API_KEY_NONCE_LEN + API_KEY_TAG_LEN;

/// The layout of the sealed document this build writes and reads, so a value sealed
/// under a layout this build does not know is not read as though it were this one.
const API_KEY_DOCUMENT_LAYOUT: i64 = 4;

/// The document member carrying [`API_KEY_DOCUMENT_LAYOUT`].
const API_KEY_LAYOUT_MEMBER: &str = "Layout";

/// The document member carrying the `Scope` the key was minted in
/// (`smithy_query(query="shape",shape="Scope")` → `CLOUDFRONT | REGIONAL`).
const API_KEY_SCOPE_MEMBER: &str = "Scope";

/// The document member carrying the key's token domains, named after the member every
/// read of a key reports them as (`APIKeySummary$TokenDomains`,
/// `GetDecryptedAPIKeyResponse$TokenDomains`).
const API_KEY_TOKEN_DOMAINS_MEMBER: &str = "TokenDomains";

/// The document member carrying when the key was minted, named after
/// `APIKeySummary$CreationTimestamp`, in the milliseconds since the Unix epoch a
/// modelled timestamp is compared at (see [`date_time_millis`]).
const API_KEY_CREATION_TIMESTAMP_MEMBER: &str = "CreationTimestamp";

/// The document member carrying the key's own fresh identifier.
const API_KEY_IDENTIFIER_MEMBER: &str = "KeyId";

/// How many bytes of [`fresh_entropy`] the key's own identifier is drawn from.
///
/// The identifier is what makes a key UNPREDICTABLE: everything else the document
/// carries is the definition the request named, so without it a key would be a
/// function of the request and two mints over one definition would be one value.
const API_KEY_IDENTIFIER_BYTES: usize = 16;

/// How many characters the identifier renders as: two lowercase hex characters per
/// byte.
const API_KEY_IDENTIFIER_LEN: usize = API_KEY_IDENTIFIER_BYTES * 2;

/// The identifier is drawn from a digest that HAS that many bytes, so the slice
/// [`api_key_document`] renders is always there.
const _: () = assert!(API_KEY_IDENTIFIER_BYTES <= 32);

/// The NARROWEST envelope a value can be and still be a key: the sealing's own
/// overhead plus the key's own identifier, which every document carries.
///
/// A floor rather than a width: a key's width follows the definition it encodes, so
/// what can be checked of a value without opening it is that it carries at least the
/// sealing and an identifier, and no more than a key can be rendered in at all
/// ([`MAX_API_KEY_ENVELOPE_LEN`]).
pub const MIN_API_KEY_ENVELOPE_LEN: usize =
    API_KEY_ENVELOPE_OVERHEAD_LEN + API_KEY_IDENTIFIER_LEN;

/// How many characters an envelope of `bytes` bytes renders as: base64 carries four
/// characters per three bytes, with its padding completing the last group.
const fn api_key_rendered_len(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4
}

/// The longest value `APIKey` allows
/// (`smithy_query(query="shape",shape="APIKey")` → `@length(1..2048)`).
const MAX_API_KEY_LENGTH: usize = 2048;

/// The WIDEST envelope a key can be: the widest one the model's own ceiling on an
/// `APIKey` can RENDER — base64 carries three bytes per four characters, so that
/// ceiling in characters is a ceiling in bytes.
///
/// The bound is read off the member rather than off the definition a key encodes,
/// because what a key may not exceed is what the model says a key may be. Every
/// definition `CreateAPIKey` accepts is far inside it — the documented maximum of
/// [`MAX_TOKEN_DOMAINS_PER_API_KEY`] token domains, each as long as `TokenDomain`
/// allows, seals well under this width (asserted end to end by the crate's
/// `api_key_token_form` suite) — and a definition that would NOT render inside it is
/// no key this service can hand back, which is what [`new_api_key`] reports.
///
/// A key is minted only inside this bound, so it is also the ceiling a value is
/// checked against before the store is read for it.
pub const MAX_API_KEY_ENVELOPE_LEN: usize = MAX_API_KEY_LENGTH / 4 * 3;

/// The widest envelope renders exactly at the model's ceiling, and a key has room for
/// a definition above the floor.
const _: () = assert!(
    api_key_rendered_len(MAX_API_KEY_ENVELOPE_LEN) <= MAX_API_KEY_LENGTH
        && MIN_API_KEY_ENVELOPE_LEN < MAX_API_KEY_ENVELOPE_LEN
);

/// The AEAD an API key's document is sealed with, keyed for the lifetime of the
/// process.
///
/// The 256-bit key is drawn once from [`fresh_entropy`] and never leaves this
/// module: it is not a caller's credential and is in no response, no log and no
/// file — it exists so that the token a client is handed is genuinely encrypted,
/// and so that a key handed back is a key this service minted rather than one the
/// client wrote itself. The AEAD is the maintained `aes-gcm` implementation;
/// nothing here hand-rolls one.
fn api_key_cipher() -> &'static ::aes_gcm::Aes256Gcm {
    use ::aes_gcm::KeyInit;

    static CIPHER: ::std::sync::OnceLock<::aes_gcm::Aes256Gcm> = ::std::sync::OnceLock::new();
    CIPHER.get_or_init(|| {
        let secret = fresh_entropy();
        ::aes_gcm::Aes256Gcm::new(::aes_gcm::Key::<::aes_gcm::Aes256Gcm>::from_slice(&secret))
    })
}

/// The coder an API key's envelope is written with: base64 over the standard
/// alphabet (`A-Za-z0-9+/`) with its `=` padding — the rendering a generated,
/// encrypted key is handed out in, and every character of it non-whitespace, which
/// is `APIKey`'s own `pattern(\S)`.
fn api_key_coder() -> &'static ::base64::engine::general_purpose::GeneralPurpose {
    &::base64::engine::general_purpose::STANDARD
}

/// The canonical `Scope` word `scope` names, or `None` for a value that names no scope
/// at all — a key is minted in one of the two namespaces the model has, and a value
/// outside them names none.
fn api_key_scope_word(scope: &str) -> Option<&'static str> {
    if scope == SCOPE_CLOUDFRONT {
        Some(SCOPE_CLOUDFRONT)
    } else if scope == SCOPE_REGIONAL {
        Some(SCOPE_REGIONAL)
    } else {
        None
    }
}

/// The document an API key's envelope seals: the key's DEFINITION — the scope it was
/// minted in, the token domains it "contains" as the set they are
/// ([`normalized_token_domains`]) and the instant it was minted at — beside the
/// layout it is written under and the key's own fresh identifier.
///
/// `None` when `scope` names neither namespace, which is no key to seal at all.
///
/// The document is written with the maintained JSON coder this crate already reads and
/// writes documents with, so it is as wide as the definition it carries and no wider,
/// and a key is an encoding OVER that definition rather than a bookkeeping record of
/// fixed width beside it.
fn api_key_document(
    scope: &str,
    token_domains: &[String],
    created_at_millis: i64,
) -> Option<Vec<u8>> {
    let identifier = ::hex::encode(fresh_entropy().get(..API_KEY_IDENTIFIER_BYTES)?);
    let mut document = ::serde_json::Map::new();
    document.insert(
        API_KEY_LAYOUT_MEMBER.to_string(),
        ::serde_json::Value::from(API_KEY_DOCUMENT_LAYOUT),
    );
    document.insert(
        API_KEY_SCOPE_MEMBER.to_string(),
        ::serde_json::Value::from(api_key_scope_word(scope)?),
    );
    document.insert(
        API_KEY_TOKEN_DOMAINS_MEMBER.to_string(),
        ::serde_json::Value::from(normalized_token_domains(token_domains)),
    );
    document.insert(
        API_KEY_CREATION_TIMESTAMP_MEMBER.to_string(),
        ::serde_json::Value::from(created_at_millis),
    );
    document.insert(
        API_KEY_IDENTIFIER_MEMBER.to_string(),
        ::serde_json::Value::from(identifier),
    );
    ::serde_json::to_vec(&::serde_json::Value::Object(document)).ok()
}

/// A fresh API key value for a key defined in `scope` over `token_domains` at
/// `created_at_millis`, or `None` when there is no key to hand back: a scope that
/// names no namespace, or a definition wider than a key can be rendered in.
///
/// `CreateAPIKey` answers "the generated, encrypted API key", an `APIKey`
/// (`@length(1..2048)`, `@pattern(\S)` —
/// `smithy_query(query="shape",shape="APIKey")`), and the key "contains a set of token
/// domains" a caller can "check" by decrypting it. So the value is the key's own
/// definition, sealed: a fresh [`API_KEY_NONCE_LEN`]-byte nonce, the ciphertext of
/// [`api_key_document`] and its [`API_KEY_TAG_LEN`]-byte tag, rendered with
/// [`api_key_coder`].
///
/// A key is therefore as wide as what it encodes — [`API_KEY_ENVELOPE_OVERHEAD_LEN`]
/// bytes plus the document of its definition — so a key minted over five long domains
/// is wider than one minted over a single short one, and every key stays inside
/// `APIKey`'s own ceiling, which is the width a key is rendered up to at all
/// ([`MAX_API_KEY_ENVELOPE_LEN`]).
///
/// Each key carries its own identifier ([`API_KEY_IDENTIFIER_BYTES`]), so two mints
/// over one definition are two different values and no key can be predicted from the
/// definition it was asked for. A key is nevertheless MINTED only for a definition
/// the scope does not already hold one for
/// ([`ComAmazonawsWafv2Awswaf20190729State::api_key_for_token_domains`]), so a scope
/// holds one key per token-domain set however often a mint is called for it.
pub fn new_api_key(
    scope: &str,
    token_domains: &[String],
    created_at_millis: i64,
) -> Option<String> {
    use ::aes_gcm::aead::Aead;
    use ::base64::Engine as _;

    let entropy = fresh_entropy();
    let nonce = entropy.get(..API_KEY_NONCE_LEN)?;
    let sealed = api_key_cipher()
        .encrypt(
            ::aes_gcm::Nonce::from_slice(nonce),
            api_key_document(scope, token_domains, created_at_millis)?.as_slice(),
        )
        .ok()?;
    let mut envelope: Vec<u8> = Vec::with_capacity(nonce.len() + sealed.len());
    envelope.extend_from_slice(nonce);
    envelope.extend_from_slice(&sealed);
    // A definition whose document does not render inside the length the model allows a
    // key is no key to hand back: the mint reports that rather than answering a value
    // outside `APIKey`'s own bounds.
    if !(MIN_API_KEY_ENVELOPE_LEN..=MAX_API_KEY_ENVELOPE_LEN).contains(&envelope.len()) {
        return None;
    }
    Some(api_key_coder().encode(envelope))
}

/// What an API key's envelope carries: the DEFINITION the key was minted over, read
/// back out of the key value itself.
///
/// This is what `GetDecryptedAPIKey` reports — "your API key in decrypted form", so a
/// caller can "check the token domains that you have defined for the key" — and it
/// comes from the value, not from a record beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecryptedApiKey {
    /// The `Scope` the key was defined in.
    pub scope: String,
    /// `APIKeySummary$TokenDomains`: the token domains the key was defined over, as
    /// the set they are ([`normalized_token_domains`]).
    pub token_domains: Vec<String>,
    /// `APIKeySummary$CreationTimestamp` as milliseconds since the Unix epoch.
    pub created_at_millis: i64,
}

/// The envelope `value` decodes to, or `None` when it is not one at all: not padded
/// base64 over the key alphabet, or not inside the widths an envelope can have
/// ([`MIN_API_KEY_ENVELOPE_LEN`]..=[`MAX_API_KEY_ENVELOPE_LEN`]).
///
/// The rendered length is read first, so a value the model would not even allow as a
/// key, or one that could not be an envelope at any width, is answered without
/// decoding it.
fn api_key_envelope(value: &str) -> Option<Vec<u8>> {
    use ::base64::Engine as _;

    let rendered = value.len();
    if !(api_key_rendered_len(MIN_API_KEY_ENVELOPE_LEN)
        ..=api_key_rendered_len(MAX_API_KEY_ENVELOPE_LEN))
        .contains(&rendered)
        || !rendered.is_multiple_of(4)
    {
        return None;
    }
    let decoded = api_key_coder().decode(value).ok()?;
    (MIN_API_KEY_ENVELOPE_LEN..=MAX_API_KEY_ENVELOPE_LEN)
        .contains(&decoded.len())
        .then_some(decoded)
}

/// `true` when `value` has the form this service mints an API key in: a padded
/// standard-base64 envelope of a width a sealed definition can take, as
/// [`new_api_key`] renders it.
///
/// A key is "the generated, encrypted API key", so a value that does not even
/// decode to an envelope is not a key WAF could decrypt, whatever any scope holds —
/// which is the difference between a value that is not a key and a well-formed key
/// naming nothing stored. This judges the FORM only: a well-formed envelope this
/// service did not seal is a key the scope does not hold, not a malformed one.
pub fn is_api_key_shaped(value: &str) -> bool {
    api_key_envelope(value).is_some()
}

/// What `value` decrypts to, or `None` when it is not a key this service sealed — a
/// value of another form, one sealed under another document layout, or one whose
/// authentication tag does not hold.
pub fn decrypt_api_key(value: &str) -> Option<DecryptedApiKey> {
    use ::aes_gcm::aead::Aead;

    let envelope = api_key_envelope(value)?;
    let (nonce, sealed) = envelope.split_at(API_KEY_NONCE_LEN);
    let document = api_key_cipher()
        .decrypt(::aes_gcm::Nonce::from_slice(nonce), sealed)
        .ok()?;
    decrypted_definition(&document)
}

/// The definition the sealed `document` spells, or `None` for a document this build
/// does not read as one: another layout, a scope naming no namespace, a member missing
/// or carrying something else than the definition's own type.
fn decrypted_definition(document: &[u8]) -> Option<DecryptedApiKey> {
    let document: ::serde_json::Value = ::serde_json::from_slice(document).ok()?;
    if document.get(API_KEY_LAYOUT_MEMBER)?.as_i64()? != API_KEY_DOCUMENT_LAYOUT {
        return None;
    }
    let scope = api_key_scope_word(document.get(API_KEY_SCOPE_MEMBER)?.as_str()?)?.to_string();
    let created_at_millis = document.get(API_KEY_CREATION_TIMESTAMP_MEMBER)?.as_i64()?;
    // The identifier is read even though no reader reports it: a document without one
    // is not a document this service sealed.
    document.get(API_KEY_IDENTIFIER_MEMBER)?.as_str()?;
    let mut token_domains: Vec<String> = Vec::new();
    for domain in document.get(API_KEY_TOKEN_DOMAINS_MEMBER)?.as_array()? {
        token_domains.push(domain.as_str()?.to_string());
    }
    Some(DecryptedApiKey {
        scope,
        token_domains,
        created_at_millis,
    })
}
