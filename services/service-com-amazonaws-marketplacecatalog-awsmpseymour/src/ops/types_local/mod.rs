// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-AUTHORED type module.
//!
//! WHY THIS MODULE EXISTS. `types/boundary_judged_shapes.rs` is written by hand rather
//! than rendered from the model snapshot: it declares the two shapes whose members this
//! service judges in a HANDLER — `Entity` and `Sort` — so that a value outside the rule
//! the service publishes for one of them carries the modelled `ValidationException` and
//! its 422 instead of a pre-dispatch refusal's 400. That module states which members and
//! why.
//!
//! What cannot live in `types/mod.rs` is its DECLARATION. That file carries
//! `@generated`: a model update rewrites it from the model and lists exactly the modules
//! the generator rendered, so a refresh drops a hand-authored module's `mod` line from it
//! and the crate stops building. The `mod` line lives here instead, in a module the
//! generator does not write, declared from `src/service.rs`: the one file this crate's
//! scaffold emits once and never regenerates.
//!
//! The module keeps its file where it is (a file at a generated path without the
//! `@generated` marker is hand-written, and an update neither overwrites nor deletes
//! one), so the `#[path]` below points back into `types/`. Every shape is declared
//! exactly once across this module and the rendered ones, and the generated
//! `shared_types.rs` re-exports both types, so `use super::types::*` in a handler
//! resolves them exactly as it resolves a rendered shape.

/// The `Entity` and `Sort` of this crate, declared with the members their handlers judge
/// off the boundary walk.
#[path = "../types/boundary_judged_shapes.rs"]
pub mod boundary_judged_shapes;

#[allow(unused_imports)]
pub use boundary_judged_shapes::*;
