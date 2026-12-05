// SPDX-License-Identifier: CC0-1.0

//! The refusal CLASS a body the FRAMEWORK rendered carries, for the requests this
//! service never gets to answer itself.
//!
//! # The rule
//!
//! Every Lightsail error shape models four members — `code`, `docs`, `message`, `tip` —
//! and `code` names the CLASS of the refusal, independently of the shape `__type` names:
//! a Lightsail client branches on it, because one exception shape answers refusals a
//! caller has to repair in different ways. So no refusal this service answers may be
//! served without it (the per-class owners are in [`crate::scaffolded`]).
//!
//! A handler builds its own refusal through one of those owners, so its body already
//! carries the class. One refusal does not reach a handler at all: a request that
//! supplied no value for a `@required` member is refused by the centralized walk, which
//! asks this service only for an error code and a sentence
//! (`Service::override_refusal`) and renders them into a SYNTHETIC shape whose single
//! member is `message`. That renderer is framework-owned, so the modelled `code` member
//! can only be written once the response exists.
//!
//! # The two seams
//!
//! The words are chosen at the refusal seam, which is also where the class is KNOWN, so
//! that is where it is noted ([`note`]); the body is completed at the one seam that sees
//! a whole rendered response — the operation wrapper `Service::override_operation` hands
//! back ([`REFUSAL_BODY`]), which serves the very operation the routing table names and
//! so leaves the whole deserialize -> validate -> handle -> serialize walk, every status
//! and every code to the framework. Neither the plumbing nor the body rewrite is this
//! service's own: they are `service_common::restated_refusal` and
//! `service_common::error_detail_member`.
//!
//! Only a body the FRAMEWORK rendered for a noted refusal gains anything. A success, a
//! refusal of a class this service does not word itself (an unauthenticated caller), the
//! scaffold's 501 and every error a handler serialized — which already carries the class
//! that handler stated — are answered byte for byte as their renderer wrote them.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use service_common::restated_refusal::RestatedRefusalOperation;

/// The body member every Lightsail error shape names the refusal class in.
const CODE_MEMBER: &str = "code";

/// The wrapper this service hands back from `Service::override_operation`: it serves the
/// operation the routing table names and then completes what that walk rendered
/// ([`with_refusal_class`]).
///
/// A `static` so the reference that seam returns outlives the call, and one value for
/// the whole process because the wrapper holds nothing per service but that one
/// function.
pub static REFUSAL_BODY: RestatedRefusalOperation = RestatedRefusalOperation::new(stated_body);

/// Record the class of the framework-level refusal of the request being served, so the
/// body rendered for it carries the member a client branches on.
///
/// Called from `Service::override_refusal`, which is handed the violations and therefore
/// knows the class; a refusal raised outside a served request is recorded nowhere.
pub fn note(code: &str) {
    service_common::restated_refusal::note_refusal(code);
}

/// The [`service_common::restated_refusal::Restatement`] [`REFUSAL_BODY`] answers
/// through: the response as the framework rendered it, with the noted class written into
/// the body.
fn stated_body(_req: &RtRequest, resp: RtResponse, noted: Option<String>) -> RtResponse {
    match noted {
        Some(code) => with_refusal_class(resp, &code),
        // Nothing was noted, so no refusal of a class this service words itself was
        // rendered for this request: the response is answered exactly as it was built.
        None => resp,
    }
}

/// `resp` with `code` in the `code` member of its error body, where that body is one
/// this service's model declares and carries no class yet — through the one
/// response-level rewrite `service_common` states for every service whose wire carries a
/// member the layer that rendered the body had no value for.
///
/// It is per MEMBER and non-destructive, so a body a handler serialized keeps the class
/// that handler stated, and the status, the `__type` and every other member stay with
/// the renderer that owns them.
fn with_refusal_class(resp: RtResponse, code: &str) -> RtResponse {
    service_common::error_detail_member::with_error_body_members(
        resp,
        &[crate::ops::types::InvalidInputException::shape_name()],
        &[(CODE_MEMBER, code)],
    )
}
