// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `get_account_configuration` operation.
//!
//! Hand-authored: the scaffold op-stub generator declined `GetAccountConfiguration`
//! because its input is `smithy.api#Unit`, a construct it does not emit yet (it was
//! recorded in `src/ops/SKIPPED_STUBS.md`). Everything here follows the pattern of a
//! rendered sibling `_types` module.
//!
//! Declared from `src/ops/get_account_configuration.rs`, NOT from the `mod.rs` beside
//! this file: that registry is rendered from the model and names a module only for an
//! operation the generator emitted, so every model refresh rewrites it without this
//! one and would strand this module. See that handler's module docs.
//!
//! `ExpiryEventsConfiguration` — the one shape this operation's output carries — is
//! already declared by `put_account_configuration_types`, which writes it, and the
//! glob below reaches it through `ops`, so it is NOT redeclared here: each structure
//! is declared exactly once across this service's `types/` modules.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-acm-certificatemanager.json");

/// The operation's input: `smithy.api#Unit`, i.e. no members at all.
///
/// A member-less struct is what the framework expects for a Unit input, and
/// `structure = "…"` (not `shape = "…"`) is how it is declared: the empty-struct path
/// emits the `SCHEMA`, the `GET_ACCOUNT_CONFIGURATION_INPUT_SCHEMA` static and both
/// the serialize and deserialize impls `Operation::Input` requires, without looking
/// the shape up — `smithy.api#Unit` is a prelude shape that no service model
/// declares.
#[smithy_macros::smithy(structure = "smithy.api#Unit")]
#[derive(Debug, Clone, Default)]
pub struct GetAccountConfigurationInput {}

#[smithy_macros::smithy(shape = "com.amazonaws.acm#GetAccountConfigurationResponse")]
#[derive(Debug, Clone, Default)]
pub struct GetAccountConfigurationOutput {
    pub expiry_events: Option<ExpiryEventsConfiguration>,
}
