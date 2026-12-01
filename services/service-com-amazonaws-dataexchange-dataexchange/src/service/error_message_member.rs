// SPDX-License-Identifier: CC0-1.0

//! Which member of an error body this service reports a failure's text in: `Message`.
//!
//! # The rule
//!
//! Every error shape this model declares carries its text in a member spelled `Message`, and
//! none of them gives it a `@jsonName`
//! (`smithy_query(query="shape",shape="AccessDeniedException,ConflictException,InternalServerException,ResourceNotFoundException,ServiceLimitExceededException,ThrottlingException,ValidationException")`);
//! a `restJson1` member with no `@jsonName` goes on the wire under its Smithy name. On
//! `ValidationException` \u2014 the class every refusal about the request's own parameters is
//! answered under \u2014 that member is `@required`, documented as "The message that informs you
//! about what was invalid about the request", so a body without it is not a rendering of the
//! modelled shape at all:
//!
//! ```json
//! HTTP/1.1 400 Bad Request
//! content-type: application/json
//!
//! {"__type":"ValidationException","Message":"The following parameter(s) are not valid: \"JobId\" length must be at least 30 characters long."}
//! ```
//!
//! An error a HANDLER returns is serialized from the model's own shape, so it already carries
//! that member. The body the FRAMEWORK renders for a request it refused before any handler
//! ran does not: that body is built from a synthetic shape whose own member is spelled
//! `message`, and the JSON error renderer writes that spelling even when the code it names is
//! one of this service's MODELLED error shapes \u2014 which it is for every refusal the walk
//! reports, including the ones [`super::boundary_refusal`] words. A client, or an SDK
//! deserializing the modelled exception the code names, then finds no `Message` member at all
//! and surfaces a refusal with no text though its status and its code are right: the caller
//! learns that something was invalid and not which parameter failed or what it admits.
//!
//! This layer therefore reports that text in `Message` on every error body this service
//! answers whose `__type` names one of those shapes, wherever it was produced. The renaming
//! itself is `service-common`'s, so this file states only the two member names and the shapes
//! the rule covers.
//!
//! What is deliberately left alone: the status, the `__type` discriminator, the
//! `x-amzn-errortype` header, every other member and the whole success path; a body that
//! already carries `Message` \u2014 every error a handler serialized \u2014 is returned untouched; and
//! a failure whose class this model does NOT declare, the scaffold's own 501 among them,
//! keeps the member the layer that rendered it wrote.
//!
//! The structural home for the rule is the framework's error renderer, which writes the
//! synthetic shape's `message` for every service; that renderer is in the agent-immutable
//! `vendor/` tree, so this service states it at the one seam that can see a whole rendered
//! response \u2014 an operation wrapper handed back from `Service::override_operation`, whose
//! plumbing is `service_common::restated_refusal`'s. A failure answered before any operation
//! is served (a request naming no modelled operation \u2014 an upload to a URL this service
//! published among them \u2014 a transport failure, a pre-dispatch authentication refusal) is
//! therefore not reached from here.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use service_common::restated_refusal::RestatedRefusalOperation;

/// The body member this service's own errors carry their text in \u2014 the member name those
/// error shapes declare; see the module header for the `smithy_query` call it comes from.
const MODELLED_MESSAGE_MEMBER: &str = "Message";

/// The body member the FRAMEWORK's own refusal renderer writes that text in: the member of
/// the synthetic shape it builds a pre-handler refusal from.
const RENDERED_MESSAGE_MEMBER: &str = "message";

/// Every error shape this model declares, by the wire code (`__type`) it renders under \u2014 the
/// same `smithy_query` call the module header cites, which is where this list comes from and
/// the only thing that may extend it. Each declares the text member, so each is a body whose
/// text this rule can move.
///
/// The rename is keyed on THIS set rather than on the status, so a failure whose class this
/// service does not model \u2014 the scaffold's own 501 \u2014 keeps the member the framework wrote its
/// text in.
const MODELLED_ERROR_SHAPES: [&str; 7] = [
    "AccessDeniedException",
    "ConflictException",
    "InternalServerException",
    "ResourceNotFoundException",
    "ServiceLimitExceededException",
    "ThrottlingException",
    "ValidationException",
];

/// `resp` as this service answers it: a modelled error body whose text is in its `Message`
/// member, through the one renaming `service-common` states for every service whose wire
/// member differs from the one a layer wrote.
#[must_use]
pub(crate) fn with_modelled_message_member(resp: RtResponse) -> RtResponse {
    ::service_common::error_detail_member::with_renamed_detail_member(
        resp,
        &MODELLED_ERROR_SHAPES,
        RENDERED_MESSAGE_MEMBER,
        MODELLED_MESSAGE_MEMBER,
    )
}

/// `resp` as this service answers it, for a request the wrapper below served.
///
/// The words the refusal seam chose ([`super::boundary_refusal`]) are already in the body the
/// framework rendered, so nothing is noted and nothing is restated here \u2014 only the member the
/// text travels in is this service's to state.
fn with_this_services_envelope(
    _req: &RtRequest,
    resp: RtResponse,
    _noted: Option<String>,
) -> RtResponse {
    with_modelled_message_member(resp)
}

/// The layer every modelled operation of this service is served through: the fleet's wrapper,
/// which serves the operation the generated routing table names \u2014 so the framework keeps the
/// whole deserialize \u2192 validate \u2192 handle \u2192 serialize walk and every status, code and word it
/// answers with \u2014 and then answers what that walk rendered through
/// [`with_this_services_envelope`].
///
/// A `static` so the reference `Service::override_operation` hands back outlives the call,
/// and one value for the whole process because the wrapper holds nothing per service but that
/// one function.
pub(crate) static SERVED_OPERATION_LAYER: RestatedRefusalOperation =
    RestatedRefusalOperation::new(with_this_services_envelope);

#[cfg(test)]
mod tests {
    use aws_smithy_types::body::SdkBody;
    use serde_json::Value;

    use super::*;

    /// A response at `status` carrying `body`.
    fn response(status: u16, body: &str) -> RtResponse {
        RtResponse::new(
            aws_smithy_runtime_api::http::StatusCode::try_from(status).expect("a valid status"),
            SdkBody::from(body),
        )
    }

    /// The body of `resp` as JSON.
    fn decoded(resp: &RtResponse) -> Value {
        serde_json::from_slice(resp.body().bytes().expect("an in-memory body"))
            .expect("the body is JSON")
    }

    /// RULE: one row per error shape this model declares \u2014 a failure the framework rendered
    /// under each of the codes this service can name \u2014 so the member is a property of the
    /// error envelope rather than of one recorded body.
    #[test]
    fn every_modelled_error_body_reports_its_text_in_the_message_member() {
        for code in MODELLED_ERROR_SHAPES {
            let text = format!("{code} states its own sentence");
            let body = format!(r#"{{"__type":"{code}","message":"{text}"}}"#);
            let answered = with_modelled_message_member(response(400, &body));
            let document = decoded(&answered);
            assert_eq!(
                document.get(MODELLED_MESSAGE_MEMBER).and_then(Value::as_str),
                Some(text.as_str()),
                "case {code:?}: expected the text in {MODELLED_MESSAGE_MEMBER}, got {document}"
            );
            assert!(
                document.get(RENDERED_MESSAGE_MEMBER).is_none(),
                "case {code:?}: the text must be carried under ONE member, got {document}"
            );
            assert_eq!(
                document.get("__type").and_then(Value::as_str),
                Some(code),
                "case {code:?}: the discriminator must survive the rename, got {document}"
            );
        }
    }

    /// RULE: a body this rule does not own is answered byte for byte as its renderer wrote
    /// it \u2014 a success, the scaffold's 501, and a body that already carries the modelled
    /// member.
    #[test]
    fn a_body_this_rule_does_not_own_is_answered_unchanged() {
        // (case, status, the body)
        let rows: &[(&str, u16, &str)] = &[
            (
                "a success whose own members are not an error's",
                200,
                r#"{"Id":"f4cf2b0eb5e6b9bb1d4ca4ea4ca4b0e4b5"}"#,
            ),
            (
                "the scaffold's 501, a class this model does not declare",
                501,
                r#"{"__type":"NotImplemented","message":"not implemented in this emulator"}"#,
            ),
            (
                "a modelled error a handler already serialized",
                404,
                r#"{"__type":"ResourceNotFoundException","Message":"The job was not found."}"#,
            ),
        ];

        for (case, status, body) in rows {
            let answered = with_modelled_message_member(response(*status, body));
            assert_eq!(
                answered.body().bytes().expect("an in-memory body"),
                body.as_bytes(),
                "case {case:?}: expected the body unchanged"
            );
        }
    }
}
