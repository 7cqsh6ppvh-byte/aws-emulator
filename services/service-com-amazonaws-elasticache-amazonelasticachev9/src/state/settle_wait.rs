// SPDX-License-Identifier: CC0-1.0

//! What a REPORTING operation answers while the clock still owes a change it has
//! already scheduled: the state the clock owes the records at the instant the
//! report answers.
//!
//! Every transient status this service reports — a cluster `creating`, a snapshot
//! `creating` or `deleting`, a replication group `modifying`, a user group
//! `modifying` — is held for the span the clock owes that change
//! ([`CLUSTER_TRANSITION`]), stored as the due instant on the record. The call that
//! STARTS the work answers with the transient status, and so does every MUTATING
//! call made while that change is still outstanding: the span out-lasts the next
//! request, which is what keeps every lifecycle state gate of this service
//! reachable.
//!
//! A REPORT is the caller that is asking what the state IS, and a client waits for
//! a lifecycle status by polling the matching report on an interval of its own —
//! tens of seconds, for a service whose real transitions take minutes. A report
//! that answered the transient status while the change it is waiting for was
//! already scheduled would therefore cost that client a WHOLE polling interval per
//! transition, and a flow chaining several of them would never converge, however
//! short the span is. So a report answers once the outstanding change has fallen
//! due: [`settled_report_instant`] is the instant it reports at, and ONE read past
//! a mutating call observes the settled state. The wait is bounded by the span
//! itself ([`REPORT_SETTLE_WAIT`]) because the only change a report waits for is
//! one the clock has already made due within it, and by a ceiling on how many
//! reports wait at once ([`CONCURRENT_SETTLE_WAITS`]); a change due beyond that
//! span — a record held in its transient phase — is not waited for at all, and the
//! report answers from the record as it stands.
//!
//! What a report WRITES is unchanged: the change the clock had ALREADY made due at
//! the instant it answers, materialised by the settling pass each reporting
//! operation runs over the records it reads, so the state it reports is the state
//! the clock owed whether or not anybody had called. [`rbac_change_due`] is the
//! cheap question that pass is guarded by on the hot path (a RESP session, which is
//! judged against the membership of the moment and waits for nothing), and
//! [`owed_change_due_within`] the one the wait above is decided by.
//!
//! [`rbac_change_due`]: ComAmazonawsElasticacheAmazonelasticachev9State::rbac_change_due
//! [`owed_change_due_within`]:
//!     ComAmazonawsElasticacheAmazonelasticachev9State::owed_change_due_within

use std::time::{Duration, SystemTime};

use super::*;

/// The longest a report waits for a change the clock has already scheduled.
///
/// The span a transition of this service is owed after ([`CLUSTER_TRANSITION`]) is
/// also the longest one can still be outstanding when a report arrives, so a wait
/// bounded by it covers every change the clock really owes and nothing else: a due
/// instant further out than this is one a caller has moved out of reach, and is
/// reported, not waited for.
pub const REPORT_SETTLE_WAIT: Duration = CLUSTER_TRANSITION;

/// How far PAST the due instant a report looks, so the settling pass that follows
/// the wait is on the settled side of that instant however coarse the host's timer
/// is.
const PAST_DUE: Duration = Duration::from_millis(10);

/// How many reports may be WAITING an owed change out at the same time.
///
/// A wait parks one thread of the blocking pool for at most one span, so it is a
/// resource a caller could otherwise grow without bound: this is the ceiling on it.
/// A report that finds every permit taken does not queue behind them — it answers
/// at once with the records as they stand, which is exactly what every report of
/// this service did before this wait existed, so the ceiling costs a client the
/// poll interval it used to cost and never a response. The number is CHOSEN: a wait
/// is this emulator finishing one compressed span rather than work of its own, and
/// the handful of clients a developer's machine runs are nowhere near it.
const CONCURRENT_SETTLE_WAITS: usize = 32;

/// The permits [`CONCURRENT_SETTLE_WAITS`] hands out, shared by every call of this
/// service in this process.
fn settle_waits() -> &'static ::std::sync::Arc<::tokio::sync::Semaphore> {
    static WAITS: ::std::sync::OnceLock<::std::sync::Arc<::tokio::sync::Semaphore>> =
        ::std::sync::OnceLock::new();
    WAITS.get_or_init(|| {
        ::std::sync::Arc::new(::tokio::sync::Semaphore::new(CONCURRENT_SETTLE_WAITS))
    })
}

impl ComAmazonawsElasticacheAmazonelasticachev9State {
    /// Whether the clock owes an RBAC record — a user or a user group — a change at `now`:
    /// a status transition it has reached, or a removal a delete made due.
    ///
    /// Read before settling them, so a caller that settles on a hot path (a RESP session,
    /// which is judged against the membership of the moment) walks the maps only when there
    /// is something to carry through.
    pub fn rbac_change_due(&self, now: SystemTime) -> bool {
        let user_due = self.users.values().any(|user| {
            user.pending_status
                .as_ref()
                .is_some_and(|pending| now >= pending.due)
                || user.pending_removal.is_some_and(|due| now >= due)
        });
        user_due
            || self.user_groups.values().any(|group| {
                group
                    .pending_status
                    .as_ref()
                    .is_some_and(|pending| now >= pending.due)
                    || group.pending_removal.is_some_and(|due| now >= due)
            })
    }

    /// The LAST instant within `within` of `now` at which the clock owes any
    /// resource of this store a change — a status transition, or the removal a
    /// delete began — that is not due at `now` yet; `None` when it owes none.
    ///
    /// The last rather than the first, so ONE report converges on everything the
    /// clock owes inside the span rather than answering between two of them: a
    /// client that starts work on two resources and then reads would otherwise be
    /// answered while the second was still outstanding, and pay a second poll for
    /// it. Both are bounded by the span itself, so the later instant costs the
    /// report no more than the span.
    ///
    /// This is the ONE statement of which instants a change this service schedules
    /// can be owed at, so the report that waits for one
    /// ([`settled_report_instant`]) and the passes that materialise them
    /// ([`Self::settle_all`], [`Self::settle_users`], [`Self::settle_user_groups`],
    /// [`Self::settle_replication_groups`],
    /// [`Self::settle_global_replication_groups`]) cannot disagree about what is
    /// outstanding. A change already due at `now` is not reported here: there is
    /// nothing to wait for, the settling pass carries it through.
    ///
    /// The sub-resource whose settlement needs an answer from ANOTHER service — a
    /// log delivery configuration, whose destination is Amazon CloudWatch Logs's to
    /// confirm ([`log_delivery::settle_log_delivery`]) — is not counted: it is
    /// resolved by its own pass rather than by the clock alone.
    pub fn owed_change_due_within(
        &self,
        now: SystemTime,
        within: Duration,
    ) -> Option<SystemTime> {
        let horizon = now + within;
        let mut last: Option<SystemTime> = None;
        let mut consider = |due: Option<SystemTime>| {
            if let Some(due) = due.filter(|due| *due > now && *due <= horizon) {
                if last.is_none_or(|best| due > best) {
                    last = Some(due);
                }
            }
        };
        let status_due = |pending: Option<&PendingTransition>| pending.map(|pending| pending.due);
        for cluster in self.cache_clusters.values() {
            consider(status_due(cluster.pending_status.as_ref()));
            consider(cluster.pending_removal);
        }
        for group in self.replication_groups.values() {
            consider(status_due(group.pending_status.as_ref()));
            consider(group.pending_removal);
        }
        for group in self.global_replication_groups.values() {
            consider(status_due(group.pending_status.as_ref()));
        }
        for cache in self.serverless_caches.values() {
            consider(status_due(cache.pending_status.as_ref()));
            consider(cache.pending_deletion);
            for integration in &cache.integrations {
                consider(status_due(integration.pending_status.as_ref()));
            }
        }
        for snapshot in self.snapshots.values() {
            consider(status_due(snapshot.pending_status.as_ref()));
            consider(snapshot.pending_removal);
        }
        for snapshot in self.serverless_cache_snapshots.values() {
            consider(status_due(snapshot.pending_status.as_ref()));
            consider(snapshot.pending_removal);
        }
        for user in self.users.values() {
            consider(status_due(user.pending_status.as_ref()));
            consider(user.pending_removal);
        }
        for group in self.user_groups.values() {
            consider(status_due(group.pending_status.as_ref()));
            consider(group.pending_removal);
        }
        for action in self.update_actions.values() {
            consider(status_due(action.pending_status.as_ref()));
        }
        for reservation in self.reserved_cache_nodes.values() {
            consider(status_due(reservation.pending_state.as_ref()));
        }
        last
    }
}

/// The instant a REPORT of this service answers at: now, once the change the clock
/// had already scheduled within the span has fallen due.
///
/// Every reporting operation takes its instant from here instead of reading the
/// clock directly, so a client that polls a lifecycle status observes the settled
/// state on the read that FOLLOWS the mutating call rather than on the one after
/// its own polling interval — see this module's header. A report with nothing
/// outstanding waits for nothing at all, which is every report made once the store
/// has settled.
///
/// The store is never held across the wait: the due instant is read under the lock,
/// the lock is dropped, and the clock is waited out with nothing of this service
/// locked, so the settling pass the caller then runs materialises exactly what the
/// clock owed at the instant answered here.
///
/// The wait is BOUNDED three ways. It is never longer than one span
/// ([`REPORT_SETTLE_WAIT`]), and the span is this service's own rather than anything
/// a caller asks for. At most [`CONCURRENT_SETTLE_WAITS`] of them run at once, with
/// the permit held by the thread that waits — not by the request awaiting it — so a
/// caller that goes away cannot leave the pool oversubscribed. And it is taken on
/// the blocking pool rather than on a timer, because this service is mounted under
/// runtimes built for many different jobs — a request-serving one, and the plain
/// ones its own tests and the assembled emulator's harnesses build — and a timer is
/// a runtime FEATURE those runtimes need not have, while the blocking pool is part
/// of every runtime that can run this service at all. The async worker is released
/// for the whole wait either way, so nothing of the runtime is blocked: a shutdown,
/// a health check and this request's own cancellation all still land.
pub async fn settled_report_instant(
    state: &::engine::ServiceState<ComAmazonawsElasticacheAmazonelasticachev9State>,
) -> SystemTime {
    let now = SystemTime::now();
    let due = state.lock().owed_change_due_within(now, REPORT_SETTLE_WAIT);
    let Some(remaining) = due.and_then(|due| due.duration_since(now).ok()) else {
        return now;
    };
    // One permit per waiting report, taken WITHOUT queueing: a report that finds the
    // ceiling reached answers from the records as they stand.
    if let Ok(permit) = ::std::sync::Arc::clone(settle_waits()).try_acquire_owned() {
        let wait = (remaining + PAST_DUE).min(REPORT_SETTLE_WAIT + PAST_DUE);
        // A failed join leaves the change outstanding for this report, which the next
        // call carries through: the instant it is owed at stays on the record.
        let _ = ::tokio::task::spawn_blocking(move || {
            // Held here, so the permit is given back when the WAIT ends rather than
            // when the request that asked for it does.
            let _permit = permit;
            ::std::thread::sleep(wait);
        })
        .await;
    }
    SystemTime::now()
}
