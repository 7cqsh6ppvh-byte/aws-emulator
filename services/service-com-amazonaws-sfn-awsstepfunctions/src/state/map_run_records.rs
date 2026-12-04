// SPDX-License-Identifier: CC0-1.0

//! The MAP RUN records this service stores: the resource a Distributed Map state starts,
//! the items and the terminal status the clock owes it, and what a Map Run reports about
//! the thresholds it ran under.
//!
//! They live beside the rest of this service's state ([`super`]) rather than in it, so one
//! resource's record and the rules that read it are in one place.

use super::*;

/// One stored Map Run: the resource a Distributed Map state starts, which
/// `ListMapRuns` reports for the execution that started it.
///
/// A Map Run is NOT keyed by its `(execution, label)` pair in the store, because it
/// is reached by its own ARN; `map_runs_by_execution` is what lists one execution's
/// Map Runs in the order their states were entered.
#[derive(Debug, Clone)]
pub struct MapRun {
    pub arn: String,
    /// The execution whose Distributed Map state started it.
    pub execution_arn: String,
    /// The state machine that execution ran.
    pub state_machine_arn: String,
    /// The label that identifies the Map state ([`map_run_identity::map_state_label`]):
    /// the field of the ARN that tells two Map Runs of one execution apart.
    pub label: String,
    pub status: String,
    pub start_date: SystemTime,
    pub stop_date: Option<SystemTime>,
    /// The terminal status the walk computed and the instant the clock owes it at;
    /// `None` once it has been applied, or once a stop overtook it.
    pub pending: Option<PendingMapRunOutcome>,
    pub max_concurrency: i32,
    pub tolerated_failure_count: i64,
    pub tolerated_failure_percentage: f32,
    pub total_items: i64,
    /// How many CHILD WORKFLOW EXECUTIONS the run started: one per iteration, which a
    /// state that batches its items holds fewer of than it has items — "the count of
    /// child workflow executions for each status" is counted off these and
    /// `itemCounts` off the items themselves.
    pub total_executions: i64,
    /// How many of the items the clock has already finished produced a result, and
    /// how many failed: the counts GROW as each item comes due, so what a caller
    /// reads is what the Map Run has done so far rather than what it will have done.
    pub succeeded_items: i64,
    pub failed_items: i64,
    /// The same, counted per ITERATION — so per child workflow execution — rather than
    /// per item.
    pub succeeded_executions: i64,
    pub failed_executions: i64,
    /// How many of the items the run had STARTED but not finished when its execution
    /// stopped it, and the same per iteration: those are the ones the stop ABORTED, and
    /// they are counted at the instant of the stop because nothing goes on to finish
    /// them. An item the run had not started by then is still PENDING — it was never
    /// begun, so there was nothing of it to abort
    /// ([`ComAmazonawsSfnAwsstepfunctionsState::abort_map_runs_of`]).
    pub aborted_items: i64,
    pub aborted_executions: i64,
    /// The items the clock has NOT finished yet, in the order they finish. Drained by
    /// [`ComAmazonawsSfnAwsstepfunctionsState::settle`] into the counts above, which
    /// is also where the failure budget is weighed.
    pub items: Vec<MapRunItem>,
    /// The definition the CHILD workflow executions of this run are walked as: the
    /// `ItemProcessor` its `Map` state declares, as a state machine definition of its
    /// own ([`asl::StartedMapRun::processor_definition`]).
    ///
    /// It is what the walk continuing a child of this run is run against
    /// ([`super::child_runs`]), so a worker's reply to such a child's activity task is
    /// applied at the state of the processor that scheduled it and the states after it
    /// are the processor's own. `None` for a run no child of which can be continued.
    pub processor_definition: Option<String>,
    /// How many times the parent execution has been redriven since this Map Run was
    /// created, which re-ran the Map state this record belongs to.
    pub redrive_count: i32,
    pub redrive_date: Option<SystemTime>,
    /// The bytes the store counts for this record against [`MAX_STORE_BYTES`], set by
    /// [`ComAmazonawsSfnAwsstepfunctionsState::record_map_runs`] exactly as
    /// [`Execution::retained_bytes`] is.
    pub retained_bytes: usize,
}

/// What a Map Run's items — or the child workflow executions that ran them — stand at
/// at one instant: the counts `DescribeMapRun` reports per processing status.
///
/// One structure for both tallies a Map Run carries ([`MapRun::item_tally`],
/// [`MapRun::execution_tally`]), since "the item count for each processing status" and
/// "the count of child workflow executions for each status" are the same arithmetic over
/// different subjects.
#[derive(Debug, Clone, Copy)]
pub struct MapRunTally {
    pub total: i64,
    /// The items the run has not started yet.
    pub pending: i64,
    /// The ones it has started and not finished.
    pub running: i64,
    pub succeeded: i64,
    pub failed: i64,
    /// The ones a stop caught in flight.
    pub aborted: i64,
}

/// The terminal status [`asl::run`] computed for a Map Run, owed to the clock: it
/// becomes the Map Run's reported status at `due_at` and not before.
#[derive(Debug, Clone)]
pub struct PendingMapRunOutcome {
    pub due_at: SystemTime,
    pub status: String,
}

/// One CHILD workflow execution a Map Run has not started yet: the record it will be
/// stored as, and the instant its own item's iteration begins.
///
/// A Map Run "starts a child workflow execution for each item", one per item it has
/// reached: the record enters the store at `start_date` and not before
/// ([`ComAmazonawsSfnAwsstepfunctionsState::pending_child_starts`]), so an item the run
/// has not got to has no execution for a caller to read and a run that STOPPED leaves
/// behind only the children it really started.
#[derive(Debug)]
pub struct PendingChildStart {
    /// The Map Run whose item this execution runs.
    pub map_run_arn: String,
    /// The instant that item's iteration begins, which is the execution's own
    /// `startDate`.
    pub start_date: SystemTime,
    /// The record itself, built when the walk reported the fan-out, with the bytes it
    /// retains already counted.
    pub record: Execution,
    /// The activity task this child begins WAITING at, for one whose own first `Task`
    /// state schedules one: it is queued under its activity as the child starts, so the
    /// task of a child the run has not begun is handed to no worker
    /// ([`asl::StartedChildExecution::waiting`]).
    pub waiting: Option<PlannedActivityTask>,
}

/// One item of a Map Run, as the clock owes it: the instant its iteration finished
/// and whether it failed.
///
/// This is [`asl::MapItemOutcome`] with the walk's offset turned into an instant. A
/// Map Run counts an item from this instant on, so the counts it reports are what its
/// items have done SO FAR — the item ran in the walk, but nothing it produced is
/// reported before the clock reaches the instant it produced it at.
#[derive(Debug, Clone)]
pub struct MapRunItem {
    /// The instant the run STARTED this item's iteration: it is RUNNING from here
    /// until `due_at` and PENDING before it ([`asl::MapItemOutcome::started_at`]), so a
    /// Map Run that runs fewer iterations at a time than it has items reports the ones
    /// it is working on apart from the ones it has not reached.
    pub started_at: SystemTime,
    /// The instant this item's iteration finished, from which the run counts it under
    /// the status it reached; `None` for an item the run is still WORKING on, because
    /// the child workflow execution it runs as is waiting at an activity task of its
    /// own and nothing has answered that task yet
    /// ([`ComAmazonawsSfnAwsstepfunctionsState::resolve_map_run_item`]). Such an item is
    /// counted as running for as long as it has none.
    pub due_at: Option<SystemTime>,
    pub failed: bool,
    /// How many of the run's ITEMS this one outcome covers: one, or every item of the
    /// batch an `ItemBatcher` grouped them into, which one iteration processes whole
    /// ([`asl::MapItemOutcome::count`]).
    pub count: i64,
    /// The CHILD workflow execution this item runs as, for one the run is still working
    /// on: what the reply to that child's own activity task resolves this item by
    /// ([`ComAmazonawsSfnAwsstepfunctionsState::resolve_map_run_item`]). `None` for an
    /// item whose outcome the walk already computed.
    pub child_arn: Option<String>,
}

/// What a Map Run reports as its `maxConcurrency` for a declared limit of `limit`:
/// the limit itself, and the largest value the modelled integer carries for a limit
/// of `0`.
///
/// `MaxConcurrency`'s own default is `0`, which the Amazon States Language defines as
/// NO limit, and a Map Run reports its limit through a modelled integer: an unlimited
/// Map Run therefore reports the largest value that integer carries, rather than a
/// `0` a client would read as "none at a time". RECORDED: `DescribeMapRun` on a `Map`
/// state that declares no `MaxConcurrency` answers `2147483647`
/// (`sfn.describe-map-run-default-fields-and-execution-counts`).
///
/// One rule for the `Map` state that declares the limit ([`asl`]), so one Map Run never
/// reports "no limit" two ways. A caller's own `UpdateMapRun` is a different thing: it
/// names the limit the Map Run is to run under, and the record reports that figure as it
/// was named ([`ComAmazonawsSfnAwsstepfunctionsState::update_map_run`]).
pub fn reported_max_concurrency(limit: i64) -> i32 {
    if limit <= 0 {
        i32::MAX
    } else {
        i32::try_from(limit).unwrap_or(i32::MAX)
    }
}

/// Whether a Map Run whose items turned out this way stayed INSIDE the failure
/// thresholds it ran under.
///
/// `toleratedFailureCount` is "the maximum number of failed items before the Map Run
/// fails" and `toleratedFailurePercentage` "the maximum percentage of failed items"
/// before it does, so either threshold on its own is enough to tolerate the
/// failures: a run is past what it tolerates only when more items failed than the
/// count AND than that share of them. A percentage of `0` — the member's own default
/// — is no share at all, so it tolerates nothing by itself.
///
/// The interpreter decides a `Map` state's outcome with this ([`asl`]), which is also
/// what the Map Run's status reports.
pub fn within_tolerated_failures(
    failed: i64,
    total: i64,
    tolerated_count: i64,
    tolerated_percentage: f64,
) -> bool {
    failed <= tolerated_count
        || (tolerated_percentage > 0.0
            && (failed as f64) * 100.0 <= tolerated_percentage * (total as f64))
}

/// Why an `UpdateMapRun` was not applied; see
/// [`ComAmazonawsSfnAwsstepfunctionsState::update_map_run`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapRunUpdateRejection {
    /// The store holds no Map Run under that ARN — the modelled `ResourceNotFound`.
    NotFound,
    /// The Map Run has COMPLETED its items — it reached the status they produced — so
    /// it has no in-progress configuration to change: the modelled `ValidationException`
    /// carrying [`VALIDATION_REASON_COMPLETED_MAP_RUN`]. A run that was ABORTED with the
    /// execution around it completed nothing and is not refused for it
    /// ([`MapRun::is_completed`]).
    Completed,
}

impl MapRun {
    /// Whether this Map Run has reached a terminal status.
    pub fn is_terminal(&self) -> bool {
        self.status != MAP_RUN_STATUS_RUNNING
    }

    /// Whether this Map Run ran its items to a CONCLUSION of their own: it reached the
    /// status its items produced, which is what `UpdateMapRun` has nothing left to
    /// govern on ([`MapRunUpdateRejection::Completed`]).
    ///
    /// `MapRunStatus` is `RUNNING | SUCCEEDED | FAILED | ABORTED`, and `ABORTED` is a
    /// value of its own: such a run did not complete its items, it was ENDED by the stop
    /// of the execution around it — so the settings a caller writes on it are recorded,
    /// as they are on one still running, while a run that completed is refused.
    pub fn is_completed(&self) -> bool {
        self.status == MAP_RUN_STATUS_SUCCEEDED || self.status == MAP_RUN_STATUS_FAILED
    }

    /// What this Map Run's ITEMS stand at, as of `now`.
    ///
    /// "A JSON object that contains information about the total number of items, and the
    /// item count for each processing status": an item is counted under the status its
    /// own iteration has reached — PENDING until the run starts it, RUNNING from then
    /// until it finishes, and succeeded or failed from the instant it finished
    /// ([`MapRunItem`]) — so what a caller reads is the progress the run has made rather
    /// than the progress it will have made. The items a stop ABORTED are the ones it
    /// caught in flight, counted when the stop happened.
    pub fn item_tally(&self, now: SystemTime) -> MapRunTally {
        self.tally(
            now,
            self.total_items,
            self.succeeded_items,
            self.failed_items,
            self.aborted_items,
            |item| item.count,
        )
    }

    /// The same for its CHILD WORKFLOW EXECUTIONS: "the count of child workflow
    /// executions for each status", which is this arithmetic over the ITERATIONS rather
    /// than over the items they processed — one iteration is one child execution however
    /// many items an `ItemBatcher` handed it.
    pub fn execution_tally(&self, now: SystemTime) -> MapRunTally {
        self.tally(
            now,
            self.total_executions,
            self.succeeded_executions,
            self.failed_executions,
            self.aborted_executions,
            |_| 1,
        )
    }

    /// One tally over the unfinished items this record still holds: `weigh` is what one
    /// of them counts for in the subject being counted.
    fn tally(
        &self,
        now: SystemTime,
        total: i64,
        succeeded: i64,
        failed: i64,
        aborted: i64,
        weigh: impl Fn(&MapRunItem) -> i64,
    ) -> MapRunTally {
        let running: i64 = match self.is_terminal() {
            // A Map Run that has STOPPED is working on nothing: an item it had started
            // and not finished was caught by whatever ended the run — counted as aborted
            // where a stop of its execution ended it, and otherwise left as the item the
            // run never finished.
            true => 0,
            false => self
                .items
                .iter()
                .filter(|item| item.started_at <= now)
                .map(weigh)
                .sum(),
        };
        let counted = succeeded
            .saturating_add(failed)
            .saturating_add(aborted)
            .saturating_add(running);
        MapRunTally {
            total,
            succeeded,
            failed,
            aborted,
            running,
            pending: total.saturating_sub(counted).max(0),
        }
    }

    /// The bytes this record would retain.
    pub fn measure(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.arn.len()
            + self.execution_arn.len()
            + self.state_machine_arn.len()
            + self.label.len()
            + self.status.len()
            + self
                .items
                .iter()
                .map(|item| {
                    std::mem::size_of::<MapRunItem>()
                        + item.child_arn.as_ref().map_or(0, String::len)
                })
                .sum::<usize>()
            + self.processor_definition.as_ref().map_or(0, String::len)
            + self
                .pending
                .as_ref()
                .map_or(0, |pending| pending.status.len())
    }

    /// Count every item the clock has already finished, and leave `RUNNING` at the
    /// failure that BREACHES the failure budget this record carries.
    ///
    /// Both are owed whether or not anybody called. An item is counted under the
    /// status its iteration reached from the instant it finished, so a Map Run reports
    /// what its items have done so far; and the thresholds a Map Run is running under
    /// are a failure budget, weighed against the failures counted so far
    /// ([`within_tolerated_failures`]) each time one is counted — the thresholds the
    /// record carries NOW, which is what `UpdateMapRun` writes. A Map Run whose
    /// failures are inside that budget keeps running; one whose budget a counted
    /// failure breaches is FAILED from the instant of that failure, rather than only
    /// once every one of its items has finished.
    ///
    /// The budget decides WHEN this Map Run stopped running, and the status it stops
    /// at is the one the walk computed for it: the execution around it reached its own
    /// outcome through the same `Map` state, so the two never come to contradict each
    /// other.
    ///
    /// An item the run is still WORKING on is counted by nothing here: its own child
    /// workflow execution is waiting at an activity task, so it has reached no outcome
    /// for the run to count ([`MapRunItem::due_at`]). The items BEHIND such an one are
    /// counted as they come due all the same — a worker can answer one child's task
    /// before another's, so what one item is waiting for says nothing about the next.
    pub(super) fn advance(&mut self, now: SystemTime) {
        let fails_on_budget = self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.status == MAP_RUN_STATUS_FAILED);
        let mut breached_at: Option<SystemTime> = None;
        let mut working: Vec<MapRunItem> = Vec::new();
        for item in std::mem::take(&mut self.items) {
            let Some(due_at) = item.due_at.filter(|due_at| *due_at <= now) else {
                working.push(item);
                continue;
            };
            // An iteration handed a BATCH processed every item in it, so what it
            // reached is counted for each of them ([`MapRunItem::count`]) — while the
            // CHILD EXECUTION that ran the batch is one execution however many items
            // it was handed.
            if !item.failed {
                self.succeeded_items = self.succeeded_items.saturating_add(item.count);
                self.succeeded_executions = self.succeeded_executions.saturating_add(1);
                continue;
            }
            self.failed_items = self.failed_items.saturating_add(item.count);
            self.failed_executions = self.failed_executions.saturating_add(1);
            if breached_at.is_none()
                && fails_on_budget
                && !within_tolerated_failures(
                    self.failed_items,
                    self.total_items,
                    self.tolerated_failure_count,
                    f64::from(self.tolerated_failure_percentage),
                )
            {
                breached_at = Some(due_at);
            }
        }
        self.items = working;
        if let Some(breached_at) = breached_at.filter(|_| !self.is_terminal()) {
            self.status = MAP_RUN_STATUS_FAILED.to_string();
            self.stop_date = Some(breached_at);
            // The clock owes this Map Run no further status: the budget decided it
            // here, at the failure that breached it.
            self.pending = None;
            return;
        }
        // A Map Run no failure took past its budget reaches the status the walk
        // computed, once its items are all counted and the clock makes it due.
        if self.items.is_empty()
            && self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.due_at <= now)
        {
            self.apply_pending();
        }
    }

    /// Count the item the child workflow execution `child_arn` ran as finished at
    /// `due_at`, and report whether this run holds such an item.
    ///
    /// An item whose child was waiting at an activity task has no instant it is counted
    /// from ([`MapRunItem::due_at`]): what that item reached is what the child reached,
    /// so the reply that carries the child to an outcome is what gives the item its
    /// instant — and the run counts it from there exactly as it counts an item its own
    /// walk ran ([`MapRun::advance`]).
    pub(super) fn resolve_item(
        &mut self,
        child_arn: &str,
        due_at: SystemTime,
        failed: bool,
    ) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| {
            item.due_at.is_none()
                && item
                    .child_arn
                    .as_deref()
                    .is_some_and(|waiting| waiting == child_arn)
        }) else {
            return false;
        };
        item.due_at = Some(due_at);
        item.failed = failed;
        true
    }

    /// Whether this run is still WORKING on an item whose child workflow execution has
    /// not reached an outcome: one waiting at an activity task of its own, which nothing
    /// has answered yet ([`MapRunItem::due_at`]).
    pub fn awaits_a_child(&self) -> bool {
        self.items.iter().any(|item| item.due_at.is_none())
    }

    /// Apply the terminal status the clock now owes.
    ///
    /// `stopDate` is the instant the transition was DUE, not the instant somebody
    /// happened to look, so two callers reading at different times see one value.
    pub(super) fn apply_pending(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        self.status = pending.status;
        self.stop_date = Some(pending.due_at);
    }
}
