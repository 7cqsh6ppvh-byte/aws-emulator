// SPDX-License-Identifier: CC0-1.0

//! The LEDGER a hosted zone's change history is kept in: how many batches it retains, how
//! one is appended, and how a reader walks it.
//!
//! Its own module, small on purpose, because this is where the BOUND on a per-request store
//! growth lives: every accepted change batch is appended to the zone it was submitted
//! against, so without a retention the ledger would grow for the life of the process. The
//! operations that append pass the retention they hold the ledger to
//! ([`MAX_RETAINED_CHANGE_BATCHES`]), and [`record`] is the only appender: it drops the
//! oldest batch past that number, so the history one caller can grow is bounded whatever the
//! request count.
//!
//! What a batch IS, and which of them a read may report, is [`super::change_history`].

use std::collections::VecDeque;

use crate::state::change_history::StoredChangeBatch;

/// The most change batches one zone's history retains.
///
/// Every accepted batch appends one and no API operation deletes one, so past this many the
/// oldest is evicted — the same retention answer the change ledger
/// (`crate::state::ComAmazonawsRoute53Awsdnsv20130401State::changes`) gives. The cap is far
/// above the number of batches any one client session submits, so a batch a caller is
/// reading is never the one evicted.
pub const MAX_RETAINED_CHANGE_BATCHES: usize = 1_000;

/// Append one batch to a zone's ledger, keeping the most recent `retained` of them.
///
/// The ONE appender, and the ONE eviction: past `retained` batches the oldest is dropped,
/// so a zone's history is bounded however many batches are submitted against it. The caller
/// passes the retention, so the bound is stated at the site that grows the store as well as
/// here; a retention of zero would retain nothing, so one batch is always kept.
///
/// Called from the operations that SUBMIT a batch, never from a read.
pub fn record(
    ledger: &mut VecDeque<StoredChangeBatch>,
    batch: StoredChangeBatch,
    retained: usize,
) {
    ledger.push_back(batch);
    while ledger.len() > retained.max(1) {
        ledger.pop_front();
    }
}

/// The batches of a zone's ledger, in the order a read reports them: oldest first, or newest
/// first for a read that asks for that.
///
/// A LAZY walk, so a reader holds only what it keeps: a listing stops at the end of the page
/// it serves, and a single-batch read stops at the batch it was asked for.
///
/// The WHOLE retained ledger is readable: a batch is retained from the zone's creation on
/// (`crate::state::StoredZone::created_at_millis`, the instant `RetentionStartsAt` reports),
/// whatever tier the zone was in when it was submitted.
pub fn readable(
    ledger: &VecDeque<StoredChangeBatch>,
    descending: bool,
) -> Box<dyn Iterator<Item = &StoredChangeBatch> + '_> {
    if descending {
        Box::new(ledger.iter().rev())
    } else {
        Box::new(ledger.iter())
    }
}
