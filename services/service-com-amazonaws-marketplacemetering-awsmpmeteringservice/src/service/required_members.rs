// SPDX-License-Identifier: CC0-1.0

//! How this service refuses a member the request left NAMING NOTHING.
//!
//! Every `ProductCode` member of this service targets a shape whose `@length` minimum the
//! model leaves at 0 (`smithy_query(query="shape", shape="ProductCode")`: `@length` 0..255),
//! so the boundary walk admits an empty value for a member the operation cannot run without:
//! the request names no product at all. A member whose shape already states a minimum of 1
//! (`MeterUsageRequest$UsageDimension`, `ResolveCustomerRequest$RegistrationToken` through its
//! `@pattern`) is refused by that walk and never reaches here.
//!
//! Naming nothing has two forms, and they are two different clauses because they are two
//! different statements about the request:
//!
//! * the member carries a value too SHORT to name anything, which is the clause for a value
//!   the caller submitted ([`empty_required_member`]);
//! * the member carries NO value, which is the clause for one the caller supplied nothing for
//!   ([`absent_required_member`]). A model `@default` does not make it the first form: the
//!   default is the model's stand-in, not something a caller sent, so
//!   `BatchMeterUsageRequest$ProductCode` (`@addedDefault ""`) is in this form whenever the
//!   request omitted it.
//!
//! Which form a request is in is read off the member the request carried, never off the
//! operation ([`member_naming_nothing`]).
//!
//! Each refusal is the constraint clause the boundary states for that form, built through the
//! framework's own clause renderer ([`Violation::message`]) so the member path, the
//! requirement sentence and the punctuation around them stay single-homed there: only WHICH
//! members are judged this way is this service's.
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

/// The clause refusing `member_path` because the request carried no value for it at all.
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

/// The clause refusing `member_path` for a request that named nothing in it, or `None` when
/// it named something.
///
/// `submitted` is the member AS THE REQUEST CARRIED IT — `None` for a member the request did
/// not state, which is the absent form however the model would default it, and `Some(value)`
/// for one it did, which is the empty form when that value names nothing.
#[must_use]
pub fn member_naming_nothing(member_path: &str, submitted: Option<&str>) -> Option<String> {
    match submitted {
        None => Some(absent_required_member(member_path)),
        Some(submitted) => empty_required_member(member_path, submitted),
    }
}

/// How a clause names the `ProductCode` member of every operation that declares one.
pub const PRODUCT_CODE_MEMBER: &str = "productCode";
