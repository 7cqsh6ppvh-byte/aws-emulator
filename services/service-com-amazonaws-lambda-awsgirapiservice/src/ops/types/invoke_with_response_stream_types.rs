// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `invoke_with_response_stream` operation.
//!
//! Hand-authored, because the scaffold op-stub generator declined this operation (its
//! output binds a `@streaming` union; see `src/ops/SKIPPED_STUBS.md`) and so emitted no
//! types module for it. Every shape is still declared against the Smithy model through
//! `#[smithy_macros::smithy(shape = ...)]`, which is what bakes each member's wire name,
//! HTTP binding and constraint traits onto its schema — so the bindings this operation
//! reads a request through are the model's, not this file's.
//!
//! The generator emits no DECLARATION of this module either: `types/mod.rs` names only the
//! modules the generator itself renders, and every model update rewrites that file. So this
//! module is declared from `src/ops/invoke_with_response_stream.rs` — the operation's own
//! file, which no model update touches — and that module re-exports these shapes. It also
//! declares the service's `smithy!` macro, which `#[smithy_macros::smithy]` expands into and
//! which is in scope here because a `macro_rules!` declaration reaches the modules declared
//! after it; declaring it a second time in this file would leave the name ambiguous
//! (`E0659`).
//!
//! The one shape whose published value set is not the one the service admits — the input's
//! `InvocationType`, whose `ResponseStreamingInvocationType` the snapshot declares with two
//! types where the service admits a third — is declared from the small overlay model
//! `smithy-model/local-additions.json` instead of from the snapshot (see
//! `smithy-model/LOCAL-ADDITIONS.md`). The overlay restates this operation's input against
//! the snapshot's own target shapes, so every other part of it — the member names, the HTTP
//! bindings, the bounds and patterns, the payload's sensitivity — is captured exactly as the
//! snapshot spells it, and only the invocation-type set is the service's. The route the
//! overlay's own operation declaration states is what the input's `@httpLabel` is bound
//! from, so the overlay restates that declaration too.
#![allow(unused_imports)]


/// The operation's input, declared from the overlay model — the shape whose invocation-type
/// member targets the enum the snapshot declares short (see the module docs).
#[smithy_macros::smithy(
    shape = "com.amazonaws.lambda#InvokeWithResponseStreamRequest",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct InvokeWithResponseStreamInput {
    pub function_name: String,
    pub invocation_type: Option<String>,
    pub log_type: Option<String>,
    pub client_context: Option<String>,
    pub qualifier: Option<String>,
    pub payload: Option<Vec<u8>>,
    pub tenant_id: Option<String>,
}

/// The operation's output, minus its `EventStream`.
///
/// `EventStream` targets the `@streaming` union `InvokeWithResponseStreamResponseEvent`,
/// which is not a value this struct can hold: it is the response's event-stream FRAMING,
/// written frame by frame. Everything else is an `@httpResponseCode` or `@httpHeader`
/// member.
#[smithy_macros::smithy(
    shape = "com.amazonaws.lambda#InvokeWithResponseStreamResponse",
    unsupported = ["EventStream"]
)]
#[derive(Debug, Clone, Default)]
pub struct InvokeWithResponseStreamOutput {
    pub status_code: i32,
    pub executed_version: Option<String>,
    pub response_stream_content_type: Option<String>,
}

/// One `PayloadChunk` event: "A chunk of the streamed response payload", whose `Payload`
/// is "Data returned by your Lambda function".
#[smithy_macros::smithy(shape = "com.amazonaws.lambda#InvokeResponseStreamUpdate")]
#[derive(Debug, Clone, Default)]
pub struct InvokeResponseStreamUpdate {
    pub payload: Option<Vec<u8>>,
}

/// The terminating `InvokeComplete` event: "An object that's returned when the stream has
/// ended and all the payload chunks have been returned."
#[smithy_macros::smithy(shape = "com.amazonaws.lambda#InvokeWithResponseStreamCompleteEvent")]
#[derive(Debug, Clone, Default)]
pub struct InvokeWithResponseStreamCompleteEvent {
    pub error_code: Option<String>,
    pub error_details: Option<String>,
    pub log_result: Option<String>,
}

/// The values the overlay's `ResponseStreamingInvocationType` enum declares, in the form
/// every generated enum value list takes — the invocation types a request to this route is
/// admitted with.
///
/// Written out here because the shape is declared in the overlay rather than in the
/// snapshot, whose own catalogue is short of the type the service admits beyond it;
/// `tests/all/response_stream_invocation_types.rs` checks this list against the overlay file
/// itself.
pub const ADMITTED_RESPONSE_STREAMING_INVOCATION_TYPES: &[&str] =
    &["DryRun", "Event", "RequestResponse"];
