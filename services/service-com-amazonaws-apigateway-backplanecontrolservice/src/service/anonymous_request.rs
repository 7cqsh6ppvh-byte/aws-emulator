// SPDX-License-Identifier: CC0-1.0

//! The request that reaches this control plane's own address carrying NO credential: which
//! of them this service answers at all, and how it words the refusal.
//!
//! # Which requests this service answers
//!
//! The front door picks the service a request addresses from its SigV4 credential scope,
//! then from `X-Amz-Target`, then from the service label of its `Host`
//! (`::emulator_server::resolve_route_key`). A client that reaches this emulator on the
//! address it serves itself on — a loopback host, which names no service — and signs
//! nothing presents none of the three, so the dispatcher can pick no service for it and
//! answers that it knows no such service. That is a routing diagnostic about the emulator,
//! for a request whose URI names an operation of this service perfectly well: AWS's REST
//! endpoint answers it 403, telling the caller to present a credential, and a caller that
//! reads 404 concludes the API does not exist and stops instead of signing.
//!
//! So this service also claims the request whose URI path lies in its OWN model-derived
//! path space ([`crate::ROUTE_PATH_SEGMENTS`], the same list the framework's route-key claim
//! matches on) while NOTHING in it names a service. The narrowing is what keeps one claimant
//! per request: a request naming ANOTHER service — in its credential scope, its target or
//! its host — is that service's whatever its path spells, and a path outside this model's
//! segments (its V2 peer's `/v2/…` among them) is claimed here no more than it is claimed by
//! the route-key rule.
//!
//! # How the refusal is worded
//!
//! Claiming it brings the request to the layer that authenticates it, which refuses a
//! request presenting no credential with the emulator's own generic authorization wording.
//! AWS keeps that class apart: a caller that presented NOTHING is told its request is
//! missing an authentication token — the answer that sends a client to credential
//! DISCOVERY — rather than that a credential it never sent is unknown or that a policy
//! denied it.
//!
//! The rule is the tree's own ([`::service_common::authentication_refusal`], whose module
//! docs carry it): a refusal the authentication layer named is restated from the layer's
//! verdict and from WHICH SigV4 presentation the request carried, never from any credential
//! value. What belongs to THIS endpoint, and so what lives here, is the class it names that
//! failure and the sentence it words it with — API Gateway answers its own
//! [`MISSING_CREDENTIAL_CLASS`] and [`MISSING_CREDENTIAL_MESSAGE`], which is why the shared
//! vocabulary states none for it
//! ([`::service_common::authentication_refusal::StatedAuthenticationRefusal::missing_credential`]
//! documents exactly that case). Every other authentication class keeps the words it
//! already has, and so does every refusal of a request addressed to the `execute-api` DATA
//! plane, which words its own from the api's records ([`missing_credential_refusal`] states
//! that narrowing).
//!
//! Nothing here reads a credential, a secret or any stored state: a request is read for
//! which presentation it carries and for the path it addresses, never for a value in either,
//! and the sentence is fixed text. The status and the error envelope stay with the protocol
//! that owns them.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_schema_server::ProtocolError;
use ::smithy_server_runtime::{
    ErasedServiceDefinition, OperationRoutingTable, Refused, ServerHttpProtocol, ServiceIdentity,
    WireProtocol,
};

/// The exception shape API Gateway names a request that presented no credential at all to
/// its REST control plane, as the `x-amzn-errortype` header and the body's `__type` carry
/// it.
pub const MISSING_CREDENTIAL_CLASS: &str = "MissingAuthenticationTokenException";

/// How API Gateway words it: fixed text with no part taken from the request or from any
/// state, so a caller that sent no credentials learns that it sent none and nothing about
/// this account.
pub const MISSING_CREDENTIAL_MESSAGE: &str = "Missing Authentication Token";

/// Whether these parts address THIS control plane while naming no service at all — the
/// request the dispatcher can pick no service for (see the module docs).
///
/// Both halves are read through the owners of their rule: the routing key through the front
/// door's own resolver, and the path space through the generated, model-derived segment list
/// the framework's route-key claim matches on. So this claims exactly the requests that rule
/// would have claimed had the client named this service.
#[must_use]
pub fn addresses_this_control_plane(parts: &::http::request::Parts) -> bool {
    if ::emulator_server::resolve_route_key(parts).is_some() {
        return false;
    }
    addresses_the_control_plane_surface(parts.uri.path())
}

/// Whether `path` lies in this control plane's own modelled path space: its leading segment
/// is one the generated [`crate::ROUTE_PATH_SEGMENTS`] declares, by the exact segment
/// equality the framework's own claim applies.
fn addresses_the_control_plane_surface(path: &str) -> bool {
    let leading = path.trim_start_matches('/').split('/').next();
    leading.is_some_and(|leading| crate::ROUTE_PATH_SEGMENTS.contains(&leading))
}

/// How this endpoint words the authentication refusal of `req`, or `None` when it keeps the
/// answer the layer below states for it.
///
/// `Some` for exactly one class: a request addressed to THIS CONTROL PLANE'S surface that
/// presented no SigV4 credential at all. Two things are therefore read, and nothing else:
///
/// * WHAT the request presented, through the tree's one reading of a SigV4 presentation
///   ([`::service_common::authentication_refusal::presented_credential`]) over both of
///   SigV4's presentations — a refusal about a credential that WAS presented (a key id that
///   resolved to nothing, a signature that did not verify) is not this class;
/// * WHICH surface it addressed, because this class is the CONTROL PLANE's answer. A request
///   to a DEPLOYED STAGE's invoke path is the `execute-api` data plane's, and that plane
///   words its own refusals from the api's own records
///   ([`crate::service::invoke::gateway_refusal`], which has a missing-token refusal of its
///   own and a gateway response a developer can customize); one taken for such a request —
///   including the front door's refusal of a request a browser sent from another site — is
///   left exactly as the layer that took it worded it, so no refusal of the data plane is
///   restated in the control plane's vocabulary.
fn missing_credential_refusal(req: &RtRequest) -> Option<Refused> {
    let path = req.uri().split('?').next().unwrap_or_default();
    if !addresses_the_control_plane_surface(::service_common::uri_path(path)) {
        return None;
    }
    let presented = ::service_common::authentication_refusal::presented_credential(req);
    (!presented.credential).then(|| Refused {
        code: MISSING_CREDENTIAL_CLASS.to_string(),
        message: MISSING_CREDENTIAL_MESSAGE.to_string(),
    })
}

/// This service's model-derived half with the refusal of a request that presented NO
/// credential stated as this endpoint states it (see the module docs).
///
/// Identity, the routing table, the protocol and every other rendering come from the wrapped
/// definition untouched — nothing model-derived is restated here. Generic over that
/// definition rather than over an engine, so this module names no generated type.
pub struct MissingCredentialDefinition<D> {
    inner: D,
}

impl<D: ErasedServiceDefinition> MissingCredentialDefinition<D> {
    /// Wrap a definition, naming the missing-credential class the way this endpoint names
    /// it.
    pub const fn new(inner: D) -> Self {
        Self { inner }
    }
}

impl<D: ErasedServiceDefinition> ErasedServiceDefinition for MissingCredentialDefinition<D> {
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
        self.inner.routing_error_response(req)
    }

    fn framework_error_response(&self, error: ProtocolError, req: &RtRequest) -> RtResponse {
        self.inner.framework_error_response(error, req)
    }

    fn refusal_response(
        &self,
        error: ProtocolError,
        chosen: Option<Refused>,
        req: &RtRequest,
    ) -> RtResponse {
        // Restated from the layer's own verdict and the request's presentation, ahead of any
        // wording chosen without seeing either: a request that presented nothing is missing
        // a credential and is not carrying an unknown one, however the refusal was worded.
        let stated = match &error {
            ProtocolError::Unauthenticated { .. } => missing_credential_refusal(req),
            _ => None,
        };
        self.inner.refusal_response(error, stated.or(chosen), req)
    }

    fn wire_protocol(&self, req: &RtRequest) -> WireProtocol<'_> {
        self.inner.wire_protocol(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts a claim is decided from: the URI this emulator was reached on, and the
    /// headers the routing key is read from.
    fn parts(path_and_query: &str, host: &str, authorization: Option<&str>) -> ::http::request::Parts {
        let mut builder = ::http::Request::builder()
            .method("GET")
            .uri(format!("https://{host}{path_and_query}"))
            .header("host", host);
        if let Some(authorization) = authorization {
            builder = builder.header("authorization", authorization);
        }
        builder
            .body(())
            .expect("the request is well formed")
            .into_parts()
            .0
    }

    /// A credential scope naming `signing_name`; no signature is read by a routing key.
    fn scope(signing_name: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/{signing_name}/\
             aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
        )
    }

    /// RULE: a request naming no service is claimed exactly when its leading path segment is
    /// one this model binds; a request naming any service is left to the route-key rule.
    #[test]
    fn only_this_models_own_path_space_is_claimed_for_a_request_naming_no_service() {
        // Rows differ along the path family, the depth of the path, the query, the host and
        // which service the request names.
        let rows: &[(&str, &str, &str, Option<&str>, bool)] = &[
            (
                "the issue's own unsigned call on the emulator's address",
                "/restapis/abc1230000",
                "127.0.0.1:9297",
                None,
                true,
            ),
            (
                "a deep unsigned path under /restapis",
                "/restapis/abc1230000/resources",
                "127.0.0.1:9297",
                None,
                true,
            ),
            (
                "an unsigned collection path with a query",
                "/apikeys?includeValues=true",
                "localhost:9297",
                None,
                true,
            ),
            (
                "an unsigned singleton path",
                "/account",
                "127.0.0.1:9297",
                None,
                true,
            ),
            (
                "the V2 peer's path space, unsigned",
                "/v2/apis",
                "127.0.0.1:9297",
                None,
                false,
            ),
            (
                "a near miss of this model's own segment, unsigned",
                "/restapisextra",
                "127.0.0.1:9297",
                None,
                false,
            ),
            (
                "the root path, unsigned",
                "/",
                "127.0.0.1:9297",
                None,
                false,
            ),
            (
                "this service's own path, named by its credential scope",
                "/restapis/abc1230000",
                "127.0.0.1:9297",
                Some(&scope("apigateway")),
                false,
            ),
            (
                "this service's own path, named by another service's scope",
                "/restapis/abc1230000",
                "127.0.0.1:9297",
                Some(&scope("s3")),
                false,
            ),
            (
                "this service's own path on its own endpoint host",
                "/restapis/abc1230000",
                "apigateway.us-east-1.amazonaws.com",
                None,
                false,
            ),
        ];

        for (case, path_and_query, host, authorization, claimed) in rows {
            let parts = parts(path_and_query, host, *authorization);
            let addressed = addresses_this_control_plane(&parts);
            assert_eq!(
                addressed, *claimed,
                "case {case:?}: expected the claim of {path_and_query} on {host} to be \
                 {claimed}, got {addressed}"
            );
        }
    }

    /// RULE: the missing-credential class is stated for exactly the requests that addressed
    /// THIS CONTROL PLANE and presented no credential in either of SigV4's presentations;
    /// one that presented a credential, and one addressed to a deployed stage's invoke path,
    /// keep the words the layer below gave them.
    #[test]
    fn only_a_request_that_presented_nothing_is_the_missing_credential_class() {
        // (case, the path addressed, the `authorization` header, the query string, whether
        // it is restated)
        let rows: &[(&str, &str, Option<&str>, &str, bool)] = &[
            (
                "no authorization header and no query",
                "/restapis",
                None,
                "",
                true,
            ),
            (
                "an authorization header naming another scheme",
                "/restapis/abc1230000",
                Some("Basic YWxpY2U6c2VjcmV0"),
                "",
                true,
            ),
            (
                "a query string carrying no SigV4 credential",
                "/apikeys",
                None,
                "limit=25",
                true,
            ),
            (
                "a SigV4 header presentation",
                "/restapis",
                Some(
                    "AWS4-HMAC-SHA256 \
                     Credential=EMULATORTESTKEY12345/20260101/us-east-1/apigateway/aws4_request, \
                     SignedHeaders=host, Signature=0",
                ),
                "",
                false,
            ),
            (
                "a presigned query presentation",
                "/restapis",
                None,
                "X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=EMULATORTESTKEY12345%2F\
                 20260101%2Fus-east-1%2Fapigateway%2Faws4_request&X-Amz-Signature=0",
                false,
            ),
            (
                "a deployed stage's invoke path, which the data plane words itself",
                "/live/private",
                None,
                "",
                false,
            ),
            (
                "the same invoke path addressed with the api id in it",
                "/abc1230000/live/private",
                None,
                "",
                false,
            ),
        ];

        for (case, path, authorization, query, restated) in rows {
            let uri = if query.is_empty() {
                format!("https://apigateway.us-east-1.amazonaws.com{path}")
            } else {
                format!("https://apigateway.us-east-1.amazonaws.com{path}?{query}")
            };
            let mut request = RtRequest::new(::aws_smithy_types::body::SdkBody::empty());
            request.set_uri(uri).expect("the request uri is well formed");
            if let Some(authorization) = authorization {
                request.headers_mut().insert("authorization", *authorization);
            }
            let stated = missing_credential_refusal(&request);
            assert_eq!(
                stated.is_some(),
                *restated,
                "case {case:?}: expected restated={restated}, got {stated:?}"
            );
            if let Some(stated) = stated {
                assert_eq!(
                    (stated.code.as_str(), stated.message.as_str()),
                    (MISSING_CREDENTIAL_CLASS, MISSING_CREDENTIAL_MESSAGE),
                    "case {case:?}: expected the missing-credential class and its sentence, \
                     got {stated:?}"
                );
            }
        }
    }
}
