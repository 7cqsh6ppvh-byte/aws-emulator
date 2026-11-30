// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `get_workflow` operation.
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

// Both members this input declares a constraint for — `WorkflowArn` and the version
// identifier, each `@length` plus `@pattern` (`smithy_query(query="operation",
// operation="GetWorkflow")`) — are checked by the handler.
#[smithy_macros::smithy(
    shape = "com.amazonaws.mwaaserverless#GetWorkflowRequest",
    skip_validation = ["WorkflowArn", "WorkflowVersion"]
)]
#[derive(Debug, Clone, Default)]
pub struct GetWorkflowInput {
    pub workflow_arn: String,
    pub workflow_version: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#GetWorkflowResponse")]
#[derive(Debug, Clone, Default)]
pub struct GetWorkflowOutput {
    pub workflow_arn: String,
    pub workflow_version: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub modified_at: Option<::aws_smithy_types::DateTime>,
    pub encryption_configuration: Option<EncryptionConfiguration>,
    pub logging_configuration: Option<LoggingConfiguration>,
    pub engine_version: Option<i32>,
    pub workflow_status: Option<String>,
    pub definition_s3_location: Option<DefinitionS3Location>,
    pub code: Option<Code>,
    pub code_snapshotted_at: Option<::aws_smithy_types::DateTime>,
    pub schedule_configuration: Option<ScheduleConfiguration>,
    pub role_arn: Option<String>,
    pub network_configuration: Option<NetworkConfiguration>,
    pub environment: Option<Environment>,
    pub trigger_mode: Option<String>,
    pub workflow_definition: Option<String>,
    pub on_behalf_of: Option<OnBehalfOfDetails>,
    pub identity_context_status: Option<IdentityContextStatus>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#IdentityContextStatus")]
#[derive(Debug, Clone, Default)]
pub struct IdentityContextStatus {
    pub status: Option<String>,
    pub reason: Option<String>,
    pub expires_at: Option<::aws_smithy_types::DateTime>,
}

