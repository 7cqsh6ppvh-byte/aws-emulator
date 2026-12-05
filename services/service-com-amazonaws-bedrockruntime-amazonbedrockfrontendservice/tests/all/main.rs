// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate: every `tests/all/<name>.rs` file
//! beside this one is compiled as a suite of it, declared automatically.
//!
//! Put a new suite at `tests/all/<name>.rs` and touch nothing else.

automod::dir!("tests/all");
