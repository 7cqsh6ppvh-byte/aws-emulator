// SPDX-License-Identifier: CC0-1.0

//! Whether a body that arrived under a media type travels as TEXT in a JSON event document,
//! or has to be base64-encoded to travel at all.
//!
//! A proxy event is a JSON document and a JSON string holds TEXT, so a request body reaches a
//! handler one of two ways: as the exact string the client sent, or base64-encoded with the
//! flag that says so (`isBase64Encoded`). Which of the two is decided by the media type the
//! body ARRIVED under and not by whether the bytes happen to read as text — a form-encoded or
//! binary payload is encoded even when every byte of it is printable, because a handler that
//! branches on the flag has to decode exactly the payloads it would decode at AWS.
//!
//! The catalog lives here because more than one plane of this emulator hands a caller's body
//! to a handler in that format — an API Gateway HTTP api's Lambda proxy integration and a
//! Lambda function URL — and the two must not disagree about which media types are text. What
//! each plane keeps for itself is what a body arriving under NO media type at all means
//! there, which is a fact of that plane's own front door rather than of the media type.

/// The media types whose body travels VERBATIM, beside the whole `text/*` tree and the
/// structured syntaxes written as one of them ([`carries_text`]): the document types a JSON
/// string carries as itself.
pub const TEXT_MEDIA_TYPES: &[&str] = &[
    "application/json",
    "application/xml",
    "application/javascript",
    "application/x-javascript",
];

/// The `+suffix` structured-syntax forms (RFC 6839) of the text types above: a media type
/// whose own syntax IS one of them (`application/vnd.api+json`) is that text type in another
/// name.
const TEXT_STRUCTURED_SUFFIXES: &[&str] = &["+json", "+xml"];

/// Whether a body arriving under the `content-type` field value `content_type` travels as
/// text: the `text/*` tree, one of [`TEXT_MEDIA_TYPES`], or a structured syntax written as one
/// of them.
///
/// The field's PARAMETERS (`; charset=utf-8`) say how the text is spelled rather than whether
/// it is text, so they take no part in the answer, and the comparison is
/// case-insensitive as a media type's own is (RFC 9110 §8.3.1).
#[must_use]
pub fn carries_text(content_type: &str) -> bool {
    let media_type = media_type_of(content_type);
    media_type.starts_with("text/")
        || TEXT_MEDIA_TYPES.contains(&media_type.as_str())
        || TEXT_STRUCTURED_SUFFIXES
            .iter()
            .any(|suffix| media_type.ends_with(suffix))
}

/// The media type a `content-type` field value names: its type and subtype alone, lowercased,
/// with the parameters and the surrounding whitespace dropped.
#[must_use]
pub fn media_type_of(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or(content_type)
        .trim()
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the `text/*` tree, the document types listed here and the structured syntaxes
    /// written as one of them travel as text; every other media type does not — whatever its
    /// bytes read as.
    #[test]
    fn the_text_tree_and_the_document_types_carry_text_and_nothing_else_does() {
        // The rows span what the rule generalises over: the tree, each listed document type,
        // the `+suffix` forms, a parameterised and oddly-cased spelling of a text type, and
        // the media types a form, a binary payload and an unlisted application type carry.
        let cases: &[(&str, &str, bool)] = &[
            ("plain text", "text/plain", true),
            ("a text type nothing lists by name", "text/csv", true),
            ("html", "text/html; charset=utf-8", true),
            ("json", "application/json", true),
            ("json with a parameter and odd case", "Application/JSON; charset=UTF-8", true),
            ("xml", "application/xml", true),
            ("javascript", "application/javascript", true),
            ("the other javascript spelling", "application/x-javascript", true),
            ("a structured json syntax", "application/vnd.api+json", true),
            ("a structured xml syntax", "application/atom+xml", true),
            ("a form", "application/x-www-form-urlencoded", false),
            ("a multipart form", "multipart/form-data; boundary=x", false),
            ("arbitrary bytes", "application/octet-stream", false),
            ("an image", "image/png", false),
            ("protobuf", "application/x-protobuf", false),
            ("the empty field value", "", false),
        ];
        for (case, content_type, expected) in cases {
            let carries = carries_text(content_type);
            assert_eq!(
                carries, *expected,
                "case {case:?}: expected carries_text({content_type:?}) to be {expected}, got \
                 {carries}"
            );
        }
    }

    /// RULE: the media type of a field value is its type and subtype alone, lowercased —
    /// parameters and whitespace are no part of it.
    #[test]
    fn the_media_type_of_a_field_value_drops_its_parameters() {
        let cases: &[(&str, &str, &str)] = &[
            ("a bare type", "application/json", "application/json"),
            ("a parameter", "application/json; charset=utf-8", "application/json"),
            ("leading whitespace", "  text/plain  ", "text/plain"),
            ("mixed case", "TEXT/Plain", "text/plain"),
            ("several parameters", "multipart/form-data; boundary=x; q=1", "multipart/form-data"),
        ];
        for (case, content_type, expected) in cases {
            let media_type = media_type_of(content_type);
            assert_eq!(
                media_type, *expected,
                "case {case:?}: expected {expected:?}, got {media_type:?}"
            );
        }
    }
}
