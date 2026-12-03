// SPDX-License-Identifier: CC0-1.0

//! The reading this crate's two delete suites share of what a read issued AFTER a
//! delete answers.
//!
//! RULE: a delete of this service persists, so a read addressed to something the
//! service can no longer resolve answers HTTP 404 `ResourceNotFoundException` —
//! naming that shape in `x-amzn-errortype` and stating the sentence this service
//! words that lookup failure with. Both `GetGeofence` and `GetDevicePosition` model
//! `ResourceNotFoundException` at `httpError` 404 with a required `Message`
//! (`smithy_query(query="operation",operation="GetGeofence,GetDevicePosition")`),
//! and the sentence is the lookup's own: the named-resource sentence for a geofence
//! the collection does not hold, the no-records sentence for a device whose tracker
//! resolved and holds no samples.
//!
//! The four things a refusal owes are asserted by [`crate::harness::assert_refused`],
//! which every suite of this crate shares; this module names the one status and
//! shape those two reads answer with, so `geofence_deletion` and
//! `device_position_history_deletion` cannot drift on them. Declared by `automod`
//! like every other file under `tests/all`, so a suite reaches it as
//! `crate::reads_after_a_delete`.

use crate::harness::{assert_refused, Answer};

/// The error shape both of those lookups answer with, written out here rather than
/// read off the crate so a reworded constant fails the suites instead of moving
/// with them.
pub const NOT_FOUND_SHAPE: &str = "ResourceNotFoundException";

/// The status a read of something the service can no longer resolve answers with.
pub const GONE_STATUS: u16 = 404;

/// How often each suite repeats a post-delete read: a read changes nothing, so
/// every attempt answers exactly what the first did rather than a client polling
/// for the delete spinning to exhaustion. More than one, and one place for both
/// suites, so neither can drift to a single read.
pub const REPEATED_READS: usize = 3;

/// Assert `answer` is the refusal this service answers for something a delete took
/// away, stating `sentence`.
pub fn assert_read_as_gone(case: &str, answer: &Answer, sentence: &str) {
    assert_refused(case, answer, GONE_STATUS, NOT_FOUND_SHAPE, sentence);
}
