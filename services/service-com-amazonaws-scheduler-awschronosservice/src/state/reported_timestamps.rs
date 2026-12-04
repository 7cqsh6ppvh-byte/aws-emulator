// SPDX-License-Identifier: CC0-1.0

//! The resolution the instants this service READS OFF THE CLOCK are reported at.
//!
//! Every instant a request records — when a call minted a schedule or a schedule group, and
//! when a call last changed one — is read off the host clock, which ticks at whatever
//! resolution the platform offers (microseconds or nanoseconds). The members those instants
//! are reported as are plain `@timestamp` members with no `@timestampFormat` override
//! (`smithy_query(query="shape",
//! shape="GetScheduleOutput,GetScheduleGroupOutput,ScheduleSummary,ScheduleGroupSummary")`),
//! so on this restJson1 service they travel in the protocol's default form: an epoch-seconds
//! NUMBER in the JSON body. EventBridge Scheduler serves no finer resolution than a
//! millisecond in one — the same resolution a schedule's own `StartDate`/`EndDate` are held
//! at ([`super::to_millisecond_precision`]).
//!
//! So the instant a record holds and the value it is REPORTED as are not the same
//! resolution, and the conversion between the two lives here once rather than in each
//! reader's projection: every reader of a schedule or a group goes through
//! [`to_wire_timestamp`], so no response reports one resolution while another reports a
//! different one.

use std::time::SystemTime;

use ::aws_smithy_types::DateTime;

/// A server clock reading as the wire `DateTime` the timestamp members carry: the epoch
/// instant at whole-millisecond resolution.
///
/// The reading is reported as the millisecond it falls IN — the sub-millisecond tick the host
/// clock offers is dropped, never carried up into the next millisecond — so a response never
/// reports an instant that has not happened yet, while a client that re-serializes or
/// compares the value sees only digits the service serves. The instant a record HOLDS is
/// untouched: only the resolution it is reported at is decided here, so a record written once
/// reads back as one value on every read and two records written at the same instant report
/// the same value.
///
/// An instant before the epoch, which only a clock set before 1970 could produce, is reported
/// as the epoch rather than panicking.
#[must_use]
pub fn to_wire_timestamp(at: SystemTime) -> DateTime {
    let millis = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|since_epoch| i64::try_from(since_epoch.as_millis()).ok())
        .unwrap_or_default();
    DateTime::from_millis(millis)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// RULE: a reported clock reading carries at most millisecond resolution, and the
    /// milliseconds it carries are the instant's own.
    #[test]
    fn a_reported_instant_carries_whole_milliseconds() {
        // The table spans what the rule generalises over: the epoch itself, a whole second, a
        // whole millisecond, and the sub-millisecond ticks a host clock offers but no
        // EventBridge Scheduler timestamp carries.
        let cases = [
            ("the epoch", Duration::from_secs(0), 0, 0),
            (
                "a whole second",
                Duration::from_secs(1_700_000_000),
                1_700_000_000,
                0,
            ),
            (
                "a whole millisecond",
                Duration::from_millis(1_700_000_000_123),
                1_700_000_000,
                123_000_000,
            ),
            (
                "a microsecond past a millisecond",
                Duration::from_micros(1_700_000_000_123_456),
                1_700_000_000,
                123_000_000,
            ),
            (
                "a nanosecond past a millisecond",
                Duration::from_nanos(1_700_000_000_123_456_789),
                1_700_000_000,
                123_000_000,
            ),
            (
                "a tick short of the next second",
                Duration::from_nanos(1_700_000_000_999_999_999),
                1_700_000_000,
                999_000_000,
            ),
        ];
        for (case, since_epoch, expected_secs, expected_nanos) in cases {
            let reported = to_wire_timestamp(SystemTime::UNIX_EPOCH + since_epoch);
            assert_eq!(
                (reported.secs(), reported.subsec_nanos()),
                (expected_secs, expected_nanos),
                "case {case:?}: expected {expected_secs}s and {expected_nanos}ns, got {reported:?}"
            );
        }
    }

    /// RULE: the resolution is decided per READ, so two reads of one instant report one
    /// value, and reporting a value already at that resolution changes nothing.
    #[test]
    fn one_instant_is_reported_as_one_value() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_nanos(1_700_000_000_987_654_321);
        let first = to_wire_timestamp(at);
        let second = to_wire_timestamp(at);
        assert_eq!(
            (first.secs(), first.subsec_nanos()),
            (second.secs(), second.subsec_nanos()),
            "expected two reads of one instant to report one value, got {first:?} then \
             {second:?}"
        );
        let whole_millis =
            to_wire_timestamp(SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_987));
        assert_eq!(
            (whole_millis.secs(), whole_millis.subsec_nanos()),
            (first.secs(), first.subsec_nanos()),
            "expected the reported instant to be stable under a second reporting, got \
             {whole_millis:?} instead of {first:?}"
        );
    }

    /// RULE: ordering survives the resolution change — an instant recorded later is never
    /// reported as earlier than one recorded before it.
    #[test]
    fn reporting_preserves_the_order_two_instants_were_recorded_in() {
        let base = Duration::from_nanos(1_700_000_000_123_456_789);
        // (case, how much later the second reading is)
        let gaps = [
            ("the same instant", Duration::from_nanos(0)),
            ("a nanosecond later", Duration::from_nanos(1)),
            ("a microsecond later", Duration::from_micros(1)),
            ("a millisecond later", Duration::from_millis(1)),
            ("a second later", Duration::from_secs(1)),
        ];
        for (case, gap) in gaps {
            let earlier = to_wire_timestamp(SystemTime::UNIX_EPOCH + base);
            let later = to_wire_timestamp(SystemTime::UNIX_EPOCH + base + gap);
            let (earlier_millis, later_millis) = (
                earlier.to_millis().expect("a reportable instant"),
                later.to_millis().expect("a reportable instant"),
            );
            assert!(
                later_millis >= earlier_millis,
                "case {case:?}: expected the later reading to report at or after \
                 {earlier_millis}, got {later_millis}"
            );
        }
    }
}
