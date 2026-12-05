// SPDX-License-Identifier: CC0-1.0

//! How this service refuses clinical text that is not valid UTF-8.
//!
//! # The rule
//!
//! Every synchronous text operation of this model declares `InvalidEncodingException`
//! (`@httpError 400`, "The input text was not in valid UTF-8 character encoding. Check
//! your text then retry your request.", see [`TEXT_ANALYSIS_OPERATIONS`]). A JSON request
//! body may escape a UTF-16 code unit (`\uXXXX`), and a surrogate escape that is not part
//! of a high-then-low PAIR denotes no character at all: there is no UTF-8 encoding of it,
//! so such a body carries text the operation cannot analyse. That is exactly the failure
//! the modelled error names, so it is the OPERATION that refuses it, with the sentence
//! Amazon Comprehend Medical states for the whole class
//! ([`INVALID_ENCODING_MESSAGE`]) — the same code and the same words for an unpaired high
//! escape and an unpaired low one, and a request carrying the complete pair in the same
//! place is analysed normally.
//!
//! # Why it is stated here
//!
//! Left alone, nothing of the request reaches a handler: the shared JSON string decoder
//! refuses an escape it cannot turn into a `char`, and that refusal is rendered as a
//! codec failure — a code this model does not declare, carrying the decoder's own
//! diagnostic, which quotes the fragment of the document the escape sits in. The
//! submitted text is a patient's clinical note, so echoing any of it is precisely what
//! [`super::validation`] takes care never to do, and a client branching on the modelled
//! error code never sees it.
//!
//! The decoder is in the agent-immutable `vendor/` tree, so this service answers the
//! class at the one seam that sees the request BEFORE the walk begins: the operation
//! wrapper `Service::override_operation` hands back. The wrapper asks the body one
//! question — does it escape an unpaired surrogate — through the workspace's one reading
//! of it ([`::service_common::json_text_encoding`]), and, for an operation that declares
//! the modelled error, answers that error in this service's own envelope. Everything
//! else, including every valid request and every other refusal, is served by the layer
//! this one delegates to ([`super::error_message_member::SERVED_OPERATION_LAYER`]), so
//! the framework keeps the whole deserialize → validate → handle → serialize walk.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Refused, Service};

/// The modelled error this service refuses text that is not valid UTF-8 with. Its
/// `@httpError` is 400, which is the status the envelope below renders.
const INVALID_ENCODING_EXCEPTION: &str = "InvalidEncodingException";

/// The whole sentence that error carries — fixed text, with no variable part: the failure
/// is about the ENCODING of the document rather than about any value in it, so nothing of
/// the submitted text is named.
const INVALID_ENCODING_MESSAGE: &str = "Please provide a valid utf-8 encoded text.";

/// Every operation of this model that takes clinical text and declares
/// `InvalidEncodingException`
/// (`smithy_query(query="operation",operation="DetectEntities,DetectEntitiesV2,DetectPHI,InferICD10CM,InferRxNorm,InferSNOMEDCT")`).
/// Each takes exactly one member, `Text`, so a body of one of these requests holds the
/// submitted document and nothing else.
///
/// An operation outside this set declares no such error — an asynchronous job submission
/// carries locations and a role, not a document — so its request is left to the walk,
/// whatever its body escapes.
const TEXT_ANALYSIS_OPERATIONS: [&str; 6] = [
    "DetectEntities",
    "DetectEntitiesV2",
    "DetectPHI",
    "InferICD10CM",
    "InferRxNorm",
    "InferSNOMEDCT",
];

/// Whether `req` carries clinical text that has no encoding — the workspace's one reading
/// of that question ([`::service_common::json_text_encoding::carries_unencodable_text`]),
/// which asks the body alone and only for a JSON request, because a `\uXXXX` escape is
/// JSON's notation: the body of a request in this model's other protocol is binary, and
/// bytes that happen to read like an escape are not one.
fn carries_unencodable_text(req: &RtRequest) -> bool {
    ::service_common::json_text_encoding::carries_unencodable_text(req)
}

/// The operation every request of this service is served through: the encoding of the
/// submitted text is answered here, and everything else is the layer this delegates to.
///
/// A unit struct rather than a function, because `Service::override_operation` hands back
/// an [`ErasedOperation`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct TextEncodingCheckedOperation;

impl ErasedOperation for TextEncodingCheckedOperation {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let analyses_text = svc
                .definition()
                .protocol()
                .routing_key(req)
                .is_ok_and(|key| TEXT_ANALYSIS_OPERATIONS.contains(&key));
            if analyses_text && carries_unencodable_text(req) {
                // The envelope and the status of a client-input refusal are the
                // protocol's own — the same ones every refused request of this service
                // answers in — and the code and the sentence are the modelled error's.
                let refused = svc.definition().refusal_response(
                    ::aws_smithy_schema_server::ProtocolError::Invalid(Vec::new()),
                    Some(Refused {
                        code: INVALID_ENCODING_EXCEPTION.to_string(),
                        message: INVALID_ENCODING_MESSAGE.to_string(),
                    }),
                    req,
                );
                return super::error_message_member::with_modelled_message_member(refused);
            }
            super::error_message_member::SERVED_OPERATION_LAYER
                .run(svc, req, ctx)
                .await
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // `None` is "defer to the modelled operation the routing key names", so this
        // wrapper cannot weaken what the model declares.
        None
    }
}

/// The one value of the wrapper, held in a `static` so the reference
/// `Service::override_operation` hands back outlives the call.
pub(crate) static TEXT_ENCODING_CHECKED_OPERATION: TextEncodingCheckedOperation =
    TextEncodingCheckedOperation;

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a request carries clinical text with no encoding when its JSON body escapes a
    /// surrogate half the other half of which is not there — and a complete pair, wherever
    /// it sits and whatever escapes surround it, is not unpaired.
    ///
    /// The scan itself is the workspace's ([`::service_common::json_text_encoding`], which
    /// holds its own table); these rows drive it through THIS service's question, over the
    /// bodies its own operations carry.
    #[test]
    fn only_a_surrogate_escape_outside_a_pair_is_unpaired() {
        // (case, the request body, whether it carries text with no encoding)
        let rows: &[(&str, &str, bool)] = &[
            ("no escape at all", r#"{"Text":"Patient Jane Doe."}"#, false),
            (
                "a complete pair",
                r#"{"Text":"Admission note \ud83d\udccb: John Doe."}"#,
                false,
            ),
            (
                "two complete pairs in a row",
                r#"{"Text":"\ud83c\udfe5\ud83d\udcc5 note"}"#,
                false,
            ),
            (
                "a non-surrogate escape beside a pair",
                r#"{"Text":"a\tb \ud83d\udccb \u00e9"}"#,
                false,
            ),
            (
                "an unpaired high half",
                r#"{"Text":"Admission note \ud83d: John Doe."}"#,
                true,
            ),
            (
                "an unpaired low half",
                r#"{"Text":"Admission note \udccb: John Doe."}"#,
                true,
            ),
            (
                "a high half at the very end of the body",
                r#"{"Text":"Admission note \ud83d"#,
                true,
            ),
            (
                "a high half followed by another high half",
                r#"{"Text":"\ud83d\ud83d"}"#,
                true,
            ),
            (
                "a high half followed by a non-surrogate escape",
                r#"{"Text":"\ud83d\u00e9"}"#,
                true,
            ),
            (
                "a low half before a high one",
                r#"{"Text":"\udccb\ud83d"}"#,
                true,
            ),
            (
                "an escaped backslash before what reads like a pair",
                r#"{"Text":"\\ud83d\\udccb"}"#,
                false,
            ),
            (
                "an escaped backslash before a real high half",
                r#"{"Text":"\\\ud83d"}"#,
                true,
            ),
            (
                "an escape that is not four hex digits",
                r#"{"Text":"\u00"}"#,
                false,
            ),
            ("an empty body", "", false),
        ];
        for (case, body, expected) in rows {
            let request = ::http::Request::builder()
                .method("POST")
                .uri("/")
                .header("content-type", "application/x-amz-json-1.1")
                .body(::aws_smithy_types::body::SdkBody::from(*body))
                .expect("a well-formed request");
            let request =
                RtRequest::try_from(request).expect("a request the runtime reads");
            let actual = carries_unencodable_text(&request);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected unpaired={expected}, got {actual} for {body:?}"
            );
        }
    }

    /// RULE: the set this rule covers is the operations that DECLARE the modelled error —
    /// every synchronous text operation, and no job operation.
    #[test]
    fn the_rule_covers_every_text_analysis_operation() {
        for operation in [
            "DetectEntities",
            "DetectEntitiesV2",
            "DetectPHI",
            "InferICD10CM",
            "InferRxNorm",
            "InferSNOMEDCT",
        ] {
            assert!(
                TEXT_ANALYSIS_OPERATIONS.contains(&operation),
                "case {operation:?}: every operation declaring the modelled encoding error \
                 is covered"
            );
        }
        for operation in [
            "StartPHIDetectionJob",
            "StartEntitiesDetectionV2Job",
            "DescribePHIDetectionJob",
            "ListPHIDetectionJobs",
        ] {
            assert!(
                !TEXT_ANALYSIS_OPERATIONS.contains(&operation),
                "case {operation:?}: an operation that takes no document declares no \
                 encoding error"
            );
        }
    }
}
