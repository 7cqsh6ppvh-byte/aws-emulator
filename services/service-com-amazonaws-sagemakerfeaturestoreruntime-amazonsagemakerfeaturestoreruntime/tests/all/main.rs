// SPDX-License-Identifier: CC0-1.0

//! Single integration-test target for this crate: one suite per `tests/all/<name>.rs`,
//! declared by `automod`, so a new suite needs no declaration anywhere.

automod::dir!("tests/all");
