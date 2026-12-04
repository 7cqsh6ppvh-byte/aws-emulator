// SPDX-License-Identifier: CC0-1.0

//! How this service refuses a `@required` member the request submitted EMPTY.
//!
//! Three of this service's `@required` string members target shapes whose `@length` minimum
//! the model leaves at 0 — `MeterUsageRequest$ProductCode` and `RegisterUsageRequest$
//! ProductCode` both target `ProductCode` (`@length` 0..255) — so the boundary walk admits an
//! empty value for a member the operation cannot run without: the request names no product at
//! all. A member whose shape already states a minimum of 1
//! (`MeterUsageRequest$UsageDimension`, `ResolveCustomerRequest$RegistrationToken` through its
//! `@pattern`) is refused by that walk and never reaches here.
//!
//! The refusal is the constraint clause the boundary states for a value shorter than the one
//! character a named value takes, built through the framework's own clause renderer
//! ([`Violation::message`]) so the member path, the requirement sentence and the punctuation
//! around them stay single-homed there: only WHICH members are judged this way is this
//! service's.
//!
//! It is judged before anything is resolved from the value, so a caller that omitted or
//! blanked the member is told about its request rather than about the seller's catalog.

use smithy_server_runtime::{Violation, ViolationKind};

/// The shortest value a member that must name something can hold: one character.
const NAMED_VALUE_MIN_LENGTH: i64 = 1;

/// The clause refusing `member_path` because the request submitted it empty, or `None` when
/// the request submitted a value.
///
/// `member_path` is the member as the boundary's own clauses name it — lowerCamel, the path
/// the framework's walk would have built for it.
#[must_use]
pub fn empty_required_member(member_path: &str, submitted: &str) -> Option<String> {
    submitted.is_empty().then(|| {
        Violation {
            path: member_path.to_string(),
            kind: ViolationKind::MinLength(NAMED_VALUE_MIN_LENGTH),
            value: Some(submitted.to_string()),
            sensitive: false,
        }
        .message()
    })
}

/// The clause refusing `member_path` because the request named NOTHING for it.
///
/// For a member an operation cannot run without where the model leaves it optional with a
/// default that names nothing (`BatchMeterUsageRequest$ProductCode`, `@default ""`): the
/// default is not a value a caller supplied, so a request that carries no value for the
/// member — and nothing else that identifies what the member identifies — is refused as the
/// absent member it is, in the clause the framework states for one.
#[must_use]
pub fn absent_required_member(member_path: &str) -> String {
    Violation {
        path: member_path.to_string(),
        kind: ViolationKind::MissingRequiredMember,
        value: None,
        sensitive: false,
    }
    .message()
}

/// How a clause names `MeterUsageRequest$ProductCode` / `RegisterUsageRequest$ProductCode`.
pub const PRODUCT_CODE_MEMBER: &str = "productCode";
