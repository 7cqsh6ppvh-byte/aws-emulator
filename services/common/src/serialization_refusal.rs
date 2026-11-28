// SPDX-License-Identifier: CC0-1.0

//! The refusal a request is answered with when the layer that READS it into an operation's
//! input shape cannot: a member the shape requires that the request does not carry.
//!
//! # The rule
//!
//! Reading a request into an input shape and WEIGHING the values it read are two layers, and
//! they refuse a request differently. The weighing layer is the one whose refusal names the
//! member and the requirement it broke (`<n> validation error(s) detected: …`,
//! [`crate::validation_message`]); the READING layer never gets that far — a required member
//! the request does not carry is a request it cannot turn into the input shape at all — so
//! its refusal carries the error TYPE of that layer and no modelled payload: HTTP 400, the
//! type in `x-amzn-errortype`, and a body with nothing in it.
//!
//! Which layer answered is observable, and a client tells them apart by exactly that: the
//! error type it reads off the header before parsing anything, and a body it finds no
//! `message` member in. The framework's own walk reports absence and a bad value as one
//! refusal ([`smithy_server_runtime::Refusal::Invalid`]), because they are one refusal to the
//! walk; this module is how a service whose wire shows the two layers separately tells them
//! apart again — absence is the reading layer's, everything else the weighing layer's.
//!
//! # Where a service takes it
//!
//! * [`refused`] is the whole of `Service::override_refusal` for the absence case: the error
//!   type and no message. A service calls it first and words the rest itself.
//! * [`ServingWithoutThePayload`] is the per-operation wrapper that completes it, because the
//!   refusal seam renders a JSON envelope around whatever code and message it is handed and
//!   no seam can ask it for a bodiless answer. It drops the payload of exactly the responses
//!   [`refused`] chose the type for, read off the response a client receives, and hands back
//!   every other response — a success included — byte for byte.
//!
//! Nothing else about a response is touched: the status and every header stay with the
//! renderer that wrote them.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_types::body::SdkBody;
use ::smithy_server_runtime::{
    BoxFuture, ErasedOperation, OperationContext, Refused, Service, Violation, ViolationKind,
};

/// The header a renderer advertises a body's length in, which a dropped payload changes.
const CONTENT_LENGTH: &str = "content-length";

/// The error type the layer that reads a request into an input shape refuses it with.
///
/// Not the name of any shape a service model declares: it names the LAYER, which is why a
/// client reading it knows the request never reached the operation.
pub const SERIALIZATION_EXCEPTION: &str = "SerializationException";

/// The body such a refusal carries: an empty JSON document, with no error shape named in it
/// and no message — the whole of what the reading layer answers beside the type.
pub const EMPTY_PAYLOAD: &str = "{}";

/// Whether `violations` report a member the request did not carry, so the request never
/// became the operation's input and the READING layer is what refused it.
///
/// One such violation is enough: the two layers run in order, so a request missing a
/// required member is refused before any value it DID carry is weighed, whatever else the
/// walk found wrong with it.
#[must_use]
pub fn a_member_the_request_does_not_carry(violations: &[Violation]) -> bool {
    violations
        .iter()
        .any(|violation| matches!(violation.kind, ViolationKind::MissingRequiredMember))
}

/// The refusal the reading layer answers `violations` with, or `None` when every one of them
/// is about a value the request DID carry, which is the weighing layer's to word.
///
/// The message is empty because the reading layer states none: the payload is dropped
/// altogether by [`ServingWithoutThePayload`], which is the layer that can.
#[must_use]
pub fn refused(violations: &[Violation]) -> Option<Refused> {
    a_member_the_request_does_not_carry(violations).then(|| Refused {
        code: SERIALIZATION_EXCEPTION.to_string(),
        message: String::new(),
    })
}

/// Whether `resp` is the refusal the reading layer answered — the client error whose error
/// type is [`SERIALIZATION_EXCEPTION`], read off the response a client receives rather than
/// off the seam that rendered it.
fn refused_by_the_reading_layer(resp: &RtResponse) -> bool {
    crate::response_media_type::client_error_naming_one_of(resp, &[SERIALIZATION_EXCEPTION])
}

/// `resp` with the modelled payload of a reading-layer refusal dropped — the empty JSON
/// document that refusal carries ([`EMPTY_PAYLOAD`]) — and every other response handed back
/// exactly as its producer wrote it.
///
/// A length the renderer advertised is corrected to the body that now travels, and removed
/// rather than left disagreeing with it if the HTTP layer will not carry the new value: on an
/// error path a transport failure would replace a modelled 4xx with a 500 an SDK retries.
#[must_use]
pub fn without_the_payload(mut resp: RtResponse) -> RtResponse {
    if !refused_by_the_reading_layer(&resp) {
        return resp;
    }
    if resp.headers().get(CONTENT_LENGTH).is_some() {
        let length = EMPTY_PAYLOAD.len().to_string();
        if resp.headers_mut().try_insert(CONTENT_LENGTH, length).is_err() {
            resp.headers_mut().remove(CONTENT_LENGTH);
        }
    }
    *resp.body_mut() = SdkBody::from(EMPTY_PAYLOAD);
    resp
}

/// A layer a service already serves its requests through, with the payload of a
/// reading-layer refusal dropped ([`without_the_payload`]).
///
/// It holds no operation of its own and makes no routing decision: the layer behind it is the
/// one the service mounts for the request, so the framework keeps the whole deserialize ->
/// validate -> handle -> serialize walk and every status, type and header it answers with,
/// and this wrapper owns one body of one response class.
pub struct ServingWithoutThePayload<O> {
    inner: O,
}

impl<O> ServingWithoutThePayload<O> {
    /// Serve `inner`, dropping the payload of the reading-layer refusals it answers.
    pub fn new(inner: O) -> Self {
        Self { inner }
    }

    /// The layer behind this wrapper, which is where a service that mounts one wrapper per
    /// operation reads its own mounting decision off.
    pub fn inner(&self) -> &O {
        &self.inner
    }
}

impl<O: ErasedOperation> ErasedOperation for ServingWithoutThePayload<O> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move { without_the_payload(self.inner.run(svc, req, ctx).await) })
    }

    /// Whatever the layer behind this wrapper defers to, so its model-declared schemes decide
    /// and wrapping cannot weaken them.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.inner.auth_schemes()
    }
}
