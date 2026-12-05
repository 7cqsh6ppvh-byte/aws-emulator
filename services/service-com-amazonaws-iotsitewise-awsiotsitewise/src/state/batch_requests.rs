// SPDX-License-Identifier: CC0-1.0

//! What the BATCH operations of the data endpoint refuse a request — or one entry
//! of it — with, before any entry is served or stored.
//!
//! `BatchGetAssetPropertyValue`, `BatchGetAssetPropertyValueHistory`,
//! `BatchGetAssetPropertyAggregates` and `BatchPutAssetPropertyValue` all carry an
//! `entries` list, and the rules over that list belong to the family rather than
//! to one operation: how many entries one request may carry, how many values one
//! entry of the write may carry, that an `entryId` names ONE entry of the request,
//! and how a per-entry validation failure of a batch READ is worded. Each is
//! stated ONCE here and called from every batch handler, which is what keeps the
//! four from diagnosing one mistake four ways.

/// The sentence a batch operation states a limit it has REACHED in: the limit
/// itself, and nothing of the request that reached it.
///
/// `unit` names what is being counted and per what — entries per request, values
/// per entry — because the service states the same sentence for every such cap.
/// How many the caller actually sent is per-request detail the service keeps out
/// of it.
fn limit_reached_message(limit: usize, unit: &str) -> String {
    format!("Limit has been reached. Maximum allowed limit is {limit} {unit}.")
}

/// The message a BATCH operation refuses a request carrying more than `limit`
/// entries with.
///
/// `limit` is the operation's own DOCUMENTED per-request entry cap (16 for the
/// aggregate and history reads, 128 for the latest-value read, 10 for the write),
/// never a count taken from the request.
///
/// One place, so the four batch data-plane operations cannot each word the same
/// refusal differently.
pub fn batch_entry_limit_message(limit: usize) -> String {
    limit_reached_message(limit, "entries per request")
}

/// The message the batch WRITE refuses ONE entry carrying more than `limit`
/// property values with — the same limit sentence as the per-request cap above
/// ([`batch_entry_limit_message`]), counting the values of an entry instead.
///
/// `limit` is the documented per-entry value cap ("You can specify up to 10
/// propertyValues array elements"). It is a bound on the shape of the entry, so
/// the entry reports it as a request-validation failure rather than as the quota
/// error a service limit is reported with.
pub fn batch_value_limit_message(limit: usize) -> String {
    limit_reached_message(limit, "values per entry")
}

/// How many entries a batch read's `entries` list must carry at the least: a
/// request that names none asks for nothing. The model carries no `@length` on
/// any of the `entries` lists
/// (`smithy_query(query="shape", shape="BatchGetAssetPropertyValueHistoryEntries")`),
/// so this minimum is the service's own and is enforced before any entry is read.
pub const MIN_BATCH_ENTRIES: usize = 1;

/// The message a BATCH read refuses a request whose `entries` list names nothing
/// with: AWS's validation-framework sentence for a COLLECTION whose size broke a
/// constraint — the collection, the constraint class, and the requirement it
/// failed — and nothing of the request, since a list that names nothing has no
/// value for a clause to quote.
///
/// A different refusal from the cap above ([`batch_entry_limit_message`]), which
/// is the service's sentence for a request OVER its documented entry cap: a batch
/// that asks for nothing has reached no limit. The sentence is entirely fixed
/// text — the minimum it states is [`MIN_BATCH_ENTRIES`], never a count taken
/// from the request — and it is stated in ONE place so a reword cannot reach one
/// reader and not another.
pub const EMPTY_BATCH_MESSAGE: &str =
    "Entries size failed to satisfy constraint: Must be at least 1 entry per request.";

/// The message a batch operation refuses a request that repeats an `entryId`
/// with. Entirely fixed text, naming nothing of the request.
///
/// An `entryId` is how the answer keys an entry's result (`successEntries`,
/// `errorEntries` and `skippedEntries` all report one), so an id used twice names
/// no single entry and the whole request is refused — nothing of it read, nothing
/// of it stored.
pub const ENTRY_ID_IS_NOT_UNIQUE: &str = "Entry Id is not unique";

/// The first `entryId` of `entry_ids` that an earlier entry of the same request
/// already used, or `None` when every id names one entry.
///
/// One place, so the three batch reads and the batch write agree about what makes
/// an entry list addressable.
pub fn repeated_entry_id<'a, I>(entry_ids: I) -> Option<&'a str>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut seen = ::std::collections::HashSet::new();
    entry_ids.into_iter().find(|entry_id| !seen.insert(*entry_id))
}

/// How a batch READ words the validation failures of ONE entry: the entry's own
/// members are validated as a group and what they failed is reported as a LIST,
/// so the sentence a single-property read is refused with appears inside square
/// brackets when the same mistake is made by one entry of a batch.
///
/// Only the entry's own VALIDATION is worded this way. An entry that is
/// well-formed but names a property the store does not hold is a resolution
/// failure, stated in the data endpoint's own not-found wording
/// ([`super::property_not_found_message`], [`super::property_alias_not_found_message`])
/// exactly as the single reads state it.
pub fn entry_validation_message(sentence: &str) -> String {
    format!("[{sentence}]")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a limit refusal states the limit and the unit it counts, and nothing
    /// of the request; the per-request entry cap and the per-entry value cap are
    /// the same sentence over different units.
    #[test]
    fn a_limit_refusal_states_the_limit_and_nothing_of_the_request() {
        // (case, the sentence, the limit it was built for)
        let rows: [(&str, String, usize); 4] = [
            ("entries, the write's cap", batch_entry_limit_message(10), 10),
            ("entries, the history cap", batch_entry_limit_message(16), 16),
            (
                "entries, the latest-value cap",
                batch_entry_limit_message(128),
                128,
            ),
            ("values, the write's cap", batch_value_limit_message(10), 10),
        ];
        for (case, sentence, limit) in rows {
            assert!(
                sentence.starts_with("Limit has been reached. Maximum allowed limit is "),
                "case {case:?}: expected the limit sentence, got {sentence:?}"
            );
            assert!(
                sentence.contains(&limit.to_string()),
                "case {case:?}: expected the limit {limit} to be stated, got {sentence:?}"
            );
            assert!(
                sentence.ends_with('.'),
                "case {case:?}: expected a closed sentence, got {sentence:?}"
            );
        }
        assert_ne!(
            batch_entry_limit_message(10),
            batch_value_limit_message(10),
            "the two caps count different things, so they are two sentences"
        );
    }

    /// RULE: an `entryId` names ONE entry of a request, so the first repeat is
    /// reported and a list of distinct ids reports none.
    ///
    /// The rows span the shapes an entry list takes: empty, one entry, distinct
    /// ids, a repeat at the front, a repeat far apart, and an id used three times.
    #[test]
    fn a_repeated_entry_id_is_the_first_one_used_twice() {
        // (case, the ids of the request, the first repeated id)
        let rows: [(&str, &[&str], Option<&str>); 6] = [
            ("no entry at all", &[], None),
            ("one entry", &["a"], None),
            ("distinct ids", &["a", "b", "c"], None),
            ("a repeat straight away", &["a", "a", "b"], Some("a")),
            ("a repeat far apart", &["a", "b", "c", "b"], Some("b")),
            ("one id three times", &["z", "z", "z"], Some("z")),
        ];
        for (case, ids, expected) in rows {
            let actual = repeated_entry_id(ids.iter().copied());
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a batch read reports an entry's validation failure as the list it
    /// is, so the single reads' sentence appears bracketed.
    #[test]
    fn an_entry_validation_failure_is_reported_as_a_list() {
        for sentence in [
            super::super::START_DATE_MUST_BE_BEFORE_END_DATE,
            super::super::BOTH_IDS_OR_AN_ALIAS,
            super::super::ALL_THREE_CANNOT_BE_PROVIDED,
        ] {
            let worded = entry_validation_message(sentence);
            assert_eq!(
                worded,
                format!("[{sentence}]"),
                "expected the sentence bracketed, got {worded:?}"
            );
        }
    }

    /// RULE: an `entries` list that names nothing is refused in the
    /// validation-framework's size-constraint sentence about that collection,
    /// which is NOT the limit sentence a request over the cap states: a batch
    /// that asks for nothing has reached no limit.
    #[test]
    fn an_empty_entry_list_states_one_clause_about_the_collection() {
        assert_eq!(
            EMPTY_BATCH_MESSAGE,
            format!(
                "Entries size failed to satisfy constraint: Must be at least \
                 {MIN_BATCH_ENTRIES} entry per request."
            ),
            "expected the collection's size-constraint sentence, got {EMPTY_BATCH_MESSAGE:?}"
        );
        for cap in [10usize, 16, 128] {
            assert_ne!(
                EMPTY_BATCH_MESSAGE,
                batch_entry_limit_message(cap),
                "a batch that asks for nothing has reached no limit"
            );
        }
    }
}
