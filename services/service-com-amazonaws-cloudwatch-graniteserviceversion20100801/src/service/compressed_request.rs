// SPDX-License-Identifier: CC0-1.0

//! A request whose BODY is compressed, served from the body it carries once inflated.
//!
//! `PutMetricData` declares request compression in the model
//! (`@requestCompression{encodings:["gzip"]}`, which
//! `smithy_query(query="operation",operation="PutMetricData")` reports), and the operation
//! itself documents it: "You can send a payload compressed by gzip." So an SDK that enables
//! request compression sends the same call with its body gzipped and `Content-Encoding: gzip`
//! on it, and the call is the same call: the compression is how the body travelled, not part
//! of what it says.
//!
//! The binary wires' codecs inflate such a body themselves
//! (`aws_smithy_schema_server`'s RPC protocol), but the query wire's does not: it reads the
//! form body as it arrives, so a compressed one names no `Action` and no member. This is the
//! one place that is undone for every operation of this service — the request handed on is
//! the same request carrying its INFLATED body, so the routing key, the members and every
//! refusal below are read by the protocol's own reader from the bytes the client composed,
//! and nothing about an uncompressed call changes.

use aws_smithy_runtime_api::http::Request as RtRequest;
use aws_smithy_types::body::SdkBody;
use smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Service};

/// The header a client states its body's compression in, and the coding this front door
/// undoes — the only one `PutMetricData`'s request compression declares.
const CONTENT_ENCODING_HEADER: &str = "content-encoding";
const GZIP: &str = "gzip";

/// The header stating the length of the body, which an inflated body no longer has.
const CONTENT_LENGTH_HEADER: &str = "content-length";

/// The most bytes a compressed body may inflate to.
///
/// A small body can name a very large one, so what is read is bounded by what this service
/// would accept uncompressed ([`crate::ops::put_metric_data::MAX_REQUEST_BYTES`], its largest
/// published per-call payload): a body that inflates past it is left compressed, so it is
/// refused by the reader that cannot parse it rather than inflated into memory.
const MAX_INFLATED_BYTES: usize = crate::ops::put_metric_data::MAX_REQUEST_BYTES;

/// Whether `req` states that its body is gzipped.
///
/// `Content-Encoding` is a list of the codings applied to the body, so the token is looked for
/// among them, without regard to case as a coding name is matched.
fn declares_gzip(req: &RtRequest) -> bool {
    req.headers()
        .get(CONTENT_ENCODING_HEADER)
        .is_some_and(|value| {
            value
                .split(',')
                .any(|coding| coding.trim().eq_ignore_ascii_case(GZIP))
        })
}

/// The same request carrying its body INFLATED, or `None` for a request whose body is not
/// gzipped, is not readable as bytes, or does not inflate inside [`MAX_INFLATED_BYTES`].
///
/// The inflated request no longer states the coding or the length of the compressed body it
/// arrived as, because neither describes the body it now carries.
pub(super) fn inflated(req: &RtRequest) -> Option<RtRequest> {
    use ::std::io::Read as _;

    if !declares_gzip(req) {
        return None;
    }
    let body = req.body().bytes()?;
    // One byte past the bound is read, so a body AT the bound is read whole and a larger one
    // is told apart from it rather than silently truncated.
    let ceiling = u64::try_from(MAX_INFLATED_BYTES).unwrap_or(u64::MAX);
    let mut inflated: Vec<u8> = Vec::new();
    ::flate2::read::GzDecoder::new(body)
        .take(ceiling.saturating_add(1))
        .read_to_end(&mut inflated)
        .ok()?;
    if inflated.len() > MAX_INFLATED_BYTES {
        return None;
    }
    let mut served = RtRequest::new(SdkBody::from(inflated));
    served.set_uri(req.uri()).ok()?;
    served.set_method(req.method()).ok()?;
    for (name, value) in req.headers().iter() {
        if name.eq_ignore_ascii_case(CONTENT_ENCODING_HEADER)
            || name.eq_ignore_ascii_case(CONTENT_LENGTH_HEADER)
        {
            continue;
        }
        // `append`, not `insert`: a header the client repeated keeps every value it sent, and
        // every name and value here is the client's own, so nothing may panic on one.
        served
            .headers_mut()
            .append(name.to_string(), value.to_string());
    }
    Some(served)
}

/// One operation, served from the request's INFLATED body when the client compressed it.
///
/// It re-implements nothing: the wrapped operation is the one this service would have served
/// anyway, handed the same request with the compression undone, so the protocol's own reader
/// resolves the routing key and reads every member out of the bytes the client composed. A
/// request whose body is not compressed is handed on exactly as it arrived.
pub(super) struct ServedFromTheInflatedBody<O> {
    operation: O,
}

impl<O> ServedFromTheInflatedBody<O> {
    /// Wrap the operation, already constructed from the shared engine.
    pub(super) fn new(operation: O) -> Self {
        Self { operation }
    }
}

impl<O> ErasedOperation for ServedFromTheInflatedBody<O>
where
    O: ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, aws_smithy_runtime_api::http::Response> {
        Box::pin(async move {
            match inflated(req) {
                Some(served) => self.operation.run(svc, &served, ctx).await,
                None => self.operation.run(svc, req, ctx).await,
            }
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not change
    /// which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}
