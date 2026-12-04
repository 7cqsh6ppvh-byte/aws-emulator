// SPDX-License-Identifier: CC0-1.0

//! The OPERATION a request was routed to, in scope for the layers that are handed no
//! request — and the layer every routed request of this service is served through.
//!
//! Two things about an answer of this service are facts about the operation that was
//! addressed rather than about the values a request carried:
//!
//! * the refusal body of one operation is double-encoded, and of every other one is not
//!   ([`super::validation`]), while `Service::override_refusal` is handed the violations
//!   ALONE — not the request, not the operation they came from;
//! * which announcer stamped a response's media type, and whether a refusal the layer that
//!   READS a request answered keeps a payload, are decided once the whole rendered response
//!   exists (`super::RESPONSE_MEDIA_TYPE` and [`super::error_type_locator`]).
//!
//! The seam that can see both is an operation wrapper handed back from
//! `Service::override_operation`: it serves the modelled operation the generated routing
//! table names, so the framework keeps the whole deserialize → validate → handle →
//! serialize walk and every status, code and body byte it answers with, and it sees the
//! request beside the response — with the routing key it resolved in scope for the walk
//! inside it.
//!
//! None of that plumbing is this service's: the scope, the wrapper and the one resolution of
//! the routing key are `service_common::restated_refusal`'s, and the two response rules this
//! service applies around the walk are the shared ones named above. What this module holds
//! is this service's own mounting of them.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::service_common::response_media_type::ResponseMediaTypeOperation;
use ::service_common::restated_refusal::RestatedRefusalOperation;

/// The media-type announcer this service's own front door is: the pair its responses are
/// re-announced across, reaching the responses that front door produced and leaving every
/// other one as its producer wrote it (see the `super` module header).
const ANNOUNCING_THE_FRONT_DOOR: ResponseMediaTypeOperation = ResponseMediaTypeOperation::announcing(
    super::RESPONSE_MEDIA_TYPE,
    super::announced_by_the_modelled_front_door,
);

/// The layer this service hands back from `Service::override_operation`: it serves the
/// routed operation with that operation in scope — which is what the refusal seam reads to
/// decide the envelope one operation's refusal body is double-encoded in — and then answers
/// what the walk rendered with this service's media type and its reading-layer payload rule.
///
/// A `static` so the reference that seam hands back outlives the call, and one value for the
/// whole process because the layer holds nothing per service but that one function.
pub static SERVED_OPERATION_LAYER: RestatedRefusalOperation =
    RestatedRefusalOperation::new(answered);

/// `resp` as this service answers it, for a response to `req`.
///
/// The two rules cannot collide: the media type is a header of every response, and the
/// payload is dropped from exactly the refusals the layer that READS a request answered.
/// Nothing is read from the refusal note — the words of a refusal are stated through the
/// seam itself ([`super::validation::refusal`]), which this layer only puts the operation in
/// scope for.
fn answered(req: &RtRequest, resp: RtResponse, _noted: Option<String>) -> RtResponse {
    super::error_type_locator::without_the_payload(ANNOUNCING_THE_FRONT_DOOR.announce_for(req, resp))
}
