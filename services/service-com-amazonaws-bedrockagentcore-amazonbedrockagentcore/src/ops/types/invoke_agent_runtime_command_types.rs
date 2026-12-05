// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `invoke_agent_runtime_command` operation.
//!
//! Hand-authored rather than generated: `InvokeAgentRuntimeCommand`'s output member `stream`
//! targets a `@streaming` union, so the op-stub generator emitted neither the operation nor
//! its shapes (`src/ops/SKIPPED_STUBS.md`). Three groups, the same three a hand-authored
//! event-stream operation always needs:
//!
//! * the request shape, declared so the framework's own HTTP-binding deserializer fills it
//!   from the `agentRuntimeArn` URI label, the `qualifier` and `accountId` query parameters,
//!   the session and tracing headers and the JSON payload, and `constraints::validate`
//!   checks it against the model's `@pattern` / `@length` traits — the request half is
//!   validated by the model, not by hand;
//! * the `@httpHeader`-bound half of `InvokeAgentRuntimeCommandResponse`, whose remaining
//!   member is the event-stream payload; and
//! * the event structures `InvokeAgentRuntimeCommandStreamOutput` carries on its `chunk`
//!   member, with the shapes beneath them.
//!
//! Member sets, member order, requiredness and targets come from
//! `smithy_query(query="closure", operation="InvokeAgentRuntimeCommand",
//! model_path="services/service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore/\
//! smithy-model/com-amazonaws-bedrockagentcore-amazonbedrockagentcore.json")`, and the
//! derive re-checks each one against that model at compile time.
//!
//! # Every member here is one the MODEL declares
//!
//! This operation is `InvokeAgentRuntimeCommand`, which the model binds to `POST
//! /runtimes/{agentRuntimeArn}/commands` — a DIFFERENT operation from
//! `InvokeAgentRuntime` (`POST /runtimes/{agentRuntimeArn}/invocations`, whose payload is an
//! opaque blob). The shapes beneath it are the model's own, not semantics invented here:
//!
//! * `InvokeAgentRuntimeCommandRequestBody` declares `command` (`@required`, `@length` 1..65536)
//!   and `timeout`;
//! * `InvokeAgentRuntimeCommandStreamOutput` is a `@streaming` union whose `chunk` member
//!   targets `ResponseChunk`, which declares `contentStart`, `contentDelta` and `contentStop`;
//! * `ContentDeltaEvent` declares `stdout` and `stderr`, and `ContentStopEvent` declares
//!   `exitCode` (`@required`) and `status` (`@required`, the `CommandExecutionStatus` enum
//!   `COMPLETED` | `TIMED_OUT`).
//!
//! Each `#[smithy_macros::smithy(shape = …)]` below names the model shape its struct stands
//! for and the derive checks every field against that shape at compile time, so a member no
//! shape of this model declares does not compile and a member a shape requires cannot be
//! dropped. The AWS documentation of `command` — "the shell command to execute on the agent
//! runtime. This command is executed in the runtime environment and its output is streamed
//! back to the caller" (`smithy_query(query="doc",
//! shape="InvokeAgentRuntimeCommandRequestBody", member="command")`) — is what the two
//! output streams and the exit code are for.
//!
//! # Nothing here, and nothing this surface reaches, starts a process
//!
//! These are type definitions: no field is read and no value is performed in this file. The
//! operation that consumes them ([`crate::ops::invoke_agent_runtime_command`]) performs
//! `command` in ONE place, [`crate::state::run_runtime_command`], which drives the shared
//! in-process POSIX shell `service_common::posix_shell_session`: the line is tokenized and
//! parsed by that crate's POSIX/bash grammar and its commands are performed by that session's
//! own utilities over an in-memory tree. No host process is started (nothing on this path
//! names `std::process::Command` or any other spawn), no host `PATH` is resolved, no host
//! file is opened and no socket is reached; a command naming anything that session provides
//! no program for does not run at all and is reported the way a shell reports that. What one
//! command may spend is bounded by that module's own ceilings — commands performed, output
//! lines and line bytes, files and bytes of the session's tree, memory held, and the time the
//! invocation allows it — and the operation holds a four-slot run permit over every caller of
//! the endpoint.
//!
//! Each structure is declared exactly once across this service's `types/` modules, and
//! `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-bedrockagentcore-amazonbedrockagentcore.json");

/// `InvokeAgentRuntimeCommandRequest`. `agentRuntimeArn` is the URI label, `qualifier` and
/// `accountId` are query parameters, `contentType`, `accept`, `runtimeSessionId` and the
/// tracing members are headers, and `body` is the JSON payload.
#[smithy_macros::smithy(
    shape = "com.amazonaws.bedrockagentcore#InvokeAgentRuntimeCommandRequest"
)]
#[derive(Debug, Clone, Default)]
pub struct InvokeAgentRuntimeCommandInput {
    pub content_type: Option<String>,
    pub accept: Option<String>,
    pub runtime_session_id: Option<String>,
    pub trace_id: Option<String>,
    pub trace_parent: Option<String>,
    pub trace_state: Option<String>,
    pub baggage: Option<String>,
    pub agent_runtime_arn: String,
    pub qualifier: Option<String>,
    pub account_id: Option<String>,
    pub body: InvokeAgentRuntimeCommandRequestBody,
}

/// `InvokeAgentRuntimeCommandRequestBody`: the shell command to perform on the agent
/// runtime, and how long the caller allows it.
///
/// Both members are the model's (`smithy_query(query="shape",
/// shape="InvokeAgentRuntimeCommandRequestBody")`): `command` is `@required` with `@length`
/// 1..65536, and `timeout` is the seconds the caller allows it. Nothing in this file performs
/// either; where `command` is performed, and what that cannot reach, is the module header
/// above.
#[smithy_macros::smithy(
    shape = "com.amazonaws.bedrockagentcore#InvokeAgentRuntimeCommandRequestBody"
)]
#[derive(Debug, Clone, Default)]
pub struct InvokeAgentRuntimeCommandRequestBody {
    /// `command`: "the shell command to execute on the agent runtime". Performed by the one
    /// bounded in-process shell ([`crate::state::run_runtime_command`]) and by nothing else:
    /// it reaches no host process, no host `PATH` and no host file.
    pub command: String,
    /// `timeout`: "the maximum duration in seconds to wait for the command to complete …
    /// Default is 300 seconds. Minimum is 1 second. Maximum is 3600 seconds."
    pub timeout: Option<i32>,
}

/// The `@httpHeader`-bound half of `InvokeAgentRuntimeCommandResponse`; `stream` is the
/// `InvokeAgentRuntimeCommandStreamOutput` event-stream payload and is framed separately.
#[smithy_macros::smithy(
    shape = "com.amazonaws.bedrockagentcore#InvokeAgentRuntimeCommandResponse",
    unsupported = ["stream"]
)]
#[derive(Debug, Clone, Default)]
pub struct InvokeAgentRuntimeCommandHeaders {
    pub runtime_session_id: Option<String>,
    pub trace_id: Option<String>,
    pub trace_parent: Option<String>,
    pub trace_state: Option<String>,
    pub baggage: Option<String>,
    pub content_type: String,
    pub status_code: Option<i32>,
}

/// The `chunk` member of `InvokeAgentRuntimeCommandStreamOutput`: "a structure representing
/// a response chunk that contains exactly one of the possible event types".
#[smithy_macros::smithy(shape = "com.amazonaws.bedrockagentcore#ResponseChunk")]
#[derive(Debug, Clone, Default)]
pub struct ResponseChunk {
    pub content_start: Option<ContentStartEvent>,
    pub content_delta: Option<ContentDeltaEvent>,
    pub content_stop: Option<ContentStopEvent>,
}

/// `ContentStartEvent`: the command began producing output. It carries no member at all —
/// the model declares none — so it is the signal and nothing else.
#[smithy_macros::smithy(shape = "com.amazonaws.bedrockagentcore#ContentStartEvent")]
#[derive(Debug, Clone, Default)]
pub struct ContentStartEvent {}

/// `ContentDeltaEvent`: one increment of what the command wrote, on either of the two
/// streams a shell writes.
///
/// Both members are the model's own (`smithy_query(query="shape",
/// shape="ContentDeltaEvent")`, `stdout` and `stderr`): "an event that contains incremental
/// output from a command execution". What fills them is what the in-process shell session
/// wrote, bounded by that session's output ceilings.
#[smithy_macros::smithy(shape = "com.amazonaws.bedrockagentcore#ContentDeltaEvent")]
#[derive(Debug, Clone, Default)]
pub struct ContentDeltaEvent {
    pub stdout: Option<String>,
    pub stderr: Option<String>,
}

/// `ContentStopEvent`: the command is over, with the status it ended in and the status code
/// it exited with.
///
/// Both members are `@required` in the model (`smithy_query(query="shape",
/// shape="ContentStopEvent")`): `exitCode`, and `status` from the `CommandExecutionStatus`
/// enum (`COMPLETED` | `TIMED_OUT`). The code is the status the shell session ended with, and
/// the status says whether the runtime had to end it for passing the time the invocation
/// allowed it.
#[smithy_macros::smithy(shape = "com.amazonaws.bedrockagentcore#ContentStopEvent")]
#[derive(Debug, Clone, Default)]
pub struct ContentStopEvent {
    pub exit_code: i32,
    pub status: String,
}
