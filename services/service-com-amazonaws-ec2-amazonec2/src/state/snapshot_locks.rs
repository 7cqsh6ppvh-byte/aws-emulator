// SPDX-License-Identifier: CC0-1.0

//! The LOCK one EBS snapshot of the account is held by: what a lock is stored as, the state
//! the CLOCK moves it through, and the two writers a lock enters and leaves the store by.
//!
//! "Locks an Amazon EBS snapshot in either governance or compliance mode to protect it
//! against accidental or malicious deletions for a specific duration. A locked snapshot can't
//! be deleted" (`LockSnapshot`): a lock is a record OF a snapshot rather than a resource of
//! its own, so it lives in its own store keyed by `SnapshotId`
//! ([`ComAmazonawsEc2Amazonec2State::snapshot_locks`]) and goes with the snapshot it belongs
//! to. At most one lock per snapshot, so the store is bounded by the snapshot store
//! ([`super::MAX_STORED_SNAPSHOTS`]) and carries no caller-chosen bytes of its own: a lock
//! holds one word out of a modelled enum, two numbers the model bounds and the instants they
//! fix.
//!
//! The `LockState` is NOT stored. "compliance-cooloff - the snapshot has been locked in
//! compliance mode but it is still within the cooling-off period", "compliance - the snapshot
//! is locked in compliance mode and the cooling-off period has expired", "expired - the
//! snapshot was locked but the lock duration has expired" (`LockState`): all three are facts
//! of the lock's AGE, so [`SnapshotLockRecord::lock_state_at`] derives them from the instants
//! the lock was created with. A read therefore observes the move the clock already owed
//! without writing anything, and two readers cannot report two different states for one lock.
//!
//! Those instants are WALL-CLOCK ([`SystemTime`]) rather than monotonic, unlike the
//! clock-owed moves of the resources in [`super::snapshots`]: a lock's expiry is an instant
//! the CALLER named ("the date and time at which the snapshot lock is to automatically
//! expire", `LockSnapshotRequest$ExpirationDate`) or a documented number of days from when
//! the lock duration started, and both are reported back to the caller as timestamps — so the
//! comparison that decides the state has to be made against the same clock the value is
//! stated in.

use std::time::{Duration, SystemTime};

use crate::ops::types::LockedSnapshotsInfo;
use crate::scaffolded::Scaffolded;

use super::{system_time_to_date_time, ComAmazonawsEc2Amazonec2State};

/// "governance - locks the snapshot in governance mode" (`LockSnapshotRequest$LockMode`), as
/// the modelled `LockMode` enum spells it
/// (`smithy_query(query="shape",shape="LockMode")`): the mode whose lock a user with the
/// right permissions can take off again.
pub const LOCK_MODE_GOVERNANCE: &str = "governance";

/// "compliance - locks the snapshot in compliance mode" (`LockSnapshotRequest$LockMode`), the
/// other member of the same modelled enum: the mode whose lock cannot be taken off once its
/// cooling-off period has passed.
pub const LOCK_MODE_COMPLIANCE: &str = "compliance";

/// "governance - the snapshot is locked in governance mode" (`LockState`), as the modelled
/// `LockState` enum spells it (`smithy_query(query="shape",shape="LockState")`).
pub const LOCK_STATE_GOVERNANCE: &str = "governance";

/// "compliance - the snapshot is locked in compliance mode and the cooling-off period has
/// expired" (`LockState`).
pub const LOCK_STATE_COMPLIANCE: &str = "compliance";

/// "compliance-cooloff - the snapshot has been locked in compliance mode but it is still
/// within the cooling-off period" (`LockState`).
pub const LOCK_STATE_COMPLIANCE_COOLOFF: &str = "compliance-cooloff";

/// "expired - the snapshot was locked but the lock duration has expired" (`LockState`): the
/// state the CLOCK moves every lock to, whichever mode it was taken in.
pub const LOCK_STATE_EXPIRED: &str = "expired";

/// How many hours one cooling-off period hour is, for the period the request states in hours
/// ("the cooling-off period … in hours", `LockSnapshotRequest$CoolOffPeriod`).
const SECONDS_PER_HOUR: u64 = 60 * 60;

/// How many seconds one lock-duration day is, for the duration the request states in days
/// ("the period of time for which to lock the snapshot, in days",
/// `LockSnapshotRequest$LockDuration`).
const SECONDS_PER_DAY: u64 = 24 * SECONDS_PER_HOUR;

/// EC2's error code for a snapshot the request asked to unlock that no lock holds:
/// `SnapshotLockNotFound`, EC2's own code for it ("Error codes", EC2 API Reference).
///
/// A lock is a record OF a snapshot, so "this snapshot is not locked" is a different answer
/// from "this snapshot does not exist" ([`super::INVALID_SNAPSHOT_ID_NOT_FOUND`]): a client
/// automating a lock lifecycle branches on this code to tell the two apart.
pub const SNAPSHOT_LOCK_NOT_FOUND: &str = "SnapshotLockNotFound";

/// Refuse an unlock of a snapshot no lock holds: HTTP 400 [`SNAPSHOT_LOCK_NOT_FOUND`].
///
/// EC2's sentence for this class names the snapshot the REQUEST asked about in single quotes
/// — `The specified snapshot '<id>' is not locked.`, the trailing full stop included — so the
/// one variable part is that id, held to the crate's one bound on an echoed caller value
/// ([`super::echoed_resource_id`]).
pub fn snapshot_lock_not_found<E>(snapshot_id: &str) -> Scaffolded<E> {
    Scaffolded::service_error(
        SNAPSHOT_LOCK_NOT_FOUND,
        400,
        format!(
            "The specified snapshot '{}' is not locked.",
            super::echoed_resource_id(snapshot_id)
        ),
    )
}

/// Refuse an unlock the lock's own mode does not allow: HTTP 400 `OperationNotPermitted`, the
/// code EC2 answers for an action the state of the resource forbids.
///
/// "If the snapshot is locked in compliance mode and the cooling-off period has lapsed, you
/// can only increase the lock duration or extend the lock expiration date" and "snapshots
/// locked in compliance mode can't be unlocked by any user" (`LockSnapshot`): the sentence
/// states that rule and names the snapshot the request asked about.
pub fn snapshot_lock_cannot_be_unlocked<E>(snapshot_id: &str) -> Scaffolded<E> {
    Scaffolded::operation_not_permitted(format!(
        "The snapshot {} is locked in compliance mode and its cooling-off period has \
         expired, so the lock cannot be removed.",
        super::echoed_resource_id(snapshot_id)
    ))
}

/// Refuse a MODIFICATION of a lock the lock's own state does not allow: HTTP 400
/// `OperationNotPermitted`.
///
/// "If the snapshot is locked in compliance mode and the cooling-off period has lapsed, you
/// can only increase the lock duration or extend the lock expiration date" (`LockSnapshot`):
/// a request that would shorten such a lock, or change the mode it was taken in, is refused
/// rather than served, and the sentence states that rule.
pub fn snapshot_lock_in_compliance_mode<E>(snapshot_id: &str) -> Scaffolded<E> {
    Scaffolded::operation_not_permitted(format!(
        "The snapshot {} is locked in compliance mode and its cooling-off period has \
         expired, so its lock duration can only be increased.",
        super::echoed_resource_id(snapshot_id)
    ))
}

/// EC2's error code for a delete of a snapshot a lock still holds: `SnapshotLocked`, EC2's own
/// code for it ("Error codes", EC2 API Reference).
///
/// A lock refusing a delete is its own class rather than the generic "this action is not
/// permitted": a client automating a lock lifecycle branches on this code to tell a snapshot it
/// has to unlock first from one it may never delete.
pub const SNAPSHOT_LOCKED: &str = "SnapshotLocked";

/// Refuse a delete of a snapshot a lock still holds: HTTP 400 [`SNAPSHOT_LOCKED`].
///
/// "A locked snapshot can't be deleted" (`LockSnapshot`) — the whole purpose of a lock. EC2's
/// sentence for this class names the snapshot the REQUEST asked to delete in single quotes and
/// states that it is locked, the trailing full stop included: `The snapshot '<id>' is locked.`,
/// whose one variable part is that id, held to the crate's one bound on an echoed caller value
/// ([`super::echoed_resource_id`]).
pub fn snapshot_lock_prevents_deletion<E>(snapshot_id: &str) -> Scaffolded<E> {
    Scaffolded::service_error(
        SNAPSHOT_LOCKED,
        400,
        format!(
            "The snapshot '{}' is locked.",
            super::echoed_resource_id(snapshot_id)
        ),
    )
}

/// EC2's sentence for a `LockSnapshot` that does not fix the lock's end with exactly ONE of the
/// two members that can fix it.
///
/// The whole text is FIXED — nothing in it comes from the request — and it states the WHOLE
/// rule, both halves of it: "You must specify either ExpirationDate or LockDuration in the
/// request, but not both.", the member names spelled as the model spells them and the trailing
/// full stop included. The rule is the one both members document ("you must specify either this
/// parameter or LockDuration, but not both", `LockSnapshotRequest$ExpirationDate`), and because
/// the sentence states it end to end it is the answer to EITHER violation: a request naming
/// BOTH (which EC2 classifies [`super::INVALID_REQUEST`]) and one naming NEITHER
/// ([`super::MISSING_PARAMETER`]) are told the same rule, and the CODE is what tells them apart.
pub const SNAPSHOT_LOCK_SPAN_MESSAGE: &str =
    "You must specify either ExpirationDate or LockDuration in the request, but not both.";

/// What one `LockSnapshot` asks for, after its own documented combination rules have been
/// read: the mode, and the instants the lock's duration and cooling-off period fix.
#[derive(Debug, Clone)]
pub struct SnapshotLockSpec {
    /// [`LOCK_MODE_GOVERNANCE`] or [`LOCK_MODE_COMPLIANCE`].
    pub lock_mode: String,
    /// "The period of time for which to lock the snapshot, in days"
    /// (`LockSnapshotRequest$LockDuration`), for a request that stated one; `None` for a
    /// request that named an expiration date instead.
    pub lock_duration: Option<i32>,
    /// "The date and time at which the snapshot lock is to automatically expire"
    /// (`LockSnapshotRequest$ExpirationDate`), for a request that named one.
    pub expiration_date: Option<SystemTime>,
    /// "The cooling-off period during which you can unlock the snapshot or modify the lock
    /// settings after locking the snapshot in compliance mode, in hours"
    /// (`LockSnapshotRequest$CoolOffPeriod`); `None` for a governance-mode lock and for a
    /// compliance-mode lock the request asked no cooling-off period for.
    pub cool_off_period: Option<i32>,
}

/// One stored snapshot lock: the mode it was taken in and the instants that decide what it
/// reports.
#[derive(Debug, Clone)]
pub struct SnapshotLockRecord {
    /// The mode the lock was taken in, [`LOCK_MODE_GOVERNANCE`] or [`LOCK_MODE_COMPLIANCE`].
    pub lock_mode: String,
    /// "The period of time for which the snapshot is locked, in days"
    /// (`LockedSnapshotsInfo$LockDuration`), for a lock taken with one; `None` for a lock
    /// taken with an expiration date.
    pub lock_duration: Option<i32>,
    /// "The compliance mode cooling-off period, in hours"
    /// (`LockedSnapshotsInfo$CoolOffPeriod`), for a compliance-mode lock taken with one.
    pub cool_off_period: Option<i32>,
    /// "The date and time at which the snapshot was locked"
    /// (`LockedSnapshotsInfo$LockCreatedOn`).
    pub lock_created_on: SystemTime,
    /// "The date and time at which the lock duration started"
    /// (`LockedSnapshotsInfo$LockDurationStartTime`): the instant the lock was created for a
    /// snapshot that already held its data, and the instant the snapshot completes for one
    /// still `pending` — "if you lock a snapshot that is in the `pending` state, the lock
    /// duration starts only once the snapshot enters the `completed` state"
    /// (`LockSnapshotRequest$LockDuration`).
    pub lock_duration_start_time: SystemTime,
    /// "The date and time at which the lock will expire"
    /// (`LockedSnapshotsInfo$LockExpiresOn`): the end of the duration the lock was taken for,
    /// or the expiration date the request named.
    pub lock_expires_on: SystemTime,
    /// "The date and time at which the compliance mode cooling-off period expires"
    /// (`LockedSnapshotsInfo$CoolOffPeriodExpiresOn`), for a compliance-mode lock taken with
    /// a cooling-off period.
    pub cool_off_period_expires_on: Option<SystemTime>,
}

impl SnapshotLockRecord {
    /// The lock's `LockState` at `now`.
    ///
    /// The ONE derivation of that word, so every reader of a lock reports the same state: a
    /// lock whose duration has run out is [`LOCK_STATE_EXPIRED`] whichever mode it was taken
    /// in, a compliance-mode lock still inside its cooling-off period is
    /// [`LOCK_STATE_COMPLIANCE_COOLOFF`], and every other lock is in the state of its own
    /// mode.
    pub fn lock_state_at(&self, now: SystemTime) -> &'static str {
        if now >= self.lock_expires_on {
            return LOCK_STATE_EXPIRED;
        }
        if self.lock_mode == LOCK_MODE_COMPLIANCE {
            if self
                .cool_off_period_expires_on
                .is_some_and(|expires_on| now < expires_on)
            {
                return LOCK_STATE_COMPLIANCE_COOLOFF;
            }
            return LOCK_STATE_COMPLIANCE;
        }
        LOCK_STATE_GOVERNANCE
    }

    /// Whether the lock can be TAKEN OFF at `now`.
    ///
    /// "Users with the appropriate IAM permissions can unlock the snapshot" for a
    /// governance-mode lock, and a compliance-mode one "can be unlocked … within the
    /// cooling-off period" but not after it (`LockSnapshot`, `LockState`). A lock the clock
    /// has already expired holds nothing, so taking it off is allowed too.
    pub fn can_be_unlocked_at(&self, now: SystemTime) -> bool {
        self.lock_state_at(now) != LOCK_STATE_COMPLIANCE
    }

    /// Whether the lock still PROTECTS the snapshot at `now`: every lock does until its
    /// duration runs out, which is what "a locked snapshot can't be deleted" means.
    pub fn protects_snapshot_at(&self, now: SystemTime) -> bool {
        self.lock_state_at(now) != LOCK_STATE_EXPIRED
    }

    /// This lock as a report of it, for the snapshot `snapshot_id`, at `now`.
    ///
    /// The ONE projection of a lock, so the report of the account's locked snapshots and the
    /// answer a lock's own writer gives cannot disagree about one lock. Every member is read
    /// off the record, and the state is the one derivation above.
    pub fn view_at(&self, snapshot_id: &str, now: SystemTime) -> LockedSnapshotsInfo {
        LockedSnapshotsInfo {
            owner_id: Some(::engine::emulator_account_id().to_string()),
            snapshot_id: Some(snapshot_id.to_string()),
            lock_state: Some(self.lock_state_at(now).to_string()),
            lock_duration: self.lock_duration,
            cool_off_period: self.cool_off_period,
            cool_off_period_expires_on: self
                .cool_off_period_expires_on
                .map(system_time_to_date_time),
            lock_created_on: Some(system_time_to_date_time(self.lock_created_on)),
            lock_duration_start_time: Some(system_time_to_date_time(
                self.lock_duration_start_time,
            )),
            lock_expires_on: Some(system_time_to_date_time(self.lock_expires_on)),
        }
    }
}

impl ComAmazonawsEc2Amazonec2State {
    /// Lock the snapshot `snapshot_id` as `spec` asks, and answer the lock as it now reads.
    ///
    /// The ONE writer of a snapshot lock: `LockSnapshot` creates one and modifies one through
    /// it ("you can also use this action to modify the lock settings for a snapshot that is
    /// already locked"), so a lock and a modified lock are stored the same way and reported by
    /// the same projection. `None`, with nothing written, for a snapshot this store does not
    /// hold: a lock is a record OF a snapshot and cannot outlive one.
    ///
    /// When the lock duration STARTS is the snapshot's own fact rather than this writer's
    /// choice: "if you lock a snapshot that is in the `pending` state, the lock duration
    /// starts only once the snapshot enters the `completed` state"
    /// (`LockSnapshotRequest$LockDuration`), which is the instant the snapshot store already
    /// holds for that move ([`super::SnapshotRecord::completion_time`]).
    pub fn lock_snapshot(
        &mut self,
        snapshot_id: &str,
        spec: &SnapshotLockSpec,
        now: SystemTime,
    ) -> Option<SnapshotLockRecord> {
        let snapshot = self.snapshots.get(snapshot_id)?;
        // The instant the duration runs from: now for a snapshot that holds its data already,
        // and the instant the snapshot completes for one still on its way there.
        let lock_duration_start_time = if snapshot.completed_at > ::std::time::Instant::now() {
            snapshot.completion_time.max(now)
        } else {
            now
        };
        let lock_expires_on = match (spec.lock_duration, spec.expiration_date) {
            (Some(days), _) => lock_duration_start_time
                .checked_add(Duration::from_secs(
                    u64::try_from(days).unwrap_or_default() * SECONDS_PER_DAY,
                ))
                .unwrap_or(lock_duration_start_time),
            (None, Some(expiration_date)) => expiration_date,
            // Unreachable: the handler refuses a request that states neither, which is the
            // members' own documented rule. A lock with no end holds for neither span, so it
            // is stored as one that has already run out rather than as one that never does.
            (None, None) => lock_duration_start_time,
        };
        // "The cooling-off period … after locking the snapshot in compliance mode": measured
        // from the instant the lock was CREATED, which is when the window the caller may
        // still unlock it in opens.
        let cool_off_period_expires_on = spec.cool_off_period.map(|hours| {
            now.checked_add(Duration::from_secs(
                u64::try_from(hours).unwrap_or_default() * SECONDS_PER_HOUR,
            ))
            .unwrap_or(now)
        });
        let record = SnapshotLockRecord {
            lock_mode: spec.lock_mode.clone(),
            lock_duration: spec.lock_duration,
            cool_off_period: spec.cool_off_period,
            lock_created_on: now,
            lock_duration_start_time,
            lock_expires_on,
            cool_off_period_expires_on,
        };
        self.snapshot_locks
            .insert(snapshot_id.to_string(), record.clone());
        Some(record)
    }

    /// Take the lock off the snapshot `snapshot_id`, and answer the lock that was removed.
    ///
    /// The ONE way a lock leaves the store on a caller's say-so, which is what
    /// `UnlockSnapshot` does: the record is dropped, so the snapshot stops being reported as
    /// locked for every reader at once and can be deleted again. Whether the lock MAY be
    /// taken off is [`SnapshotLockRecord::can_be_unlocked_at`]'s question, asked by the
    /// handler before this is called.
    pub fn unlock_snapshot(&mut self, snapshot_id: &str) -> Option<SnapshotLockRecord> {
        self.snapshot_locks.remove(snapshot_id)
    }

    /// The lock holding the snapshot `snapshot_id`, if one does.
    pub fn snapshot_lock(&self, snapshot_id: &str) -> Option<&SnapshotLockRecord> {
        self.snapshot_locks.get(snapshot_id)
    }

    /// Whether a lock still PROTECTS the snapshot `snapshot_id` from deletion at `now`.
    ///
    /// The one reading of "is this snapshot locked" for every path that has to honour a lock,
    /// so a delete and a report cannot disagree: a lock whose duration the clock has run out
    /// protects nothing, and a snapshot no lock record names was never locked.
    pub fn snapshot_is_locked(&self, snapshot_id: &str, now: SystemTime) -> bool {
        self.snapshot_locks
            .get(snapshot_id)
            .is_some_and(|lock| lock.protects_snapshot_at(now))
    }

    /// Forget the lock of the snapshot `snapshot_id`, for the removal of the snapshot itself.
    ///
    /// A lock is a record OF a snapshot, so a snapshot that has left the inventory can hold
    /// none: this is the lock's half of [`Self::remove_snapshot`], the way a snapshot's fast
    /// snapshot restores and its create volume permissions go with it.
    pub fn forget_snapshot_lock(&mut self, snapshot_id: &str) {
        self.snapshot_locks.remove(snapshot_id);
    }
}
