// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `update_workflow` operation.
//!
//! HAND-WRITTEN at a generated path, for the reason `create_workflow_types` states: the
//! `skip_validation` list below is what this operation's handler needs to answer a bad
//! member value with the modelled `ValidationException` rather than the framework's
//! generic boundary refusal, and the model cannot express it.
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-mwaaserverless-amazonmwaaserverless.json");

// The members this input declares a constraint for, checked by the handler exactly as
// `CreateWorkflow` checks its own: `WorkflowArn`, `RoleArn`, `Description` and
// `TriggerMode` carry `@length`/`@pattern`, and `OnBehalfOf` the `OnBehalfOfIdentity`
// value set (`smithy_query(query="operation", operation="UpdateWorkflow")`).
#[smithy_macros::smithy(
    shape = "com.amazonaws.mwaaserverless#UpdateWorkflowRequest",
    skip_validation = ["WorkflowArn", "RoleArn", "Description", "TriggerMode", "OnBehalfOf"]
)]
#[derive(Debug, Clone, Default)]
pub struct UpdateWorkflowInput {
    pub workflow_arn: String,
    pub definition_s3_location: DefinitionS3Location,
    pub code: Option<Code>,
    pub role_arn: String,
    pub description: Option<String>,
    pub logging_configuration: Option<LoggingConfiguration>,
    pub engine_version: Option<i32>,
    pub network_configuration: Option<NetworkConfiguration>,
    pub environment: Option<Environment>,
    pub trigger_mode: Option<String>,
    pub on_behalf_of: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#UpdateWorkflowResponse")]
#[derive(Debug, Clone, Default)]
pub struct UpdateWorkflowOutput {
    pub workflow_arn: String,
    pub modified_at: Option<::aws_smithy_types::DateTime>,
    pub workflow_version: Option<String>,
    pub warnings: Option<Vec<String>>,
}

