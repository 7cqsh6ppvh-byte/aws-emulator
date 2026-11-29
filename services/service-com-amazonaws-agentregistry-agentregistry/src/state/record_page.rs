// SPDX-License-Identifier: CC0-1.0

//! The order a paginated discovery read serves a registry's records in, and the page of
//! that order a request is answered with.
//!
//! A read that answers a registry's records a page at a time, and resumes where the
//! previous page stopped, needs ONE total order over those records: the position a
//! `nextToken` names is a position in that order, so every record is served exactly once
//! across the pages of a walk only while each page is cut from the same order the
//! resumption is read against.
//!
//! That order is established HERE, from whatever order the records arrive in, rather than
//! taken from the container a registry happens to hold them in: the reads that page over
//! a registry's records state their dependency on this one order and nothing else, so the
//! container may change — and the records may arrive filtered, ranked or concatenated from
//! several registries — without the pages starting to skip or repeat records.

use super::RegistryRecord;

/// `records` in the order every paginated discovery read serves them: ascending record
/// id.
///
/// The record id is what a resumption names (it is the one member of a record that
/// identifies it within its registry), so it is what the order is taken over. Two records
/// of one registry cannot share an id, so the order is total and a walk has one shape.
pub fn in_record_id_order<'a>(
    records: impl Iterator<Item = &'a RegistryRecord>,
) -> Vec<&'a RegistryRecord> {
    let mut ordered: Vec<&RegistryRecord> = records.collect();
    ordered.sort_unstable_by(|left, right| left.record_id.cmp(&right.record_id));
    ordered
}

/// One page of a keyset-paginated read: the records it answers with, and the position the
/// page after it resumes at.
#[derive(Debug)]
pub struct RecordPage<'a> {
    /// The page's records, in [`in_record_id_order`] — the order the response lists them
    /// in.
    pub records: Vec<&'a RegistryRecord>,
    /// The record id the next page must resume strictly after for the caller to see the
    /// records this page left unserved: the last record of this page, which is also the
    /// greatest id on it. `None` when the page left none, which is when the read answers
    /// no `nextToken` at all.
    pub resume_after: Option<&'a str>,
}

/// The page of `records` that follows the position `start_after` names — the record id a
/// previous page stopped on, or `None` for a first page — holding at most `max_results`
/// records.
///
/// `records` may arrive in any order: the page is cut from [`in_record_id_order`], and the
/// resumption keeps exactly the records that order puts after `start_after`, so a walk
/// over the pages of an unchanged registry serves every matching record exactly once.
pub fn page_after<'a>(
    records: impl Iterator<Item = &'a RegistryRecord>,
    start_after: Option<&str>,
    max_results: usize,
) -> RecordPage<'a> {
    let mut unserved = in_record_id_order(records.filter(|record| {
        start_after.is_none_or(|after| record.record_id.as_str() > after)
    }));
    // More records follow this page exactly when the order holds more than it can carry,
    // which is what makes the page truncated and gives the caller a position to resume at.
    let truncated = unserved.len() > max_results;
    unserved.truncate(max_results);
    let resume_after = truncated
        .then(|| unserved.last().map(|record| record.record_id.as_str()))
        .flatten();
    RecordPage {
        records: unserved,
        resume_after,
    }
}
