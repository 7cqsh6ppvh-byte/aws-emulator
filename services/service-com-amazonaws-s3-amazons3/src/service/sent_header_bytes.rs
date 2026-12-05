// SPDX-License-Identifier: CC0-1.0

//! The header values the request this service is serving SENT, as the bytes it sent them.
//!
//! A SigV4 signature covers the request AS IT ARRIVED: the canonical request names each
//! header its `SignedHeaders` element lists and states the value that header carried. The
//! ROUTING COPY of a request this service is handed is not that request, in two ways that
//! both fall on headers a signed request signs:
//!
//! * its headers are TEXT, and a header field value is a byte string — "words of \*TEXT MAY
//!   contain characters from character sets other than ISO-8859-1 only when encoded" (RFC
//!   2616, *Message Headers*) — so a `Content-Disposition` naming a file whose name is
//!   written in ISO-8859-1 is in no text copy of the request at all, and reaches this service
//!   as no header;
//! * the `aws-chunked` TRANSFER FRAMING of a streamed write is stripped off that copy before
//!   any operation is reached, which rewrites `content-length` to the payload length, folds
//!   `x-amz-decoded-content-length` away and drops the framing token from
//!   `content-encoding` — three values a streaming SDK write signs, and none of which then
//!   says what the request said.
//!
//! So the one seam this service is handed the request AS IT ARRIVED
//! ([`super::EmulatedService::can_handle`]) records what its headers carried here, and the
//! verification this service performs over a signature reads the signed values from here
//! ([`super::sigv4`]) — which is what keeps a correctly signed request from being refused for
//! a byte of one of its own header values, or for the framing of its own body.
//!
//! Not state: a request-scoped note, recorded for EVERY request this service is offered the
//! way the framing note and the SigV4 note are ([`super::chunked_upload`], [`super::sigv4`]),
//! so it can never be read as a previous request's.

use ::std::cell::RefCell;
use ::std::collections::BTreeMap;

/// The most values one note holds.
///
/// A bound, not a fidelity choice: the headers are caller text, and a note that grew with them
/// would let one request choose the work the next one costs. It is well past the dozen or so
/// an SDK's signed write sends, and a value past the cut is read from the routing copy exactly
/// as it was before this note existed.
const MAX_VALUES: usize = 64;

/// The most bytes of one value the note keeps, the same cut every other value copied out of a
/// request's head passes through ([`super::sigv4`]).
const MAX_VALUE_BYTES: usize = 8 * 1024;

thread_local! {
    /// What the headers of the request this thread is serving carried, by lower-case name.
    static SENT: RefCell<BTreeMap<String, Vec<u8>>> = const { RefCell::new(BTreeMap::new()) };
}

/// Record what the headers of `parts` carried, as the request this thread is serving.
///
/// A name the request repeats keeps the FIRST value it sent, which is the value the routing
/// copy of the request answers for that name too: a canonical request states a repeated
/// header as its values joined, and nothing here reads one.
pub(super) fn remember(parts: &::http::request::Parts) {
    let mut sent: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (name, value) in parts.headers.iter().take(MAX_VALUES) {
        let bytes = value.as_bytes();
        let kept = &bytes[..bytes.len().min(MAX_VALUE_BYTES)];
        sent.entry(name.as_str().to_ascii_lowercase())
            .or_insert_with(|| kept.to_vec());
    }
    SENT.with(|note| *note.borrow_mut() = sent);
}

/// The bytes the lower-case header `name` arrived with, or `None` for a header this request
/// did not send (or one past [`MAX_VALUES`]).
pub(super) fn value_of(name: &str) -> Option<Vec<u8>> {
    SENT.with(|note| note.borrow().get(name).cloned())
}

/// The lower-case names of the headers this request sent.
pub(super) fn names() -> Vec<String> {
    SENT.with(|note| note.borrow().keys().cloned().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A request whose headers are `headers`.
    fn parts(headers: &[(&str, &[u8])]) -> ::http::request::Parts {
        let mut builder = ::http::Request::builder().method("PUT").uri("/bucket/key");
        for (name, value) in headers {
            builder = builder.header(
                *name,
                ::http::HeaderValue::from_bytes(value).expect("the row must state a header"),
            );
        }
        builder
            .body(())
            .expect("the row must state a request")
            .into_parts()
            .0
    }

    /// One row of the table below: the case, the headers the request sends with the bytes each
    /// carries, and the lower-case names the note is expected to hold afterwards.
    type Row<'a> = (&'a str, &'a [(&'a str, &'a [u8])], &'a [&'a str]);

    /// RULE: the note holds what each header of the request carried, as the bytes it arrived
    /// with, under the header's lower-case name.
    ///
    /// The rows differ along what the value carries: text, a byte outside UTF-8 in the middle
    /// of text, a value that is all such bytes, non-ASCII bytes that ARE valid UTF-8, and a
    /// name spelled in upper case; and along how many headers the request sends.
    #[test]
    fn the_note_holds_the_bytes_each_header_arrived_with() {
        let rows: [Row<'_>; 5] = [
            ("one header of text", &[("content-type", b"text/plain")], &["content-type"]),
            (
                "a filename in iso-8859-1",
                &[("content-disposition", b"attachment; filename=\"r\xe9sum\xe9.txt\"")],
                &["content-disposition"],
            ),
            (
                "a value that is all bytes outside utf-8",
                &[("x-amz-meta-note", b"\xff\xfe")],
                &["x-amz-meta-note"],
            ),
            (
                "non-ASCII bytes that are valid utf-8",
                &[("x-amz-meta-note", "café".as_bytes())],
                &["x-amz-meta-note"],
            ),
            (
                "several headers, one name in upper case",
                &[
                    ("Content-Disposition", b"attachment; filename=\"r\xe9sum.txt\""),
                    ("x-amz-meta-note", b"left\tright"),
                    ("content-length", b"23"),
                ],
                &["content-disposition", "content-length", "x-amz-meta-note"],
            ),
        ];
        for (case, headers, expected) in rows {
            remember(&parts(headers));
            let actual = names();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the note to hold {expected:?}, got {actual:?}"
            );
            for name in expected {
                let sent = headers
                    .iter()
                    .find(|(sent, _)| sent.eq_ignore_ascii_case(name))
                    .map(|(_, value)| value.to_vec());
                assert_eq!(
                    value_of(name),
                    sent,
                    "case {case:?}: expected {name:?} as the bytes it arrived with, got {:?}",
                    value_of(name)
                );
            }
        }
        // And one request's note is never read as another's: a request that sends a header
        // the last one did not leaves nothing of that one behind.
        remember(&parts(&[("content-type", b"text/plain")]));
        assert_eq!(
            names(),
            vec!["content-type".to_string()],
            "the note must hold only this request's headers, got {:?}",
            names()
        );
    }
}
