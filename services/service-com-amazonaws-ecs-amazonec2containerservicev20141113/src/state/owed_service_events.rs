// SPDX-License-Identifier: CC0-1.0

//! What this service's due transitions owe ANOTHER service's queue, as the service that
//! serves the consumer's read of that queue reaches them.
//!
//! # The rule this module implements
//!
//! A task's move, a rollout's move and the scheduler's own actions are owed to the CLOCK, not
//! to a call: each falls due whether or not anybody asks, and the events that report them
//! ([`super::task_events`], [`super::service_action_events`], [`super::deployment_events`])
//! are owed from that same instant. The client this service is an event SOURCE for does not
//! call it again — it creates a service or runs a task and then watches the queue an
//! EventBridge rule delivers to — so between that client's calls to Amazon SQS there is nobody
//! else to materialise what this store's clock has already made due. The store's own pump
//! ([`super::drive_task_clock`]) is one answer to that, and it is not the only one it needs: a
//! pump runs on the runtime the arming call was served on and stands down once it runs out of
//! work or wake-ups, while a consumer reading a queue has a request of its own in flight that
//! can materialise what is owed.
//!
//! So this store RECORDS how to hand over what its due transitions owe, in the register the
//! service that serves the consumer's read consults
//! ([`::service_common::due_queue_deliveries`]): every event the clock had already made due at
//! the instant of that read is on the queue the read answers from, whichever service the
//! client last called and whether or not this store's own pump is running.
//!
//! # What a hand-over does, and does not decide
//!
//! Exactly what the clock pump does on a wake-up, because it is the SAME pass: the one list
//! of steps a pass of this store's clock takes ([`super::settle_and_publish`]) — the clock
//! pass itself with the launch steps around it, the side effects those moves owe the stores
//! this service hands work to, and the drain of the recorded changes onto the account's
//! default event bus. There is one list and both drive it, so a step added for the pump is a
//! step a queue consumer's read takes too.
//!
//! It decides WHEN nothing: only the stored due instants do, so a task whose span has not
//! passed still reports the status it was left in, a rollout that has not settled is still
//! `IN_PROGRESS`, and a hand-over that finds nothing due publishes nothing. The steps that
//! need a REQUEST's own context — the task-role credentials a container waits for, the agent
//! connection an exec-enabled task waits for — are not in that list at all, exactly as they
//! are not in the pump's: those belong to the doors that carry a credential store.
//!
//! It is called while a request of the READING service is being served, with no store of that
//! service held, and it takes only this store's own guard — never across the in-process calls
//! it makes, exactly as the pump does. The record keeps a WEAK handle on the shared engine,
//! because the register lives in that same engine: an engine that is gone owes nothing.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};

/// The owner this service's hand-over is recorded under in the shared register.
///
/// The service principal this service acts as, which is the one name it is known by across a
/// hand-off, so however many calls record it the register holds ONE record for this service.
const OWED_DELIVERIES_OWNER: &str = "ecs.amazonaws.com";

/// This store's hand-over, as the register of owed queue deliveries holds it.
pub struct OwedServiceEvents<Eng> {
    /// The shared engine this store lives in, held WEAKLY: the register is in that same
    /// engine, so a strong handle would keep it alive for as long as the register, which is
    /// for ever.
    engine: Weak<Eng>,
    /// The Region the recording call was served in, which is the Region whose default event
    /// bus a publication that names no resource of its own goes to — the same Region that
    /// call's own publication would have used. An event about a resource names the Region in
    /// that resource's own ARN, so a drain publishes each entry where its resource lives
    /// whatever this says ([`super::task_events`]).
    region: String,
}

/// Written by hand rather than derived: a derive would demand `Debug` of the engine type, and
/// what is diagnosable about this record is which Region it falls back to and whether the
/// engine it is about is still here.
impl<Eng> ::std::fmt::Debug for OwedServiceEvents<Eng> {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("OwedServiceEvents")
            .field("engine", &self.engine.upgrade().is_some())
            .field("region", &self.region)
            .finish()
    }
}

impl<Eng: Send + Sync + 'static> ::service_common::due_queue_deliveries::OwedDeliveries
    for OwedServiceEvents<Eng>
{
    /// Materialise what this store's clock has already made due and hand over what those moves
    /// owe: the ONE pass the pump takes on a wake-up ([`super::settle_and_publish`]), so no
    /// step of it can be taken for the pump and not for a consumer's own read.
    fn hand_over<'a>(
        &'a self,
        callback: &'a ::smithy_server_runtime::EmbeddedEmulator,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let Some(engine) = self.engine.upgrade() else {
                return;
            };
            if super::service_state(&*engine).is_none() {
                return;
            }
            super::settle_and_publish(callback, &engine, &self.region).await;
        })
    }
}

/// Record, in the shared register, how this store hands over what its due transitions owe.
///
/// Called from the one place every door that leaves this store owing a transition already goes
/// through ([`super::drive_task_clock`]'s pump), and recorded under the one owner name, so the
/// register holds one record for this service however many calls are served. An engine that
/// vends no register records nothing, which is the position every read was in before the
/// register existed.
pub(super) fn record_owed_service_events<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    region: &str,
) {
    if let Some(register) =
        ::service_common::due_queue_deliveries::DueQueueDeliveries::of(&**engine)
    {
        register.owing(
            OWED_DELIVERIES_OWNER,
            Arc::new(OwedServiceEvents {
                engine: Arc::downgrade(engine),
                region: region.to_string(),
            }),
        );
    }
}
