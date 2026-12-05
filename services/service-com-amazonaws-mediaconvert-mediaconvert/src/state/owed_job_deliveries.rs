// SPDX-License-Identifier: CC0-1.0

//! What a job's due move owes ANOTHER service's queue, as the service that serves the
//! consumer's read of that queue reaches it.
//!
//! # The rule this module implements
//!
//! A job's move is owed to the CLOCK, not to a call: it falls due whether or not anybody
//! asks, and the event that reports it ([`super::job_events`]) is owed from that same
//! instant. The client this service is an event source FOR does not call it again — it
//! submits a job and then watches the queue an EventBridge rule delivers to — so between
//! its calls to Amazon SQS there is nobody else to materialise what this store's clock has
//! already made due. The store's own pump ([`super::drive_job_clock`]) is one answer to
//! that, and it is not the only one it needs: a pump runs on the runtime the arming call
//! was served on, and a consumer reading a queue has a request of its own in flight that
//! can materialise what is owed.
//!
//! So this store RECORDS how to hand over what its due moves owe, in the register the
//! service that serves the consumer's read consults
//! ([`::service_common::due_queue_deliveries`]): every event the clock had already made due
//! at the instant of that read is on the queue the read answers from, whichever service the
//! client last called and whether or not this store's own pump is running.
//!
//! # What a hand-over does, and does not decide
//!
//! Exactly what every reporting door of this service does, in that same order: it makes the
//! runs the clock has already made due, applies the settle those due instants call for, and
//! drains the queue of recorded changes onto the account's default event bus
//! ([`super::publish_pending`]). It decides WHEN nothing: only the stored due instants do,
//! so a job whose queue is holding it still does not begin, a job whose span has not passed
//! still reports the status it was left in, and a hand-over that finds nothing due publishes
//! nothing.
//!
//! It is called while a request of the READING service is being served, with no store of
//! that service held, and it takes only this store's own guard — never across the in-process
//! calls it makes, exactly as the pump does. The record keeps a WEAK handle on the shared
//! engine, because the register lives in that same engine: an engine that is gone owes
//! nothing.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::time::SystemTime;

/// The owner this service's hand-over is recorded under in the shared register.
///
/// The service principal this service acts as, which is the one name it is known by across a
/// hand-off, so however many calls record it the register holds ONE record for this service.
const OWED_DELIVERIES_OWNER: &str = "mediaconvert.amazonaws.com";

/// This store's hand-over, as the register of owed queue deliveries holds it.
pub struct OwedJobEvents<Eng> {
    /// The shared engine this store lives in, held WEAKLY: the register is in that same
    /// engine, so a strong handle would keep it alive for as long as the register, which is
    /// for ever.
    engine: Weak<Eng>,
    /// The Region the recording call was served in, which is the Region whose default event
    /// bus the events are published onto — the same Region that call's own publication would
    /// have used. A later call records its own, exactly as a drain from any door publishes
    /// whatever the queue holds.
    region: String,
}

/// Written by hand rather than derived: a derive would demand `Debug` of the engine type,
/// and what is diagnosable about this record is which Region it publishes in and whether the
/// engine it is about is still here.
impl<Eng> ::std::fmt::Debug for OwedJobEvents<Eng> {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("OwedJobEvents")
            .field("engine", &self.engine.upgrade().is_some())
            .field("region", &self.region)
            .finish()
    }
}

impl<Eng: Send + Sync + 'static> ::service_common::due_queue_deliveries::OwedDeliveries
    for OwedJobEvents<Eng>
{
    /// Materialise what this store's clock has already made due and hand over what those
    /// moves owe: the same three steps every reporting door of this service applies, in the
    /// same order, with no store guard held across either in-process call.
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
            // A job's run is owed from the instant it leaves its queue's backlog, so the
            // runs the clock has already made due are made BEFORE what is due is
            // materialised — otherwise a hand-over that found both steps of one run due
            // would end a job whose outputs nothing had produced yet.
            super::run_due_job_runs(callback, &*engine, &self.region, None).await;
            state.lock().settle(SystemTime::now());
            super::publish_pending(callback, &*engine, &self.region).await;
        })
    }
}

/// Record, in the shared register, how this store hands over what its due moves owe.
///
/// Called from the one place every door that leaves this store owing a job transition
/// already goes through ([`super::drive_job_clock`]), and recorded under the one owner name,
/// so the register holds one record for this service however many calls are served. An
/// engine that vends no register records nothing, which is the position every read was in
/// before the register existed.
pub(super) fn record_owed_job_events<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    region: &str,
) {
    if let Some(register) =
        ::service_common::due_queue_deliveries::DueQueueDeliveries::of(&**engine)
    {
        register.owing(
            OWED_DELIVERIES_OWNER,
            Arc::new(OwedJobEvents {
                engine: Arc::downgrade(engine),
                region: region.to_string(),
            }),
        );
    }
}
