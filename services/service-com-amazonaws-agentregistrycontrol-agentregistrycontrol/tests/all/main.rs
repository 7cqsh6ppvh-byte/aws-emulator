// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! Put a new suite at `tests/all/<name>.rs`: `automod` declares one module per file in
//! this directory, so a new suite is a new file and nothing lists it.
automod::dir!("tests/all");
