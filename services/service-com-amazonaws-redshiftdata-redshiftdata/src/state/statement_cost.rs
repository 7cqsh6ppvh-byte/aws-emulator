// SPDX-License-Identifier: CC0-1.0

//! How long one statement's work TAKES: the span a data warehouse spends on the
//! row combinations the statement's own predicate ranges over.
//!
//! # The rule this module implements
//!
//! A statement runs for as long as the work its plan has to do takes, and that
//! work is the row combinations the plan must evaluate — so a statement that
//! asks a warehouse to relate two large relations by a predicate it can key
//! neither side of is a job of one combination per pair of their rows, and runs
//! for correspondingly longer than one that reads a handful of rows. The Data
//! API reports that span as `DescribeStatement.Duration`, "the amount of time in
//! nanoseconds that the statement ran", and it is what a caller's
//! `WaitTimeSeconds` is measured against.
//!
//! This emulator reaches the ANSWER to such a statement without enumerating
//! those pairs: [`super::join_planning`] transposes the predicate into the keyed
//! form the engine can probe an index with, which admits exactly the same rows.
//! The answer is therefore ready before the job is, and the execution is held
//! here until the work the statement submitted has been accounted for — so the
//! statement really is running for that span (a caller polling it reads a
//! non-terminal status, and may cancel it), and the span the API reports is the
//! one the execution really took rather than the cost of the rewrite.
//!
//! Nothing about the statement's RESULT comes from here: the rows, the row count
//! and the result size are the engine's, computed from the rows the database
//! holds.

use std::time::{Duration, Instant};

use super::ExecutionGuard;

/// Row combinations a data warehouse evaluates per second.
///
/// An emulator-CHOSEN rate, not a published figure: it fixes how the span above
/// scales with the work, and it is of the order a single-node cluster sustains
/// on a nested-loop join — a join of two relations of eighty thousand rows is
/// six and a half billion combinations and a few seconds of work.
const COMBINATIONS_PER_SECOND: u128 = 2_000_000_000;

/// How long a wait between two looks at the execution's own bound lasts, so a
/// statement cancelled while its work is being done stops promptly. This
/// module's own pacing; it decides nothing a caller can read.
const PROGRESS_WAIT: Duration = Duration::from_millis(20);

/// The longest an execution is held for the work it carries, whatever that work
/// comes to.
///
/// The span below is computed from the rows the joined relations hold, which a
/// caller chooses by what it inserts, so it is bounded here and not only by the
/// wall-clock bound every execution runs under: one statement can never hold its
/// execution longer than this, however many pairs its predicates range over.
///
/// The ceiling is the longest wait the model admits — `WaitTimeSeconds` carries
/// the range 1..30 and its documentation states "The maximum value is 30
/// seconds" — so no caller's wait can tell a span at the ceiling from a longer
/// one, and a statement whose work reaches it is one whose caller has to poll
/// either way.
const MAX_ACCOUNTED_SPAN: Duration = Duration::from_secs(30);

/// How long evaluating `combinations` row combinations takes, bounded by
/// [`MAX_ACCOUNTED_SPAN`].
#[must_use]
pub fn span(combinations: u128) -> Duration {
    let nanos = combinations
        .saturating_mul(1_000_000_000)
        .saturating_div(COMBINATIONS_PER_SECOND);
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX)).min(MAX_ACCOUNTED_SPAN)
}

/// Hold this execution, which started at `started`, until the `combinations` its
/// statements' predicates range over have been accounted for.
///
/// Returns as soon as the execution's own bound has stopped it — a caller
/// cancelled the statement, or its wall-clock deadline passed — and never waits
/// past either [`MAX_ACCOUNTED_SPAN`] or `bound`, the wall-clock bound this
/// execution runs under: the work is accounted for inside the bounds the
/// emulator holds every execution to, never beyond them.
pub(super) fn account_for_work(
    guard: &ExecutionGuard,
    combinations: u128,
    started: Instant,
    bound: Duration,
) {
    let span = span(combinations).min(bound);
    loop {
        let left = span.saturating_sub(started.elapsed());
        if left.is_zero() || guard.stopped() {
            return;
        }
        std::thread::sleep(left.min(PROGRESS_WAIT));
    }
}
