// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! `automod::dir!` declares one module per `tests/all/<name>.rs` beside this file, so a
//! new suite is a new file there and nothing has to be declared by hand.
automod::dir!("tests/all");
