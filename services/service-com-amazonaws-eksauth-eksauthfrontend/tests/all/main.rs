// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate: one cargo target, `all`, rooted here,
//! whose suites are every `tests/all/<name>.rs`.
//!
//! Put a new suite at `tests/all/<name>.rs` and there is nothing to declare — the macro
//! below declares one module per suite file.

automod::dir!("tests/all");
