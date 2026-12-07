// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! Every `tests/all/<name>.rs` file is compiled as a suite of this one target; there is
//! nothing to declare, so a new suite is a new file and nothing else.

automod::dir!("tests/all");
