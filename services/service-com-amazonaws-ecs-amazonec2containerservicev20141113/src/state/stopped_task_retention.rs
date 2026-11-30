// SPDX-License-Identifier: CC0-1.0

//! What becomes of the record of a task that has STOPPED: how long this emulator reports it,
//! and which records it RECLAIMS when the task map reaches the ceiling this emulator holds
//! itself to.
//!
//! `DescribeTasks` states the lifetime: "Currently, stopped tasks appear in the returned
//! results for at least one hour." A stopped task is therefore a record Amazon ECS keeps for a
//! WHILE and then purges — a client reading a cluster long afterwards finds the tasks it still
//! runs, not every task it has ever run — so the records this store has to hold are the LIVE
//! tasks plus the stopped ones it still reports ([`STOPPED_TASK_RETENTION`]).
//!
//! That is what decides where [`MAX_TASKS`] falls. The ceiling is this EMULATOR's own bound,
//! so that a caller cannot grow the in-memory store without limit; the real service publishes
//! none. A bound of this emulator's own must therefore fall on the records it no longer owes
//! anybody — the stopped ones, oldest stop first ([`MAX_STOPPED_TASKS`]) — and never on the
//! work a caller asks for: a `RunTask` refused, or a service shortfall the scheduler leaves
//! unplaced, because of tasks that stopped long ago is work refused for a reason the real
//! service has none of. Without that, one service whose revision cannot stay up wedges the
//! WHOLE store: its scheduler replaces every task it loses ("if any of your tasks fail or
//! stop, the Amazon ECS service scheduler launches another instance of your task definition to
//! replace it"), each replacement leaves another stopped record behind, and once those records
//! reach the ceiling every later placement in the account — every other service's, every
//! `RunTask` — is refused or left unplaced for as long as the emulator runs.
//!
//! The reclamation is the CLOCK's: the hour a stopped task is reported for elapses whether or
//! not anybody calls, so it is materialised by the clock pass
//! ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::advance_clock`]) — last of it,
//! so every transition the pass materialised has been recorded and published before the record
//! it belongs to can be reclaimed. A LIVE task is never reclaimed, however full the map is:
//! what a client asked to run is not this emulator's to drop.

use super::*;

/// How long a STOPPED task is reported for: `DescribeTasks` says "stopped tasks appear in the
/// returned results for at least one hour", so one hour is the shortest lifetime a client may
/// hold this emulator to and the one it keeps.
pub const STOPPED_TASK_RETENTION: Duration = Duration::from_secs(60 * 60);

/// How many STOPPED task records this store keeps when the task map is under pressure, as a
/// share of [`MAX_TASKS`].
///
/// EMULATOR-CHOSEN, and the whole point of it is WHERE the ceiling falls: half the map is
/// always left for the tasks a caller is asking to run, so a placement is never refused — and
/// a service's shortfall never left unplaced — because of tasks that have already stopped. The
/// records that go are the oldest stops, which are the ones closest to the hour
/// [`STOPPED_TASK_RETENTION`] would have purged them at anyway.
pub const MAX_STOPPED_TASKS: usize = MAX_TASKS / 2;

impl TaskRecord {
    /// Whether this record is one of a task that has STOPPED — the terminal status of the task
    /// lifecycle, so nothing further is owed on it and what is left is the REPORT of it.
    pub fn is_stopped_record(&self) -> bool {
        self.last_status == STATUS_STOPPED
    }

    /// The instant this task stopped, as the clock reads it: `Task$stoppedAt` ("the Unix
    /// timestamp for the time when the task stopped"), falling back to the instant it began
    /// stopping and then to the instant it was created, so every record orders by an instant
    /// of its own.
    pub fn stop_instant(&self) -> SystemTime {
        self.stopped_at
            .or(self.stopping_at)
            .and_then(|at| SystemTime::try_from(at).ok())
            .or_else(|| SystemTime::try_from(self.created_at).ok())
            .unwrap_or(SystemTime::UNIX_EPOCH)
    }
}

impl ComAmazonawsEcsAmazonec2containerservicev20141113State {
    /// Reclaim the STOPPED task records this store no longer owes anybody, as of `now`: every
    /// one past the hour `DescribeTasks` reports a stopped task for, and — while the records
    /// that are left exceed [`MAX_STOPPED_TASKS`] — the oldest stops among them.
    ///
    /// Only a record of a task that has reached the terminal status is ever reclaimed
    /// ([`TaskRecord::is_stopped_record`]): a task that is running, coming up or on its way out
    /// is one this emulator still owes its caller.
    pub(super) fn reclaim_stopped_tasks(&mut self, now: SystemTime) {
        // The hour the record was reported for, which elapsed whether or not anybody called.
        self.tasks.retain(|_, task| {
            !task.is_stopped_record()
                || task
                    .stop_instant()
                    .checked_add(STOPPED_TASK_RETENTION)
                    .is_none_or(|purged_at| purged_at > now)
        });
        // And the ceiling, which falls on the oldest stops and never on a live task.
        let mut stopped: Vec<(SystemTime, String)> = self
            .tasks
            .iter()
            .filter(|(_, task)| task.is_stopped_record())
            .map(|(arn, task)| (task.stop_instant(), arn.clone()))
            .collect();
        if stopped.len() <= MAX_STOPPED_TASKS {
            return;
        }
        stopped.sort();
        let reclaimed = stopped.len() - MAX_STOPPED_TASKS;
        for (_, arn) in stopped.into_iter().take(reclaimed) {
            self.tasks.remove(&arn);
        }
    }
}
