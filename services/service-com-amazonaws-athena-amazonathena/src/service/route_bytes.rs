// SPDX-License-Identifier: CC0-1.0

//! The unit rows for the readings and the ANSWER every published address of this service shares
//! ([`super::published_address`]): how such an address's path and query are read, and the bytes
//! one fetch of it is answered with.
//!
//! Those readings are the one copy two routes depend on — the notebook a session opens
//! ([`super::notebook_editor`]) and the connection endpoint of a session
//! ([`super::session_connection`]) — so a row here holds for both, and a change to any of them
//! fails here rather than in one route's end-to-end suite. Driving them needs neither a store
//! nor a request, which is why they are measured directly: each row is one address a client
//! could follow.

#![cfg(test)]

use super::published_address::{answer, decoded_segments, query_field, PLAIN_MEDIA_TYPE};

/// An address of the shape this service signs, with the token a grant carries in its query.
const SIGNED: &str = "https://emulator.invalid/sessions/s-0123/connect/?authToken=abc123";

/// RULE: a path is read as the signer wrote it — its segments percent-DECODED, and its own
/// trailing separator kept as an empty segment, because that separator is part of what a route
/// matches on.
#[test]
fn a_path_is_read_as_the_signer_wrote_it() {
    // (case, the address, the segments a route sees)
    let rows: [(&str, &str, &[&str]); 4] = [
        (
            "a connection endpoint's own path",
            SIGNED,
            &["sessions", "s-0123", "connect", ""],
        ),
        (
            "a notebook file's path",
            "https://emulator.invalid/notebook-editor/s-0123/report.ipynb",
            &["notebook-editor", "s-0123", "report.ipynb"],
        ),
        (
            "a segment that had to be encoded",
            "https://emulator.invalid/notebook-editor/s-0123/one%20two.ipynb",
            &["notebook-editor", "s-0123", "one two.ipynb"],
        ),
        ("a value that is no address at all", "not a uri", &[]),
    ];
    for (case, uri, expected) in rows {
        let read = decoded_segments(uri);
        assert_eq!(
            read, expected,
            "case {case:?}: expected the segments {expected:?}, got {read:?}"
        );
    }
}

/// RULE: a query field is read by name and its value DECODED, so a client presents the value the
/// address was signed with; a field the address does not carry is read as absent rather than as
/// empty.
#[test]
fn a_query_fields_value_is_read_decoded() {
    // (case, the address, the field asked for, the value read)
    let rows: [(&str, &str, &str, Option<&str>); 5] = [
        ("the token the signer wrote", SIGNED, "authToken", Some("abc123")),
        (
            "a value that had to be encoded",
            "https://emulator.invalid/a?authToken=a%2Fb%20c",
            "authToken",
            Some("a/b c"),
        ),
        (
            "one field among several",
            "https://emulator.invalid/a?first=1&authToken=abc123&last=2",
            "authToken",
            Some("abc123"),
        ),
        (
            "a field the address does not carry",
            "https://emulator.invalid/a?other=1",
            "authToken",
            None,
        ),
        (
            "no query at all",
            "https://emulator.invalid/a",
            "authToken",
            None,
        ),
    ];
    for (case, uri, field, expected) in rows {
        let read = query_field(uri, field);
        assert_eq!(
            read.as_deref(),
            expected,
            "case {case:?}: expected {expected:?} for {field:?}, got {read:?}"
        );
    }
}

/// RULE: one answer of such a route carries the status asked for, the media type it was given
/// and the LENGTH of the bytes it answers — so a client following the address gets a complete
/// response rather than a body of unstated length.
#[test]
fn an_answer_states_its_media_type_and_its_length() {
    // (case, the status, the media type, the bytes)
    let rows: [(&str, u16, &str, &[u8]); 3] = [
        (
            "a served document",
            200,
            "application/json",
            br#"{"sessionId":"s-0123"}"#,
        ),
        (
            "nothing at this location",
            404,
            PLAIN_MEDIA_TYPE,
            b"no session connection at this location\n",
        ),
        ("an empty document", 200, "application/json", b""),
    ];
    for (case, status, media_type, body) in rows {
        let answered = answer(status, media_type, body.to_vec());
        assert_eq!(
            answered.status().as_u16(),
            status,
            "case {case:?}: expected the status {status}, got {}",
            answered.status().as_u16()
        );
        assert_eq!(
            answered.headers().get("content-type"),
            Some(media_type),
            "case {case:?}: expected the media type {media_type:?}, got {:?}",
            answered.headers().get("content-type")
        );
        assert_eq!(
            answered.headers().get("content-length"),
            Some(body.len().to_string().as_str()),
            "case {case:?}: expected the length {}, got {:?}",
            body.len(),
            answered.headers().get("content-length")
        );
    }
}
