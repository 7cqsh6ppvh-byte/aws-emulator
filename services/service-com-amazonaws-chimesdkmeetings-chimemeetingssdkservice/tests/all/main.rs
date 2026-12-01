// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate: one binary rooted here, whose suites are
//! every `tests/all/<name>.rs` beside this file.
//!
//! A new suite is added by creating that file — `automod` declares one `mod <name>;` per
//! file, so nothing here lists them.

automod::dir!("tests/all");
