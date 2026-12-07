// SPDX-License-Identifier: CC0-1.0

//! A MONTHLY Scheduled Instance schedule comes round in every month of its term, including a
//! month too short to have the day of the month its term started on.
//!
//! The rule under test, which both tables below are slices of: a monthly recurrence that names
//! no occurrence day repeats on the day of the month the term started on and comes round once in
//! every period of the term — the same count the purchase's own
//! `TotalScheduledInstanceHours` is figured from — so a month that has fewer days than that
//! holds its slot on its LAST day rather than holding none, and the month after it goes back to
//! the term's own day. The other half of the rule, which this suite pins unchanged: a day the
//! recurrence NAMES is "one or more days of the month (1-31)"
//! (`smithy_query(query="shape",shape="ScheduledInstanceRecurrence")`) — a day of the month the
//! request chose, and a month that has fewer days is not a month that has it, so such a month
//! holds no slot at all; a day counted from the end of the month
//! (`$OccurrenceRelativeToEnd`) is that far back from the month's own last day.
//!
//! The first table's rows differ along the day of the month the term starts on (one every month
//! has, the 29th, the 30th, the 31st), the length of the month the next slot falls in (28, 29
//! and 30 days), the interval between periods, and whether the day is the recurrence's own or
//! the term's — each row a FIXED calendar date read at a FIXED instant, so what a row asserts
//! does not depend on the day the suite is run on. The second table reads the same derivation
//! over the wire, where a client sees it, against a term the clock is inside.
//!
//! `crate::scheduled_instances` covers `DescribeScheduledInstances` as a whole — which
//! purchases a report carries, what each says and what is refused; what is only here is the
//! day a monthly schedule's slot lands on when the month cannot hold the day the schedule
//! comes round on.

use ::aws_smithy_types::DateTime;
use ::aws_smithy_types::date_time::Format;
use ::chrono::{Datelike, Days, NaiveDate};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_view, ComAmazonawsEc2Amazonec2State as Ec2State, ScheduledInstanceSpec,
};

use super::ec2_query::{call, emulator};
use super::wire::{child_text, document, set_items};

/// The operation the wire table calls.
const ACTION: &str = "DescribeScheduledInstances";

/// The envelope member the purchases are reported in.
const INSTANCE_SET: &str = "scheduledInstanceSet";

/// The Region every purchase below is held in, and the one every call is signed for.
const REGION: &str = "us-west-2";
const ZONE: &str = "us-west-2a";

/// "The platform (`Linux/UNIX` or `Windows`)" (`ScheduledInstance$Platform`).
const LINUX: &str = "Linux/UNIX";

/// The network platform a purchase in a Region that has only VPCs carries.
const NETWORK_PLATFORM: &str = "EC2-VPC";

/// "You can specify one of the C3, C4, M4, or R3 instance types"
/// (`ScheduledInstanceAvailability$InstanceType`).
const C4_LARGE: &str = "c4.large";

/// The frequency every row's recurrence declares.
const MONTHLY: &str = "Monthly";

/// How many hours one slot of every purchase below runs for.
const SLOT_HOURS: i32 = 6;

const SECONDS_PER_HOUR: i64 = 60 * 60;
const SECONDS_PER_DAY: i64 = 24 * SECONDS_PER_HOUR;

/// The longest month there is, in days: the ceiling on how far ahead the next slot of a
/// schedule that comes round every month can be, so a schedule that skipped a month fails it.
const LONGEST_MONTH_IN_DAYS: i64 = 31;

/// Now, in seconds since the Unix epoch, read the way the service reads the clock.
fn now_secs() -> i64 {
    ::std::time::SystemTime::now()
        .duration_since(::std::time::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_secs()).unwrap_or(0))
        .unwrap_or(0)
}

/// The instant `year-month-day` at `hour`:00:00 UTC, in seconds since the Unix epoch.
///
/// Every instant of the first table is written this way rather than as a number, so a row says
/// which calendar day it is about.
fn utc(year: i32, month: u32, day: u32, hour: u32) -> i64 {
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(hour, 0, 0))
        .map(|at| at.and_utc().timestamp())
        .unwrap_or_else(|| panic!("{year}-{month}-{day} {hour}:00 is a calendar instant"))
}

/// The UTC day the instant `secs` falls on.
fn utc_day(secs: i64) -> NaiveDate {
    ::chrono::DateTime::from_timestamp(secs, 0)
        .unwrap_or_else(|| panic!("{secs} is inside the representable range"))
        .date_naive()
}

/// Whether `day` is the last day of the month it falls in.
fn is_last_day_of_its_month(day: NaiveDate) -> bool {
    day.checked_add_days(Days::new(1))
        .is_none_or(|tomorrow| tomorrow.month() != day.month())
}

/// The recurrence a purchase repeats on, as the search that offered it reported it.
fn recurrence(interval: i32, days: &[i32], relative_to_end: bool) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some(MONTHLY.to_string()),
        interval: Some(interval),
        occurrence_day_set: (!days.is_empty()).then(|| days.to_vec()),
        occurrence_relative_to_end: Some(relative_to_end),
        occurrence_unit: (!days.is_empty()).then(|| "DayOfMonth".to_string()),
    }
}

/// One purchase to store: the schedule `recurrence`, with its term starting at `term_start`.
fn purchase(term_start: i64, recurrence: ScheduledInstanceRecurrence) -> ScheduledInstanceSpec {
    ScheduledInstanceSpec {
        availability_zone: ZONE.to_string(),
        instance_type: C4_LARGE.to_string(),
        platform: LINUX.to_string(),
        network_platform: NETWORK_PLATFORM.to_string(),
        instance_count: 1,
        hourly_price: "0.095".to_string(),
        slot_duration_in_hours: SLOT_HOURS,
        recurrence,
        term_start_secs: term_start,
        purchased_at_secs: term_start - SECONDS_PER_DAY,
    }
}

/// Store `spec`, answering the `ScheduledInstanceId` it was minted.
///
/// `PurchaseScheduledInstances` is the operation that buys one and is still a scaffold under
/// its own issue, so a suite that needs an inventory writes one through the store's own writer
/// — the way `crate::scheduled_instances` does.
fn seed(engine: &engine::InMemoryEngine, spec: ScheduledInstanceSpec) -> String {
    let store = engine.state::<Ec2State>();
    let mut guard = store.lock();
    guard
        .insert_scheduled_instance(spec)
        .expect("the store holds far fewer purchases than its ceiling")
}

/// When the schedule of the stored purchase `id` starts its next slot, as of `at`: the
/// `NextSlotStartTime` of the ONE projection every reader of a purchase answers from
/// ([`scheduled_instance_view`]), in seconds since the Unix epoch.
fn next_slot_at(engine: &engine::InMemoryEngine, case: &str, id: &str, at: i64) -> Option<i64> {
    let store = engine.state::<Ec2State>();
    let guard = store.lock();
    let record = guard
        .scheduled_instances
        .get(id)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds the purchase it was given"));
    scheduled_instance_view(record, at)
        .next_slot_start_time
        .map(|at| at.secs())
}

/// One row of the first table: a schedule, an instant it is read at, and the slot it starts
/// next.
struct Row {
    /// The row's name, which every assertion of it reports.
    case: &'static str,
    /// When the term starts, which is also the first slot of the schedule.
    term_start: i64,
    /// "The interval quantity. The interval unit depends on the value of `frequency`"
    /// (`ScheduledInstanceRecurrence$Interval`): months, here.
    interval: i32,
    /// The days of the month the recurrence names, and none where it leaves them to AWS.
    days: &'static [i32],
    /// Whether a named day is counted back from the month's last.
    relative_to_end: bool,
    /// The instant the purchase is read at.
    read_at: i64,
    /// The slot the schedule starts next, as of that instant.
    expected: i64,
}

/// RULE: a monthly schedule that names no day comes round once in EVERY period of its term, on
/// the day of the month the term started on — or, in a month too short to have that day, on
/// that month's last day; a day the recurrence NAMES is a day of the month, so a month that
/// has fewer holds no slot at all.
#[test]
fn a_monthly_schedule_lands_on_the_last_day_of_a_month_too_short_for_its_own() {
    let (_router, engine) = emulator();

    // Fixed calendar dates, read at fixed instants: 2027 is a common year (February has 28
    // days) and 2028 a leap year (29), so the rows span both short Februaries as well as a
    // 30-day month.
    let rows: &[Row] = &[
        Row {
            case: "a term that started on the 31st, in a February of 28 days",
            term_start: utc(2027, 1, 31, 9),
            interval: 1,
            days: &[],
            relative_to_end: false,
            read_at: utc(2027, 2, 1, 0),
            expected: utc(2027, 2, 28, 9),
        },
        Row {
            case: "a term that started on the 31st, in a February of 29 days",
            term_start: utc(2028, 1, 31, 9),
            interval: 1,
            days: &[],
            relative_to_end: false,
            read_at: utc(2028, 2, 1, 0),
            expected: utc(2028, 2, 29, 9),
        },
        Row {
            case: "a term that started on the 30th, in February",
            term_start: utc(2027, 1, 30, 17),
            interval: 1,
            days: &[],
            relative_to_end: false,
            read_at: utc(2027, 2, 1, 0),
            expected: utc(2027, 2, 28, 17),
        },
        Row {
            case: "a term that started on the 31st, in a month of 30 days",
            term_start: utc(2027, 3, 31, 9),
            interval: 1,
            days: &[],
            relative_to_end: false,
            read_at: utc(2027, 4, 1, 0),
            expected: utc(2027, 4, 30, 9),
        },
        Row {
            case: "the month after the short one, which has the term's own day again",
            term_start: utc(2027, 1, 31, 9),
            interval: 1,
            days: &[],
            relative_to_end: false,
            read_at: utc(2027, 3, 1, 0),
            expected: utc(2027, 3, 31, 9),
        },
        Row {
            case: "a term that started on a day every month has",
            term_start: utc(2027, 1, 15, 9),
            interval: 1,
            days: &[],
            relative_to_end: false,
            read_at: utc(2027, 2, 1, 0),
            expected: utc(2027, 2, 15, 9),
        },
        Row {
            case: "every third month from a term that started on the 29th",
            term_start: utc(2026, 8, 29, 9),
            interval: 3,
            days: &[],
            relative_to_end: false,
            read_at: utc(2026, 12, 7, 0),
            expected: utc(2027, 2, 28, 9),
        },
        Row {
            case: "a named day a shorter month does not have at all",
            term_start: utc(2027, 1, 15, 9),
            interval: 1,
            days: &[31],
            relative_to_end: false,
            read_at: utc(2027, 2, 1, 0),
            expected: utc(2027, 3, 31, 9),
        },
        Row {
            case: "a named day counted back from the month's last",
            term_start: utc(2027, 1, 15, 9),
            interval: 1,
            days: &[1],
            relative_to_end: true,
            read_at: utc(2027, 2, 1, 0),
            expected: utc(2027, 2, 28, 9),
        },
    ];

    for row in rows {
        let case = row.case;
        let id = seed(
            &engine,
            purchase(
                row.term_start,
                recurrence(row.interval, row.days, row.relative_to_end),
            ),
        );
        let next = next_slot_at(&engine, case, &id, row.read_at).unwrap_or_else(|| {
            panic!(
                "case {case:?}: a term the read at {read} is inside still starts a slot",
                read = row.read_at
            )
        });
        assert_eq!(
            next, row.expected,
            "case {case:?}: expected the next slot at {expected} ({expected_day}), got {next} \
             ({day})",
            expected = row.expected,
            expected_day = utc_day(row.expected),
            day = utc_day(next)
        );
        // Every slot starts at the time of day the term started at, whichever day of the month
        // it lands on.
        assert_eq!(
            (next - row.term_start).rem_euclid(SECONDS_PER_DAY),
            0,
            "case {case:?}: expected a slot at the term's own time of day, got {next} against a \
             term starting at {}",
            row.term_start
        );
    }
}

/// The purchase `id` as `DescribeScheduledInstances` reports it, as `(next slot, term start)`
/// in seconds since the Unix epoch.
async fn reported_timeline(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    id: &str,
) -> (Option<i64>, i64) {
    let (status, body) = call(
        router,
        REGION,
        ACTION,
        &[("ScheduledInstanceId.1".to_string(), id.to_string())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with body {body}"
    );
    let parsed = document(case, &body);
    let item = set_items(parsed.root_element(), INSTANCE_SET)
        .into_iter()
        .find(|item| child_text(*item, "scheduledInstanceId").as_deref() == Some(id))
        .unwrap_or_else(|| panic!("case {case:?}: expected the purchase reported, got {body}"));
    let instant = |value: Option<String>| -> Option<i64> {
        let value = value.filter(|text| !text.is_empty())?;
        DateTime::from_str(&value, Format::DateTime)
            .ok()
            .map(|at| at.secs())
    };
    let term_start = instant(child_text(item, "termStartDate"))
        .unwrap_or_else(|| panic!("case {case:?}: a purchase reports when its term started"));
    (instant(child_text(item, "nextSlotStartTime")), term_start)
}

/// RULE, over the wire: a monthly schedule that names no day starts its next slot inside one
/// month of any instant of its term, on the day of the month the term started on or on that
/// month's last day where the month is shorter.
///
/// The rows differ along the interval between periods and how far into the term the read falls;
/// the bound each asserts is the longest month there is, which no month of a schedule that
/// comes round every period can exceed, so nothing here depends on the day the suite runs on.
#[tokio::test]
async fn the_reported_next_slot_of_a_monthly_schedule_is_inside_one_month_of_every_period() {
    let (router, engine) = emulator();
    let now = now_secs();

    // (case, how long ago the term started in days, the interval between its periods).
    let rows: [(&str, i64, i32); 4] = [
        ("every month, a term in its fourth month", 100, 1),
        ("every month, a term in its second month", 40, 1),
        ("every second month, a term in its fourth month", 100, 2),
        ("every third month, a term in its fourth month", 100, 3),
    ];

    for (case, started_days_ago, interval) in rows {
        let term_start = now - started_days_ago * SECONDS_PER_DAY;
        let id = seed(&engine, purchase(term_start, recurrence(interval, &[], false)));
        let (next, reported_term_start) = reported_timeline(&router, case, &id).await;
        assert_eq!(
            reported_term_start, term_start,
            "case {case:?}: expected the term it was bought on, got {reported_term_start}"
        );
        let next = next.unwrap_or_else(|| {
            panic!("case {case:?}: a term the clock is inside still starts a further slot")
        });
        let within = i64::from(interval) * LONGEST_MONTH_IN_DAYS * SECONDS_PER_DAY;
        assert!(
            next > now && next <= now + within,
            "case {case:?}: a schedule that comes round every {interval} month(s) starts its \
             next slot inside {within} seconds of {now}, got {next} ({})",
            utc_day(next)
        );
        // The day it lands on is the term's own day of the month, or the last day of a month
        // that is shorter than that.
        let day = utc_day(next);
        let term_day = utc_day(term_start).day();
        assert!(
            day.day() == term_day || (day.day() < term_day && is_last_day_of_its_month(day)),
            "case {case:?}: expected a slot on day {term_day} of its month, or on the last day \
             of a month too short for it, got {day}"
        );
        assert_eq!(
            (next - term_start).rem_euclid(SECONDS_PER_DAY),
            0,
            "case {case:?}: expected a slot at the term's own time of day, got {next} against a \
             term starting at {term_start}"
        );
    }
}
