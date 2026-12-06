// SPDX-License-Identifier: CC0-1.0

//! The WINDOW rules of this service's query interface: the whole of what decides
//! whether the `startTime`/`endTime` pair a query names is one this service can
//! answer from.
//!
//! Every `StartQuery*` of either query plane takes the same `@required` pair of
//! `Timestamp` members, and every `GetQueryResults*` reports over the pair the query
//! it reads was STARTED with, so the rules live here once rather than once per
//! operation:
//!
//! * the end of the window may not precede its start ([`inverted_window`]), which is
//!   a property of the request alone;
//! * the start may not be further in the past than the flow telemetry a query reads
//!   is retained for ([`start_time_beyond_look_back`]), which is relative to the
//!   instant the call runs;
//! * a window whose start equals its end names no interval to aggregate over, which
//!   this interface reports when the RESULTS of such a query are read
//!   ([`collapsed_window`]) rather than when it is started.

use super::*;

/// The message the modelled 400 for an inverted query window carries.
///
/// A `StartQuery*` request whose `endTime` is earlier than its `startTime` names no
/// window at all, and the refusal is the same sentence whatever the two instants
/// were: it states the relation that failed and echoes nothing of the request. This
/// is the wording the real service answers that condition with, which is why it is
/// a constant rather than built per request.
pub const END_BEFORE_START: &str = "EndTime cannot be before StartTime";

/// The instant `at` names, as nanoseconds from the epoch: the one scale the window
/// rules compare a modelled `Timestamp` and the host clock on, so a value that
/// differs from another below the second still orders correctly.
fn epoch_nanos(at: ::aws_smithy_types::DateTime) -> i128 {
    i128::from(at.secs()) * 1_000_000_000 + i128::from(at.subsec_nanos())
}

/// The same scale for a host-clock instant, so one comparison spans both.
fn clock_nanos(at: SystemTime) -> i128 {
    match at.duration_since(::std::time::UNIX_EPOCH) {
        Ok(since) => i128::try_from(since.as_nanos()).unwrap_or(i128::MAX),
        Err(before) => -(i128::try_from(before.duration().as_nanos()).unwrap_or(i128::MAX)),
    }
}

/// `Some(the modelled 400)` when `end_time` is earlier than `start_time`, `None`
/// when the two bound a window a query can cover.
///
/// Every `StartQuery*` operation takes the same `@required` `startTime` /
/// `endTime` pair, so one check serves them all: a window is well formed when its
/// end is not before its start, and a window whose two instants are EQUAL is
/// accepted here — the real service accepts such a start and reports the collapsed
/// window when the results are read ([`collapsed_window`]).
pub fn inverted_window(
    start_time: ::aws_smithy_types::DateTime,
    end_time: ::aws_smithy_types::DateTime,
) -> Option<ValidationException> {
    if epoch_nanos(end_time) < epoch_nanos(start_time) {
        return Some(ValidationException {
            message: Some(refusal_message(END_BEFORE_START)),
        });
    }
    None
}

/// How far back this service's query interface answers from: the flow telemetry
/// every query of either plane aggregates is retained for seven days, so a window
/// that begins before that names a period no query can be answered for.
///
/// This is a bound on the REQUEST rather than a span of the emulator's own choosing:
/// a start outside it is refused ([`start_time_beyond_look_back`]) instead of
/// answered with a query that would report an empty series for a period the service
/// never held data for.
pub const QUERY_LOOK_BACK: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The message the modelled 400 for a `startTime` older than [`QUERY_LOOK_BACK`]
/// carries.
///
/// The sentence is wholly fixed — it interpolates no instant, no limit and no member
/// name — because what the caller has to do is the same whichever start it named and
/// whichever operation it named it on: narrow the window to the retained period.
pub const START_TIME_BEYOND_LOOK_BACK: &str = "StartTime cannot be more than 7 days in the past";

/// `Some(the modelled 400)` when `start_time` is further before `now` than
/// [`QUERY_LOOK_BACK`], `None` when the window starts inside the retained period.
///
/// The bound is relative to the instant the call runs, which is why it is decided
/// from the clock the store is settled with rather than from the request alone: the
/// same window that is inside the look-back today is outside it a week later, and a
/// query already started keeps the window it was accepted with.
pub fn start_time_beyond_look_back(
    start_time: ::aws_smithy_types::DateTime,
    now: SystemTime,
) -> Option<ValidationException> {
    let earliest = clock_nanos(now) - i128::try_from(QUERY_LOOK_BACK.as_nanos()).unwrap_or(0);
    if epoch_nanos(start_time) < earliest {
        return Some(ValidationException {
            message: Some(refusal_message(START_TIME_BEYOND_LOOK_BACK)),
        });
    }
    None
}

/// The message the modelled 400 for a COLLAPSED window carries: two fixed sentences
/// naming the two input MEMBERS that bound a query's window, with nothing of the
/// request interpolated into either.
pub const COLLAPSED_WINDOW: &str = "The parameter StartTime must not equal parameter EndTime. \
                                    StartTime must be at least 15 minutes before the current time.";

/// `Some(the modelled 400)` when `query` was started for a window whose start equals
/// its end, `None` when its window has width.
///
/// A metric series is aggregated OVER an interval, and a window whose two instants
/// are the same names none, so there is nothing for this interface to evaluate. The
/// start of such a query is accepted and runs to completion — the window is reported
/// where the results are, which is where a caller would otherwise read an empty
/// series it could not tell from a period with no traffic in it — so every
/// `GetQueryResults*` re-checks the window of the record it reports from.
pub fn collapsed_window(query: &Query) -> Option<ValidationException> {
    if epoch_nanos(query.start_time) != epoch_nanos(query.end_time) {
        return None;
    }
    Some(ValidationException {
        message: Some(refusal_message(COLLAPSED_WINDOW)),
    })
}
