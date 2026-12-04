// SPDX-License-Identifier: CC0-1.0

//! The RESOLUTION every instant this service reports is published at.
//!
//! Every timestamp member of this API targets a BARE timestamp shape, which carries no
//! `@timestampFormat` override: `Api$created`, `ChannelNamespace$created` and
//! `ChannelNamespace$lastModified` target `Timestamp`, and
//! `SourceApiAssociation$lastSuccessfulMergeDate` targets `Date`
//! (`smithy_query(query="shape", shape="Api,ChannelNamespace,SourceApiAssociation")`,
//! `smithy_query(query="shape", shape="Timestamp,Date")` — neither target shape carries a
//! trait). The service speaks `restJson1`, so the protocol default applies and each of those
//! members reaches the body as a JSON number of seconds since the epoch, whose fractional part
//! would be the sub-second remainder of the instant behind it.
//!
//! AppSync publishes those stamps at WHOLE-SECOND granularity: the number a response carries
//! is a plain count of epoch seconds. A record is stamped from a clock read at nanosecond
//! resolution, so the single projection below reduces a stored instant to the whole second it
//! falls in, and every member named above — on the create, the update, the read and the
//! listing of every resource that carries one — is reported through it. Reducing rather than
//! rounding keeps a reported instant from running AHEAD of the clock, and the projection is a
//! function of the stored instant alone, so every read of one record answers the same number.
//!
//! Because that granularity is coarser than the clock a call is served from, two calls can
//! fall in one second. For a stamp that reports WHEN SOMETHING LAST HAPPENED to a record — when
//! it last changed, when its last successful merge was performed — that would make the latest
//! one invisible: two reads either side of it answer the same number. So the instant such a
//! stamp is recorded at is taken through [`changed_at`], which advances it past the second the
//! record's previous one was recorded in.

use std::time::SystemTime;

/// One stored instant as this service's timestamp members report it: the whole epoch second
/// the instant falls in.
///
/// The one place a stored `SystemTime` becomes a reported timestamp, so no two operations can
/// publish one record's instants at different resolutions.
pub fn reported_instant(at: SystemTime) -> ::aws_smithy_types::DateTime {
    let stored = ::aws_smithy_types::DateTime::from(at);
    // The remainder is DROPPED, not rounded: the second an instant falls in is the second
    // that has already begun.
    ::aws_smithy_types::DateTime::from_secs(stored.secs())
}

/// The instant an event recorded at `now` is stamped with, for a record whose previous one of
/// the same kind was stamped `previous`.
///
/// Such a stamp (`lastModified`, the date of the last successful merge) is what tells a caller
/// that the resource it is holding is not the resource the service holds, so a call that
/// records a NEW one has to leave that member reporting later than it did before — otherwise
/// two reads either side of it answer the same stamp and what happened in between is
/// invisible. The stamps above are published at whole-second granularity, so `now` is what is
/// recorded whenever it already falls in a later second than `previous`, and the first instant
/// that does otherwise: the opening of the second after the one `previous` falls in. A record
/// stamped twice inside one second therefore reports two stamps one second apart rather than
/// one stamp twice.
pub fn changed_at(previous: SystemTime, now: SystemTime) -> SystemTime {
    use std::time::{Duration, UNIX_EPOCH};

    // The opening of the second after the one `previous` falls in: the earliest instant
    // the projection above reports later than it reports `previous`. An instant before the
    // epoch has no count of seconds since it, and nothing this service stores is one, so
    // such a stamp is treated as the epoch itself.
    let seconds = previous
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or_default();
    // Addition that cannot panic: an instant the platform cannot represent leaves the
    // call's own instant as the one the change is recorded at.
    let advanced = UNIX_EPOCH
        .checked_add(Duration::from_secs(seconds.saturating_add(1)))
        .unwrap_or(now);
    if now >= advanced {
        now
    } else {
        advanced
    }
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

    /// RULE: the instant a change is recorded at always REPORTS later than the record's
    /// previous change, however close to it the call falls — and is the call's own instant
    /// whenever that already reports later.
    #[test]
    fn a_change_is_recorded_at_an_instant_that_reports_later() {
        // Rows differ along how far `now` is from the previous change: before it (a clock
        // that went backwards), the same instant, inside the same second, the opening of
        // the next second, and well past it. Each is run at every sub-second offset the
        // previous change can carry.
        let gaps: [(&str, i64); 6] = [
            ("a clock reading before the previous change", -5_000_000_000),
            ("the same instant", 0),
            ("one nanosecond later", 1),
            ("one millisecond later", i64::from(NANOS_PER_MILLISECOND)),
            ("the next whole second", i64::from(NANOS_PER_SECOND)),
            ("an hour later", 3_600 * i64::from(NANOS_PER_SECOND)),
        ];

        for (offset_case, nanos) in OFFSETS {
            let changed = UNIX_EPOCH + Duration::new(1_795_771_775, nanos);
            for (gap_case, gap) in gaps {
                let case = format!("{offset_case}, then {gap_case}");
                let now = if gap < 0 {
                    changed - Duration::from_nanos(gap.unsigned_abs())
                } else {
                    changed + Duration::from_nanos(gap.unsigned_abs())
                };

                let recorded = changed_at(changed, now);
                let (before, after) =
                    (reported_instant(changed).secs(), reported_instant(recorded).secs());
                assert!(
                    after > before,
                    "case {case:?}: expected a stamp after {before}, got {after}"
                );
                assert!(
                    recorded >= now || now < changed,
                    "case {case:?}: a change must not be recorded before the call, got \
                     {recorded:?} for {now:?}"
                );

                // A call that already falls in a later second is recorded at its own
                // instant: nothing is invented where the clock has moved on by itself.
                if reported_instant(now).secs() > before {
                    assert_eq!(
                        recorded, now,
                        "case {case:?}: expected the call's own instant {now:?}, got {recorded:?}"
                    );
                }
            }
        }
    }
}
