// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-AUTHORED type modules.
//!
//! WHY THIS MODULE EXISTS. Two of this service's type modules are written by hand
//! rather than rendered from the model snapshot:
//!
//! * `types/cluster_types.rs` — the one `Cluster` type of this crate, declared from
//!   the overlay model beside the snapshot because Amazon Redshift answers with
//!   three members the snapshot does not declare
//!   (`smithy-model/LOCAL-ADDITIONS.md`); and
//! * `types/describe_storage_types.rs` — `DescribeStorage`'s shapes, which the
//!   op-stub generator declined to emit because that operation binds Smithy's
//!   `Unit` input (`src/ops/SKIPPED_STUBS.md`).
//!
//! What cannot live in `types/mod.rs` is their DECLARATION. That file carries
//! `@generated`: a model update rewrites it from the model and lists exactly the
//! modules the generator rendered, so a refresh drops every hand-authored module's
//! `mod` line from it and the crate stops building — which is what the update this
//! module was added for did. The `mod` lines live here instead, in a module the
//! generator does not write, declared from `src/service.rs`: the one file this
//! crate's scaffold emits once and never regenerates.
//!
//! Each module keeps its file where it is (a file at a generated path without the
//! `@generated` marker is hand-written, and an update neither overwrites nor
//! deletes one), so the `#[path]`s below point back into `types/`. Every shape is
//! declared exactly once across these modules and the rendered ones, and both are
//! re-exported here, so one `use crate::service::types_local::*;` in a handler
//! resolves the shapes of its operation that the snapshot's own rendering does not
//! carry.

/// The `Cluster` every provisioned-cluster write and read answers with, declared
/// from the overlay model so the members the snapshot omits reach the wire.
#[path = "../types/cluster_types.rs"]
pub mod cluster_types;

/// `DescribeStorage`'s input and output shapes.
#[path = "../types/describe_storage_types.rs"]
pub mod describe_storage_types;

#[allow(unused_imports)]
pub use cluster_types::*;
#[allow(unused_imports)]
pub use describe_storage_types::*;
