// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `list_command_invocations` operation.
//!
//! The `@generated` marker is absent on purpose, and this file is HAND-WRITTEN at a
//! generated path, for the reason its sibling `list_commands_types.rs` states in full: the
//! two shapes this operation's `Filters` reaches whose published form is not the one the
//! service enforces — `CommandFilterKey` and `CommandFilterList` — are declared from the
//! small overlay model `smithy-model/local-additions.json` (see
//! `smithy-model/LOCAL-ADDITIONS.md`), which restates this operation's INPUT against the
//! snapshot's own target shapes. The snapshot itself is kept EXACTLY as shipped, and
//! nothing about the wire is hand-written here.
//!
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-ssm-amazonssm.json");

/// The invocation listing's input, declared from the overlay model for the same reason as
/// its sibling's: the filters a request may carry are the ones the service accepts.
#[smithy_macros::smithy(
    shape = "com.amazonaws.ssm#ListCommandInvocationsRequest",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct ListCommandInvocationsInput {
    pub command_id: Option<String>,
    pub instance_id: Option<String>,
    pub max_results: Option<i32>,
    pub next_token: Option<String>,
    pub filters: Option<Vec<CommandFilter>>,
    pub details: bool,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ssm#ListCommandInvocationsResult")]
#[derive(Debug, Clone, Default)]
pub struct ListCommandInvocationsOutput {
    pub command_invocations: Option<Vec<CommandInvocation>>,
    pub next_token: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ssm#CommandInvocation")]
#[derive(Debug, Clone, Default)]
pub struct CommandInvocation {
    pub command_id: Option<String>,
    pub instance_id: Option<String>,
    pub instance_name: Option<String>,
    pub comment: Option<String>,
    pub document_name: Option<String>,
    pub document_version: Option<String>,
    pub requested_date_time: Option<::aws_smithy_types::DateTime>,
    pub status: Option<String>,
    pub status_details: Option<String>,
    pub trace_output: Option<String>,
    pub standard_output_url: Option<String>,
    pub standard_error_url: Option<String>,
    pub command_plugins: Option<Vec<CommandPlugin>>,
    pub service_role: Option<String>,
    pub notification_config: Option<NotificationConfig>,
    pub cloud_watch_output_config: Option<CloudWatchOutputConfig>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ssm#CommandPlugin")]
#[derive(Debug, Clone, Default)]
pub struct CommandPlugin {
    pub name: Option<String>,
    pub status: Option<String>,
    pub status_details: Option<String>,
    pub response_code: i32,
    pub response_start_date_time: Option<::aws_smithy_types::DateTime>,
    pub response_finish_date_time: Option<::aws_smithy_types::DateTime>,
    pub output: Option<String>,
    pub standard_output_url: Option<String>,
    pub standard_error_url: Option<String>,
    pub output_s3_region: Option<String>,
    pub output_s3_bucket_name: Option<String>,
    pub output_s3_key_prefix: Option<String>,
}

