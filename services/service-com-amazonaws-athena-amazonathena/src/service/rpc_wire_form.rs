// SPDX-License-Identifier: CC0-1.0

//! The SECOND wire form this service answers: the awsJson RPC form, `POST /` with
//! `X-Amz-Target: <service shape>.<Operation>` and an `application/x-amz-json-1.1` body.
//!
//! # The rule
//!
//! A request is read and answered in the wire form IT NAMES. The framework already states
//! that rule per request — `smithy_server_runtime::wire_protocol` reads the form a request
//! names off its headers and path alone (an `x-amz-target` header or an
//! `application/x-amz-json-*` content type names the awsJson family) and every step of the
//! request, from the operation lookup to every error envelope, uses the protocol it picked.
//! What it picks from is the set the MODEL declares, and this model declares one form, so a
//! request naming the RPC form resolves no operation at all: the generated routing table is
//! keyed by the method and URI pattern of each operation's `@http` binding, and an RPC
//! request addresses none of those patterns — it carries the operation's name in its target
//! header and every input member in its JSON body. Such a request has to be answered by the
//! operation its target names, read out of that body, in that form's own codec and envelope.
//!
//! That is what an AWS SDK or the AWS CLI sends this service: one `POST /` per call, the
//! operation in `X-Amz-Target` and the whole input as JSON, and the answers it reads back
//! carry the awsJson `1.1` media type — success, modelled error and framework refusal alike.
//!
//! # How it is served
//!
//! [`AlsoServingTheRpcForm`] wraps this service's model-derived half and answers the ONE
//! question the per-request selection asks — which protocol a request is served in — for the
//! form the model cannot declare: a request that names the RPC form is served in that form's
//! codec, paired with its own error envelope, and every other request is served exactly as
//! the generated entry serves it. Nothing else is restated: identity, the routing table and
//! every renderer of the other form come from the wrapped definition untouched.
//!
//! Because that one answer is what the whole walk reads, serving it is all this module does:
//! the router resolves the operation with the selected protocol's routing key (the segment
//! after the target's last dot, which is the operation shape name the table is keyed by), the
//! centralized walk deserializes the input with the selected codec (the whole JSON body, so a
//! member the other form binds to a path segment or a query parameter is read out of the body
//! where an RPC client puts it), and the output, the modelled errors and the framework's own
//! refusals are rendered in that codec and that envelope. The service's own seams are
//! unchanged and apply to both forms: the refusal wording
//! ([`super::input_validation::stated_refusal`]) and the wrapper that completes a refusal body
//! ([`super::input_validation::REFUSAL_BODY`]) are reached for an RPC call exactly as they are
//! for a call in the modelled form.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema_server::ProtocolError;
use smithy_server_runtime::{
    ErasedServiceDefinition, OperationRoutingTable, PreDispatchProtocol, Refused,
    ServerHttpProtocol, ServiceIdentity, WireProtocol, WireProtocolKind,
};

/// The media type the RPC form of THIS service carries its bodies under, and the one its
/// answers are announced with.
///
/// One value, because the service publishes one version of that form: `1.1`, which is the
/// version its own clients send. The awsJson family is ONE wire form whose members differ in
/// the version they announce and in nothing else — both read and write the same JSON body
/// with the same codec — so a request that announces another version of the family is read
/// and answered in the version this service publishes, rather than being answered under a
/// version it does not publish.
const AWS_JSON_1_1_CONTENT_TYPE: &str = "application/x-amz-json-1.1";

/// Whether `req` names the awsJson RPC form.
///
/// Read by the FRAMEWORK's own rule for which form a request names
/// (`smithy_server_runtime::WireProtocolKind::detect`: an `x-amz-target` header or an
/// `application/x-amz-json-*` content type, whatever version it names), so this service
/// cannot recognise the form differently from the layer that serves it. Every other request —
/// including every call on the routes this model binds, which carries neither marker — names
/// the form the model declares and is left to it.
#[must_use]
pub(crate) fn names_the_rpc_form(req: &RtRequest) -> bool {
    WireProtocolKind::detect(req) == Some(WireProtocolKind::AwsJson)
}

/// This service's model-derived half, serving a request that names the awsJson RPC form in
/// that form ([module docs](self)).
///
/// Generic over the definition it wraps so it can hold the generated entry or another wrapper
/// around it.
pub(crate) struct AlsoServingTheRpcForm<D> {
    /// The wrapped definition: identity, the routing table, the declared protocol and every
    /// renderer of the modelled form.
    inner: D,
    /// The codec a request in the RPC form is read and answered with, built once with the
    /// definition rather than per request — the vended awsJson `1.1` protocol, whose routing
    /// key is the operation its target names.
    protocol: Box<dyn ServerHttpProtocol>,
}

impl<D: ErasedServiceDefinition> AlsoServingTheRpcForm<D> {
    /// Wrap a definition — the generated entry, or another wrapper around it.
    pub(crate) fn new(inner: D) -> Self {
        Self {
            inner,
            protocol: Box::new(aws_smithy_schema_server::AwsJson11()),
        }
    }

    /// The protocol a request in the RPC form is served in: that form's codec paired with its
    /// own error envelope, so a body and the envelope of a failure beside it can never come
    /// from two forms.
    fn rpc_form(&self) -> WireProtocol<'_> {
        WireProtocol::new(
            self.protocol.as_ref(),
            PreDispatchProtocol::Json {
                content_type: AWS_JSON_1_1_CONTENT_TYPE,
                // The awsJson family conveys the error shape in the body's `__type`, which is
                // where a client of this form reads it; no such header is sent on it.
                errortype_header: false,
            },
        )
    }
}

impl<D: ErasedServiceDefinition> ErasedServiceDefinition for AlsoServingTheRpcForm<D> {
    fn identity(&self) -> &ServiceIdentity {
        self.inner.identity()
    }

    fn protocol(&self) -> &dyn ServerHttpProtocol {
        // The legacy request-independent accessor: the protocol the model declares, which is
        // the wrapped definition's. The protocol a request is SERVED in is
        // [`Self::wire_protocol`].
        self.inner.protocol()
    }

    fn routing_table(&self) -> &OperationRoutingTable {
        self.inner.routing_table()
    }

    fn routing_error_response(&self, req: &RtRequest) -> RtResponse {
        if names_the_rpc_form(req) {
            return self.rpc_form().routing_error_response(req);
        }
        self.inner.routing_error_response(req)
    }

    fn framework_error_response(&self, error: ProtocolError, req: &RtRequest) -> RtResponse {
        if names_the_rpc_form(req) {
            return self.rpc_form().framework_error_response(error);
        }
        self.inner.framework_error_response(error, req)
    }

    fn refusal_response(
        &self,
        error: ProtocolError,
        chosen: Option<Refused>,
        req: &RtRequest,
    ) -> RtResponse {
        if names_the_rpc_form(req) {
            return self.rpc_form().refusal_response(error, chosen);
        }
        self.inner.refusal_response(error, chosen, req)
    }

    fn wire_protocol(&self, req: &RtRequest) -> WireProtocol<'_> {
        if names_the_rpc_form(req) {
            return self.rpc_form();
        }
        self.inner.wire_protocol(req)
    }
}

#[cfg(test)]
mod tests {
    use super::names_the_rpc_form;
    use aws_smithy_runtime_api::http::Request as RtRequest;
    use aws_smithy_types::body::SdkBody;

    /// One request carrying `headers`, addressed to `path`.
    fn request(path: &str, headers: &[(&str, &str)]) -> RtRequest {
        let mut req = RtRequest::new(SdkBody::empty());
        req.set_uri(path).expect("a valid uri");
        for (name, value) in headers {
            req.headers_mut()
                .append((*name).to_string(), (*value).to_string());
        }
        req
    }

    /// One row of the table below: the case, the path the request is addressed to, the
    /// headers it carries, and whether it names the RPC form. Named so the row type stays
    /// simple enough to read.
    type FormCase = (
        &'static str,
        &'static str,
        &'static [(&'static str, &'static str)],
        bool,
    );

    /// RULE: which form a request names is read off its own markers — the rows span the
    /// target header, the RPC media type, both together, and every form of a call on the
    /// routes this model binds, which names neither.
    #[test]
    fn the_rpc_form_is_named_by_its_own_markers() {
        // (case, path, headers, whether the request names the RPC form)
        let rows: &[FormCase] = &[
            (
                "the target header alone",
                "/",
                &[("x-amz-target", "AmazonAthena.ListWorkGroups")],
                true,
            ),
            (
                "the RPC media type alone",
                "/",
                &[("content-type", "application/x-amz-json-1.1")],
                true,
            ),
            (
                "both markers of the form",
                "/",
                &[
                    ("x-amz-target", "AmazonAthena.GetWorkGroup"),
                    ("content-type", "application/x-amz-json-1.1"),
                ],
                true,
            ),
            (
                // The family is one form, and this service publishes its `1.1` version: a
                // request naming another version of it is still a request in that form.
                "another version of the same family",
                "/",
                &[("content-type", "application/x-amz-json-1.0")],
                true,
            ),
            (
                "a modelled route carrying a JSON body",
                "/workgroups",
                &[("content-type", "application/json")],
                false,
            ),
            (
                "a modelled route with a query string and no body",
                "/data-catalogs?MaxResults=2",
                &[],
                false,
            ),
            ("the root path with no marker at all", "/", &[], false),
        ];
        for (case, path, headers, expected) in rows {
            let actual = names_the_rpc_form(&request(path, headers));
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected naming the RPC form to be {expected}, got {actual}"
            );
        }
    }
}
