// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-AUTHORED type module.
//!
//! WHY THIS MODULE EXISTS. One of this service's type modules is written by hand rather
//! than rendered from the model snapshot: `types/budget_record_types.rs`, which declares
//! the `Budget`, `Notification` and `Subscriber` every operation of this crate reads and
//! reports a budget through, from the overlay model beside the snapshot — because AWS
//! answers with three members the snapshot does not declare
//! (`smithy-model/LOCAL-ADDITIONS.md`).
//!
//! What cannot live in `types/mod.rs` is its DECLARATION. That file carries `@generated`:
//! a model update rewrites it from the model and lists exactly the modules the generator
//! rendered, so a refresh drops a hand-authored module's `mod` line from it and the crate
//! stops building — which is what the update this module was added for did. The `mod` line
//! lives here instead, in a module the generator does not write, declared from
//! `src/service.rs`: the one file this crate's scaffold emits once and never regenerates.
//!
//! The module keeps its file where it is (a file at a generated path without the
//! `@generated` marker is hand-written, and an update neither overwrites nor deletes one),
//! so the `#[path]` below points back into `types/`. Every shape is declared exactly once
//! across this module and the rendered ones, and it is re-exported here, so
//! `use crate::service::types_local::*;` resolves what the snapshot's own rendering does
//! not carry.

/// The `Budget`, `Notification` and `Subscriber` every write and read of this service
/// answers with, declared from the overlay model so the members the snapshot omits reach
/// the wire.
#[path = "../types/budget_record_types.rs"]
pub mod budget_record_types;

#[allow(unused_imports)]
pub use budget_record_types::*;
