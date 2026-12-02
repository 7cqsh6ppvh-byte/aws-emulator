// SPDX-License-Identifier: CC0-1.0

//! The window a reported usage instant must fall in, and what a caller is told when it
//! does not.
//!
//! Both metering operations report usage at an instant the caller chooses, and both
//! answer `TimestampOutOfBoundsException` for an instant outside the window — so the
//! band, the end-of-billing-cycle boundary and the message the caller reads are decided
//! here once instead of once per handler.

use chrono::Datelike;

/// How far in the past a `MeterUsage` timestamp may be.
///
/// Cited: `MeterUsageRequest$Timestamp` — "Your application can meter usage for up
/// to six hours in the past."
pub const METER_USAGE_BACKDATING_SECS: i64 = 6 * 3600;

/// How far in the past a `BatchMeterUsage` record's timestamp may be.
///
/// Cited: `UsageRecord$Timestamp` — "Your application can meter usage for up to 24
/// hours in the past."
pub const BATCH_METER_USAGE_BACKDATING_SECS: i64 = 24 * 3600;

/// How long after a billing month has ended usage dated inside it is still accepted.
///
/// Cited: `UsageRecord$Timestamp` — "At the end of each billing cycle, you have a
/// 6-hour grace period to submit usage records for the previous billing month before
/// 06:00 UTC on the first day of the next month."
pub const BILLING_CYCLE_GRACE_SECS: i64 = 6 * 3600;

/// The window one operation accepts a reported usage instant in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageWindow {
    /// How far in the past the reported instant may be.
    pub backdating_secs: i64,
    /// Whether usage dated in a billing month that has ended stops being accepted once
    /// that month's grace period has passed.
    pub billing_cycle_grace: bool,
}

/// The window `MeterUsage` accepts a reported instant in.
///
/// No billing-cycle boundary: `MeterUsageRequest$Timestamp` documents the six-hour
/// band alone, and the grace period is documented for the batch operation's records.
pub const METER_USAGE_WINDOW: UsageWindow = UsageWindow {
    backdating_secs: METER_USAGE_BACKDATING_SECS,
    billing_cycle_grace: false,
};

/// The window one `BatchMeterUsage` record's reported instant must fall in.
pub const BATCH_METER_USAGE_WINDOW: UsageWindow = UsageWindow {
    backdating_secs: BATCH_METER_USAGE_BACKDATING_SECS,
    billing_cycle_grace: true,
};

/// One reported usage instant as a message names it: whole seconds, in UTC.
///
/// An instant no calendar date can hold is named by its epoch second instead, which is
/// all there is to say about it.
pub fn usage_instant_text(timestamp_secs: i64) -> String {
    match ::chrono::DateTime::from_timestamp(timestamp_secs, 0) {
        Some(at) => at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        None => timestamp_secs.to_string(),
    }
}

/// The start of the billing month `at_secs` falls in: 00:00 UTC on its first day.
fn billing_month_start_secs(at_secs: i64) -> Option<i64> {
    let at = ::chrono::DateTime::from_timestamp(at_secs, 0)?;
    Some(
        at.date_naive()
            .with_day(1)?
            .and_time(::chrono::NaiveTime::MIN)
            .and_utc()
            .timestamp(),
    )
}

/// Whether a usage instant lies outside `window` as of `now_secs`.
///
/// Three ways out of the window, the first two from the band itself and the third from
/// the billing cycle: usage in the future, usage older than the backdating the window
/// allows, and — where the window carries the grace period — usage dated in a billing
/// month whose grace period has already passed.
pub fn usage_instant_out_of_bounds(
    timestamp_secs: i64,
    now_secs: i64,
    window: UsageWindow,
) -> bool {
    if timestamp_secs > now_secs || timestamp_secs < now_secs - window.backdating_secs {
        return true;
    }
    if !window.billing_cycle_grace {
        return false;
    }
    // Only the month now falls in is open-ended; usage dated before it belongs to a
    // month that has ended, and is accepted only while that month's grace period runs.
    let Some(cycle_start) = billing_month_start_secs(now_secs) else {
        return false;
    };
    timestamp_secs < cycle_start && now_secs >= cycle_start + BILLING_CYCLE_GRACE_SECS
}

/// The `TimestampOutOfBoundsException` message naming one reported instant, or `None`
/// when that instant lies inside `window`.
///
/// The message names the offending instant because the operation refuses the request
/// whole: the instant is what points the caller at the record to drop.
pub fn usage_instant_problem(
    timestamp_secs: i64,
    now_secs: i64,
    window: UsageWindow,
) -> Option<String> {
    usage_instant_out_of_bounds(timestamp_secs, now_secs, window).then(|| {
        format!(
            "Timestamp {} is out of allowed range",
            usage_instant_text(timestamp_secs)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-03-15T12:00:00Z, mid-month, so the band and the cycle boundary are
    /// independent of each other.
    const MID_MARCH: i64 = 1_773_576_000;

    #[test]
    fn an_instant_is_named_in_utc_whole_seconds() {
        assert_eq!(
            usage_instant_text(MID_MARCH),
            "2026-03-15T12:00:00Z",
            "case mid-month instant: got {}",
            usage_instant_text(MID_MARCH)
        );
    }

    #[test]
    fn the_band_holds_in_both_directions() {
        let window = BATCH_METER_USAGE_WINDOW;
        let rows: &[(&str, i64, bool)] = &[
            ("now", 0, false),
            ("a second in the future", 1, true),
            ("one second inside the band", -window.backdating_secs + 1, false),
            ("exactly at the band's edge", -window.backdating_secs, false),
            ("one second past the band", -window.backdating_secs - 1, true),
        ];
        for (case, offset, expected) in rows {
            let actual = usage_instant_out_of_bounds(MID_MARCH + offset, MID_MARCH, window);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected out-of-bounds {expected}, got {actual}"
            );
        }
    }

    #[test]
    fn the_previous_month_closes_when_its_grace_period_passes() {
        // 2026-04-01T00:00:00Z, so the previous billing month is March.
        let first_of_april = 1_775_001_600;
        let last_hour_of_march = first_of_april - 1800;
        let rows: &[(&str, i64, i64, bool)] = &[
            (
                "inside the grace period",
                first_of_april + BILLING_CYCLE_GRACE_SECS - 60,
                last_hour_of_march,
                false,
            ),
            (
                "at the grace period's end",
                first_of_april + BILLING_CYCLE_GRACE_SECS,
                last_hour_of_march,
                true,
            ),
            (
                "past the grace period, still inside the 24-hour band",
                first_of_april + BILLING_CYCLE_GRACE_SECS + 60,
                last_hour_of_march,
                true,
            ),
            (
                "past the grace period, but dated in the current month",
                first_of_april + BILLING_CYCLE_GRACE_SECS + 60,
                first_of_april + 60,
                false,
            ),
        ];
        for (case, now, timestamp, expected) in rows {
            let actual =
                usage_instant_out_of_bounds(*timestamp, *now, BATCH_METER_USAGE_WINDOW);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected out-of-bounds {expected}, got {actual}"
            );
            // The window without the grace period keeps the same instant: only the band
            // decides there.
            let banded = usage_instant_out_of_bounds(
                *timestamp,
                *now,
                UsageWindow {
                    backdating_secs: BATCH_METER_USAGE_BACKDATING_SECS,
                    billing_cycle_grace: false,
                },
            );
            assert!(
                !banded,
                "case {case:?}: without the grace period the instant is inside the band, got {banded}"
            );
        }
    }

    #[test]
    fn the_problem_names_the_offending_instant() {
        let problem = usage_instant_problem(
            MID_MARCH - BATCH_METER_USAGE_BACKDATING_SECS - 1,
            MID_MARCH,
            BATCH_METER_USAGE_WINDOW,
        );
        assert_eq!(
            problem.as_deref(),
            Some("Timestamp 2026-03-14T11:59:59Z is out of allowed range"),
            "case one second past the band: got {problem:?}"
        );
        assert_eq!(
            usage_instant_problem(MID_MARCH - 60, MID_MARCH, BATCH_METER_USAGE_WINDOW),
            None,
            "case a minute ago: an instant inside the window is no problem"
        );
    }
}
