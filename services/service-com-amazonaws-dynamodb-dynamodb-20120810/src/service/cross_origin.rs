// SPDX-License-Identifier: CC0-1.0

//! What this endpoint tells a BROWSER about the answer it just gave.
//!
//! A DynamoDB endpoint is called from web pages as well as from SDKs and CLIs, and a browser
//! marks such a call by stating the page's own address in the [`ORIGIN`] request header. A
//! response to a request that states one carries two more headers, and a browser will not
//! hand the response to the page without them:
//!
//! * [`ALLOW_ORIGIN`], which says which pages may read the answer at all. Without it the
//!   fetch fails in the browser and the page sees a network error rather than the answer
//!   this endpoint sent.
//! * [`EXPOSE_HEADERS`], which says which of the response's OWN headers the page may read.
//!   A browser hides every other response header from a cross-origin answer, and the headers
//!   named here are the ones an AWS client reads beside the body: the id the response names
//!   its request by, the error class and sentence a refusal states, the date it was answered
//!   and the protocol it was answered in. Without it an SDK running in a page cannot
//!   classify a failure or quote a request id.
//!
//! Both values are FIXED text — the same for every caller, because the endpoint shares its
//! API with every origin and names the same four readable headers whatever it answered.
//! Nothing of the request reaches the response: the origin a page states is read only to
//! decide that a browser is asking, and is never echoed.
//!
//! # Every response, whichever layer produced it
//!
//! This is a statement about the HTTP ANSWER rather than about an operation, so it is made
//! wherever an answer is made, on a success and on a failure alike — the recorded wire shows
//! both headers on an error response as well as on a served call. The two layers every
//! response of this service passes through are the two this one hangs on, exactly as the
//! request id and the body checksum do (`super::reported`):
//!
//! * `super::OperationScopedClauseForm`, the dispatch every response an operation produced
//!   passes through, and `super::front_door::EndpointSurface`, the endpoint's own HTTP
//!   surface;
//! * [`CrossOriginStatedDefinition`], the definition wrapper, for a response NO operation
//!   produced: a routing failure, a transport failure detected up front, and every refusal
//!   decided before the dispatch — including the one a request from another site earns.
//!
//! Nothing else about a response changes: the status, the error class, every other header
//! and every byte of the body stay as the layer that produced them wrote them. Stating a
//! permission to READ an answer is not a decision to serve one: a request the emulator
//! refuses keeps its refusal, and only becomes legible to the page that sent it.
//!
//! # Why the origin decides it
//!
//! The recorded answers this is taken from are answers to requests that STATE one, and the
//! model declares nothing either way (the service shape carries no CORS configuration, so
//! `smithy_query(query="service_info")` reports none): a permission to read a response
//! across origins is a statement to a browser, and a request with no origin to answer for
//! is answered as it always was. That half is the standing cross-origin rule rather than a
//! recorded one, and it is the conservative half: it adds no header to a call no browser
//! made.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema_server::ProtocolError;
use smithy_server_runtime::{
    ErasedServiceDefinition, OperationRoutingTable, Refused, ServerHttpProtocol, ServiceIdentity,
    WireProtocol,
};

/// The request header a browser states the address of the page it acts for in. A request
/// without one is not a browser's cross-origin call, and is answered as it always was.
const ORIGIN: &str = "origin";

/// The response header naming which pages may read the answer.
const ALLOW_ORIGIN: &str = "access-control-allow-origin";

/// The one value this endpoint states it with: the API is shared with every origin, so the
/// answer is the wildcard rather than the address the asking page stated.
const SHARED_WITH_EVERY_ORIGIN: &str = "*";

/// The response header naming which of the response's own headers a page may read.
const EXPOSE_HEADERS: &str = "access-control-expose-headers";

/// The ones it names: the id a response names its request by, the class and the sentence a
/// refusal states, the date the answer was made, and the protocol it was answered in — the
/// headers an AWS client reads beside the body. Fixed text, stated in the spelling the wire
/// carries.
const EXPOSED_HEADERS: &str =
    "x-amzn-RequestId,x-amzn-ErrorType,x-amzn-ErrorMessage,Date,smithy-protocol";

/// Whether `req` states the origin of a page, which is what marks a browser's cross-origin
/// call. A header that carries nothing but whitespace states no origin.
fn states_an_origin(req: &RtRequest) -> bool {
    req.headers()
        .get(ORIGIN)
        .is_some_and(|origin| !origin.trim().is_empty())
}

/// `resp` carrying what this endpoint tells a browser about it, where `req` came from one.
///
/// A pure READ of the request: no state is consulted and none is written, and a response
/// that already states a permission keeps the one it has, so the two layers below can both
/// state it without one of them answering twice.
#[must_use]
pub fn stated(req: &RtRequest, mut resp: RtResponse) -> RtResponse {
    if !states_an_origin(req) {
        return resp;
    }
    for (name, value) in [
        (ALLOW_ORIGIN, SHARED_WITH_EVERY_ORIGIN),
        (EXPOSE_HEADERS, EXPOSED_HEADERS),
    ] {
        if resp.headers().get(name).is_none() {
            resp.headers_mut().insert(name, value);
        }
    }
    resp
}

/// A service's model-derived half whose every rendered response states what this endpoint
/// tells a browser (see the module docs) — the layer for a response NO operation produced.
///
/// Identity, the routing table, the protocol and every rendering come from the wrapped
/// definition untouched; only the two headers above are added. Generic over that definition
/// rather than over an engine, so this module names no generated type.
pub struct CrossOriginStatedDefinition<D> {
    inner: D,
}

impl<D: ErasedServiceDefinition> CrossOriginStatedDefinition<D> {
    /// Wrap a definition, stating the permission on every response it renders.
    pub const fn new(inner: D) -> Self {
        Self { inner }
    }
}

impl<D: ErasedServiceDefinition> ErasedServiceDefinition for CrossOriginStatedDefinition<D> {
    fn identity(&self) -> &ServiceIdentity {
        self.inner.identity()
    }

    fn protocol(&self) -> &dyn ServerHttpProtocol {
        self.inner.protocol()
    }

    fn routing_table(&self) -> &OperationRoutingTable {
        self.inner.routing_table()
    }

    fn routing_error_response(&self, req: &RtRequest) -> RtResponse {
        stated(req, self.inner.routing_error_response(req))
    }

    fn framework_error_response(&self, error: ProtocolError, req: &RtRequest) -> RtResponse {
        stated(req, self.inner.framework_error_response(error, req))
    }

    fn refusal_response(
        &self,
        error: ProtocolError,
        chosen: Option<Refused>,
        req: &RtRequest,
    ) -> RtResponse {
        stated(req, self.inner.refusal_response(error, chosen, req))
    }

    fn wire_protocol(&self, req: &RtRequest) -> WireProtocol<'_> {
        self.inner.wire_protocol(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::aws_smithy_runtime_api::http::StatusCode;
    use ::aws_smithy_types::body::SdkBody;

    /// One request: the headers it carries.
    fn request(headers: &[(&str, &str)]) -> RtRequest {
        let mut req = RtRequest::new(SdkBody::empty());
        req.set_method("POST").expect("a valid method");
        req.set_uri("/").expect("a valid URI");
        for (name, value) in headers {
            req.headers_mut()
                .append((*name).to_string(), (*value).to_string());
        }
        req
    }

    /// One response of the shape some layer of this service produces.
    fn response(status: u16, body: &str) -> RtResponse {
        RtResponse::new(
            StatusCode::try_from(status).expect("a valid status"),
            SdkBody::from(body.to_string()),
        )
    }

    /// One row of [`a_request_that_states_an_origin_is_answered_with_the_permission`]: the
    /// case, the request's headers, the status the layer answered, and whether a permission
    /// is stated.
    type PermissionRow<'r> = (&'r str, &'r [(&'r str, &'r str)], u16, bool);

    /// The permission is stated for a request that states an origin and withheld from one
    /// that does not, whatever the response carries: the rows differ along the status, the
    /// body and whether the request is a browser's.
    #[test]
    fn a_request_that_states_an_origin_is_answered_with_the_permission() {
        // (case, the request's headers, the status answered, whether a permission is stated)
        let rows: [PermissionRow<'_>; 7] = [
            (
                "a served call from a page",
                &[("origin", "https://app.example.com")],
                200,
                true,
            ),
            (
                "a refusal of a call from a page",
                &[("origin", "https://app.example.com")],
                400,
                true,
            ),
            (
                "a denial of a call from a page",
                &[("origin", "https://app.example.com")],
                403,
                true,
            ),
            (
                "a server fault answered to a page",
                &[("origin", "http://localhost:5173")],
                500,
                true,
            ),
            ("a call from an SDK, which states no origin", &[], 200, false),
            (
                "a refusal of a call from an SDK",
                &[("x-amz-target", "DynamoDB_20120810.ListTables")],
                400,
                false,
            ),
            (
                "an origin header carrying nothing, which states none",
                &[("origin", "  ")],
                200,
                false,
            ),
        ];
        for (case, headers, status, permitted) in rows {
            let answered = stated(&request(headers), response(status, "{}"));
            let read = |name: &str| answered.headers().get(name).map(str::to_string);
            let expected_allow = permitted.then(|| SHARED_WITH_EVERY_ORIGIN.to_string());
            let expected_expose = permitted.then(|| EXPOSED_HEADERS.to_string());
            assert_eq!(
                read(ALLOW_ORIGIN),
                expected_allow,
                "case {case:?}: expected {expected_allow:?} as the origins that may read it, \
                 got {:?}",
                read(ALLOW_ORIGIN)
            );
            assert_eq!(
                read(EXPOSE_HEADERS),
                expected_expose,
                "case {case:?}: expected {expected_expose:?} as the readable headers, got {:?}",
                read(EXPOSE_HEADERS)
            );
            assert_eq!(
                answered.status().as_u16(),
                status,
                "case {case:?}: the status the layer answered is untouched, got {:?}",
                answered.status()
            );
            assert_eq!(
                answered.body().bytes(),
                Some(&b"{}"[..]),
                "case {case:?}: the body the layer answered is untouched, got {:?}",
                answered.body().bytes()
            );
        }
    }

    /// Stating it twice states it once: a response that already carries a permission keeps
    /// the one it has, so the dispatch and the definition wrapper cannot disagree.
    #[test]
    fn a_response_that_already_states_a_permission_keeps_it() {
        let origin = [("origin", "https://app.example.com")];
        let once = stated(&request(&origin), response(200, "{}"));
        let twice = stated(&request(&origin), once);
        for name in [ALLOW_ORIGIN, EXPOSE_HEADERS] {
            let values: Vec<&str> = twice.headers().get_all(name).collect();
            assert_eq!(
                values.len(),
                1,
                "case the header {name:?} stated twice: expected one value, got {values:?}"
            );
        }
    }
}
