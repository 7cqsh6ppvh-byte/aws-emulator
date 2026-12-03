// SPDX-License-Identifier: CC0-1.0

//! What this data plane answers a request whose METHOD and URI it binds to no operation.
//!
//! # The rule
//!
//! A request line this plane routes nowhere — a method the URI does not bind, or a path no
//! route of the service covers — is a CLIENT's mistake about the API's shape, and the front
//! door answers it HTTP 404: the URI/method combination does not exist, so there is nothing
//! for the caller to retry. Two surfaces, each with its own sentence:
//!
//! * the REST surface rooted at [`REST_API_SUBTREE`] states which URI and which method it
//!   found nothing for ([`uri_not_found`]), so a client that reached the right path with the
//!   wrong verb is told exactly that;
//! * every other route of this plane states the fixed [`NOT_FOUND`], naming nothing of the
//!   request.
//!
//! Both are completed in the envelope this plane writes every failure in — `message` beside
//! the per-request `traceId` it mints ([`crate::state::new_trace_id`]) — and both report the
//! shape the model binds to that status in the header a `restJson1` client resolves one from,
//! while the BODY names no shape at all: that is the envelope this plane's front door answers
//! in, the same one its refused-by-IAM answer carries
//! ([`crate::service::authorization::refusal_response`]).
//!
//! # Why this seam
//!
//! The framework asks the service for this answer at `Service::override_routing_error`, the
//! one seam reached for a request that arrived at this service and named no operation —
//! neither `Service::override_operation` nor the generated routing table resolved it. Left
//! to the framework, a REST service's default is 501 `NotImplemented`, which says the
//! emulator has a gap where AWS says the caller named something that does not exist, and
//! which SDK retry classifiers read as a server fault.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
use ::aws_smithy_types::body::SdkBody;

/// The status a request this plane routes nowhere is answered under, and the error shape the
/// model binds to that status — the shape a `restJson1` client resolves from
/// [`ERROR_TYPE_HEADER`], since a request line that names no operation names no resource of
/// this service either.
///
/// Source: `smithy_query(query="shape", shape="ResourceNotFoundException")` — `httpError`
/// 404. The BODY names no shape: this plane's front-door answers carry `message` and
/// `traceId` alone, as its refused-by-IAM answer does
/// ([`crate::service::authorization::refusal_response`]).
const NOT_FOUND_STATUS: u16 = 404;
const RESOURCE_NOT_FOUND_EXCEPTION: &str = "ResourceNotFoundException";

/// The header a `restJson1` client resolves the error shape of a failure from.
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";

/// The media type this restJson1 service renders a body in.
const JSON_CONTENT_TYPE: &str = "application/json";

/// The sentence this plane states for a request line it routes nowhere: entirely fixed
/// text, carrying neither the path nor the method nor the operation the caller may have
/// meant.
pub const NOT_FOUND: &str = "Not Found";

/// The REST surface whose 404 states the request line it found nothing for: the subtree the
/// shadow REST API is rooted at.
///
/// Source: `smithy_query(query="digest")` — `ListNamedShadowsForThing` is
/// `GET /api/things/shadow/ListNamedShadowsForThing/{thingName}`, the only URI of this
/// service under this prefix, and this surface is the one recorded to state the URI and the
/// method back.
const REST_API_SUBTREE: &str = "/api/";

/// The sentence the [`REST_API_SUBTREE`] surface states for a request line it routes
/// nowhere: fixed text apart from the path and the method the request itself carried.
#[must_use]
pub fn uri_not_found(path: &str, method: &str) -> String {
    format!("URI: {path} by HTTP method: {method} is not found")
}

/// The wire answer to a request this plane binds to no operation: HTTP 404 in this plane's
/// envelope, stating the sentence the surface the request addressed states
/// ([`stated_sentence`]).
#[must_use]
pub fn not_found_response(req: &RtRequest) -> RtResponse {
    let body = ::serde_json::json!({
        "message": stated_sentence(
            ::service_common::request_path(req.uri()),
            req.method(),
        ),
        "traceId": crate::state::new_trace_id(),
    });
    let mut response = RtResponse::new(
        StatusCode::try_from(NOT_FOUND_STATUS).expect("the status is a constant of this module"),
        SdkBody::from(body.to_string()),
    );
    response
        .headers_mut()
        .insert("content-type", JSON_CONTENT_TYPE);
    response
        .headers_mut()
        .insert(ERROR_TYPE_HEADER, RESOURCE_NOT_FOUND_EXCEPTION);
    response
}

/// The sentence stated for a request line this plane routes nowhere: the REST surface's own,
/// which names the path and the method, and the fixed [`NOT_FOUND`] everywhere else.
fn stated_sentence(path: &str, method: &str) -> String {
    if path.starts_with(REST_API_SUBTREE) {
        return uri_not_found(path, method);
    }
    NOT_FOUND.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::serde_json::Value;

    /// A request for `uri`, as the router hands one to this seam.
    fn request(method: &str, uri: &str) -> RtRequest {
        let mut req = RtRequest::new(SdkBody::empty());
        req.set_method(method).expect("a method the test states");
        req.set_uri(uri).expect("a target the test states");
        req
    }

    /// RULE: a request line this plane routes nowhere is 404, stating the path and the
    /// method on the REST surface and the fixed sentence everywhere else. The rows span
    /// both surfaces, the routes of each, the methods the URIs do not bind, a path no route
    /// covers at all, and a request line written in absolute form.
    #[test]
    fn a_request_line_this_plane_routes_nowhere_is_not_found() {
        // (case, method, the target, the sentence stated)
        let rows: Vec<(&str, &str, &str, String)> = vec![
            (
                "an unbound method on the publish URI",
                "PUT",
                "/topics/fleet%2Ftelemetry",
                NOT_FOUND.to_string(),
            ),
            (
                "an unbound method on the retained-message URI",
                "DELETE",
                "/retainedMessage/fleet%2Fstatus",
                NOT_FOUND.to_string(),
            ),
            (
                "an unbound method on the shadow document URI",
                "PUT",
                "/things/thing-1/shadow",
                NOT_FOUND.to_string(),
            ),
            (
                "an unbound method on the connection URI",
                "POST",
                "/connections/client-1",
                NOT_FOUND.to_string(),
            ),
            (
                "a path no route of this plane covers",
                "GET",
                "/nothing/here",
                NOT_FOUND.to_string(),
            ),
            (
                "an unbound method on the named-shadow listing URI",
                "POST",
                "/api/things/shadow/ListNamedShadowsForThing/thing-1",
                uri_not_found("/api/things/shadow/ListNamedShadowsForThing/thing-1", "POST"),
            ),
            (
                "an unbound method on the listing URI, with its query dropped",
                "DELETE",
                "/api/things/shadow/ListNamedShadowsForThing/thing-1?pageSize=10",
                uri_not_found(
                    "/api/things/shadow/ListNamedShadowsForThing/thing-1",
                    "DELETE",
                ),
            ),
            (
                "a path under the REST surface that no route covers",
                "GET",
                "/api/things/shadow/Unknown",
                uri_not_found("/api/things/shadow/Unknown", "GET"),
            ),
            (
                "an absolute-form request line states its path alone",
                "POST",
                "https://data.iot.example/api/things/shadow/ListNamedShadowsForThing/t",
                uri_not_found("/api/things/shadow/ListNamedShadowsForThing/t", "POST"),
            ),
        ];

        for (case, method, uri, expected) in rows {
            let answered = not_found_response(&request(method, uri));
            assert_eq!(
                answered.status().as_u16(),
                NOT_FOUND_STATUS,
                "case {case:?}: expected {NOT_FOUND_STATUS}, got {}",
                answered.status().as_u16()
            );
            assert_eq!(
                answered.headers().get(ERROR_TYPE_HEADER),
                Some(RESOURCE_NOT_FOUND_EXCEPTION),
                "case {case:?}: expected the shape the model binds to this status, got {:?}",
                answered.headers().get(ERROR_TYPE_HEADER)
            );
            let body: Value = ::serde_json::from_slice(
                answered.body().bytes().expect("a body built in memory"),
            )
            .expect("a JSON body");
            let stated = body.get("message").and_then(Value::as_str).unwrap_or_default();
            assert_eq!(
                stated, expected,
                "case {case:?}: expected the sentence {expected:?}, got {stated:?}"
            );
            let trace_id = body.get("traceId").and_then(Value::as_str).unwrap_or_default();
            assert!(
                !trace_id.is_empty(),
                "case {case:?}: expected the envelope's traceId, got {body}"
            );
        }
    }

    /// Two answers to the same request line carry two different correlation ids: the id
    /// identifies the call, not the route.
    #[test]
    fn each_answer_carries_its_own_correlation_id() {
        let req = request("PUT", "/topics/telemetry");
        let read = |resp: RtResponse| -> String {
            let body: Value =
                ::serde_json::from_slice(resp.body().bytes().expect("a body built in memory"))
                    .expect("a JSON body");
            body.get("traceId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let first = read(not_found_response(&req));
        let second = read(not_found_response(&req));
        assert_ne!(
            first, second,
            "expected a fresh correlation id per answer, got {first:?} twice"
        );
    }
}
