// SPDX-License-Identifier: CC0-1.0

//! Whether the pollers the mappings of this store ASK FOR are running.
//!
//! "When true, the event source mapping is active. When false, Lambda pauses polling and
//! invocation" (`CreateEventSourceMapping$Enabled`), and a mapping's `State` is which of the
//! two it is in — so a mapping a client is told is `Enabled` is one that READS from its source
//! and hands what it reads to its function. That reading is done by a background task per
//! mapping, claimed once so two tasks never read one mapping (the store carries that claim):
//! the task stands down as soon as its mapping stops wanting to be polled, and its claim goes
//! back with it — so a mapping that HAS no task is a mapping nothing polls, whatever its
//! `State` says.
//!
//! Which is why arming a poller cannot belong to the call that made the mapping alone. A task
//! that ends for any other reason — a pass that fails on its way out, a create served where
//! there was no runtime to spawn onto — leaves the mapping reporting `Enabled` with nothing
//! reading its source and no call that would ever bring it back: the inert trigger a client
//! cannot tell from a working one. So the operations that create or change a mapping arm the
//! mappings of the store ([`arm_mapping_pollers`]) and the ones that REPORT mappings arm
//! exactly the mappings they reported ([`arm_reported_mapping_pollers`]) — a call reaches the
//! data plane of the resources it is about and of no others — and the state a mapping reports
//! is never a state its own data plane is not in.
//!
//! What either does is owed by the mappings themselves at the instant it runs rather than by
//! the call that happened to arrive, and nothing a caller is answered turns on it: a mapping
//! that is paused or being deleted is armed by neither, a mapping already being polled keeps
//! the one task it has, and a mapping whose function cannot be invoked yet is polled as soon as
//! it can be. Each reader decides for itself whether a mapping's own source is one it reads, so
//! a mapping is armed by exactly one of them.
//!
//! Those two are not enough on their own, because between them they only arm a mapping when a
//! call of THIS service arrives, and the client that wires an event source to a function then
//! watches what the DELIVERY did — the queue the handler writes to, the table it wrote a row
//! in — making no call of this service at all while it does. So a poll loop that ends by
//! PANICKING inside one of its passes would leave its mapping reporting `Enabled` with nothing
//! reading its source for as long as that client watches, which is the inert trigger this
//! module exists to rule out. A poller is therefore SUPERVISED ([`spawn_supervised_poller`]):
//! its loop runs in a task of its own, and a replacement is stood up for the mapping when that
//! task ends any way other than by standing the poller down.

use ::std::sync::Arc;
use ::std::time::Duration;

use super::event_source_poller::PollerClaim;
use super::ComAmazonawsLambdaAwsgirapiserviceState;

/// How long after a poll loop ended badly the replacement poller is stood up.
///
/// The cadence a poller keeps anyway ([`super::sqs_poller::POLL_INTERVAL`] is the same span),
/// so a mapping whose every pass ends badly is read no more often than one whose passes
/// succeed: the replacement is a poller standing in for the one that ended, not a retry loop.
const REPLACEMENT_PAUSE: Duration = Duration::from_millis(500);

/// Run the poll loop `poll` of the mapping `uuid` names on `runtime`, and stand a replacement
/// poller up for as long as that loop ends any way other than by standing down.
///
/// The CALLER has already taken the mapping's one poller claim
/// ([`ComAmazonawsLambdaAwsgirapiserviceState::claim_event_source_poller`]), which is what
/// keeps two pollers off one mapping; this hands that claim to the loop, which releases it in
/// the critical section that decided the mapping no longer wants polling. A loop that instead
/// ends by panicking gives the claim back through its `Drop` ([`PollerClaim`]) — so the claim is
/// free either way, and WHICH of the two happened is what the loop's own task reports: a task
/// that returned stood the poller down and this ends with it, and a task that panicked left a
/// mapping that may still want polling, so the claim is taken again and the loop run afresh.
/// A loop the runtime CANCELLED is one this process is shutting down, and nothing is stood up
/// for it.
///
/// Every reader of an event source arms its pollers through this, so "a mapping reporting
/// `Enabled` is a mapping something is reading" holds whichever source the mapping names.
pub(super) fn spawn_supervised_poller<F, Fut>(
    runtime: &::tokio::runtime::Handle,
    state: ::engine::ServiceState<ComAmazonawsLambdaAwsgirapiserviceState>,
    uuid: String,
    poll: F,
) where
    F: Fn(PollerClaim) -> Fut + Send + 'static,
    Fut: ::std::future::Future<Output = ()> + Send + 'static,
{
    // The claim is built HERE and moved in, so a task the runtime drops before it runs gives
    // the claim back through its `Drop` instead of leaving it held by nobody.
    let mut claim = PollerClaim::new(&state, &uuid);
    runtime.spawn(async move {
        loop {
            match ::tokio::spawn(poll(claim)).await {
                // The loop stood its poller down: its mapping does not want polling, and the
                // claim went back inside the critical section that decided that.
                Ok(()) => return,
                Err(ended) if ended.is_cancelled() => return,
                Err(ended) => {
                    ::tracing::warn!(
                        mapping = %uuid,
                        detail = %ended,
                        "an event source mapping's poll loop ended badly; a replacement poller \
                         is being stood up for it"
                    );
                    ::tokio::time::sleep(REPLACEMENT_PAUSE).await;
                    // The claim the ended task gave back, taken again: a mapping another
                    // poller has since been armed for is that poller's, so this one ends.
                    if !state.lock().claim_event_source_poller(&uuid) {
                        return;
                    }
                    claim = PollerClaim::new(&state, &uuid);
                }
            }
        }
    });
}

/// Arm the poller of every mapping of `engine`'s store that wants one and has none running.
///
/// For the operations that CREATE or CHANGE a mapping, which is what the mappings of a store
/// were armed by before any of them could be reported. Called AFTER the store's lock is
/// released — each reader takes it itself — and nothing waits for a poll: every poller runs on
/// its own clock.
pub fn arm_mapping_pollers<Eng: Send + Sync + 'static>(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    engine: &Arc<Eng>,
) {
    arm(ctx, engine, None);
}

/// Arm the pollers of exactly the mappings `reported` names, which are the ones the calling
/// operation has just REPORTED the state of.
///
/// Scoped to those: a call about one mapping (or about one PAGE of them) is no call about the
/// data plane of the mappings it did not report, so it arms none of them. Called AFTER the
/// store's lock is released, for the reason above.
pub fn arm_reported_mapping_pollers<Eng: Send + Sync + 'static>(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    engine: &Arc<Eng>,
    reported: &[String],
) {
    for uuid in reported {
        arm(ctx, engine, Some(uuid));
    }
}

/// The whole of both: the mapping `only` names when it names one, and every mapping of the
/// store when it names none.
///
/// Each reader is handed that same selection and starts a task for the mappings it reads which
/// want one and have none, so the selection is applied in ONE place rather than once per
/// reader.
fn arm<Eng: Send + Sync + 'static>(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    engine: &Arc<Eng>,
    only: Option<&str>,
) {
    super::sqs_poller::drive_sqs_pollers_of(ctx, engine, only);
    super::mq_poller::drive_mq_pollers_of(ctx, engine, only);
    super::kafka_poller::drive_kafka_pollers_of(ctx, engine, only);
    match only {
        // The reader of a SHARD source is armed per mapping, so a selection of one mapping is
        // that one call; a mapping whose source it does not read starts nothing.
        Some(uuid) => super::event_source_poller::drive_mapping(ctx, engine, uuid),
        None => {
            let Some(state) = super::service_state(&**engine) else {
                return;
            };
            let mappings: Vec<String> = {
                let store = state.lock();
                store.event_source_mappings.keys().cloned().collect()
            };
            for uuid in mappings {
                super::event_source_poller::drive_mapping(ctx, engine, &uuid);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ::std::sync::atomic::{AtomicUsize, Ordering};
    use ::std::sync::Arc;
    use ::std::time::{Duration, Instant};

    use super::{spawn_supervised_poller, PollerClaim};

    /// The mapping the rows below supervise a poller for. It is a key alone here: what the
    /// supervisor decides turns on how the loop ENDED and on the mapping's poller claim, which
    /// is why a store holding no mapping of that id shows it just as well.
    const UUID: &str = "11111111-2222-3333-4444-555555555555";

    /// How long a row waits for the supervisor's own work, and how often it looks: a CONDITION
    /// is waited for, so a loaded host delays a row instead of failing it.
    const WATCH: Duration = Duration::from_secs(30);
    /// See [`WATCH`].
    const LOOK_AGAIN: Duration = Duration::from_millis(25);

    /// Whether the poller claim of [`UUID`] is taken in `state` right now.
    fn claim_is_taken(
        state: &::engine::ServiceState<super::ComAmazonawsLambdaAwsgirapiserviceState>,
    ) -> bool {
        let mut store = state.lock();
        // The probe takes the claim to find out whether it was free, and gives back exactly
        // what it took.
        let was_free = store.claim_event_source_poller(UUID);
        if was_free {
            store.release_event_source_poller(UUID);
        }
        !was_free
    }

    /// Wait until `condition` holds, or fail the row saying what it was waiting for.
    async fn until(case: &str, waiting_for: &str, mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + WATCH;
        while !condition() {
            assert!(
                Instant::now() < deadline,
                "case {case:?}: waited for {waiting_for} and it never happened"
            );
            ::tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// RULE: a mapping reporting `Enabled` is one something reads, so a poll loop that ends by
    /// PANICKING is replaced — the claim its task gave back is taken again and the loop runs
    /// afresh — while one that stands its poller DOWN is the end of that mapping's polling and
    /// leaves the claim free.
    ///
    /// The rows differ along how the supervised loop ends, which is what the rule generalises
    /// over: a loop that panics on its first run and stands down on the next, and one that
    /// stands down straight away.
    #[tokio::test]
    async fn a_poll_loop_that_ended_badly_is_replaced_and_one_that_stood_down_is_not() {
        // (case, how many runs of the loop panic before it stands down, how many runs the
        // supervisor must therefore make)
        let rows: &[(&str, usize, usize)] = &[
            ("a loop that stands down straight away", 0, 1),
            ("a loop that panics once, then stands down", 1, 2),
            ("a loop that panics twice, then stands down", 2, 3),
        ];
        for (case, panics, runs) in rows.iter().copied() {
            let engine = Arc::new(::engine::InMemoryEngine::new());
            let state = super::super::service_state(&*engine).expect("this engine's own store");
            // The caller takes the claim before it arms a poller, which is what this stands in
            // for.
            assert!(
                state.lock().claim_event_source_poller(UUID),
                "case {case:?}: the claim of a store that has armed nothing must be free"
            );
            let made = Arc::new(AtomicUsize::new(0));
            let counted = Arc::clone(&made);
            spawn_supervised_poller(
                &::tokio::runtime::Handle::current(),
                ::engine::ServiceState::clone(&state),
                UUID.to_string(),
                move |claim: PollerClaim| {
                    let counted = Arc::clone(&counted);
                    async move {
                        let mut claim = claim;
                        let run = counted.fetch_add(1, Ordering::SeqCst);
                        if run < panics {
                            panic!("a pass that ends badly");
                        }
                        // The stand-down a loop makes: the claim goes back inside the critical
                        // section that decided the mapping does not want polling.
                        let state = ::engine::ServiceState::clone(&claim.state);
                        let mut store = state.lock();
                        claim.release(&mut store);
                    }
                },
            );
            until(case, "every run of the supervised loop", || {
                made.load(Ordering::SeqCst) >= runs
            })
            .await;
            // And the poller that stood down is not replaced: the claim stays free, which is
            // what lets a later call arm a poller for a mapping that wants one again.
            until(case, "the claim of the poller that stood down", || {
                !claim_is_taken(&state)
            })
            .await;
            ::tokio::time::sleep(super::REPLACEMENT_PAUSE * 2).await;
            assert_eq!(
                made.load(Ordering::SeqCst),
                runs,
                "case {case:?}: the loop must be run {runs} time(s) and no more"
            );
            assert!(
                !claim_is_taken(&state),
                "case {case:?}: a poller that stood down must leave its claim free"
            );
        }
    }
}
