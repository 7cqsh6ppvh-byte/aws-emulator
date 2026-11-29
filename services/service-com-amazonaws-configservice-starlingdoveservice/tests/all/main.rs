// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! Put a new suite at `tests/all/<name>.rs` and nothing else: `automod` declares one
//! `mod <name>;` per file in this directory, so a suite needs no declaration here. A
//! suite left at the top level of `tests/` fails the build.

automod::dir!("tests/all");
