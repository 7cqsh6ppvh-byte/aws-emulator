// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! Put a new suite at `tests/all/<name>.rs`; `automod` declares one module per file,
//! so nothing is declared here by hand. To group suites, add `tests/all/<group>.rs`
//! holding `automod::dir!("tests/all/<group>");` and put them in `tests/all/<group>/`.
//! A suite left at the top level of `tests/` fails the build.

automod::dir!("tests/all");
