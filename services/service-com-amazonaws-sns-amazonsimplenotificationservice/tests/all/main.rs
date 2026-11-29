// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! Put a new suite at `tests/all/<name>.rs`: `automod` declares one `mod <name>;` per file
//! under this directory, so a new suite needs nothing declared here.
automod::dir!("tests/all");
