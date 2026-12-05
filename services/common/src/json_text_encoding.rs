// SPDX-License-Identifier: CC0-1.0

//! The ONE reading of whether a JSON request body carries TEXT that has no encoding at
//! all, for every service whose API takes a document as a string member and answers such
//! a body with its own modelled refusal.
//!
//! # The rule
//!
//! A JSON string may escape a UTF-16 code unit (`\uXXXX`), and a surrogate escape that is
//! not part of a high-then-low PAIR denotes no character: there is no UTF-8 encoding of
//! it, so a body carrying one carries text no analyser can read. A service whose model
//! declares an error for exactly that condition answers it with that error, and a body
//! carrying the complete pair in the same place is read normally.
//!
//! # Why a service needs this
//!
//! Left alone, nothing of such a request reaches a handler: the shared JSON string
//! decoder refuses an escape it cannot turn into a `char`, and that refusal is rendered as
//! a codec failure — an error class the service's own model does not declare, carrying the
//! decoder's own diagnostic, which quotes the fragment of the document the escape sits in.
//! A caller's document is frequently a member the model marks `@sensitive`, so echoing any
//! of it is exactly what a service's refusal wording takes care never to do, and a client
//! branching on the modelled error code never sees the error at all.
//!
//! The decoder is in the agent-immutable `vendor/` tree, so a service answers the class at
//! the one seam that sees the request BEFORE the walk begins: the operation wrapper
//! `Service::override_operation` hands back. This module is the QUESTION that wrapper asks
//! ([`escapes_an_unpaired_surrogate`], and [`carries_unencodable_text`] beside it for the
//! header check that goes with it); the error class, the status and the words stay with
//! the service, whose model declares them.
//!
//! The one caller today is
//! `service-com-amazonaws-comprehendmedical-comprehendmedical-20181030`
//! (`src/service/text_encoding.rs`, whose modelled error is `InvalidEncodingException`)
//! beside `service-com-amazonaws-comprehend-comprehend-20171127`
//! (`src/service/text_encoding.rs`, whose modelled error is `InvalidRequestException`):
//! the words and the error class are each service's, the question is this module's.

/// The header a request declares the media type of its body in, and the media type a
/// request of a JSON protocol declares (`application/x-amz-json-1.1`, `application/json`)
/// — matched on the family rather than on the whole value, which carries the protocol's
/// version.
const CONTENT_TYPE_HEADER: &str = "content-type";
const JSON_MEDIA_TYPE: &str = "json";

/// The first and the last UTF-16 code unit of the surrogate range: a unit in it is HALF of
/// an astral character's encoding and denotes no character on its own.
const FIRST_SURROGATE: u32 = 0xD800;
const LAST_SURROGATE: u32 = 0xDFFF;

/// The last HIGH surrogate: a high unit is the first half of a pair, a low unit the
/// second.
const LAST_HIGH_SURROGATE: u32 = 0xDBFF;

/// Whether `body` escapes a UTF-16 surrogate that is not part of a high-then-low pair.
///
/// Reads the escapes alone, which is all this question needs: `\\` is one escaped
/// backslash (and so NOT the start of an escape), `\uXXXX` is one code unit, and any other
/// escape is two bytes. A high unit must be followed immediately by the `\uXXXX` escape of
/// a low unit, and a low unit must follow a high one; anything else is an unpaired half.
/// An escape that is not four hex digits is malformed JSON rather than text in the wrong
/// encoding, and is left to the codec.
#[must_use]
pub fn escapes_an_unpaired_surrogate(body: &[u8]) -> bool {
    /// One `\uXXXX` escape's code unit, from the bytes that follow the `u`.
    fn code_unit(hex: &[u8]) -> Option<u32> {
        let digits = hex.get(..4)?;
        let text = std::str::from_utf8(digits).ok()?;
        u32::from_str_radix(text, 16).ok()
    }

    // The high half this scan has read and not yet paired.
    let mut pending_high = false;
    let mut at = 0usize;
    while at < body.len() {
        let (step, unit) = match (body.get(at), body.get(at + 1)) {
            // An escaped backslash: the two bytes are one character, and the `u` of any
            // `\\uXXXX` that follows is a literal `u`.
            (Some(b'\\'), Some(b'\\')) => (2, None),
            (Some(b'\\'), Some(b'u')) => match code_unit(body.get(at + 2..).unwrap_or_default()) {
                Some(unit) => (6, Some(unit)),
                // Not an escape of a code unit at all.
                None => (2, None),
            },
            // Every other escape, and every byte that is not one.
            (Some(b'\\'), Some(_)) => (2, None),
            _ => (1, None),
        };
        at += step;
        match unit {
            Some(unit) if (FIRST_SURROGATE..=LAST_HIGH_SURROGATE).contains(&unit) => {
                // A high half where one was already pending leaves the first unpaired.
                if pending_high {
                    return true;
                }
                pending_high = true;
            }
            Some(unit) if (FIRST_SURROGATE..=LAST_SURROGATE).contains(&unit) => {
                // A low half pairs with the high one before it, and is unpaired without.
                if !pending_high {
                    return true;
                }
                pending_high = false;
            }
            // Anything else — another code unit, or no escape — cannot complete a pending
            // high half.
            _ if pending_high => return true,
            _ => {}
        }
    }
    pending_high
}

/// Whether `req` carries text that has no encoding: a JSON request whose body escapes an
/// unpaired surrogate ([`escapes_an_unpaired_surrogate`]).
///
/// The media type is part of the question because a `\uXXXX` escape is JSON's: the body of
/// a request in another protocol a model declares (`rpcv2Cbor`, a REST payload) is binary,
/// and bytes that happen to read like an escape are not one. A body that cannot be read
/// without consuming it is left to the walk rather than guessed at.
#[must_use]
pub fn carries_unencodable_text(req: &::aws_smithy_runtime_api::http::Request) -> bool {
    let json = req
        .headers()
        .get(CONTENT_TYPE_HEADER)
        .is_some_and(|declared| declared.contains(JSON_MEDIA_TYPE));
    json && req
        .body()
        .bytes()
        .is_some_and(escapes_an_unpaired_surrogate)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a body escapes an unpaired surrogate when a high half is not followed by the
    /// escape of a low one, or a low half follows no high one — and a complete pair,
    /// wherever it sits and whatever escapes surround it, is not unpaired.
    ///
    /// The rows differ along what the rule generalises over: whether the body escapes
    /// anything at all, which half is unpaired, where the half sits (inside the document,
    /// at the very end of the body), what follows a high half (a low half, another high
    /// half, a non-surrogate escape, nothing), and whether a backslash in front of what
    /// reads like an escape is itself escaped.
    #[test]
    fn only_a_surrogate_escape_outside_a_pair_is_unpaired() {
        // (case, the request body, whether it escapes an unpaired surrogate)
        let rows: &[(&str, &str, bool)] = &[
            ("no escape at all", r#"{"Text":"Plain prose."}"#, false),
            (
                "a complete pair",
                r#"{"Text":"Quarterly report \ud83d\udccb attached."}"#,
                false,
            ),
            (
                "two complete pairs in a row",
                r#"{"Text":"\ud83c\udfe5\ud83d\udcc5 note"}"#,
                false,
            ),
            (
                "a non-surrogate escape beside a pair",
                r#"{"Text":"a\tb \ud83d\udccb \u00e9"}"#,
                false,
            ),
            (
                "an unpaired high half",
                r#"{"Text":"Quarterly report \ud83d attached."}"#,
                true,
            ),
            (
                "an unpaired low half",
                r#"{"Text":"Quarterly report \udccb attached."}"#,
                true,
            ),
            (
                "a high half at the very end of the body",
                r#"{"Text":"Quarterly report \ud83d"#,
                true,
            ),
            (
                "a high half followed by another high half",
                r#"{"Text":"\ud83d\ud83d"}"#,
                true,
            ),
            (
                "a high half followed by a non-surrogate escape",
                r#"{"Text":"\ud83d\u00e9"}"#,
                true,
            ),
            (
                "a low half before a high one",
                r#"{"Text":"\udccb\ud83d"}"#,
                true,
            ),
            (
                "an escaped backslash before what reads like a pair",
                r#"{"Text":"\\ud83d\\udccb"}"#,
                false,
            ),
            (
                "an escaped backslash before a real high half",
                r#"{"Text":"\\\ud83d"}"#,
                true,
            ),
            (
                "an escape that is not four hex digits",
                r#"{"Text":"\u00"}"#,
                false,
            ),
            ("an empty body", "", false),
        ];
        for (case, body, expected) in rows {
            let actual = escapes_an_unpaired_surrogate(body.as_bytes());
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected unpaired={expected}, got {actual} for {body:?}"
            );
        }
    }

    /// RULE: the question is asked of a JSON request's body alone — the escape is JSON's
    /// notation, so a body in another protocol is not scanned for one.
    ///
    /// The rows differ along the declared media type (both JSON spellings, a binary one,
    /// none at all) and along whether the body carries the escape.
    #[test]
    fn the_scan_reads_a_json_requests_body_alone() {
        // (case, the declared content type, the body, whether the request carries
        // unencodable text)
        let rows: &[(&str, Option<&str>, &str, bool)] = &[
            (
                "the versioned JSON media type",
                Some("application/x-amz-json-1.1"),
                r#"{"Text":"\ud83d"}"#,
                true,
            ),
            (
                "the plain JSON media type",
                Some("application/json"),
                r#"{"Text":"\ud83d"}"#,
                true,
            ),
            (
                "a JSON request whose body pairs its halves",
                Some("application/json"),
                r#"{"Text":"\ud83d\udccb"}"#,
                false,
            ),
            (
                "a CBOR request whose bytes happen to read like an escape",
                Some("application/cbor"),
                r#"{"Text":"\ud83d"}"#,
                false,
            ),
            (
                "a request declaring no media type",
                None,
                r#"{"Text":"\ud83d"}"#,
                false,
            ),
        ];
        for (case, content_type, body, expected) in rows {
            let mut builder = ::http::Request::builder().method("POST").uri("/");
            if let Some(content_type) = content_type {
                builder = builder.header(CONTENT_TYPE_HEADER, *content_type);
            }
            let request = builder
                .body(::aws_smithy_types::body::SdkBody::from(*body))
                .expect("a well-formed request");
            let request = ::aws_smithy_runtime_api::http::Request::try_from(request)
                .expect("a request the runtime reads");
            let actual = carries_unencodable_text(&request);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected}, got {actual}"
            );
        }
    }
}
