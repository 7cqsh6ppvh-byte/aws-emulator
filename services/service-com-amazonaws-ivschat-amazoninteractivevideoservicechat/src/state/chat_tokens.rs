// SPDX-License-Identifier: CC0-1.0

//! What a chat token IS: the session `CreateChatToken` issues it for, and the encrypted
//! value a participant is handed to carry that session.
//!
//! `CreateChatToken` "creates an encrypted token that is used by a chat participant to
//! establish an individual WebSocket chat connection to a room", answers it as
//! `ChatToken` — "the issued client token, encrypted" — and says of the session's
//! attributes that they are "application-provided attributes to encode into the token and
//! attach to a chat session", with "encryption keys ... owned by Amazon IVS Chat and never
//! used directly by your application"
//! (`smithy_query(query="doc",shape="CreateChatTokenRequest",member="attributes")`). The
//! shape itself states no form at all (`ChatToken` is a `@sensitive` string with no
//! `@length` and no `@pattern`), so what the value has to be is what those sentences say:
//! the session's own claims sealed under a key the service alone holds, and therefore an
//! opaque, high-entropy blob whose size follows the claims it carries.
//!
//! That is what this module mints: a payload carrying the session and a per-token
//! identifier, sealed with the maintained `aes-gcm` AEAD under a key drawn once per
//! process ([`seal_chat_token`]). [`chat_token_claims`] is the inverse — the session a token
//! carries — which is what distinguishes genuinely encrypted material from a digest or a
//! formatted sequence number, neither of which anything can be read back out of. No part of
//! the value is a function of how many tokens the store has minted, so one token says
//! nothing about the next.
//!
//! What that sealed envelope is RENDERED as follows from what the operation is for: the
//! participant "establish[es] an individual WebSocket chat connection to a room" by
//! carrying the issued value verbatim as the `token` query parameter of the chat endpoint's
//! URL, and clients split such a token on `.` to read its parts. So the rendering is the
//! compact serialization of a JSON Web Token (RFC 7515 §3.1, RFC 7519 §3): the
//! [`CHAT_TOKEN_PARTS`] `.`-separated parts `header`, `claim set` and `signature`, each
//! base64url-encoded in the URL-safe alphabet without padding (RFC 7515 §2), through this
//! tree's one base64url coder, beside the JOSE reading that reads such a value. Every
//! character of an issued token is therefore one a URL query carries unescaped, and the
//! value has the part structure a client inspecting it expects.
//!
//! What travels in the CLAIM SET is what a client reading the token may act on — the room it
//! admits its holder to, the token's own identifier and the instant it expires, each the
//! claim RFC 7519 §4.1 registers for it — plus the sealed envelope, which is where everything
//! the request supplied stays. That is how the two sentences hold at once: the token has the
//! form a client reads, and what the model marks `@sensitive` (the participant and the
//! session's attributes) is readable only by the holder of the key, this service. The
//! signature is the MAC of [`CHAT_TOKEN_SIGNING_ALGORITHM`] over the token's own encoded
//! header and claim set, keyed by a secret drawn once per process, so no value this emulator
//! hands out can be re-keyed into a token and the key never leaves this module.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

/// The nonce a token's envelope carries, in bytes: the width AES-GCM is specified at.
const CHAT_TOKEN_NONCE_LEN: usize = 12;

/// The authentication tag AES-GCM appends to the ciphertext, in bytes.
const CHAT_TOKEN_TAG_LEN: usize = 16;

/// The JWS algorithm an issued token is authenticated under: the HMAC with SHA-256 of
/// RFC 7518 §3.2, computed over the token's own encoded header and claim set.
const CHAT_TOKEN_SIGNING_ALGORITHM: &str = "HS256";

/// How many bytes that MAC is: SHA-256's output width.
const CHAT_TOKEN_SIGNATURE_LEN: usize = 32;

/// The claim the sealed session travels in: the one claim an issued token carries, since
/// everything the session says is inside the envelope rather than beside it.
const CHAT_TOKEN_SESSION_CLAIM: &str = "ses";

/// The media type of what the token carries, as its header declares it (RFC 7519 §5.1).
const CHAT_TOKEN_TYPE: &str = "JWT";

/// How many `.`-separated parts the compact serialization of a token has (RFC 7515 §3.1):
/// the header, the claim set and the signature.
const CHAT_TOKEN_PARTS: usize = 3;

/// The payload layout a token is sealed under, so a value sealed under a layout this build
/// does not know is not read as though it were this one.
const CHAT_TOKEN_PAYLOAD_LAYOUT: u64 = 1;

/// How many bytes of fresh entropy each token's own identifier carries.
///
/// The rest of the payload is the session the request asked for, so without it two mints
/// for one session would seal the same plaintext; with it, no token can be derived from the
/// request that asked for it.
const CHAT_TOKEN_ID_BYTES: usize = 32;

/// How many times a mint re-draws when the value it sealed is one the store already holds.
///
/// A collision needs two mints to agree on [`CHAT_TOKEN_ID_BYTES`] of entropy AND on the
/// nonce, so this never runs twice in practice; it is what makes "unique within the store"
/// a property of the store rather than an assumption about the draw.
const CHAT_TOKEN_MINT_ATTEMPTS: usize = 8;

/// Fresh random bytes, for a value that must be unpredictable per call: the key this
/// process seals under, each envelope's nonce, and each token's own identifier.
///
/// Drawn from the `rand` crate's thread generator, which the operating system seeds. A chat
/// token is the bearer of a chat session, so it may not be predictable from another token,
/// from the request that asked for it, or from how many tokens this store has minted.
fn fresh_entropy<const N: usize>() -> [u8; N] {
    use ::rand::RngCore as _;

    let mut bytes = [0_u8; N];
    ::rand::rng().fill_bytes(&mut bytes);
    bytes
}

/// The AEAD a chat token's payload is sealed with, keyed for the lifetime of the process.
///
/// The 256-bit key is drawn once from [`fresh_entropy`] and never leaves this module: it is
/// in no response, no log and no file, which is the emulator's stand-in for keys the service
/// "owns ... and never used directly by your application". The AEAD is the maintained
/// `aes-gcm` implementation; nothing here hand-rolls one.
fn chat_token_cipher() -> &'static ::aes_gcm::Aes256Gcm {
    use ::aes_gcm::KeyInit;

    static CIPHER: ::std::sync::OnceLock<::aes_gcm::Aes256Gcm> = ::std::sync::OnceLock::new();
    CIPHER.get_or_init(|| {
        let secret = fresh_entropy::<32>();
        ::aes_gcm::Aes256Gcm::new(::aes_gcm::Key::<::aes_gcm::Aes256Gcm>::from_slice(&secret))
    })
}

/// The chat session a token stands for: the claims `CreateChatToken` sealed into the token,
/// and the record the store holds beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSession {
    /// The `RoomID` of the room the token admits its holder to.
    pub room_id: String,
    /// The `UserID` the request named for this participant.
    pub user_id: String,
    /// The members of the modelled `ChatTokenCapability` enum the request asked for, in the
    /// order it listed them.
    pub capabilities: Vec<String>,
    /// The attributes the request asked to "encode into the token and attach to a chat
    /// session".
    pub attributes: BTreeMap<String, String>,
    /// When the token stops being usable for opening a connection.
    pub token_expiration_time: SystemTime,
    /// When the session the token opens stops being valid.
    pub session_expiration_time: SystemTime,
}

/// A chat token minted by `CreateChatToken` against a room: the value handed to the
/// participant, and the session it was issued for.
#[derive(Debug, Clone)]
pub struct ChatToken {
    /// The `ChatToken` value the response carried, as [`seal_chat_token`] rendered it.
    pub token: String,
    /// The session sealed inside that value.
    pub session: ChatSession,
}

/// `time` as milliseconds since the Unix epoch, which is how a claim records an instant:
/// the precision this service reports a `Time` member at (`super::as_date_time`), so a
/// sealed instant round-trips exactly as the response's own timestamp does.
fn epoch_millis(time: SystemTime) -> i64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// The instant `millis` milliseconds after the Unix epoch names, for an instant read back
/// out of a sealed payload.
fn instant_of(millis: i64) -> SystemTime {
    u64::try_from(millis).map_or(SystemTime::UNIX_EPOCH, |since| {
        SystemTime::UNIX_EPOCH + Duration::from_millis(since)
    })
}

/// `time` with sub-millisecond precision dropped: the resolution this service reports a
/// `Time` member at, and therefore the resolution a session's instants are recorded at — so
/// a stored record and the claims sealed into its token carry the same instant, and both
/// carry the one the response reported.
pub fn at_reported_precision(time: SystemTime) -> SystemTime {
    instant_of(epoch_millis(time))
}

/// The bytes a token's envelope seals: the payload layout, this token's own identifier, and
/// the session it was issued for.
///
/// Written as a JSON document with `serde_json` — the crate this service already reads and
/// writes JSON with — so the payload has one reader and one writer and neither hand-rolls a
/// format.
fn chat_token_payload(id: &str, session: &ChatSession) -> Vec<u8> {
    ::serde_json::json!({
        "layout": CHAT_TOKEN_PAYLOAD_LAYOUT,
        "id": id,
        "room": session.room_id,
        "user": session.user_id,
        "capabilities": session.capabilities,
        "attributes": session.attributes,
        "tokenExpirationMillis": epoch_millis(session.token_expiration_time),
        "sessionExpirationMillis": epoch_millis(session.session_expiration_time),
    })
    .to_string()
    .into_bytes()
}

/// The JOSE header every token this build mints carries, already rendered as its base64url
/// part.
///
/// Rendered once, because those exact characters are both the token's first part and part of
/// what the signature is computed over (RFC 7515 §5.1): the bytes the header is read and
/// authenticated as are the bytes the token carries, so no re-serialization can disagree
/// with them.
fn chat_token_header() -> &'static str {
    static HEADER: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
    HEADER.get_or_init(|| {
        ::service_common::jwt::encode_base64url(
            ::serde_json::json!({
                "alg": CHAT_TOKEN_SIGNING_ALGORITHM,
                "typ": CHAT_TOKEN_TYPE,
            })
            .to_string()
            .as_bytes(),
        )
    })
}

/// The secret an issued token's signature is keyed by, drawn once for the lifetime of the
/// process.
///
/// Drawn from [`fresh_entropy`] and never leaving this module — in no response, no log and
/// no file — for the same reason the sealing key does not: a value that left it would let
/// its holder mint tokens this service would read back as its own.
fn chat_token_signing_secret() -> &'static [u8] {
    static SECRET: ::std::sync::OnceLock<[u8; CHAT_TOKEN_SIGNATURE_LEN]> =
        ::std::sync::OnceLock::new();
    SECRET.get_or_init(fresh_entropy::<CHAT_TOKEN_SIGNATURE_LEN>)
}

/// The envelope the session `session` is sealed into under this token's own identifier `id`:
/// the [`CHAT_TOKEN_NONCE_LEN`]-byte nonce drawn fresh for this token, the ciphertext of
/// [`chat_token_payload`] and its [`CHAT_TOKEN_TAG_LEN`]-byte authentication tag, rendered as
/// the claim it travels in.
///
/// `None` only when the AEAD refuses the payload, which for a payload of this size it does
/// not.
fn sealed_session_envelope(id: &str, session: &ChatSession) -> Option<String> {
    use ::aes_gcm::aead::Aead;

    let nonce = fresh_entropy::<CHAT_TOKEN_NONCE_LEN>();
    let sealed = chat_token_cipher()
        .encrypt(
            ::aes_gcm::Nonce::from_slice(&nonce),
            chat_token_payload(id, session).as_slice(),
        )
        .ok()?;
    let mut envelope: Vec<u8> = Vec::with_capacity(nonce.len() + sealed.len());
    envelope.extend_from_slice(&nonce);
    envelope.extend_from_slice(&sealed);
    Some(::service_common::jwt::encode_base64url(&envelope))
}

/// `time` as whole seconds since the epoch, which is how a claim carries an instant
/// (RFC 7519 §2's `NumericDate`).
fn unix_seconds(time: SystemTime) -> i64 {
    epoch_millis(time) / 1_000
}

/// A fresh chat token for `session`: its claims sealed under this process's key, in the
/// compact serialization the module doc states.
///
/// The parts are this build's header, the claim set and the signature over both. The claim
/// set carries what a client reading the token may act on, each claim the one RFC 7519 §4.1
/// registers for it — the room the token admits its holder to (`aud`), the token's own
/// identifier (`jti`) and the instant it expires (`exp`, the same instant the reported
/// `tokenExpirationTime` carries) — and the sealed envelope
/// ([`sealed_session_envelope`]), which is where everything the request supplied stays. So
/// the value has the part structure a client reads, carries no character a URL query would
/// have to escape, says nothing about the participant or the attributes to anyone but this
/// service, and two mints for one session are two different values. `None` only when the
/// AEAD refuses the payload, which for a payload of this size it does not.
pub fn seal_chat_token(session: &ChatSession) -> Option<String> {
    let header = chat_token_header();
    let id = ::hex::encode(fresh_entropy::<CHAT_TOKEN_ID_BYTES>());
    let claims = ::service_common::jwt::encode_base64url(
        ::serde_json::json!({
            "aud": session.room_id,
            "jti": id,
            "exp": unix_seconds(session.token_expiration_time),
            CHAT_TOKEN_SESSION_CLAIM: sealed_session_envelope(&id, session)?,
        })
        .to_string()
        .as_bytes(),
    );
    // RFC 7515 §5.1: the signature is computed over the ENCODED header and claim set joined
    // by '.', so those exact bytes are what the token carries.
    let signing_input = format!("{header}.{claims}");
    let signature = ::ring::hmac::sign(
        &::ring::hmac::Key::new(::ring::hmac::HMAC_SHA256, chat_token_signing_secret()),
        signing_input.as_bytes(),
    );
    Some(format!(
        "{signing_input}.{}",
        ::service_common::jwt::encode_base64url(signature.as_ref()),
    ))
}

/// The session `token` carries, or `None` when it is not a token this process issued: a
/// value that is not the compact serialization of one at all, one whose header is not this
/// build's, one this process did not sign, one whose claim set carries no sealed session or
/// carries one belonging to another token, one sealed under another payload layout, or one
/// whose authentication tag does not hold.
///
/// This is the inverse of [`seal_chat_token`], and what makes the issued value genuinely
/// encrypted material: the session can be read back OUT of it, which is true of a token the
/// service encrypted and of nothing it merely formatted.
pub fn chat_token_claims(token: &str) -> Option<ChatSession> {
    use ::aes_gcm::aead::Aead;

    let mut parts = token.split('.');
    let header = parts.next()?;
    let claims = parts.next()?;
    let signature = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    // The header is compared as the characters the token carries, which is what was signed:
    // a token carrying another header — another signing algorithm or token type — is not one
    // this build issued.
    if header != chat_token_header() {
        return None;
    }
    // RFC 7515 §5.2: the signature is checked over the token's own encoded header and claim
    // set, through this tree's one reading of a MAC-keyed JWS.
    let signature = ::service_common::jwt::decode_base64url(signature)?;
    if !::service_common::jwt::hs256_checks_out(
        chat_token_signing_secret(),
        format!("{header}.{claims}").as_bytes(),
        &signature,
    ) {
        return None;
    }
    let claim_set: ::serde_json::Value =
        ::serde_json::from_slice(&::service_common::jwt::decode_base64url(claims)?).ok()?;
    let envelope = ::service_common::jwt::decode_base64url(
        claim_set
            .get(CHAT_TOKEN_SESSION_CLAIM)
            .and_then(::serde_json::Value::as_str)?,
    )?;
    if envelope.len() <= CHAT_TOKEN_NONCE_LEN + CHAT_TOKEN_TAG_LEN {
        return None;
    }
    let (nonce, sealed) = envelope.split_at(CHAT_TOKEN_NONCE_LEN);
    let payload = chat_token_cipher()
        .decrypt(::aes_gcm::Nonce::from_slice(nonce), sealed)
        .ok()?;
    let document: ::serde_json::Value = ::serde_json::from_slice(&payload).ok()?;
    if document.get("layout").and_then(::serde_json::Value::as_u64)
        != Some(CHAT_TOKEN_PAYLOAD_LAYOUT)
    {
        return None;
    }
    // The identifier the claim set states is the one sealed inside, so the readable claims
    // and the sealed material are one token's rather than two spliced together.
    if document.get("id") != claim_set.get("jti") {
        return None;
    }
    let text = |member: &str| -> Option<String> {
        document
            .get(member)
            .and_then(::serde_json::Value::as_str)
            .map(str::to_string)
    };
    let millis = |member: &str| -> Option<SystemTime> {
        document
            .get(member)
            .and_then(::serde_json::Value::as_i64)
            .map(instant_of)
    };
    let capabilities = document
        .get("capabilities")?
        .as_array()?
        .iter()
        .map(|value| value.as_str().map(str::to_string))
        .collect::<Option<Vec<String>>>()?;
    let attributes = document
        .get("attributes")?
        .as_object()?
        .iter()
        .map(|(key, value)| value.as_str().map(|text| (key.clone(), text.to_string())))
        .collect::<Option<BTreeMap<String, String>>>()?;
    Some(ChatSession {
        room_id: text("room")?,
        user_id: text("user")?,
        capabilities,
        attributes,
        token_expiration_time: millis("tokenExpirationMillis")?,
        session_expiration_time: millis("sessionExpirationMillis")?,
    })
}

/// How many characters `bytes` bytes occupy as a base64url part: four characters per three
/// bytes with no padding written for a final partial group (RFC 7515 §2).
const fn base64url_length(bytes: usize) -> usize {
    (bytes * 8).div_ceil(6)
}

/// A lower bound on how many characters a token this module mints carries, as
/// [`seal_chat_token`] renders it: the `.` separators between its [`CHAT_TOKEN_PARTS`]
/// parts, the signature, and a claim set at least as wide as the sealed envelope rendered
/// inside it — whose own smallest width is the nonce, the authentication tag and this
/// module's per-token identifier. The header and the rest of the claims only add to it.
///
/// Stated so a caller — this crate's own suites included — can say what "a long opaque blob"
/// means here without pinning the exact width, which the claims decide.
pub const CHAT_TOKEN_MIN_LENGTH: usize = CHAT_TOKEN_PARTS - 1
    + base64url_length(base64url_length(
        CHAT_TOKEN_NONCE_LEN + CHAT_TOKEN_TAG_LEN + CHAT_TOKEN_ID_BYTES * 2,
    ))
    + base64url_length(CHAT_TOKEN_SIGNATURE_LEN);

/// A fresh token for `session`, unique among the tokens `held` already contains.
///
/// Separate from [`seal_chat_token`] so the store's own uniqueness is checked where the
/// store is known, and the sealing stays independent of it.
pub fn fresh_chat_token(
    session: &ChatSession,
    held: &BTreeMap<String, ChatToken>,
) -> Option<String> {
    (0..CHAT_TOKEN_MINT_ATTEMPTS)
        .filter_map(|_| seal_chat_token(session))
        .find(|token| !held.contains_key(token))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session, varied along what the token's size and content follow: the room, the user,
    /// how many capabilities, how many attributes and how long they are.
    fn session(user: &str, capabilities: &[&str], attributes: &[(&str, &str)]) -> ChatSession {
        // A claim records an instant at the millisecond precision this service's timestamps
        // carry, so the rows' own instants are whole milliseconds.
        let now = SystemTime::UNIX_EPOCH
            + Duration::from_millis(u64::try_from(epoch_millis(SystemTime::now())).unwrap_or(0));
        ChatSession {
            room_id: "abc123ABC456".to_string(),
            user_id: user.to_string(),
            capabilities: capabilities.iter().map(|value| (*value).to_string()).collect(),
            attributes: attributes
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
            token_expiration_time: now + Duration::from_secs(60),
            session_expiration_time: now + Duration::from_secs(3_600),
        }
    }

    #[test]
    fn a_token_carries_the_session_it_was_sealed_for() {
        // Rows differ in the user id, the capability count and the number and size of the
        // attributes — everything the sealed claims carry.
        let rows = vec![
            ("no capabilities, no attributes", session("alice", &[], &[])),
            (
                "one capability",
                session("bob", &["SEND_MESSAGE"], &[("displayName", "Bob")]),
            ),
            (
                "two capabilities and several attributes",
                session(
                    "carol",
                    &["SEND_MESSAGE", "DISCONNECT_USER"],
                    &[("displayName", "Carol"), ("icon", "https://example/i.png")],
                ),
            ),
            (
                "a long user id and a long attribute value",
                session(
                    &"u".repeat(128),
                    &["DELETE_MESSAGE"],
                    &[("bio", &"x".repeat(400))],
                ),
            ),
        ];

        for (case, expected) in rows {
            let token = seal_chat_token(&expected)
                .unwrap_or_else(|| panic!("case {case:?}: sealing a session must answer a token"));
            let actual = chat_token_claims(&token).unwrap_or_else(|| {
                panic!("case {case:?}: the token must decrypt back to its session")
            });
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the sealed session back, got {actual:?}"
            );
        }
    }

    #[test]
    fn a_token_is_opaque_material_whose_size_follows_its_claims() {
        let small = session("alice", &[], &[]);
        let large = session(
            "alice",
            &["SEND_MESSAGE", "DISCONNECT_USER", "DELETE_MESSAGE"],
            &[("bio", &"x".repeat(600))],
        );

        for (case, claims) in [("the smallest session", &small), ("a large session", &large)] {
            let token = seal_chat_token(claims)
                .unwrap_or_else(|| panic!("case {case:?}: sealing must answer a token"));
            assert!(
                token.len() >= CHAT_TOKEN_MIN_LENGTH,
                "case {case:?}: expected at least {CHAT_TOKEN_MIN_LENGTH} characters, got {}",
                token.len()
            );
            let parts: Vec<&str> = token.split('.').collect();
            assert_eq!(
                parts.len(),
                CHAT_TOKEN_PARTS,
                "case {case:?}: expected {CHAT_TOKEN_PARTS} '.'-separated parts, got {} in \
                 {token}",
                parts.len()
            );
            assert!(
                parts
                    .iter()
                    .all(|part| part.bytes().all(|byte| byte.is_ascii_alphanumeric()
                        || matches!(byte, b'-' | b'_'))),
                "case {case:?}: expected every part in the URL-safe alphabet without padding, \
                 got {token}"
            );
            let distinct: ::std::collections::BTreeSet<char> = token.chars().collect();
            assert!(
                distinct.len() >= 24,
                "case {case:?}: expected high-entropy material, got {} distinct characters in \
                 {token}",
                distinct.len()
            );
        }

        let smallest = seal_chat_token(&small).unwrap_or_else(|| panic!("sealing answers a token"));
        let largest = seal_chat_token(&large).unwrap_or_else(|| panic!("sealing answers a token"));
        assert!(
            largest.len() > smallest.len(),
            "case size follows the claims: expected the larger session's token to be longer \
             than {} characters, got {}",
            smallest.len(),
            largest.len()
        );
    }

    #[test]
    fn two_mints_for_one_session_share_no_material() {
        let claims = session("alice", &["SEND_MESSAGE"], &[]);
        let held = BTreeMap::new();
        let first = fresh_chat_token(&claims, &held).unwrap_or_else(|| panic!("a mint answers"));
        let second = fresh_chat_token(&claims, &held).unwrap_or_else(|| panic!("a mint answers"));
        assert_ne!(
            first, second,
            "two mints for one session must not answer the same token"
        );
        // The header and the claim set's own member name are the same for every token this
        // build mints; what carries material is the sealed session inside the claim set, and
        // that must differ from its very first character.
        let sealed = |token: &str| -> String {
            let part = token.split('.').nth(1).unwrap_or_default();
            let decoded = ::service_common::jwt::decode_base64url(part).unwrap_or_default();
            let claim_set: ::serde_json::Value =
                ::serde_json::from_slice(&decoded).unwrap_or(::serde_json::Value::Null);
            claim_set
                .get(CHAT_TOKEN_SESSION_CLAIM)
                .and_then(::serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let (first_material, second_material) = (sealed(&first), sealed(&second));
        assert!(
            !first_material.is_empty(),
            "case consecutive mints: a token must carry sealed material, got {first}"
        );
        let shared = first_material
            .chars()
            .zip(second_material.chars())
            .take_while(|(left, right)| left == right)
            .count();
        assert!(
            shared < 8,
            "case consecutive mints: expected sealed material that differs from its first \
             characters, got {shared} shared leading characters between {first} and {second}"
        );
    }

    #[test]
    fn a_token_is_a_readable_claim_set_over_sealed_material() {
        // What a client reading the token sees: a header and a claim set it can decode as
        // JSON, and a session it cannot read, whatever the session carries.
        let rows = vec![
            ("no capabilities, no attributes", session("alice", &[], &[])),
            (
                "several attributes",
                session(
                    "bob",
                    &["SEND_MESSAGE"],
                    &[("displayName", "Bob"), ("icon", "https://example/i.png")],
                ),
            ),
        ];

        for (case, claims) in rows {
            let token = seal_chat_token(&claims)
                .unwrap_or_else(|| panic!("case {case:?}: sealing must answer a token"));
            let parts: Vec<&str> = token.split('.').collect();
            for (member, part) in [("header", parts[0]), ("claim set", parts[1])] {
                let decoded = ::service_common::jwt::decode_base64url(part)
                    .unwrap_or_else(|| panic!("case {case:?}: the {member} must be base64url"));
                let document: ::serde_json::Value = ::serde_json::from_slice(&decoded)
                    .unwrap_or_else(|error| {
                        panic!("case {case:?}: the {member} must be a JSON object, got {error}")
                    });
                assert!(
                    document.is_object(),
                    "case {case:?}: expected the {member} to be a JSON object, got {document}"
                );
            }
            let claim_set: ::serde_json::Value = ::serde_json::from_slice(
                &::service_common::jwt::decode_base64url(parts[1])
                    .unwrap_or_else(|| panic!("case {case:?}: the claim set must be base64url")),
            )
            .unwrap_or_else(|error| panic!("case {case:?}: the claim set must be JSON: {error}"));
            let sealed = claim_set
                .get(CHAT_TOKEN_SESSION_CLAIM)
                .and_then(::serde_json::Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the claim set must carry the sealed session")
                });
            assert!(
                ::service_common::jwt::decode_base64url(sealed)
                    .is_some_and(|envelope| envelope.len()
                        > CHAT_TOKEN_NONCE_LEN + CHAT_TOKEN_TAG_LEN),
                "case {case:?}: the sealed session must be an envelope, got {sealed}"
            );
            // The registered claims a client may read are the ones this service already
            // knows: the room the token admits its holder to, its own identifier, and the
            // instant it expires — the one the response reported.
            let claim = |member: &str| claim_set.get(member).cloned().unwrap_or_default();
            assert_eq!(
                claim("aud").as_str(),
                Some(claims.room_id.as_str()),
                "case {case:?}: expected the room as the audience, got {}",
                claim("aud")
            );
            assert_eq!(
                claim("exp").as_i64(),
                Some(unix_seconds(claims.token_expiration_time)),
                "case {case:?}: expected the token's expiry as the exp claim, got {}",
                claim("exp")
            );
            assert!(
                claim("jti").as_str().is_some_and(|id| id.len() >= 16),
                "case {case:?}: expected the token's own identifier, got {}",
                claim("jti")
            );
            // What the request supplied is not readable from the token: the claim set carries
            // the sealed envelope, and the members the model marks `@sensitive` — the
            // participant and the session's attributes — are inside it.
            //
            // Only the claims a client can READ are searched for them. The sealed session is
            // ciphertext over a fresh nonce, so a run in which its base64 spells a secret by
            // chance says nothing about what the token discloses — and the envelope is already
            // asserted above to be an envelope, and elsewhere to differ between two mints.
            let mut readable = claim_set.clone();
            if let Some(members) = readable.as_object_mut() {
                members.remove(CHAT_TOKEN_SESSION_CLAIM);
            }
            let mut secrets = vec![claims.user_id.clone()];
            secrets.extend(claims.attributes.values().cloned());
            for secret in secrets {
                assert!(
                    !readable.to_string().contains(&secret),
                    "case {case:?}: expected {secret:?} to be readable only by this service, \
                     got it in {readable}"
                );
            }
            // The signature covers the header and the claim set as the token carries them,
            // so a claim set swapped for another token's is not a token any more.
            let other = seal_chat_token(&session("carol", &[], &[]))
                .unwrap_or_else(|| panic!("case {case:?}: sealing must answer a token"));
            let other_claims: Vec<&str> = other.split('.').collect();
            let spliced = format!("{}.{}.{}", parts[0], other_claims[1], parts[2]);
            assert!(
                chat_token_claims(&spliced).is_none(),
                "case {case:?}: a token carrying another token's claim set must carry no \
                 session, got one from {spliced}"
            );
        }
    }

    #[test]
    fn a_value_this_process_did_not_seal_carries_no_session() {
        let claims = session("alice", &[], &[]);
        let token = seal_chat_token(&claims).unwrap_or_else(|| panic!("sealing answers a token"));
        // Rows differ in HOW the value is not a token: no parts at all, too few or too many
        // parts, a header this build did not write, a claim set carrying no sealed session or
        // one too short to be an envelope, and material whose signature or tag does not hold.
        let parts: Vec<String> = token.split('.').map(str::to_string).collect();
        let rejoined = |parts: &[String]| parts.join(".");
        let signed = |parts: &[String]| -> String {
            // Re-sign a doctored header and claim set, so the row tests the rule under test
            // rather than only the signature check.
            let signing_input = format!("{}.{}", parts[0], parts[1]);
            let signature = ::ring::hmac::sign(
                &::ring::hmac::Key::new(::ring::hmac::HMAC_SHA256, chat_token_signing_secret()),
                signing_input.as_bytes(),
            );
            format!(
                "{signing_input}.{}",
                ::service_common::jwt::encode_base64url(signature.as_ref())
            )
        };
        let claim_set = |member: &str, value: &str| -> String {
            let mut claims = ::serde_json::Map::new();
            claims.insert(
                member.to_string(),
                ::serde_json::Value::String(value.to_string()),
            );
            ::service_common::jwt::encode_base64url(
                ::serde_json::Value::Object(claims).to_string().as_bytes(),
            )
        };
        let mut tampered_tail = token.clone();
        tampered_tail.pop();
        let mut other_header = parts.clone();
        other_header[0] = ::service_common::jwt::encode_base64url(br#"{"alg":"none","typ":"JWT"}"#);
        let mut flipped_claims = parts.clone();
        flipped_claims[1] = format!(
            "{}{}",
            if parts[1].starts_with('A') { 'B' } else { 'A' },
            &parts[1][1..]
        );
        let mut another_claim = parts.clone();
        another_claim[1] = claim_set("other", "material");
        let mut envelope_too_short = parts.clone();
        envelope_too_short[1] = claim_set(
            CHAT_TOKEN_SESSION_CLAIM,
            &::service_common::jwt::encode_base64url(&[0_u8; 8]),
        );
        // A claim set carrying ANOTHER token's sealed session beside this one's readable
        // claims, re-signed, so what refuses it is the binding between the two.
        let read_claim_set = |token: &str| -> ::serde_json::Value {
            let part = token.split('.').nth(1).unwrap_or_default();
            ::serde_json::from_slice(
                &::service_common::jwt::decode_base64url(part).unwrap_or_default(),
            )
            .unwrap_or(::serde_json::Value::Null)
        };
        let other = seal_chat_token(&claims).unwrap_or_else(|| panic!("sealing answers a token"));
        let mut spliced_set = read_claim_set(&token);
        spliced_set[CHAT_TOKEN_SESSION_CLAIM] =
            read_claim_set(&other)[CHAT_TOKEN_SESSION_CLAIM].clone();
        let mut spliced_session = parts.clone();
        spliced_session[1] =
            ::service_common::jwt::encode_base64url(spliced_set.to_string().as_bytes());
        let rows = vec![
            ("not a serialized token at all", "not a token".to_string()),
            ("the empty string", String::new()),
            ("the parts in one unsegmented run", parts.concat()),
            ("too few parts", rejoined(&parts[..parts.len() - 1])),
            (
                "an extra part",
                format!("{token}.{}", ::service_common::jwt::encode_base64url(b"more")),
            ),
            ("a header this build did not write", signed(&other_header)),
            ("a claim set carrying no sealed session", signed(&another_claim)),
            (
                "a sealed session too short to be an envelope",
                signed(&envelope_too_short),
            ),
            (
                "another token's sealed session beside these claims",
                signed(&spliced_session),
            ),
            ("a truncated signature", tampered_tail),
            ("a flipped character in the claim set", rejoined(&flipped_claims)),
        ];

        for (case, value) in rows {
            let actual = chat_token_claims(&value);
            assert!(
                actual.is_none(),
                "case {case:?}: expected no session, got {actual:?}"
            );
        }
        assert!(
            chat_token_claims(&token).is_some(),
            "case the token as sealed: it must still carry its session"
        );
    }

    #[test]
    fn a_mint_never_answers_a_token_the_store_already_holds() {
        let claims = session("alice", &[], &[]);
        let mut held = BTreeMap::new();
        for _ in 0..16 {
            let token = fresh_chat_token(&claims, &held)
                .unwrap_or_else(|| panic!("a mint answers while the store has room"));
            assert!(
                !held.contains_key(&token),
                "case a repeated mint: token {token} was issued twice"
            );
            held.insert(
                token.clone(),
                ChatToken {
                    token,
                    session: claims.clone(),
                },
            );
        }
    }
}
