// SPDX-License-Identifier: CC0-1.0

//! The SCHEDULE EXPRESSION this service reads, end to end through both writes that take one:
//! `CreateAssociation` (a State Manager association's `ScheduleExpression`) and
//! `CreateMaintenanceWindow` (a window's `Schedule`).
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — and every accepted expression is read back through the
//! operation that reports the resource, so an expression the write accepted is one the store
//! holds and a later reader answers from.
//!
//! The rule under test, asserted over a TABLE whose rows differ along the FORM the expression
//! takes, the number of fields a cron body states, which field carries the value, how the
//! unit of a rate is spelled, how long an interval it names, and which of the two writes takes
//! it:
//!
//! **Systems Manager reads a schedule expression in the forms it supports — `rate(<value>
//! <unit>)`, `cron(<fields>)` and the one-shot `at(<instant>)` — and a `cron(...)` body states
//! either the six fields the service's cron-and-rate reference documents ([Minutes] [Hours]
//! [Day_of_Month] [Month] [Day_of_Week] [Year]) or those six with the SECONDS its parser reads
//! in front of them.** One reading answers for every expression this service takes, so an
//! expression one write accepts is one the other accepts, and a value stating none of those
//! forms is refused by both.

use serde_json::{json, Value};

use crate::parameter_store::{call_in_region, error_code, router, REGION};

/// A command document Systems Manager publishes whose every parameter carries a default, so a
/// create that supplies none satisfies it (`state::PUBLISHED_DOCUMENTS`).
const DOCUMENT: &str = "AWS-UpdateSSMAgent";

/// The error an association create refuses a value that states no schedule with
/// (`CreateAssociation`'s modelled `InvalidSchedule`).
const ASSOCIATION_REFUSAL: &str = "InvalidSchedule";

/// The error a window create refuses the same value with: its model declares no error for the
/// schedule, so the refusal travels through the shape-level envelope.
const WINDOW_REFUSAL: &str = "ValidationException";

/// An instant far enough ahead that the first occurrence of a window's schedule is the same
/// whenever this suite runs, however fast the host is: 2035-01-01 is a Monday.
const ACTIVE_FROM: &str = "2035-01-01T00:00:00Z";

/// One row of the layout table: the case it names, the expression it submits, and whether
/// this service reads a schedule in it.
struct Layout {
    /// What the row is about.
    case: &'static str,
    /// The expression both writes are handed.
    expression: &'static str,
    /// Whether the expression states a schedule this service reads.
    served: bool,
}

/// Every layout the rule spans: the two cron layouts (the six documented fields, and those six
/// with the seconds in front) over the fields and wildcards a body may carry, both spellings of
/// every rate unit, the one-shot instant, and values stating none of those forms.
fn layouts() -> Vec<Layout> {
    let row = |case, expression, served| Layout {
        case,
        expression,
        served,
    };
    vec![
        // The six documented fields: [Minutes] [Hours] [Day_of_Month] [Month] [Day_of_Week]
        // [Year].
        row("the six documented fields", "cron(0 8 ? * MON *)", true),
        row("a step among those six", "cron(0/15 * ? * * *)", true),
        row("a day-of-week range", "cron(30 9 ? * MON-FRI *)", true),
        row("a named month and a year", "cron(15 2 1 JAN ? 2035)", true),
        // The service's own cron dialect: the last day, the nearest weekday and the nth
        // weekday of the month.
        row("the last day of the month", "cron(0 8 L * ? *)", true),
        row("the nearest weekday to a day", "cron(0 8 15W * ? *)", true),
        row("the third Tuesday of the month", "cron(30 23 ? * TUE#3 *)", true),
        // The same bodies with the seconds field the service's cron parser reads in front.
        row("the seconds in front of those six", "cron(0 0 8 ? * MON *)", true),
        row("a seconds field of its own", "cron(45 0 8 ? * MON *)", true),
        row("a step of seconds", "cron(0/20 0 8 ? * MON *)", true),
        row("the seconds in front of a dialect body", "cron(0 0 8 L * ? *)", true),
        // Rate expressions, in either spelling of each unit the reference names.
        row("a rate of minutes", "rate(45 minutes)", true),
        row("a rate of one minute", "rate(1 minute)", true),
        row("minutes spelled in the singular", "rate(45 minute)", true),
        row("a rate of hours", "rate(6 hours)", true),
        row("hours spelled in the plural for one", "rate(1 hours)", true),
        row("a rate of days", "rate(7 days)", true),
        row("a rate of one day", "rate(1 day)", true),
        // The one-shot form.
        row("a one-shot instant", "at(2035-03-04T05:06:07)", true),
        // A body of neither cron layout.
        row("five fields, so no year", "cron(0 8 1 * ?)", false),
        row("eight fields", "cron(0 0 8 1 * ? * *)", false),
        row("no field at all", "cron()", false),
        // A field no grammar reads where it stands, in each layout.
        row("an hour that is no hour", "cron(0 99 ? * MON *)", false),
        row("a month that is no month", "cron(0 8 * SMARCH ? *)", false),
        row("seconds that are no second", "cron(60 0 8 ? * MON *)", false),
        row("a dialect wildcard in the wrong field", "cron(L 8 ? * MON *)", false),
        // A rate naming no interval, and one in a unit nothing measures.
        row("a rate of no interval", "rate(0 minutes)", false),
        row("a rate with no unit at all", "rate(30)", false),
        row("a rate in an unknown unit", "rate(2 fortnights)", false),
        row("a rate past the calendar", "rate(99999999999 days)", false),
        // An instant that is no instant, and text in no documented form.
        row("an instant that is no instant", "at(the fourth of March)", false),
        row("an instant with no time of day", "at(2035-03-04)", false),
        row("a schedule written as prose", "every 45 minutes", false),
        row("a cron body that is not wrapped", "0 8 ? * MON *", false),
    ]
}

/// THE RULE, through the association write: an expression in one of the forms this service
/// reads is accepted and persisted as submitted, and one in none of them is refused
/// `InvalidSchedule` with nothing left behind.
#[tokio::test]
async fn an_association_is_applied_on_every_layout_this_service_reads() {
    let router = router();

    for Layout {
        case,
        expression,
        served,
    } in layouts()
    {
        let body = json!({
            "Name": DOCUMENT,
            "ScheduleExpression": expression,
        });
        let (status, response) =
            call_in_region(&router, REGION, "CreateAssociation", &body).await;
        if !served {
            assert_eq!(
                (status, error_code(&response).as_str()),
                (400, ASSOCIATION_REFUSAL),
                "case {case:?} ({expression}): expected 400 {ASSOCIATION_REFUSAL}, got {status} \
                 with {response}"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?} ({expression}): expected the create to be served, got {status} with \
             {response}"
        );
        let created = &response["AssociationDescription"];
        assert_eq!(
            created["ScheduleExpression"].as_str(),
            Some(expression),
            "case {case:?}: the create reports the schedule it was handed, got {response}"
        );
        // Read back through the operation that reports one association: what the write
        // accepted is what a later reader answers from.
        let association_id = created["AssociationId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a create reports an AssociationId"));
        let (status, read) = call_in_region(
            &router,
            REGION,
            "DescribeAssociation",
            &json!({ "AssociationId": association_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the association reads back, got {status} with {read}"
        );
        assert_eq!(
            read["AssociationDescription"]["ScheduleExpression"].as_str(),
            Some(expression),
            "case {case:?}: the stored schedule is the expression submitted, got {read}"
        );
    }
}

/// THE RULE, through the window write: the SAME expressions are the schedules a maintenance
/// window may be created on, so one reading answers for both writes rather than one per
/// resource.
#[tokio::test]
async fn a_maintenance_window_takes_every_layout_an_association_takes() {
    let router = router();

    for (ordinal, Layout {
        case,
        expression,
        served,
    }) in layouts().into_iter().enumerate()
    {
        let body = json!({
            "Name": format!("Layouts.{ordinal}"),
            "Schedule": expression,
            "StartDate": ACTIVE_FROM,
            "Duration": 2,
            "Cutoff": 1,
            "AllowUnassociatedTargets": false,
        });
        let (status, response) =
            call_in_region(&router, REGION, "CreateMaintenanceWindow", &body).await;
        if !served {
            assert_eq!(
                (status, error_code(&response).as_str()),
                (400, WINDOW_REFUSAL),
                "case {case:?} ({expression}): expected 400 {WINDOW_REFUSAL}, got {status} with \
                 {response}"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?} ({expression}): expected the create to be served, got {status} with \
             {response}"
        );
        let window_id = response["WindowId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a create reports a WindowId"));
        let (status, read) = call_in_region(
            &router,
            REGION,
            "GetMaintenanceWindow",
            &json!({ "WindowId": window_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the window reads back, got {status} with {read}"
        );
        assert_eq!(
            read["Schedule"].as_str(),
            Some(expression),
            "case {case:?}: the stored schedule is the expression submitted, got {read}"
        );
    }
}

/// THE RULE's consequence for the instants a schedule names: the seconds a body states are
/// READ, not waved through — a window whose body states them opens at that second, and one
/// stating only the six documented fields opens on the whole minute, the seconds being the
/// one the service supplies.
///
/// Every window is activated well in the future, so the instants asserted are the same
/// whenever the suite runs and however fast the host is.
#[tokio::test]
async fn the_seconds_a_cron_body_states_are_the_seconds_it_opens_at() {
    let router = router();

    // (case, the schedule, the first instant the window opens at)
    let rows: Vec<(&str, &str, &str)> = vec![
        (
            "the six documented fields, so the seconds are supplied",
            "cron(0 12 ? * MON *)",
            "2035-01-01T12:00Z",
        ),
        (
            "the same six with a zero seconds field in front",
            "cron(0 0 12 ? * MON *)",
            "2035-01-01T12:00Z",
        ),
        (
            "a seconds field of its own",
            "cron(30 0 12 ? * MON *)",
            "2035-01-01T12:00:30Z",
        ),
        (
            "a seconds field past the half minute",
            "cron(59 15 12 ? * MON *)",
            "2035-01-01T12:15:59Z",
        ),
        (
            "a step of seconds, whose first occurrence is its base",
            "cron(10/20 0 12 ? * MON *)",
            "2035-01-01T12:00:10Z",
        ),
    ];

    for (ordinal, (case, schedule, expected)) in rows.into_iter().enumerate() {
        let body = json!({
            "Name": format!("Seconds.{ordinal}"),
            "Schedule": schedule,
            "StartDate": ACTIVE_FROM,
            "Duration": 2,
            "Cutoff": 1,
            "AllowUnassociatedTargets": false,
        });
        let (status, response) =
            call_in_region(&router, REGION, "CreateMaintenanceWindow", &body).await;
        assert_eq!(
            status, 200,
            "case {case:?} ({schedule}): expected the create to be served, got {status} with \
             {response}"
        );
        let window_id = response["WindowId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a create reports a WindowId"));

        let (status, read) = call_in_region(
            &router,
            REGION,
            "GetMaintenanceWindow",
            &json!({ "WindowId": window_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the window reads back, got {status} with {read}"
        );
        assert_eq!(
            read["NextExecutionTime"].as_str(),
            Some(expected),
            "case {case:?} ({schedule}): expected the window to open at {expected}, got {read}"
        );

        // The series every reader computes is the same one: the schedule report's first
        // upcoming execution is the instant the read reports.
        let (status, upcoming) = call_in_region(
            &router,
            REGION,
            "DescribeMaintenanceWindowSchedule",
            &json!({ "WindowId": window_id, "MaxResults": 1 }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the schedule report is served, got {status} with {upcoming}"
        );
        let first = upcoming["ScheduledWindowExecutions"]
            .as_array()
            .and_then(|executions| executions.first())
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            first["ExecutionTime"].as_str(),
            Some(expected),
            "case {case:?} ({schedule}): the upcoming executions start at {expected}, got \
             {upcoming}"
        );
    }
}
