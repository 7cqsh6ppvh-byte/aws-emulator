// SPDX-License-Identifier: CC0-1.0

//! The settlement of the asynchronous moves this service's clock owes its
//! records: which of them are still owed at an instant, and the wait a REPORTING
//! call makes so that the first read FOLLOWING the call that accepted a move
//! answers from the settled record.
//!
//! Every asynchronous move of this service is recorded the same way: the call
//! that accepts it writes the transient status onto the record together with the
//! instant the clock owes the next status at, and whichever later call finds that
//! instant passed materialises the move
//! ([`ComAmazonawsEksAwswesleyfrontendState::materialize_due_transitions`]). What
//! this module adds is the OTHER half of that contract, for the calls that only
//! REPORT: Amazon EKS settles a cluster, a node group, an add-on, a certificate
//! authority or an update over minutes, and this emulator compresses that into one
//! span ([`CLUSTER_ACTIVATION_DELAY`] and its siblings), which is far shorter than
//! the interval any client polls at — so a reporting call that answers "not yet"
//! for a move already in flight costs that client a WHOLE poll interval per
//! transition, and a flow of four or five transitions costs it four or five.
//! Waiting the remaining part of the span out instead costs the client the span,
//! once.
//!
//! Only a move the clock ALREADY OWES is waited for, and only up to one span
//! ([`OWED_MOVE_SETTLEMENT_WINDOW`]): nothing here starts, skips or brings
//! forward a transition, and a move that is due further out than one span (a
//! subscription reaching the end of its term, say) is not waited for at all. The
//! accepting call's own response still reports the status the model requires of
//! it — `CreateCluster` answers `CREATING`, `DeleteCluster` answers `DELETING`,
//! `CreateCertificateAuthority` answers `NOT_USED` — because that answer is built
//! from the record the call itself wrote, and a call that MUTATES does not wait
//! either, so every state gate this service judges a mutation by (a cluster that
//! is not `ACTIVE` yet, a resource already being deleted, a cluster that is
//! already taking an update) still sees the transient record a caller acting
//! straight after the accepting call left behind.

use super::*;

/// How far ahead a reporting call waits for the moves this service's clock
/// already owes.
///
/// It is the LONGEST span this service owes any of its records
/// ([`CLUSTER_DELETION_DELAY`], which is also [`NODEGROUP_DELETION_DELAY`] and
/// [`FARGATE_PROFILE_DELETION_DELAY`]), so one reporting call settles whatever is
/// in flight whichever resource it is about, and nothing that is NOT a compressed
/// transition of this service — a term, a validity period, a window measured in
/// days — is ever inside it.
pub const OWED_MOVE_SETTLEMENT_WINDOW: Duration = CLUSTER_DELETION_DELAY;

/// WHICH of the moves this service's clock owes a reporting call waits out.
///
/// Every one of them is MATERIALISED by whichever call finds its instant passed, whatever
/// this says: what it decides is only whether a call that arrives BEFORE that instant waits
/// for it rather than answering the record as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitsFor {
    /// Every move inside the window.
    EveryOwedMove,
    /// Every move but the completion of an update running on a cluster.
    ///
    /// What the read is ABOUT decides this. Amazon EKS states the status a cluster carries
    /// while an update runs as a status its clients read — `UpdateClusterConfig`: "Cluster
    /// updates are asynchronous... During an update, the cluster status moves to UPDATING...
    /// When the update is complete... the cluster status moves to Active" — so for a read of
    /// the CLUSTER that transient status IS the answer, and waiting the span out would hide a
    /// documented status from every client that polls for it. A read of the UPDATE itself, or
    /// of the resource its completion writes, is a read about the completion and waits for it
    /// as before.
    EveryMoveButAClusterUpdate,
}

impl ComAmazonawsEksAwswesleyfrontendState {
    /// The latest instant within `window` of `now` at which a move this store
    /// already owes one of its records falls due, or `None` when it owes no move
    /// inside that window.
    ///
    /// The instants are the ones
    /// [`Self::materialize_due_transitions`] materialises on — the same fields,
    /// read rather than written — so a caller that waits for this answer and then
    /// materialises has nothing left owed inside the window. An instant that has
    /// already passed is not reported: it needs no waiting, because materialising
    /// is all it is owed.
    pub fn owed_moves_settle_by(
        &self,
        now: SystemTime,
        window: Duration,
        waits_for: WaitsFor,
    ) -> Option<SystemTime> {
        let horizon = now.checked_add(window)?;
        let mut latest: Option<SystemTime> = None;
        let mut owed = |due: Option<SystemTime>| {
            if let Some(due) = due.filter(|due| *due > now && *due <= horizon) {
                latest = Some(latest.map_or(due, |held: SystemTime| held.max(due)));
            }
        };
        // The accepted cluster deletions the clock has still to finish.
        for due in self.cluster_deletions.values() {
            owed(Some(*due));
        }
        for cluster in self.clusters.values() {
            owed(cluster.active_at);
            owed(cluster.activation_expires_at);
            if waits_for == WaitsFor::EveryOwedMove {
                for update in cluster.updates.values() {
                    owed(update.succeeds_at);
                }
            }
            for config in cluster.identity_provider_configs.values() {
                owed(config.active_at);
            }
            for authority in cluster.certificate_authorities.values() {
                owed(authority.distribution_complete_at);
            }
            if let Some(refresh) = cluster.insights_refresh.as_ref() {
                owed(refresh.completes_at);
            }
        }
        for nodegroup in self.nodegroups.values() {
            owed(nodegroup.active_at);
            owed(nodegroup.removed_at);
        }
        for profile in self.fargate_profiles.values() {
            owed(profile.active_at);
            owed(profile.removed_at);
        }
        for addon in self.addons.values() {
            owed(addon.active_at);
            owed(addon.removed_at);
        }
        for capability in self.capabilities.values() {
            owed(capability.active_at);
        }
        for subscription in self.eks_anywhere_subscriptions.values() {
            owed(subscription.active_at);
            owed(subscription.removed_at);
        }
        latest
    }
}

/// How many calls may be WAITING out an owed move at the same time.
///
/// The wait parks one thread of the blocking pool for at most one span, so it is a
/// resource a caller could otherwise grow without bound: this is the ceiling on it.
/// A call that finds every permit taken does not queue behind them — it materialises
/// what is already due and answers at once, which is exactly what every call of this
/// service did before this wait existed, so the ceiling costs a client the poll
/// interval it used to cost and never a response. The number is CHOSEN: a wait is
/// this emulator finishing one compressed span rather than work of its own, and the
/// handful of clients a developer's machine runs are nowhere near it.
const CONCURRENT_SETTLEMENT_WAITS: usize = 32;

/// The permits [`CONCURRENT_SETTLEMENT_WAITS`] hands out, shared by every call of
/// this service in this process.
fn settlement_waits() -> &'static ::std::sync::Arc<::tokio::sync::Semaphore> {
    static WAITS: ::std::sync::OnceLock<::std::sync::Arc<::tokio::sync::Semaphore>> =
        ::std::sync::OnceLock::new();
    WAITS.get_or_init(|| {
        ::std::sync::Arc::new(::tokio::sync::Semaphore::new(CONCURRENT_SETTLEMENT_WAITS))
    })
}

/// Wait out the moves this service's clock owes within one span and materialise
/// them, so the call that follows this one in the same request answers from the
/// settled record.
///
/// This is what a REPORTING call of this service does before it reads: it is
/// handed the shared engine, so it reaches the same store every handler reads
/// (never a store of its own). A call that finds nothing owed inside the window
/// returns without waiting and without writing, which is every call made once the
/// store has settled.
///
/// The store is never held across the wait: the due instant is read under the
/// lock, the lock is dropped, the clock is waited out, and the moves that are then
/// due are materialised under a fresh lock. Any other call that runs meanwhile
/// materialises exactly the same moves at exactly the same instants, so two
/// callers cannot disagree about when a record moved.
///
/// The wait is BOUNDED three ways. It is never longer than one span
/// ([`OWED_MOVE_SETTLEMENT_WINDOW`]), and the span is this service's own rather than
/// anything a caller asks for. At most [`CONCURRENT_SETTLEMENT_WAITS`] of them run at
/// once, with the permit held by the thread that waits — not by the request that is
/// awaiting it — so a caller that goes away cannot leave the pool oversubscribed. And
/// it is taken on the blocking pool rather than on a timer, because this service is
/// mounted under runtimes built for many different jobs — a request-serving one, and
/// the plain ones its own tests and the assembled emulator's build — and a timer is a
/// runtime FEATURE those runtimes need not have, while the blocking pool is part of
/// every runtime that can run this service at all. The async worker is released for
/// the whole wait either way, so nothing of the runtime is blocked: a shutdown, a
/// health check and this request's own cancellation all still land.
pub async fn settle_owed_moves<Eng: Send + Sync + 'static>(engine: &Eng, waits_for: WaitsFor) {
    let Some(store) = service_state(engine) else {
        return;
    };
    let settles_by = {
        let guard = store.lock();
        guard.owed_moves_settle_by(SystemTime::now(), OWED_MOVE_SETTLEMENT_WINDOW, waits_for)
    };
    let Some(settles_by) = settles_by else {
        return;
    };
    if let Ok(remaining) = settles_by.duration_since(SystemTime::now()) {
        // One permit per waiting call, taken WITHOUT queueing: a call that finds the
        // ceiling reached materialises what is already due and answers.
        if let Ok(permit) = ::std::sync::Arc::clone(settlement_waits()).try_acquire_owned() {
            let remaining = remaining.min(OWED_MOVE_SETTLEMENT_WINDOW);
            // A failed join leaves the moves unmaterialised for this call, which the
            // next one materialises: the instants they are owed at are on the records.
            let _ = ::tokio::task::spawn_blocking(move || {
                // Held here, so the permit is given back when the WAIT ends rather
                // than when the request that asked for it does.
                let _permit = permit;
                ::std::thread::sleep(remaining);
            })
            .await;
        }
    }
    let mut guard = store.lock();
    guard.materialize_due_transitions(SystemTime::now());
}
