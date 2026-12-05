// SPDX-License-Identifier: CC0-1.0

//! WHEN a maintenance window opens the FIRST run its schedule owes it.
//!
//! RULE: a window opens one run per occurrence its `Schedule` names, and the first of those
//! runs — the one a client that has just created the window and registered a task with it is
//! waiting on — is owed from one lead before that occurrence
//! (`crate::state::maintenance_window_runs::FIRST_RUN_LEAD`), so a window whose first
//! occurrence stands inside that lead has run by the time the client reads it, while a window
//! whose first occurrence stands further ahead has not run at all. The lead belongs to the
//! FIRST run alone: a window that has already run opens its next run at the occurrence itself,
//! however close that occurrence stands. Either way ONE occurrence opens exactly ONE run,
//! however often the window is read.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`call`], [`router_with_engine`]) dispatches `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` through the multi-service router.
//!
//! The ONE thing reached through the engine is the window's `CreatedDate`, moved BACK so the
//! series its own schedule names is anchored where a row wants it: the schedule is read against
//! the clock, so ageing the window is how a suite places an occurrence without waiting for one.
//! Nothing here sleeps for a transition: a read that waits looks AGAIN until the condition holds
//! or [`DEADLINE`] passes, and nothing asserts on elapsed time.
//!
//! The rows are tables: they differ along the FORM of the schedule (a one-time `at(...)`
//! instant, a rate in minutes and in hours and in days, a cron naming every fifth minute), how
//! far ahead of the clock the first occurrence stands, and whether the window has already run.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::maintenance_window_runs::FIRST_RUN_LEAD;
use service_com_amazonaws_ssm_amazonssm::state::ComAmazonawsSsmAmazonssmState;
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, router_with_engine, REGION};

/// How long a read that waits for a run to settle keeps looking. Generous: the condition is what
/// this suite waits for, never a span of time.
const DEADLINE: Duration = Duration::from_secs(60);

/// The `MaintenanceWindowExecutionStatus` values a run that has not settled holds — the ones a
/// run the clock has only just opened is in, and what a read waiting for an outcome looks past
/// (`crate::ops::types::MAINTENANCE_WINDOW_EXECUTION_STATUS_VALUES` holds the whole set).
const NON_TERMINAL: [&str; 2] = ["PENDING", "IN_PROGRESS"];

/// How many times a row that expects NO run, or exactly one, looks again: a run opened by the
/// READING rather than by the clock shows up as a second look answering differently.
const LOOKS: usize = 4;

/// Create a maintenance window on `schedule`, register one task with it when `with_task`, and
/// move its `CreatedDate` back by `aged` so the series its schedule names is anchored before the
/// clock.
///
/// Answers the `WindowId`.
async fn window_on(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    name: &str,
    schedule: &str,
    aged: Duration,
    with_task: bool,
) -> String {
    let (status, created) = call(
        router,
        "CreateMaintenanceWindow",
        &json!({
            "Name": name,
            "Schedule": schedule,
            "Duration": 2,
            "Cutoff": 1,
            "AllowUnassociatedTargets": true,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the window must be created, got {status} {created}"
    );
    let window_id = created["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a WindowId, got {created}"))
        .to_string();

    // A run exists to run the window's tasks, so a row that wants one registers a task: a
    // `RUN_COMMAND` task naming no target at all, so there is nothing to run a command ON and
    // the dispatch owes no call into another service — this suite is about WHEN a run opens,
    // not about what a dispatch performs. A window registered with no task opens no run at all,
    // which is how a row asks for a window the clock has left alone.
    if with_task {
        let (status, registered) = call(
            router,
            "RegisterTaskWithMaintenanceWindow",
            &json!({
                "WindowId": window_id,
                "TaskArn": "AWS-UpdateSSMAgent",
                "TaskType": "RUN_COMMAND",
                "Priority": 1,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the task must be registered, got {status} {registered}"
        );
    }

    let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
    let mut store = state.lock();
    let window = store
        .maintenance_window_mut(REGION, &window_id)
        .unwrap_or_else(|| panic!("case {case:?}: the created window must be held"));
    window.created_date = window
        .created_date
        .checked_sub(aged)
        .unwrap_or(window.created_date);
    drop(store);
    window_id
}

/// The runs `window_id` has opened, as `DescribeMaintenanceWindowExecutions` reports them.
async fn runs(router: &MultiServiceRouter, case: &str, window_id: &str) -> Vec<Value> {
    let (status, listed) = call(
        router,
        "DescribeMaintenanceWindowExecutions",
        &json!({ "WindowId": window_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the window's runs must be readable, got {status} {listed}"
    );
    listed["WindowExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Look at `window_id`'s runs again until it holds one at all, or until [`DEADLINE`] passes.
///
/// What a row waits for is the RUN, never a span of time: a window the lead has reached opens it
/// on the first read, and one that never opens it fails the row at the deadline rather than
/// hanging it.
async fn opened_runs(router: &MultiServiceRouter, case: &str, window_id: &str) -> Vec<Value> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let listed = runs(router, case, window_id).await;
        if !listed.is_empty() {
            return listed;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the window to have opened the run its schedule owes it, \
             got {listed:?}"
        );
        ::tokio::task::yield_now().await;
    }
}

/// Look at `window_id`'s runs again until one of them reports a terminal status, or until
/// [`DEADLINE`] passes, and answer every run the window holds then.
async fn settled_runs(router: &MultiServiceRouter, case: &str, window_id: &str) -> Vec<Value> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let listed = runs(router, case, window_id).await;
        if listed.iter().any(|run| {
            run["Status"]
                .as_str()
                .is_some_and(|status| !NON_TERMINAL.contains(&status))
        }) {
            return listed;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the window's run to settle with nothing but the clock \
             running, got {listed:?}"
        );
        ::tokio::task::yield_now().await;
    }
}

/// A one-time `at(...)` body naming the instant `ahead` from now, in the local-date-and-time
/// form that expression states its instant in (`at(yyyy-mm-ddThh:mm:ss)`, read in the window's
/// own zone, which is UTC when it states none).
fn at_in(ahead: Duration) -> String {
    let at = ::chrono::Utc::now()
        + ::chrono::Duration::from_std(ahead).expect("the lead is a chrono duration");
    format!("at({})", at.format("%Y-%m-%dT%H:%M:%S"))
}

/// RULE: a window whose FIRST occurrence stands inside the lead has run by the time its client
/// reads it, and that occurrence opens exactly one run however often the window is read.
#[tokio::test]
async fn a_window_due_inside_the_lead_has_run_by_the_first_read() {
    // (case, the schedule, how far the window's creation is moved back)
    let rows: [(&str, String, Duration); 4] = [
        (
            "a one-time instant a minute ahead",
            at_in(Duration::from_secs(60)),
            Duration::ZERO,
        ),
        (
            "a one-time instant just inside the lead",
            at_in(FIRST_RUN_LEAD - Duration::from_secs(30)),
            Duration::ZERO,
        ),
        (
            // The series is anchored at the creation, so a window created half a period ago
            // has its first occurrence half a period ahead.
            "a rate in minutes whose first occurrence is still ahead",
            "rate(4 minutes)".to_string(),
            Duration::from_secs(120),
        ),
        (
            // Occurrences at every fifth minute of the hour, so the next one stands at most
            // five minutes ahead of the clock however the row is timed.
            "a cron naming every fifth minute, whose next occurrence is still ahead",
            "cron(0/5 * * * ? *)".to_string(),
            Duration::ZERO,
        ),
    ];

    for (ordinal, (case, schedule, aged)) in rows.into_iter().enumerate() {
        let (router, engine) = router_with_engine();
        let window_id = window_on(
            &router,
            &engine,
            case,
            &format!("lead-window-{ordinal}"),
            &schedule,
            aged,
            true,
        )
        .await;

        let listed = opened_runs(&router, case, &window_id).await;
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: one occurrence opens one run, got {listed:?}"
        );
        let status = listed[0]["Status"].as_str().unwrap_or_default();
        assert!(
            NON_TERMINAL.contains(&status),
            "case {case:?}: a run the lead has just opened has not run yet, so it reports a \
             non-terminal status, got {listed:?}"
        );

        // And the run stays the one run of that occurrence: reading again neither opens another
        // nor replaces it.
        let first = listed[0]["WindowExecutionId"].as_str().unwrap_or_default();
        for look in 0..LOOKS {
            let again = runs(&router, case, &window_id).await;
            let ids: Vec<&str> = again
                .iter()
                .filter_map(|run| run["WindowExecutionId"].as_str())
                .collect();
            assert_eq!(
                ids,
                vec![first],
                "case {case:?}: look {look} must report the same single run, got {again:?}"
            );
        }

        // The run the lead opened is a real run of the window: the clock carries it to a
        // terminal status from the instant it opened at, like any other.
        let settled = settled_runs(&router, case, &window_id).await;
        assert_eq!(
            settled.len(),
            1,
            "case {case:?}: the settled window still holds its one run, got {settled:?}"
        );
        let reached = settled[0]["Status"].as_str().unwrap_or_default();
        assert!(
            !NON_TERMINAL.contains(&reached),
            "case {case:?}: expected the run to have settled, got {settled:?}"
        );
    }
}

/// RULE: the same rule's far side — a window whose first occurrence stands FURTHER ahead than
/// the lead has not run, and reading it does not make it run.
#[tokio::test]
async fn a_window_due_beyond_the_lead_has_not_run() {
    // (case, the schedule, how far the window's creation is moved back)
    let rows: [(&str, String, Duration); 4] = [
        (
            "a one-time instant just beyond the lead",
            at_in(FIRST_RUN_LEAD + Duration::from_secs(120)),
            Duration::ZERO,
        ),
        (
            "a one-time instant an hour ahead",
            at_in(Duration::from_secs(3_600)),
            Duration::ZERO,
        ),
        (
            "a rate in days, anchored at a creation nothing moved",
            "rate(30 days)".to_string(),
            Duration::ZERO,
        ),
        (
            // The series is anchored at the creation, so a window created now has its first
            // occurrence a whole period ahead.
            "a rate in hours, anchored at a creation nothing moved",
            "rate(1 hour)".to_string(),
            Duration::ZERO,
        ),
    ];

    for (ordinal, (case, schedule, aged)) in rows.into_iter().enumerate() {
        let (router, engine) = router_with_engine();
        let window_id = window_on(
            &router,
            &engine,
            case,
            &format!("beyond-lead-window-{ordinal}"),
            &schedule,
            aged,
            true,
        )
        .await;

        for look in 0..LOOKS {
            let listed = runs(&router, case, &window_id).await;
            assert!(
                listed.is_empty(),
                "case {case:?}: look {look} expected no run at all, got {listed:?}"
            );
        }
    }
}

/// RULE: the lead belongs to the FIRST run alone — a window that has already run opens its next
/// run at the occurrence itself, even when that occurrence stands inside the lead.
#[tokio::test]
async fn a_window_that_has_run_waits_for_its_next_occurrence() {
    // (case, the schedule, how far the window's creation is moved back) — each row's first
    // occurrence has already passed, and its NEXT one stands inside the lead.
    let rows: [(&str, &str, Duration); 2] = [
        (
            "a rate of two minutes, one period past its first occurrence",
            "rate(2 minutes)",
            Duration::from_secs(130),
        ),
        (
            "a rate of four minutes, just past its first occurrence",
            "rate(4 minutes)",
            Duration::from_secs(250),
        ),
    ];

    for (ordinal, (case, schedule, aged)) in rows.into_iter().enumerate() {
        let (router, engine) = router_with_engine();
        let window_id = window_on(
            &router,
            &engine,
            case,
            &format!("second-run-window-{ordinal}"),
            schedule,
            aged,
            true,
        )
        .await;

        let listed = opened_runs(&router, case, &window_id).await;
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: the one occurrence the clock has reached opens one run, got \
             {listed:?}"
        );

        // The next occurrence stands inside the lead, and the window has run: no second run is
        // opened for it until the clock reaches it, however often the window is read.
        for look in 0..LOOKS {
            let again = runs(&router, case, &window_id).await;
            assert_eq!(
                again.len(),
                1,
                "case {case:?}: look {look} expected the window still to hold its one run, got \
                 {again:?}"
            );
        }
    }
}

/// How often the schedule the series rows use names an occurrence: every fifth minute of the
/// hour, so each occurrence stands on a whole minute a multiple of this many seconds after the
/// epoch — which is what lets a row name the instants of the series exactly.
const EVERY_FIFTH_MINUTE: i64 = 5 * 60;

/// The schedule naming those occurrences.
const FIFTH_MINUTE_SCHEDULE: &str = "cron(0/5 * * * ? *)";

/// The first occurrence of that series standing strictly after `secs`, as a clock reading.
fn next_occurrence_after(secs: i64) -> i64 {
    secs / EVERY_FIFTH_MINUTE * EVERY_FIFTH_MINUTE + EVERY_FIFTH_MINUTE
}

/// The instant `secs` after the epoch, as this service renders an instant that stands on a whole
/// minute in UTC (`MaintenanceWindowStringDateTime`: components below the minute are stated only
/// when they carry something, and UTC is designated `Z`).
fn whole_minute(secs: i64) -> String {
    ::chrono::DateTime::from_timestamp(secs, 0)
        .expect("the instant stands inside the calendar")
        .format("%Y-%m-%dT%H:%MZ")
        .to_string()
}

/// What `GetMaintenanceWindow` reports for `window_id`.
async fn read_window(router: &MultiServiceRouter, case: &str, window_id: &str) -> Value {
    let (status, read) = call(
        router,
        "GetMaintenanceWindow",
        &json!({ "WindowId": window_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the window must be readable, got {status} {read}"
    );
    read
}

/// The upcoming executions `DescribeMaintenanceWindowSchedule` reports for `window_id`.
async fn upcoming(router: &MultiServiceRouter, case: &str, window_id: &str) -> Vec<Value> {
    let (status, listed) = call(
        router,
        "DescribeMaintenanceWindowSchedule",
        &json!({ "WindowId": window_id, "MaxResults": 10 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the window's schedule must be readable, got {status} {listed}"
    );
    listed["ScheduledWindowExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// RULE: an occurrence a run has already been opened for is not one the window will run at
/// again, so what the window reports as its UPCOMING executions — `NextExecutionTime` on a read
/// and on a listing, and the head of its reported schedule — is the series PAST that occurrence,
/// while a window the clock has opened no run for still reports that same occurrence as its next.
///
/// Both rows are on the same schedule and read at the same clock, so the one thing they differ
/// along is whether a run has been opened: the window carrying a task opens the run its first
/// occurrence owes (that occurrence standing inside the lead), and the window carrying none has
/// nothing to open a run for.
#[tokio::test]
async fn the_reported_series_skips_an_occurrence_a_run_was_opened_for() {
    // (case, whether the window carries a task)
    let rows: [(&str, bool); 2] = [
        ("a window whose first occurrence opened a run", true),
        ("a window with nothing to run, so no run was opened", false),
    ];

    for (ordinal, (case, with_task)) in rows.into_iter().enumerate() {
        let (router, engine) = router_with_engine();
        let window_id = window_on(
            &router,
            &engine,
            case,
            &format!("series-window-{ordinal}"),
            FIFTH_MINUTE_SCHEDULE,
            Duration::ZERO,
            with_task,
        )
        .await;

        // Read the window's runs first: a read materialises what the clock owes the window —
        // the run its first occurrence owes when it has a task to run — and a window with
        // nothing to run opens none.
        let opened = runs(&router, case, &window_id).await;
        assert_eq!(
            opened.len(),
            usize::from(with_task),
            "case {case:?}: expected the runs the window owes, got {opened:?}"
        );

        // The clock is read either side of the window read so a row that happens to straddle an
        // occurrence of the series admits either reading of it rather than depending on which
        // side of the instant it fell.
        let before = ::chrono::Utc::now().timestamp();
        let read = read_window(&router, case, &window_id).await;
        let after = ::chrono::Utc::now().timestamp();
        let created = read["CreatedDate"]
            .as_f64()
            .unwrap_or_else(|| panic!("case {case:?}: the read reports a CreatedDate, got {read}"))
            as i64;
        // The window carrying a task has a run of the first occurrence of its series, so the
        // next execution it will actually run at is the one AFTER that occurrence; the window
        // carrying none has run nothing, so its next execution is the first occurrence still
        // ahead of the clock.
        let wanted: Vec<String> = if with_task {
            vec![whole_minute(
                next_occurrence_after(created) + EVERY_FIFTH_MINUTE,
            )]
        } else {
            [before, after]
                .into_iter()
                .map(|at| whole_minute(next_occurrence_after(created.max(at))))
                .collect()
        };

        let reported = read["NextExecutionTime"].as_str().unwrap_or_default();
        assert!(
            wanted.iter().any(|want| want == reported),
            "case {case:?}: expected the next execution the window will actually run at, one of \
             {wanted:?}, got {read}"
        );

        // A listing of the windows reports the same next execution as the single read...
        let (status, listed) = call(&router, "DescribeMaintenanceWindows", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the windows must be listable, got {status} {listed}"
        );
        let identity = listed["WindowIdentities"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .find(|window| window["WindowId"].as_str() == Some(window_id.as_str()))
            .unwrap_or_else(|| panic!("case {case:?}: the listing holds the window, got {listed}"));
        assert_eq!(
            identity["NextExecutionTime"].as_str(),
            Some(reported),
            "case {case:?}: a listing and a read report one next execution, got {identity}"
        );

        // ...and the window's own reported schedule starts at it.
        let scheduled = upcoming(&router, case, &window_id).await;
        assert_eq!(
            scheduled.first().and_then(|at| at["ExecutionTime"].as_str()),
            Some(reported),
            "case {case:?}: expected the reported schedule to start at the next execution, got \
             {scheduled:?}"
        );
    }
}
