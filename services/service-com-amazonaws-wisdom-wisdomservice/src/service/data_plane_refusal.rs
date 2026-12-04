// SPDX-License-Identifier: CC0-1.0

//! The validity WINDOW a presigned URL states, read back off the URL — what tells the two
//! credential classes of a data-plane refusal apart ([`super::plane_refusal`]).
//!
//! A URL this endpoint hands out carries the instant it was signed at and how long from that
//! instant it stays usable (`X-Amz-Date`, `X-Amz-Expires`), and the emulator's authentication
//! layer judges it by them — reaching ONE verdict for a URL presented too late and the same
//! verdict for one presenting no usable credential at all. The object store these planes
//! stand in for words those two differently, so which of them a refusal is about can only be
//! read back off the URL, which is what this module answers.
//!
//! The window itself is not re-judged here and nothing is refused here: the layer already
//! decided, and this reads the request only for the stamp and the window it states. A
//! header-signed request carries neither, so it is never reported as late.
//!
//! The Amazon Q in Connect view of this SAME endpoint reads the same window, from the module
//! that owns its other signing-window rule
//! (`services/service-com-amazonaws-qconnect-wisdomservice/src/service/signature_window.rs`).

use ::std::time::{Duration, SystemTime};

use super::*;

/// The query parameters a presigned URL states its own validity window in: the instant it was
/// signed at, and how long from that instant it stays usable (AWS General Reference,
/// *Authenticating requests: using query parameters*).
const X_AMZ_DATE: &str = "X-Amz-Date";
const X_AMZ_EXPIRES: &str = "X-Amz-Expires";

/// Whether the PRESIGNED URL `req` presents states its own validity window and that window
/// has already passed at `now`.
///
/// `false` for a request stating no readable stamp or no window — a header-signed request
/// carries neither, and its own signing window is not this one.
pub(super) fn presigned_window_passed(req: &RtRequest, now: SystemTime) -> bool {
    let mut signed_at: Option<SystemTime> = None;
    let mut window: Option<Duration> = None;
    let query = req.uri().split_once('?').map(|(_, query)| query);
    for (parameter, value) in query
        .unwrap_or_default()
        .split('&')
        .filter_map(|pair| pair.split_once('='))
    {
        if parameter.eq_ignore_ascii_case(X_AMZ_DATE) {
            signed_at = amz_instant(value);
        } else if parameter.eq_ignore_ascii_case(X_AMZ_EXPIRES) {
            window = value.parse::<u64>().ok().map(Duration::from_secs);
        }
    }
    let (Some(signed_at), Some(window)) = (signed_at, window) else {
        return false;
    };
    // A stamp spells no fraction of a second, so the comparison is made at that granularity:
    // a URL presented exactly at the edge of its window is not late by a fraction its own
    // stamp cannot state.
    to_the_second(now)
        .duration_since(signed_at)
        .is_ok_and(|elapsed| elapsed > window)
}

/// The instant `stamp` — a SigV4 stamp `YYYYMMDDTHHMMSSZ` — names, or `None` for anything
/// that is not that form.
///
/// Read through the timestamp library's own RFC 3339 reader: SigV4's basic form differs from
/// RFC 3339 only in the separators it omits, so they are put back and the library reads it —
/// no calendar arithmetic is written here.
fn amz_instant(stamp: &str) -> Option<SystemTime> {
    let (date, time) = stamp.strip_suffix('Z')?.split_once('T')?;
    if date.len() != 8 || time.len() != 6 {
        return None;
    }
    if !date.chars().chain(time.chars()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let rfc3339 = format!(
        "{}-{}-{}T{}:{}:{}Z",
        &date[..4],
        &date[4..6],
        &date[6..],
        &time[..2],
        &time[2..4],
        &time[4..]
    );
    let parsed = ::aws_smithy_types::DateTime::from_str(
        &rfc3339,
        ::aws_smithy_types::date_time::Format::DateTime,
    )
    .ok()?;
    SystemTime::try_from(parsed).ok()
}

/// `instant` with its sub-second part dropped.
fn to_the_second(instant: SystemTime) -> SystemTime {
    match instant.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(since) => SystemTime::UNIX_EPOCH + Duration::from_secs(since.as_secs()),
        Err(_) => instant,
    }
}
