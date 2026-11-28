// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! `automod::dir!` declares one module per `tests/all/<name>.rs`, so a new suite is a
//! new file there and nothing else: no declaration to keep sorted, and no suite that
//! compiles nowhere.
//!
//! `all/type_parameter_fixtures.rs` is picked up the same way but carries no case of its
//! own: it is the one place the suites beside it take a parameter map completed for the
//! configuration type it deploys from.

automod::dir!("tests/all");
