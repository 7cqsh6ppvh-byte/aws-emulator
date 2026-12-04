// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-AUTHORED type modules.
//!
//! WHY THIS MODULE EXISTS. Two of this crate's type modules are written by hand rather than
//! rendered from the model snapshot, because each declares a response member this service
//! answers with and the snapshot does not declare — which the
//! `#[smithy_macros::smithy(shape = ...)]` derive cannot express, since it admits exactly
//! the model's member list:
//!
//! * [`network_record_wire`] — the `Network` a listing reports and the `ListNetworks`
//!   answer around it;
//! * [`create_network_wire`] — the `CreateNetwork` answer.
//!
//! What cannot live in `types/mod.rs` is their DECLARATION. That file carries `@generated`:
//! a model update rewrites it from the model and lists exactly the modules the generator
//! rendered, so a refresh drops a hand-authored module's `mod` line from it and the crate
//! stops building — which is what the update this module was added for did. The `mod` lines
//! live here instead, in a module the generator does not write, declared from
//! `src/service.rs`: the one file this crate's scaffold emits once and never regenerates.
//!
//! Each module keeps its file where it is (a file at a generated path without the
//! `@generated` marker is hand-written, and an update neither overwrites nor deletes one),
//! so the `#[path]` lines below point back into `types/`. Every shape is declared exactly
//! once across these modules and the rendered ones; a handler that answers with one of them
//! names it through `crate::service::types_local`, so the rendered `types/mod.rs` keeps
//! resolving the shapes the snapshot does render.

/// The network record a LISTING reports and the answer that carries it, with the two
/// members the snapshot does not declare and the fixed member set the list form writes.
#[path = "../types/network_record_wire.rs"]
pub mod network_record_wire;

/// `CreateNetwork`'s answer, with the confirmation member the snapshot does not declare.
#[path = "../types/create_network_wire.rs"]
pub mod create_network_wire;

#[allow(unused_imports)]
pub use create_network_wire::*;
#[allow(unused_imports)]
pub use network_record_wire::*;
