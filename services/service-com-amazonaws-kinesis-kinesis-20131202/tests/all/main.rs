// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! Every `tests/all/<name>.rs` beside this file is a suite and is compiled as one:
//! put a new suite there and there is nothing to declare here.

automod::dir!("tests/all");
