// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `create_workflow` operation.
//!
//! HAND-WRITTEN at a generated path. The shapes below are the model's, rendered from it;
//! what is added by hand is the `skip_validation` list on the INPUT, which the model
//! cannot express and which is what moves this operation's refusal of a bad member value
//! from the framework's generic boundary answer to the modelled `ValidationException` its
//! handler states (over the shadow member schemas `crate::state` re-declares). The
//! generator's marker is deliberately absent, so a model update leaves this file alone
//! rather than dropping that list again; the cost is that every shape here is kept in
//! agreement with the model by hand.
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-mwaaserverless-amazonmwaaserverless.json");

// Members whose modelled constraints the handler checks itself, by driving the
// framework's own constraint walk over the shadow member schemas `crate::state`
// re-declares, so a bad value is answered with the modelled `ValidationException` —
// `Message`, `Reason` and a `FieldList` entry per offending member — instead of the
// framework's generic boundary refusal. One entry per member this input declares a
// constraint for: `Name`, `ClientToken`, `RoleArn`, `Description` and `TriggerMode`
// carry `@length`/`@pattern`, `Tags` an entry-count bound beside its key and value
// shapes' own, and `OnBehalfOf` the `OnBehalfOfIdentity` value set
// (`smithy_query(query="operation", operation="CreateWorkflow")`).
#[smithy_macros::smithy(
    shape = "com.amazonaws.mwaaserverless#CreateWorkflowRequest",
    skip_validation = [
        "Name",
        "ClientToken",
        "RoleArn",
        "Description",
        "Tags",
        "TriggerMode",
        "OnBehalfOf"
    ]
)]
#[derive(Debug, Clone, Default)]
pub struct CreateWorkflowInput {
    pub name: String,
    pub client_token: Option<String>,
    pub definition_s3_location: DefinitionS3Location,
    pub code: Option<Code>,
    pub role_arn: String,
    pub description: Option<String>,
    pub encryption_configuration: Option<EncryptionConfiguration>,
    pub logging_configuration: Option<LoggingConfiguration>,
    pub engine_version: Option<i32>,
    pub network_configuration: Option<NetworkConfiguration>,
    pub environment: Option<Environment>,
    pub tags: Option<std::collections::HashMap<String, String>>,
    pub trigger_mode: Option<String>,
    pub on_behalf_of: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#CreateWorkflowResponse")]
#[derive(Debug, Clone, Default)]
pub struct CreateWorkflowOutput {
    pub workflow_arn: String,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub revision_id: Option<String>,
    pub workflow_status: Option<String>,
    pub workflow_version: Option<String>,
    pub is_latest_version: Option<bool>,
    pub warnings: Option<Vec<String>>,
}

