// SPDX-License-Identifier: CC0-1.0

//! What a report of progress a worker makes only AFTER doing some of its work does to the
//! window a callback (`.waitForTaskToken`) task's `HeartbeatSeconds` opened when the token was
//! handed over.
//!
//! RULE: "this action resets the Heartbeat clock" (`SendTaskHeartbeat`), and
//! "HeartbeatSeconds […] if more time than the specified seconds elapses between heartbeats
//! from the task, this state fails with a States.Timeout error name". The member bounds the
//! IDLE span between two reports of progress — the FIRST of which is measured from the
//! instant the token was handed to the work — and never the span the work takes in all: a
//! worker whose every idle span stays inside the window settles its task however many
//! windows' worth of work it does, and only a window nothing reported progress inside closes
//! the task, with `States.Timeout` and the work family's own timeout event.
//!
//! This is the table of that rule's rows whose worker reports NOTHING before it starts
//! working, so the window a heartbeat has to start again is the one the HAND-OVER opened —
//! which is what a deadline pinned to the hand-over, `HeartbeatSeconds` degenerating into a
//! hard maximum task duration, fails on. The rows of the same rule whose worker reports
//! progress as soon as it holds the token are [`crate::callback_heartbeat_window`]'s own, and
//! this table is driven through that suite's worker, warm-up and assertions
//! ([`given_warm_worker`], [`assert_window_row`]), so the Lambda handler holding the token
//! and the harness around it exist once: Step Functions and Lambda over ONE engine, the
//! worker really running and really taking the spans it is asked for.
//!
//! The rows differ along what the rule generalises over: how long the worker works BEFORE its
//! first report of progress (under half the window, four times the whole window), how many
//! reports it makes in all (three, two, none this service can answer), the length of the
//! window (ten, eight and two seconds) and how much work it does after the last of them. Each
//! settled row's work adds up to MORE than one window while every idle span of it stays
//! inside HALF of one — the first of those spans covering this emulator's own start-up of the
//! invocation as well — so neither a slow nor a loaded host decides a row.

use crate::callback_heartbeat_window::{assert_window_row, given_warm_worker, Ends, Row};
use crate::lambda_task_control_flow::Chain;

const ROWS: &[Row] = &[
    // The shape the rule is stated about: the worker works before reporting anything, reports
    // progress inside the window the hand-over opened, and keeps reporting while it works more
    // than one window's worth in all.
    Row {
        case: "the first report of progress made after some of the work, over more work in all \
               than the window allows",
        heartbeat_seconds: 10,
        timeout_seconds: None,
        reports_at_once: false,
        beats: &[4.0, 4.0],
        then: 4.0,
        ends: Ends::Settled,
    },
    // The same, over a shorter window and more reports of progress: the member bounds idle
    // time, so it caps the task's duration at nothing however late the first report comes.
    Row {
        case: "progress reported after each of several spans of work, the first of them after \
               the work had begun",
        heartbeat_seconds: 8,
        timeout_seconds: None,
        reports_at_once: false,
        beats: &[3.0, 3.0, 3.0],
        then: 3.0,
        ends: Ends::Settled,
    },
    // The other side of the same rule: the first report of progress comes long after the
    // window the hand-over opened ran out, so nothing reported progress inside that window and
    // the task is closed by the bound its state declared — a late report saves nothing.
    Row {
        case: "a worker whose first report of progress comes well after the window the \
               hand-over opened",
        heartbeat_seconds: 2,
        timeout_seconds: None,
        reports_at_once: false,
        beats: &[8.0],
        then: 0.0,
        ends: Ends::TimedOut,
    },
];

/// Every row: a report of progress made after some of the work starts the window the
/// hand-over opened again, so a worker that keeps reporting inside it settles its task
/// however much work it does in all, while a window nothing reported progress inside closes
/// the task with `States.Timeout`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_heartbeat_sent_after_working_restarts_the_handover_window() {
    let chain = Chain::new();
    let function = given_warm_worker(&chain).await;
    for (index, row) in ROWS.iter().enumerate() {
        // Each settled row is evidence of the rule only where its work really outlasts the
        // window it declares, which is what a deadline pinned to the hand-over would close it
        // inside.
        let worked: f64 = row.beats.iter().sum::<f64>() + row.then;
        assert!(
            row.ends != Ends::Settled || worked > row.heartbeat_seconds as f64,
            "case {:?}: a settled row must work longer than its {}s window in all, got {worked}s",
            row.case,
            row.heartbeat_seconds
        );
        assert_window_row(
            &chain,
            &format!("heartbeat-after-work-{index}"),
            &function,
            row,
        )
        .await;
    }
}
