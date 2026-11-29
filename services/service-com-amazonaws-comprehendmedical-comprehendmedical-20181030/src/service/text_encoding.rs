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
//! question — does it escape an unpaired surrogate — and, for an operation that declares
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

/// The first and the last UTF-16 code unit of the surrogate range: a unit in it is HALF of
/// an astral character's encoding and denotes no character on its own.
const FIRST_SURROGATE: u32 = 0xD800;
const LAST_SURROGATE: u32 = 0xDFFF;

/// The header a request declares the media type of its body in, and the media type a
/// request of this model's JSON protocol declares (`application/x-amz-json-1.1`) — matched
/// on the family rather than on the whole value, which carries the protocol's version.
const CONTENT_TYPE_HEADER: &str = "content-type";
const JSON_MEDIA_TYPE: &str = "json";

/// The last HIGH surrogate: a high unit is the first half of a pair, a low unit the
/// second.
const LAST_HIGH_SURROGATE: u32 = 0xDBFF;

/// Whether `body` escapes a UTF-16 surrogate that is not part of a high-then-low pair.
///
/// Reads the escapes alone, which is all this question needs: `\\` is one escaped
/// backslash (and so NOT the start of an escape), `\uXXXX` is one code unit, and any other
/// escape is two bytes. A high unit must be followed immediately by the `\uXXXX` escape of
/// a low unit, and a low unit must follow a high one; anything else is an unpaired half.
/// An escape that is not four hex digits is malformed JSON rather than text in the wrong
/// encoding, and is left to the codec.
fn escapes_an_unpaired_surrogate(body: &[u8]) -> bool {
    /// One `\uXXXX` escape's code unit, from the bytes that follow the `u`.
    fn code_unit(hex: &[u8]) -> Option<u32> {
        let digits = hex.get(..4)?;
        let text = std::str::from_utf8(digits).ok()?;
        u32::from_str_radix(text, 16).ok()
    }

    // The high half this scan has read and not yet paired.
    let mut pending_high = false;
    let mut at = 0usize;
    while at < body.len() {
        let (step, unit) = match (body.get(at), body.get(at + 1)) {
            // An escaped backslash: the two bytes are one character, and the `u` of any
            // `\\uXXXX` that follows is a literal `u`.
            (Some(b'\\'), Some(b'\\')) => (2, None),
            (Some(b'\\'), Some(b'u')) => match code_unit(body.get(at + 2..).unwrap_or_default()) {
                Some(unit) => (6, Some(unit)),
                // Not an escape of a code unit at all.
                None => (2, None),
            },
            // Every other escape, and every byte that is not one.
            (Some(b'\\'), Some(_)) => (2, None),
            _ => (1, None),
        };
        at += step;
        match unit {
            Some(unit) if (FIRST_SURROGATE..=LAST_HIGH_SURROGATE).contains(&unit) => {
                // A high half where one was already pending leaves the first unpaired.
                if pending_high {
                    return true;
                }
                pending_high = true;
            }
            Some(unit) if (FIRST_SURROGATE..=LAST_SURROGATE).contains(&unit) => {
                // A low half pairs with the high one before it, and is unpaired without.
                if !pending_high {
                    return true;
                }
                pending_high = false;
            }
            // Anything else — another code unit, or no escape — cannot complete a pending
            // high half.
            _ if pending_high => return true,
            _ => {}
        }
    }
    pending_high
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
            // A `\uXXXX` escape is JSON's, so only a JSON request carries one: the body of
            // a request in this model's other protocol is binary, and bytes that happen to
            // read like an escape are not one.
            let json = req
                .headers()
                .get(CONTENT_TYPE_HEADER)
                .is_some_and(|declared| declared.contains(JSON_MEDIA_TYPE));
            // `bytes()` is the whole body of an in-memory request, which is what this
            // protocol's requests carry; a body that cannot be read without consuming it
            // is left to the walk rather than guessed at.
            let unpaired = req
                .body()
                .bytes()
                .is_some_and(escapes_an_unpaired_surrogate);
            if analyses_text && json && unpaired {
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

    /// RULE: a body escapes an unpaired surrogate when a high half is not followed by the
    /// escape of a low one, or a low half follows no high one — and a complete pair,
    /// wherever it sits and whatever escapes surround it, is not unpaired.
    #[test]
    fn only_a_surrogate_escape_outside_a_pair_is_unpaired() {
        // (case, the request body, whether it escapes an unpaired surrogate)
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
            let actual = escapes_an_unpaired_surrogate(body.as_bytes());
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
