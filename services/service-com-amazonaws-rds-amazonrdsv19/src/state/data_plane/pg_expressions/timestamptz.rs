// SPDX-License-Identifier: CC0-1.0

//! A value cast to `timestamp with time zone`: the INSTANT its text names, rendered in the
//! session's own time zone.
//!
//! PostgreSQL's `timestamptz` "is the … type … in which the stored value is always in UTC":
//! "for `timestamp with time zone`, the internally stored value is always in UTC … an input
//! value that has an explicit time zone specified is converted to UTC using the appropriate
//! offset for that time zone", and on output "it is converted … to the current `TimeZone` zone"
//! ("Date/Time Types", "Time Zones"). So the same instant written at any offset reads back as
//! one value, printed at the session's zone — which is what makes a cast to the type a
//! normalisation rather than a relabelling of the client's own text.
//!
//! The embedded engine has no such type: a value cast to it would be handed back as the text
//! the client wrote, offset and all. So the cast is rewritten into a call of
//! [`TIMESTAMPTZ_FUNCTION`] ([`rewritten`]), which reads the instant and renders it in the zone
//! the SESSION is reading the clock in ([`super::super::sql_engine::ServerView::time_zone`]) —
//! the same zone every other clock reading of that session is rendered in
//! ([`super::super::engine_time`]), so two readings of one instant cannot disagree.

use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::functions::FunctionFlags;
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use sqlparser::ast::{DataType, Expr, TimezoneInfo};

use super::super::sql_engine::{EngineError, EngineErrorKind, ServerView};
use super::failed;

/// The function a cast to the type is computed by: `pg_timestamptz(<value>)`.
pub const TIMESTAMPTZ_FUNCTION: &str = "pg_timestamptz";

/// Whether `function` is it.
#[must_use]
pub fn is_timestamptz_function(function: &str) -> bool {
    function.eq_ignore_ascii_case(TIMESTAMPTZ_FUNCTION)
}

/// The type the wire reports for a column it produced.
#[must_use]
pub fn function_result_type(function: &str) -> Option<&'static str> {
    is_timestamptz_function(function).then_some("timestamptz")
}

/// `<value>::timestamptz`, and the `CAST(<value> AS timestamp with time zone)` that is the same
/// cast written the other way, as the call this server computes it by; `None` for every other
/// expression.
///
/// Only the cast to the zone-carrying type is rewritten: a cast to `timestamp` WITHOUT a time
/// zone keeps the fields it was written with, which is what that type means, and is left to the
/// engine.
#[must_use]
pub fn rewritten(expr: &Expr) -> Option<Expr> {
    let Expr::Cast {
        expr: value,
        data_type,
        ..
    } = expr
    else {
        return None;
    };
    if !names_the_type(data_type) {
        return None;
    }
    super::call(TIMESTAMPTZ_FUNCTION, &[value.to_string()])
}

/// Whether `data_type` is `timestamp with time zone` under either of its spellings
/// (`timestamptz`, `timestamp with time zone`).
fn names_the_type(data_type: &DataType) -> bool {
    matches!(
        data_type,
        DataType::Timestamp(_, TimezoneInfo::Tz | TimezoneInfo::WithTimeZone)
    )
}

/// Register it on `conn`, reading the session's zone off `view` — the same view every other
/// function of this endpoint answers from, so the zone is the one the session running the
/// statement opened with.
pub fn register_timestamptz_function(
    conn: &Connection,
    view: &Arc<Mutex<ServerView>>,
) -> Result<(), EngineError> {
    let zone = Arc::clone(view);
    conn.create_scalar_function(
        TIMESTAMPTZ_FUNCTION,
        1,
        FunctionFlags::SQLITE_UTF8,
        move |context| {
            let written = match context.get_raw(0) {
                ValueRef::Null => return Ok(None),
                other => text_of(other),
            };
            let session_zone = zone
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .time_zone
                .clone();
            in_the_session_zone(&written, &session_zone).map(Some)
        },
    )
    .map_err(|error| EngineError::new(EngineErrorKind::Internal, error.to_string()))
}

/// The instant `written` names, rendered in `session_zone`.
///
/// The text's own offset is what says WHICH instant it is; text carrying none is a local time
/// in the session's zone, which is how PostgreSQL reads one ("if no time zone is stated …, it is
/// assumed to be in the time zone indicated by the system's `TimeZone` parameter").
pub(super) fn in_the_session_zone(written: &str, session_zone: &str) -> rusqlite::Result<String> {
    use ::service_common::sql_dialect_time::{offset_text, zone_offset_seconds};

    let Some((at, offset)) = super::interval::instant_fields(written) else {
        return Err(failed(format!(
            "invalid input syntax for type timestamp with time zone: \"{written}\""
        )));
    };
    let epoch_seconds = at.and_utc().timestamp();
    // The zone the value is read AGAINST, and the zone it is rendered IN: text with no offset of
    // its own is a local time of the session's zone, so the same zone is used both ways.
    let stated = match offset.is_empty() {
        true => zone_offset_seconds(session_zone, epoch_seconds as f64),
        false => zone_offset_seconds(&offset, epoch_seconds as f64),
    };
    let instant = epoch_seconds - i64::from(stated);
    // ... and the offset the session's zone has AT that instant, which is what a zone observing
    // daylight saving renders it at.
    let rendered = zone_offset_seconds(session_zone, instant as f64);
    let local = ::chrono::DateTime::from_timestamp(
        instant + i64::from(rendered),
        at.and_utc().timestamp_subsec_nanos(),
    )
    .ok_or_else(|| failed(format!("timestamp out of range: \"{written}\"")))?
    .naive_utc();
    Ok(format!(
        "{}{}",
        super::interval::instant_text_of(&local),
        offset_text(rendered)
    ))
}

/// One value as the text it carries, as the functions beside this read one.
fn text_of(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => String::new(),
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).trim().to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of the zone table: the case, the value written, the session's zone, and the
    /// value the type answers with.
    type ZoneRow<'a> = (&'a str, &'a str, &'a str, Option<&'a str>);

    /// RULE: a value cast to the type is the instant its text names — read against its own
    /// offset, or against the session's zone where it states none — rendered in the session's
    /// zone.
    ///
    /// The rows span what the rule generalises over: the offset the text carries (none, `Z`,
    /// a whole hour, a half hour), the zone the session reads in (UTC, a named zone with
    /// daylight saving, a fixed offset), and a value that is no timestamp at all.
    #[test]
    fn a_value_cast_to_the_type_is_its_instant_in_the_sessions_zone() {
        let rows: &[ZoneRow<'_>] = &[
            (
                "an instant written at another offset, read in UTC",
                "2024-06-01 12:00:00-07",
                "UTC",
                Some("2024-06-01 19:00:00+00"),
            ),
            (
                "the same instant written at UTC",
                "2024-06-01 19:00:00+00",
                "UTC",
                Some("2024-06-01 19:00:00+00"),
            ),
            (
                "an instant written with the Z designator",
                "2024-06-01T19:00:00Z",
                "UTC",
                Some("2024-06-01 19:00:00+00"),
            ),
            (
                "an instant at a half-hour offset",
                "2024-06-02 00:30:00+05:30",
                "UTC",
                Some("2024-06-01 19:00:00+00"),
            ),
            (
                "the same instant rendered in a named zone under daylight saving",
                "2024-06-01 19:00:00+00",
                "America/Los_Angeles",
                Some("2024-06-01 12:00:00-07"),
            ),
            (
                "the same instant rendered at a fixed offset",
                "2024-06-01 19:00:00+00",
                "+05:30",
                Some("2024-06-02 00:30:00+05:30"),
            ),
            (
                "text with no offset of its own, which is local to the session's zone",
                "2024-06-01 12:00:00",
                "America/Los_Angeles",
                Some("2024-06-01 12:00:00-07"),
            ),
            (
                "the same text read by a session in UTC",
                "2024-06-01 12:00:00",
                "UTC",
                Some("2024-06-01 12:00:00+00"),
            ),
            (
                "a fraction of a second, which is kept",
                "2024-06-01 19:00:00.25+00",
                "UTC",
                Some("2024-06-01 19:00:00.25+00"),
            ),
            ("a value that is no timestamp", "not a timestamp", "UTC", None),
        ];
        for (case, written, zone, expected) in rows {
            let found = in_the_session_zone(written, zone).ok();
            assert_eq!(
                found.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {found:?}"
            );
        }
    }
}
