// SPDX-License-Identifier: CC0-1.0

//! The members this service requires on a MUTATING request even though the model
//! leaves them optional, and the refusal it answers one that omits them with.
//!
//! `ClientToken` is `@idempotencyToken` and optional in the model — an SDK fills
//! it in when the caller does not — but this service's revenue-attribution plane
//! requires it on a write, and says so in the message it refuses with: `<Name>
//! is required for mutating operations`. The refusal is the modelled
//! `ValidationException` (`Reason` = `REQUEST_VALIDATION_FAILED`) carrying one
//! `FieldList` entry per omitted member, so a caller learns WHICH member it must
//! supply rather than only that the request was invalid.
//!
//! The three writes of that plane — `CreateRevenueAttribution`,
//! `UpdateRevenueAttribution` and `StartRevenueAttributionAllocationsTask` —
//! call this. The marketplace-revenue-share plane's writes carry the same
//! optional member and do NOT: no recorded response of this service shows that
//! plane refusing a write for it, and its `ClientToken`-optional behaviour is
//! what `tests/all/marketplace_revenue_share_lifecycle.rs` pins today, so
//! widening the rule onto it would be a guess rather than a reading.
//!
//! Two summary wordings are in use, and which one an operation words its summary
//! with is the operation's own ([`FieldErrors`]): the bare sentence, and the one
//! that counts the entries. Both carry the same `FieldList`, so a client reading
//! the field entries sees the same diagnosis either way.

use crate::ops::types::{ValidationException, ValidationExceptionField};

/// The `@idempotencyToken` member every mutating operation of this service
/// carries, as the wire spells it.
pub const CLIENT_TOKEN: &str = "ClientToken";

/// The `FieldValidationCode` for a member the request left out
/// (`FieldValidationCode` declares it; `smithy_query(query="shape",
/// shape="FieldValidationCode")`).
const REQUIRED_FIELD_MISSING: &str = "REQUIRED_FIELD_MISSING";

/// The `ValidationExceptionReason` every input refusal of this service carries
/// (`ValidationExceptionReason` declares `REQUEST_VALIDATION_FAILED` and
/// `BUSINESS_VALIDATION_FAILED`; a member the caller must supply is the former).
const REQUEST_VALIDATION_FAILED: &str = "REQUEST_VALIDATION_FAILED";

/// How an operation words the SUMMARY of a field-level refusal, beside the
/// `FieldList` that carries the diagnosis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldErrors {
    /// `Request validation failed` — the summary states no count, as the two
    /// writes of the revenue attribution resource itself word it.
    Bare,
    /// `Request validation failed: <n> field error(s)` — the summary counts the
    /// `FieldList` entries, as the allocations-task submission words it.
    Counted,
}

impl FieldErrors {
    /// The summary sentence for `count` field entries.
    fn summary(self, count: usize) -> String {
        match self {
            Self::Bare => "Request validation failed".to_string(),
            Self::Counted => format!("Request validation failed: {count} field error(s)"),
        }
    }
}

/// How this service states that `member` has to be supplied on a write.
///
/// Fixed text around the member name, which is the only part taken from the
/// request's own shape.
pub fn required_for_mutation_message(member: &str) -> String {
    format!("{member} is required for mutating operations")
}

/// The modelled 400 for a mutating request that omitted `missing`: one
/// `FieldList` entry per member, and `summary`'s wording for the message.
///
/// `None` when nothing is missing, so a caller writes
/// `if let Some(refusal) = missing_mutating_members(..)`.
pub fn missing_mutating_members(
    summary: FieldErrors,
    missing: &[&str],
) -> Option<ValidationException> {
    if missing.is_empty() {
        return None;
    }
    let field_list: Vec<ValidationExceptionField> = missing
        .iter()
        .map(|member| ValidationExceptionField {
            name: (*member).to_string(),
            message: required_for_mutation_message(member),
            code: REQUIRED_FIELD_MISSING.to_string(),
        })
        .collect();
    Some(ValidationException {
        message: summary.summary(field_list.len()),
        reason: REQUEST_VALIDATION_FAILED.to_string(),
        field_list: Some(field_list),
    })
}

/// The members a mutating request left out, given the `ClientToken` it carried.
///
/// A token present but empty is no token: the member's own `@length 1..64` and
/// `@pattern ^[!-~]{1,64}$` admit no empty string, so an empty one could not
/// have been sent by a client that meant to send one.
pub fn omitted_client_token(client_token: Option<&str>) -> Vec<&'static str> {
    match client_token {
        Some(token) if !token.is_empty() => Vec::new(),
        _ => vec![CLIENT_TOKEN],
    }
}

/// The modelled 400 a mutating operation owes a request with no `ClientToken`,
/// worded with `summary`; `None` when the request carried one.
pub fn client_token_required(
    summary: FieldErrors,
    client_token: Option<&str>,
) -> Option<ValidationException> {
    missing_mutating_members(summary, &omitted_client_token(client_token))
}
