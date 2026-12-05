// SPDX-License-Identifier: CC0-1.0

//! How this service refuses submitted text that is not valid UTF-8.
//!
//! # The rule
//!
//! Every operation that takes a document declares `InvalidRequestException`
//! (`@httpError 400`, "The request is invalid.", see [`TEXT_OPERATIONS`]). A JSON request
//! body may escape a UTF-16 code unit (`\uXXXX`), and a surrogate escape that is not part
//! of a high-then-low PAIR denotes no character at all: there is no UTF-8 encoding of it,
//! so such a body carries text the operation cannot analyse — which is this service's own
//! client-input refusal rather than a codec failure. The whole call is refused with HTTP
//! 400, that code and the sentence Amazon Comprehend states for the class
//! ([`INVALID_ENCODING_MESSAGE`]); the offending entry of a batch does NOT become an
//! `ErrorList` row, because no document of the request was accepted. A request carrying
//! the complete pair in the same place is analysed normally.
//!
//! # Why it is stated here
//!
//! Left alone, nothing of the request reaches a handler: the shared JSON string decoder
//! refuses an escape it cannot turn into a `char`, and that refusal is rendered as a codec
//! failure — `ValidationException`, a code this model does not declare, carrying the
//! decoder's own diagnostic, which quotes the fragment of the document the escape sits in.
//! Every document member of this model is `@sensitive`
//! (`smithy_query(query="operation",operation="BatchDetectKeyPhrases")`), so echoing any of
//! it is precisely what this service's refusal wording
//! ([`super::violation_clause`]) takes care never to do, and a client branching on the
//! modelled error code never sees the refusal at all.
//!
//! The decoder is in the agent-immutable `vendor/` tree, so this service answers the class
//! at the one seam that sees the request BEFORE the walk begins: the operation
//! `Service::override_operation` hands back. The question itself — does the body escape an
//! unpaired surrogate — is the workspace's one reading of it
//! (`service_common::json_text_encoding`), so two services cannot answer it differently;
//! only the error class, the member its sentence travels in and the words are this
//! service's. Every other request, including every valid one and every other refusal, is
//! served by the generated routing table exactly as it is today.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, ErasedServiceDefinition, OperationContext, Refused, Service,
};

/// The modelled error this service refuses text that has no UTF-8 encoding with. Its
/// `@httpError` is 400, which is the status the envelope below renders.
const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";

/// The whole sentence that error carries — fixed text, with no variable part: the failure
/// is about the ENCODING of the submitted text rather than about any value in it, so
/// nothing of the document, and no member path, is named.
const INVALID_ENCODING_MESSAGE: &str = "Please provide a valid utf-8 encoded text.";

/// The body member a modelled error of this service carries its sentence in, and the one
/// the framework's own refusal renderer writes it in.
///
/// `InvalidRequestException$Message` is spelled with a capital and carries no `@jsonName`
/// (`smithy_query(query="shape",shape="InvalidRequestException")`), and an `awsJson1_1`
/// member with no `@jsonName` goes on the wire under its Smithy name — so that is where a
/// client, and an SDK deserializing the exception the code names, reads it. The
/// framework's pre-handler renderer builds a synthetic shape whose member is the lowercase
/// `message`, so the sentence is moved into the modelled member below.
const MODELLED_MESSAGE_MEMBER: &str = "Message";
const RENDERED_MESSAGE_MEMBER: &str = "message";

/// Every operation of this model that takes a document from the request and declares
/// `InvalidRequestException`
/// (`smithy_query(query="operation",operation="BatchDetectDominantLanguage,BatchDetectEntities,BatchDetectKeyPhrases,BatchDetectSentiment,BatchDetectSyntax,BatchDetectTargetedSentiment,ClassifyDocument,ContainsPiiEntities,DetectDominantLanguage,DetectEntities,DetectKeyPhrases,DetectPiiEntities,DetectSentiment,DetectSyntax,DetectTargetedSentiment,DetectToxicContent")`):
/// the real-time inference family, each of which carries the submitted text in `Text`,
/// `TextList` or `TextSegments`.
///
/// An operation outside this set takes no document — an asynchronous job submission
/// carries locations and a role, a control-plane call carries names and ARNs — so its
/// request is left to the walk, whatever its body escapes.
const TEXT_OPERATIONS: [&str; 16] = [
    "BatchDetectDominantLanguage",
    "BatchDetectEntities",
    "BatchDetectKeyPhrases",
    "BatchDetectSentiment",
    "BatchDetectSyntax",
    "BatchDetectTargetedSentiment",
    "ClassifyDocument",
    "ContainsPiiEntities",
    "DetectDominantLanguage",
    "DetectEntities",
    "DetectKeyPhrases",
    "DetectPiiEntities",
    "DetectSentiment",
    "DetectSyntax",
    "DetectTargetedSentiment",
    "DetectToxicContent",
];

/// Whether this layer refuses `req`: it addresses an operation that takes a document, and
/// its body carries text that has no UTF-8 encoding.
///
/// The routing key is read with the protocol THIS request is served in, which is the one
/// the router routes it with — this model declares two.
pub(super) fn refuses(definition: &dyn ErasedServiceDefinition, req: &RtRequest) -> bool {
    operation_of(definition, req).is_some_and(|key| TEXT_OPERATIONS.contains(&key))
        && ::service_common::json_text_encoding::carries_unencodable_text(req)
}

/// The operation `req` addresses, as this service's routing table names it.
fn operation_of<'q>(
    definition: &dyn ErasedServiceDefinition,
    req: &'q RtRequest,
) -> Option<&'q str> {
    definition
        .wire_protocol(req)
        .protocol()
        .routing_key(req)
        .ok()
}

/// The operation this service serves for a request whose submitted text has no UTF-8
/// encoding.
///
/// An [`ErasedOperation`] rather than a response built in `Service::override_operation`,
/// because that seam hands the router a BORROWED operation. It holds no state: the refusal
/// is re-derived from the same request the router passes back into
/// [`ErasedOperation::run`], so one value serves every such request.
pub(super) struct UnencodableText;

/// The one value of [`UnencodableText`] this service hands back.
pub(super) static UNENCODABLE_TEXT: UnencodableText = UnencodableText;

impl ErasedOperation for UnencodableText {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        let definition = svc.definition();
        // The same decision `Service::override_operation` made, re-derived from the same
        // request: this operation is reached only when it answered `Some`, so the refusal
        // is found again. Were it somehow not, the request is served exactly as the
        // generated routing table would serve it rather than refused in words nothing
        // decided.
        if !refuses(definition, req) {
            return match operation_of(definition, req)
                .and_then(|key| definition.routing_table().get(key))
            {
                Some(op) => op.run(svc, req, ctx),
                None => Box::pin(std::future::ready(definition.routing_error_response(req))),
            };
        }
        // The envelope and the status of a client-input refusal are the protocol's own —
        // the same ones every refused request of this service answers in — the code and
        // the sentence are the modelled error's, and the member the sentence travels in is
        // the one that error's own shape declares.
        let refused = definition.refusal_response(
            ::aws_smithy_schema_server::ProtocolError::Invalid(Vec::new()),
            Some(Refused {
                code: INVALID_REQUEST_EXCEPTION.to_string(),
                message: INVALID_ENCODING_MESSAGE.to_string(),
            }),
            req,
        );
        Box::pin(std::future::ready(
            ::service_common::error_detail_member::with_renamed_detail_member(
                refused,
                &[INVALID_REQUEST_EXCEPTION],
                RENDERED_MESSAGE_MEMBER,
                MODELLED_MESSAGE_MEMBER,
            ),
        ))
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // `None` is "defer to the modelled operation the routing key names", so a request
        // this layer refuses is still authenticated exactly as the operation it addressed
        // is: text in the wrong encoding is no reason to answer an unsigned caller.
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the set this rule covers is the operations that take a DOCUMENT from the
    /// request — the real-time inference family — and no operation that takes locations
    /// and names instead.
    #[test]
    fn the_rule_covers_every_operation_that_takes_a_document() {
        for operation in [
            "DetectKeyPhrases",
            "BatchDetectKeyPhrases",
            "DetectToxicContent",
            "ClassifyDocument",
        ] {
            assert!(
                TEXT_OPERATIONS.contains(&operation),
                "case {operation:?}: an operation that takes a document is covered"
            );
        }
        for operation in [
            "StartKeyPhrasesDetectionJob",
            "StartSentimentDetectionJob",
            "DescribeKeyPhrasesDetectionJob",
            "ListSentimentDetectionJobs",
            "CreateDocumentClassifier",
        ] {
            assert!(
                !TEXT_OPERATIONS.contains(&operation),
                "case {operation:?}: an operation that takes no document is left to the walk"
            );
        }
    }
}
