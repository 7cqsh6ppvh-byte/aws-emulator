// SPDX-License-Identifier: CC0-1.0

//! Which lifecycle states of an event bus an operation is served in, and the
//! `InvalidStateException` it is refused in every other one.
//!
//! Each bus-state guard of this service refuses the same modelled error class —
//! "The resource is not in a state that allows the operation. For example, an
//! event bus that is still being created cannot accept events" — and that class
//! is worded as ONE sentence: the operations the guard covers, then the states
//! they are served in. Nothing of the request or of the bus goes into it: not
//! the ARN it addressed, not the bus's name and not the state it is actually in,
//! so a client that reads the permitted list to decide whether to wait and retry
//! reads the same text whichever bus it addressed.
//!
//! The permitted set a guard enforces and the list its refusal enumerates are
//! the SAME value here, so the two cannot come to disagree: a guard admits
//! exactly the states its own refusal names.

use crate::ops::types::InvalidStateException;

/// The `BusState` values a PUBLISH is served in — the set
/// [`super::EventBus::accepts_events`] admits.
///
/// From `BusState`'s own documentation
/// (`smithy_query(query="doc",shape="BusState")`): `ACTIVE` is "fully
/// operational and can accept events", `UPDATING` is a bus whose "update is in
/// progress" and `UPDATE_FAILED` one whose update failed where "the bus remains
/// operational with its previous configuration" — each an operational bus. The
/// states it leaves out are the ones no event can be taken in: a bus still being
/// provisioned (`CREATING`), one that never finished (`CREATE_FAILED`) and one on
/// its way out (`DELETING`, `DELETE_FAILED`).
pub const PUBLISHABLE_BUS_STATES: [&str; 3] = ["ACTIVE", "UPDATING", "UPDATE_FAILED"];

/// The `BusState` value an operation that needs a fully operational bus is
/// served in: `ACTIVE` alone — "Bus is fully operational", which is what
/// `CreateSubscriber` states as "The bus must be ACTIVE".
pub const ACTIVE_BUS_STATES: [&str; 1] = ["ACTIVE"];

/// The operations the publish guard covers, as its refusal names them: the two
/// operations that append to a bus's log and share one state guard.
pub const PUBLISH_OPERATIONS: [&str; 2] = ["PutEvents", "PutRawEvents"];

/// The whole `Message` of the `InvalidStateException` a bus-state guard raises:
/// the operations that guard covers, run together as the one group they are, and
/// the states that group is served in.
///
/// FIXED text of the error class. Every token comes from the guard itself, so no
/// value of the request or of the stored bus can reach it.
pub fn bus_state_refusal(operations: &[&str], permitted_states: &[&str]) -> InvalidStateException {
    InvalidStateException {
        message: Some(format!(
            "EventBus is in invalid state for {}. Must be in one of [{}]",
            operations.concat(),
            permitted_states.join(", ")
        )),
    }
}

/// The refusal a publish onto a bus outside [`PUBLISHABLE_BUS_STATES`] carries,
/// for either operation of the publish group: one guard, so one sentence.
pub fn bus_not_publishable() -> InvalidStateException {
    bus_state_refusal(&PUBLISH_OPERATIONS, &PUBLISHABLE_BUS_STATES)
}

/// The refusal an operation that needs a fully operational bus carries, naming
/// itself as the group its own guard covers.
pub fn bus_not_active(operation: &str) -> InvalidStateException {
    bus_state_refusal(&[operation], &ACTIVE_BUS_STATES)
}

#[cfg(test)]
mod tests {
    use super::{bus_not_active, bus_not_publishable, ACTIVE_BUS_STATES, PUBLISHABLE_BUS_STATES};
    use crate::ops::types::BUS_STATE_VALUES;

    /// Every state either guard permits is a value the model declares, so the
    /// lists these refusals enumerate cannot drift from `BusState`.
    #[test]
    fn the_permitted_states_are_modelled_bus_states() {
        for (case, states) in [
            ("a publish", PUBLISHABLE_BUS_STATES.as_slice()),
            ("an operational bus", ACTIVE_BUS_STATES.as_slice()),
        ] {
            for state in states {
                assert!(
                    BUS_STATE_VALUES.contains(state),
                    "case {case:?}: {state:?} is not one of the modelled values \
                     {BUS_STATE_VALUES:?}"
                );
            }
        }
    }

    /// The sentence names the group and enumerates the permitted states, and
    /// carries nothing else.
    #[test]
    fn the_refusal_states_its_group_and_its_permitted_states() {
        for (case, refusal, expected) in [
            (
                "the publish group",
                bus_not_publishable(),
                "EventBus is in invalid state for PutEventsPutRawEvents. Must be in one of \
                 [ACTIVE, UPDATING, UPDATE_FAILED]",
            ),
            (
                "one operation on its own",
                bus_not_active("UpdateEventBus"),
                "EventBus is in invalid state for UpdateEventBus. Must be in one of [ACTIVE]",
            ),
        ] {
            assert_eq!(
                refusal.message.as_deref(),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {:?}",
                refusal.message
            );
        }
    }
}
