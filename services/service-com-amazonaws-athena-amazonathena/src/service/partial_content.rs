// SPDX-License-Identifier: CC0-1.0

//! The status a response carrying a PARTIAL body answers with.
//!
//! # The rule
//!
//! A response whose body is a byte SLICE of a larger one says so in its `Content-Range`
//! header, and its status is `206 Partial Content` — HTTP's own reading of a range request, and
//! what `GetQueryResultStreamInput$Range` documents for this service ("when specified, returns
//! HTTP 206 with the requested byte slice", beside
//! `GetQueryResultStreamOutput$ContentRange`, "the content range for partial responses (HTTP
//! 206)"). So the rule here is stated over the RESPONSE rather than over one operation: a
//! response that reports a content range is a partial one, and every other response keeps the
//! status its renderer wrote.
//!
//! # Why it cannot be stated in the handler
//!
//! A handler chooses its output's members, and the framework writes the status: the success
//! status is the operation's own constant, and the one member that can move it is a
//! `@httpResponseCode`-bound one, which this model declares on no output shape
//! (`smithy_query(query="operation",operation="GetQueryResultStream")` binds `ContentRange` to
//! a header and nothing to the status). So no value a handler returns can carry 206, and the
//! renderer that writes the status (`vendor/smithy-schema-server/src/rest_json.rs`) is
//! agent-immutable.
//!
//! The one seam that sees a whole rendered response is the operation wrapper
//! `Service::override_operation` hands back, which this service already holds for its refusal
//! bodies ([`super::input_validation::REFUSAL_BODY`]) — so the rule is applied there, after the
//! walk has rendered the response and before it is answered.
//!
//! Nothing else about a response changes: the headers and every byte of the body stay as the
//! renderer wrote them.

use aws_smithy_runtime_api::http::{Response as RtResponse, StatusCode};

/// The header a response reports the byte range its body covers in.
const CONTENT_RANGE: &str = "content-range";

/// The status a response whose body is a byte slice of a larger one answers with.
const PARTIAL_CONTENT: u16 = 206;

/// The status a renderer writes for a success, which a response reporting no content range
/// keeps.
const OK: u16 = 200;

/// `resp` as this service answers it: `206 Partial Content` where the response reports a
/// content range and the renderer wrote the plain success status, and byte for byte as it
/// stands otherwise.
///
/// Only a 200 is moved: a response already at another status — a modelled failure, a redirect,
/// a status an operation's own constant set — carries a status its renderer chose, and a
/// content range on such a response does not make it a partial success.
#[must_use]
pub fn with_partial_status(mut resp: RtResponse) -> RtResponse {
    if resp.status().as_u16() != OK || resp.headers().get(CONTENT_RANGE).is_none() {
        return resp;
    }
    if let Ok(status) = StatusCode::try_from(PARTIAL_CONTENT) {
        *resp.status_mut() = status;
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_smithy_types::body::SdkBody;

    /// A response at `status`, carrying `content_range` when there is one.
    fn response(status: u16, content_range: Option<&str>) -> RtResponse {
        let mut resp = RtResponse::new(
            StatusCode::try_from(status).expect("a usable status"),
            SdkBody::from("some bytes"),
        );
        if let Some(range) = content_range {
            resp.headers_mut().insert(CONTENT_RANGE, range.to_string());
        }
        resp
    }

    /// RULE: a response that reports a content range over a success is answered 206, and every
    /// other response keeps the status its renderer wrote — over the rows that differ along
    /// what the rule turns on: whether a content range is reported, and which status the
    /// renderer wrote.
    #[test]
    fn only_a_success_reporting_a_content_range_is_answered_partial() {
        // (case, the status the renderer wrote, the content range it reported, the status this
        // rule answers with)
        let cases = [
            (
                "a success reporting a content range",
                200,
                Some("bytes 0-9/100"),
                206,
            ),
            (
                "a success reporting the whole body's range",
                200,
                Some("bytes 0-99/100"),
                206,
            ),
            ("a success reporting no content range", 200, None, 200),
            (
                "a refusal reporting a content range",
                416,
                Some("bytes */100"),
                416,
            ),
            ("a refusal reporting none", 400, None, 400),
            ("a server failure", 500, None, 500),
        ];
        for (case, rendered, content_range, expected) in cases {
            let answered = with_partial_status(response(rendered, content_range));
            assert_eq!(
                answered.status().as_u16(),
                expected,
                "case {case:?}: expected HTTP {expected}, got {}",
                answered.status().as_u16()
            );
            assert_eq!(
                answered.body().bytes().expect("the body is bytes"),
                b"some bytes",
                "case {case:?}: the body is answered byte for byte"
            );
        }
    }
}
