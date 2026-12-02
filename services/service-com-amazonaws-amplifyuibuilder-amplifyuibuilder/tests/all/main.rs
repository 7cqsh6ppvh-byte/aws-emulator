// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate.
//!
//! Every `tests/all/<name>.rs` is compiled as a suite of this one target, declared by
//! the `automod::dir!` below — a new suite is a new file there and nothing lists it.
//!
//! A suite left at the top level of `tests/` fails the build: cargo would build it as a
//! second test binary, statically linking this crate and its whole dependency closure.

automod::dir!("tests/all");
