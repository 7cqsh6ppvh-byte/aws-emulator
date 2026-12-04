// SPDX-License-Identifier: CC0-1.0

//! How this endpoint states the AUTHENTICATION layer's refusal of a request that FOLLOWS one
//! of the URLs it hands out.
//!
//! Such a request is a presigned object request: its credential travels in the URL's own
//! query, and every client of such a URL — the AWS SDKs, the CLI, any S3-style uploader —
//! reads a refusal of it as an XML `<Error>` document. The emulator verifies every signature
//! centrally and a service never checks one itself, so the verdict about that credential is
//! reached by the authentication layer and reported with a code of its own; the one seam
//! handed that code is the service's own definition, where `refusal_response` renders it. A
//! refusal rendered in this service's restJson1 envelope is a body such a client cannot
//! parse at all, whatever its code says.
//!
//! Nothing here reads a credential, a secret or any state: the request is read only for the
//! PATH it addresses and for the validity window its own URL states
//! ([`super::data_plane_refusal`]), and the answer is built from this module's own constants.
//!
//! The Amazon Q in Connect view of this SAME endpoint states the class identically, from its
//! own copy of this rule (`services/service-com-amazonaws-qconnect-wisdomservice`, whose
//! `DataPlaneRefusal` is this wrapper): the two are one endpoint, so a client must not get a
//! different envelope for the same request depending on which key it addressed.

use super::*;

/// Whether `path` is one of the two paths this service's data planes serve — the upload
/// destination a `StartContentUpload` URL names, and a content's stored asset — and so a
/// request whose refusal is stated in those planes' envelope.
pub(super) fn serves(path: &str) -> bool {
    crate::state::parse_content_upload_path(path).is_some()
        || crate::state::parse_content_asset_path(path).is_some()
}

/// The status a presigned request the emulator's authentication layer refused is answered
/// with: the object store these planes stand in for refuses every unusable credential at one
/// status, and says WHICH way it was unusable in the document's `<Code>`.
const PLANE_CREDENTIAL_REFUSAL_STATUS: u16 = 403;

/// The code and the fixed sentence a plane answers a request whose credential is unusable
/// for any reason other than a signature that does not verify or a window that has passed.
const PLANE_ACCESS_DENIED_CODE: &str = "AccessDenied";
const PLANE_ACCESS_DENIED_MESSAGE: &str = "Access Denied";

/// How a plane states the credential verdict the authentication layer `reported` about `req`.
///
/// The layer names the one class a caller can act on — a signature that does not verify
/// under the credential it presented — and that is the class the object store words with its
/// own signature sentence ([`SIGNATURE_MISMATCH_CODE`]). It reaches ONE verdict for the rest:
/// a URL presented after its own window has passed, one presenting a credential that resolves
/// to nothing, and one presenting none at all. The object store words the first of those as
/// the expired request it is — the same sentence this plane answers a write past the UPLOAD's
/// own `urlExpiry` with — and every other as an access denial, each with fixed text and
/// nothing of the request; which it is is read back off the URL's own window
/// ([`super::data_plane_refusal::presigned_window_passed`]).
fn plane_credential_refusal(reported: &str, req: &RtRequest) -> (&'static str, &'static str) {
    if reported == SIGNATURE_MISMATCH_CODE {
        return (SIGNATURE_MISMATCH_CODE, SIGNATURE_MISMATCH_MESSAGE);
    }
    if super::data_plane_refusal::presigned_window_passed(req, ::std::time::SystemTime::now()) {
        return (PLANE_ACCESS_DENIED_CODE, UPLOAD_EXPIRED_MESSAGE);
    }
    (PLANE_ACCESS_DENIED_CODE, PLANE_ACCESS_DENIED_MESSAGE)
}

/// This service's model-derived half with the authentication layer's refusal of a DATA-PLANE
/// request stated in that plane's own envelope (`super::upload_error`).
///
/// Nothing else is restated: identity, the routing table, the protocol, every other
/// rendering and every refusal of a MODELLED operation come from the wrapped definition
/// untouched.
pub struct DataPlaneRefusal<D> {
    inner: D,
}

impl<D: ::smithy_server_runtime::ErasedServiceDefinition> DataPlaneRefusal<D> {
    /// Wrap a service's definition.
    pub fn new(inner: D) -> Self {
        Self { inner }
    }
}

impl<D: ::smithy_server_runtime::ErasedServiceDefinition>
    ::smithy_server_runtime::ErasedServiceDefinition for DataPlaneRefusal<D>
{
    fn identity(&self) -> &::smithy_server_runtime::ServiceIdentity {
        self.inner.identity()
    }

    fn protocol(&self) -> &dyn ::smithy_server_runtime::ServerHttpProtocol {
        self.inner.protocol()
    }

    fn routing_table(&self) -> &::smithy_server_runtime::OperationRoutingTable {
        self.inner.routing_table()
    }

    fn routing_error_response(&self, req: &RtRequest) -> RtResponse {
        self.inner.routing_error_response(req)
    }

    fn framework_error_response(
        &self,
        error: ::aws_smithy_schema_server::ProtocolError,
        req: &RtRequest,
    ) -> RtResponse {
        self.inner.framework_error_response(error, req)
    }

    fn refusal_response(
        &self,
        error: ::aws_smithy_schema_server::ProtocolError,
        chosen: Option<Refused>,
        req: &RtRequest,
    ) -> RtResponse {
        if let ::aws_smithy_schema_server::ProtocolError::Unauthenticated { code, .. } = &error {
            if serves(request_path(req.uri())) {
                let (code, message) = plane_credential_refusal(code, req);
                return upload_error(PLANE_CREDENTIAL_REFUSAL_STATUS, code, message);
            }
        }
        self.inner.refusal_response(error, chosen, req)
    }

    fn wire_protocol(&self, req: &RtRequest) -> ::smithy_server_runtime::WireProtocol<'_> {
        self.inner.wire_protocol(req)
    }
}
