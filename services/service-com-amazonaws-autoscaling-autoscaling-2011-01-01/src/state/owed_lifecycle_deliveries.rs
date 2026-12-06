// SPDX-License-Identifier: CC0-1.0

//! What this service OWES the queue a consumer is watching, as the service serving that
//! consumer's read reaches it.
//!
//! A group's capacity change is announced on the account's event bus as the clock makes each
//! lifecycle step due ([`super::lifecycle_events`]), and a rule on that bus delivers the
//! envelope to the queue its target names. A client that reacts to a group that way calls
//! Amazon SQS and nothing else — that is the whole point of watching a queue — so between its
//! calls to THIS service there is nobody to materialise what the clock has already made due,
//! and the publication would depend entirely on this service's own background pump surviving
//! (`drive_lifecycle_clock`): a pump whose wake-up ended the task, an emulator with no async
//! runtime to spawn one onto, or a pump still waiting out its cadence all leave the envelope
//! queued while the consumer polls an empty queue.
//!
//! So this service records, in the shared register every such hand-off goes through
//! ([`::service_common::due_queue_deliveries`]), HOW to hand over what its clock owes: the
//! service that serves the consumer's read asks the register before it decides what there is
//! to deliver, so every event the clock had already made due at the instant of that read is on
//! the bus — and through the matching rules, on the queue — whichever service the client last
//! called. It is the same hand-over a call to this service makes, so nothing is published
//! twice and nothing differs between the two paths: one critical section takes each batch out
//! of the queue, whoever asked for it.
//!
//! Split into its own file because it is its own concern: the pump in
//! [`super::lifecycle_events`] decides WHEN this store settles on its own, and this decides
//! who else may ask it to.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::time::SystemTime;

/// The owner this service's hand-over is recorded under in the shared register: the service
/// principal this service acts as, which is the one name it is known by across a hand-off.
const OWED_DELIVERIES_OWNER: &str = super::service_linked_role::SERVICE_PRINCIPAL;

/// This store's hand-over, as the register of owed queue deliveries holds it.
///
/// A WEAK handle on the shared engine, because the register lives in that same engine: a
/// strong one would keep the engine alive for as long as the register it is held in, which is
/// for ever. An engine that is gone owes nothing, so such a record hands nothing over.
pub struct OwedLifecycleEvents<Eng> {
    engine: Weak<Eng>,
}

/// Written by hand rather than derived: a derive would demand `Debug` of the engine type, and
/// what is diagnosable about this record is only whether the engine it is about is still here.
impl<Eng> ::std::fmt::Debug for OwedLifecycleEvents<Eng> {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("OwedLifecycleEvents")
            .field("engine", &self.engine.upgrade().is_some())
            .finish()
    }
}

impl<Eng: Send + Sync + 'static> ::service_common::due_queue_deliveries::OwedDeliveries
    for OwedLifecycleEvents<Eng>
{
    /// Materialise what this store's clock has already made due and publish what those
    /// transitions owe — the same pass the clock pump's own wake-up makes, without starting a
    /// pump: whoever asked for this is serving a request of its own.
    ///
    /// It changes WHEN nothing: `materialize_due` applies only what a stored due instant has
    /// already made due, exactly as every read of this service does, so a caller reading
    /// before that instant still sees the transient state.
    fn hand_over<'a>(
        &'a self,
        callback: &'a ::smithy_server_runtime::EmbeddedEmulator,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let Some(engine) = self.engine.upgrade() else {
                return;
            };
            let Some(state) = super::service_state(&*engine) else {
                return;
            };
            state.lock().materialize_due(&*engine, SystemTime::now());
            // The instances this pass moved are targets of the target groups their own group
            // is attached to, exactly as they are when the pump materialises the same move:
            // one brought into service is registered and one the clock retired has left the
            // group. The guard above is a temporary, so no store of this service is held.
            super::settle_every_group_load_balancers(&*engine);
            super::lifecycle_events::publish_pending(callback, &*engine).await;
        })
    }
}

/// Record, in the shared register, how this store hands over what its transitions owe.
///
/// Recorded by every door that can move a group's instances — each of them starts the clock
/// ([`super::drive_lifecycle_clock`]) — and recorded under the one owner name, so the register
/// holds one record for this service however many calls are served.
pub fn record_owed_deliveries<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) {
    if let Some(register) =
        ::service_common::due_queue_deliveries::DueQueueDeliveries::of(&**engine)
    {
        register.owing(
            OWED_DELIVERIES_OWNER,
            Arc::new(OwedLifecycleEvents {
                engine: Arc::downgrade(engine),
            }),
        );
    }
}
