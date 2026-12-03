// SPDX-License-Identifier: CC0-1.0

//! What the bytes of a submitted media block ARE, against what the request
//! DECLARED them to be.
//!
//! # The rule this module implements
//!
//! A content block that carries media declares the format those bytes are in —
//! an image block's `format`, an Anthropic-style source's `media_type` — and the
//! model reads the bytes themselves, so the declaration has to agree with them.
//! Where it does not, Amazon Bedrock refuses the invocation rather than answering
//! about a picture it never decoded, naming both types it compared
//! ([`mismatch_message`]): the MIME type sniffed from the supplied bytes and the
//! one the declared format implies.
//!
//! The type of the bytes is read from the bytes' own leading signature by the
//! `infer` crate, which matches each format's published magic number rather than
//! guessing from a name; bytes that announce no binary format at all and read as
//! text are text ([`TEXT_MIME`]), and bytes that are neither are reported as
//! unnamed binary. Nothing here is derived from the request's words.
//!
//! WHERE IT IS REPORTED is the reporting surface's decision, not this module's: a
//! unary invoke answers the modelled `ValidationException`, and a streaming one —
//! whose response has already begun — ends its event stream with the
//! `validationException` member of its own output union, which is how a model-side
//! failure reaches a client that is already reading frames.
//!
//! The work is bounded: at most [`MAX_MEDIA_BLOCKS`] blocks of one body are read,
//! at most [`SNIFFED_BASE64_CHARACTERS`] characters of each one's payload are
//! decoded — a format's signature is in its first bytes, so nothing is gained by
//! decoding more of a caller-sized payload — and the walk that finds them is
//! bounded in depth by [`super::MAX_DOCUMENT_DEPTH`], as every other walk over a
//! caller-supplied document of this service is.

use base64::Engine as _;

/// The MIME type bytes that carry no binary signature and read as text are.
pub const TEXT_MIME: &str = "text/plain";

/// The MIME type of bytes that announce no format and do not read as text.
pub const BINARY_MIME: &str = ::service_common::web_media_type::GENERIC_MEDIA_TYPE;

/// The most media blocks of one request body this plane reads.
///
/// The EMULATOR's bound on the work one request can be made to do: every block is
/// sniffed once, so the cost of the stage is fixed here rather than by how many
/// blocks a caller sends.
pub const MAX_MEDIA_BLOCKS: usize = 64;

/// The most base64 characters of one payload that are decoded to sniff it.
///
/// A format announces itself in its leading bytes, so the prefix decides the type;
/// the rest of a caller-sized payload is never decoded.
pub const SNIFFED_BASE64_CHARACTERS: usize = 4096;

/// The media kind whose declared format IS the MIME subtype of its bytes: an image
/// block.
///
/// The modelled `ImageBlock` of this service's own content block — whose native
/// counterpart the Converse-shaped invoke bodies carry under the same member name
/// — declares its format as one of `ImageFormat`'s values
/// (`smithy_query(query="shape",shape="ImageFormat")`, which
/// `crate::ops::types::IMAGE_FORMAT_VALUES` carries), and each of those is the
/// registered subtype of the `image` type: `png` under an image block is
/// `image/png`.
///
/// No other kind is read here. A document's declared format (`txt`, `csv`, `md`)
/// and a video container's (`mov`) are names whose registered media type is
/// spelled differently from the format, so comparing the two would report a
/// mismatch between two spellings of one type rather than a mislabelled payload.
const IMAGE_BLOCK_MEMBER: &str = "image";

/// The MIME type an image block declaring `format` says its bytes are in, or
/// `None` for a block of another kind or a format the model's own `ImageFormat`
/// does not declare.
#[must_use]
pub fn declared_mime(kind: &str, format: &str) -> Option<String> {
    let format = format.to_ascii_lowercase();
    (kind == IMAGE_BLOCK_MEMBER
        && crate::ops::types::IMAGE_FORMAT_VALUES.contains(&format.as_str()))
    .then(|| format!("{IMAGE_BLOCK_MEMBER}/{format}"))
}

/// The MIME type `bytes` announce in their own leading bytes.
///
/// Read with the `infer` crate, which matches each format's published signature.
/// Bytes carrying no such signature are text where they read as text and unnamed
/// binary otherwise, so every payload is reported as some type and none is
/// reported as a format it is not.
#[must_use]
pub fn detected_mime(bytes: &[u8]) -> String {
    if let Some(kind) = ::infer::get(bytes) {
        return kind.mime_type().to_string();
    }
    if reads_as_text(bytes) {
        return TEXT_MIME.to_string();
    }
    BINARY_MIME.to_string()
}

/// Whether `bytes` read as text: printable characters and ordinary whitespace, and
/// nothing else.
///
/// Decided over the prefix that was decoded, so it is the same question for a long
/// payload as for a short one. Empty bytes announce nothing and are not text.
fn reads_as_text(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && ::std::str::from_utf8(bytes).is_ok_and(|text| {
            text.chars()
                .all(|c| !c.is_control() || c == '\n' || c == '\r' || c == '\t')
        })
}

/// The sentence Amazon Bedrock refuses a media block whose bytes are not of the
/// type it declared with.
///
/// Fixed text — `The detected file MIME type `, ` does not match the expected type
/// ` and the closing `. Reformat your input and try again.` — around the two types
/// it compared: the one sniffed from the supplied bytes and the one the declared
/// format implies.
#[must_use]
pub fn mismatch_message(detected: &str, declared: &str) -> String {
    format!(
        "The detected file MIME type {detected} does not match the expected type {declared}. \
         Reformat your input and try again."
    )
}

/// The refusal `body` earns for the first media block whose bytes are not of the
/// type the block declared, or `None` when every block it carries agrees with its
/// own declaration.
///
/// `body` is the invoked provider's own request object, which is where a native
/// invocation carries its media. Both spellings the families publish are read: a
/// Converse-shaped block naming its media kind and `format` with the bytes under
/// `source.bytes`, and an Anthropic-style source naming a `media_type` with the
/// bytes under `data`. A block whose payload is not base64 at all, or that
/// declares no format, declares nothing to disagree with and is passed over —
/// what a body must CARRY is the request schema's question
/// ([`super::body_schema`]).
#[must_use]
pub fn violation(body: &serde_json::Value) -> Option<String> {
    let mut read = 0usize;
    declared_media(body, 0, &mut read)
        .into_iter()
        .find_map(|(declared, bytes)| {
            let detected = detected_mime(&bytes);
            (!detected.eq_ignore_ascii_case(&declared))
                .then(|| mismatch_message(&detected, &declared))
        })
}

/// Every media block `value` carries, as (the MIME type it declared, the prefix of
/// its decoded bytes), walking at most [`MAX_MEDIA_BLOCKS`] of them and no deeper
/// than [`super::MAX_DOCUMENT_DEPTH`].
fn declared_media(
    value: &serde_json::Value,
    depth: usize,
    read: &mut usize,
) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    if depth > super::MAX_DOCUMENT_DEPTH {
        return found;
    }
    match value {
        serde_json::Value::Object(members) => {
            for (name, member) in members {
                if *read >= MAX_MEDIA_BLOCKS {
                    break;
                }
                // A Converse-shaped media block: the member names the kind, and
                // the block itself declares the format and carries the bytes.
                if let Some(declared) = member
                    .get("format")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|format| declared_mime(name, format))
                {
                    if let Some(bytes) = sniffable_payload(member.pointer("/source/bytes")) {
                        *read += 1;
                        found.push((declared, bytes));
                        continue;
                    }
                }
                found.extend(declared_media(member, depth + 1, read));
            }
            // An Anthropic-style source, which names the media type itself.
            if let (Some(declared), Some(bytes)) = (
                members.get("media_type").and_then(serde_json::Value::as_str),
                sniffable_payload(members.get("data")),
            ) {
                if *read < MAX_MEDIA_BLOCKS {
                    *read += 1;
                    found.push((declared.to_ascii_lowercase(), bytes));
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                if *read >= MAX_MEDIA_BLOCKS {
                    break;
                }
                found.extend(declared_media(item, depth + 1, read));
            }
        }
        _ => {}
    }
    found
}

/// The prefix of the bytes `value` carries as base64, or `None` when it carries no
/// base64 payload at all.
fn sniffable_payload(value: Option<&serde_json::Value>) -> Option<Vec<u8>> {
    let encoded = value?.as_str()?;
    // Decoded on a four-character boundary, so the prefix is decodable on its own
    // however long the payload is; a payload shorter than one group is decoded
    // whole, which is also what tells a value that is not base64 at all from one
    // that is.
    let characters = encoded.len().min(SNIFFED_BASE64_CHARACTERS) / 4 * 4;
    let prefix = match characters {
        0 => encoded,
        taken => encoded.get(..taken)?,
    };
    let bytes = ::base64::engine::general_purpose::STANDARD.decode(prefix).ok()?;
    // Nothing was carried, so nothing announces a type: an empty payload declares
    // no bytes to disagree with the declaration.
    (!bytes.is_empty()).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The leading bytes of a real PNG: the signature the format publishes.
    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

    fn encoded(bytes: &[u8]) -> String {
        ::base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    /// RULE: a media block whose bytes announce another type than the block
    /// declared is refused naming both types, and one whose bytes agree with its
    /// declaration is not.
    #[test]
    fn a_media_block_is_read_against_the_type_it_declared() {
        let png = encoded(&PNG);
        let text = encoded(b"plain words, not pixels");
        // (case, body, the refusal owed)
        let rows: Vec<(&str, serde_json::Value, Option<String>)> = vec![
            (
                "text bytes under an image format",
                serde_json::json!({"messages": [{"role": "user", "content": [
                    {"image": {"format": "png", "source": {"bytes": text.clone()}}},
                ]}]}),
                Some(mismatch_message(TEXT_MIME, "image/png")),
            ),
            (
                "the format the bytes really are",
                serde_json::json!({"messages": [{"role": "user", "content": [
                    {"image": {"format": "png", "source": {"bytes": png.clone()}}},
                ]}]}),
                None,
            ),
            (
                "the same bytes declared as another image format",
                serde_json::json!({"messages": [{"role": "user", "content": [
                    {"image": {"format": "jpeg", "source": {"bytes": png.clone()}}},
                ]}]}),
                Some(mismatch_message("image/png", "image/jpeg")),
            ),
            (
                "an Anthropic-style source naming the media type itself",
                serde_json::json!({"messages": [{"role": "user", "content": [
                    {"type": "image", "source": {
                        "type": "base64", "media_type": "image/png", "data": encoded(b"not pixels"),
                    }},
                ]}]}),
                Some(mismatch_message(TEXT_MIME, "image/png")),
            ),
            (
                "a document block, whose format is not its bytes' subtype",
                serde_json::json!({"messages": [{"role": "user", "content": [
                    {"document": {"format": "txt", "name": "notes", "source": {"bytes": text.clone()}}},
                ]}]}),
                None,
            ),
            (
                "a body carrying no media at all",
                serde_json::json!({"messages": [{"role": "user", "content": [{"text": "Hi."}]}]}),
                None,
            ),
            (
                "a block whose payload is not base64",
                serde_json::json!({"messages": [{"role": "user", "content": [
                    {"image": {"format": "png", "source": {"bytes": "!!!"}}},
                ]}]}),
                None,
            ),
        ];
        for (case, body, expected) in rows {
            let actual = violation(&body);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the type of a payload is read from its own leading bytes — the
    /// published signature where it has one, text where it reads as text, and
    /// unnamed binary otherwise.
    #[test]
    fn the_type_of_a_payload_is_read_from_its_own_bytes() {
        // (case, bytes, the type owed)
        let rows: Vec<(&str, Vec<u8>, &str)> = vec![
            ("a PNG signature", PNG.to_vec(), "image/png"),
            ("ASCII text", b"plain words, not pixels".to_vec(), TEXT_MIME),
            ("UTF-8 text", "Übersetze: 木星".as_bytes().to_vec(), TEXT_MIME),
            ("bytes of no format", vec![0x00, 0x01, 0x02, 0x03], BINARY_MIME),
            ("no bytes at all", Vec::new(), BINARY_MIME),
        ];
        for (case, bytes, expected) in rows {
            let actual = detected_mime(&bytes);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
