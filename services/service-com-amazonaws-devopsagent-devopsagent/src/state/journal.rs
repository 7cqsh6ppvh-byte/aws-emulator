// SPDX-License-Identifier: CC0-1.0

//! The journal of one execution: the records this service writes about what
//! happened inside it, and the one place a listing of them is selected, ordered
//! and resumed.
//!
//! A journal record is "execution details and content" (`JournalRecord`), so it is
//! written where the service records something about an execution, never where one
//! is read: [`ExecutionJournal::record`] is the single append path, and
//! [`ExecutionJournal::selected`] the single read path, so the order a record is
//! listed in cannot disagree with the order it was written in.
//!
//! A journal belongs to the execution it is the journal OF — it is held on that
//! execution's record — so a record of one execution can never be served for
//! another, and an identifier nothing has recorded anything under has an empty
//! journal rather than a journal of someone else's records.

use std::collections::BTreeMap;
use std::ops::Bound;
use std::time::SystemTime;

use super::{caller_identity, decode_minted_token, to_date_time};
use crate::ops::types::{JournalRecord, UserReference};

/// The kind of resource a journal `recordId` is minted for, which is also the
/// prefix [`mint_id`](super::ComAmazonawsDevopsagentDevopsagentState::mint_id) puts
/// in front of its sequence — so it is what [`decode_journal_token`] reads a
/// pagination cursor back as.
pub(super) const JOURNAL_RECORD_ID_KIND: &str = "journal";

/// The most journal records one execution keeps readable.
///
/// CHOSEN: the model bounds neither how many records an execution's journal holds
/// nor how long one is kept, so this is how far back this emulator serves. Once a
/// further record is written the oldest one is dropped, which is what keeps one
/// execution's journal bounded however many events it accumulates.
pub const MAX_JOURNAL_RECORDS_PER_EXECUTION: usize = 1_000;

/// The `recordType` of the record that opens a chat execution's journal: the
/// execution was created.
///
/// `JournalRecord$recordType` is "the type of this journal record", an open string
/// the model gives no values for (`smithy_query(query="shape",
/// shape="JournalRecord")`), so the vocabulary is the service's own. These two are
/// the events the chat plane records about an execution it persists — its creation,
/// and each change to it — and a filter that names neither selects nothing rather
/// than being refused, because `recordType` is a filter and not an enum.
pub const JOURNAL_RECORD_TYPE_EXECUTION_CREATED: &str = "CHAT_EXECUTION_CREATED";

/// The `recordType` of the record a change to a chat execution writes; see
/// [`JOURNAL_RECORD_TYPE_EXECUTION_CREATED`].
pub const JOURNAL_RECORD_TYPE_EXECUTION_UPDATED: &str = "CHAT_EXECUTION_UPDATED";

/// The `OrderType` values, from the model's enum (`smithy_query(query="shape",
/// shape="OrderType")`): a journal listing is sorted by the records' timestamps,
/// oldest first under `ASC` and newest first under `DESC`.
pub const ORDER_ASC: &str = "ASC";
pub const ORDER_DESC: &str = "DESC";

/// The `UserType` a journal record attributes an event to.
///
/// ONE value, for the reason [`super::IAM_IDENTITY_DISPLAY_NAME`] states: every
/// call this service serves is signed with the credentials of an IAM identity, and
/// nothing it serves is reachable unsigned or through an identity provider this
/// emulator stands in for, so no other kind of identity records an event here.
pub const JOURNAL_USER_TYPE_IAM: &str = "IAM";

/// The refusal message a journal listing answers with when the `nextToken` it was
/// given is not one this service issued.
///
/// Wholly FIXED text, with no variable part: it is how the service words this class
/// of refusal, so the token is not echoed back and no member is named. The recorded
/// refusal of a made-up token on this listing carries exactly these words.
pub const JOURNAL_INVALID_PAGINATION_TOKEN_MESSAGE: &str = "Invalid pagination token format";

/// The journal record a pagination token this service issued over one execution's
/// journal resumes after, or `None` when the token is not one it issued.
///
/// A cursor in that listing names a record by the identifier this service minted
/// for it, so it is read back through the same decoding every other minted cursor
/// uses — which is what makes a token this service never issued a refusal rather
/// than a resume point past every record.
pub fn decode_journal_token(token: &str) -> Option<String> {
    decode_minted_token(token, JOURNAL_RECORD_ID_KIND)
}

/// One persisted journal record: what happened, when, what it carries and who
/// caused it.
#[derive(Debug, Clone)]
pub struct JournalEntryRecord {
    /// The identifier minted for this record, from the journal plane's own
    /// monotonic sequence — so the records of one journal sort in the order they
    /// were written, which is the order their timestamps are in.
    pub record_id: String,
    /// What kind of event this record reports; one of the
    /// `JOURNAL_RECORD_TYPE_*` values.
    pub record_type: String,
    /// The members of the execution this record reports, as the event carried
    /// them.
    pub content: ::aws_smithy_types::Document,
    pub created_at: SystemTime,
    /// The identity whose request caused this event, absent for an event no
    /// caller's request caused.
    pub user: Option<UserReference>,
}

impl JournalEntryRecord {
    /// The modelled `JournalRecord` for this record, inside the execution and space
    /// it belongs to.
    pub fn to_api(&self, agent_space_id: &str, execution_id: &str) -> JournalRecord {
        JournalRecord {
            agent_space_id: agent_space_id.to_string(),
            execution_id: execution_id.to_string(),
            record_id: self.record_id.clone(),
            content: self.content.clone(),
            created_at: to_date_time(self.created_at),
            record_type: self.record_type.clone(),
            user_reference: self.user.clone(),
        }
    }
}

/// The journal of one execution: its records, keyed by the identifier minted for
/// each, so the map's own order IS the order they were written in.
#[derive(Debug, Clone, Default)]
pub struct ExecutionJournal {
    records: BTreeMap<String, JournalEntryRecord>,
}

impl ExecutionJournal {
    /// Append `entry` to this journal, dropping the oldest record while the
    /// journal is over [`MAX_JOURNAL_RECORDS_PER_EXECUTION`] — so an execution's
    /// journal is bounded however many events it accumulates, and what it drops is
    /// always the furthest back.
    pub fn record(&mut self, entry: JournalEntryRecord) {
        self.records.insert(entry.record_id.clone(), entry);
        while self.records.len() > MAX_JOURNAL_RECORDS_PER_EXECUTION {
            let oldest = match self.records.keys().next() {
                Some(key) => key.clone(),
                None => break,
            };
            self.records.remove(&oldest);
        }
    }

    /// The records this journal serves for one request, in order: those of
    /// `record_type` (every type when it is empty, which is what "empty string
    /// returns all types" says), sorted by timestamp as `order` asks, resuming
    /// after the record `resume_after` names.
    ///
    /// Records are minted from a monotonic sequence, so their key order IS the
    /// order they were written in and therefore the order their timestamps are in:
    /// two records of one second still come out in the order they happened. The
    /// cursor is exclusive and read by comparison rather than by index, so a cursor
    /// whose record has since been dropped resumes at the next record still held,
    /// and a record written while a caller walks pages never shifts the page
    /// boundary behind it.
    ///
    /// Everything here is computed from what the journal holds: selecting a page
    /// writes nothing.
    pub fn selected(
        &self,
        record_type: &str,
        order: &str,
        resume_after: Option<&str>,
    ) -> Vec<&JournalEntryRecord> {
        // `ASC` is the only value that orders oldest first; `DESC` is the member's
        // `@default`, so a request that names no order — and one whose member the
        // codec left empty — is served newest first.
        let ascending = order == ORDER_ASC;
        let bounds = match (resume_after, ascending) {
            (None, _) => (Bound::Unbounded, Bound::Unbounded),
            (Some(cursor), true) => (Bound::Excluded(cursor), Bound::Unbounded),
            (Some(cursor), false) => (Bound::Unbounded, Bound::Excluded(cursor)),
        };
        let mut selected: Vec<&JournalEntryRecord> = self
            .records
            .range::<str, _>(bounds)
            .map(|(_, entry)| entry)
            .filter(|entry| record_type.is_empty() || entry.record_type == record_type)
            .collect();
        if !ascending {
            selected.reverse();
        }
        selected
    }
}

/// The identity a journal record attributes the event it records to.
///
/// The `userId` names the principal the request was signed as, drawn from the one
/// place this service resolves a caller's identity ([`caller_identity`]), so two
/// events caused by one principal carry one `userId` and nothing of it depends on
/// when the request arrived.
pub fn journal_user_reference(parts: &::http::request::Parts) -> UserReference {
    UserReference {
        user_id: caller_identity(parts).uid,
        user_type: JOURNAL_USER_TYPE_IAM.to_string(),
    }
}

/// A journal record's `content` document over the members `members` names.
///
/// `JournalRecord$content` is a required `Document`, so a record whose event
/// carried no member at all is served an empty set of members rather than nothing.
pub fn journal_content<I: IntoIterator<Item = (&'static str, String)>>(
    members: I,
) -> ::aws_smithy_types::Document {
    ::aws_smithy_types::Document::Object(
        members
            .into_iter()
            .map(|(member, value)| (member.to_string(), value.into()))
            .collect(),
    )
}
