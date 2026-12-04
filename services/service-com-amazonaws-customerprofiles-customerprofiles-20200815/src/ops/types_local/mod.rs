// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-AUTHORED type modules.
//!
//! WHY THIS MODULE EXISTS. Two of this service's type modules are written by hand:
//!
//! * `types/reported_configuration.rs`, the response field types that report a calculated
//!   attribute definition's configuration structures as present-but-unconfigured. They are
//!   wrappers around the model's own shapes rather than shapes the model declares, so the
//!   op-stub generator never renders them.
//! * `types/domain_stats_types.rs`, the `DomainStats` structure, which is generated from
//!   the local overlay model `smithy-model/local-additions.json` rather than from the
//!   published snapshot, so the op-stub generator does not render it either.
//!
//! What cannot live in `types/mod.rs` is their DECLARATION. That file carries
//! `@generated`: a model update rewrites it from the model and lists exactly the modules
//! the generator rendered, so a refresh drops every hand-authored module from it and the
//! crate stops building — which is what the update this module was added for did. The
//! `mod` line lives here instead, in a module the generator does not write, declared from
//! `src/service.rs`: the one file this crate's scaffold emits once and never regenerates.
//!
//! The module keeps its file where it is (a file at a generated path without the
//! `@generated` marker is hand-written, and an update neither overwrites nor deletes one),
//! so the `#[path]` below points back into `types/`. It is re-exported here, so one
//! `use crate::service::types_local::*;` resolves what the model's own rendering does not
//! carry, and it is a module DIRECTORY so the `src/ops/*.rs` scan in `build.rs` never
//! mistakes it for an operation.

/// The configuration structures a calculated-attribute definition response carries even
/// when the definition configured none of them.
#[path = "../types/reported_configuration.rs"]
pub mod reported_configuration;

#[allow(unused_imports)]
pub use reported_configuration::*;

/// The usage statistics a domain reports, declared from the local overlay model.
#[path = "../types/domain_stats_types.rs"]
pub mod domain_stats_types;

#[allow(unused_imports)]
pub use domain_stats_types::*;
