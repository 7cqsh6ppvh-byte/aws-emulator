// SPDX-License-Identifier: CC0-1.0

//! The CALENDAR a rule's `cron(...)` schedule expression names, read in the dialect
//! EventBridge publishes for it.
//!
//! "The scheduling expression. For example, `cron(0 20 * * ? *)` or `rate(5 minutes)`"
//! (`PutRule$ScheduleExpression`, this service's Smithy model) — the model bounds only the
//! LENGTH of the member, so the grammar is the one the service's schedule-expression
//! reference publishes: six whitespace-separated fields, `Minutes Hours Day-of-month Month
//! Day-of-week Year`, each written with the wildcards that reference's own table lists for it.
//!
//! The reading itself is the tree's ONE reading of that dialect
//! ([`::service_common::schedule_expression::cron_dialect`]), which every service taking a
//! six-field `cron(...)` expression shares; what belongs HERE is only WHICH of the statements
//! those references state this service's own reference states ([`DIALECT`]).

use ::service_common::schedule_expression::cron_dialect;

pub use cron_dialect::Calendar;

/// The statements this service's schedule-expression reference publishes beyond the ones every
/// such reference states (`L`, `LW` and `<day>W` in the day-of-month field, `<weekday>L` and
/// `<weekday>#<n>` in the day-of-week field):
///
/// * `L` standing alone in the day-of-week field, which that reference states "specifies the
///   last day of the week" — Saturday;
/// * a range whose ends are the wrong way round, which runs from its start through the end of
///   the field's own values and on from their start, so an hour range states the hours over
///   midnight (`22-2`) and a month range the months over the turn of the year (`NOV-FEB`).
///
/// A step written with no start value is NOT one of them: every step this reference states
/// names the value it steps from.
const DIALECT: cron_dialect::Dialect = cron_dialect::Dialect {
    step_from_the_start: false,
    wrap_around_ranges: true,
    last_day_of_the_week: true,
};

/// The calendar the `cron(...)` body `body` names, or `None` when it names none — which is
/// what `PutRule` refuses the expression for
/// ([`super::super::request_validation::schedule_expression_violation`]).
pub fn occurrences(body: &str) -> Option<Calendar> {
    let fields: Vec<&str> = body.split_whitespace().collect();
    cron_dialect::read(&fields, DIALECT)
}

#[cfg(test)]
mod tests {
    //! This service's own dialect, over the statements its reference publishes: which bodies
    //! name a calendar here, and which day each one names.

    use std::time::{Duration, SystemTime};

    use ::chrono::{DateTime, Datelike, Timelike, Utc, Weekday};
    use ::service_common::schedule_expression::cron_dialect::last_day_of_month;

    use super::*;

    /// The first instant `body` names after the anchor below, as a UTC instant.
    ///
    /// 2024-02-29T12:00:00Z, a Thursday in a leap year: every row is read on a calendar this
    /// test states rather than on the host's clock.
    fn next(body: &str) -> Option<DateTime<Utc>> {
        let anchor = SystemTime::UNIX_EPOCH + Duration::from_secs(1_709_208_000);
        occurrences(body)
            .unwrap_or_else(|| panic!("{body:?} names no calendar"))
            .next_after(anchor)
            .map(DateTime::<Utc>::from)
    }

    /// RULE: every statement this service's reference publishes for a cron field names, here,
    /// the day or the values that reference documents for it.
    ///
    /// The rows differ along which statement the body carries and which field carries it,
    /// including the two this service states beyond the shared ones — a bare `L` in the
    /// day-of-week field and a range whose ends are the wrong way round.
    #[test]
    fn this_services_dialect_names_what_its_reference_documents() {
        /// One row: the case, the body, and what the instant it names has to be.
        type DayRow = (&'static str, &'static str, fn(DateTime<Utc>) -> bool);

        let rows: &[DayRow] = &[
            ("the last day of the month", "0 12 L * ? *", |at| {
                at.day() == last_day_of_month(at) && at.hour() == 12
            }),
            ("the weekday nearest a day of the month", "0 12 15W * ? *", |at| {
                (14..=16).contains(&at.day()) && !matches!(at.weekday(), Weekday::Sat | Weekday::Sun)
            }),
            ("the nth weekday of the month", "0 12 ? * 6#3 *", |at| {
                at.weekday() == Weekday::Fri && (15..=21).contains(&at.day())
            }),
            ("the last day of the week", "0 12 ? * L *", |at| {
                at.weekday() == Weekday::Sat
            }),
            ("an hour range past midnight", "0 22-2 * * ? *", |at| {
                [22, 23, 0, 1, 2].contains(&at.hour())
            }),
            ("a month range past the year", "0 12 1 NOV-FEB ? *", |at| {
                [11, 12, 1, 2].contains(&at.month()) && at.day() == 1
            }),
        ];
        for (case, body, names) in rows {
            let at = next(body)
                .unwrap_or_else(|| panic!("case {case:?}: {body:?} named no occurrence"));
            assert!(
                names(at),
                "case {case:?}: expected what {body:?} names, got {at}"
            );
        }
    }

    /// RULE: a statement standing where this service's reference does not document it, and a
    /// value past the ones its field admits, name no calendar — a statement of the dialect
    /// beside them does not make a body one.
    #[test]
    fn a_body_this_services_dialect_does_not_read_names_no_calendar() {
        for (case, body) in [
            ("a day of the month past the longest one", "0 12 32W * ? *"),
            ("an nth weekday no month holds", "0 12 ? * 6#9 *"),
            ("the nearest weekday as an hour", "0 15W * * ? *"),
            ("a statement beside an hour past the day", "0 24 L * ? *"),
            ("a statement in both day fields", "0 12 L * 6#3 *"),
            // This service's reference states the value a step steps from, so a step with
            // none is a field it does not read.
            ("a step with no start value", "0 /8 ? * SAT *"),
        ] {
            let read = occurrences(body);
            assert!(
                read.is_none(),
                "case {case:?}: expected {body:?} to name no calendar, got {read:?}"
            );
        }
    }
}
