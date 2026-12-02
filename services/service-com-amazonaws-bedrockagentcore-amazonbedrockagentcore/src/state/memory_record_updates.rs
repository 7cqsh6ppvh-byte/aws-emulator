// SPDX-License-Identifier: CC0-1.0

//! The UPDATE side of the long-term memory record plane: how one stored record
//! ([`super::StoredMemoryRecord`]) takes the attributes one batch-update entry carries, and
//! what a batch reports for an entry it could not apply.
//!
//! An update addresses a record that already exists, so it never mints one: the record keeps
//! its `memoryRecordId`, the instant it was created and its place in the container's listing
//! order, and only the attributes the entry states are written over. An entry addressing a
//! record the container does not hold is not a refusal of the whole call — the batch reports
//! that entry under `failedRecords` and applies every other one — which is what the two
//! per-record outcome lists in the modelled output are for (source: smithy_query
//! query="operation" operation="BatchUpdateMemoryRecords").

use std::time::SystemTime;

use super::{
    record_expires_at, ComAmazonawsBedrockagentcoreAmazonbedrockagentcoreState,
    MEMORY_RECORD_STATUS_FAILED,
};
use crate::ops::types::{MemoryRecordOutput, MemoryRecordUpdateInput};

/// The `errorCode` a per-record outcome carries for an entry that addressed a record the
/// container does not hold.
///
/// `MemoryRecordOutput$errorCode` is an integer ("The error code returned when the memory
/// record operation fails", source: smithy_query query="doc" shape="MemoryRecordOutput"
/// member="errorCode"), and the condition it reports is the one a single-record read or
/// delete of the same record is refused with — `ResourceNotFoundException`, HTTP 404 — so
/// the per-record code is that status.
pub const MEMORY_RECORD_NOT_FOUND_ERROR_CODE: i32 = 404;

/// The `errorMessage` that same outcome carries: how AgentCore words a record a BATCH
/// could not address, which is its own short sentence rather than the one a single-record
/// read or delete is refused with ([`super::MEMORY_RECORD_NOT_FOUND_MESSAGE`]) — a
/// per-record outcome states the condition beside the id it names rather than as a whole
/// call's refusal. It carries no variable part, so neither the record id nor the memory id
/// the entry spelled appears in it.
pub const MEMORY_RECORD_NOT_FOUND_ERROR_MESSAGE: &str = "Memory record not found";

/// What one batch update does to the record expiry of every record it applies.
///
/// `BatchUpdateMemoryRecords$recordExpirySpecification` is a union the request may leave
/// out, and the three cases are what the member documents: "Set `recordExpiryDurationDays`
/// to configure or overwrite the number of days after which the records expire, or set
/// `action` to `REMOVE` to clear a previously configured expiry so that the records no
/// longer expire[.] When you do not provide this value, the service determines each
/// record's expiry from its current state" (source: smithy_query query="doc"
/// shape="BatchUpdateMemoryRecordsInput" member="recordExpirySpecification").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordExpiryUpdate {
    /// The request stated `recordExpiryDurationDays`, which "always takes precedence: it
    /// overwrites an existing expiry, or sets one on a record that previously had none".
    Configure(i32),
    /// The request stated the `REMOVE` action, which clears a previously configured expiry.
    Remove,
    /// The request stated no expiry at all: a record that already has one has it "reset and
    /// reapplie[d] ... based on the last applied `recordExpiryDurationDays`", and a record
    /// that has none "remains non-expiring".
    FromCurrentState,
}

/// The per-record outcome a batch reports for an entry whose `memoryRecordId` addresses a
/// record this memory container does not hold.
///
/// The outcome carries the id the ENTRY named, not one the service holds: that is how a
/// client tells which of the entries it listed was refused.
#[must_use]
pub fn memory_record_not_found_outcome(memory_record_id: &str) -> MemoryRecordOutput {
    MemoryRecordOutput {
        memory_record_id: memory_record_id.to_string(),
        status: MEMORY_RECORD_STATUS_FAILED.to_string(),
        // `requestIdentifier` is "the client-provided identifier that was used to track
        // this record operation", and an update entry carries no such member at all
        // (source: smithy_query query="shape" shape="MemoryRecordUpdateInput"), so an
        // update reports none for either outcome list.
        request_identifier: None,
        error_code: Some(MEMORY_RECORD_NOT_FOUND_ERROR_CODE),
        error_message: Some(MEMORY_RECORD_NOT_FOUND_ERROR_MESSAGE.to_string()),
    }
}

impl ComAmazonawsBedrockagentcoreAmazonbedrockagentcoreState {
    /// Apply one batch-update entry to the record it addresses in `memory_id`, answering
    /// with the per-record outcome the batch reports for it — or `None` when this container
    /// holds no such record, which the caller reports as a FAILED outcome
    /// ([`memory_record_not_found_outcome`]).
    ///
    /// Every attribute the entry STATES is written over the stored one, and an attribute it
    /// leaves out keeps the value the record already had: the entry is an update of an
    /// existing record rather than a replacement of it. `sourceNamespaces` is written
    /// nowhere — the model documents it as the value IAM condition key authorization reads
    /// rather than as stored content — and neither the record's id nor the instant it was
    /// created changes, so a reader addressing it afterwards still finds the same record.
    pub fn apply_memory_record_update(
        &mut self,
        memory_id: &str,
        update: &MemoryRecordUpdateInput,
        expiry: RecordExpiryUpdate,
        applied_at: SystemTime,
    ) -> Option<MemoryRecordOutput> {
        // Nothing is written for an entry this container cannot take, down to the write
        // sequence: the record is resolved first, and only then does the container's
        // eviction order move with the write. The RECORD's own sequence does not move,
        // because the listing order is read from when a record was created and nothing
        // here creates one.
        self.memory_record(memory_id, &update.memory_record_id)?;
        let seq = self.next_seq();
        let memory = self.memories.get_mut(memory_id)?;
        let record = memory.records.get_mut(&update.memory_record_id)?;
        memory.last_seq = memory.last_seq.max(seq);

        if let Some(content) = update.content.clone() {
            record.content = content;
        }
        if let Some(namespaces) = update.namespaces.clone() {
            record.namespaces = namespaces;
        }
        if let Some(memory_strategy_id) = update.memory_strategy_id.clone() {
            record.memory_strategy_id = memory_strategy_id;
        }
        if let Some(metadata) = update.metadata.clone() {
            record.metadata = Some(metadata);
        }
        // `timestamp` is `@required` on an update entry, so every applied entry states the
        // instant the remembered content occurred.
        record.timestamp = update.timestamp;

        let applied_at = ::aws_smithy_types::DateTime::from(applied_at);
        match expiry {
            RecordExpiryUpdate::Configure(days) => {
                record.expiry_duration_days = Some(days);
                record.expires_at = Some(record_expires_at(applied_at, days));
            }
            RecordExpiryUpdate::Remove => {
                record.expiry_duration_days = None;
                record.expires_at = None;
            }
            RecordExpiryUpdate::FromCurrentState => {
                if record.expires_at.is_some() {
                    if let Some(days) = record.expiry_duration_days {
                        record.expires_at = Some(record_expires_at(applied_at, days));
                    }
                }
            }
        }

        Some(MemoryRecordOutput {
            memory_record_id: record.memory_record_id.clone(),
            status: super::MEMORY_RECORD_STATUS_SUCCEEDED.to_string(),
            // See [`memory_record_not_found_outcome`]: an update entry carries no
            // `requestIdentifier` for an outcome to be tracked by.
            request_identifier: None,
            error_code: None,
            error_message: None,
        })
    }
}
