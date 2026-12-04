// SPDX-License-Identifier: CC0-1.0

//! The bound a caller's MIME tree is held to BEFORE anything parses it — the one pre-parse
//! reading of a raw message every path of this service that reads one applies.
//!
//! Parsing a MIME tree descends once per nesting level, and the nesting is the CALLER's to
//! choose, so the depth of that descent is caller-chosen too: a message nesting deeply enough
//! exhausts the stack of whatever thread parses it, which ends the process rather than the
//! request. What stands between the two is the containers a message DECLARES, counted on the
//! bytes, linearly, with no recursion at all — the workspace's one reading of that count
//! ([`::service_common::mime_parse_bounds`], which this module is now a thin view of) — and a
//! message declaring more than [`super::MAX_MULTIPART_CONTAINERS`] of them, or carrying more
//! than [`super::MAX_MESSAGE_BYTES`], is one no reader of this service hands to a parser
//! ([`within_parse_bounds`]).
//!
//! What stays HERE is this service's own two ceilings, because the shared reading answers the
//! count and leaves the ceiling to the service that applies it.
//!
//! One module, because two paths need the same bound: `SendRawEmail`, which REFUSES a message
//! past it ("the maximum message size, including attachments, is 10 MB"), and the receiving
//! half's content scan ([`super::received_scan`]), which scans the message's own bytes and
//! leaves its parts alone rather than refusing anything — a message is RECEIVED after it was
//! accepted, so there is nobody left to refuse.

/// How many `multipart` containers the raw message DECLARES — the workspace's one reading of
/// that count, re-exported so this service's paths keep naming it here.
pub use ::service_common::mime_parse_bounds::multipart_containers;

/// Whether `raw` is a message a parser may be handed: no larger than one this service accepts
/// at all, and declaring no more containers than the descent that builds its tree may take.
///
/// Read on the BYTES, so nothing recursive runs before the answer is known.
#[must_use]
pub fn within_parse_bounds(raw: &[u8]) -> bool {
    raw.len() <= super::MAX_MESSAGE_BYTES
        && ::service_common::mime_parse_bounds::within_container_bound(
            raw,
            super::MAX_MULTIPART_CONTAINERS,
        )
}
