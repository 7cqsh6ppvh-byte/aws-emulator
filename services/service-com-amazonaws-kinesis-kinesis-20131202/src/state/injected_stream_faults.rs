// SPDX-License-Identifier: CC0-1.0

//! The fault a RUNNING fault-injection experiment imposes on a read of one of this service's
//! streams.
//!
//! # The rule this implements
//!
//! A fault-injection experiment whose action injects an error into a data stream's reads makes
//! those reads FAIL for as long as that action runs: the streams its target resolved to, the
//! reads of this service the action is about, the share of the calls it asked for, and nothing
//! else — another stream, another operation and an instant outside the action's own window are
//! all served exactly as before. The failure is this service's answer, because it is this
//! service's API the call reached, which is why the decision is taken here rather than by the
//! service that runs the experiment.
//!
//! The leases are read out of the shared registry in this same engine
//! ([`::service_common::injected_api_faults`]), whose only writer is the service that runs the
//! experiments; nothing here writes to it, and nothing here reaches that service's own store.
//!
//! # What it costs a read that is not affected
//!
//! One lock and one `is_empty` while no experiment is injecting anything, which is the state
//! the emulator is in unless a client started such an experiment. With leases held, the walk
//! is bounded by the registry's own ceilings
//! ([`::service_common::injected_api_faults::MAX_LEASES`]).

use ::std::time::SystemTime;

use ::service_common::injected_api_faults::{call_draw, InjectedApiFaults};

/// The signing name of this service, which is the name a lease states the affected API by.
pub const INJECTED_FAULT_SERVICE: &str = "kinesis";

/// The error code a lease carries for a read whose iterator the experiment expired, which is
/// the class this service models for a read it will not serve from the position it was given.
const EXPIRED_ITERATOR_CODE: &str = "ExpiredIteratorException";

/// The failure an injected fault makes one of this service's reads answer with.
///
/// One variant per error class this service MODELS for such a read: a lease naming any other
/// class affects no call here, because an operation cannot answer an error its own model does
/// not declare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InjectedStreamFault {
    /// `ExpiredIteratorException`, with the message the lease states.
    ExpiredIterator(String),
}

impl InjectedStreamFault {
    /// The fault a lease carrying `code` and `message` imposes, or `None` when `code` names
    /// no error class a read of this service models.
    fn of(code: &str, message: &str) -> Option<Self> {
        match code {
            EXPIRED_ITERATOR_CODE => Some(Self::ExpiredIterator(message.to_string())),
            _ => None,
        }
    }
}

/// The emulator's injected-fault registry in the shared engine.
///
/// A SHARED type ([`InjectedApiFaults`]) and not a field of this service's own state: the
/// service that runs the experiment and this one, whose reads the experiment's fault affects,
/// have to reach ONE registry rather than two copies of it. `None` for an engine that is not
/// the shared one, where no experiment can have published anything.
pub fn injected_api_faults<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<InjectedApiFaults>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<InjectedApiFaults>)
}

/// The fault a running experiment injects into a call of `operation` addressing the stream
/// `stream_arn` at `now`, or `None` when none does.
///
/// `operation` is the operation's own name, which is what a lease names the affected calls by,
/// and `stream_arn` is the stream the call reads — so a lease is about this call only when the
/// experiment's target resolved to that very stream. The share is drawn per CALL
/// ([`call_draw`]), so a partial injection affects a share of the reads rather than a fixed
/// set of them, and a full one affects every one.
///
/// Call it with NO store guard of this service held: it takes the registry's.
pub fn injected_stream_fault<Eng: Send + Sync + 'static>(
    engine: &Eng,
    operation: &str,
    stream_arn: &str,
    now: SystemTime,
) -> Option<InjectedStreamFault> {
    let registry = injected_api_faults(engine)?;
    // One acquisition decides: the lease set the answer is read from is the one this guard
    // holds, so a lease published while the answer is being read cannot be half-applied.
    let held = registry.lock();
    if held.leases().is_empty() {
        // Nothing is injected anywhere, which is the ordinary state.
        return None;
    }
    let addressed = [stream_arn.to_string()];
    let fault = held.fault_for(
        INJECTED_FAULT_SERVICE,
        operation,
        // Such a lease is scoped to the RESOURCES its target resolved to and names no
        // principal, so who made the read decides nothing about it.
        &[],
        &addressed,
        now,
        call_draw(),
    )?;
    InjectedStreamFault::of(&fault.code, &fault.message)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a lease is read as a fault only for an error class a read of this service
    /// models; any other class affects no call here.
    #[test]
    fn only_a_modelled_error_class_is_read_as_a_fault() {
        // (case, the code a lease carries, the fault it imposes)
        let rows: &[(&str, &str, Option<InjectedStreamFault>)] = &[
            (
                "the expired-iterator class",
                EXPIRED_ITERATOR_CODE,
                Some(InjectedStreamFault::ExpiredIterator(
                    "Iterator expired.".to_string(),
                )),
            ),
            ("a class this read does not model", "InternalError", None),
            ("a throttle of another service", "RequestLimitExceeded", None),
            ("no code at all", "", None),
        ];
        for (case, code, expected) in rows {
            let read = InjectedStreamFault::of(code, "Iterator expired.");
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }
}
