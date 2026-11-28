// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! Put a new suite at `tests/all/<name>.rs`: it is compiled as a module of this target
//! automatically, with nothing to declare here.

automod::dir!("tests/all");
