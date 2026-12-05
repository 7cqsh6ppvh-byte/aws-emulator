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
//! storable. Which of the two a header earns follows from WHERE the fault is — in the text as
//! SENT, or in the text it decodes to.
//!
//! The header's own ENCODING is what cannot be read: an escape that names no UTF-8 text, a tag
//! named twice, or a value half that leaves a character LITERAL which the encoding of a tag
//! value never leaves literal ([`leaves_literal_only_what_an_encoded_tag_value_does`]) — none of
//! which any encoder of a tag set produces. The tag's own KEY, on the other hand, is the pair's
//! NAME as it stands, and what the value half DECODES to is that tag's value, so a key or a
//! value the published restrictions refuse is that TAG's fault and not the header's. Reporting
//! an encoding fault for a decoded character would send a caller to re-encode a header it had
//! already encoded correctly, and reporting a tag fault for an unencoded one would send it to
//! change a tag value it never managed to deliver.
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
/// Three conditions, two about each pair's VALUE half and one about the header as a whole:
///
/// 1. the value half is the URL-ENCODED form of text at all: its escapes decode, and the bytes
///    they decode to are UTF-8 (the text having been encoded "as UTF-8 then URLEncoded") —
///    bytes no encoder of text produced are not the encoding of any tag value, so the header is
///    not the URL query string it is declared to be;
/// 2. the value half leaves LITERAL only what that encoding leaves literal
///    ([`leaves_literal_only_what_an_encoded_tag_value_does`]);
/// 3. no tag NAME appears twice, because a query string maps one parameter to one value.
///
/// The NAME half is judged by neither: a pair's name is the tag's KEY as it stands, read out of
/// the header literally, so the published restrictions on a tag are what judge it
/// ([`super::validate_tag_set`]) and a key carrying a character no tag may hold is refused as
/// that TAG. Nor is what the value half DECODES to judged here: that text is the tag's value, so
/// an ESCAPE naming a character no tag may hold, or text longer than a tag may hold, is refused
/// as that tag too — the header encoded it faithfully and what the caller has to change is the
/// tag.
///
/// An EMPTY header carries no pair, which is the empty tag set and is in the grammar.
pub fn inline_tagging_header_is_well_formed(header: &str) -> bool {
    header
        .split('&')
        .filter(|pair| !pair.is_empty())
        .all(|pair| {
            let encoded = pair.split_once('=').map(|(_, value)| value).unwrap_or("");
            leaves_literal_only_what_an_encoded_tag_value_does(encoded)
                && decoded_tag_value(encoded).is_some()
        })
        && names_each_tag_once(header)
}

/// Whether every character the VALUE half `encoded` leaves literal is one the URL-query
/// encoding of a tag value leaves literal.
///
/// A tag value encoded "as UTF-8 then URLEncoded" leaves literal exactly two kinds of
/// character: what the ENCODING itself writes — the `%` that opens an escape, the `+` that
/// stands for a space, and the `=` a query string has already split the parameter at — and the
/// characters a TAG may carry (the published class, [`super::tag_text_is_allowed`]), which an
/// encoder has no reason to escape. Any OTHER character, left literal, was not produced by that
/// encoding at all: such a value half delivers no tag value, and what S3 asks the caller for is
/// the encoding.
///
/// That is what separates a caller who wrote the tag set in another SYNTAX — pairs divided by
/// the `;` the Web's query syntax reserves as its other separator (HTML 4.01 §B.2.2) or by the
/// `,` that divides the members of a header field value (RFC 9110 §5.6.1), a bracket or a brace
/// from some other serialization — from a caller whose tag value really carries such a
/// character, which arrives ESCAPED and is then judged as the tag it decodes to.
fn leaves_literal_only_what_an_encoded_tag_value_does(encoded: &str) -> bool {
    encoded
        .chars()
        .all(|character| ENCODING_CHARACTERS.contains(&character) || tag_character(character))
}

/// The characters the URL-query ENCODING itself writes, which are therefore literal in a value
/// half a tag value was encoded into — see
/// [`leaves_literal_only_what_an_encoded_tag_value_does`]. The `&` that divides the pairs is one
/// of them, though a pair read between two of them carries none.
const ENCODING_CHARACTERS: [char; 3] = ['&', '%', '+'];

/// Whether `character` is one a tag key or value may carry — the published class, asked of one
/// character through the one place it is spelled ([`super::tag_text_is_allowed`]).
fn tag_character(character: char) -> bool {
    let mut text = [0u8; 4];
    super::tag_text_is_allowed(character.encode_utf8(&mut text))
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
        let rows: [(&str, &str, bool); 23] = [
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
            // The `=` beyond the first is one a tag may carry, so a query string's own split at
            // the FIRST one leaves the rest as the value's text.
            ("a second = left literal", "expression=a=b", true),
            ("an escape cut short", "project=two%2", false),
            ("an escape that is not hexadecimal", "project=two%zzwords", false),
            ("the same tag name twice", "project=first&project=second", false),
            // A character the encoding of a tag VALUE never leaves literal: the caller wrote
            // the tag set in another syntax rather than URL-encoding it.
            ("pairs divided by a semicolon", "summary=q3;owner=amy", false),
            ("a semicolon left literal in a value", "summary=q3;q4", false),
            ("pairs divided by a comma", "summary=q3,owner=amy", false),
            ("a bracket in the value", "summary=two[words]", false),
            ("a parenthesis in the value", "summary=quarterly(q3)", false),
            // The pair's NAME is the tag's key as it stands, so a character no tag may carry
            // there is that TAG's fault and says nothing about the header's encoding.
            ("a bracket in the name", "summary[q3]=yes", true),
            // And the same characters in a value, delivered the way an encoder delivers them:
            // the header is the URL query string it is declared to be, so what the escapes
            // decode to is the tag's.
            ("an escaped semicolon", "summary=q3%3Bq4", true),
            ("an escaped bracket", "summary=two%5Bwords%5D", true),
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
