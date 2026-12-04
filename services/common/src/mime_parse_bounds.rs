// SPDX-License-Identifier: CC0-1.0

//! The bound a caller's MIME tree is held to BEFORE anything parses it, for every service that
//! reads a raw RFC 5322 / MIME message.
//!
//! Parsing a MIME tree descends once per nesting level — `mailparse::parse_mail` builds
//! `ParsedMail::subparts` by recursive descent — and the nesting is the SENDER's to choose, so
//! the depth of that descent is caller-chosen too: a message nesting deeply enough exhausts the
//! stack of whatever thread parses it, which ends the PROCESS rather than the request, and a
//! stack overflow is not a panic anything can contain. Bounding the SIZE of the message does not
//! bound its depth: one level of nesting costs a few tens of bytes, so a small message can
//! declare thousands of them.
//!
//! What stands between the two is this module: the containers a message DECLARES are counted on
//! the bytes, linearly, with no recursion at all ([`multipart_containers`]), and a caller that
//! holds the answer decides what to do with a message past its own ceiling
//! ([`within_container_bound`]) — refuse it where there is still somebody to refuse, or read it
//! as a malformed document where the message has already been accepted.
//!
//! The count is an UPPER bound on the descent: every container it missed would be a level the
//! descent could take unbidden, which is why a field this emulator cannot read at all is counted
//! on its raw bytes rather than skipped ([`multipart_declarations`]).
//!
//! Services still carrying their own copy of this reading: none — the copy the SES crate carried
//! (`services/service-com-amazonaws-ses-simpleemailservice/src/state/mime_bounds.rs`) is now a
//! thin view of this module, holding only that service's own ceilings. Nothing new inlines the
//! rule again — call this module.

/// The media type every MIME container carries, which is what one level of nesting costs a
/// message: `Content-Type: multipart/<subtype>; boundary=…`.
const MULTIPART_MEDIA_TYPE: &[u8] = b"multipart/";

/// The header field a part's media type is declared in, which is the only place a media type
/// DECLARES anything: the same bytes in a body are prose.
const CONTENT_TYPE_FIELD_NAME: &[u8] = b"content-type";

/// Whether `data` declares no more MIME containers than `max_containers`, which is the ceiling
/// the CALLING service chooses for the descent a parser may take over it.
///
/// Read on the BYTES, so nothing recursive runs before the answer is known.
#[must_use]
pub fn within_container_bound(data: &[u8], max_containers: usize) -> bool {
    multipart_containers(data) <= max_containers
}

/// How many `multipart` containers the raw message DECLARES.
///
/// Counted on the BYTES, before the message is parsed: parsing a MIME tree descends once per
/// nesting level, and each level is one part declaring a `multipart` media type in its own
/// `Content-Type` field, so this count is what stands between a sender's chosen nesting and the
/// depth of that descent.
///
/// Only a `Content-Type` field DECLARES a media type, so only those fields are counted — the
/// same bytes in a body are prose, and a message that merely discusses MIME is not a deeply
/// nested one. A field value may be folded over several lines (RFC 5322), so a continuation
/// line, which opens with white space, stays inside the field it continues and is read as part
/// of it. The scan is linear in the bytes, and allocates one field at a time.
#[must_use]
pub fn multipart_containers(data: &[u8]) -> usize {
    let mut found = 0;
    // The `Content-Type` field currently being collected, folded lines included, and `None`
    // while the scan is not inside one.
    let mut field: Option<Vec<u8>> = None;
    for line in data.split(|byte| *byte == b'\n') {
        // A line of a `CRLF`-delimited message keeps its carriage return when split on the line
        // feed alone; it is part of the ending, not the field.
        let line = match line.split_last() {
            Some((last, rest)) if *last == b'\r' => rest,
            _ => line,
        };
        let continuation = line
            .first()
            .is_some_and(|byte| matches!(byte, b' ' | b'\t'));
        if continuation {
            if let Some(collected) = field.as_mut() {
                collected.push(b'\n');
                collected.extend_from_slice(line);
            }
            continue;
        }
        // Any line that is not a continuation ends the field before it.
        if let Some(collected) = field.take() {
            found += multipart_declarations(&collected);
        }
        if opens_content_type_field(line) {
            field = Some(line.to_vec());
        }
    }
    if let Some(collected) = field {
        found += multipart_declarations(&collected);
    }
    found
}

/// How many `multipart` media types ONE `Content-Type` field declares.
///
/// Read through the same decoding the MIME reader applies, rather than off the raw bytes:
/// `mailparse::parse_header` unfolds the field and decodes the RFC 2047 encoded words in its
/// value, so a media type a caller wrote as an encoded word is counted here exactly as the
/// parser will read it. A field this emulator cannot read at all is counted on its raw bytes
/// instead, because this count must never report FEWER containers than the parser may descend
/// into.
fn multipart_declarations(field: &[u8]) -> usize {
    match ::mailparse::parse_header(field) {
        Ok((header, _)) => {
            occurrences_ignore_ascii_case(header.get_value().as_bytes(), MULTIPART_MEDIA_TYPE)
        }
        Err(_) => occurrences_ignore_ascii_case(field, MULTIPART_MEDIA_TYPE),
    }
}

/// Whether `line` opens the header field named `Content-Type`.
///
/// A field name is the text before the first colon, and it "is case-insensitive" (RFC 5322);
/// white space around it is not part of the name, which is how a reader of the message takes it,
/// so `Content-Type :` names the same field as `content-type:`. A field NAME carries no RFC 2047
/// encoded word — encoded words occur in field VALUES — so the name is decided on the raw bytes.
fn opens_content_type_field(line: &[u8]) -> bool {
    line.iter()
        .position(|byte| *byte == b':')
        .and_then(|colon| line.get(..colon))
        .is_some_and(|name| {
            let name = name
                .iter()
                .position(|byte| !byte.is_ascii_whitespace())
                .map_or(&[][..], |first| name.get(first..).unwrap_or_default());
            let name = name
                .iter()
                .rposition(|byte| !byte.is_ascii_whitespace())
                .map_or(&[][..], |last| name.get(..=last).unwrap_or_default());
            name.eq_ignore_ascii_case(CONTENT_TYPE_FIELD_NAME)
        })
}

/// How many times `needle` occurs in `line`, however either is cased.
fn occurrences_ignore_ascii_case(line: &[u8], needle: &[u8]) -> usize {
    let mut found = 0;
    let mut at = 0usize;
    while let Some(window) = line.get(at..at.saturating_add(needle.len())) {
        if window.eq_ignore_ascii_case(needle) {
            found += 1;
            at += needle.len();
        } else {
            at += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the count is the number of `multipart` media types the message's `Content-Type`
    /// FIELDS declare — one per level of nesting a parser may descend — and nothing else in the
    /// message is counted.
    #[test]
    fn only_content_type_fields_declare_a_container() {
        let rows: Vec<(&str, Vec<u8>, usize)> = vec![
            ("a message with no fields at all", b"".to_vec(), 0),
            (
                "a single-part message",
                b"Content-Type: text/plain\r\n\r\nhello\r\n".to_vec(),
                0,
            ),
            (
                "one container",
                b"Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n\r\nhi\r\n--b--\r\n"
                    .to_vec(),
                1,
            ),
            (
                "a container declared in another case, with white space before the colon",
                b"content-TYPE : Multipart/Alternative; boundary=b\r\n\r\n".to_vec(),
                1,
            ),
            (
                "a container whose field value is folded over two lines",
                b"Content-Type: multipart/mixed;\r\n boundary=b\r\n\r\n".to_vec(),
                1,
            ),
            (
                "two nested containers",
                b"Content-Type: multipart/mixed; boundary=a\r\n\r\n--a\r\nContent-Type: \
                  multipart/alternative; boundary=b\r\n\r\n--b--\r\n--a--\r\n"
                    .to_vec(),
                2,
            ),
            (
                "a body that merely discusses multipart/ documents",
                b"Content-Type: text/plain\r\n\r\nmultipart/mixed multipart/alternative\r\n"
                    .to_vec(),
                0,
            ),
            (
                "a line that is not a field at all",
                b"multipart/mixed\r\n".to_vec(),
                0,
            ),
        ];
        for (case, data, expected) in rows {
            let counted = multipart_containers(&data);
            assert_eq!(
                counted, expected,
                "case {case:?}: expected {expected} declared container(s), got {counted}"
            );
        }
    }

    /// RULE: a message is within a caller's bound exactly while it declares no more containers
    /// than that bound, so the ceiling is the calling service's to choose.
    #[test]
    fn a_message_is_within_the_bound_until_it_declares_more_containers_than_it_allows() {
        let nested: Vec<u8> = (0..8)
            .map(|level| format!("Content-Type: multipart/mixed; boundary=b{level}\r\n"))
            .collect::<String>()
            .into_bytes();
        for (case, bound, expected) in [
            ("a bound below the declared nesting", 4, false),
            ("a bound exactly at it", 8, true),
            ("a bound above it", 16, true),
        ] {
            let within = within_container_bound(&nested, bound);
            assert_eq!(
                within, expected,
                "case {case:?}: expected within_container_bound == {expected} for a message \
                 declaring {} container(s), got {within}",
                multipart_containers(&nested)
            );
        }
    }
}
