// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-AUTHORED type modules.
//!
//! WHY THIS MODULE EXISTS. One of this service's type modules is written by hand
//! rather than rendered from the model snapshot:
//!
//! * `types/workspace_properties_types.rs` — the one `WorkspaceProperties` type of
//!   this crate, declared from the overlay model beside the snapshot because AWS
//!   answers with a member the snapshot does not declare
//!   (`smithy-model/LOCAL-ADDITIONS.md`).
//!
//! What cannot live in `types/mod.rs` is its DECLARATION. That file carries
//! `@generated`: a model update rewrites it from the model and lists exactly the
//! modules the generator rendered, so a refresh drops every hand-authored module's
//! `mod` line from it and the crate stops building — which is what the update this
//! module was added for did. The `mod` line lives here instead, in a module the
//! generator does not write, declared from `src/service.rs`: the one file this
//! crate's scaffold emits once and never regenerates.
//!
//! The module keeps its file where it is (a file at a generated path without the
//! `@generated` marker is hand-written, and an update neither overwrites nor
//! deletes one), so the `#[path]` below points back into `types/`. Every shape is
//! declared exactly once across this module and the rendered ones, and it is
//! re-exported here, so one `use crate::service::types_local::*;` in a handler
//! resolves the shapes of its operation that the snapshot's own rendering does not
//! carry.

/// The `WorkspaceProperties` every WorkSpace write and read answers with, declared
/// from the overlay model so the member the snapshot omits reaches the wire.
#[path = "../types/workspace_properties_types.rs"]
pub mod workspace_properties_types;

#[allow(unused_imports)]
pub use workspace_properties_types::*;
