// SPDX-License-Identifier: CC0-1.0

//! How this endpoint answers a request that presented NO credential at all to an operation
//! that requires one.
//!
//! Most of this service's API is the credential exchange a client performs BEFORE it holds
//! any Amazon Web Services credential — the model marks `GetId`, `GetOpenIdToken`,
//! `GetCredentialsForIdentity` and `UnlinkIdentity` `@optionalAuth`
//! (`smithy_query(query="digest")`) — and every other operation, the whole control plane
//! among them, is SigV4-signed. A call to one of those that carries no SigV4 presentation
//! never named a caller to look up: nothing was presented, so nothing could be resolved and
//! nothing could be denied. AWS answers that one failure with a class of its own, the class
//! that says "you sent no credentials" and sends a client to credential DISCOVERY rather
//! than to key validity or to policy ([`MISSING_CREDENTIAL_CLASS`]).
//!
//! The emulator's authentication layer reports its own generic unknown-credential verdict
//! (`AccessDenied`) for that case, which is an AUTHORIZATION denial — what a KNOWN principal
//! is answered for an action its policies do not permit. With the two collapsed, a client
//! whose credential chain came up EMPTY is told it has a permissions problem, and the
//! unsigned-versus-signed boundary of this public API is unobservable.
//!
//! The rule is the tree's own ([`::service_common::authentication_refusal`], whose module
//! docs carry it): a refusal the authentication layer named is restated from the layer's
//! verdict and from WHICH SigV4 presentation the request carried, never from any credential
//! value, and a request that presented nothing is the missing-credential class. What is this
//! endpoint's own, and so what lives here, is the CLASS it names that failure and the
//! sentence it words it with — this service answers a namespaced exception shape where the
//! `awsQuery` identity services answer an unqualified code, so the shared vocabulary states
//! none for it ([`::service_common::authentication_refusal::StatedAuthenticationRefusal::missing_credential`]
//! documents exactly that case).
//!
//! Nothing here reads a credential, a secret or any stored state, and nothing of the request
//! is echoed back: the request is read only for which presentation it carries, and the
//! sentence is fixed text. The status and the error envelope stay with the protocol that
//! owns them.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema_server::ProtocolError;
use smithy_server_runtime::{
    ErasedServiceDefinition, OperationRoutingTable, Refused, ServerHttpProtocol, ServiceIdentity,
    WireProtocol,
};

/// The exception shape AWS names a request that presented no credential at all to a signed
/// operation of this service: the missing-credential class, in the namespaced spelling this
/// `awsJson1_1` endpoint answers it with.
pub const MISSING_CREDENTIAL_CLASS: &str = "MissingAuthenticationTokenException";

/// How AWS words it: the fixed sentence for that one condition, with no part taken from the
/// request or from any state — a caller that sent no credentials learns that it sent none and
/// nothing about this account.
pub const MISSING_CREDENTIAL_MESSAGE: &str = "Missing Authentication Token";

/// How this endpoint words the authentication refusal of `req`, or `None` when the refusal is
/// about a credential that WAS presented — an access key id that resolved to nothing, a
/// signature that did not verify — which keeps the answer the layer below states for it.
///
/// What the request presented is read through the tree's one reading of a SigV4 presentation
/// ([`::service_common::authentication_refusal::presented_credential`]), over both of SigV4's
/// two presentations, so this answers for exactly the requests that offered nothing to
/// resolve.
fn missing_credential_refusal(req: &RtRequest) -> Option<Refused> {
    let presented = ::service_common::authentication_refusal::presented_credential(req);
    (!presented.credential).then(|| Refused {
        code: MISSING_CREDENTIAL_CLASS.to_string(),
        message: MISSING_CREDENTIAL_MESSAGE.to_string(),
    })
}

/// A service's model-derived half with the refusal of an UNSIGNED request to a signed
/// operation stated as this endpoint states it (see the module docs).
///
/// Identity, the routing table, the protocol and every other rendering come from the wrapped
/// definition untouched — nothing model-derived is restated here. Generic over that
/// definition rather than over an engine, so this module names no generated type.
pub struct MissingCredentialDefinition<D> {
    inner: D,
}

impl<D: ErasedServiceDefinition> MissingCredentialDefinition<D> {
    /// Wrap a definition, naming the missing-credential class the way this endpoint names it.
    pub const fn new(inner: D) -> Self {
        Self { inner }
    }

    /// The wrapped definition, for a caller that needs a decision this wrapper does not
    /// change — whether the routing table can serve a request, say.
    pub const fn inner(&self) -> &D {
        &self.inner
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
        // wording chosen without seeing either: a request that presented nothing is missing a
        // credential and is not carrying an unknown one, however the refusal was worded.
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

    /// The two presentations SigV4 defines, and the absence of either: the one thing about a
    /// request this layer reads.
    ///
    /// RULE: a refusal is restated as the missing-credential class exactly when the request
    /// presented no credential in either presentation — a header naming no AWS signature is
    /// no presentation — and is left to the layer below when one was presented.
    #[test]
    fn only_a_request_that_presented_nothing_is_the_missing_credential_class() {
        // (case, the `authorization` header, the query string, whether it is restated)
        let rows: &[(&str, Option<&str>, &str, bool)] = &[
            ("no authorization header and no query", None, "", true),
            (
                "an authorization header naming another scheme",
                Some("Basic YWxpY2U6c2VjcmV0"),
                "",
                true,
            ),
            (
                "a query string carrying no SigV4 credential",
                None,
                "Action=CreateIdentityPool",
                true,
            ),
            (
                "a SigV4 header presentation",
                Some(
                    "AWS4-HMAC-SHA256 \
                     Credential=EMULATORTESTKEY12345/20260101/us-east-1/cognito-identity/\
                     aws4_request, SignedHeaders=host, Signature=0",
                ),
                "",
                false,
            ),
            (
                "a presigned query presentation",
                None,
                "X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=EMULATORTESTKEY12345%2F\
                 20260101%2Fus-east-1%2Fcognito-identity%2Faws4_request&X-Amz-Signature=0",
                false,
            ),
        ];

        for (case, authorization, query, restated) in rows {
            let uri = if query.is_empty() {
                "https://cognito-identity.us-east-1.amazonaws.com/".to_string()
            } else {
                format!("https://cognito-identity.us-east-1.amazonaws.com/?{query}")
            };
            let mut request = RtRequest::new(::aws_smithy_types::body::SdkBody::from("{}"));
            request
                .set_uri(uri)
                .expect("case: the request uri is well formed");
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
                    "case {case:?}: expected the missing-credential class and its sentence, got \
                     {stated:?}"
                );
            }
        }
    }
}
