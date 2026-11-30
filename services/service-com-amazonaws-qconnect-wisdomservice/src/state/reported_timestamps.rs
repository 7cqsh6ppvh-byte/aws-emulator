// SPDX-License-Identifier: CC0-1.0

//! The resolution every instant this service reports is carried at.
//!
//! Each instant this service stores is read off the host clock, which ticks at whatever
//! resolution the platform offers — microseconds or nanoseconds. The timestamps this API
//! serves carry MILLISECONDS, so a record's stored instant and the member it is reported
//! as are not the same resolution, and the one conversion between them lives here rather
//! than in each record's projection.

use super::*;

/// `at` as the modelled timestamp a response reports it as: the same instant, truncated to
/// whole milliseconds.
///
/// Whichever wire form a member carries — this model types every reported instant as
/// `Timestamp`, which `restJson1` renders as an epoch-seconds number in a JSON body, and
/// renders as RFC 3339 text for the members the model declares `date-time` on — the value
/// is the stored instant at millisecond resolution, so no response carries a finer
/// fractional part than the API publishes.
///
/// The instant itself is unchanged, only the resolution it is REPORTED at is decided here,
/// so a record written once reads back with the same value on every read, and two records
/// written at the same instant report the same timestamp. An instant before the epoch,
/// which only a clock set before 1970 could produce, is reported as the epoch rather than
/// panicking.
///
/// Truncating is what names the millisecond a stored instant FELL IN, which is why this
/// differs from [`reported_millis`], where rounding is what makes a number that came BACK
/// off the wire name the millisecond it was given.
#[must_use]
pub fn reported_instant(at: SystemTime) -> ::aws_smithy_types::DateTime {
    let millis = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|since_epoch| i64::try_from(since_epoch.as_millis()).ok())
        .unwrap_or_default();
    ::aws_smithy_types::DateTime::from_millis(millis)
}

/// The whole milliseconds since the epoch the instant `at` names, rounded to the NEAREST
/// millisecond — the resolution a reported instant is carried at (see
/// [`reported_instant`]).
///
/// This is what two instants stated on the wire are compared at. A `Timestamp` with no
/// declared format travels through a JSON body as an epoch-seconds NUMBER, whose binary
/// fraction cannot state a millisecond exactly, so a value a caller read off a response and
/// sent back names the millisecond it was given without naming the same nanosecond.
/// Rounding is what makes those two one number, while an instant a whole millisecond later
/// is still the greater one.
#[must_use]
pub fn reported_millis(at: &::aws_smithy_types::DateTime) -> i64 {
    at.secs()
        .saturating_mul(1_000)
        .saturating_add(i64::from((at.subsec_nanos() + 500_000) / 1_000_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule: a reported instant carries at most millisecond resolution, and the
    /// milliseconds it carries are the instant's own.
    #[test]
    fn a_reported_instant_carries_whole_milliseconds() {
        // The table spans what the rule generalises over: the epoch itself, a whole
        // second, a whole millisecond, and sub-millisecond ticks of each resolution a host
        // clock may read, which no reported timestamp can carry.
        let cases = [
            ("the epoch", ::std::time::Duration::from_secs(0), 0, 0),
            (
                "a whole second",
                ::std::time::Duration::from_secs(1_700_000_000),
                1_700_000_000,
                0,
            ),
            (
                "a whole millisecond",
                ::std::time::Duration::from_millis(1_700_000_000_123),
                1_700_000_000,
                123_000_000,
            ),
            (
                "a microsecond past a millisecond",
                ::std::time::Duration::from_micros(1_700_000_000_123_456),
                1_700_000_000,
                123_000_000,
            ),
            (
                "a nanosecond past a millisecond",
                ::std::time::Duration::from_nanos(1_700_000_000_123_456_789),
                1_700_000_000,
                123_000_000,
            ),
        ];
        for (case, since_epoch, expected_secs, expected_nanos) in cases {
            let reported = reported_instant(SystemTime::UNIX_EPOCH + since_epoch);
            assert_eq!(
                reported.secs(),
                expected_secs,
                "case {case:?}: expected {expected_secs} epoch seconds, got {reported:?}"
            );
            assert_eq!(
                reported.subsec_nanos(),
                expected_nanos,
                "case {case:?}: expected {expected_nanos} subsecond nanoseconds, got {reported:?}"
            );
        }
    }

    /// The rule: two instants that name the same millisecond compare equal in milliseconds,
    /// however the epoch-seconds number that carried one of them rounded — and an instant a
    /// whole millisecond later is still the greater one.
    #[test]
    fn whole_milliseconds_are_what_two_reported_instants_compare_at() {
        let stored = reported_instant(
            SystemTime::UNIX_EPOCH + ::std::time::Duration::from_micros(1_700_000_000_123_456),
        );
        // The rows span how an epoch-seconds number that travelled the wire can come back:
        // exactly on the millisecond, a hair under it (the nearest `f64` to `.123` is
        // below), a hair over it, and a whole millisecond either side of it.
        let cases = [
            ("the same millisecond", 1_700_000_000_123_000_000u64, true),
            ("a hair under the millisecond", 1_700_000_000_122_999_942, true),
            ("a hair over the millisecond", 1_700_000_000_123_000_058, true),
            ("a millisecond earlier", 1_700_000_000_122_000_000, false),
            ("a millisecond later", 1_700_000_000_124_000_000, false),
        ];
        for (case, nanos, expected_equal) in cases {
            let seen = ::aws_smithy_types::DateTime::from(
                SystemTime::UNIX_EPOCH + ::std::time::Duration::from_nanos(nanos),
            );
            let equal = reported_millis(&stored) == reported_millis(&seen);
            assert_eq!(
                equal, expected_equal,
                "case {case:?}: expected equality {expected_equal} comparing {} with {}, got \
                 {equal}",
                reported_millis(&stored),
                reported_millis(&seen)
            );
        }
    }
}
