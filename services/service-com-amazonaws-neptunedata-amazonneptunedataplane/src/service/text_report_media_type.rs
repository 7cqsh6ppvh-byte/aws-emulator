// SPDX-License-Identifier: CC0-1.0

//! The media type a response whose BODY IS A TEXT REPORT announces.
//!
//! This plane answers two kinds of body: a JSON document, and a text report carried as the
//! response's whole `@httpPayload` (the Gremlin explain and profile reports, and the
//! openCypher explain plan). The framework's `restJson1` renderer stamps the protocol's JSON
//! media type on the first and, because it reads the payload member's TYPE, the
//! [`PAYLOAD_IMPLIED_MEDIA_TYPE`] of an opaque download on the second — whatever media type
//! the model declares for the payload shape.
//!
//! This data plane announces ONE media type on every response it serves, whatever the body
//! is: its recorded wire carries [`crate::service::RESPONSE_MEDIA_TYPE`]'s announced value on
//! the engine status, on a fast reset, on a Gremlin query document and on a Gremlin explain
//! report alike. So a report response is announced under that value too, rather than under
//! the opaque type a blob implies — a client told the bytes are an opaque download saves them
//! instead of reading them.
//!
//! Which responses carry a payload body is the MODEL's business, so nothing here enumerates
//! the operations that have one: the wrapper below serves every routable request, and each of
//! the two media types the renderers stamp is replaced wherever it appears. Only that one
//! header value changes — the status, the body and every other header stay with the renderer
//! that wrote them — and a response announcing anything else (a refusal rendered inside the
//! walk is announced by the walk itself) is left exactly as its producer wrote it.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::service_common::response_media_type::{ResponseMediaType, ResponseMediaTypeOperation};
use ::smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Service};

/// The media type the `restJson1` renderer stamps on a response whose body is a blob
/// `@httpPayload` — Smithy's default for a blob, and the only value this module replaces.
const PAYLOAD_IMPLIED_MEDIA_TYPE: &str = "application/octet-stream";

/// The pair a payload response is re-announced across: the opaque type the blob implies, for
/// the one this service announces on every response.
const MEDIA_TYPE: ResponseMediaType =
    ResponseMediaType::new(PAYLOAD_IMPLIED_MEDIA_TYPE, super::ANNOUNCED_MEDIA_TYPE);

/// One operation whose response announces this service's media type whichever of the two
/// values the renderer stamped on it.
pub struct TextReportResponse {
    /// The service-wide announcement over the protocol's JSON media type. It serves the
    /// modelled operation the routing key names — the refusal the framework renders inside
    /// that walk included — and announces this service's media type on what it answered.
    announced: ResponseMediaTypeOperation,
}

impl TextReportResponse {
    /// Serve the walk through `announced`, then announce a report payload too.
    pub const fn new(announced: ResponseMediaTypeOperation) -> Self {
        Self { announced }
    }
}

impl ErasedOperation for TextReportResponse {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let response = self.announced.run(svc, req, ctx).await;
            // The status, the body and every other header are the renderer's; only the media
            // type is replaced, and only where the renderer stamped the payload-implied one.
            MEDIA_TYPE.announce(response)
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // Not an operation of its own: the request is signed as the MODEL says for the
        // operation this wrapper stands in front of, so this wrapper cannot weaken it.
        self.announced.auth_schemes()
    }
}
