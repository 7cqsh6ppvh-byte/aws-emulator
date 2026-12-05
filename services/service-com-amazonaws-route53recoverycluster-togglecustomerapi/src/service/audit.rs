// SPDX-License-Identifier: CC0-1.0

//! The audit record a state-changing call of this API leaves, with its fields and its
//! message decided in ONE place.
//!
//! Moving a routing control's switch is the only thing this API changes, and every
//! operation that moves one leaves the same record about it: WHO asked (the access-key id
//! the request presented, never a secret), WHICH resource moved, and the transition it
//! made. The operation that asked is a field of that record rather than a record of its
//! own, so a batch update and a single update are read back the same way and neither can
//! report the transition it committed in fields the other does not.
//!
//! One record per switch, because one switch is what a reader of the record is looking for:
//! a transaction that moved several reports each of them.

use crate::state::CommittedTransition;

/// Record every switch a committed transaction moved.
///
/// `operation` is the name of the operation that committed it (its
/// [`smithy_server_runtime::Operation::NAME`]), `caller_akid` the access-key id the request
/// presented, and `committed` the transitions the write path answered with
/// ([`crate::state::DataPlane::update_states`]) — so a transaction that was refused, and
/// therefore wrote nothing, records nothing.
pub fn routing_control_states_updated(
    operation: &str,
    caller_akid: &str,
    committed: &[CommittedTransition],
) {
    for transition in committed {
        tracing::info!(
            operation = %operation,
            caller_akid = %caller_akid,
            routing_control_arn = %transition.routing_control_arn,
            previous_state = transition.previous_state.as_wire(),
            new_state = transition.new_state.as_wire(),
            "routing control state updated"
        );
    }
}
