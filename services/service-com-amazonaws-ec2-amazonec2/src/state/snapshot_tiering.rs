// SPDX-License-Identifier: CC0-1.0

//! The STORAGE TIER of one EBS snapshot: the archive or restore action last asked for it, and
//! the tier that action leaves the snapshot in.
//!
//! "Archives an Amazon EBS snapshot […] moved from the standard tier to the archive tier"
//! (`ModifySnapshotTier`): a snapshot's tier is not a member a caller sets, it is the outcome
//! of the last tiering action asked for it, and that action takes TIME — "the state of the
//! last archive or restore action"
//! (`DescribeSnapshotTierStatusRequest$Filters`) is `archival-in-progress` while it runs and
//! `archival-completed` once it is done. So this module stores the ACTION
//! ([`SnapshotTieringRecord`]) and DERIVES from it every member that describes it: the status
//! word, the progress, the completion instant and the tier the snapshot is in. The move from
//! in-progress to completed is owed by the CLOCK, recorded as a [`ClockTransition`] rather
//! than slept for, exactly as a `pending` snapshot's `completed` move is — so a read observes
//! it without writing anything and two readers cannot disagree about one snapshot's tier.
//!
//! ONE record per snapshot, keyed by `SnapshotId` in
//! [`ComAmazonawsEc2Amazonec2State::snapshot_tiering`], so the tier a snapshot is reported in
//! has one source whichever operation reports it: the inventory read projects it through
//! [`ComAmazonawsEc2Amazonec2State::snapshot_in_tier`] and the tier status read reports the
//! action itself. A snapshot NOTHING has ever archived has no record here, which is why a
//! fresh account's `DescribeSnapshotTierStatus` reports nothing: there is no archive or
//! restore action to describe.
//!
//! BOUNDS: an entry is only ever keyed by a snapshot id the inventory RESOLVED, so the map
//! holds at most one entry per snapshot the account holds — a count both this store's own
//! ceiling ([`super::MAX_STORED_SNAPSHOTS`]) and the EBS direct APIs' bound. The record itself
//! is three instants and two catalog words, so it retains nothing a caller chose.
//!
//! `ModifySnapshotTier` is the writer of an ARCHIVAL
//! ([`ComAmazonawsEc2Amazonec2State::begin_snapshot_archival`]) and `RestoreSnapshotTier` the
//! writer of a RESTORE ([`ComAmazonawsEc2Amazonec2State::begin_snapshot_restore`]) — one action
//! per snapshot, so the restore replaces the archival it undoes — and a snapshot that leaves the
//! inventory takes its record with it
//! ([`ComAmazonawsEc2Amazonec2State::forget_snapshot_tiering`], reached by every removal of a
//! snapshot): a snapshot the account no longer holds has no tier to report, the same rule its
//! fast snapshot restores and its create volume permissions go by.

use std::time::{Instant, SystemTime};

use super::{
    ClockTransition, ComAmazonawsEc2Amazonec2State, SNAPSHOT_STORAGE_TIER_STANDARD, SnapshotView,
    TRANSITION_DELAY, echoed_resource_id, unresolvable_parameter_value,
};

/// "`archive` indicates that the snapshot is currently archived and that it must be restored
/// before it can be used" (`Snapshot$StorageTier`): the tier an archival moves a snapshot
/// into, `standard` ([`SNAPSHOT_STORAGE_TIER_STANDARD`]) being the one every snapshot is
/// created in. A member of the modelled `StorageTier` catalog
/// (`smithy_query(query="shape",shape="StorageTier")`).
pub const SNAPSHOT_STORAGE_TIER_ARCHIVE: &str = "archive";

/// The `TieringOperationStatus` member an archival that is still running reports:
/// `archival-in-progress` (`smithy_query(query="shape",shape="TieringOperationStatus")`),
/// which is also one of the words the `last-tiering-operation` filter selects on.
pub const TIERING_OPERATION_ARCHIVAL_IN_PROGRESS: &str = "archival-in-progress";

/// The `TieringOperationStatus` member an archival that has finished reports:
/// `archival-completed` — what the clock owes every archival this store starts.
pub const TIERING_OPERATION_ARCHIVAL_COMPLETED: &str = "archival-completed";

/// The `TieringOperationStatus` member a PERMANENT restore that is still running reports:
/// `permanent-restore-in-progress`
/// (`smithy_query(query="shape",shape="TieringOperationStatus")`).
pub const TIERING_OPERATION_PERMANENT_RESTORE_IN_PROGRESS: &str = "permanent-restore-in-progress";

/// The `TieringOperationStatus` member a permanent restore that has finished reports:
/// `permanent-restore-completed` — what the clock owes every permanent restore this store
/// starts, from which the snapshot is back in the standard tier for good.
pub const TIERING_OPERATION_PERMANENT_RESTORE_COMPLETED: &str = "permanent-restore-completed";

/// The `TieringOperationStatus` member a TEMPORARY restore that is still running reports:
/// `temporary-restore-in-progress`.
pub const TIERING_OPERATION_TEMPORARY_RESTORE_IN_PROGRESS: &str = "temporary-restore-in-progress";

/// The `TieringOperationStatus` member a temporary restore that has finished reports:
/// `temporary-restore-completed` — from which the snapshot is in the standard tier until the
/// restore period the request asked for runs out and it is re-archived.
pub const TIERING_OPERATION_TEMPORARY_RESTORE_COMPLETED: &str = "temporary-restore-completed";

/// How many seconds one day of a temporary restore period holds: "the number of days for which
/// to temporarily restore an archived snapshot"
/// (`RestoreSnapshotTierRequest$TemporaryRestoreDays`) is stated in days, and the instant the
/// snapshot is re-archived at is that many days after the restore was asked for.
const SECONDS_PER_RESTORE_DAY: u64 = 24 * 60 * 60;

/// EC2's sentence for a restore of a snapshot that is not archived.
///
/// The whole text is FIXED — it names neither the snapshot nor the tier it is in: "Restores an
/// ARCHIVED Amazon EBS snapshot" (`RestoreSnapshotTier`), so a snapshot nothing archived has
/// nothing to restore, which is a state conflict rather than a bad parameter.
pub const SNAPSHOT_NOT_ARCHIVED_MESSAGE: &str =
    "Cannot restore snapshot that has not been archived";

/// Refuse a restore of a snapshot that is not archived: HTTP 400 [`super::INVALID_STATE`] with
/// [`SNAPSHOT_NOT_ARCHIVED_MESSAGE`].
///
/// The resource is THERE and its state is what refuses the call, which is the class
/// [`super::INVALID_STATE`] names — a permanent caller error rather than a fault to retry.
pub fn snapshot_not_archived<E>() -> crate::scaffolded::Scaffolded<E> {
    crate::scaffolded::Scaffolded::service_error(
        super::INVALID_STATE,
        400,
        SNAPSHOT_NOT_ARCHIVED_MESSAGE,
    )
}

/// "The progress of the last archive or restore process, as a percentage"
/// (`SnapshotTierStatus$LastTieringProgress`) for an action that has not transferred anything
/// yet: none of it is accounted for, which as a percentage is zero.
pub const TIERING_PROGRESS_IN_PROGRESS: i32 = 0;

/// `SnapshotTierStatus$LastTieringProgress` for an action that has finished: all of the
/// snapshot's data has been moved, which as a percentage is 100 — the same reading a
/// `completed` snapshot's own `Progress` takes
/// ([`super::SNAPSHOT_PROGRESS_COMPLETED`]).
pub const TIERING_PROGRESS_COMPLETED: i32 = 100;

/// The name EC2's request-PARAMETER layer gives the `SnapshotId` member of a tiering call when
/// it refuses the value one carried: the member in the lower-camel spelling the ec2Query wire
/// gives it, `snapshotId` — the model declares the member `SnapshotId`
/// (`smithy_query(query="operation",operation="ModifySnapshotTier")`), and the layer that reads
/// a request's parameters names them as the wire spells them.
pub const SNAPSHOT_ID_PARAMETER: &str = "snapshotId";

/// Refuse a `SnapshotId` a tiering call cannot resolve to a snapshot: HTTP 400
/// [`super::INVALID_PARAMETER_VALUE`], in the sentence the request-PARAMETER layer words every
/// value it cannot resolve with ([`unresolvable_parameter_value`]) — `Value (<id>) for parameter
/// snapshotId is invalid.`
///
/// ONE refusal for BOTH readings of an id this call cannot use: a value of no snapshot-id form
/// EC2 issues and a well-formed id no side of the account-visible inventory holds a snapshot for.
/// The tiering surface does NOT take the per-resource snapshot codes the rest of the snapshot
/// surface takes (`InvalidSnapshot.NotFound` / `InvalidSnapshotID.Malformed`): it reads its
/// `SnapshotId` as a request PARAMETER, which is a fact of this operation recorded by its caller
/// — the `ModifySnapshotTier` call behind
/// `issues/.../20261119T170900Z-ec2-modifysuppresssnapshottier-refuses-a-well-formed-nonexistent-snapshot.md`,
/// which named `snap-` plus seventeen hexadecimal digits that no snapshot answered to and was
/// answered `InvalidParameterValue` with that sentence.
///
/// The only variable part is the value the REQUEST sent, held to the crate's one ceiling on an
/// echoed caller value ([`echoed_resource_id`]).
pub fn snapshot_id_parameter_value_is_invalid<E>(
    snapshot_id: &str,
) -> crate::scaffolded::Scaffolded<E> {
    unresolvable_parameter_value(SNAPSHOT_ID_PARAMETER, &echoed_resource_id(snapshot_id))
}

/// The archive or restore action last asked for one snapshot, and the move the clock owes it.
///
/// Stored instead of the members that describe it, for the reason the snapshot store gives for
/// the members it derives: a status word, a percentage, a completion instant and a storage tier
/// are all the same fact — how far this action has got — so deriving them from one record keeps
/// two writers from recording one snapshot's tier differently.
#[derive(Debug, Clone)]
pub struct SnapshotTieringRecord {
    /// "The date and time that the last archive or restore process was started"
    /// (`SnapshotTierStatus$LastTieringStartTime`), which is also what the call that started
    /// it answered (`ModifySnapshotTierResult$TieringStartTime`) — so the caller's receipt and
    /// every later read name one instant.
    pub started_at: SystemTime,
    /// The `TieringOperationStatus` this action reports while it is still running.
    pub in_progress: &'static str,
    /// The status the clock owes this action, and the instants that move falls due on — the
    /// crate's one shape for a move owed to the clock ([`ClockTransition`]).
    pub completed: ClockTransition<&'static str>,
    /// The storage tier the snapshot is in once this action has completed. The tier it is in
    /// BEFORE then is the one it was in when the action started, which is
    /// [`SnapshotTieringRecord::tier_until_completed`].
    pub tier_when_completed: &'static str,
    /// The tier the snapshot is in while the action is still running.
    pub tier_until_completed: &'static str,
    /// When the last ARCHIVE process of this snapshot completed, for a record whose own action
    /// is a RESTORE.
    ///
    /// "The date and time when the last archive process was completed"
    /// (`SnapshotTierStatus$ArchivalCompleteTime`) is a fact of the archival, and a restore is
    /// the NEXT action asked for the same snapshot — so the instant is carried onto the restore's
    /// record rather than lost with the archival's, and an archival's own record derives it from
    /// the move the clock owed it ([`SnapshotTieringRecord::archival_complete_time_at`]).
    pub archived_at: Option<SystemTime>,
    /// For a TEMPORARY restore: the move the clock owes the snapshot back into the archive tier
    /// once the restore period the request asked for runs out — "the snapshot will be
    /// automatically re-archived after this period"
    /// (`RestoreSnapshotTierRequest$TemporaryRestoreDays`). `None` for an archival and for a
    /// PERMANENT restore, neither of which runs out.
    pub restore_expiry: Option<ClockTransition<&'static str>>,
}

impl SnapshotTieringRecord {
    /// An ARCHIVAL started at `started_at`: `archival-in-progress` now, `archival-completed`
    /// once the clock-owed move falls due, from which the snapshot is in the `archive` tier.
    ///
    /// "You can't access the snapshot until the archival process completes": the snapshot is
    /// still in the standard tier while the archival runs — "`archive` indicates that the
    /// snapshot is CURRENTLY archived" — and reaches the archive tier when the action does.
    pub fn archival_started(started_at: SystemTime) -> Self {
        Self {
            started_at,
            in_progress: TIERING_OPERATION_ARCHIVAL_IN_PROGRESS,
            completed: ClockTransition::due_in(
                TIERING_OPERATION_ARCHIVAL_COMPLETED,
                TRANSITION_DELAY,
            ),
            tier_when_completed: SNAPSHOT_STORAGE_TIER_ARCHIVE,
            tier_until_completed: SNAPSHOT_STORAGE_TIER_STANDARD,
            archived_at: None,
            restore_expiry: None,
        }
    }

    /// A RESTORE started at `started_at` of a snapshot whose archival completed at
    /// `archived_at`: the snapshot is still in the `archive` tier while the restore runs —
    /// "`archive` indicates that the snapshot is CURRENTLY archived and that it must be restored
    /// before it can be used" (`Snapshot$StorageTier`) — and reaches the `standard` tier when the
    /// action does.
    ///
    /// `temporary_restore_days` is "the number of days for which to temporarily restore an
    /// archived snapshot" (`RestoreSnapshotTierRequest$TemporaryRestoreDays`) for a TEMPORARY
    /// restore, which is re-archived when that period runs out, and `None` for a PERMANENT one
    /// ("true indicates a permanent restore", `RestoreSnapshotTierResult$IsPermanentRestore`),
    /// which never is. Which kind it is also decides the two status words the action reports.
    pub fn restore_started(
        started_at: SystemTime,
        archived_at: Option<SystemTime>,
        temporary_restore_days: Option<i32>,
    ) -> Self {
        // A restore period is a POSITIVE number of days, which the only caller of this
        // constructor holds the request's member to before reaching it: a zero or negative period
        // would be a re-archive that is already due, so the invariant is stated here as well.
        debug_assert!(
            temporary_restore_days.is_none_or(|days| days > 0),
            "a temporary restore period is a positive number of days"
        );
        let (in_progress, completed) = match temporary_restore_days {
            Some(_) => (
                TIERING_OPERATION_TEMPORARY_RESTORE_IN_PROGRESS,
                TIERING_OPERATION_TEMPORARY_RESTORE_COMPLETED,
            ),
            None => (
                TIERING_OPERATION_PERMANENT_RESTORE_IN_PROGRESS,
                TIERING_OPERATION_PERMANENT_RESTORE_COMPLETED,
            ),
        };
        Self {
            started_at,
            in_progress,
            completed: ClockTransition::due_in(completed, TRANSITION_DELAY),
            tier_when_completed: SNAPSHOT_STORAGE_TIER_STANDARD,
            tier_until_completed: SNAPSHOT_STORAGE_TIER_ARCHIVE,
            archived_at,
            // The re-archive is owed from the instant the restore was ASKED FOR, so the period
            // the caller asked for is the period it holds whoever looks and whenever: the restore
            // itself takes one transition span, which is far inside the one day the shortest
            // restore period is.
            restore_expiry: temporary_restore_days.map(|days| {
                ClockTransition::due_in(
                    SNAPSHOT_STORAGE_TIER_ARCHIVE,
                    ::std::time::Duration::from_secs(
                        u64::try_from(days).unwrap_or_default() * SECONDS_PER_RESTORE_DAY,
                    ),
                )
            }),
        }
    }

    /// Has the clock-owed move of this action fallen due at `now`?
    pub fn has_completed(&self, now: Instant) -> bool {
        now >= self.completed.due_at
    }

    /// This action's `TieringOperationStatus` at `now`.
    pub fn operation_status_at(&self, now: Instant) -> &'static str {
        if self.has_completed(now) {
            self.completed.to
        } else {
            self.in_progress
        }
    }

    /// "The progress of the last archive or restore process, as a percentage" at `now`, which
    /// is the same fact as the status: nothing has been moved while the action is still
    /// running, and all of it has once it has completed.
    pub fn progress_at(&self, now: Instant) -> i32 {
        if self.has_completed(now) {
            TIERING_PROGRESS_COMPLETED
        } else {
            TIERING_PROGRESS_IN_PROGRESS
        }
    }

    /// The `StorageTier` the snapshot this action was asked for is in at `now`.
    ///
    /// A TEMPORARY restore whose period has run out leaves the snapshot in the archive tier
    /// again: "the snapshot will be automatically re-archived after this period"
    /// ([`Self::restore_expiry`]), which the clock owes it rather than a later call.
    pub fn storage_tier_at(&self, now: Instant) -> &'static str {
        if let Some(expiry) = self.restore_expiry.as_ref() {
            if now >= expiry.due_at {
                return expiry.to;
            }
        }
        if self.has_completed(now) {
            self.tier_when_completed
        } else {
            self.tier_until_completed
        }
    }

    /// "Only for archived snapshots that are temporarily restored. Indicates the date and time
    /// when a temporarily restored snapshot will be automatically re-archived"
    /// (`Snapshot$RestoreExpiryTime`) at `now`: the wall-clock instant the re-archive falls due,
    /// and only while it still lies ahead — a snapshot that has been re-archived, one restored
    /// permanently and one nothing restored have none.
    pub fn restore_expiry_time_at(&self, now: Instant) -> Option<SystemTime> {
        self.restore_expiry
            .as_ref()
            .filter(|expiry| now < expiry.due_at)
            .map(|expiry| expiry.at)
    }

    /// Whether a TEMPORARY restore of this snapshot is in force at `now` — it was asked for and
    /// its period has not run out.
    ///
    /// What makes a snapshot that is in the standard tier restorable all the same: "restores an
    /// archived Amazon EBS snapshot for use temporarily or permanently, OR MODIFIES THE RESTORE
    /// PERIOD OR RESTORE TYPE for a snapshot that was previously temporarily restored"
    /// (`RestoreSnapshotTier`).
    pub fn temporary_restore_is_in_force(&self, now: Instant) -> bool {
        self.restore_expiry
            .as_ref()
            .is_some_and(|expiry| now < expiry.due_at)
    }

    /// "The date and time when the last archive process was completed"
    /// (`SnapshotTierStatus$ArchivalCompleteTime`) at `now`: the wall-clock instant the move
    /// fell due, and only once it has — an action still running has no completion to report,
    /// rather than one in the future. A RESTORE reports the archival it undid instead
    /// ([`Self::archived_at`]): the last archive process of that snapshot still completed when it
    /// completed, while the restore completes into the standard tier and reports its own expiry.
    pub fn archival_complete_time_at(&self, now: Instant) -> Option<SystemTime> {
        if self.completed.to == TIERING_OPERATION_ARCHIVAL_COMPLETED {
            return self.has_completed(now).then_some(self.completed.at);
        }
        self.archived_at
    }
}

impl ComAmazonawsEc2Amazonec2State {
    /// Start the ARCHIVAL of the snapshot `snapshot_id` names at `started_at`, and answer the
    /// record that archival is now described by.
    ///
    /// The ONE writer of [`Self::snapshot_tiering`]: `ModifySnapshotTier` is the operation that
    /// "archives an Amazon EBS snapshot", and the caller has already resolved the snapshot and
    /// checked that its current tier admits an archival — so this records the action and
    /// nothing else. The instants the record derives its answers from are its own, not the
    /// caller's, so no request can report an archival as completed before the clock owes it.
    pub fn begin_snapshot_archival(
        &mut self,
        snapshot_id: &str,
        started_at: SystemTime,
    ) -> SnapshotTieringRecord {
        let record = SnapshotTieringRecord::archival_started(started_at);
        self.snapshot_tiering
            .insert(snapshot_id.to_string(), record.clone());
        record
    }

    /// Start a RESTORE of the snapshot `snapshot_id` names at `started_at`, and answer the
    /// record that restore is now described by.
    ///
    /// The one writer of a restore, the mirror of [`Self::begin_snapshot_archival`]: the caller
    /// has already resolved the snapshot and checked that its tier admits a restore, so this
    /// records the action and nothing else. One snapshot has ONE tiering action, so the restore
    /// REPLACES the archival it undoes — carrying that archival's completion instant onto itself,
    /// because the last archive process of the snapshot still completed when it completed.
    ///
    /// `temporary_restore_days` tells a temporary restore from a permanent one, as
    /// [`SnapshotTieringRecord::restore_started`] reads it.
    pub fn begin_snapshot_restore(
        &mut self,
        snapshot_id: &str,
        started_at: SystemTime,
        temporary_restore_days: Option<i32>,
        now: Instant,
    ) -> SnapshotTieringRecord {
        let archived_at = self
            .snapshot_tiering_of(snapshot_id)
            .and_then(|tiering| tiering.archival_complete_time_at(now));
        let record =
            SnapshotTieringRecord::restore_started(started_at, archived_at, temporary_restore_days);
        self.snapshot_tiering
            .insert(snapshot_id.to_string(), record.clone());
        record
    }

    /// The archive or restore action last asked for the snapshot `snapshot_id` names, or `None`
    /// when none ever was.
    pub fn snapshot_tiering_of(&self, snapshot_id: &str) -> Option<&SnapshotTieringRecord> {
        self.snapshot_tiering.get(snapshot_id)
    }

    /// Forget the tiering action of the snapshot `snapshot_id` names.
    ///
    /// Reached by every removal of a snapshot ([`Self::remove_snapshot`] and the handler that
    /// deletes a snapshot of the EBS direct APIs): a storage tier is a property OF a snapshot,
    /// so a snapshot the account no longer holds has none — the same rule that takes its fast
    /// snapshot restores and its create volume permissions with it.
    pub fn forget_snapshot_tiering(&mut self, snapshot_id: &str) {
        self.snapshot_tiering.remove(snapshot_id);
    }

    /// `snapshot` with the `StorageTier` its tiering action has reached at `now`.
    ///
    /// The ONE projection of a snapshot's tier onto the `Snapshot` shape every inventory read
    /// answers with, so `DescribeSnapshots`, an attribute read and the tier status read cannot
    /// disagree about which tier one snapshot is in. A snapshot no archive or restore was ever
    /// asked for keeps the tier its writer stored, which is the standard one every snapshot is
    /// created in.
    pub fn snapshot_in_tier(&self, mut snapshot: SnapshotView, now: Instant) -> SnapshotView {
        let tiering = snapshot
            .snapshot_id
            .as_deref()
            .and_then(|snapshot_id| self.snapshot_tiering_of(snapshot_id));
        if let Some(tiering) = tiering {
            snapshot.storage_tier = Some(tiering.storage_tier_at(now).to_string());
            // "Only for archived snapshots that are temporarily restored. Indicates the date and
            // time when a temporarily restored snapshot will be automatically re-archived"
            // (`Snapshot$RestoreExpiryTime`): a fact of that restore, so it is derived from the
            // action beside the tier that action left the snapshot in rather than stored on the
            // snapshot — one expiry wherever the snapshot is read.
            snapshot.restore_expiry_time = tiering
                .restore_expiry_time_at(now)
                .map(super::system_time_to_date_time);
        }
        snapshot
    }
}
