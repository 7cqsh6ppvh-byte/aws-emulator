// SPDX-License-Identifier: CC0-1.0

//! The single integration-test target for this crate.
//!
//! Put a new suite at `tests/all/<name>.rs` and it is compiled as a module of this target
//! with nothing to declare; to group suites, add `tests/all/<group>.rs` holding exactly
//! `automod::dir!("tests/all/<group>");` and put them under `tests/all/<group>/`. A suite
//! left at the top level of `tests/` fails the build.
automod::dir!("tests/all");
