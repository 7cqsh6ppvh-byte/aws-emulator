// SPDX-License-Identifier: CC0-1.0

//! What the BODY of a failure this signaling endpoint answers carries, and where that failure
//! names its error shape.
//!
//! RULE: this service speaks `restJson1` (`smithy_query(query="service_info")` reports
//! protocols `[restJson1]`), and a `restJson1` failure names its error SHAPE in the
//! `x-amzn-errortype` response header — the header a client of that protocol resolves the
//! shape from — so the BODY of a failure carries the error shape's own modelled members and
//! nothing else, with no shape DISCRIMINATOR member beside them. `__type` belongs to the AWS
//! JSON protocol family, which carries the shape in the body because it has no such header; a
//! client generated from this model resolves the shape from the header and cannot read an
//! unmodelled member out of the body at all.
//!
//! What that makes of this surface's two refusal classes:
//!
//! ```text
//! HTTP/1.1 400 Bad Request
//! x-amzn-errortype: BadRequestException
//!
//! {"message":"Invalid request body"}
//! ```
//!
//! — the one fixed sentence the layer ahead of this service states for a body it refused
//! ([`super::body_rejection`]), and nothing else beside it; and, for a refusal this service's
//! own code states, that modelled shape's `Message` alone
//! ([`super::channel_refusal`]).
//!
//! WHY it matters: a client that deserializes the failure against the modelled shape sees a
//! member the model does not declare, a strict parser rejects it, and it teaches callers to
//! read the error code out of a body AWS does not populate rather than out of the header the
//! protocol names it in.
//!
//! WHERE IT IS APPLIED. The framework's shared `restJson1` renderer writes `__type` into every
//! error body it renders (`vendor/smithy-schema-server/src/rest_json.rs`), and that renderer is
//! not this crate's to change, so the envelope is corrected at the two layers every response of
//! this endpoint passes through:
//!
//! * [`ServedErrorBody`], the innermost layer of each operation's own wrapping stack
//!   ([`super::EmulatedService::new`]), covers what an operation answers: a success (untouched,
//!   byte for byte) and each of its modelled errors;
//! * [`ServedErrorBodyDefinition`], the definition wrapper `Service::definition` hands back,
//!   covers every response rendered through the service definition instead: the front door's
//!   own refusal of a body, this service's modelled wording for a refusal the framework raised,
//!   a routing failure, and a transport failure detected up front.
//!
//! Nothing else about a response changes: the status, the sentence, the error shape named in
//! the header and every other header stay as the renderer wrote them. The rewriting itself is
//! [`service_common::error_type_locator`]'s — the one place in the tree that owns where a
//! rendered JSON failure names its shape — so this module only names the two layers this
//! endpoint serves its answers through.

/// This service's generated definition under the shared wrapper that serves the error body of
/// every framework-level response it renders.
pub type ServedErrorBodyDefinition<D> =
    service_common::error_type_locator::ServedErrorBodyDefinition<D>;

/// One operation served so that what it answers carries that same error body.
pub type ServedErrorBody<O> = service_common::error_type_locator::ServedErrorBodyLayer<O>;
