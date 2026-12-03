// SPDX-License-Identifier: CC0-1.0

//! The revenue-attribution allocations TASK: the record
//! `StartRevenueAttributionAllocationsTask` writes and
//! `GetRevenueAttributionAllocationsTask` reports.
//!
//! The submission is a BATCH: it validates every change it was handed, applies
//! them to the attribution's own allocations as one revision, and records a task
//! naming the batch. The task is the only thing processing is reported through,
//! and the model says what it starts as — "Initial task status. Always
//! IN_PROGRESS on successful submission" — so the submission answers
//! `IN_PROGRESS` and the task reaches `COMPLETE` once [`TASK_PROCESSING`] has
//! passed since it started.
//!
//! That transition is owed by the CLOCK, not by a reader: the status is COMPUTED
//! from the stored start instant every time the task is read
//! ([`AllocationsTask::status_at`]), so a read never writes and two readers at
//! the same instant see the same status.
//!
//! `FAILED` is the third status the model declares and no task this emulator
//! writes reaches it: every change is validated BEFORE the batch is applied, so
//! a submission either is refused outright with the modelled
//! `ValidationException` / `ConflictException` / `ResourceNotFoundException` or
//! has nothing left to fail. `ErrorDetailList` is absent for the same reason —
//! there is no per-record error to report.

use std::time::{Duration, SystemTime};

use crate::ops::types::ResourceNotFoundException;
use crate::state::CatalogName;

/// The leading characters of every task id this service mints
/// (`RevenueAttributionAllocationTaskId`: `^raatask-[a-z0-9]{13}$`, `@length
/// 21..21`).
pub const TASK_ID_PREFIX: &str = "raatask-";

/// The leading characters of every allocation id this service mints under an
/// attribution (`RevenueAttributionAllocationId`: `^alloc-[a-z0-9]{13}$`).
pub const ALLOCATION_ID_PREFIX: &str = "alloc-";

/// How long a submitted batch takes to finish.
///
/// The model documents the submitted status (`IN_PROGRESS`) but no duration, so
/// this is the emulator's own span — long enough that a caller which reads the
/// task straight after submitting still sees the transient status the model
/// declares, short enough that a poll loop finishes quickly.
pub const TASK_PROCESSING: Duration = Duration::from_secs(3);

/// `RevenueAttributionAllocationTaskStatus` while the batch is being processed.
pub const TASK_IN_PROGRESS: &str = "IN_PROGRESS";

/// `RevenueAttributionAllocationTaskStatus` once it has been.
pub const TASK_COMPLETE: &str = "COMPLETE";

/// The most allocations one revenue attribution holds at once.
///
/// A bound on how far one attribution can grow under repeated batches:
/// `RevenueShareAllocationChangeList` admits 250 changes per call and the model
/// publishes no total, so this is the emulator's own ceiling — the same one the
/// marketplace-revenue-share plane uses for its allocations.
pub const MAX_ALLOCATIONS_PER_ATTRIBUTION: usize = crate::state::MAX_ALLOCATIONS_PER_SHARE;

/// What one change in a batch asks for (`RevenueAttributionAllocationAction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocationAction {
    /// `CREATE` — mint a new allocation under the attribution.
    Create,
    /// `UPDATE` — write a new version of an allocation it already holds.
    Update,
}

impl AllocationAction {
    /// Parse a wire value, or `None` when it is not one the model declares.
    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            "CREATE" => Some(Self::Create),
            "UPDATE" => Some(Self::Update),
            _ => None,
        }
    }
}

/// One batch of allocation changes, as this emulator holds it.
#[derive(Debug, Clone)]
pub struct AllocationsTask {
    /// `TaskId` — minted by this service.
    pub task_id: String,
    /// The catalog the batch ran in.
    pub catalog: CatalogName,
    /// The attribution the batch wrote to, by its own short id.
    pub attribution_id: String,
    /// `RevenueAttributionArn` — the attribution's ARN, read off the record.
    pub attribution_arn: String,
    /// `StartedAt` — when the submission was accepted.
    pub started_at: SystemTime,
    /// `TotalRevenueAttributionAllocationRecords` — how many changes the batch
    /// carried.
    pub record_count: i32,
    /// `Description`, as the submission worded it.
    pub description: Option<String>,
    /// The attribution revision the batch wrote.
    pub revision: i32,
    /// The batch this task carried, as one comparable value: what an
    /// `@idempotent` replay compares so a `ClientToken` reused for a DIFFERENT
    /// batch conflicts. Bounded by the change list's own `@length` maximum of
    /// 250, and never serialized into a response.
    pub batch: String,
}

impl AllocationsTask {
    /// When this task is finished: [`TASK_PROCESSING`] after it started.
    ///
    /// A clock that cannot represent that instant leaves the task in progress,
    /// which is the status the model says a submission starts in.
    pub fn completes_at(&self) -> Option<SystemTime> {
        self.started_at.checked_add(TASK_PROCESSING)
    }

    /// `Status` at `now`, computed from the stored start instant rather than
    /// stored as a field, so reading the task never writes to it.
    pub fn status_at(&self, now: SystemTime) -> &'static str {
        match self.completes_at() {
            Some(due) if now >= due => TASK_COMPLETE,
            _ => TASK_IN_PROGRESS,
        }
    }

    /// `EndedAt` — present only once the task is complete, and then the instant
    /// it completed at.
    pub fn ended_at(&self, now: SystemTime) -> Option<SystemTime> {
        self.completes_at()
            .filter(|due| now >= *due)
    }
}

/// A task id for sequence number `sequence`, matching
/// `RevenueAttributionAllocationTaskId`'s `^raatask-[a-z0-9]{13}$`. Zero-padded
/// to exactly 13 digits — the same minting rule as every other id this service
/// issues.
pub fn task_id(sequence: u64) -> String {
    format!("{TASK_ID_PREFIX}{:013}", sequence % 10_000_000_000_000)
}

/// An allocation id for sequence number `sequence`, matching
/// `RevenueAttributionAllocationId`'s `^alloc-[a-z0-9]{13}$`.
pub fn allocation_id(sequence: u64) -> String {
    format!(
        "{ALLOCATION_ID_PREFIX}{:013}",
        sequence % 10_000_000_000_000
    )
}

/// The modelled 404 for an attribution that has never had a batch submitted
/// against it, so there is no task to report.
pub fn task_not_found(identifier: &str) -> ResourceNotFoundException {
    crate::state::not_found(format!(
        "We couldn't find a revenue attribution allocations task for revenue attribution \
         '{identifier}'. Submit one and try again."
    ))
}
