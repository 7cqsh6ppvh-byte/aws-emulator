// SPDX-License-Identifier: CC0-1.0

//! SUPERSEDED — nothing declares this file as a module any more.
//!
//! The reading it stated — a `ContentHandlingStrategy` the enum does not declare names no
//! payload conversion, so the member is read as carrying no value — is now the reading EVERY
//! enumerated member of a request body of this service gets, because the recorded service
//! reads a value outside ANY of its enums as a member stating nothing and not only that one.
//! That reading, and the whole rule behind it, lives in
//! [`crate::service::unlisted_enum_value`].
