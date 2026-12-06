// SPDX-License-Identifier: CC0-1.0

//! What a maintenance window will RUN AT, for the two things a window states it with: the
//! wildcards this service's own cron dialect documents, and the ISO-8601 Extended instants
//! that bound the interval the window is active over.
//!
//! ONE rule spans this suite: every `Schedule` and every activation bound the write path
//! ACCEPTS names the instants it names, so the window's upcoming executions — the
//! `NextExecutionTime` a read and a listing report, the series
//! `DescribeMaintenanceWindowSchedule` reports and the runs the service opens — are computed
//! from them.
//!
//! * The dialect's day statements are the ones the service's cron-and-rate reference
//!   publishes: `L` (the last day of the month, and the last day of the week in the
//!   day-of-week field), `LW` (the last WEEKDAY of the month), `<day>W` (the weekday nearest
//!   a day of the month) and `<day-of-week>#<nth>` (the nth such weekday of the month) — the
//!   form AWS documents a `ScheduleOffset` against.
//! * A bound is "The date and time, in ISO-8601 Extended format"
//!   (`CreateMaintenanceWindow$StartDate`), so every spelling that format admits names the
//!   same instant: a time of day stopping at the second, the minute or the hour, a fractional
//!   second, a date on its own, and a zone written as `Z`, as `±hh`, as `±hhmm` or as
//!   `±hh:mm` — with no zone at all read in the window's own.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`call`], [`router`], [`router_with_engine`]) dispatches `POST /`
//! with `X-Amz-Target: AmazonSSM.<Operation>` through the multi-service router. Every window
//! is activated well in the future, so the instants asserted are the same whenever the suite
//! runs and however fast the host is.
//!
//! The ONE thing reached through the engine is the window's `CreatedDate`, moved BACK so an
//! occurrence its own dialect schedule named has already passed: that is how the run such a
//! schedule owes is asked for without waiting for a month to end. Nothing here sleeps for a
//! transition — a read that waits looks AGAIN until the condition holds or [`DEADLINE`]
//! passes — and nothing asserts on elapsed time.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::ComAmazonawsSsmAmazonssmState;
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, router, router_with_engine, REGION};

/// How long a read that waits for a run keeps looking. Generous: the condition is what the
/// suite waits for, never a span of time.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long such a read waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(100);

/// When the windows of the dialect table become active: the instant their series is searched
/// from, so every instant asserted below is fixed rather than relative to the clock.
///
/// 2035-01-01T00:00:00Z, a Monday — which is what makes the weekdays of January 2035 the ones
/// the rows name.
const ACTIVE_FROM: &str = "2035-01-01T00:00:00Z";

/// The modelled `MaintenanceWindowExecutionStatus` values, which is what the status of a run
/// this service reports has to be one of.
const EXECUTION_STATUSES: [&str; 8] = [
    "PENDING",
    "IN_PROGRESS",
    "SUCCESS",
    "FAILED",
    "TIMED_OUT",
    "CANCELLING",
    "CANCELLED",
    "SKIPPED_OVERLAPPING",
];

/// Create a maintenance window carrying `members` beside its name and schedule, returning the
/// `WindowId` the create minted.
async fn create_window(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    schedule: &str,
    members: Value,
) -> String {
    let mut body = json!({
        "Name": name,
        "Schedule": schedule,
        "Duration": 2,
        "Cutoff": 1,
        "AllowUnassociatedTargets": true,
    });
    for (member, value) in members.as_object().cloned().unwrap_or_default() {
        body[member] = value;
    }
    let (status, created) = call(router, "CreateMaintenanceWindow", &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the window must be created, got {status} {created}"
    );
    created["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a WindowId, got {created}"))
        .to_string()
}

/// `GetMaintenanceWindow` for `window_id`.
async fn read_window(router: &MultiServiceRouter, case: &str, window_id: &str) -> Value {
    let (status, read) = call(router, "GetMaintenanceWindow", &json!({ "WindowId": window_id })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the window must read back, got {status} {read}"
    );
    read
}

/// The `MaintenanceWindowIdentity` the account's listing reports for the window named `name`.
async fn listed_window(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let (status, listed) = call(
        router,
        "DescribeMaintenanceWindows",
        &json!({ "Filters": [{ "Key": "Name", "Values": [name] }] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the listing must succeed, got {status} {listed}"
    );
    listed["WindowIdentities"]
        .as_array()
        .and_then(|identities| identities.first())
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the created window must be listed, got {listed}"))
}

/// The first of the upcoming executions `DescribeMaintenanceWindowSchedule` reports for
/// `window_id`, or `None` for a window it reports none for.
async fn first_upcoming(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
) -> Option<String> {
    let (status, upcoming) = call(
        router,
        "DescribeMaintenanceWindowSchedule",
        &json!({ "WindowId": window_id, "MaxResults": 1 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the schedule report must succeed, got {status} {upcoming}"
    );
    upcoming["ScheduledWindowExecutions"]
        .as_array()
        .and_then(|executions| executions.first())
        .and_then(|first| first["ExecutionTime"].as_str())
        .map(str::to_string)
}

/// RULE, for the schedule: a `cron(...)` body carrying one of the dialect's day statements
/// names the days that statement names, so the window's next execution is the first instant
/// on one of them — and a `ScheduleOffset` waits whole days after it, which is the form AWS
/// documents the offset against.
///
/// The rows differ along which statement the body carries, which field carries it, whether the
/// day it names falls at a weekend, the month and the zone the body is read in, the seconds the
/// body states itself, and the days the window waits.
#[tokio::test]
async fn a_dialect_schedule_names_the_days_its_statement_names() {
    let router = router();
    // (case, the schedule, the days the window waits, the instant it next runs at)
    let rows: [(&str, &str, Option<i64>, &str); 12] = [
        // The nth weekday of the month, which is the body AWS's own `ScheduleOffset`
        // documentation is written around. The Tuesdays of January 2035 are the 2nd, 9th,
        // 16th, 23rd and 30th, so the third is the 16th.
        (
            "the third Tuesday of the month",
            "cron(30 23 ? * TUE#3 *)",
            None,
            "2035-01-16T23:30Z",
        ),
        (
            "the same body waiting two days",
            "cron(30 23 ? * TUE#3 *)",
            Some(2),
            "2035-01-18T23:30Z",
        ),
        (
            "the same body waiting the longest wait",
            "cron(30 23 ? * TUE#3 *)",
            Some(6),
            "2035-01-22T23:30Z",
        ),
        (
            "the first Monday of the month, which January 2035 opens on",
            "cron(0 8 ? * MON#1 *)",
            None,
            "2035-01-01T08:00Z",
        ),
        (
            "the fifth Friday of a month that holds one",
            "cron(0 8 ? * FRI#5 *)",
            None,
            "2035-03-30T08:00Z",
        ),
        // The last day of the month, and its last WEEKDAY — which differ exactly when the
        // month ends at a weekend. March 2035 ends on Saturday the 31st.
        (
            "the last day of a month that ends at the weekend",
            "cron(0 8 L 3 ? *)",
            None,
            "2035-03-31T08:00Z",
        ),
        (
            "the last weekday of that same month",
            "cron(0 8 LW 3 ? *)",
            None,
            "2035-03-30T08:00Z",
        ),
        (
            "the last day of a month that ends on a weekday",
            "cron(0 8 L 1 ? *)",
            None,
            "2035-01-31T08:00Z",
        ),
        // The weekday nearest a day of the month: back to the Friday before a Saturday, on to
        // the Monday after a Sunday, and the other way when the move would leave the month —
        // the 1st of April 2035 is a Sunday, so its nearest weekday is the 2nd.
        (
            "the weekday nearest a Saturday",
            "cron(0 8 13W 1 ? *)",
            None,
            "2035-01-12T08:00Z",
        ),
        (
            "the weekday nearest a Sunday",
            "cron(0 8 14W 1 ? *)",
            None,
            "2035-01-15T08:00Z",
        ),
        (
            "the weekday nearest a first of the month that is a Sunday",
            "cron(0 8 1W 4 ? *)",
            None,
            "2035-04-02T08:00Z",
        ),
        // The last day of the WEEK, which the day-of-week field's own bare `L` names: the
        // Saturdays, the first of which is the 6th of January 2035.
        (
            "the last day of the week",
            "cron(0 8 ? * L *)",
            None,
            "2035-01-06T08:00Z",
        ),
    ];

    for (ordinal, (case, schedule, offset, expected)) in rows.into_iter().enumerate() {
        let name = format!("dialect-day-{ordinal}");
        let mut members = json!({ "StartDate": ACTIVE_FROM });
        if let Some(offset) = offset {
            members["ScheduleOffset"] = json!(offset);
        }
        let window = create_window(&router, case, &name, schedule, members).await;

        let read = read_window(&router, case, &window).await;
        assert_eq!(
            read["NextExecutionTime"].as_str(),
            Some(expected),
            "case {case:?} ({schedule}): expected the window to next run at {expected}, got {read}"
        );
        // The listing of the account's windows and the report of the window's upcoming
        // executions answer from the same series as the single read.
        let identity = listed_window(&router, case, &name).await;
        assert_eq!(
            identity["NextExecutionTime"].as_str(),
            Some(expected),
            "case {case:?} ({schedule}): the listing must report the same instant, got {identity}"
        );
        let upcoming = first_upcoming(&router, case, &window).await;
        assert_eq!(
            upcoming.as_deref(),
            Some(expected),
            "case {case:?} ({schedule}): the upcoming executions must start at {expected}, got \
             {upcoming:?}"
        );
    }
}

/// RULE, for the SECONDS such a body may state in front of the six documented fields: they are
/// read where every other field of the body is, so a dialect body stating them opens at that
/// second.
#[tokio::test]
async fn a_dialect_body_states_its_own_seconds() {
    let router = router();
    // (case, the schedule, the instant the window next runs at)
    let rows: [(&str, &str, &str); 3] = [
        (
            "the six documented fields, so the seconds are supplied",
            "cron(0 8 L 3 ? *)",
            "2035-03-31T08:00Z",
        ),
        (
            "a seconds field of its own in front of them",
            "cron(45 0 8 L 3 ? *)",
            "2035-03-31T08:00:45Z",
        ),
        (
            "a seconds field in front of a day-of-week statement",
            "cron(15 30 23 ? * TUE#3 *)",
            "2035-01-16T23:30:15Z",
        ),
    ];

    for (ordinal, (case, schedule, expected)) in rows.into_iter().enumerate() {
        let name = format!("dialect-seconds-{ordinal}");
        let window = create_window(
            &router,
            case,
            &name,
            schedule,
            json!({ "StartDate": ACTIVE_FROM }),
        )
        .await;
        let read = read_window(&router, case, &window).await;
        assert_eq!(
            read["NextExecutionTime"].as_str(),
            Some(expected),
            "case {case:?} ({schedule}): expected the window to next run at {expected}, got {read}"
        );
    }
}

/// RULE, for the zone: a dialect body is read in the zone the window states its schedule in,
/// so the day its statement names is the day THERE and the time of day falls at that time of
/// day there.
#[tokio::test]
async fn a_dialect_schedule_is_read_in_the_windows_own_zone() {
    let router = router();
    // (case, the zone the window states, the instant it next runs at)
    let rows: [(&str, Option<&str>, &str); 4] = [
        ("a window stating no zone", None, "2035-01-16T23:30Z"),
        ("a window stating UTC", Some("UTC"), "2035-01-16T23:30Z"),
        (
            "a window read in a western zone",
            Some("America/Los_Angeles"),
            "2035-01-16T23:30-08:00",
        ),
        (
            "a window read in an eastern zone",
            Some("Asia/Seoul"),
            "2035-01-16T23:30+09:00",
        ),
    ];

    for (ordinal, (case, zone, expected)) in rows.into_iter().enumerate() {
        let name = format!("dialect-zone-{ordinal}");
        let mut members = json!({ "StartDate": ACTIVE_FROM });
        if let Some(zone) = zone {
            members["ScheduleTimezone"] = json!(zone);
        }
        let window = create_window(
            &router,
            case,
            &name,
            "cron(30 23 ? * TUE#3 *)",
            members,
        )
        .await;
        let read = read_window(&router, case, &window).await;
        assert_eq!(
            read["NextExecutionTime"].as_str(),
            Some(expected),
            "case {case:?}: expected the window to next run at {expected}, got {read}"
        );
    }
}

/// RULE, for the bounds: an activation stated in ANY spelling ISO-8601 Extended admits names
/// the instant it names, so the window's next execution is the same for every spelling of one
/// instant — and the stated text is still echoed exactly as the create wrote it.
///
/// The rows differ along the component the text stops at, the fractional second it carries, the
/// form of its zone and the zone it states the instant in. Every row names 2035-03-01T00:00:00Z
/// or an instant inside the minute after it, so the window next runs at 08:00 that day.
#[tokio::test]
async fn an_activation_is_read_in_every_iso_8601_extended_spelling() {
    let router = router();
    // (case, the activation as the create states it)
    let rows: [(&str, &str); 10] = [
        ("a whole second at UTC", "2035-03-01T00:00:00Z"),
        ("a zero fractional second", "2035-03-01T00:00:00.000Z"),
        ("a fractional second of six digits", "2035-03-01T00:00:00.123456Z"),
        ("a numeric zero offset", "2035-03-01T00:00:00+00:00"),
        ("a numeric offset written without its colon", "2035-03-01T00:00:00+0000"),
        ("a numeric offset of hours alone", "2035-03-01T00:00:00+00"),
        ("the same instant stated in a western zone", "2035-02-28T19:00:00-05:00"),
        ("a time of day stopping at the minute", "2035-03-01T00:00Z"),
        ("a time of day stopping at the hour", "2035-03-01T00Z"),
        ("a date with no time of day, which is the start of it", "2035-03-01"),
    ];

    for (ordinal, (case, stated)) in rows.into_iter().enumerate() {
        let name = format!("activation-spelling-{ordinal}");
        let window = create_window(
            &router,
            case,
            &name,
            "cron(0 8 * * ? *)",
            json!({ "StartDate": stated }),
        )
        .await;
        let read = read_window(&router, case, &window).await;
        assert_eq!(
            read["StartDate"].as_str(),
            Some(stated),
            "case {case:?}: the stated activation must be echoed exactly, got {read}"
        );
        assert_eq!(
            read["NextExecutionTime"].as_str(),
            Some("2035-03-01T08:00Z"),
            "case {case:?} ({stated}): expected the window to next run at 2035-03-01T08:00Z, \
             got {read}"
        );
    }

    // A bound carrying no zone of its own is read in the window's own zone, so the same text
    // names a different instant for a window whose schedule is read elsewhere.
    let case = "an activation with no zone, in a western zone";
    let window = create_window(
        &router,
        case,
        "activation-local-zone",
        "cron(0 8 * * ? *)",
        json!({
            "StartDate": "2035-03-01T00:00:00",
            "ScheduleTimezone": "America/Los_Angeles",
        }),
    )
    .await;
    let read = read_window(&router, case, &window).await;
    assert_eq!(
        read["NextExecutionTime"].as_str(),
        Some("2035-03-01T08:00-08:00"),
        "case {case:?}: expected the window to next run at 08:00 in its own zone, got {read}"
    );

    // Text that names no instant in any of those spellings leaves the interval the window
    // would run in unknown, so no next execution is reported for it — and the text is still
    // echoed as the create stated it.
    let case = "an activation stated in no readable form";
    let window = create_window(
        &router,
        case,
        "activation-unreadable",
        "cron(0 8 * * ? *)",
        json!({ "StartDate": "whenever" }),
    )
    .await;
    let read = read_window(&router, case, &window).await;
    assert_eq!(
        read["StartDate"].as_str(),
        Some("whenever"),
        "case {case:?}: the stated activation must be echoed exactly, got {read}"
    );
    assert!(
        read.get("NextExecutionTime").is_none(),
        "case {case:?}: a window whose stated bound names no instant reports no next \
         execution, got {read}"
    );
}

/// RULE, for the INACTIVATION: the same spellings bound the interval at its far end, so a
/// window whose inactivation has passed will not run again whichever spelling states it, and
/// one whose inactivation is still ahead runs on its schedule.
#[tokio::test]
async fn an_inactivation_is_read_in_every_iso_8601_extended_spelling() {
    let router = router();
    // (case, the inactivation as the create states it, the window will run again)
    let rows: [(&str, &str, bool); 6] = [
        ("an inactivation long past, to the second", "2020-01-01T00:00:00Z", false),
        ("an inactivation long past, to the minute", "2020-01-01T00:00Z", false),
        ("an inactivation long past, as a date alone", "2020-01-01", false),
        (
            "an inactivation long past, offset without its colon",
            "2020-01-01T00:00:00+0000",
            false,
        ),
        ("an inactivation far ahead, to the second", "2099-01-01T00:00:00Z", true),
        ("an inactivation far ahead, as a date alone", "2099-01-01", true),
    ];

    for (ordinal, (case, stated, runs_again)) in rows.into_iter().enumerate() {
        let name = format!("inactivation-spelling-{ordinal}");
        let window = create_window(
            &router,
            case,
            &name,
            "cron(0 8 * * ? *)",
            json!({ "EndDate": stated }),
        )
        .await;
        let read = read_window(&router, case, &window).await;
        assert_eq!(
            read.get("NextExecutionTime").is_some(),
            runs_again,
            "case {case:?} ({stated}): expected a next execution to be reported: {runs_again}, \
             got {read}"
        );
    }
}

/// RULE, for what such a schedule DOES: a dialect body is a schedule the service runs the
/// window on, so an occurrence of it the clock has reached opens a run that is readable by the
/// id it was executed under — the statement names days, not merely a value a read reports.
#[tokio::test]
async fn a_dialect_schedule_opens_the_run_the_day_it_names_owes() {
    let (router, engine) = router_with_engine();
    let case = "a window on the last day of every month";
    // Every month ends, so a window that has been scheduled for more than one month is owed a
    // run of the last day of a month whatever day the suite runs on.
    let window = create_window(
        &router,
        case,
        "dialect-run-window",
        "cron(0 0 L * ? *)",
        json!({}),
    )
    .await;
    let (status, registered) = call(
        &router,
        "RegisterTaskWithMaintenanceWindow",
        &json!({
            "WindowId": window,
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
    age_window(&engine, case, &window, Duration::from_secs(70 * 86_400));

    let listed = runs_until(&router, case, &window, "a run of the day its schedule named").await;
    let run = listed
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: a listed run must be reported, got {listed:?}"));
    let status_reported = run["Status"].as_str().unwrap_or_default().to_string();
    assert!(
        EXECUTION_STATUSES.contains(&status_reported.as_str()),
        "case {case:?}: a run's status must be a modelled one, got {status_reported:?}"
    );
    let execution_id = run["WindowExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a listed run names its id, got {run}"));

    // The run is backed by state of its own: it reads back by the id it was executed under.
    let (status, read) = call(
        &router,
        "GetMaintenanceWindowExecution",
        &json!({ "WindowExecutionId": execution_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the run must read back by its id, got {status} {read}"
    );
    assert_eq!(
        read["WindowExecutionId"].as_str(),
        Some(execution_id),
        "case {case:?}: the read must report the run it was asked for, got {read}"
    );
    assert!(
        read["TaskIds"]
            .as_array()
            .is_some_and(|task_ids| !task_ids.is_empty()),
        "case {case:?}: the run must carry the task execution it dispatched, got {read}"
    );
}

/// Move `window_id`'s `CreatedDate` back by `aged`, so the occurrences its stored schedule
/// names have already passed.
///
/// The schedule is read against the clock and the search for what a window still owes starts at
/// its creation, so this is the controllable clock this suite drives the scheduler with —
/// rather than waiting for a month to end.
fn age_window(engine: &Arc<engine::InMemoryEngine>, case: &str, window_id: &str, aged: Duration) {
    let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
    let mut store = state.lock();
    let window = store
        .maintenance_window_mut(REGION, window_id)
        .unwrap_or_else(|| panic!("case {case:?}: the created window must be held"));
    window.created_date = window
        .created_date
        .checked_sub(aged)
        .unwrap_or(window.created_date);
}

/// Look at `window_id`'s runs again until it holds one, or [`DEADLINE`] passes.
async fn runs_until(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
    what: &str,
) -> Vec<Value> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, listed) = call(
            router,
            "DescribeMaintenanceWindowExecutions",
            &json!({ "WindowId": window_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the listing must succeed, got {status} {listed}"
        );
        let runs: Vec<Value> = listed["WindowExecutions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if !runs.is_empty() {
            return runs;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what} with nothing but the clock running, got {listed}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}
