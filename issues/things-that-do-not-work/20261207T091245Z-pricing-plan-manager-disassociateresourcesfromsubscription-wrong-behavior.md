Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 2873291a441e170af173eaa935bd1dfbaa5215fb

# The resource-removal write is dated and the store advanced by a clock read taken BEFORE the store guard, unlike its sibling writer

_Filed: 2026-12-07T09:12:45Z_
_Operation: DisassociateResourcesFromSubscription | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `2873291a441e170af173eaa935bd1dfbaa5215fb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DisassociateResourcesFromSubscription` reads the clock, and only then asks for the store guard; the instant it read before the wait is then used for all three time-dependent things the call does: bringing the store up to the clock (`apply_due_changes`), stamping `updatedAt`/the revision the ETag publishes, and computing the instant at which the change it starts is due to have taken effect (`begin_sync` -> `sync_completes_at = now + SYNC_SPAN_MILLIS`).

Its direct sibling `AssociateResourcesToSubscription` — the same rule, the same record, the same `begin_sync` write — takes the guard FIRST and reads the clock inside it, and says in so many words why: the change a call starts must be "owed its span from the state it lands in rather than from an instant the gate has since left behind". `CreateSubscription` does the same and states the same rule, and the crate's own integration suite states it as a general rule in its title line: "A write is dated by a clock read taken INSIDE the guard that performs it."

Acquiring the guard is a blocking wait of unbounded length (the crate's own test harness holds that guard across a whole call, by design), so on this path:

* the record is stamped with an instant that precedes the guard the write landed in — the exact condition the suite asserts against for the other two writers;
* `apply_due_changes` is handed an instant older than the moment the store was actually taken, so a scheduled change that fell due during the wait is not materialised before this call weighs the record's status, `If-Match` and pending change, and the call's refusal/acceptance is decided against a store the handler knows to be behind the clock;
* once the wait exceeds `SYNC_SPAN_MILLIS`, `sync_completes_at` is already in the past at the moment it is stored, so the `SYNC_IN_PROGRESS` status this handler's own comment promises ("the subscription reports the status of a change that is being applied until the clock says the change has taken effect") is over before it is published.

The same clock-before-guard shape is in `ApprovePaidSubscription` (:185-187), `CancelSubscription` (:192-194), `CancelSubscriptionChange` (:188-190) and `UpdateSubscription` (:198-200); this operation is the one whose sibling does it the other way for the identical write, which is why it is named here.

## Evidence

The rule, as the sibling writer states and implements it — services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager/src/ops/associate_resources_to_subscription.rs:264-271:
```
        let mut store = state.lock();
        // Up to the clock first, exactly as the read above was: a change that fell due
        // while the gate ran has happened, with or without this call. The instant is read
        // HERE and is the one the write below is dated by, so the change this call starts
        // is owed its span from the state it lands in rather than from an instant the gate
        // has since left behind.
        let applied_at = crate::state::now();
        store.apply_due_changes(applied_at);
```
…and the same crate's test suite stating it without qualification — tests/all/a_write_is_dated_inside_its_own_guard.rs:3 and :13-17:
```
//! A write is dated by a clock read taken INSIDE the guard that performs it.
...
//! Observable without a wall-clock assertion: a writer cannot store anything until it holds
//! that guard, so a caller that HOLDS that guard while the call runs — and lets the
//! clock move on before releasing it — fixes an instant that precedes every instant the
//! write may carry. A record dated before that instant was dated by a clock read the call
//! had already left behind.
```

The handler under review does the opposite — src/ops/disassociate_resources_from_subscription.rs:220-222:
```
        let now = crate::state::now();
        let mut store = state.lock();
        store.apply_due_changes(now);
```
and that pre-guard instant is what dates the write and sizes the sync span — src/ops/disassociate_resources_from_subscription.rs:262-265:
```
        if retained != record.resource_arns {
            record.resource_arns = retained;
            record.begin_sync(now);
        }
```
with src/state.rs:493-497:
```
    pub fn begin_sync(&mut self, now: DateTime) {
        self.status = Status::SyncInProgress;
        self.sync_completes_at = Some(instant_after_millis(now, SYNC_SPAN_MILLIS));
        self.touch(now);
    }
```
and the span it is measured against, src/state.rs:424: `pub const SYNC_SPAN_MILLIS: i64 = 3_000;`

No comment in this handler (its header runs src/ops/disassociate_resources_from_subscription.rs:170-189 and explains only why the eligibility gate is not asked) gives a reason for reading the clock outside the guard, and no test pins the pre-guard instant: tests/all/a_write_is_dated_inside_its_own_guard.rs only drives `CreateSubscription` and `AssociateResourcesToSubscription` (rows() at :161-227), so this operation is simply not covered by the suite that states the rule. tests/all/disassociate_no_op_removal.rs covers the no-op/refusal arms of this handler and asserts nothing about which instant the write is dated by.

## Steps to Reproduce

1. Create a CloudFront-family subscription covering a distribution, a web ACL and a hosted zone, and let it settle to ACTIVE.
2. Reuse the harness of tests/all/a_write_is_dated_inside_its_own_guard.rs (`write_while_the_store_is_held`, :94-130), but with operation = "DisassociateResourcesFromSubscription" and a body removing the hosted zone: take `engine.state::<ServiceState>().lock()` first, spawn the call, poll until the clock has moved CLOCK_GAP_MILLIS past the instant the call started, then drop the guard.
3. Compare the answer's `updatedAt` with `released_at` — the last instant observed while the store was still held. The same assertion the suite makes for the other two writers (`updated_at >= released_at`, :289-293) fails here, because the write was dated by `now` read at src/ops/disassociate_resources_from_subscription.rs:220, before the guard at :221.
4. Widen the held-guard gap past SYNC_SPAN_MILLIS (3_000 ms) and repeat: the answer still reports SYNC_IN_PROGRESS, but `sync_completes_at` was stored as `now + 3_000 ms`, already in the past, so the very next GetSubscription reports ACTIVE — the transient status the handler's comment at :252-256 promises is never observable.
5. Contrast with the same scenario driven through AssociateResourcesToSubscription, which reads its instant at src/ops/associate_resources_to_subscription.rs:270, inside the guard, and passes both checks.
