// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `describe_instance_patch_states` operation.
//!
//! The `@generated` marker is absent on purpose, and this file is HAND-WRITTEN at a
//! generated path: the published model snapshot beside it is kept EXACTLY as shipped, and
//! the page size this read's `MaxResults` targets — `PatchComplianceMaxResults`, whose band
//! the service enforces is not the published one — is declared from the small overlay model
//! `smithy-model/local-additions.json` instead (see `smithy-model/LOCAL-ADDITIONS.md`). The
//! overlay restates this operation's INPUT against the snapshot's own target shapes, so
//! every other part of it — the member names, the node id list and its bound, the
//! continuation token — is captured exactly as the snapshot spells it, and only that band is
//! the service's. Nothing about the wire is hand-written: the member names, the shape ids
//! and the constraints all come from a model file.
//!
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-ssm-amazonssm.json");

/// The patch-state read's input, declared from the overlay model — the shape whose
/// `MaxResults` reaches the page size the snapshot declares in a band the service does not
/// enforce (see the module docs).
#[smithy_macros::smithy(
    shape = "com.amazonaws.ssm#DescribeInstancePatchStatesRequest",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct DescribeInstancePatchStatesInput {
    pub instance_ids: Vec<String>,
    pub next_token: Option<String>,
    pub max_results: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.ssm#DescribeInstancePatchStatesResult")]
#[derive(Debug, Clone, Default)]
pub struct DescribeInstancePatchStatesOutput {
    pub instance_patch_states: Option<Vec<InstancePatchState>>,
    pub next_token: Option<String>,
}
