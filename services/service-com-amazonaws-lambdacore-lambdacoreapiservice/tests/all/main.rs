// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! Put a new suite at `tests/all/<name>.rs` and nothing else: the line below declares one
//! module per file there, so a suite is picked up by being in that directory.
automod::dir!("tests/all");
