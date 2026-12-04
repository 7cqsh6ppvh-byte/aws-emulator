// SPDX-License-Identifier: CC0-1.0

//! The GRAMMAR the tag set a write delivers IN A HEADER has to be in, and the refusal a
//! header outside it earns.
//!
//! "The tag-set for the object. The tag-set must be encoded as URL Query parameters. (For
//! example, "Key1=Value1")" — `PutObjectRequest$Tagging`, and the same sentence on
//! `CopyObjectRequest$Tagging` and `CreateMultipartUploadRequest$Tagging`. So the header is a
//! URL query string: each `&`-separated pair NAMES a tag and gives its value as URL-ENCODED
//! text, and — being a query string, which maps one parameter to one value — it names each
//! tag once.
//!
//! A header outside that grammar carries no tag set at all, so S3 refuses it for the HEADER:
//! `InvalidArgument` (400) with the sentence that states the grammar
//! ([`INLINE_TAGGING_ENCODING_MESSAGE`]) and the `<ArgumentName>` / `<ArgumentValue>` pair
//! naming the header and echoing it as sent.
//!
//! That is a different fault from a tag set the header DID encode whose own key or value
//! breaks one of the published tag restrictions (`InvalidTag`, [`super::TagSetRejection`]):
//! the first says the caller has to encode the header, the second that a tag in it is not
//! storable. Which of the two a header earns follows from WHERE the fault is: the header's
//! own ENCODING is what cannot be decoded — an escape that names no UTF-8 text, or a tag
//! named twice, neither of which any encoder of a tag set produces — while everything the
//! pairs DECODE to is the tag set, so a key or a value the published restrictions refuse is
//! that TAG's fault and not the header's. Reporting an encoding fault for a character fault
//! would send a caller to re-encode a header it had already encoded correctly.
//!
//! ONE grammar and one reading, so every write that takes a tag set in a header — the object
//! write, the two forms of copy, the multipart initiation and the browser-form upload — judges
//! it alike.

/// The header a write delivers its tag set in, as S3's `InvalidArgument` document names the
/// argument it rejected (`smithy_query(query="operation",operation="PutObject")` reports
/// `Tagging: {httpHeader: "x-amz-tagging"}`).
pub const INLINE_TAGGING_HEADER: &str = "x-amz-tagging";

/// The `<Message>` S3 sends with [`super::INVALID_ARGUMENT_CODE`] for a header outside that
/// grammar.
///
/// Fixed text, naming the header and the whole requirement — encoded as UTF-8, then
/// URL-encoded as query parameters, with no tag name twice — because any one of those is what
/// the caller has to fix; the header as sent travels in the `<ArgumentValue>` of the same
/// document.
pub const INLINE_TAGGING_ENCODING_MESSAGE: &str =
    "The header 'x-amz-tagging' shall be encoded as UTF-8 then URLEncoded URL query parameters \
     without tag name duplicates.";

/// Whether `header` is in the grammar [`INLINE_TAGGING_ENCODING_MESSAGE`] states: a URL query
/// string of UTF-8 text that names no tag twice.
///
/// Two conditions, one about each pair's VALUE half and one about the header as a whole:
///
/// 1. the value is the URL-ENCODED form of text at all: its escapes decode, and the bytes they
///    decode to are UTF-8 (the text having been encoded "as UTF-8 then URLEncoded") — bytes no
///    encoder of text produced are not the encoding of any tag value, so the header is not the
///    URL query string it is declared to be;
/// 2. no tag NAME appears twice, because a query string maps one parameter to one value.
///
/// What the DECODED text says is not judged here, in either half of a pair: a pair's NAME is
/// the tag's KEY as it stands and the text its VALUE decodes to is that tag's VALUE, and the
/// published restrictions on a tag are what judge both ([`super::validate_tag_set`]) — so a
/// key or a value carrying a character no tag may hold, or more characters than one may hold,
/// is refused as that TAG rather than as the header's encoding. The header encoded such a tag
/// faithfully; what the caller has to change is the tag.
///
/// An EMPTY header carries no pair, which is the empty tag set and is in the grammar.
pub fn inline_tagging_header_is_well_formed(header: &str) -> bool {
    header
        .split('&')
        .filter(|pair| !pair.is_empty())
        .all(|pair| {
            let encoded = pair.split_once('=').map(|(_, value)| value).unwrap_or("");
            decoded_tag_value(encoded).is_some()
        })
        && names_each_tag_once(header)
}

/// The text `encoded` is the URL-encoded form of, or `None` when it is not the encoding of any
/// text: an escape that is not a complete `%XX`, and escapes whose bytes are not UTF-8.
///
/// Decoded by the percent-encoding crate this service already reads and writes URL-encoded text
/// with ([`percent_encoding`]), so the grammar judges what a decoder really produces — with the
/// one thing that crate is lenient about asked first: it leaves an incomplete or non-hexadecimal
/// escape as the literal characters it was written with, where such text is no URL-encoded text
/// at all and so no encoding of a tag value.
fn decoded_tag_value(encoded: &str) -> Option<String> {
    if !escapes_are_complete(encoded) {
        return None;
    }
    ::percent_encoding::percent_decode_str(encoded)
        .decode_utf8()
        .ok()
        .map(::std::borrow::Cow::into_owned)
}

/// Whether every `%` of `encoded` opens a complete `%XX` escape — two hexadecimal digits after
/// it, which is the only form a percent-encoded octet is written in.
fn escapes_are_complete(encoded: &str) -> bool {
    let bytes = encoded.as_bytes();
    bytes.iter().enumerate().all(|(at, byte)| {
        *byte != b'%'
            || bytes
                .get(at + 1..at + 3)
                .is_some_and(|escape| escape.iter().all(u8::is_ascii_hexdigit))
    })
}

/// Whether `header` names each tag at most once, read through the same form-urlencoded parse
/// the tag set itself is built by ([`super::tag_set_from_header`]), so the names judged here
/// are the names that would be stored.
fn names_each_tag_once(header: &str) -> bool {
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    ::aws_smithy_schema_server::query::parse_form_urlencoded(header.as_bytes())
        .into_iter()
        .all(|(key, _)| seen.insert(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The grammar admits every header a client encodes as the member's documentation says,
    /// and refuses each way a header can be outside it.
    #[test]
    fn the_header_is_a_url_query_string_of_utf8_naming_each_tag_once() {
        // (case, the header as sent, whether it is in the grammar)
        let rows: [(&str, &str, bool); 16] = [
            ("the example the member's documentation gives", "Key1=Value1", true),
            ("no header text at all", "", true),
            ("several pairs", "zeta=3&alpha=1&middle=2", true),
            ("a pair with no value", "emptied=", true),
            ("a pair with no = at all", "novalue", true),
            ("a plus for a space", "project=two+words", true),
            ("percent escapes", "project=two%20words", true),
            ("escaped reserved characters", "expression=a%20%2B%20b%20%3D%20c%2Fd", true),
            ("an escaped non-ASCII pair", "k%C3%A9y=v%C3%A4lue", true),
            ("punctuation a tag value may carry", "path=logs/2026:01@host", true),
            ("a space, which a tag value may carry", "summary=two words", true),
            // Both halves of a pair are read as the TAG's, so a character no tag may carry
            // says nothing about the header's encoding: such a header encoded its pair
            // faithfully and it is the tag the published restrictions refuse.
            ("a bracket in the name", "summary[q3]=yes", true),
            ("a bracket in the value", "summary=two[words]", true),
            ("an escape cut short", "project=two%2", false),
            ("an escape that is not hexadecimal", "project=two%zzwords", false),
            ("the same tag name twice", "project=first&project=second", false),
        ];
        for (case, header, expected) in rows {
            let actual = inline_tagging_header_is_well_formed(header);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the header {header:?} to be {}, got {actual:?}",
                match expected {
                    true => "in the grammar",
                    false => "outside it",
                }
            );
        }
        // Two escaped cases, on either side of that line: an escape naming a byte that is no
        // UTF-8 sequence is outside the grammar, the text having been encoded as UTF-8 before
        // it was URL-encoded, while an escaped character no tag VALUE may carry is inside it —
        // the escape decodes, so the header is the URL query string it is declared to be, and
        // what the text says is the tag's own fault.
        for (case, header, expected) in [
            (
                "an escape decoding to a byte that is not UTF-8",
                "key=%FF",
                false,
            ),
            (
                "an escaped character no tag value may carry",
                "mood=%F0%9F%98%80",
                true,
            ),
        ] {
            let actual = inline_tagging_header_is_well_formed(header);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the header {header:?} to be {}, got {actual:?}",
                match expected {
                    true => "in the grammar",
                    false => "outside it",
                }
            );
        }
    }
}
