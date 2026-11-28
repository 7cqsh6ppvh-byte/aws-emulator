// SPDX-License-Identifier: CC0-1.0

//! The two SERVICE-COMMON error shapes this service answers with that no single
//! operation's own `errors` list names.
//!
//! This service declares four errors for EVERY operation
//! (`smithy_query(query="service_info")`: `common_errors`
//! `AccessDeniedException`, `InternalException`, `InvalidInputException`,
//! `ThrottlingException`). The op-stub generator renders a shape only where an
//! operation's own closure reaches it, so of the four only `InternalException`
//! lands in a rendered module (`PutEvents` lists it itself). The other two are
//! declared here, generated from the SAME upstream model as every other shape of
//! this crate, so their member names, shape ids, error classes and HTTP statuses
//! are the model's and nothing about the wire is hand-written.
//!
//! WHY NOT BESIDE THE RENDERED SHAPES. `types/shared_types.rs` and `types/mod.rs`
//! both carry `@generated`: a model update rewrites them from the model, so a
//! declaration added to either is dropped by the next refresh and the crate stops
//! building. This file sits at a generated path WITHOUT that marker, which the
//! update neither overwrites nor deletes, and its `mod` line lives in
//! [`crate::service::types_local`], a module the generator does not write.
//!
//! Each shape is still declared exactly once across this crate, so a handler that
//! has both `use super::types::*;` and `use crate::service::types_local::*;` in
//! scope resolves every shape of its operation.
#![allow(unused_imports)]

use crate::ops::types::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-eventbridgev2-awseventsv2.json");

/// `AccessDeniedException` — "The caller does not have the permissions required to
/// perform the operation. This error is also returned when the operation cannot use
/// the AWS KMS key for the event bus." (`@error client`, `@httpError 403`).
///
/// The model declares `Message` alone, and leaves it optional.
#[smithy_macros::smithy(shape = "com.amazonaws.eventbridgev2#AccessDeniedException")]
#[derive(Debug, Clone, Default)]
pub struct AccessDeniedException {
    pub message: Option<String>,
}

/// `InvalidInputException` — "A request parameter is missing or not valid."
/// (`@error client`, `@httpError 400`).
///
/// The model declares `Message` alone, and leaves it optional.
#[smithy_macros::smithy(shape = "com.amazonaws.eventbridgev2#InvalidInputException")]
#[derive(Debug, Clone, Default)]
pub struct InvalidInputException {
    pub message: Option<String>,
}
