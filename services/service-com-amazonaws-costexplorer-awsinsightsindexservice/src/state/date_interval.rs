// SPDX-License-Identifier: CC0-1.0

//! The `DateInterval` every Cost Explorer report takes: which instant each of its two
//! `YearMonthDay` members names, and the one rule the service enforces on their order.
//!
//! Every retrieval operation in this service takes the SAME `DateInterval`
//! (`GetCostCategories`, `GetCostAndUsage`, `GetDimensionValues`, `GetTags`, the forecasts
//! and the reservation and savings-plans reports), so what its members mean and when a
//! period is refused live here once rather than per handler: two reads asked for the same
//! period must not answer differently, and a second hand-written copy of the reading is
//! also a second chance to get the bare-date form wrong.

use super::Timestamp;
use crate::ops::types::DateInterval;

/// What Cost Explorer answers for a time period whose start is not strictly before its
/// end.
///
/// Cost Explorer's own sentence, and wholly FIXED text: it echoes neither member's value
/// nor the operation, so every refused period reads the same. The parenthesised "(and
/// hour)" is part of that sentence — one wording covers a period given to the day and one
/// given to the hour, which is exactly the two forms `YearMonthDay` admits.
pub const INVERTED_TIME_PERIOD_REFUSAL: &str =
    "Start date (and hour) should be before end date (and hour)";

/// The instant a `YearMonthDay` member names.
///
/// The shape's pattern, `^(\d{4}-\d{2}-\d{2})(T\d{2}:\d{2}:\d{2}Z)?$`, admits a bare date
/// as well as a date-time, and a bare date names the START of that day in UTC, so both
/// forms are read through the one instant reader this service shares rather than compared
/// as text. `None` only for a value that pattern admits but no calendar does
/// (`2026-02-30`), which is also why the member is read rather than sliced.
pub fn parse_year_month_day(value: &str) -> Option<Timestamp> {
    if value.contains('T') {
        Timestamp::parse(value)
    } else {
        Timestamp::parse(&format!("{value}T00:00:00Z"))
    }
}

/// The refusal a `TimePeriod` member carrying a date no calendar admits is answered with.
///
/// The modelled pattern is enforced before a handler runs, so this is reachable only for
/// a value the pattern admits and the calendar does not. It names the member and the
/// value the caller sent, because that is what they have to fix.
pub fn unreadable_time_period_date(member: &str, value: &str) -> String {
    format!("TimePeriod {member} '{value}' is not a date on the calendar")
}

/// The half-open window a `DateInterval` names: `Start` inclusive, `End` exclusive — "if
/// start is 2017-01-01 and end is 2017-05-01, then the data is retrieved from 2017-01-01
/// up to and including 2017-04-30 but not including 2017-05-01"
/// (`smithy_query(query="shape", shape="DateInterval")`).
///
/// `Err` carries the refusal text for a period that names no window: one whose members
/// are not dates, and one whose start does not come strictly before its end.
pub fn time_period_window(period: &DateInterval) -> Result<(Timestamp, Timestamp), String> {
    let start = parse_year_month_day(&period.start)
        .ok_or_else(|| unreadable_time_period_date("Start", &period.start))?;
    let end = parse_year_month_day(&period.end)
        .ok_or_else(|| unreadable_time_period_date("End", &period.end))?;
    if start >= end {
        return Err(INVERTED_TIME_PERIOD_REFUSAL.to_string());
    }
    Ok((start, end))
}
