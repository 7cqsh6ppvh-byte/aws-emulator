// SPDX-License-Identifier: CC0-1.0

//! What a `StartAutomatedReasoningPolicyBuildWorkflow` token is BOUND to: the start that
//! token accepted, and the digest of the request it accepted it under.
//!
//! One file per concern of this service's store, beside [`super::annotations`], which holds
//! the other digest this family takes over a request's content. The record a start writes,
//! and the lifecycle its clock owes it, stay in [`super::automated_reasoning_policies`].
//!
//! `clientRequestToken` makes a request "complete no more than once"
//! (`smithy_query(query="operation",operation="StartAutomatedReasoningPolicyBuildWorkflow")`),
//! which is a statement about ONE request: a token answers for the request it was first
//! bound to, so a later request carrying it has to be compared against that one before it
//! can be answered as already done. The comparison is over the request's CONTENT — the
//! workflow type it asks for and the source content it would build from, beside the policy
//! the token is already scoped to — because those are what the start would have acted on,
//! and nothing else about a start distinguishes two of them.

use super::*;
use crate::ops::types::{
    AutomatedReasoningPolicyBuildWorkflowDocument, AutomatedReasoningPolicyBuildWorkflowSource,
    AutomatedReasoningPolicyGenerateFidelityReportContent,
    AutomatedReasoningPolicyWorkflowTypeContent,
};

/// The start an `@idempotencyToken` of
/// `StartAutomatedReasoningPolicyBuildWorkflow` accepted: the workflow it started, and the
/// digest of the request it was accepted under ([`build_workflow_request_digest`]).
///
/// The digest is held beside the id because a replay is only a replay of the request the
/// token already answered for: a later start carrying that token with other content asks
/// for other work, which a bound token must not answer as already done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedAutomatedReasoningPolicyBuildWorkflow {
    /// `buildWorkflowId` — the workflow this token's start minted.
    pub build_workflow_id: String,
    /// The digest of the request that start carried, as [`build_workflow_request_digest`]
    /// takes it.
    pub request_digest: String,
}

/// The digest that identifies the REQUEST a build-workflow start carried: a function of the
/// `buildWorkflowType` it asked for and the `sourceContent` it would have built from, and of
/// nothing else.
///
/// Taken over a canonical rendering of those members ([`canonical_build_workflow_request`])
/// rather than over the request bytes, so two spellings of one request digest alike and any
/// change to either member changes the digest. SHA-512 hex, the digest and the encoding this
/// service's other content digests use ([`super::annotation_set_hash`],
/// [`super::policy_definition_hash`]) — it is compared, never published, so no modelled
/// shape constrains its width.
#[must_use]
pub fn build_workflow_request_digest(
    workflow_type: &str,
    source: &AutomatedReasoningPolicyBuildWorkflowSource,
) -> String {
    use ::sha2::{Digest, Sha512};

    let canonical = canonical_build_workflow_request(workflow_type, source).to_string();
    ::hex::encode(Sha512::digest(canonical.as_bytes()))
}

/// A build-workflow start's content as the one JSON value [`build_workflow_request_digest`]
/// digests: the workflow type, the policy definition the build would start from, and the
/// workflow content it would run on, each named as the model names that member
/// (`smithy_query(query="shape",shape="AutomatedReasoningPolicyBuildWorkflowSource")`).
///
/// The two members that are themselves content this service already digests — the policy
/// definition and a repair's annotation set — are rendered as THEIR digests, so one rule
/// decides when two definitions or two annotation sets are the same content here and
/// everywhere else. An ABSENT member renders as `null` rather than as the digest of an empty
/// one, so a request that named no definition differs from one that sent an empty definition.
fn canonical_build_workflow_request(
    workflow_type: &str,
    source: &AutomatedReasoningPolicyBuildWorkflowSource,
) -> ::serde_json::Value {
    ::serde_json::json!({
        "buildWorkflowType": workflow_type,
        "policyDefinition": source
            .policy_definition
            .as_ref()
            .map(|definition| policy_definition_hash(Some(definition))),
        "workflowContent": source
            .workflow_content
            .as_ref()
            .map(canonical_workflow_content),
    })
}

/// One form of `workflowContent` as its canonical JSON: the union member that is set,
/// carrying that member's own content.
fn canonical_workflow_content(
    content: &AutomatedReasoningPolicyWorkflowTypeContent,
) -> ::serde_json::Value {
    match content {
        AutomatedReasoningPolicyWorkflowTypeContent::Documents(documents) => ::serde_json::json!({
            "documents": canonical_documents(documents),
        }),
        AutomatedReasoningPolicyWorkflowTypeContent::policyRepairAssets(repair) => {
            ::serde_json::json!({
                "policyRepairAssets": {
                    "annotations": annotation_set_hash(&repair.annotations),
                },
            })
        }
        AutomatedReasoningPolicyWorkflowTypeContent::generateFidelityReportContent(
            AutomatedReasoningPolicyGenerateFidelityReportContent::Documents(documents),
        ) => ::serde_json::json!({
            "generateFidelityReportContent": { "documents": canonical_documents(documents) },
        }),
        AutomatedReasoningPolicyWorkflowTypeContent::iterativeRefinementContent(content) => {
            ::serde_json::json!({
                "iterativeRefinementContent": {
                    "documents": canonical_documents(&content.documents),
                    "feedback": content.feedback,
                },
            })
        }
    }
}

/// A document list as its canonical JSON: every member of every document, in the list's own
/// order, the bytes hex-encoded so the rendering is text whatever the document carried.
fn canonical_documents(
    documents: &[AutomatedReasoningPolicyBuildWorkflowDocument],
) -> ::serde_json::Value {
    ::serde_json::Value::Array(
        documents
            .iter()
            .map(|document| {
                ::serde_json::json!({
                    "document": ::hex::encode(&document.document),
                    "documentContentType": document.document_content_type,
                    "documentName": document.document_name,
                    "documentDescription": document.document_description,
                })
            })
            .collect(),
    )
}
