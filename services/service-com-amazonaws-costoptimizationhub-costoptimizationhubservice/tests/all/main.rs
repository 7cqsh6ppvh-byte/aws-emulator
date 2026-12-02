// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! Put a new suite at `tests/all/<name>.rs`; nothing declares it — `automod` emits one
//! `mod <name>;` per `.rs` file in this directory, so module paths, test names and
//! `use crate::<sibling>` imports stay as they were.
//!
//! A suite left at the top level of `tests/` fails the build.

automod::dir!("tests/all");
