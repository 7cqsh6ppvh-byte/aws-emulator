// SPDX-License-Identifier: CC0-1.0

//! The publishers that owe CloudWatch DATAPOINTS to the CLOCK, as the service that answers a
//! metric read reaches them.
//!
//! A service whose resources MEASURE themselves — an instance's utilisation, a database's
//! connections, a gateway's packets — publishes one reading per period of that resource's own
//! cadence. Those readings are owed to the clock rather than to a call: the period closed
//! whether or not anybody asked, so the reading of it exists whether or not anybody asked. But
//! the service that owes them is not the service a CLIENT reads them from: a client watching a
//! resource's utilisation calls CloudWatch and nothing else, so between its calls to the owning
//! service there is nobody to materialise what the clock has made due, and the series it reads
//! stops at the last call that happened to be made to that other service.
//!
//! This register closes that gap. The owning service records how to materialise what it owes
//! when it is mounted on the engine, and the service that SERVES a metric read asks the register
//! for it before it answers — so every reading the clock had already made due at the instant of
//! the read is in the series that read answers from, whichever service the client last called.
//! Nothing is duplicated and nothing is invented: each publisher writes exactly the datapoints
//! its own stored due instants had already made due, which is the same write it performs on its
//! own requests.
//!
//! Engine-scoped, like every other store two services on either side of a hand-off share: the
//! publishers one service recorded are the ones another consults, and two engines in one process
//! share nothing. An engine with no publisher recorded — one no such service was mounted on —
//! materialises nothing, which is the position every read was in before this register existed.
//!
//! WHAT A PUBLISHER MAY DO: write datapoints into the metric store of this same engine, and
//! nothing else. It is called while a request of the reading service is being served, so it must
//! not make a request of that service (which would re-enter this register) and must not hold any
//! store lock when it returns.
//!
//! LOCK ORDER: this register is taken LAST and released before any publisher is called — the
//! publishers are copied out of it first — so a publisher is free to take the stores it writes.

use std::collections::BTreeMap;

/// How one publisher materialises what it owes: it is handed the shared engine and publishes
/// every datapoint its own clock has already made due at the instant it is called.
///
/// A plain function of the engine rather than a held object, so the register keeps no handle on
/// the engine it lives in and nothing of a mounted service outlives it.
pub type PublishDueDatapoints = fn(&::engine::InMemoryEngine);

/// One engine's recorded publishers, keyed by the OWNER each was recorded under.
///
/// Keyed rather than appended so that mounting one service twice on an engine — which a test
/// does, and which the router never does — records one publisher and not two.
#[derive(Debug, Default)]
struct RegisteredPublishers {
    /// What each owner publishes, by owner name.
    publishers: BTreeMap<&'static str, PublishDueDatapoints>,
}

/// A handle on one engine's register of due-datapoint publishers.
///
/// Clone-cheap (an `Arc` inside) and `'static`.
#[derive(Clone)]
pub struct DueMetricPublishers(::engine::ServiceState<RegisteredPublishers>);

/// Written by hand rather than derived: the handle on a service's state carries no `Debug`, and
/// what is diagnosable about this register is which owners have recorded a publisher.
impl std::fmt::Debug for DueMetricPublishers {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DueMetricPublishers")
            .field("owners", &self.owners())
            .finish()
    }
}

impl DueMetricPublishers {
    /// The register of the SAME shared engine the services' own stores live in, or `None` for an
    /// engine that vends none.
    #[must_use]
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<Self> {
        register_and_engine(engine).map(|(register, _engine)| register)
    }

    /// Record that `owner` publishes what `publish` materialises: the service that owes those
    /// datapoints calls this when it is mounted on the engine.
    ///
    /// Recording the same owner again replaces what was recorded for it, so mounting a service
    /// twice leaves one publisher rather than two of the same.
    pub fn registering(&self, owner: &'static str, publish: PublishDueDatapoints) {
        self.0.lock().publishers.insert(owner, publish);
    }

    /// The owners that have recorded a publisher, in name order.
    #[must_use]
    pub fn owners(&self) -> Vec<&'static str> {
        self.0.lock().publishers.keys().copied().collect()
    }

    /// Ask every recorded publisher for the datapoints its clock has already made due.
    ///
    /// The publishers are copied out of the register first, so its own guard is released before
    /// any of them takes a store of its own ([the module docs](self)). An engine with none
    /// recorded publishes nothing.
    pub fn publish_due(&self, engine: &::engine::InMemoryEngine) {
        let publishers: Vec<PublishDueDatapoints> =
            self.0.lock().publishers.values().copied().collect();
        for publish in publishers {
            publish(engine);
        }
    }
}

/// The register of `engine` and the shared engine itself, resolved in ONE dynamic cast — the cast
/// being the only thing that can tell whether this engine vends a register at all.
fn register_and_engine<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<(DueMetricPublishers, &::engine::InMemoryEngine)> {
    let shared = (engine as &dyn ::std::any::Any).downcast_ref::<::engine::InMemoryEngine>()?;
    Some((
        DueMetricPublishers(shared.state::<RegisteredPublishers>()),
        shared,
    ))
}

/// Ask the register of `engine` for every due datapoint, for a caller that holds the engine behind
/// its own generic parameter: an engine that is not the shared in-memory one vends no register, so
/// nothing is published for it.
pub fn publish_due_datapoints<Eng: Send + Sync + 'static>(engine: &Eng) {
    if let Some((register, shared)) = register_and_engine(engine) {
        register.publish_due(shared);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{publish_due_datapoints, DueMetricPublishers};

    /// How many times the first test publisher was asked.
    static FIRST_CALLS: AtomicUsize = AtomicUsize::new(0);

    /// How many times the second was.
    static SECOND_CALLS: AtomicUsize = AtomicUsize::new(0);

    /// One recorded publisher, which counts the asks it was given.
    fn first(_engine: &::engine::InMemoryEngine) {
        FIRST_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    /// Another, recorded under its own owner.
    fn second(_engine: &::engine::InMemoryEngine) {
        SECOND_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    /// RULE: every owner that recorded a publisher is asked once per sweep, an owner that
    /// records again is still asked once, and an engine with none recorded publishes nothing.
    #[test]
    fn each_recorded_owner_is_asked_once_per_sweep() {
        let engine = ::engine::InMemoryEngine::new();
        let register = DueMetricPublishers::of(&engine).expect("the engine vends the register");
        assert!(
            register.owners().is_empty(),
            "case \"a fresh engine\": expected no owner recorded, got {:?}",
            register.owners()
        );
        // Nothing recorded: a sweep is a no-op rather than a failure.
        publish_due_datapoints(&engine);
        assert_eq!(
            (
                FIRST_CALLS.load(Ordering::SeqCst),
                SECOND_CALLS.load(Ordering::SeqCst)
            ),
            (0, 0),
            "case \"nothing recorded\": expected no publisher asked"
        );

        register.registering("first", first);
        register.registering("second", second);
        // The same owner again: what it publishes is replaced, so it is still ONE publisher.
        register.registering("first", first);
        assert_eq!(
            register.owners(),
            vec!["first", "second"],
            "case \"two owners, one recorded twice\": expected both owners once"
        );

        publish_due_datapoints(&engine);
        assert_eq!(
            (
                FIRST_CALLS.load(Ordering::SeqCst),
                SECOND_CALLS.load(Ordering::SeqCst)
            ),
            (1, 1),
            "case \"two owners recorded\": expected each asked exactly once"
        );

        // A SECOND engine shares nothing: its own register holds no publisher, so a sweep of it
        // asks neither of the ones recorded above.
        let other = ::engine::InMemoryEngine::new();
        assert!(
            DueMetricPublishers::of(&other)
                .expect("the other engine vends one too")
                .owners()
                .is_empty(),
            "case \"another engine\": expected its register to be its own"
        );
        publish_due_datapoints(&other);
        assert_eq!(
            (
                FIRST_CALLS.load(Ordering::SeqCst),
                SECOND_CALLS.load(Ordering::SeqCst)
            ),
            (1, 1),
            "case \"another engine\": expected no publisher of the first engine asked"
        );
    }
}
