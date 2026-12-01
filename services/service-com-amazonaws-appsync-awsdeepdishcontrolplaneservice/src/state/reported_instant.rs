// SPDX-License-Identifier: CC0-1.0

//! The RESOLUTION the stamps of an `Api` and of a `ChannelNamespace` are reported at.
//!
//! `Api$created`, `ChannelNamespace$created` and `ChannelNamespace$lastModified` — when the
//! record was created and when it was last changed — all target the BARE `Timestamp` shape,
//! which carries no `@timestampFormat` override
//! (`smithy_query(query="shape", shape="Api,ChannelNamespace")`,
//! `smithy_query(query="shape", shape="Timestamp")`). The service speaks `restJson1`, so the
//! protocol default applies and each of those members reaches the body as a JSON number of
//! seconds since the epoch, whose fractional part would be the sub-second remainder of the
//! instant behind it.
//!
//! AppSync publishes those stamps at WHOLE-SECOND granularity: the number a response carries
//! is a plain count of epoch seconds. A record is stamped from a clock read at nanosecond
//! resolution, so the single projection below reduces a stored instant to the whole second it
//! falls in, and every member named above — on the create, the update, the read and the
//! listing of either resource — is reported through it. Reducing rather than rounding keeps a
//! reported instant from running AHEAD of the clock, and the projection is a function of the
//! stored instant alone, so every read of one record answers the same number.

use std::time::SystemTime;

/// One stored instant as an `Api`'s and a `ChannelNamespace`'s stamps report it: the whole
/// epoch second the instant falls in.
///
/// The one place a stored `SystemTime` becomes one of those reported timestamps, so no two
/// operations can publish one record's instants at different resolutions.
pub fn reported_instant(at: SystemTime) -> ::aws_smithy_types::DateTime {
    let stored = ::aws_smithy_types::DateTime::from(at);
    // The remainder is DROPPED, not rounded: the second an instant falls in is the second
    // that has already begun.
    ::aws_smithy_types::DateTime::from_secs(stored.secs())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use ::aws_smithy_types::date_time::Format;

    use super::*;

    /// One second, and one millisecond, in nanoseconds.
    const NANOS_PER_SECOND: u32 = 1_000_000_000;
    const NANOS_PER_MILLISECOND: u32 = 1_000_000;

    /// The sub-second offsets a clock read can land at, spanning what the rule generalises
    /// over: the whole second itself, the finest offset there is, a microsecond, a
    /// millisecond, the sub-microsecond offset of the kind a host clock really returns, the
    /// half second (so reducing is told apart from rounding up) and the last nanosecond
    /// before the next second.
    const OFFSETS: [(&str, u32); 7] = [
        ("the whole second", 0),
        ("one nanosecond", 1),
        ("one microsecond", 1_000),
        ("one millisecond", NANOS_PER_MILLISECOND),
        ("a nanosecond-resolution offset", 171_404_600),
        ("the half second", NANOS_PER_SECOND / 2),
        ("the last nanosecond of the second", NANOS_PER_SECOND - 1),
    ];

    /// The whole epoch seconds the table below adds its offsets to: the epoch itself, a
    /// second of this era and one far in the future — the rule is about the remainder, so
    /// which second carries it does not matter.
    const SECONDS: [(&str, u64); 3] = [
        ("the epoch itself", 0),
        ("a second of this era", 1_795_771_775),
        ("a second far in the future", 4_102_444_800),
    ];

    /// RULE: a reported instant is the whole epoch second the stored instant falls in,
    /// whatever sub-second offset the clock was read at.
    #[test]
    fn a_reported_instant_carries_whole_seconds() {
        for (second_case, seconds) in SECONDS {
            for (offset_case, nanos) in OFFSETS {
                let case = format!("{second_case} plus {offset_case}");
                let reported = reported_instant(UNIX_EPOCH + Duration::new(seconds, nanos));
                assert_eq!(
                    reported.subsec_nanos(),
                    0,
                    "case {case:?}: a reported instant carries whole seconds, got {} ns",
                    reported.subsec_nanos()
                );
                assert_eq!(
                    u64::try_from(reported.secs()).expect("an instant at or after the epoch"),
                    seconds,
                    "case {case:?}: dropping the remainder must not move the second, got {}",
                    reported.secs()
                );

                // What the protocol default writes for that instant: a plain count of epoch
                // seconds, with no fractional part at all.
                let written = reported
                    .fmt(Format::EpochSeconds)
                    .unwrap_or_else(|error| panic!("case {case:?}: epoch seconds format: {error}"));
                assert_eq!(
                    written,
                    seconds.to_string(),
                    "case {case:?}: the member is written as whole epoch seconds, got {written:?}"
                );
            }
        }
    }

    /// RULE: the projection is a function of the stored instant — applying it again changes
    /// nothing, and an instant that is not earlier than another never reports earlier.
    #[test]
    fn reducing_is_stable_and_keeps_the_order_of_two_instants() {
        for (second_case, seconds) in SECONDS {
            let mut previous: Option<::aws_smithy_types::DateTime> = None;
            for (offset_case, nanos) in OFFSETS {
                let case = format!("{second_case} plus {offset_case}");
                let at = UNIX_EPOCH + Duration::new(seconds, nanos);
                let reported = reported_instant(at);

                let again = reported_instant(
                    UNIX_EPOCH
                        + Duration::new(
                            u64::try_from(reported.secs()).expect("an instant after the epoch"),
                            reported.subsec_nanos(),
                        ),
                );
                assert_eq!(
                    (again.secs(), again.subsec_nanos()),
                    (reported.secs(), reported.subsec_nanos()),
                    "case {case:?}: reducing an already reduced instant changes nothing, got {:?}",
                    (again.secs(), again.subsec_nanos())
                );

                // The offsets above only grow, so neither may the reported instant shrink.
                if let Some(earlier) = previous {
                    assert!(
                        reported.secs() >= earlier.secs(),
                        "case {case:?}: a later instant must not report earlier than {}, got {}",
                        earlier.secs(),
                        reported.secs()
                    );
                }
                previous = Some(reported);
            }
        }
    }
}
