// SPDX-License-Identifier: CC0-1.0

//! The ENVELOPE an advanced-tier `SecureString`'s value is stored as: a message whose own
//! header carries the data key that encrypted the value, wrapped for the KMS key the put
//! named, so only that key opens the value.
//!
//! Why a second form at all. A standard parameter's value is small enough for KMS to
//! encrypt it directly, so what the store holds for such a version is the ciphertext KMS
//! answered ([`super::seal`]). An ADVANCED parameter's value is larger than a KMS
//! cryptographic operation carries, so the value is encrypted under a data key of its own
//! and only that KEY is handed to KMS: the stored value is the envelope that holds both,
//! and a client reads it with the AWS Encryption SDK rather than with a `kms:Decrypt` of
//! the whole value.
//!
//! The layout is the AWS Encryption SDK's own message format, version 1, which that SDK
//! reads:
//!
//! * a HEADER stating the message version, the message TYPE (customer authenticated
//!   encrypted data, [`MESSAGE_TYPE_CUSTOMER_AUTHENTICATED_ENCRYPTED_DATA`]), the algorithm
//!   suite, a per-message id, the encryption context the message is bound to, the wrapped
//!   data keys and how the body is framed — authenticated by a tag over exactly those
//!   bytes;
//! * a BODY of FRAMES, each frame of the content encrypted on its own under its own
//!   sequence number, the last one marked as final ([`SEQUENCE_NUMBER_END`]).
//!
//! One wrapped data key is written, under the `aws-kms` key provider with the key's own ARN
//! as the provider info, and the wrapping itself is KMS's ([`super::seal`] calls it). The
//! content is encrypted not under that data key but under a key DERIVED from it for this
//! one message ([`derived_key`]), which is what binds the content to the header it arrived
//! in.
//!
//! This module lays the bytes out and performs the content encryption; it chooses no key
//! and holds no key material. The AEAD and the key derivation are `ring`'s AES-256-GCM and
//! HKDF — nothing here implements a cipher or a hash.

use std::collections::HashMap;

use ::ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use ::ring::hkdf::{KeyType, Salt, HKDF_SHA256};
use ::ring::rand::{SecureRandom, SystemRandom};

/// The message format version this envelope is written in, which is its first byte.
const MESSAGE_VERSION: u8 = 1;

/// The message TYPE a version-1 message carries in its second byte: customer
/// authenticated encrypted data, the one type that format defines — the data key is
/// wrapped for the key the caller chose and the header is authenticated.
const MESSAGE_TYPE_CUSTOMER_AUTHENTICATED_ENCRYPTED_DATA: u8 = 0x80;

/// The algorithm suite the content is encrypted under: AES-256-GCM with a 12-byte IV and a
/// 16-byte authentication tag, over a key derived from the data key with HKDF-SHA-256, and
/// with no message signature — so the message carries no footer.
const ALGORITHM_SUITE_ID: u16 = 0x0178;

/// The key provider every data key of this envelope is wrapped by: the KMS key the put
/// named.
const KEY_PROVIDER_ID: &str = "aws-kms";

/// How many data keys one of these messages carries: the value is readable under exactly
/// the key the put named.
const WRAPPED_DATA_KEY_COUNT: u16 = 1;

/// The content type a message whose body is a sequence of FRAMES carries.
const CONTENT_TYPE_FRAMED: u8 = 2;

/// How much content one frame carries, which the header states and every frame but the
/// final one holds exactly.
const FRAME_LENGTH: u32 = 4096;

/// The marker standing in front of the FINAL frame's own sequence number.
const SEQUENCE_NUMBER_END: u32 = 0xFFFF_FFFF;

/// The sequence number the first frame carries; each frame after it is one higher.
const FIRST_FRAME_SEQUENCE_NUMBER: u32 = 1;

/// How many frames one of these messages may carry at most.
///
/// A parameter value is bounded by the advanced tier's own content size limit, which is two
/// frames' worth, so this is well past any value this store holds; it bounds what READING a
/// message can allocate for one that claims more.
const MAX_FRAMES: usize = 64;

/// The reserved field between the content type and the IV length, which carries no value.
const RESERVED: [u8; 4] = [0; 4];

/// AES-GCM's IV length, as the algorithm suite above states it.
const IV_LEN: usize = 12;

/// AES-GCM's authentication tag length, as the algorithm suite above states it.
const TAG_LEN: usize = 16;

/// The per-message identifier length a version-1 message carries.
const MESSAGE_ID_LEN: usize = 16;

/// The data key length AES-256 takes.
pub const DATA_KEY_LEN: usize = 32;

/// The sequence number the HEADER's own authentication is performed under, which its IV is
/// derived from.
const HEADER_SEQUENCE_NUMBER: u32 = 0;

/// The content identifier a REGULAR frame's additional authenticated data states.
const FRAME_AAD_CONTENT: &[u8] = b"AWSKMSEncryptionClient Frame";

/// The content identifier the FINAL frame's additional authenticated data states.
const FINAL_FRAME_AAD_CONTENT: &[u8] = b"AWSKMSEncryptionClient Final Frame";

/// One data key as the envelope carries it: which key wrapped it, and the bytes that
/// wrapping produced.
#[derive(Debug, Clone)]
pub struct WrappedDataKey {
    /// The key provider info, which for the `aws-kms` provider is the key's own ARN.
    pub provider_info: String,
    /// The wrapped data key: the ciphertext the key service answered for it.
    pub encrypted: Vec<u8>,
}

/// A data key for one message, drawn from the system's own randomness.
///
/// `None` when the host's randomness is unavailable, which is what makes an unencryptable
/// value a refusal rather than a value sealed under something predictable.
#[must_use]
pub fn new_data_key() -> Option<[u8; DATA_KEY_LEN]> {
    let mut data_key = [0u8; DATA_KEY_LEN];
    SystemRandom::new().fill(&mut data_key).ok()?;
    Some(data_key)
}

/// `key` as an AES-256-GCM key.
fn cipher(key: &[u8; DATA_KEY_LEN]) -> Option<LessSafeKey> {
    UnboundKey::new(&AES_256_GCM, key)
        .ok()
        .map(LessSafeKey::new)
}

/// How long the key derived for one message is, which is the length AES-256 takes.
struct DerivedKeyLength;

impl KeyType for DerivedKeyLength {
    fn len(&self) -> usize {
        DATA_KEY_LEN
    }
}

/// The key ONE message's content is encrypted under, derived from the data key for that
/// message alone: HKDF over the data key with the algorithm suite followed by the message
/// id as the info, which is how this message format binds a derived key to the message it
/// belongs to. A version-1 message extracts with no salt.
fn derived_key(
    data_key: &[u8; DATA_KEY_LEN],
    message_id: &[u8; MESSAGE_ID_LEN],
) -> Option<[u8; DATA_KEY_LEN]> {
    let suite = ALGORITHM_SUITE_ID.to_be_bytes();
    let info: [&[u8]; 2] = [&suite, message_id];
    let prk = Salt::new(HKDF_SHA256, &[]).extract(data_key);
    let okm = prk.expand(&info, DerivedKeyLength).ok()?;
    let mut derived = [0u8; DATA_KEY_LEN];
    okm.fill(&mut derived).ok()?;
    Some(derived)
}

/// The cipher one message's header and content are authenticated and encrypted under.
fn message_cipher(
    data_key: &[u8; DATA_KEY_LEN],
    message_id: &[u8; MESSAGE_ID_LEN],
) -> Option<LessSafeKey> {
    cipher(&derived_key(data_key, message_id)?)
}

/// The IV the message part at `sequence` is encrypted under: the sequence number in the low
/// four bytes of an otherwise zero IV, which is how this format derives one.
fn iv_of(sequence: u32) -> [u8; IV_LEN] {
    let mut iv = [0u8; IV_LEN];
    iv[IV_LEN - 4..].copy_from_slice(&sequence.to_be_bytes());
    iv
}

/// The encryption context as the header carries it: the number of entries, then each key
/// and value length-prefixed, in key order so one context has one encoding.
fn serialized_context(context: &HashMap<String, String>) -> Option<Vec<u8>> {
    if context.is_empty() {
        return Some(Vec::new());
    }
    let mut entries: Vec<(&str, &str)> = context
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    entries.sort_unstable();
    let mut serialized = Vec::new();
    serialized.extend_from_slice(&u16::try_from(entries.len()).ok()?.to_be_bytes());
    for (key, value) in entries {
        for part in [key, value] {
            push_field(&mut serialized, part.as_bytes())?;
        }
    }
    Some(serialized)
}

/// Append `field` to `into` under its own two-byte length, which is how every
/// variable-length field of this header is written.
fn push_field(into: &mut Vec<u8>, field: &[u8]) -> Option<()> {
    into.extend_from_slice(&u16::try_from(field.len()).ok()?.to_be_bytes());
    into.extend_from_slice(field);
    Some(())
}

/// The additional authenticated data one frame is encrypted under: the message id, the
/// content identifier for the kind of frame it is, the frame's sequence number, and how
/// much content that frame carries.
fn frame_aad(
    message_id: &[u8; MESSAGE_ID_LEN],
    content: &[u8],
    sequence: u32,
    content_length: usize,
) -> Option<Vec<u8>> {
    let mut aad = Vec::with_capacity(MESSAGE_ID_LEN + content.len() + 12);
    aad.extend_from_slice(message_id);
    aad.extend_from_slice(content);
    aad.extend_from_slice(&sequence.to_be_bytes());
    aad.extend_from_slice(&u64::try_from(content_length).ok()?.to_be_bytes());
    Some(aad)
}

/// How many frames a body of `content_length` bytes takes: one per whole frame, plus the
/// final frame that carries the remainder — which is what makes an empty body one frame.
fn frames_needed(content_length: usize, frame_length: usize) -> Option<usize> {
    let whole = content_length.checked_sub(1)?.checked_div(frame_length)?;
    whole.checked_add(1)
}

/// The content identifier the frame at `at` of `frames` frames is authenticated under: the
/// LAST frame of a body is its final frame.
fn frame_content_identifier(at: usize, frames: usize) -> &'static [u8] {
    if at + 1 == frames {
        FINAL_FRAME_AAD_CONTENT
    } else {
        FRAME_AAD_CONTENT
    }
}

/// Write the envelope that holds `plaintext` under `data_key`, with `wrapped` as the one
/// data key a reader can recover it from and `context` as the encryption context both the
/// header and that wrapping are bound to.
///
/// `None` only when a field is longer than its own length prefix can state, the content
/// takes more frames than one of these messages carries ([`MAX_FRAMES`], the same ceiling
/// [`parse`] reads one under, so nothing is ever written that could not be read back), or
/// the AEAD refuses the input — all of which the modelled value bounds already exclude.
#[must_use]
pub fn seal(
    data_key: &[u8; DATA_KEY_LEN],
    wrapped: &WrappedDataKey,
    context: &HashMap<String, String>,
    plaintext: &[u8],
) -> Option<Vec<u8>> {
    let frame_length = usize::try_from(FRAME_LENGTH).ok()?;
    if frames_needed(plaintext.len(), frame_length).is_some_and(|frames| frames > MAX_FRAMES) {
        return None;
    }
    let mut message_id = [0u8; MESSAGE_ID_LEN];
    SystemRandom::new().fill(&mut message_id).ok()?;
    let serialized_context = serialized_context(context)?;

    let mut header = Vec::new();
    header.push(MESSAGE_VERSION);
    header.push(MESSAGE_TYPE_CUSTOMER_AUTHENTICATED_ENCRYPTED_DATA);
    header.extend_from_slice(&ALGORITHM_SUITE_ID.to_be_bytes());
    header.extend_from_slice(&message_id);
    push_field(&mut header, &serialized_context)?;
    header.extend_from_slice(&WRAPPED_DATA_KEY_COUNT.to_be_bytes());
    push_field(&mut header, KEY_PROVIDER_ID.as_bytes())?;
    push_field(&mut header, wrapped.provider_info.as_bytes())?;
    push_field(&mut header, &wrapped.encrypted)?;
    header.push(CONTENT_TYPE_FRAMED);
    header.extend_from_slice(&RESERVED);
    header.push(u8::try_from(IV_LEN).ok()?);
    header.extend_from_slice(&FRAME_LENGTH.to_be_bytes());

    let cipher = message_cipher(data_key, &message_id)?;
    // The header is AUTHENTICATED and not encrypted: an empty plaintext under the header's
    // own IV, with the header bytes as the data authenticated, leaves just the tag.
    let header_iv = iv_of(HEADER_SEQUENCE_NUMBER);
    let mut header_tag: Vec<u8> = Vec::new();
    cipher
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(header_iv),
            Aad::from(header.as_slice()),
            &mut header_tag,
        )
        .ok()?;

    let mut body = Vec::new();
    let mut sequence = FIRST_FRAME_SEQUENCE_NUMBER;
    let mut remaining = plaintext;
    // A regular frame is written only while MORE than one frame's worth is left, so the
    // final frame always carries the remainder — which may be a whole frame, and is empty
    // for an empty value.
    while remaining.len() > frame_length {
        let (frame, rest) = remaining.split_at(frame_length);
        body.extend_from_slice(&sequence.to_be_bytes());
        seal_frame(
            &cipher,
            &message_id,
            FRAME_AAD_CONTENT,
            sequence,
            frame,
            &mut body,
        )?;
        remaining = rest;
        sequence = sequence.checked_add(1)?;
    }
    body.extend_from_slice(&SEQUENCE_NUMBER_END.to_be_bytes());
    body.extend_from_slice(&sequence.to_be_bytes());
    // The final frame states how much content it carries; a regular frame carries the frame
    // length the header already stated.
    let mut final_frame = Vec::new();
    seal_frame(
        &cipher,
        &message_id,
        FINAL_FRAME_AAD_CONTENT,
        sequence,
        remaining,
        &mut final_frame,
    )?;
    let (iv, sealed) = final_frame.split_at(IV_LEN);
    body.extend_from_slice(iv);
    body.extend_from_slice(&u32::try_from(remaining.len()).ok()?.to_be_bytes());
    body.extend_from_slice(sealed);

    let mut message = header;
    message.extend_from_slice(&header_iv);
    message.extend_from_slice(&header_tag);
    message.extend_from_slice(&body);
    Some(message)
}

/// Append one frame's IV and its encrypted content to `into`: the content encrypted under
/// the frame's own sequence number, authenticated by [`frame_aad`].
fn seal_frame(
    cipher: &LessSafeKey,
    message_id: &[u8; MESSAGE_ID_LEN],
    content: &[u8],
    sequence: u32,
    plaintext: &[u8],
    into: &mut Vec<u8>,
) -> Option<()> {
    let iv = iv_of(sequence);
    let aad = frame_aad(message_id, content, sequence, plaintext.len())?;
    let mut sealed = plaintext.to_vec();
    cipher
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(iv),
            Aad::from(aad.as_slice()),
            &mut sealed,
        )
        .ok()?;
    into.extend_from_slice(&iv);
    into.extend_from_slice(&sealed);
    Some(())
}

/// One frame of a message's body, as the bytes carry it.
#[derive(Debug)]
struct Frame {
    /// The frame's own sequence number, which its IV is derived from.
    sequence: u32,
    /// The IV the frame's content was encrypted under.
    iv: [u8; IV_LEN],
    /// How much content the frame carries.
    content_length: usize,
    /// The encrypted content followed by its authentication tag.
    sealed: Vec<u8>,
}

/// One envelope read back off the bytes a version stored.
#[derive(Debug)]
pub struct Envelope {
    /// The header bytes the header's own tag authenticates.
    header: Vec<u8>,
    /// The IV that tag was computed under.
    header_iv: [u8; IV_LEN],
    /// The header's own authentication tag.
    header_tag: Vec<u8>,
    /// The per-message identifier, which every frame's authenticated data states.
    message_id: [u8; MESSAGE_ID_LEN],
    /// The encryption context the header states, as the header carries it.
    context: Vec<u8>,
    /// The one data key this message carries.
    wrapped: WrappedDataKey,
    /// The body's frames, in the order the message carries them.
    frames: Vec<Frame>,
}

impl Envelope {
    /// The one data key this message carries: which key wrapped it, and the wrapping.
    #[must_use]
    pub fn wrapped_data_key(&self) -> &WrappedDataKey {
        &self.wrapped
    }

    /// The content this envelope holds, opened under the key derived from `data_key` for
    /// this message and bound to `context`.
    ///
    /// The ENCRYPTION CONTEXT is a requirement and not a label: a message states the context
    /// it was written for, and a read that expects another one opens nothing — which is what
    /// binds a message to the resource it belongs to rather than to whoever recovered its
    /// data key.
    ///
    /// Every part is authenticated — the header under its own tag and each frame under the
    /// message id, the kind of frame it is, its sequence number and the length it states —
    /// so an envelope whose header or frames have been altered has no content to report
    /// rather than one being reported anyway.
    #[must_use]
    pub fn open(
        &self,
        data_key: &[u8; DATA_KEY_LEN],
        context: &HashMap<String, String>,
    ) -> Option<Vec<u8>> {
        if serialized_context(context)? != self.context {
            return None;
        }
        let cipher = message_cipher(data_key, &self.message_id)?;
        let mut header_tag = self.header_tag.clone();
        cipher
            .open_in_place(
                Nonce::assume_unique_for_key(self.header_iv),
                Aad::from(self.header.as_slice()),
                &mut header_tag,
            )
            .ok()?;
        let mut content = Vec::new();
        for (at, frame) in self.frames.iter().enumerate() {
            let aad = frame_aad(
                &self.message_id,
                frame_content_identifier(at, self.frames.len()),
                frame.sequence,
                frame.content_length,
            )?;
            let mut sealed = frame.sealed.clone();
            let opened = cipher
                .open_in_place(
                    Nonce::assume_unique_for_key(frame.iv),
                    Aad::from(aad.as_slice()),
                    &mut sealed,
                )
                .ok()?;
            if opened.len() != frame.content_length {
                return None;
            }
            content.extend_from_slice(opened);
        }
        Some(content)
    }
}

/// A cursor over the bytes of a message being read, so a field is taken once and a
/// truncated message runs out instead of being read past.
struct Reading<'bytes> {
    bytes: &'bytes [u8],
    at: usize,
}

impl<'bytes> Reading<'bytes> {
    fn new(bytes: &'bytes [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn take(&mut self, length: usize) -> Option<&'bytes [u8]> {
        let end = self.at.checked_add(length)?;
        let taken = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|taken| taken[0])
    }

    fn be_u16(&mut self) -> Option<u16> {
        let taken: [u8; 2] = self.take(2)?.try_into().ok()?;
        Some(u16::from_be_bytes(taken))
    }

    fn be_u32(&mut self) -> Option<u32> {
        let taken: [u8; 4] = self.take(4)?.try_into().ok()?;
        Some(u32::from_be_bytes(taken))
    }

    fn field(&mut self) -> Option<&'bytes [u8]> {
        let length = usize::from(self.be_u16()?);
        self.take(length)
    }
}

/// Read the envelope `bytes` carries, or `None` when the bytes are not one of these
/// messages — which is what lets a read tell an advanced parameter's envelope from the
/// ciphertext a standard parameter's value is stored as, without either form having to be
/// recorded beside the value.
#[must_use]
pub fn parse(bytes: &[u8]) -> Option<Envelope> {
    let mut reading = Reading::new(bytes);
    if reading.byte()? != MESSAGE_VERSION
        || reading.byte()? != MESSAGE_TYPE_CUSTOMER_AUTHENTICATED_ENCRYPTED_DATA
        || reading.be_u16()? != ALGORITHM_SUITE_ID
    {
        return None;
    }
    let message_id: [u8; MESSAGE_ID_LEN] = reading.take(MESSAGE_ID_LEN)?.try_into().ok()?;
    let context = reading.field()?.to_vec();
    if reading.be_u16()? != WRAPPED_DATA_KEY_COUNT {
        return None;
    }
    if reading.field()? != KEY_PROVIDER_ID.as_bytes() {
        return None;
    }
    let provider_info = ::std::str::from_utf8(reading.field()?).ok()?.to_string();
    let encrypted = reading.field()?.to_vec();
    if reading.byte()? != CONTENT_TYPE_FRAMED || reading.take(RESERVED.len())? != RESERVED {
        return None;
    }
    if usize::from(reading.byte()?) != IV_LEN || reading.be_u32()? != FRAME_LENGTH {
        return None;
    }
    // Everything read so far is what the header's own tag authenticates.
    let header = bytes.get(..reading.at)?.to_vec();
    let header_iv: [u8; IV_LEN] = reading.take(IV_LEN)?.try_into().ok()?;
    let header_tag = reading.take(TAG_LEN)?.to_vec();

    let frame_length = usize::try_from(FRAME_LENGTH).ok()?;
    let mut frames: Vec<Frame> = Vec::new();
    loop {
        let marker = reading.be_u32()?;
        let final_frame = marker == SEQUENCE_NUMBER_END;
        let sequence = if final_frame {
            reading.be_u32()?
        } else {
            marker
        };
        // The frames are consecutive from the first, which is what each frame's own IV and
        // authenticated data are derived from.
        let expected = FIRST_FRAME_SEQUENCE_NUMBER.checked_add(u32::try_from(frames.len()).ok()?)?;
        if sequence != expected {
            return None;
        }
        let iv: [u8; IV_LEN] = reading.take(IV_LEN)?.try_into().ok()?;
        let content_length = if final_frame {
            usize::try_from(reading.be_u32()?).ok()?
        } else {
            frame_length
        };
        if content_length > frame_length {
            return None;
        }
        let sealed = reading.take(content_length.checked_add(TAG_LEN)?)?.to_vec();
        frames.push(Frame {
            sequence,
            iv,
            content_length,
            sealed,
        });
        if final_frame {
            break;
        }
        if frames.len() >= MAX_FRAMES {
            return None;
        }
    }
    // This suite signs nothing, so the final frame ends the message.
    if reading.at != bytes.len() {
        return None;
    }
    Some(Envelope {
        header,
        header_iv,
        header_tag,
        message_id,
        context,
        wrapped: WrappedDataKey {
            provider_info,
            encrypted,
        },
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The encryption context one of these messages is bound to, in the test's own words.
    fn a_context() -> HashMap<String, String> {
        HashMap::from([(
            "PARAMETER_ARN".to_string(),
            "arn:aws:ssm:us-west-2:111122223333:parameter/envelope".to_string(),
        )])
    }

    /// RULE: a written envelope states the version-1 message type and round-trips its
    /// content under the data key it was written with, whatever the content is.
    #[test]
    fn an_envelope_states_its_message_type_and_round_trips_its_content() {
        let data_key = new_data_key().expect("the host supplies randomness");
        let wrapped = WrappedDataKey {
            provider_info: "arn:aws:kms:us-west-2:111122223333:key/abc".to_string(),
            encrypted: vec![7u8; 61],
        };
        // The rows span what the layout generalises over: the content's size, including an
        // empty one, one inside a single frame, one exactly a frame long, and ones that take
        // several frames.
        let frame = usize::try_from(FRAME_LENGTH).expect("a frame length is a size");
        let rows: [(&str, Vec<u8>); 6] = [
            ("an empty value", Vec::new()),
            ("one byte", b"x".to_vec()),
            ("a value with no text", vec![0xff, 0x00, 0x80, 0x01]),
            ("a value exactly one frame long", vec![b'k'; frame]),
            ("a value one byte past a frame", vec![b'k'; frame + 1]),
            ("a value over three frames", vec![b'k'; frame * 2 + 7]),
        ];
        for (case, content) in rows {
            let message = seal(&data_key, &wrapped, &a_context(), &content)
                .unwrap_or_else(|| panic!("case {case:?}: the envelope is written"));
            assert_eq!(
                message.first().copied(),
                Some(MESSAGE_VERSION),
                "case {case:?}: expected version {MESSAGE_VERSION}, got {:?}",
                message.first()
            );
            assert_eq!(
                message.get(1).copied(),
                Some(MESSAGE_TYPE_CUSTOMER_AUTHENTICATED_ENCRYPTED_DATA),
                "case {case:?}: expected the version-1 message type, got {:?}",
                message.get(1)
            );
            let parsed = parse(&message)
                .unwrap_or_else(|| panic!("case {case:?}: the envelope reads back"));
            assert_eq!(
                parsed.wrapped_data_key().provider_info,
                wrapped.provider_info,
                "case {case:?}: expected the wrapping key to be named, got {:?}",
                parsed.wrapped_data_key()
            );
            assert_eq!(
                parsed.wrapped_data_key().encrypted,
                wrapped.encrypted,
                "case {case:?}: expected the wrapped data key to read back, got {:?}",
                parsed.wrapped_data_key()
            );
            let opened = parsed
                .open(&data_key, &a_context())
                .unwrap_or_else(|| panic!("case {case:?}: the content opens"));
            assert_eq!(
                opened.len(),
                content.len(),
                "case {case:?}: expected {} bytes of content back, got {}",
                content.len(),
                opened.len()
            );
            assert!(
                opened == content,
                "case {case:?}: expected the content back, got {} bytes that differ",
                opened.len()
            );
        }
    }

    /// RULE, the other side of it: the content opens under NO other data key and under NO
    /// other encryption context, and bytes that are not one of these messages parse as none.
    #[test]
    fn another_key_or_context_opens_nothing_and_foreign_bytes_are_no_envelope() {
        let data_key = new_data_key().expect("the host supplies randomness");
        let other = new_data_key().expect("the host supplies randomness");
        let wrapped = WrappedDataKey {
            provider_info: "arn:aws:kms:us-west-2:111122223333:key/abc".to_string(),
            encrypted: vec![1u8; 61],
        };
        let message =
            seal(&data_key, &wrapped, &a_context(), b"the value").expect("the envelope is written");
        let parsed = parse(&message).expect("the envelope reads back");
        assert!(
            parsed.open(&other, &a_context()).is_none(),
            "case another data key: expected no content to be reported"
        );
        // The rows span the contexts a read can expect that are not the one the message was
        // written for: none at all, another value under the same entry, and an extra entry.
        let rows: [(&str, HashMap<String, String>); 3] = [
            ("no context at all", HashMap::new()),
            (
                "another parameter's ARN",
                HashMap::from([(
                    "PARAMETER_ARN".to_string(),
                    "arn:aws:ssm:us-west-2:111122223333:parameter/other".to_string(),
                )]),
            ),
            ("an extra entry", {
                let mut context = a_context();
                context.insert("OTHER".to_string(), "entry".to_string());
                context
            }),
        ];
        for (case, context) in rows {
            assert!(
                parsed.open(&data_key, &context).is_none(),
                "case {case:?}: expected no content to be reported"
            );
        }

        // The rows span the bytes a read can be handed that are not one of these messages:
        // nothing at all, the key service's own ciphertext envelope (version 1 followed by
        // a key-id length), another message version, a truncation of a real one, and one
        // with a byte appended where this suite ends the message.
        let mut appended = message.clone();
        appended.push(0);
        let rows: [(&str, Vec<u8>); 5] = [
            ("no bytes", Vec::new()),
            ("the key service's own envelope", vec![1, 36, b'a']),
            ("another message version", vec![2, 0x80, 0x01, 0x78]),
            ("a truncated message", message[..message.len() - 1].to_vec()),
            ("a message with trailing bytes", appended),
        ];
        for (case, bytes) in rows {
            assert!(
                parse(&bytes).is_none(),
                "case {case:?}: expected no envelope to be read"
            );
        }
    }

    /// RULE: content that needs more frames than one of these messages carries is not
    /// written at all, so no envelope is produced that [`parse`] would refuse.
    #[test]
    fn content_past_the_frame_ceiling_is_not_written() {
        let data_key = new_data_key().expect("the host supplies randomness");
        let wrapped = WrappedDataKey {
            provider_info: "arn:aws:kms:us-west-2:111122223333:key/abc".to_string(),
            encrypted: vec![3u8; 61],
        };
        let frame = usize::try_from(FRAME_LENGTH).expect("a frame length is a size");
        // The rows sit on the ceiling and one frame past it.
        for (case, length) in [
            ("content filling the last frame it may", frame * MAX_FRAMES),
            ("content one frame past the ceiling", frame * MAX_FRAMES + 1),
        ] {
            let content = vec![b'k'; length];
            let written = seal(&data_key, &wrapped, &a_context(), &content);
            let expected = length <= frame * MAX_FRAMES;
            assert_eq!(
                written.is_some(),
                expected,
                "case {case:?}: expected written={expected} for {length} bytes"
            );
            if let Some(message) = written {
                assert!(
                    parse(&message).is_some(),
                    "case {case:?}: an envelope that was written reads back"
                );
            }
        }
    }
}
