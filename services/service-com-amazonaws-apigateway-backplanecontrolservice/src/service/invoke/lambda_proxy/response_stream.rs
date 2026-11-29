// SPDX-License-Identifier: CC0-1.0

//! The answer a proxy integration's function DELIVERED AS A STREAM, and the method response
//! it describes.
//!
//! A Lambda handler may answer by WRITING its response rather than by returning a document,
//! and a handler that writes announces what the response IS ahead of its first byte: the
//! runtime's `HttpResponseStream.from(stream, metadata)` writes the metadata document followed
//! by the eight NUL bytes that end it, and every byte after that terminator is the body. That
//! framing and the members of that announcement are the tree's one reading
//! ([`::service_common::response_stream_prelude`]) — the same one the Lambda function-URL
//! plane serves such an answer from — so the two planes cannot drift apart on what an
//! announcement is or on what about it describes no response.
//!
//! What THIS plane does with it is its own. The announcement is read off the ANSWER rather than
//! configured anywhere: nothing of an api's records says whether the function behind an
//! integration writes its answer or returns it, and the two cannot be confused — a returned
//! document is JSON text, which carries no NUL byte at all. Two things follow from the answer
//! being a STREAM. Its status and its headers are the announcement's, which is why they are
//! read here and not by the buffered reading ([`super::proxy_response`]); and what it carries
//! is RELAYED rather than buffered, so it is not held to the quota one buffered payload of
//! this api is ([`super::MAX_PROXY_PAYLOAD_BYTES`]) — a streamed body passes a stage that
//! could not have passed the same bytes as one payload.
//!
//! An answer that announced NOTHING is not this reading's: a proxy integration has no response
//! to pass through unless the answer describes one, so it is left to the buffered reading, which
//! answers the `502` a function answer that is no proxy response earns. An announcement that is
//! there and describes no response earns that same `502`
//! ([`super::MALFORMED_PROXY_RESPONSE`]) — the answer is as unusable in the one case as in the
//! other. (The function-URL plane serves an un-announced stream as the opaque bytes it is,
//! because there the stream IS the response; that difference is the plane's, not the reading's.)

use std::collections::BTreeMap;

use ::service_common::response_stream_prelude as prelude;

use super::{IntegratedResponse, CONTENT_TYPE_HEADER};

/// What the bytes a function answered with are, as this integration reads them.
#[derive(Debug)]
pub(super) enum Relayed {
    /// Not a streamed answer at all: there is no announcement, so the answer is read as the
    /// proxy response document it has to be ([`super::proxy_response`]).
    Buffered,
    /// The method response the stream describes.
    Response(IntegratedResponse),
    /// The stream announced a description that is no response, and this is what about it is
    /// not — for the stage's own execution log, as every unusable answer's reason is.
    Malformed(String),
}

/// The method response the bytes a function answered with describe, for an answer it
/// DELIVERED AS A STREAM.
///
/// The ANSWER is borrowed and only the body it carries is taken, so the caller still holds the
/// bytes it was answered — which is what lets them be moved into the stage's log rather than
/// copied for it.
pub(super) fn relayed(answered: &[u8]) -> Relayed {
    let Some((metadata, body_at)) = prelude::announced(answered) else {
        return Relayed::Buffered;
    };
    let status = match prelude::status_described(&metadata) {
        Ok(status) => status,
        Err(reason) => return Relayed::Malformed(reason),
    };
    let described = match prelude::headers_described(&metadata) {
        Ok(described) => described,
        Err(reason) => return Relayed::Malformed(reason),
    };
    // Under the name the announcement wrote, which is the spelling a proxy response carries a
    // header in, and with every value one name carries beside it — the `set-cookie` of each
    // cookie among them.
    let mut headers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, value) in described {
        headers.entry(name).or_default().push(value);
    }
    // The media type is one of the headers the announcement declared, and what a stream that
    // declared none carries is opaque bytes.
    let named = headers
        .keys()
        .find(|name| name.eq_ignore_ascii_case(CONTENT_TYPE_HEADER))
        .cloned();
    let content_type = named
        .and_then(|name| {
            headers
                .remove(&name)
                .and_then(|values| values.into_iter().next())
        })
        .unwrap_or_else(|| prelude::STREAMED_CONTENT_TYPE.to_string());
    Relayed::Response(IntegratedResponse {
        status,
        content_type,
        body: answered.get(body_at..).unwrap_or_default().to_vec(),
        headers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes a handler that announced `metadata` and wrote `body` answers with.
    fn written(metadata: &str, body: &[u8]) -> Vec<u8> {
        let mut answered = metadata.as_bytes().to_vec();
        answered.extend_from_slice(prelude::PRELUDE_TERMINATOR);
        answered.extend_from_slice(body);
        answered
    }

    /// RULE: the announcement's `statusCode`, `headers` and `cookies` are the method
    /// response's status and headers, and every byte after the terminator is its body — over
    /// the forms an announcement takes.
    #[test]
    fn the_announcement_is_the_status_and_the_headers_and_the_rest_is_the_body() {
        // (case, the announcement the handler made, the body it wrote, the expected status,
        //  content type and header values)
        type Row = (
            &'static str,
            &'static str,
            &'static [u8],
            u16,
            &'static str,
            &'static [(&'static str, &'static [&'static str])],
        );
        let rows: &[Row] = &[
            (
                "a status and a content type",
                r#"{"statusCode":200,"headers":{"content-type":"text/plain"}}"#,
                b"hello",
                200,
                "text/plain",
                &[],
            ),
            (
                "a content type under the spelling the announcement wrote",
                r#"{"statusCode":201,"headers":{"Content-Type":"application/json"}}"#,
                b"{}",
                201,
                "application/json",
                &[],
            ),
            (
                "an announcement naming no status at all",
                r#"{"headers":{"x-mark":"one"}}"#,
                b"body",
                200,
                "application/octet-stream",
                &[("x-mark", &["one"])],
            ),
            (
                "an empty announcement, which says nothing but the framing",
                "{}",
                b"opaque",
                200,
                "application/octet-stream",
                &[],
            ),
            (
                "a header carried as a number and one as a boolean",
                r#"{"statusCode":200,"headers":{"x-count":7,"x-flag":true}}"#,
                b"",
                200,
                "application/octet-stream",
                &[("x-count", &["7"]), ("x-flag", &["true"])],
            ),
            (
                "cookies, one set-cookie value each",
                r#"{"statusCode":204,"cookies":["a=1","b=2; Path=/"]}"#,
                b"",
                204,
                "application/octet-stream",
                &[("set-cookie", &["a=1", "b=2; Path=/"])],
            ),
            (
                "a body carrying NUL bytes of its own, past the terminator",
                r#"{"statusCode":200,"headers":{"content-type":"application/octet-stream"}}"#,
                &[1, 0, 0, 2],
                200,
                "application/octet-stream",
                &[],
            ),
            (
                "a status at the lowest an HTTP response carries",
                r#"{"statusCode":100}"#,
                b"",
                100,
                "application/octet-stream",
                &[],
            ),
            (
                "a status at the highest an HTTP response carries",
                r#"{"statusCode":599}"#,
                b"",
                599,
                "application/octet-stream",
                &[],
            ),
        ];
        for (case, metadata, body, status, content_type, header_rows) in rows {
            let answered = written(metadata, body);
            let Relayed::Response(response) = relayed(&answered) else {
                panic!("case {case:?}: expected the stream to describe a response");
            };
            assert_eq!(
                response.status, *status,
                "case {case:?}: expected status {status}, got {}",
                response.status
            );
            assert_eq!(
                response.content_type, *content_type,
                "case {case:?}: expected the content type {content_type:?}, got {:?}",
                response.content_type
            );
            assert_eq!(
                response.body, *body,
                "case {case:?}: expected the bytes after the terminator as the body, got {:?}",
                response.body
            );
            for (name, expected) in *header_rows {
                let actual = response.headers.get(*name);
                let expected: Vec<String> =
                    expected.iter().map(|value| (*value).to_string()).collect();
                assert_eq!(
                    actual,
                    Some(&expected),
                    "case {case:?}: expected the header {name} as {expected:?}, got {actual:?}"
                );
            }
        }
    }

    /// RULE: an answer carrying no announcement at all is the buffered reading's, and an
    /// announcement that describes no response is unusable — one row per way each happens.
    #[test]
    fn an_un_announced_answer_is_buffered_and_one_describing_nothing_is_malformed() {
        // (case, the bytes the function answered with, whether an announcement was read at
        //  all, whether what it described is a response)
        let rows: &[(&str, Vec<u8>, bool, bool)] = &[
            (
                "a returned proxy response document",
                br#"{"statusCode":200,"body":"ok"}"#.to_vec(),
                false,
                false,
            ),
            ("no answer at all", Vec::new(), false, false),
            (
                "bytes carrying a single NUL and no terminator",
                vec![b'{', b'}', 0, b'x'],
                false,
                false,
            ),
            (
                "a terminator whose announcement is not JSON",
                written("not a document", b"body"),
                false,
                false,
            ),
            (
                "a terminator whose announcement is JSON but no object",
                written("[1,2]", b"body"),
                false,
                false,
            ),
            (
                "an announcement naming a status no HTTP response carries",
                written(r#"{"statusCode":7}"#, b"body"),
                true,
                false,
            ),
            (
                "an announcement naming a status that is not a number at all",
                written(r#"{"statusCode":{"code":200}}"#, b"body"),
                true,
                false,
            ),
            (
                "an announcement whose headers are not an object",
                written(r#"{"statusCode":200,"headers":["x-mark"]}"#, b"body"),
                true,
                false,
            ),
            (
                "an announcement naming a header value no header carries",
                written(r#"{"statusCode":200,"headers":{"x-mark":{"a":1}}}"#, b"body"),
                true,
                false,
            ),
            (
                "an announcement whose cookies are not a list",
                written(r#"{"statusCode":200,"cookies":"a=1"}"#, b"body"),
                true,
                false,
            ),
            (
                "an announcement that does describe a response",
                written(r#"{"statusCode":200}"#, b"body"),
                true,
                true,
            ),
        ];
        for (case, answered, framed, described) in rows {
            let read = relayed(answered);
            let (is_framed, is_response) = match &read {
                Relayed::Buffered => (false, false),
                Relayed::Malformed(_) => (true, false),
                Relayed::Response(_) => (true, true),
            };
            assert_eq!(
                is_framed, *framed,
                "case {case:?}: expected an announcement read {framed}, got {read:?}"
            );
            assert_eq!(
                is_response, *described,
                "case {case:?}: expected a response described {described}, got {read:?}"
            );
        }
    }
}
