// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! Put a new suite at `tests/all/<name>.rs`; `automod` declares one `mod <name>;` per file
//! here, so there is nothing to add to this file.

automod::dir!("tests/all");
