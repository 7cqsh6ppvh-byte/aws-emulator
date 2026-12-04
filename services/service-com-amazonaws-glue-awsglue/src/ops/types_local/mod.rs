// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-AUTHORED type module.
//!
//! WHY THIS MODULE EXISTS. `types/recorded_catalog_shapes.rs` is written by hand rather than
//! rendered from the model snapshot: each shape it declares carries a member AWS answers with
//! that the snapshot does not declare, so it is generated from the overlay model beside the
//! snapshot instead (`smithy-model/local-additions.json`).
//!
//! What cannot live in `types/mod.rs` is its DECLARATION. That file carries `@generated`: a
//! model update rewrites it from the model and lists exactly the modules the generator
//! rendered, so a refresh drops every hand-authored module's `mod` line from it and the crate
//! stops building. The `mod` line lives here instead, in a module the generator does not
//! write, declared from `src/service.rs`: the one file this crate's scaffold emits once and
//! never regenerates.
//!
//! The module keeps its file where it is (a file at a generated path without the `@generated`
//! marker is hand-written, and an update neither overwrites nor deletes one), so the `#[path]`
//! below points back into `types/`. Every shape is declared exactly once across this module
//! and the rendered ones, and the generated `shared_types.rs` re-exports each type, so
//! `use super::types::*` in a handler resolves it exactly as it resolves a rendered shape.

/// The shapes whose member list the overlay model restates and extends: the Data Catalog's
/// table, database and catalog, a blueprint registration, a job run, a session, and the two
/// nested structures the catalog writes its type discriminator onto.
#[path = "../types/recorded_catalog_shapes.rs"]
pub mod recorded_catalog_shapes;

#[allow(unused_imports)]
pub use recorded_catalog_shapes::*;
