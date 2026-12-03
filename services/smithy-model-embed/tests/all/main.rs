// SPDX-License-Identifier: CC0-1.0

//! The crate's single integration-test target, `all`.
//!
//! Every `tests/all/<name>.rs` is a suite of this target: `automod` declares one module per
//! `.rs` file in this directory, so a new suite is a new file and needs no declaration.

automod::dir!("tests/all");


