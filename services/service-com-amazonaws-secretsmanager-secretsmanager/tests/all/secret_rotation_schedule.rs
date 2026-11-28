// SPDX-License-Identifier: CC0-1.0

//! WHAT `DescribeSecret` and `ListSecrets` report as the next rotation of a secret, over the
//! wire, for every form a rotation schedule is stated in.
//!
//! THE RULE: a secret's next-rotation instant is the instant the rotation the STORED schedule
//! next makes due has to have happened by — "The next rotation is scheduled to occur on or
//! before this date" (`DescribeSecretResponse$NextRotationDate`, this service's Smithy model) —
//! which for a `cron()` expression is where the rotation WINDOW that expression opens puts that
//! rotation. A `cron()` expression names the occurrences themselves on the UTC calendar
//! ("Secrets Manager rotation schedules use UTC time zone") and each opens a window: "The window
//! starts according to the ScheduleExpression. If you don't specify a Duration, for a
//! ScheduleExpression in hours, the window automatically closes after one hour. For a
//! ScheduleExpression in days, the window automatically closes at the end of the UTC day"
//! (`RotationRulesType$ScheduleExpression` / `$Duration`) — so a window the rules bound inside
//! the day puts the rotation at the occurrence it opens at, and one left running to the end of
//! the day puts it at the end of that day. An interval schedule names one span past the event
//! instead, and "this value is calculated from the rotation schedule after every successful
//! rotation" (`RotationRulesType$AutomaticallyAfterDays`), where a manual write of the secret's
//! value counts as a rotation of it.
//!
//! Every test is a TABLE over the class the rule generalises: which calendar field a `cron()`
//! expression restricts (hours, minutes, day of month, day of week, month, year), whether it
//! is written in the wildcard dialect the service's own schedule-expression reference adds to
//! the ordinary cron fields, whether a rotation window `Duration` travels with it, how many
//! occurrences a day it names, and how a schedule that names an interval is written. The
//! expressions are the six-field form the service documents (minutes, hours, day-of-month,
//! month, day-of-week, year); the expected calendar of each row is asserted from the reported
//! instant's own UTC fields rather than from a value one run produced.

use std::time::SystemTime;

use chrono::{DateTime, Datelike, NaiveDate, Timelike, Utc, Weekday};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The harness this suite drives the emulator with is the rotation suite's own, beside it in
// the same test target: one emulator-per-test router, one `awsJson1_1` call, the rotation
// function's ARN, the clock slack a reported instant is compared within, and the create and
// describe every row starts from.
use crate::secret_rotation::{
    call, create_secret, describe, emulator, epoch_seconds, instant, ok, CLOCK_SLACK_SECONDS,
    DAY, HOUR, LAMBDA_ARN,
};

/// A reported timestamp member as a UTC calendar instant, which is the calendar a rotation
/// schedule is stated on.
fn utc(parsed: &Value, member: &str, case: &str) -> DateTime<Utc> {
    let seconds = instant(parsed, member, case);
    #[allow(clippy::cast_possible_truncation)]
    DateTime::from_timestamp(seconds as i64, 0)
        .unwrap_or_else(|| panic!("case {case:?}: {member} is not an instant: {seconds}"))
}

/// Configure rotation for one secret with `rules`, without starting a rotation.
async fn schedule(router: &MultiServiceRouter, name: &str, rules: &Value, case: &str) {
    ok(
        router,
        "RotateSecret",
        json!({
            "SecretId": name,
            "RotationLambdaARN": LAMBDA_ARN,
            "RotationRules": rules,
            // False so each row asserts the SCHEDULE alone: nothing is staged and no
            // rotation function runs.
            "RotateImmediately": false,
        }),
        case,
    )
    .await;
}

/// Where one `cron()` row's rotation window puts the next rotation, as the test reads it back
/// off the reported instant. A window the rules bound inside the day — one carrying a
/// `Duration`, and the default hour of a schedule naming several occurrences a day — puts it at
/// the occurrence; one running to the end of the UTC day puts it at that day's last whole
/// second.
struct Occurrence {
    /// The minute of the hour the reported instant falls on.
    minute: u32,
    /// The hours of the day it may fall in — a row restricting none lists them all.
    hours: &'static [u32],
    /// The second of the minute it falls on: the end of a UTC day is its last whole second,
    /// and an occurrence falls on the minute.
    second: u32,
    /// The days of the month they may fall on, or `None` where the expression restricts none.
    days_of_month: Option<&'static [u32]>,
    /// The day of the week they fall on, or `None` where the expression restricts none.
    weekday: Option<Weekday>,
    /// The month they fall in, or `None` where the expression restricts none.
    month: Option<u32>,
    /// The longest span this calendar can leave between one reported instant and the next, in
    /// seconds: what makes the reported instant the FIRST window past the call rather than
    /// some later one.
    longest_gap: f64,
}

/// `DescribeSecret` reports where the rotation window a `cron()` schedule next opens puts the
/// next rotation, on the UTC calendar, and `ListSecrets` reports the same instant.
///
/// The rows differ along which field the expression restricts: the hour, the minute, a day of
/// the month, a day of the week (with a rotation window `Duration` on it), a named month, a
/// list of hours, and a month and a weekday whose names carry one of the letters the service's
/// own wildcard dialect uses — and so along how the window closes.
#[tokio::test]
async fn a_cron_schedule_reports_the_next_utc_occurrence_as_the_next_rotation() {
    // (case, the rules the call carries, where the window its occurrences open closes)
    let rows: &[(&str, Value, Occurrence)] = &[
        (
            "every day at 08:00",
            json!({"ScheduleExpression": "cron(0 8 * * ? *)"}),
            Occurrence {
                minute: 59,
                hours: &[23],
                second: 59,
                days_of_month: None,
                weekday: None,
                month: None,
                // The occurrence is within a day of the call, and the window closes with
                // the day it falls on.
                longest_gap: 2.0 * DAY,
            },
        ),
        (
            "every day at 22:30",
            json!({"ScheduleExpression": "cron(30 22 * * ? *)"}),
            Occurrence {
                minute: 59,
                hours: &[23],
                second: 59,
                days_of_month: None,
                weekday: None,
                month: None,
                longest_gap: 2.0 * DAY,
            },
        ),
        (
            // Several occurrences in one day: a schedule in HOURS, whose window is bounded
            // inside the day, so the rotation is placed at the occurrence itself.
            "twice a day, at a list of hours",
            json!({"ScheduleExpression": "cron(15 4,16 * * ? *)"}),
            Occurrence {
                minute: 15,
                hours: &[4, 16],
                second: 0,
                days_of_month: None,
                weekday: None,
                month: None,
                longest_gap: DAY,
            },
        ),
        (
            "the first of every month at midnight",
            json!({"ScheduleExpression": "cron(0 0 1 * ? *)"}),
            Occurrence {
                minute: 59,
                hours: &[23],
                second: 59,
                days_of_month: Some(&[1]),
                weekday: None,
                month: None,
                // The longest month, and the rest of the day the window closes with.
                longest_gap: 32.0 * DAY,
            },
        ),
        (
            "the fifteenth of every month at 06:45",
            json!({"ScheduleExpression": "cron(45 6 15 * ? *)"}),
            Occurrence {
                minute: 59,
                hours: &[23],
                second: 59,
                days_of_month: Some(&[15]),
                weekday: None,
                month: None,
                longest_gap: 32.0 * DAY,
            },
        ),
        (
            // A window of a stated length is bounded inside the day, so the rotation is
            // placed at the occurrence it opens at.
            "a three-hour rotation window every Saturday at 16:00",
            json!({"ScheduleExpression": "cron(0 16 ? * SAT *)", "Duration": "3h"}),
            Occurrence {
                minute: 0,
                hours: &[16],
                second: 0,
                days_of_month: None,
                weekday: Some(Weekday::Sat),
                month: None,
                longest_gap: 8.0 * DAY,
            },
        ),
        (
            "once a year, in a month named in words",
            json!({"ScheduleExpression": "cron(0 9 1 JAN ? *)"}),
            Occurrence {
                minute: 59,
                hours: &[23],
                second: 59,
                days_of_month: Some(&[1]),
                weekday: None,
                month: Some(1),
                longest_gap: 367.0 * DAY,
            },
        ),
        (
            // `JUL` carries an `L` and `WED` a `W`, the letters the service's own
            // wildcard dialect uses; they are ordinary names all the same.
            "once a year, in a month whose name carries a dialect letter",
            json!({"ScheduleExpression": "cron(0 7 1 JUL ? *)"}),
            Occurrence {
                minute: 59,
                hours: &[23],
                second: 59,
                days_of_month: Some(&[1]),
                weekday: None,
                month: Some(7),
                longest_gap: 367.0 * DAY,
            },
        ),
        (
            "every week, on a weekday whose name carries a dialect letter",
            json!({"ScheduleExpression": "cron(30 5 ? * WED *)"}),
            Occurrence {
                minute: 59,
                hours: &[23],
                second: 59,
                days_of_month: None,
                weekday: Some(Weekday::Wed),
                month: None,
                longest_gap: 8.0 * DAY,
            },
        ),
    ];

    let router = emulator();
    for (index, (case, rules, occurrence)) in rows.iter().enumerate() {
        let name = format!("cron-scheduled-{index}");
        create_secret(&router, &name, "the-current-value", case).await;

        let before = epoch_seconds(SystemTime::now());
        schedule(&router, &name, rules, case).await;
        let described = describe(&router, &name, case).await;

        assert_eq!(
            described.get("RotationRules"),
            Some(rules),
            "case {case:?}: expected the rules to round-trip, got {described}"
        );
        assert_eq!(
            described.get("RotationEnabled"),
            Some(&json!(true)),
            "case {case:?}: expected rotation to be enabled, got {described}"
        );
        // Nothing rotated: no rotation function ran, so there is no completed rotation.
        assert_eq!(
            described.get("LastRotatedDate"),
            None,
            "case {case:?}: expected no LastRotatedDate before a rotation completes, got \
             {described}"
        );

        let next = instant(&described, "NextRotationDate", case);
        assert!(
            next > before,
            "case {case:?}: expected the next rotation ahead of the call at {before}, got {next}"
        );
        assert!(
            next - before <= occurrence.longest_gap + CLOCK_SLACK_SECONDS,
            "case {case:?}: expected the FIRST window past the call, no more than \
             {} seconds out, got {}",
            occurrence.longest_gap,
            next - before
        );

        let at = utc(&described, "NextRotationDate", case);
        assert_eq!(
            at.minute(),
            occurrence.minute,
            "case {case:?}: expected a next rotation at minute {}, got {at}",
            occurrence.minute
        );
        assert!(
            occurrence.hours.contains(&at.hour()),
            "case {case:?}: expected a next rotation in hours {:?} UTC, got {at}",
            occurrence.hours
        );
        assert_eq!(
            at.second(),
            occurrence.second,
            "case {case:?}: expected a next rotation at second {}, got {at}",
            occurrence.second
        );
        if let Some(days) = occurrence.days_of_month {
            assert!(
                days.contains(&at.day()),
                "case {case:?}: expected an occurrence on days {days:?} of the month, got {at}"
            );
        }
        if let Some(weekday) = occurrence.weekday {
            assert_eq!(
                at.weekday(),
                weekday,
                "case {case:?}: expected an occurrence on a {weekday:?}, got {at}"
            );
        }
        if let Some(month) = occurrence.month {
            assert_eq!(
                at.month(),
                month,
                "case {case:?}: expected an occurrence in month {month}, got {at}"
            );
        }

        // The same instant through ListSecrets, which projects the same secret.
        let listed = ok(
            &router,
            "ListSecrets",
            json!({"Filters": [{"Key": "name", "Values": [&name]}]}),
            case,
        )
        .await;
        let entry = listed
            .get("SecretList")
            .and_then(Value::as_array)
            .and_then(|list| list.first())
            .unwrap_or_else(|| panic!("case {case:?}: no SecretList entry in {listed}"));
        assert_eq!(
            instant(entry, "NextRotationDate", case),
            next,
            "case {case:?}: expected ListSecrets to report the same next rotation, got {entry}"
        );
    }
}

/// A `cron()` schedule this service computes no occurrence from is still stored, reported back
/// and rotation-enabled — it just makes no rotation due — and a schedule whose expression no
/// grammar reads is refused before anything is stored.
///
/// The one expression that names no occurrence at all is one whose year field is already behind
/// the clock: every instant it names has happened. The refusing rows are fields outside the
/// range their place allows, which no cron dialect reads.
#[tokio::test]
async fn a_cron_expression_naming_no_computed_occurrence_schedules_nothing() {
    let router = emulator();

    // (case, the expression this service stores and computes no occurrence from)
    let no_occurrence: &[(&str, &str)] = &[
        // A year in the past names occurrences that have all happened.
        ("a year already behind the clock", "cron(0 10 1 1 ? 2000)"),
    ];
    for (index, (case, expression)) in no_occurrence.iter().enumerate() {
        let name = format!("cron-without-occurrence-{index}");
        create_secret(&router, &name, "the-current-value", case).await;
        let rules = json!({"ScheduleExpression": expression});
        schedule(&router, &name, &rules, case).await;
        let described = describe(&router, &name, case).await;
        // "If the secret isn't configured for rotation or rotation has been disabled, Secrets
        // Manager returns null" is the only other way this member is absent, so rotation is
        // still reported as ON and the rules still round-trip.
        assert_eq!(
            described.get("RotationEnabled"),
            Some(&json!(true)),
            "case {case:?}: expected rotation to be enabled, got {described}"
        );
        assert_eq!(
            described.get("RotationRules"),
            Some(&rules),
            "case {case:?}: expected the rules to round-trip, got {described}"
        );
        assert_eq!(
            described.get("NextRotationDate"),
            None,
            "case {case:?}: expected no rotation due for a schedule this service computes no \
             occurrence from, got {described}"
        );
    }

    // (case, an expression stating no calendar this service can read)
    let unreadable: &[(&str, &str)] = &[
        ("an hour past the end of the day", "cron(0 24 * * ? *)"),
        ("a minute past the end of the hour", "cron(60 8 * * ? *)"),
        ("a day of the month no month has", "cron(0 8 32 * ? *)"),
        ("a month that is not one of the twelve", "cron(0 8 1 13 ? *)"),
        ("a day of the week that is not one of the seven", "cron(0 8 ? * FUNDAY *)"),
        (
            "an hour past the end of the day beside one of the service's own wildcards",
            "cron(0 24 L * ? *)",
        ),
        ("fields that are not a calendar at all", "cron(every day at 8 please now)"),
    ];
    for (index, (case, expression)) in unreadable.iter().enumerate() {
        let name = format!("unreadable-cron-{index}");
        create_secret(&router, &name, "the-current-value", case).await;
        let (status, parsed) = call(
            &router,
            "RotateSecret",
            &json!({
                "SecretId": &name,
                "RotationLambdaARN": LAMBDA_ARN,
                "RotationRules": {"ScheduleExpression": expression},
                "RotateImmediately": false,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected {expression} to be refused, got {status} with {parsed}"
        );
        let code = parsed
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: no __type in {parsed}"));
        assert!(
            code.ends_with("InvalidParameterException"),
            "case {case:?}: expected InvalidParameterException for {expression}, got {code}"
        );
        // Nothing was configured, so the refused call left the secret unrotated.
        let described = describe(&router, &name, case).await;
        assert_ne!(
            described.get("RotationEnabled"),
            Some(&json!(true)),
            "case {case:?}: a refused schedule enabled rotation, got {described}"
        );
    }
}

/// One row of the dialect table: a label for the case, the expression, what the instant it
/// reports has to be, and the longest span that calendar can leave between one reported
/// instant and the next, in seconds.
type DialectRow = (&'static str, &'static str, fn(DateTime<Utc>) -> bool, f64);

/// `DescribeSecret` reports a next rotation for a `cron()` expression written in the service's
/// own wildcard dialect — the dialect its schedule-expression reference documents on top of the
/// ordinary cron fields — on the day that statement names.
///
/// The rows differ along which statement the expression carries and which field carries it: the
/// last day of the month, the last weekday of it, the weekday nearest a day of it, the nth and
/// the last of one weekday, and a step with no start value. Each names at most one occurrence a
/// day, so its window runs to the end of the UTC day — except the step, which names three and
/// is bounded inside the day. The day of each is asserted from the reported instant's own
/// UTC fields rather than from a value one run produced.
#[tokio::test]
async fn a_cron_expression_in_the_services_own_dialect_schedules_the_day_it_names() {
    let rows: &[DialectRow] = &[
        (
            "the last day of the month",
            "cron(0 17 L * ? *)",
            |at| at.day() == last_day_of_month(at) && closes_with_the_day(at),
            32.0 * DAY,
        ),
        (
            "the last weekday of the month",
            "cron(0 8 LW * ? *)",
            // The last weekday is at most two days before the month's end — a month
            // ending on a Sunday ends its working week on the Friday.
            |at| {
                !weekend(at) && at.day() + 2 >= last_day_of_month(at) && closes_with_the_day(at)
            },
            35.0 * DAY,
        ),
        (
            "the weekday nearest the fifteenth",
            "cron(0 8 15W * ? *)",
            // A fifteenth falling on a Saturday moves back to the Friday, one on a
            // Sunday forward to the Monday.
            |at| !weekend(at) && (14..=16).contains(&at.day()) && closes_with_the_day(at),
            33.0 * DAY,
        ),
        (
            "the first Sunday of the month",
            "cron(0 0 ? * SUN#1 *)",
            |at| at.weekday() == Weekday::Sun && at.day() <= 7 && closes_with_the_day(at),
            // A first Sunday can fall on the 1st of a long month and on the 7th of the
            // next one.
            39.0 * DAY,
        ),
        (
            "the third Friday of the month",
            "cron(0 10 ? * 6#3 *)",
            |at| {
                at.weekday() == Weekday::Fri
                    && (15..=21).contains(&at.day())
                    && closes_with_the_day(at)
            },
            39.0 * DAY,
        ),
        (
            "the last Friday of the month",
            "cron(0 10 ? * 6L *)",
            |at| {
                at.weekday() == Weekday::Fri
                    && at.day() + 7 > last_day_of_month(at)
                    && closes_with_the_day(at)
            },
            39.0 * DAY,
        ),
        (
            // A step with no start value steps from the start of the field's own range,
            // so the occurrences it names are the eight-hour grid from midnight — three
            // in a day, which is a schedule in hours, placed at the occurrence.
            "every eight hours on a Saturday",
            "cron(0 /8 ? * SAT *)",
            |at| at.weekday() == Weekday::Sat && at.hour() % 8 == 0 && at.minute() == 0,
            8.0 * DAY,
        ),
    ];

    let router = emulator();
    for (index, (case, expression, names, longest_gap)) in rows.iter().enumerate() {
        let name = format!("dialect-scheduled-{index}");
        create_secret(&router, &name, "the-current-value", case).await;

        let before = epoch_seconds(SystemTime::now());
        let rules = json!({"ScheduleExpression": expression});
        schedule(&router, &name, &rules, case).await;
        let described = describe(&router, &name, case).await;

        assert_eq!(
            described.get("RotationRules"),
            Some(&rules),
            "case {case:?}: expected the rules to round-trip, got {described}"
        );
        assert_eq!(
            described.get("RotationEnabled"),
            Some(&json!(true)),
            "case {case:?}: expected rotation to be enabled, got {described}"
        );

        let next = instant(&described, "NextRotationDate", case);
        assert!(
            next > before,
            "case {case:?}: expected the next rotation ahead of the call at {before}, got {next}"
        );
        assert!(
            next - before <= longest_gap + CLOCK_SLACK_SECONDS,
            "case {case:?}: expected the FIRST window past the call, no more than \
             {longest_gap} seconds out, got {}",
            next - before
        );
        let at = utc(&described, "NextRotationDate", case);
        assert!(
            names(at),
            "case {case:?}: expected the day {expression} names, got {at}"
        );
    }
}

/// Which day of the month that instant's month ends on, which is what the dialect's `L`
/// statements are read against.
fn last_day_of_month(at: DateTime<Utc>) -> u32 {
    (28..=31)
        .rev()
        .find(|day| NaiveDate::from_ymd_opt(at.year(), at.month(), *day).is_some())
        .unwrap_or(28)
}

/// Whether that instant falls on a Saturday or a Sunday, which is what the dialect's `W`
/// statements never name.
fn weekend(at: DateTime<Utc>) -> bool {
    matches!(at.weekday(), Weekday::Sat | Weekday::Sun)
}

/// Whether that instant is the last whole second of its UTC day, which is where a rotation
/// window of a schedule naming one occurrence a day — a window running to the end of that day
/// — puts the next rotation.
fn closes_with_the_day(at: DateTime<Utc>) -> bool {
    (at.hour(), at.minute(), at.second()) == (23, 59, 59)
}

/// A write that becomes the secret's CURRENT value re-anchors the schedule to itself:
/// "Manually updating the secret value by calling PutSecretValue or UpdateSecret is considered
/// a valid rotation" (`RotationRulesType$AutomaticallyAfterDays`, this service's Smithy
/// model), so the next rotation is measured from that write.
///
/// The rows differ along how the schedule is stated — an interval in days, a `rate()`
/// interval, and a `cron()` calendar — and along which operation writes the value.
#[tokio::test]
async fn a_manual_write_of_the_value_re_anchors_the_schedule() {
    // (case, the rules, the span past the write the next rotation falls at, or None where the
    // schedule names a calendar rather than a span)
    let rows: &[(&str, Value, Option<f64>)] = &[
        (
            "an interval in days, rewritten by PutSecretValue",
            json!({"AutomaticallyAfterDays": 30}),
            Some(30.0 * DAY),
        ),
        (
            "a rate in hours, rewritten by PutSecretValue",
            json!({"ScheduleExpression": "rate(12 hours)"}),
            Some(12.0 * HOUR),
        ),
        (
            "a cron window, rewritten by PutSecretValue",
            json!({"ScheduleExpression": "cron(0 16 ? * SAT *)", "Duration": "3h"}),
            None,
        ),
    ];

    let router = emulator();
    for (index, (case, rules, span)) in rows.iter().enumerate() {
        let name = format!("re-anchored-{index}");
        create_secret(&router, &name, "the-first-value", case).await;
        schedule(&router, &name, rules, case).await;
        let scheduled = describe(&router, &name, case).await;
        let before_configure = instant(&scheduled, "NextRotationDate", case);

        // The write that replaces the current value.
        let written = epoch_seconds(SystemTime::now());
        ok(
            &router,
            "PutSecretValue",
            json!({"SecretId": &name, "SecretString": "the-rewritten-value"}),
            case,
        )
        .await;
        let described = describe(&router, &name, case).await;
        let next = instant(&described, "NextRotationDate", case);
        assert!(
            next >= before_configure,
            "case {case:?}: expected the write to leave the schedule no earlier than the \
             configured {before_configure}, got {next}"
        );
        match span {
            // An interval schedule measures the next rotation from the write.
            Some(span) => assert!(
                (next - (written + span)).abs() <= CLOCK_SLACK_SECONDS,
                "case {case:?}: expected the next rotation {span} seconds past the write at \
                 {written}, got {next}"
            ),
            // A calendar schedule names the occurrence itself, so the write leaves the
            // reported instant on that calendar.
            None => {
                let at = utc(&described, "NextRotationDate", case);
                assert!(
                    at.weekday() == Weekday::Sat && at.hour() == 16 && at.minute() == 0,
                    "case {case:?}: expected the occurrence the expression names, got {at}"
                );
                assert!(
                    next > written,
                    "case {case:?}: expected the occurrence ahead of the write at {written}, \
                     got {next}"
                );
            }
        }
        // The write is not a rotation this service performed, so nothing claims it rotated
        // the secret: "the last date and time that Secrets Manager rotated the secret"
        // (`DescribeSecretResponse$LastRotatedDate`, this service's Smithy model).
        assert_eq!(
            described.get("LastRotatedDate"),
            None,
            "case {case:?}: expected no LastRotatedDate from a manual write, got {described}"
        );

        // UpdateSecret writes the value the same way, so the schedule follows it too.
        let updated_at = epoch_seconds(SystemTime::now());
        ok(
            &router,
            "UpdateSecret",
            json!({"SecretId": &name, "SecretString": "the-updated-value"}),
            case,
        )
        .await;
        let described = describe(&router, &name, case).await;
        let next = instant(&described, "NextRotationDate", case);
        if let Some(span) = span {
            assert!(
                (next - (updated_at + span)).abs() <= CLOCK_SLACK_SECONDS,
                "case {case:?}: expected the next rotation {span} seconds past the update at \
                 {updated_at}, got {next}"
            );
        } else {
            let at = utc(&described, "NextRotationDate", case);
            assert!(
                at.weekday() == Weekday::Sat && at.hour() == 16 && at.minute() == 0,
                "case {case:?}: expected the occurrence the expression names, got {at}"
            );
        }
    }
}
