// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-WRITTEN type module.
//!
//! WHY THIS MODULE EXISTS. `types/procurement_portal_value_set.rs` declares the one
//! request that names a procurement portal from the overlay model beside the snapshot,
//! so its portal member admits every portal this service serves (the module's own docs
//! say why). What cannot live in `types/mod.rs` is its DECLARATION: that file carries
//! `@generated`, so a model update rewrites it listing exactly the modules the generator
//! rendered and drops every hand-written module's `mod` line from it. The `mod` line
//! lives here instead, in a module the generator does not write, declared from
//! `src/service.rs` — one of the files this crate's scaffold emits once and never
//! regenerates.
//!
//! The module keeps its file where it is (a file at a generated path without the
//! `@generated` marker is hand-written, and an update neither overwrites nor deletes
//! one), so the `#[path]` below points back into `types/`. It is re-exported here, so a
//! handler reaches it as `crate::service::types_local::<name>`.

/// The create request as the request boundary reads it.
#[path = "../types/procurement_portal_value_set.rs"]
pub mod procurement_portal_value_set;

#[allow(unused_imports)]
pub use procurement_portal_value_set::*;
