// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `list_commands` operation.
//!
//! The `@generated` marker is absent on purpose, and this file is HAND-WRITTEN at a
//! generated path: the published model snapshot beside it is kept EXACTLY as shipped, and
//! the two shapes of this operation's `Filters` whose published form is not the one the
//! service enforces — `CommandFilterKey`, whose value set the service accepts two more
//! values in, and `CommandFilterList`, whose length the service admits one entry per key
//! — are declared from the small overlay model `smithy-model/local-additions.json`
//! instead (see `smithy-model/LOCAL-ADDITIONS.md`). The overlay restates this operation's
//! INPUT against the snapshot's own target shapes, so every other part of it — the member
//! names, the id bounds, the page-size range — is captured exactly as the snapshot spells
//! it, and only those two are the service's. Nothing about the wire is hand-written: the
//! member names, the shape ids and the constraints all come from a model file.
//!
//! The sibling invocation listing declares its own input from the SAME overlay
//! (`list_command_invocations_types.rs`), so the two reads can never admit two different
//! filter sets.
//!
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-ssm-amazonssm.json");

/// The history read's input, declared from the overlay model — the shape whose `Filters`
/// member reaches the two shapes the snapshot declares narrower than the service enforces
/// (see the module docs).
#[smithy_macros::smithy(
    shape = "com.amazonaws.ssm#ListCommandsRequest",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct ListCommandsInput {
    pub command_id: Option<String>,
    pub instance_id: Option<String>,
    pub max_results: Option<i32>,
    pub next_token: Option<String>,
    pub filters: Option<Vec<CommandFilter>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ssm#ListCommandsResult")]
#[derive(Debug, Clone, Default)]
pub struct ListCommandsOutput {
    pub commands: Option<Vec<Command>>,
    pub next_token: Option<String>,
}

