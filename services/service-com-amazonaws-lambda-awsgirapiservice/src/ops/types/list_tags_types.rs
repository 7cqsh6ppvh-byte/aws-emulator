// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `list_tags` operation.
//!
//! The `@generated` marker is absent on purpose, and this file is HAND-WRITTEN at a
//! generated path: the published model snapshot beside it is kept EXACTLY as shipped, and
//! the one member whose published constraint is not the one the service enforces —
//! `Resource`, whose `TaggableResource` `@pattern` names no `layer:` alternative where the
//! recorded service admits one — is declared from the small overlay model
//! `smithy-model/local-additions.json` instead (see `smithy-model/LOCAL-ADDITIONS.md`).
//! The overlay restates this structure against the snapshot's own target shapes, so every
//! other constraint of the request — the label's own length, the member being `@required`,
//! the path binding, and the operation's own `@http` route, which the input schema carries
//! so the request path can fill the label — is captured exactly as the snapshot spells it,
//! and only that alternation is the service's.
//!
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-lambda-awsgirapiservice.json");

/// The tag read's input, declared from the overlay model — the `Resource` label's published
/// pattern and the one the service enforces differ (see the module docs).
#[smithy_macros::smithy(
    shape = "com.amazonaws.lambda#ListTagsRequest",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct ListTagsInput {
    pub resource: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.lambda#ListTagsResponse")]
#[derive(Debug, Clone, Default)]
pub struct ListTagsOutput {
    pub tags: Option<std::collections::HashMap<String, String>>,
}

