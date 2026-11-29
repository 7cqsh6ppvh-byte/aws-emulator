// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-AUTHORED type module.
//!
//! WHY THIS MODULE EXISTS. The members a SageMaker READ answers with that the on-disk
//! model does not declare cannot be rendered by the scaffold generator at all — a Rust
//! field with no member behind it is a compile error for
//! `#[smithy_macros::smithy(shape = ...)]` — so they are written by hand, in
//! `src/ops/types/recorded_read_members.rs`.
//!
//! What cannot live in `types/mod.rs` is their DECLARATION. That file carries
//! `@generated`: a model update rewrites it from the model and lists exactly the modules
//! the generator rendered, so a refresh drops every hand-authored module from it and the
//! crate stops building. The `mod` line lives here instead, in a module the generator does
//! not write, declared from `src/state.rs` — a module root this crate's scaffold emits once
//! and never regenerates, and the one every other hand-authored module of this crate is
//! declared from.
//!
//! The module keeps its file beside the rendered ones (a file at a generated path without
//! the `@generated` marker is hand-written, and the update neither overwrites nor deletes
//! one), so the `#[path]` below points back into `types/`. Every shape is declared exactly
//! once across this module and the rendered ones, and everything is re-exported here, so
//! `use crate::state::types_local::*;` beside `use super::types::*;` resolves every shape
//! of an operation.

#[path = "../types/recorded_read_members.rs"]
pub mod recorded_read_members;

#[allow(unused_imports)]
pub use recorded_read_members::*;
