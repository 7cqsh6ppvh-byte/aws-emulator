// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-AUTHORED type modules.
//!
//! WHY THIS MODULE EXISTS. What cannot live in `src/ops/types/mod.rs` is the
//! DECLARATION of a type module written by hand: that file carries `@generated`, so a
//! model refresh rewrites it from the model and lists exactly the modules the generator
//! rendered — dropping a hand-authored module's `mod` line and stopping the crate
//! building. The `mod` lines live here instead, in a module the generator does not
//! write, declared from `src/ops/mod.rs`: one of the files this crate's scaffold emits
//! once and never regenerates.
//!
//! The declaration is in `ops/mod.rs` rather than `src/service.rs` because
//! [`date_time_wire`] is a `macro_rules!` module: its macros reach the rendered
//! `types/<operation>_types.rs` modules that call them only through TEXTUAL macro scope,
//! so the `#[macro_use]` declaration has to come ahead of the `include!` that declares
//! `types`, and `src/lib.rs` declares `ops` before `service`.
//!
//! Each module keeps the file it already had beside the rendered modules whose shapes it
//! completes (`#[path]` below), so the hand-written code itself is untouched by this
//! declaration moving; what moved is only the `mod` line the generator kept overwriting.
//! Every shape is declared exactly once across these modules and the rendered ones.

/// The schema and codec macros a structure needs when a member of it carries
/// `@timestampFormat("date-time")`, which the vendored codegen's derive drops. Pulled in
/// with `#[macro_use]` so the macros are in textual scope for every module declared after
/// this one — the rendered `types/` modules included.
#[macro_use]
#[path = "../types/date_time_wire.rs"]
pub mod date_time_wire;

/// The shapes the harness operations reach. The scaffold's op-stub generator declined
/// them (`src/ops/SKIPPED_STUBS.md`), so they are written out here.
#[path = "../types/harness_types.rs"]
pub mod harness_types;

#[allow(unused_imports)]
pub use harness_types::*;
