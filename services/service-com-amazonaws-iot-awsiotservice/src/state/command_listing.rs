// SPDX-License-Identifier: CC0-1.0

//! How a paginated reader of the COMMANDS plane refuses a continuation token it never
//! issued.
//!
//! `ListCommands` and `ListCommandExecutions` are the paginated readers of that plane —
//! each `@paginated` with `nextToken` as both its input and its output token
//! (`smithy_query(query="operation",operation="ListCommands,ListCommandExecutions")`) —
//! and both model `ValidationException` ("The request is not valid", HTTP 400). A
//! `nextToken` neither of them issued, whether a caller fabricated it or it was issued for
//! a listing with other filters, is refused with ONE sentence for the whole plane, so two
//! readers of the same tokens cannot refuse the same value differently.

/// The sentence a reader of this plane refuses a `nextToken` it did not issue with.
///
/// Entirely FIXED text, with no variable part at all: a continuation token is opaque to the
/// caller, so neither the token nor the listing it failed to belong to is anything the
/// caller could act on, and nothing of the request is interpolated into it.
pub const INVALID_NEXT_TOKEN_MESSAGE: &str = "Next token is invalid.";
