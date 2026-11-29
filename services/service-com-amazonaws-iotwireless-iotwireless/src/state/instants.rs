// SPDX-License-Identifier: CC0-1.0

//! The instants this service STAMPS and the form it RENDERS one in.
//!
//! Part of [`crate::state`]. Two functions, both total: neither takes a value from a
//! request, and the one piece of arithmetic here only drops the sub-second part of a clock
//! reading, so it cannot overflow and cannot panic.

use super::*;

/// A stored instant as the `ISODateTimeString` this service's string date-time members
/// carry (`GetWirelessGatewayTask`'s `TaskCreatedAt` among them).
///
/// `aws_smithy_types` formats it, so the emulator hand-writes no calendar arithmetic;
/// `Format::DateTime` is the RFC-3339 form the modelled `ISODateTimeString` pattern
/// admits. `None` only for an instant that format cannot represent.
pub fn iso_date_time(at: SystemTime) -> Option<String> {
    ::aws_smithy_types::DateTime::from(at)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .ok()
}

/// The instant this service stamps a resource it is creating with: now, at the SECOND
/// precision this service reports a creation time in.
///
/// `CreatedAt` carries no `@timestampFormat`, so it goes onto this service's restJson1
/// wire as an epoch-seconds NUMBER, and every recorded creation time of this service is a
/// whole second — a sub-second fraction is a shape no recorded response carries. The
/// truncation therefore belongs to the STAMP rather than to one reader, so every resource
/// kind reports its creation instant in the same shape and a stored instant is the one the
/// reader reports.
///
/// One function, so the four resource kinds this service stamps cannot drift apart.
pub fn creation_instant() -> SystemTime {
    let now = SystemTime::now();
    match now.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(since_epoch) => SystemTime::UNIX_EPOCH + Duration::from_secs(since_epoch.as_secs()),
        // A clock before the epoch has no whole second to truncate towards; nothing is
        // invented for it.
        Err(_) => now,
    }
}
