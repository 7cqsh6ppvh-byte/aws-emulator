// SPDX-License-Identifier: CC0-1.0

//! The VALUE half of a boundary constraint refusal's clause: the value the request carried,
//! for every member of this service's models — one whose shape is `@sensitive` included.
//!
//! ## The rule
//!
//! A clause of this service's boundary refusal states the value the request carried for the
//! member it is about — `Value '<the submitted value>' at '<member path>' failed to satisfy
//! constraint: …` — whatever shape that member targets: the message is the only place the
//! boundary reports the offending input back, and it is built from the request rather than
//! from the model, so a trait about how the shape's values are TREATED does not change which
//! value the clause names. The clause names no value only where there is none to name: a
//! member the request left out, and a collection, which has no scalar rendering.
//!
//! The framework's own constraint walk
//! (`vendor/smithy-schema-server/src/constraints.rs`) decides it the other way for one class
//! of member: it DROPS the value as it records a violation about a member whose shape carries
//! `@sensitive`, so the clause reads `Value at '<member path>' …`. Every ARN member of this
//! model targets a shape that does carry it (`smithy_query(query="shape",shape="Arn")` —
//! `@length` 1..1024, `@pattern` `^arn[\/\:\-\_\.a-zA-Z0-9]+$`, `@sensitive`), and so does
//! every idempotency token (`ClientRequestToken`), so a refusal of an ARN or a token named
//! the member and the requirement and nothing of what was submitted — a sentence the service
//! does not word that way, leaving a caller that sent several of them unable to tell which
//! value was refused.
//!
//! ## Where it is applied
//!
//! That walk cannot be edited from here (`vendor/` is read-only) and the refusal seam
//! [`super::EmulatedService::override_refusal`] is handed the violations ALONE, by which time
//! the dropped value is out of reach. So the value is restored at the one place the REQUEST
//! is still at hand: around the operation, through the shared wrapper
//! [`::service_common::quoted_refusals::QuotedRefusals`], which re-reads the request through
//! the framework's own deserializer and constraint walk and words the refusal through this
//! service's own [`super::EmulatedService::override_refusal`] and the generated envelope. The
//! envelope, the clause count, the member paths, the requirements and the published `@pattern`
//! expressions ([`super::published_patterns`]) are therefore untouched; only the value half of
//! a clause changes, and only where the framework wrote something other than the submitted
//! value — a value it withheld for a `@sensitive` member, or one it elided past its own echo
//! ceiling.
//!
//! The wrapper sits INSIDE this service's authorization gate
//! ([`super::authorization::Gated`], the one layer every operation of this service is served
//! behind), so the chain is gate, refusal, operation: IAM's decision about the action is taken
//! before the request is read for constraints, exactly as it was before this layer existed,
//! and a caller the policies refuse still learns nothing about the request it sent. Because
//! the wrapper is handed the operation itself, every question about the operation it does not
//! answer — the auth schemes the model says must sign the request among them — is forwarded to
//! that modelled operation and not re-decided here.

use ::service_common::quoted_refusals::QuotedRefusals;
use ::smithy_server_runtime::{ErasedOperation, Operation};

/// One modelled operation, served with the value half of every constraint clause restored to
/// what the request carried.
pub type Quoting<Op> = QuotedRefusals<Op>;

/// Serve `operation` behind a refusal whose clauses quote the submitted value.
///
/// [`QuotedRefusals::restoring_elided_values`] is the mode whose clause quotes the value at a
/// member the validating walk WITHHELD one for, which is this service's recorded sentence, and
/// which leaves every clause the framework wrote from something that is not a value of the
/// request — a collection's element count — as that walk wrote it.
#[must_use]
pub fn quoting_submitted_values<Op: Operation + ErasedOperation>(operation: Op) -> Quoting<Op> {
    QuotedRefusals::restoring_elided_values(operation)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{quoting_submitted_values, ErasedOperation, Operation};

    /// Assert that the layers this service serves `Op` behind report the SCHEMES the model
    /// declares for `Op` itself — `build` makes one instance of it over an engine carrying no
    /// state, which is all a question about the model needs.
    fn assert_schemes_forwarded<Op, Build>(case: &str, build: Build)
    where
        Op: Operation + ErasedOperation,
        Build: Fn() -> Op,
    {
        let modelled = build().auth_schemes();
        assert!(
            modelled.is_some_and(|schemes| !schemes.is_empty()),
            "case {case:?}: expected the model to declare a scheme for this operation, got \
             {modelled:?}"
        );
        let quoting = quoting_submitted_values(build()).auth_schemes();
        assert_eq!(
            quoting, modelled,
            "case {case:?}: expected the quoting layer to report the modelled schemes, got \
             {quoting:?}"
        );
        let gated =
            super::super::authorization::Gated::<Op, ()>::new(Arc::new(()), build()).auth_schemes();
        assert_eq!(
            gated, modelled,
            "case {case:?}: expected the gate to report the modelled schemes, got {gated:?}"
        );
    }

    /// RULE: standing a layer in front of an operation does not change which schemes the model
    /// says must sign a request for it — neither this one nor the gate it is served inside
    /// answers that question itself.
    ///
    /// The rows span the bindings an operation of this service takes its input in: a URI path
    /// label alone, a label with a body, and a body alone.
    #[test]
    fn wrapping_an_operation_keeps_the_modelled_auth_schemes() {
        assert_schemes_forwarded("DeleteMediaPipeline", || {
            crate::ops::delete_media_pipeline::DeleteMediaPipeline::<()>::new(Arc::new(()))
        });
        assert_schemes_forwarded("StartSpeakerSearchTask", || {
            crate::ops::start_speaker_search_task::StartSpeakerSearchTask::<()>::new(Arc::new(()))
        });
        assert_schemes_forwarded("CreateMediaInsightsPipelineConfiguration", || {
            crate::ops::create_media_insights_pipeline_configuration::CreateMediaInsightsPipelineConfiguration::<()>::new(
                Arc::new(()),
            )
        });
    }
}
