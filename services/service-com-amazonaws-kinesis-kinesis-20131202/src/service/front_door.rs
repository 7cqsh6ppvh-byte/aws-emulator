// SPDX-License-Identifier: CC0-1.0

//! The endpoint's own HTTP surface: the METHOD this api is dispatched on, and what the
//! endpoint answers a request that arrives on any other.
//!
//! This endpoint is an HTTP endpoint before it is an API. Its model declares the `awsJson1_1`
//! protocol alone (`smithy_query(query="service_info")`), and that is a body-only RPC
//! protocol: no operation of it publishes an HTTP binding of its own
//! (`smithy_query(query="operation", operation="PutRecords")` reports no `http`), every
//! operation is named out of band in `X-Amz-Target`, and so the endpoint dispatches its whole
//! API on ONE method ([`API_METHOD`]). A request arriving with any other verb is therefore
//! not a request this endpoint routes to an operation at all — it names no route here — and it
//! is answered as such BEFORE any operation of this model is reached, which is why the gate
//! lives at the dispatch seam ([`super::EmulatedService::override_operation`]) rather than in
//! any handler.
//!
//! Which METHOD this endpoint dispatches on is this service's own fact and is what this module
//! states. The ANSWER to a request no route was found for is not: it is the same at every
//! endpoint — the bare element naming the fault under the missing-route status, carrying
//! nothing of the request and announcing no media type — so it is the tree's one statement of
//! it ([`::service_common::front_door::UnroutedRoute`]) rather than a copy here. It is
//! deliberately NOT one of this service's modelled errors: those are what an operation answers
//! a request it RECEIVED, and no operation receives this one. Nothing is read and nothing is
//! written for it — a write that arrives on a verb the endpoint does not dispatch lands
//! nothing on any stream, which is the whole point of answering it here.

use aws_smithy_runtime_api::http::Request as RtRequest;

/// The method this endpoint dispatches its API on: every call of this protocol is a POST,
/// which is what a body-only RPC protocol with no per-operation HTTP binding leaves. Matched
/// exactly, because an HTTP method is a case-sensitive token and this endpoint dispatches no
/// other spelling of it.
const API_METHOD: &str = "POST";

/// Whether `req` is one this endpoint DISPATCHES to an operation at all: it arrived on the one
/// method the API is served on.
///
/// Read from the request line alone, exactly as a front door decides it: nothing here reads
/// the body, the target or any stored state.
#[must_use]
pub(super) fn dispatched(req: &RtRequest) -> bool {
    req.method() == API_METHOD
}

#[cfg(test)]
mod tests {
    use super::*;

    use aws_smithy_types::body::SdkBody;

    /// A request arriving with `method`.
    fn request(method: &str) -> RtRequest {
        let mut req = RtRequest::new(SdkBody::empty());
        req.set_method(method).expect("a valid method");
        req.set_uri("/").expect("a valid uri");
        req
    }

    /// RULE: this endpoint dispatches its API on ONE method, and a request arriving on any
    /// other names no route here.
    #[test]
    fn only_the_protocols_own_method_is_dispatched() {
        // The rows vary the verb: the one the API is dispatched on, the verbs a client of an
        // HTTP api reaches for (read, replace, remove, patch, metadata, options), and that one
        // method spelled in another case, which is another method.
        let rows: &[(&str, &str, bool)] = &[
            (
                "the method this protocol's calls are made with",
                "POST",
                true,
            ),
            ("a read verb", "GET", false),
            ("a replace verb", "PUT", false),
            ("a remove verb", "DELETE", false),
            ("a patch verb", "PATCH", false),
            ("a metadata verb", "HEAD", false),
            ("an options verb", "OPTIONS", false),
            (
                "the API's own method spelled in lower case, which is another method",
                "post",
                false,
            ),
        ];
        for (case, method, expected) in rows {
            let actual = dispatched(&request(method));
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected dispatched {expected}, got {actual}"
            );
        }
    }

    /// RULE: the answer to a request this endpoint binds no route for is the bare element
    /// naming the fault, under the missing-route status, with nothing of the request in it.
    #[test]
    fn a_request_no_route_is_bound_for_is_answered_with_the_bare_element() {
        let answer = ::service_common::front_door::unrouted_route_response();
        assert_eq!(
            answer.status().as_u16(),
            ::service_common::front_door::UNROUTED_ROUTE_STATUS,
            "expected the missing-route status, got {}",
            answer.status().as_u16()
        );
        let body = answer.body().bytes().unwrap_or_default();
        assert_eq!(
            String::from_utf8_lossy(body),
            ::smithy_server_runtime::UNRECOGNISED_PROTOCOL_BODY,
            "expected the bare element naming the fault, got {:?}",
            String::from_utf8_lossy(body)
        );
    }
}
