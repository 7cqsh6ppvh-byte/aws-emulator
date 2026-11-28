// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-AUTHORED type module.
//!
//! WHY THIS MODULE EXISTS. This service lists four errors as common to every
//! operation, but the scaffold op-stub generator renders a shape only where some
//! operation's own `errors` list reaches it, so two of the four
//! (`AccessDeniedException` and `InvalidInputException`) are rendered nowhere even
//! though handlers, the state helpers and the input-validation front door all
//! answer with them. They are declared from the model in
//! `src/ops/types/common_error_wire.rs`.
//!
//! What cannot live in `types/mod.rs` is their DECLARATION. That file carries
//! `@generated`: a model update rewrites it from the model and lists exactly the
//! modules the generator rendered, so a refresh drops every hand-authored module
//! from it and the crate stops building. The `mod` line lives here instead, in a
//! module the generator does not write, declared from `src/service.rs` — the one
//! file this crate's scaffold emits once and never regenerates.
//!
//! The module keeps its file beside the rendered ones (a file at a generated path
//! without the `@generated` marker is hand-written, and the update neither
//! overwrites nor deletes one), so the `#[path]` below points back into `types/`.
//! Every shape is declared exactly once across this module and the rendered ones,
//! and everything is re-exported here, so `use crate::service::types_local::*;`
//! beside `use super::types::*;` resolves every shape of an operation.

#[path = "../types/common_error_wire.rs"]
pub mod common_error_wire;

#[allow(unused_imports)]
pub use common_error_wire::*;
