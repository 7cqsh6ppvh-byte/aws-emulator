// SPDX-License-Identifier: CC0-1.0

//! WHERE a failure of this service names its error SHAPE: the `x-amzn-errortype`
//! response header, and nowhere else.
//!
//! The rule is `restJson1`'s rather than this service's own. That protocol conveys a
//! failure's error shape in the `x-amzn-errortype` header, so the BODY of a failure
//! carries the error shape's own modelled members and nothing else — and none of this
//! model's error shapes declares a discriminator member: `ResourceNotFoundException` has
//! `message`, `resourceId` and `resourceType`, `ConflictException` and
//! `ValidationException` have `message` (`smithy_query(query="shape",
//! shape="ResourceNotFoundException,ConflictException,ValidationException")`). A `__type`
//! member belongs to the AWS JSON protocol family, which conveys the shape in the body
//! because it has no such header; a client generated from a `restJson1` model resolves
//! the shape from the header and cannot read an unmodelled member out of the body at all.
//!
//! The framework's shared `restJson1` renderer writes that discriminator into every JSON
//! error body it renders (`vendor/smithy-schema-server/src/rest_json.rs`), and `vendor/`
//! is read-only, so the correction lives at the seams this service owns over the answers
//! it writes. The rule, the rewriting and both wrappers are
//! [`service_common::rest_json_error_body`]'s and
//! [`service_common::error_type_locator`]'s — the one place in the tree that owns where a
//! rendered JSON failure names its error shape. This module only names them for this
//! crate; `service.rs` mounts them at the two layers every failure of this service is
//! rendered by:
//!
//! * the PROTOCOL the modelled sequence runs through, for the failure an operation
//!   answers (`Service::override_protocol`), and
//! * the generated DEFINITION's own renderers, for a failure no operation produced — a
//!   pre-dispatch refusal, a routing failure, a transport failure detected up front
//!   (`Service::definition`).
//!
//! Nothing else about a failure changes: its status, its message, every other member and
//! the `x-amzn-errortype` header stay with the renderer that wrote them, and a SUCCESS is
//! returned byte for byte.

/// This service's `restJson1` codec: the model's own protocol, with the body of a failure
/// an operation answers carrying the error shape's modelled members and nothing else.
pub type ServedErrorBodyRestJson = ::service_common::rest_json_error_body::ServedErrorBodyRestJson;

/// The generated definition with the same correction over the failures IT renders.
pub type ServedErrorBodyDefinition<D> =
    ::service_common::error_type_locator::ServedErrorBodyDefinition<D>;
