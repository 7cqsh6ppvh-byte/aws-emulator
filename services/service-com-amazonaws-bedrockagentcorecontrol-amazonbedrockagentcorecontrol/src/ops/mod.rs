// SPDX-License-Identifier: CC0-1.0

//! Operation handlers for com-amazonaws-bedrockagentcorecontrol-amazonbedrockagentcorecontrol. One file per operation.

/// This service's hand-authored type modules. Declared HERE, ahead of the `include!`
/// below, because the `include!` declares `types` and everything under it: a
/// `macro_rules!` module these shapes rely on is only in textual scope for the modules
/// declared after it. See `ops/types_local/mod.rs` for why the declaration cannot live in
/// the `@generated` `ops/types/mod.rs`.
#[macro_use]
pub mod types_local;

#[allow(ambiguous_glob_reexports, unused_imports)]
pub use types_local::*;

include!(concat!(env!("OUT_DIR"), "/com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol_ops_generated.rs"));
