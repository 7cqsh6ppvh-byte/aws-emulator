// SPDX-License-Identifier: CC0-1.0

//! Whether an invocation's payload is the JSON an invocation carries, and WHY a payload
//! that is not is refused.
//!
//! Every operation that takes an event — `Invoke`, `InvokeAsync`,
//! `InvokeWithResponseStream` — documents its payload as "The JSON that you want to provide
//! to your Lambda function as input", so a payload that is not JSON never reaches a
//! function and is refused with the modelled `InvalidRequestContentException`.
//!
//! The refusal carries the parse DIAGNOSTIC, not just the fact of the failure: it is the
//! only part of the answer that tells a caller which byte of its event to fix. The READINGS
//! it is built from — the unquoted word a parse stopped on where a value belongs, the
//! character or the end of input it stopped on otherwise together with what was expected
//! there, the position it stopped at, and the mark of the container it was still inside —
//! are the tree's shared ones ([`::service_common::json_parse_fault`]), taken from the parse
//! that actually ran, so this service and every other one handed the same payload cannot
//! disagree about where it went wrong. A fault class worded wrongly is corrected THERE, for
//! every service that quotes it.
//!
//! What is this service's own is the frame: the payload is a document INSIDE the request
//! body, so the diagnostic is prefixed twice — once for the body
//! ([`REQUEST_BODY_PREFIX`]) and once for the payload in it ([`PAYLOAD_PREFIX`]) — and the
//! clause for the position the parse ended at follows the sentence, with the payload's own
//! source WITHHELD: an event is the caller's and none of it is echoed back. The words the
//! clause for a VALUE position is framed in are this service's own too: its parser states
//! `expected a valid value (…)` where another release of the same parser states
//! `was expecting a valid value (…)`, which is the one wording the shared reading is handed
//! ([`::service_common::json_parse_fault::VALUE_POSITION_EXPECTED`]); the classes a value may
//! begin with, and every other expectation clause, stay the shared ones.
//!
//! A body whose BYTES are not text at all fails before any of that: a JSON reader decodes the
//! bytes it reads as UTF-8 as it goes, so a byte that begins no sequence or continues none is
//! reported as the encoding fault it is — the offending byte named in hexadecimal, at the
//! position the reader stopped on having consumed it ([`invalid_utf8_fault`]) — rather than as a
//! character nobody sent. A payload whose structural fault stands EARLIER in the stream than
//! that byte is still reported as the structural one, because that is where a reader of the
//! stream stops first.
//!
//! That reading is this service's OWN rather than one of the shared ones above, because only
//! this service's document arrives as the BYTES of a request body: every other service quoting
//! these diagnostics takes its document as a string member, already decoded by the protocol,
//! so no byte of one can fail to be text. It is read and worded here, and moves to the shared
//! module the moment a second service takes a document the same way.
//!
//! Two payloads are not that: a body carrying nothing but whitespace stopped on no character
//! at all, so it is reported as holding no content ([`NO_CONTENT`]) and names no position;
//! and a body whose FIRST value is complete carries JSON, so what follows that value is not
//! refused here — the value reaches the runtime, which is where a payload with data after it
//! fails to unmarshal.

use ::service_common::json_parse_fault as fault;

/// The outer prefix: the request body is what could not be parsed.
const REQUEST_BODY_PREFIX: &str = "Could not parse request body into json";

/// The inner prefix: the payload INSIDE that body is what could not be parsed.
const PAYLOAD_PREFIX: &str = "Could not parse payload into json";

/// What a payload holding no JSON content at all is refused with: a body that is there and
/// carries nothing to read is reported as holding no content, with no position of its own —
/// there is no character the parse stopped on, because there was no value to start.
const NO_CONTENT: &str = "No payload content found";

/// How a body carrying a byte that begins no sequence a reader of it decodes is reported, with
/// that byte's own hexadecimal following it.
///
/// A JSON reader reads BYTES and decodes them as UTF-8 as it goes, so such a byte is a fault
/// of the encoding and not of the document's structure: the reader names the byte it stopped
/// on rather than a character, because no character was decoded.
const INVALID_START_BYTE: &str = "Invalid UTF-8 start byte 0x";

/// The same for a byte that does not CONTINUE a sequence a leading byte began, which is the
/// other half of the encoding fault: the leading byte was one the reader dispatches on and the
/// byte after it was not one that may follow it.
const INVALID_MIDDLE_BYTE: &str = "Invalid UTF-8 middle byte 0x";

/// The message an invocation payload that is not JSON is refused with, or `None` when the
/// payload IS JSON — and for an EMPTY payload, which is the documented no-event invocation
/// rather than a body with nothing in it.
///
/// What is refused is a payload no JSON VALUE can be read out of. A payload that begins with
/// a complete value and carries something after it is NOT refused here: the value reaches the
/// RUNTIME, and it is the runtime that fails to unmarshal what follows it
/// (`crate::state::execution::bootstrap`), so refusing it to the caller would answer a client
/// with the error of a different layer.
#[must_use]
pub fn unparseable_payload_message(payload: &[u8]) -> Option<String> {
    if payload.is_empty() {
        return None;
    }
    // The FIRST value of the payload, which is what decides whether the body carries JSON at
    // all: a stream reader stops at the end of that value instead of requiring the payload to
    // end there, and answers that there is no value at all for a body made of whitespace.
    let read = ::serde_json::Deserializer::from_slice(payload)
        .into_iter::<::serde_json::Value>()
        .next();
    let error = match read {
        // A complete first value: the payload carries JSON, so it is handed on whatever
        // follows it.
        Some(Ok(_)) => return None,
        Some(Err(error)) => error,
        // No value at all, which is a body holding nothing but the whitespace JSON allows
        // between its tokens: there is no character the parse stopped on to report.
        None => {
            return Some(format!(
                "{REQUEST_BODY_PREFIX}: {PAYLOAD_PREFIX}: {NO_CONTENT}"
            ))
        }
    };
    // The parse reads the payload as text; a byte sequence that is not text at all is no
    // JSON either, and the position it stopped at is stated over the text the reader saw.
    let text = ::std::string::String::from_utf8_lossy(payload);
    // A byte the reader could not DECODE is reported as that, before the structure of the
    // document it was reading: the reader stops where the offending sequence begins, so a
    // payload whose structural fault stands later in the stream is the encoding fault and not
    // the structural one ([`invalid_utf8_fault`]). The two positions are comparable because
    // every byte BEFORE the offending sequence is text the lossy reading left exactly as it
    // was, so a structural fault earlier than it stands at the same offset in both readings.
    if let Some((at, fault)) = invalid_utf8_fault(payload) {
        let structural = fault::byte_offset(&text, error.line(), error.column());
        if structural.is_none_or(|stopped| stopped >= at) {
            return Some(format!("{REQUEST_BODY_PREFIX}: {PAYLOAD_PREFIX}: {fault}"));
        }
    }
    Some(format!(
        "{REQUEST_BODY_PREFIX}: {PAYLOAD_PREFIX}: {}",
        diagnostic(&text, &error)
    ))
}

/// WHERE `payload` stops being the text a reader of it can decode, and HOW that reader reports
/// the byte it stopped on: the offset the fault is READ at — where the offending sequence
/// begins — and the clause naming the offending byte and the position one past it. `None` when
/// the reader decodes every byte, and for a payload that ends in the MIDDLE of a sequence.
///
/// The walk is the READER's own, byte for byte, rather than a decode of the whole payload: a
/// reader reads a leading byte, learns from it how many bytes the sequence has, and stops on
/// the first byte that cannot stand where it stands. So a byte that begins no sequence at all
/// is the fault itself ([`INVALID_START_BYTE`]), and a byte that does not CONTINUE a sequence a
/// leading byte began is the fault one or more bytes further on ([`INVALID_MIDDLE_BYTE`]) —
/// which is why the offset the fault is read at and the byte it names are two readings and not
/// one.
///
/// A sequence the payload ends inside has no invalid byte in it at all: the reader simply ran
/// out of input, which is the structural end-of-input fault of the parse that was reading it
/// and not a byte to name.
///
/// The position the clause names is the one the reader has reached, which is one past the
/// offending byte: a reader reports where it stopped, and it stops having CONSUMED the byte it
/// could not use.
fn invalid_utf8_fault(payload: &[u8]) -> Option<(usize, String)> {
    let mut begins_at = 0;
    while let Some(leading) = payload.get(begins_at).copied() {
        // How many CONTINUATION bytes the sequence this byte begins has, by the reader's own
        // classification of a leading byte ([`continuation_bytes`]).
        let Some(continuations) = continuation_bytes(leading) else {
            return Some(fault(payload, begins_at, begins_at, INVALID_START_BYTE));
        };
        for step in 1..=continuations {
            match payload.get(begins_at + step) {
                // The payload ended inside the sequence: no byte of it is the fault.
                None => return None,
                // A continuation byte, which is every byte of the form `10xxxxxx`.
                Some(byte) if byte & 0xc0 == 0x80 => {}
                Some(_) => {
                    return Some(fault(
                        payload,
                        begins_at,
                        begins_at + step,
                        INVALID_MIDDLE_BYTE,
                    ))
                }
            }
        }
        begins_at += continuations + 1;
    }
    None
}

/// How many CONTINUATION bytes the sequence `leading` begins carries, and `None` for a byte
/// that begins no sequence at all.
///
/// The classification is the READER's, taken from the input-code table a byte-stream JSON
/// reader dispatches a leading byte through: a byte below `0x80` is a character on its own, and
/// `0xC0`–`0xDF`, `0xE0`–`0xEF` and `0xF0`–`0xF7` begin a two-, three- and four-byte sequence.
/// A continuation byte standing where a character begins (`0x80`–`0xBF`) and a byte above the
/// last leading one (`0xF8`–`0xFF`) begin nothing, and those are the two the reader names as an
/// invalid start byte.
///
/// It is deliberately LAXER than the encoding's own rule, which is why the standard library's
/// stricter reading cannot stand in for it: the two bytes no character needs (`0xC0`, `0xC1`)
/// and the ones above the last code point (`0xF5`–`0xF7`) are leading bytes to this reader, so
/// what it names for a sequence one of them begins is the byte that failed to CONTINUE that
/// sequence, and the diagnostic this service quotes is the reader's.
fn continuation_bytes(leading: u8) -> Option<usize> {
    match leading {
        0x00..=0x7f => Some(0),
        0xc0..=0xdf => Some(1),
        0xe0..=0xef => Some(2),
        0xf0..=0xf7 => Some(3),
        _ => None,
    }
}

/// One encoding fault of `payload`, as [`invalid_utf8_fault`] answers it: the offset the fault
/// is read at (`begins_at`, where the offending sequence starts), and `clause` naming the byte
/// at `at` and the position one past it on its own line.
fn fault(payload: &[u8], begins_at: usize, at: usize, clause: &str) -> (usize, String) {
    let offender = payload.get(at).copied().unwrap_or_default();
    let before = &payload[..at];
    let line = 1 + before.iter().filter(|byte| **byte == b'\n').count();
    let line_start = before
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    (
        begins_at,
        format!(
            "{clause}{offender:x}{}",
            fault::source_location(line, at - line_start + 2)
        ),
    )
}

/// Where `payload` stopped parsing, in the words this service's refusals quote: the fault,
/// the start marker of a container the payload left open, and the position the parse ended
/// at — each clause reporting its source as redacted.
///
/// `error` is the parse that refused `payload`: call this where that parse failed, and
/// nowhere else.
fn diagnostic(payload: &str, error: &::serde_json::Error) -> String {
    // A payload that stops on an unquoted word where a VALUE belongs is reported by naming
    // that word and the position the WORD starts at, which is what lets a caller whose
    // event was built by templating or concatenation locate the fault; every other fault
    // names the character the parse stopped on, or the end of the input, and the position
    // the parse itself ended at.
    let (reading, line, column) = match fault::unrecognized_token(payload, error) {
        Some((word, line, column)) => (
            format!(
                "Unrecognized token '{word}': was expecting ({})",
                fault::VALUE_CLASSES
            ),
            line,
            column,
        ),
        None => {
            let (line, column) = fault::stopped_at(payload, error);
            (
                fault::unexpected_input_stating(payload, error, fault::VALUE_POSITION_EXPECTED),
                line,
                column,
            )
        }
    };
    let framed = match fault::unclosed_container_start(payload, error) {
        Some((marker_line, marker_column)) => format!(
            "{reading} (start marker at {})",
            fault::location_clause(fault::REDACTED_SOURCE, marker_line, marker_column)
        ),
        None => reading,
    };
    format!("{framed}{}", fault::source_location(line, column))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a payload that is not JSON is refused with the two prefixes, the fault the
    /// parse stopped on and the position it stopped at — and a payload that IS JSON, is
    /// empty, or carries a complete first value is not refused at all.
    ///
    /// The rows span what the rule generalises over: the class of fault (a bare word, a
    /// character no value starts with, a container left open, a string left open, a payload
    /// with no content), where in the payload the fault is (its first value, and inside an
    /// object), which LINE it is on, which the location clause carries beside the
    /// column, and what follows a complete value (more JSON, or data that is none).
    #[test]
    fn a_payload_that_is_not_json_is_refused_with_the_fault_the_parse_stopped_on() {
        let redacted = fault::REDACTED_SOURCE;
        let value_classes = fault::VALUE_CLASSES;
        let cases: &[(&str, &[u8], Option<String>)] = &[
            ("an object", br#"{"k":1}"#, None),
            ("an array", b"[1,2]", None),
            ("a bare number", b"12", None),
            ("a bare keyword", b"null", None),
            ("an empty payload", b"", None),
            ("an object with trailing data", br#"{"k":1}xx"#, None),
            ("an object with a second value after it", br#"{"k":1} {"k":2}"#, None),
            ("a bare number with trailing data", b"12 nope", None),
            (
                "a bare word",
                b"not json",
                Some(format!(
                    "Unrecognized token 'not': was expecting ({value_classes})\n at [Source: \
                     {redacted}; line: 1, column: 1]"
                )),
            ),
            (
                "a character no value starts with",
                b"*",
                Some(format!(
                    "Unexpected character ('*' (code 42)): expected a valid value \
                     ({value_classes})\n at [Source: {redacted}; line: 1, column: 1]"
                )),
            ),
            (
                "a bare word on the third line",
                b"\n\n  not json",
                Some(format!(
                    "Unrecognized token 'not': was expecting ({value_classes})\n at [Source: \
                     {redacted}; line: 3, column: 3]"
                )),
            ),
            (
                "a bare word where a member's value belongs",
                br#"{"k": nope}"#,
                Some(format!(
                    "Unrecognized token 'nope': was expecting ({value_classes})\n at [Source: \
                     {redacted}; line: 1, column: 7]"
                )),
            ),
            (
                "an object left open",
                br#"{"k": 1"#,
                Some(format!(
                    "Unexpected end-of-input: expected close marker for Object (start marker \
                     at [Source: {redacted}; line: 1, column: 1])\n at [Source: {redacted}; \
                     line: 1, column: 8]"
                )),
            ),
            (
                "an array left open inside an object",
                br#"{"k": [1, 2"#,
                Some(format!(
                    "Unexpected end-of-input: expected close marker for Array (start marker \
                     at [Source: {redacted}; line: 1, column: 7])\n at [Source: {redacted}; \
                     line: 1, column: 12]"
                )),
            ),
            (
                "a member whose value never came",
                br#"{"k":"#,
                Some(format!(
                    "Unexpected end-of-input: expected a value\n at [Source: {redacted}; \
                     line: 1, column: 6]"
                )),
            ),
            (
                "a string left open",
                br#""event"#,
                Some(format!(
                    "Unexpected end-of-input: expected close marker for String\n at [Source: \
                     {redacted}; line: 1, column: 7]"
                )),
            ),
            (
                "whitespace and nothing else",
                b"  \n ",
                Some(NO_CONTENT.to_string()),
            ),
            ("a single space", b" ", Some(NO_CONTENT.to_string())),
            (
                "a tab and a carriage return",
                b"\t\r\n",
                Some(NO_CONTENT.to_string()),
            ),
        ];

        let frame = format!("{REQUEST_BODY_PREFIX}: {PAYLOAD_PREFIX}: ");
        for (case, payload, expected) in cases {
            let refused = unparseable_payload_message(payload);
            let stated = refused.as_ref().map(|message| {
                message
                    .strip_prefix(&frame)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: expected the two prefixes, got {message:?}")
                    })
                    .to_string()
            });
            assert_eq!(
                stated.as_deref(),
                expected.as_deref(),
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE: a payload carrying a byte the reader cannot decode is refused by NAMING that byte
    /// in hexadecimal — as the byte that begins no sequence, or as the one that did not
    /// continue the sequence a leading byte began — at the position the reader stopped on
    /// having consumed it.
    ///
    /// The rows span what the rule generalises over: which byte it is (a continuation byte on
    /// its own, one above the last leading byte, the last byte there is), where it stands (the
    /// first byte, inside a string, inside a member name, on a later line), and which class it
    /// falls in — including each width of sequence a leading byte begins, whose own fault is
    /// the byte that failed to continue it.
    #[test]
    fn a_payload_carrying_a_byte_that_is_no_utf8_names_that_byte() {
        let redacted = fault::REDACTED_SOURCE;
        let value_classes = fault::VALUE_CLASSES;
        let cases: &[(&str, &[u8], String)] = &[
            (
                "a byte above the last leading byte, inside a string",
                b"{\"u\": \"\xff\"}",
                format!(
                    "Invalid UTF-8 start byte 0xff\n at [Source: {redacted}; line: 1, column: 9]"
                ),
            ),
            (
                "a continuation byte where a value begins",
                b"\x80",
                format!(
                    "Invalid UTF-8 start byte 0x80\n at [Source: {redacted}; line: 1, column: 2]"
                ),
            ),
            (
                "a two-byte sequence closed instead of continued, inside an array",
                b"[\"\xc0\"]",
                format!(
                    "Invalid UTF-8 middle byte 0x22\n at [Source: {redacted}; line: 1, column: 5]"
                ),
            ),
            (
                "the same, in a member name",
                b"{\"\xc1\": 1}",
                format!(
                    "Invalid UTF-8 middle byte 0x22\n at [Source: {redacted}; line: 1, column: 5]"
                ),
            ),
            (
                "a four-byte sequence closed instead of continued",
                b"{\"u\": \"a\xf5\"}",
                format!(
                    "Invalid UTF-8 middle byte 0x22\n at [Source: {redacted}; line: 1, column: \
                     11]"
                ),
            ),
            (
                "an offending byte on the third line",
                b"{\n\n  \"u\": \"\xff\"}",
                format!(
                    "Invalid UTF-8 start byte 0xff\n at [Source: {redacted}; line: 3, column: 10]"
                ),
            ),
            (
                "a two-byte sequence a letter follows",
                b"{\"u\": \"\xc3A\"}",
                format!(
                    "Invalid UTF-8 middle byte 0x41\n at [Source: {redacted}; line: 1, column: 10]"
                ),
            ),
            (
                "a three-byte sequence whose second continuation is a letter",
                b"{\"u\": \"\xe2\x82A\"}",
                format!(
                    "Invalid UTF-8 middle byte 0x41\n at [Source: {redacted}; line: 1, column: 11]"
                ),
            ),
        ];

        let frame = format!("{REQUEST_BODY_PREFIX}: {PAYLOAD_PREFIX}: ");
        for (case, payload, expected) in cases {
            let refused = unparseable_payload_message(payload);
            let stated = refused
                .as_deref()
                .and_then(|message| message.strip_prefix(&frame))
                .map(str::to_string);
            assert_eq!(
                stated.as_deref(),
                Some(expected.as_str()),
                "case {case:?}: expected {expected:?}, got {refused:?}"
            );
        }

        // No byte of a sequence the payload ENDS inside is invalid: the body simply ran out,
        // which is the structural fault of the reader that was reading the string.
        let truncated = unparseable_payload_message(b"{\"u\": \"\xc3").unwrap_or_default();
        let ran_out = format!(
            "{frame}Unexpected end-of-input: expected close marker for String\n at [Source: \
             {redacted};"
        );
        assert!(
            truncated.starts_with(&ran_out),
            "case \"a sequence the payload ends inside\": expected the end-of-input fault, got \
             {truncated:?}"
        );

        // And a reader that stops on a bare word stops BEFORE the offending byte, so what it
        // reports is the word.
        let earlier = unparseable_payload_message(b"nope \xff");
        let expected = format!(
            "{frame}Unrecognized token 'nope': was expecting ({value_classes})\n at [Source: \
             {redacted}; line: 1, column: 1]"
        );
        assert_eq!(
            earlier.as_deref(),
            Some(expected.as_str()),
            "case \"a structural fault before the offending byte\": expected {expected:?}, got \
             {earlier:?}"
        );
    }
}
