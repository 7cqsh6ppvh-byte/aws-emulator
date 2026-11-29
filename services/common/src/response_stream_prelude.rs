// SPDX-License-Identifier: CC0-1.0

//! The ONE reading of the response a Lambda handler's answer DESCRIBES: the `statusCode`,
//! `headers` and `cookies` of such a description, and the ANNOUNCEMENT that carries them
//! ahead of the first byte of an answer the handler delivered AS A STREAM.
//!
//! # The rule
//!
//! A handler may answer by WRITING its response rather than by returning a document, and a
//! handler that writes announces what the response is before its body: the runtime's
//! `awslambda.HttpResponseStream.from(stream, metadata)` writes the metadata document
//! followed by the eight NUL bytes that end it ([`PRELUDE_TERMINATOR`]), and every byte after
//! that terminator is the body. The metadata document is the same description a BUFFERED
//! result carries as its own members — `statusCode`, `headers`, `cookies` — so one reading
//! serves both: a `statusCode` outside the HTTP status range, a `headers` member that is not
//! an object, a header or cookie value no HTTP response can carry, each describe no response
//! at all, and a description naming no status describes the status Lambda infers for one
//! ([`INFERRED_STATUS`]).
//!
//! # Why it is stated here
//!
//! Two planes read that announcement: the Lambda function URL, which serves the stream as the
//! response itself, and the API Gateway `AWS_PROXY` integration, which relays it as the method
//! response of a deployed stage. What each does with a description is its own — a function URL
//! serves an answer that announced nothing as the opaque bytes it is, while a proxy integration
//! has no response to pass through unless the answer describes one — but WHAT the announcement
//! is, and what about it describes no response, is one thing, so it is read in one place and
//! the two planes cannot drift apart on the framing or on the members.
//!
//! The header names are returned AS THE DESCRIPTION WROTE THEM: which spelling reaches the
//! client is the reading plane's (a function URL's payload format states its headers lowercased,
//! a proxy response carries the function's own spelling), and that is the only part of this
//! reading that differs between them.

use ::serde_json::Value;

/// The eight NUL bytes that END the metadata prelude of an answer delivered as a stream: what
/// the runtime writes between the metadata document and the first byte of the body.
pub const PRELUDE_TERMINATOR: &[u8] = &[0; 8];

/// The status a description that names none carries: "Lambda assumes […] statusCode is 200".
pub const INFERRED_STATUS: u16 = 200;

/// The media type the bytes of a stream that announced NONE carry: what a stream delivers is
/// opaque, so nothing is claimed about what its bytes are.
pub const STREAMED_CONTENT_TYPE: &str = "application/octet-stream";

/// The header one cookie of a description travels in.
pub const SET_COOKIE_HEADER: &str = "set-cookie";

/// The member a description names the response's status in.
const STATUS_CODE_MEMBER: &str = "statusCode";

/// The member it names the response's headers in.
const HEADERS_MEMBER: &str = "headers";

/// The member it names the response's cookies in.
const COOKIES_MEMBER: &str = "cookies";

/// The lowest and highest status a response may carry: a description naming anything outside
/// the HTTP status range describes no response.
const MIN_STATUS: i64 = 100;
/// See [`MIN_STATUS`].
const MAX_STATUS: i64 = 599;

/// The metadata document an answer ANNOUNCED and where the body it precedes begins, or `None`
/// for an answer that announced none — one whose bytes carry no JSON OBJECT closed by
/// [`PRELUDE_TERMINATOR`], which is what the announcement is.
///
/// The offset rather than the bytes, so a caller relaying a large body can take it without
/// copying the answer again.
#[must_use]
pub fn announced(written: &[u8]) -> Option<(Value, usize)> {
    let at = written
        .windows(PRELUDE_TERMINATOR.len())
        .position(|window| window == PRELUDE_TERMINATOR)?;
    // `get` rather than a slice index: the bytes are the HANDLER's, and a position read off
    // them is checked here rather than trusted.
    let metadata = ::serde_json::from_slice::<Value>(written.get(..at)?).ok()?;
    if !metadata.is_object() {
        return None;
    }
    let body_at = at.checked_add(PRELUDE_TERMINATOR.len())?;
    (body_at <= written.len()).then_some((metadata, body_at))
}

/// The status a description's `statusCode` names, or what about it describes no response.
pub fn status_described(described: &Value) -> Result<u16, String> {
    match described.get(STATUS_CODE_MEMBER) {
        None | Some(Value::Null) => Ok(INFERRED_STATUS),
        Some(Value::Number(status)) => match status
            .as_i64()
            .filter(|status| (MIN_STATUS..=MAX_STATUS).contains(status))
        {
            Some(status) => Ok(u16::try_from(status).unwrap_or(INFERRED_STATUS)),
            None => Err(format!(
                "the function's response names the {STATUS_CODE_MEMBER} {status}, which is not \
                 an HTTP status between {MIN_STATUS} and {MAX_STATUS}"
            )),
        },
        Some(other) => Err(format!(
            "the function's response names a {STATUS_CODE_MEMBER} that is not a number: {other}"
        )),
    }
}

/// The headers a description's `headers` and `cookies` name — the headers under the names it
/// wrote them, then one [`SET_COOKIE_HEADER`] per cookie in the order it named them — or what
/// about them describes no response.
pub fn headers_described(described: &Value) -> Result<Vec<(String, String)>, String> {
    let mut headers: Vec<(String, String)> = Vec::new();
    match described.get(HEADERS_MEMBER) {
        None | Some(Value::Null) => {}
        Some(Value::Object(named)) => {
            for (name, value) in named {
                let Some(rendered) = header_text(value) else {
                    return Err(format!(
                        "the function's response names the header {name} with a value no header \
                         can carry: {value}"
                    ));
                };
                if !carriable_header(name, &rendered) {
                    return Err(format!(
                        "the function's response names a header no HTTP response can carry: \
                         {name}"
                    ));
                }
                headers.push((name.clone(), rendered));
            }
        }
        Some(other) => {
            return Err(format!(
                "the function's response names headers that are not an object: {other}"
            ))
        }
    }
    // "cookies – An array of cookies […] Lambda sends each cookie as a set-cookie header."
    match described.get(COOKIES_MEMBER) {
        None | Some(Value::Null) => {}
        Some(Value::Array(cookies)) => {
            for cookie in cookies {
                let Some(rendered) = header_text(cookie) else {
                    return Err(format!(
                        "the function's response names a cookie no set-cookie header can carry: \
                         {cookie}"
                    ));
                };
                if !carriable_header(SET_COOKIE_HEADER, &rendered) {
                    return Err(
                        "the function's response names a cookie no set-cookie header can carry"
                            .to_string(),
                    );
                }
                headers.push((SET_COOKIE_HEADER.to_string(), rendered));
            }
        }
        Some(other) => {
            return Err(format!(
                "the function's response names {COOKIES_MEMBER} that are not an array: {other}"
            ))
        }
    }
    Ok(headers)
}

/// The text one header value is, for the three JSON scalars a description may name one as;
/// `None` for a value no header carries.
fn header_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// Whether `name` and `value` are a header an HTTP response can carry at all.
///
/// A description's headers are the HANDLER's, so the name and the value are untrusted text: a
/// name that is no HTTP token, and a value carrying a control character (a CR or LF, which
/// would split the response), name no header. The readings are the `http` crate's own, so what
/// these planes accept is exactly what the response they build can carry.
fn carriable_header(name: &str, value: &str) -> bool {
    ::http::HeaderName::from_bytes(name.as_bytes()).is_ok()
        && ::http::HeaderValue::from_str(value).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::serde_json::json;

    /// The bytes a handler that announced `metadata` and wrote `body` answers with.
    fn written(metadata: &str, body: &[u8]) -> Vec<u8> {
        let mut answered = metadata.as_bytes().to_vec();
        answered.extend_from_slice(PRELUDE_TERMINATOR);
        answered.extend_from_slice(body);
        answered
    }

    /// RULE: an announcement is a JSON OBJECT closed by the terminator, and the body begins
    /// after it — one row per form an answer takes.
    #[test]
    fn an_announcement_is_an_object_closed_by_the_terminator() {
        // (case, the bytes the handler answered with, the body the announcement precedes)
        /// One row: the case, the bytes the handler answered with, and the body the
        /// announcement precedes.
        type Row = (&'static str, Vec<u8>, Option<&'static [u8]>);
        let rows: &[Row] = &[
            (
                "a prelude and a body",
                written(r#"{"statusCode":200}"#, b"hello"),
                Some(b"hello"),
            ),
            (
                "a prelude and no body at all",
                written(r#"{"statusCode":204}"#, b""),
                Some(b""),
            ),
            (
                "an empty object, which announces nothing but the framing",
                written("{}", b"opaque"),
                Some(b"opaque"),
            ),
            (
                "a body carrying NUL bytes of its own, past the terminator",
                written(r#"{"statusCode":200}"#, &[1, 0, 0, 2]),
                Some(&[1, 0, 0, 2]),
            ),
            ("no answer at all", Vec::new(), None),
            (
                "a returned document, which announces nothing",
                br#"{"statusCode":200,"body":"ok"}"#.to_vec(),
                None,
            ),
            (
                "bytes carrying a single NUL and no terminator",
                vec![b'{', b'}', 0, b'x'],
                None,
            ),
            (
                "a terminator whose prelude is not JSON",
                written("not a document", b"body"),
                None,
            ),
            (
                "a terminator whose prelude is JSON but no object",
                written("[1,2]", b"body"),
                None,
            ),
        ];
        for (case, answered, expected) in rows {
            let read = announced(answered).map(|(_metadata, at)| answered[at..].to_vec());
            let expected = expected.map(<[u8]>::to_vec);
            assert_eq!(
                read, expected,
                "case {case:?}: expected the body {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: the status a description names is the one it carries, the inferred one where it
    /// names none, and nothing where what it names is no HTTP status — each published bound
    /// and one past each.
    #[test]
    fn the_status_is_the_one_described_or_the_inferred_one() {
        // (case, the description, the status it describes)
        let rows: &[(&str, Value, Option<u16>)] = &[
            ("a status in the middle of the range", json!({"statusCode": 204}), Some(204)),
            ("the lowest status there is", json!({"statusCode": 100}), Some(100)),
            ("the highest status there is", json!({"statusCode": 599}), Some(599)),
            ("one below the lowest", json!({"statusCode": 99}), None),
            ("one above the highest", json!({"statusCode": 600}), None),
            ("a negative status", json!({"statusCode": -1}), None),
            ("a status as text, which is not a number", json!({"statusCode": "200"}), None),
            ("a status that is an object", json!({"statusCode": {"code": 200}}), None),
            ("no status named at all", json!({"headers": {}}), Some(INFERRED_STATUS)),
            ("a status named as null", json!({"statusCode": Value::Null}), Some(INFERRED_STATUS)),
        ];
        for (case, described, expected) in rows {
            let read = status_described(described).ok();
            assert_eq!(
                read, *expected,
                "case {case:?}: expected the status {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: the headers a description names are its `headers` under the names it wrote, then
    /// one `set-cookie` per cookie — and a value no header can carry describes no response.
    #[test]
    fn the_headers_are_the_named_ones_and_one_set_cookie_per_cookie() {
        // (case, the description, the headers it describes)
        /// One row: the case, the description, and the headers it describes.
        type Row = (&'static str, Value, Option<&'static [(&'static str, &'static str)]>);
        let rows: &[Row] = &[
            ("nothing named at all", json!({"statusCode": 200}), Some(&[])),
            (
                "a header under the name it wrote",
                json!({"headers": {"Content-Type": "text/plain"}}),
                Some(&[("Content-Type", "text/plain")]),
            ),
            (
                "a header carried as a number and one as a boolean",
                json!({"headers": {"x-count": 7, "x-flag": true}}),
                Some(&[("x-count", "7"), ("x-flag", "true")]),
            ),
            (
                "cookies, one set-cookie each and in order",
                json!({"cookies": ["a=1", "b=2; Path=/"]}),
                Some(&[("set-cookie", "a=1"), ("set-cookie", "b=2; Path=/")]),
            ),
            (
                "a header value that would split the response",
                json!({"headers": {"x-mark": "one\r\nx-other: two"}}),
                None,
            ),
            (
                "a header name that is no HTTP token",
                json!({"headers": {"x mark": "one"}}),
                None,
            ),
            (
                "a header value that is an object",
                json!({"headers": {"x-mark": {"a": 1}}}),
                None,
            ),
            ("headers that are not an object", json!({"headers": ["x-mark"]}), None),
            ("cookies that are not an array", json!({"cookies": "a=1"}), None),
            ("a cookie that is an object", json!({"cookies": [{"a": 1}]}), None),
        ];
        for (case, described, expected) in rows {
            let read = headers_described(described).ok();
            let expected: Option<Vec<(String, String)>> = expected.map(|pairs| {
                pairs
                    .iter()
                    .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                    .collect()
            });
            assert_eq!(
                read, expected,
                "case {case:?}: expected the headers {expected:?}, got {read:?}"
            );
        }
    }
}
