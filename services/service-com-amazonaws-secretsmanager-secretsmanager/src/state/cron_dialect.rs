// SPDX-License-Identifier: CC0-1.0

//! The `cron()` half of a rotation schedule expression: the calendar its six fields
//! name, including the wildcards the service's schedule-expression reference documents
//! on top of the ordinary cron fields.
//!
//! "You can use a cron() expression to create a rotation schedule that is more detailed
//! than a rotation interval" (`RotationRulesType$ScheduleExpression`, this service's
//! Smithy model), in the six-field form `cron(minutes hours day-of-month month
//! day-of-week year)`, read in UTC.
//!
//! The reading itself is the tree's ONE reading of that dialect
//! ([`::service_common::schedule_expression::cron_dialect`]), which every service taking a
//! six-field `cron(...)` expression shares — the evaluated grammar ([`::cron::Schedule`])
//! reads most of the form, and the statements it does not read (`L` and `W` in the
//! day-of-month field, `L` and `#` in the day-of-week field, and a step with no start value)
//! are read there. What belongs HERE is only WHICH of those statements this service's own
//! reference states ([`DIALECT`]) and the wording a body naming no calendar is refused with.
//!
//! `ScheduleExpressionType` is declared `@pattern
//! "^[0-9A-Za-z\\(\\)#\\?\\*\\-\\/, ]+$"` (this service's Smithy model), which admits
//! `#`, `/` and `?` precisely because statements spelled with them are part of the
//! accepted grammar — so an expression carrying one names a next rotation like any
//! other expression does.

use ::service_common::schedule_expression::cron_dialect;

pub use cron_dialect::{Calendar, MINUTES_PER_HOUR};

/// How many fields the documented cron form carries: "A cron() or rate() expression
/// that defines the schedule for rotating your secret", in the six-field form
/// `cron(minutes hours day-of-month month day-of-week year)`
/// (`RotationRulesType$ScheduleExpression`, this service's Smithy model).
pub const CRON_FIELDS: usize = ::service_common::schedule_expression::CRON_FIELDS;

/// The statements this service's schedule-expression reference publishes beyond the ones
/// every such reference states (`L`, `LW` and `<day>W` in the day-of-month field,
/// `<weekday>L` and `<weekday>#<n>` in the day-of-week field): a STEP with no start value
/// (`/8`), which steps from the start of the field's own range — the same occurrences
/// `*/8` names.
const DIALECT: cron_dialect::Dialect = cron_dialect::Dialect {
    step_from_the_start: true,
    wrap_around_ranges: false,
    last_day_of_the_week: false,
};

/// The calendar the documented six cron `fields` name, or the refusal for fields that
/// name none ([`super::INVALID_SCHEDULE_EXPRESSION_MESSAGE`]).
pub fn occurrences(fields: &[&str]) -> Result<Calendar, String> {
    cron_dialect::read(fields, DIALECT)
        .ok_or_else(|| super::INVALID_SCHEDULE_EXPRESSION_MESSAGE.to_string())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use ::chrono::{DateTime, Datelike, Timelike, Utc, Weekday};
    use ::service_common::schedule_expression::cron_dialect::{
        last_day_of_month, last_weekday_of_month,
    };

    use super::*;

    /// An instant a fixed number of seconds past the epoch, so every row runs on a
    /// calendar the test states rather than on the host's clock.
    fn instant(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// The calendar an expression's six fields name.
    fn calendar(expression: &str) -> Result<Calendar, String> {
        let fields: Vec<&str> = expression.split_whitespace().collect();
        occurrences(&fields)
    }

    /// The first occurrence `expression` names after `anchor`, as a UTC instant.
    fn next(expression: &str, anchor: SystemTime) -> Option<DateTime<Utc>> {
        calendar(expression)
            .unwrap_or_else(|refusal| panic!("{expression} states no calendar: {refusal}"))
            .next_after(anchor)
            .map(DateTime::<Utc>::from)
    }

    /// One row of the dialect table: a label for the case, the expression, and what
    /// the day it names has to be.
    type DayRow = (&'static str, &'static str, fn(DateTime<Utc>) -> bool);

    /// RULE: every statement of the service's own dialect names the day of the month
    /// the schedule-expression reference documents for it, and the rest of the
    /// expression restricts that day's occurrences as it does in any other expression.
    ///
    /// The rows differ along which statement the expression carries and which field
    /// carries it, and each is asserted on the calendar fields of the instant rather
    /// than on one recorded value.
    #[test]
    fn each_statement_of_the_dialect_names_the_day_it_documents() {
        // 2024-02-29T12:00:00Z, a Thursday in a leap year.
        let anchor = instant(1_709_208_000);
        // (case, the expression, what the day it names has to be)
        let rows: Vec<DayRow> = vec![
            (
                "the last day of the month",
                "0 17 L * ? *",
                |at| at.day() == last_day_of_month(at) && at.hour() == 17,
            ),
            (
                "the last weekday of the month",
                "0 8 LW * ? *",
                |at| {
                    at.day() == last_weekday_of_month(at)
                        && !matches!(at.weekday(), Weekday::Sat | Weekday::Sun)
                },
            ),
            (
                "the weekday nearest a day of the month",
                "0 8 15W * ? *",
                |at| {
                    (14..=16).contains(&at.day())
                        && !matches!(at.weekday(), Weekday::Sat | Weekday::Sun)
                },
            ),
            (
                "the first Sunday of the month",
                "0 0 ? * SUN#1 *",
                |at| at.weekday() == Weekday::Sun && at.day() <= 7,
            ),
            (
                "the third Friday of the month",
                "0 10 ? * 6#3 *",
                |at| at.weekday() == Weekday::Fri && (15..=21).contains(&at.day()),
            ),
            (
                "the last Friday of the month",
                "0 10 ? * 6L *",
                |at| at.weekday() == Weekday::Fri && at.day() + 7 > last_day_of_month(at),
            ),
            (
                "a step over the hours with no start value",
                "0 /8 ? * SAT *",
                |at| at.weekday() == Weekday::Sat && at.hour() % 8 == 0 && at.minute() == 0,
            ),
        ];

        for (case, expression, names) in rows {
            let at = next(expression, anchor)
                .unwrap_or_else(|| panic!("case {case:?}: {expression} named no occurrence"));
            assert!(
                at > DateTime::<Utc>::from(anchor),
                "case {case:?}: expected an occurrence past the anchor, got {at}"
            );
            assert!(
                names(at),
                "case {case:?}: expected the day {expression} names, got {at}"
            );
        }
    }

    /// RULE: a statement of the dialect names a day in every month, so the occurrences
    /// it names run on without end — the next one is never more than a month and a
    /// week past the one before it, whatever the lengths of the months between.
    ///
    /// The rows differ along the statement, and each is stepped over a whole year so
    /// the months of different lengths (and a leap February) are all crossed.
    #[test]
    fn the_dialect_names_an_occurrence_in_every_month() {
        // The widest gap two consecutive occurrences of one statement can leave: the
        // nth weekday of a long month can fall on its first day and the next month's
        // on its seventh.
        const WIDEST_GAP_IN_DAYS: i64 = 31 + 7;
        for expression in ["0 17 L * ? *", "0 8 LW * ? *", "0 8 1W * ? *", "0 0 ? * SUN#1 *"] {
            // 2023-12-31T00:00:00Z, so the year stepped over is the leap year 2024.
            let mut cursor = instant(1_703_980_800);
            for step in 0..13 {
                let at = next(expression, cursor).unwrap_or_else(|| {
                    panic!("case {expression:?}: no occurrence {step} months in")
                });
                let moved = at
                    .signed_duration_since(DateTime::<Utc>::from(cursor))
                    .num_days();
                assert!(
                    moved <= WIDEST_GAP_IN_DAYS,
                    "case {expression:?}: expected the next occurrence within \
                     {WIDEST_GAP_IN_DAYS} days, got {at} ({moved} days on)"
                );
                cursor = at.into();
            }
        }
    }

    /// RULE: a field no grammar reads in the place it stands is refused, whether or not
    /// a statement of the dialect stands beside it.
    #[test]
    fn a_field_no_grammar_reads_is_refused() {
        for (case, expression) in [
            ("an hour past the end of the day", "0 24 1 * ? *"),
            ("an hour past the end of the day beside a statement", "0 24 L * ? *"),
            ("a month that is not one of the twelve", "0 8 1 13 ? *"),
            ("a day of the month no month has", "0 8 32W * ? *"),
            ("an nth weekday no month holds", "0 8 ? * 6#9 *"),
            ("an nth weekday over a list of weekdays", "0 8 ? * 1,2#3 *"),
            ("an nth weekday over a range of weekdays", "0 8 ? * MON-FRI#2 *"),
            ("the last of a range of weekdays", "0 8 ? * MON-FRIL *"),
            ("a last weekday following no weekday", "0 8 ? * L *"),
        ] {
            assert!(
                calendar(expression).is_err(),
                "case {case:?}: expected {expression} to be refused"
            );
        }
    }
}
