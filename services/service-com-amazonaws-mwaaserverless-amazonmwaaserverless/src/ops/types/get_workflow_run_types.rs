// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `get_workflow_run` operation.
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

// Both members this input declares a constraint for — `WorkflowArn` and `RunId`, each
// `@length` plus `@pattern` (`smithy_query(query="operation",
// operation="GetWorkflowRun")`) — are checked by the handler.
#[smithy_macros::smithy(
    shape = "com.amazonaws.mwaaserverless#GetWorkflowRunRequest",
    skip_validation = ["WorkflowArn", "RunId"]
)]
#[derive(Debug, Clone, Default)]
pub struct GetWorkflowRunInput {
    pub workflow_arn: String,
    pub run_id: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#GetWorkflowRunResponse")]
#[derive(Debug, Clone, Default)]
pub struct GetWorkflowRunOutput {
    pub workflow_arn: Option<String>,
    pub workflow_version: Option<String>,
    pub run_id: Option<String>,
    pub run_type: Option<String>,
    pub override_parameters: Option<std::collections::HashMap<String, ::aws_smithy_types::Document>>,
    pub run_detail: Option<WorkflowRunDetail>,
    pub on_behalf_of: Option<OnBehalfOfDetails>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#WorkflowRunDetail")]
#[derive(Debug, Clone, Default)]
pub struct WorkflowRunDetail {
    pub workflow_arn: Option<String>,
    pub workflow_version: Option<String>,
    pub run_id: Option<String>,
    pub run_type: Option<String>,
    pub started_on: Option<::aws_smithy_types::DateTime>,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub completed_on: Option<::aws_smithy_types::DateTime>,
    pub modified_at: Option<::aws_smithy_types::DateTime>,
    pub duration: Option<i32>,
    pub error_message: Option<String>,
    pub task_instances: Option<Vec<String>>,
    pub run_state: Option<String>,
}

