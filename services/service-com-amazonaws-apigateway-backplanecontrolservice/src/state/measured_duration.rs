// SPDX-License-Identifier: CC0-1.0

//! How long a piece of work this service PERFORMED took, in the whole milliseconds the
//! members that report it are modelled in.
//!
//! `TestInvokeMethodResponse$latency` and `TestInvokeAuthorizerResponse$latency` are both
//! documented "The execution latency, in ms, of the test invoke request", and a stage's
//! `$context.responseLatency` is "the response latency in ms": each one reports a duration
//! this service MEASURED over work it ran, rendered in milliseconds. None of them is a
//! duration a caller chose or a constant this emulator picked — the clock is what answers
//! them — so there is exactly one reading of "the elapsed time in ms" here, shared by every
//! member that reports one.
//!
//! That reading counts the millisecond the work RAN IN: the work behind these members is
//! performed in process and regularly finishes inside a single millisecond, and a
//! measurement truncated towards zero would then report that completed work as having taken
//! NO time — which is the value the member carries when nothing ran at all, so a client
//! reading it cannot tell a fast invocation from one that never happened. The elapsed time
//! is therefore rounded UP to the millisecond, and only a span of exactly zero reports zero.

use std::time::Duration;

/// A millisecond, in the nanoseconds a [`Duration`] is measured in.
const NANOS_PER_MILLI: u128 = 1_000_000;

/// `elapsed` in whole milliseconds, counting the millisecond it ran in: a span of exactly
/// zero is zero milliseconds, and any shorter-than-a-millisecond span that DID elapse is one.
pub fn measured_millis(elapsed: Duration) -> u128 {
    elapsed.as_nanos().div_ceil(NANOS_PER_MILLI)
}

/// The same measurement as the `Long` the `latency` members are modelled as, saturating
/// rather than wrapping: a span past what that member can carry is reported as the largest
/// value it can.
pub fn measured_millis_long(elapsed: Duration) -> i64 {
    i64::try_from(measured_millis(elapsed)).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_measured_span_is_reported_in_the_whole_milliseconds_it_ran_in() {
        // The rows span the boundary the rule is about: no span at all, spans shorter than
        // the unit, exact multiples of it, and spans just past one.
        for (case, elapsed, expected) in [
            ("no span at all", Duration::ZERO, 0),
            ("a single nanosecond", Duration::from_nanos(1), 1),
            ("a third of a millisecond", Duration::from_micros(333), 1),
            ("just under a millisecond", Duration::from_nanos(999_999), 1),
            ("exactly a millisecond", Duration::from_millis(1), 1),
            ("just past a millisecond", Duration::from_nanos(1_000_001), 2),
            ("a millisecond and a half", Duration::from_micros(1_500), 2),
            ("exactly three milliseconds", Duration::from_millis(3), 3),
            ("a whole second", Duration::from_secs(1), 1_000),
        ] {
            let actual = measured_millis(elapsed);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected} ms, got {actual}"
            );
            let reported = measured_millis_long(elapsed);
            assert_eq!(
                i128::from(reported),
                i128::try_from(expected).expect("the expected value is a Long"),
                "case {case:?}: expected the Long {expected}, got {reported}"
            );
        }
    }

    #[test]
    fn a_span_past_what_the_member_can_carry_saturates() {
        let reported = measured_millis_long(Duration::MAX);
        assert_eq!(
            reported,
            i64::MAX,
            "case \"the longest span there is\": expected the largest Long, got {reported}"
        );
    }
}
