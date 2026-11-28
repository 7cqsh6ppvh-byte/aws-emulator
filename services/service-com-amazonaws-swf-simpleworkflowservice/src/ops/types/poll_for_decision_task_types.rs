// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `poll_for_decision_task` operation.
//!
//! Hand-written at a generated path, and so NOT re-rendered by a model refresh, for one
//! reason: the `DecisionTask` this operation answers with is one Amazon SWF answers
//! NARROWER than the published snapshot declares — the documented empty result of an idle
//! long poll omits the members that identify a task, which the snapshot marks `@required`.
//! The snapshot is kept exactly as shipped (see `smithy-model/LOCAL-ADDITIONS.md`), so
//! that one shape is generated from the small overlay model
//! `smithy-model/local-additions.json` and every other from the snapshot, in two sibling
//! modules.
//!
//! * [`snapshot`] — every shape as the published model declares it.
//! * [`overlay`] — the answer stated with the members AWS may leave out optional.
//!
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

mod overlay;
mod snapshot;

#[allow(unused_imports)]
pub use overlay::*;
#[allow(unused_imports)]
pub use snapshot::*;
