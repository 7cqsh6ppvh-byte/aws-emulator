// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-WRITTEN type module.
//!
//! WHY THIS MODULE EXISTS. `types/policy_write_boundary.rs` declares the two
//! policy-writing requests with one member's modelled bound withheld from the
//! request-boundary constraint walk (the module's own docs say why). What cannot
//! live in `types/mod.rs` is its DECLARATION: that file carries `@generated`, so a
//! model update rewrites it listing exactly the modules the generator rendered and
//! drops every hand-written module's `mod` line from it. The `mod` line lives here
//! instead, in a module the generator does not write, declared from `src/service.rs`
//! — one of the files this crate's scaffold emits once and never regenerates.
//!
//! The module keeps its file where it is (a file at a generated path without the
//! `@generated` marker is hand-written, and an update neither overwrites nor deletes
//! one), so the `#[path]` below points back into `types/`. It is re-exported here, so
//! `use crate::service::types_local::*;` in a handler resolves what the model's own
//! rendering does not carry.

/// The create and update requests as the request boundary reads them.
#[path = "../types/policy_write_boundary.rs"]
pub mod policy_write_boundary;

#[allow(unused_imports)]
pub use policy_write_boundary::*;
