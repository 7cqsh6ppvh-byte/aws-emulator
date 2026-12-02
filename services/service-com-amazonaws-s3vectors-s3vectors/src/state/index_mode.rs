// SPDX-License-Identifier: CC0-1.0

//! Which `IndexMode` a vector index can be moved to, and the refusal for one it cannot.
//!
//! `UpdateIndexModeInput$indexMode` states both halves of the rule: `ENHANCED`
//! "applies metadata filters before the vector search" and is available to every vector
//! index, while `CLASSIC` "applies metadata filters during the vector search. You can
//! specify CLASSIC only for a vector index in a vector bucket created before September
//! 30, 2026." So whether a mode can be assigned is decided by the creation time of the
//! vector BUCKET the index lives in — not by the index's own age, and not by the mode it
//! currently carries, which a request is free to re-state.
//!
//! The cutoff is a property of the stored bucket, so it is read from that bucket's
//! `creationTime` rather than from the request: a bucket created in this emulator carries
//! the instant it was created, and one of these two modes is open to its indexes forever
//! after.

use std::time::{Duration, SystemTime};

/// The date a vector bucket has to have been created before for `CLASSIC` to be open to
/// its vector indexes — September 30, 2026, as `UpdateIndexModeInput$indexMode` documents
/// it — as a Unix timestamp: 2026-09-30T00:00:00Z, which is 20,726 days after the epoch
/// (56 years, 14 of them leap, plus the 272 days from the start of 2026). A date AWS
/// publishes, so it is spelled once, here, rather than computed.
pub const CLASSIC_CUTOFF_UNIX_SECONDS: u64 = 1_790_726_400;

/// The instant [`CLASSIC_CUTOFF_UNIX_SECONDS`] names. A function rather than a constant
/// because `SystemTime` arithmetic is not available in a constant.
pub fn classic_cutoff() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(CLASSIC_CUTOFF_UNIX_SECONDS)
}

/// Whether `CLASSIC` is open to the vector indexes of a bucket created at
/// `bucket_creation_time`: it is open to a bucket created BEFORE the cutoff and to no
/// other, so a bucket created at the cutoff instant itself is already too new.
pub fn classic_available(bucket_creation_time: SystemTime) -> bool {
    bucket_creation_time < classic_cutoff()
}

/// The `ValidationException` message for a request that asks for `CLASSIC` on a vector
/// index whose bucket is too new for it ([`classic_available`]).
///
/// AWS's own sentence for this refusal, word for word: it names the input member and the
/// vector bucket's lack of support for the mode, interpolating no value from the request
/// or from the store — the date the support turns on is in the documentation rather than
/// in the sentence. Because the sentence names the member itself, the refusal carries no
/// `fieldList` half, exactly as this service's other member-naming sentences do. The
/// status (400) and the error code (`ValidationException`) are the requirements either
/// way.
pub const CLASSIC_NOT_SUPPORTED: &str = "indexMode cannot be set to CLASSIC because the \
vector bucket does not support CLASSIC mode";