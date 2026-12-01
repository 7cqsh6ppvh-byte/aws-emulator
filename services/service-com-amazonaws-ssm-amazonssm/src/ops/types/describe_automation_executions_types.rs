// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `describe_automation_executions` operation.
//!
//! The `@generated` marker is absent on purpose, and this file is HAND-WRITTEN at a
//! generated path: the published model snapshot beside it is kept EXACTLY as shipped, and
//! the shape of this operation's `Filters` whose published form is not the one the service
//! enforces — `AutomationExecutionFilterKey`, whose value set the service accepts the two
//! SCHEDULED-TIME keys of a change request's schedule in beside the twelve the snapshot
//! declares — is declared from the small overlay model
//! `smithy-model/local-additions.json` instead (see `smithy-model/LOCAL-ADDITIONS.md`).
//! The overlay restates this operation's INPUT against the snapshot's own target shapes, so
//! every other part of it — the member names, the filter list's length, the page-size range,
//! the filter value's band — is captured exactly as the snapshot spells it, and only that
//! one type is the service's. Nothing about the wire is hand-written: the member names, the
//! shape ids and the constraints all come from a model file.
//!
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-ssm-amazonssm.json");

/// The execution report's input, declared from the overlay model — the shape whose
/// `Filters` member reaches the type the snapshot declares narrower than the service
/// enforces (see the module docs).
#[smithy_macros::smithy(
    shape = "com.amazonaws.ssm#DescribeAutomationExecutionsRequest",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct DescribeAutomationExecutionsInput {
    pub filters: Option<Vec<AutomationExecutionFilter>>,
    pub max_results: Option<i32>,
    pub next_token: Option<String>,
}

/// The filter the report narrows by, declared from the same overlay: a nested structure is
/// validated against its OWN schema, so restating it is what moves both halves of the
/// member's behaviour — which keys it admits, and which keys a refusal of it states.
#[smithy_macros::smithy(
    shape = "com.amazonaws.ssm#AutomationExecutionFilter",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct AutomationExecutionFilter {
    pub key: String,
    pub values: Vec<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ssm#DescribeAutomationExecutionsResult")]
#[derive(Debug, Clone, Default)]
pub struct DescribeAutomationExecutionsOutput {
    pub automation_execution_metadata_list: Option<Vec<AutomationExecutionMetadata>>,
    pub next_token: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ssm#AutomationExecutionMetadata")]
#[derive(Debug, Clone, Default)]
pub struct AutomationExecutionMetadata {
    pub automation_execution_id: Option<String>,
    pub document_name: Option<String>,
    pub document_version: Option<String>,
    pub automation_execution_status: Option<String>,
    pub execution_start_time: Option<::aws_smithy_types::DateTime>,
    pub execution_end_time: Option<::aws_smithy_types::DateTime>,
    pub executed_by: Option<String>,
    pub log_file: Option<String>,
    pub outputs: Option<std::collections::HashMap<String, Vec<String>>>,
    pub mode: Option<String>,
    pub parent_automation_execution_id: Option<String>,
    pub current_step_name: Option<String>,
    pub current_action: Option<String>,
    pub failure_message: Option<String>,
    pub warning_message: Option<String>,
    pub target_parameter_name: Option<String>,
    pub targets: Option<Vec<Target>>,
    pub target_maps: Option<Vec<std::collections::HashMap<String, Vec<String>>>>,
    pub resolved_targets: Option<ResolvedTargets>,
    pub max_concurrency: Option<String>,
    pub max_errors: Option<String>,
    pub target: Option<String>,
    pub automation_type: Option<String>,
    pub alarm_configuration: Option<AlarmConfiguration>,
    pub triggered_alarms: Option<Vec<AlarmStateInformation>>,
    pub target_locations_url: Option<String>,
    pub automation_subtype: Option<String>,
    pub scheduled_time: Option<::aws_smithy_types::DateTime>,
    pub runbooks: Option<Vec<Runbook>>,
    pub ops_item_id: Option<String>,
    pub association_id: Option<String>,
    pub change_request_name: Option<String>,
}

