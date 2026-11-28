// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `configure_logs` operation.
//!
//! Hand-written at a generated path, and so NOT re-rendered by a model refresh, for one
//! reason: AWS answers this operation with the same packaging-group projection a describe
//! answers with, `approximateAssetCount` included, while the upstream model declares that
//! member on `DescribePackagingGroupResponse` only. The upstream model is kept EXACTLY as
//! the update wrote it (see `smithy-model/LOCAL-ADDITIONS.md`), so this one output shape
//! is generated from the small overlay model `smithy-model/local-additions.json`, which
//! restates it against the upstream member targets and adds the one member the upstream
//! shape lacks. The input is still declared from the upstream model.
//!
//! Nothing about the wire is hand-written: both shapes are declared by
//! `#[smithy_macros::smithy]` from a model file, so the member names, the shape ids and
//! the constraints all come from those files.
//!
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-mediapackagevod-mediapackagevod.json");

#[smithy_macros::smithy(shape = "com.amazonaws.mediapackagevod#ConfigureLogsRequest")]
#[derive(Debug, Clone, Default)]
pub struct ConfigureLogsInput {
    pub egress_access_logs: Option<EgressAccessLogs>,
    pub id: String,
}

#[smithy_macros::smithy(
    shape = "com.amazonaws.mediapackagevod#ConfigureLogsResponse",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct ConfigureLogsOutput {
    /// The member the upstream model declares on the describe projection only. Counted
    /// from the assets stored in the group on every read
    /// ([`crate::state::ComAmazonawsMediapackagevodMediapackagevodState::asset_count`]),
    /// never stored, so configuring logs cannot change it.
    pub approximate_asset_count: Option<i32>,
    pub arn: Option<String>,
    pub authorization: Option<Authorization>,
    pub created_at: Option<String>,
    pub domain_name: Option<String>,
    pub egress_access_logs: Option<EgressAccessLogs>,
    pub id: Option<String>,
    pub tags: Option<std::collections::HashMap<String, String>>,
}
