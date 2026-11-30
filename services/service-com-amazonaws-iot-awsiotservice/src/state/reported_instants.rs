// SPDX-License-Identifier: CC0-1.0

//! The RESOLUTION every instant this service reports is carried at.
//!
//! A timestamp member of this API is a plain `timestamp` with no `@timestampFormat`
//! override — `AuthorizerDescription$creationDate` and `$lastModifiedDate` target
//! `DateType`, "The UNIX timestamp of when the authorizer was created"
//! (`smithy_query(query="shape",shape="AuthorizerDescription")`) — so the service's
//! `restJson1` protocol carries it in the body as a JSON number of seconds since the
//! epoch whose fractional part is the sub-second remainder, and the finest remainder
//! this API states an instant to is the MILLISECOND.
//!
//! The host clock a record is stamped from reads far finer than that (a `SystemTime` on
//! Linux carries nanoseconds), so the remainder has to be reduced somewhere, or the
//! number on the wire carries digits no reader of this API ever sees: a client that
//! round-trips the value through a millisecond-resolution type, compares two responses,
//! hashes one or pins it in a golden file matches the real service and diverges here.
//! [`to_date_time`] is where it is reduced — the ONE conversion every projection of a
//! stored instant in this crate goes through, so no record can report a finer remainder
//! than another.

use std::time::SystemTime;

/// Nanoseconds in one millisecond: the unit the sub-second remainder of a reported
/// instant is a whole number of.
const NANOS_PER_MILLISECOND: u32 = 1_000_000;

/// The modelled timestamp for the stored instant `at`, at the millisecond resolution
/// this service reports its instants with.
///
/// The remainder is the whole millisecond the instant FALLS IN — reduced, never rounded
/// up — so a reported instant never runs ahead of the clock that stamped it, and the
/// epoch-seconds number it is serialized as carries at most three fractional digits.
pub fn to_date_time(at: SystemTime) -> ::aws_smithy_types::DateTime {
    let instant = ::aws_smithy_types::DateTime::from(at);
    ::aws_smithy_types::DateTime::from_secs_and_nanos(
        instant.secs(),
        instant.subsec_nanos() / NANOS_PER_MILLISECOND * NANOS_PER_MILLISECOND,
    )
}
