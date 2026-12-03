// SPDX-License-Identifier: CC0-1.0

//! `StartContentUploadInput`: the input `StartContentUpload` is validated against.
//!
//! This is the ONE `StartContentUploadInput` type of this crate, so what it declares is
//! what the operation accepts and what a refusal of its `contentType` quotes back.
//!
//! It is declared here rather than beside the operation's output because the media types
//! AWS admits for `contentType` are WIDER than the published model snapshot's pattern, and
//! that snapshot is kept as shipped (see `smithy-model/LOCAL-ADDITIONS.md`): the live
//! service accepts `application/json+guide` as well, as the first alternative of the
//! pattern it quotes back when it refuses a media type outside the set. The pattern is
//! what both halves of that behaviour come from — which media types are accepted, and the
//! expression the modelled `ValidationException` quotes — so it is declared once, in the
//! small overlay `smithy-model/local-additions.json`, and the input schema is generated
//! from there exactly as every other modelled shape is.
//!
//! WHERE THIS MODULE IS DECLARED: `src/ops/types_local/mod.rs`, reached as
//! [`crate::service::types_local`], for the reason that module states: `types/mod.rs`
//! carries `@generated`, so a model update rewrites it and would drop a hand-authored
//! module's `mod` line.
#![allow(unused_imports)]

// The shapes this one's members target are declared in the overlay beside it; everything
// else this module names is the modelled type every other shape of this crate uses.
// Reached by its absolute path rather than through `super`, because this module is
// declared from `crate::service::types_local`.
use crate::ops::types::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

#[smithy_macros::smithy(shape = "com.amazonaws.qconnect#StartContentUploadRequest")]
#[derive(Debug, Clone, Default)]
pub struct StartContentUploadInput {
    pub knowledge_base_id: String,
    pub content_type: String,
    pub presigned_url_time_to_live: Option<i32>,
}
