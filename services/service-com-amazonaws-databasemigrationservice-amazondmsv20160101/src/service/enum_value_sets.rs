// SPDX-License-Identifier: CC0-1.0

//! The order DMS states an enum's value set in when it refuses a value outside it.
//!
//! A constraint clause about an enum member states WHICH values the enum admits
//! (`Member must satisfy enum value set: [<values>]`). The values are the model's, but the
//! ORDER they are listed in is the service's own: it is neither the order the model
//! declares them in nor a sort of them, so it cannot be derived from the model and is
//! carried here, one row per enum DMS publishes an order for.
//!
//! An enum is recognised by its value SET rather than by the member that carried the
//! rejected value, so every member targeting one enum — of any operation, at any depth —
//! states that enum's set in the one order. An enum this service publishes no order for is
//! stated in the order it was presented in, which is the only order the emulator has a
//! source for.

use std::collections::BTreeSet;

/// The order DMS states `OriginTypeValue`'s value set in.
///
/// Holds exactly the values `crate::ops::types::ORIGIN_TYPE_VALUE_VALUES` holds — the
/// model's `OriginTypeValue` enum
/// (`smithy_query(query="shape",shape="OriginTypeValue")` -> `["SOURCE", "TARGET"]`) — and
/// neither in that declaration order nor sorted: this is the order DMS's own refusal of an
/// `Origin` outside the set lists them in.
pub(crate) const ORIGIN_TYPE_VALUE_SET: [&str; 2] = ["TARGET", "SOURCE"];

/// Every enum value set this service publishes an order for.
///
/// One row per enum whose stated order is known to differ from the order it reaches a
/// clause in; a value set absent from this table is stated as presented, because this
/// service has shown no other order for it.
const PUBLISHED_ENUM_VALUE_SETS: &[&[&str]] = &[&ORIGIN_TYPE_VALUE_SET];

/// The order this service states `presented` in, when `presented` is the value set of an
/// enum whose order it publishes ([`PUBLISHED_ENUM_VALUE_SETS`]); `None` for any other
/// value set.
///
/// Matched on the SET of values, so the member, the operation and the depth the value sat
/// at do not enter into it: one enum, one stated order.
pub(crate) fn published_order(presented: &[&str]) -> Option<&'static [&'static str]> {
    let presented: BTreeSet<&str> = presented.iter().copied().collect();
    PUBLISHED_ENUM_VALUE_SETS
        .iter()
        .copied()
        .find(|published| {
            published.len() == presented.len()
                && published.iter().all(|value| presented.contains(value))
        })
}
