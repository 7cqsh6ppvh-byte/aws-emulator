// SPDX-License-Identifier: CC0-1.0

//! The CHANGE HISTORY of a hosted zone: the change batches submitted against it, the
//! individual record-set changes inside them, and the tier feature that decides whether a
//! caller may read them at all.
//!
//! `ChangeHistoryFeature$Status`: "Route 53 turns Change History on or off when the hosted
//! zone moves to or from a tier that includes it", and `HostedZoneTier`'s own documentation
//! names that tier: "`ADVANCED` is a tier that includes Change History". So the history is
//! readable exactly while the zone is in that tier, and `RetentionStartsAt` — "the earliest
//! date and time from which you can read the change history", returned "only when `Status`
//! is `ENABLED`" — is where the retained ledger begins: the instant the zone was created.
//! Every retained batch is therefore readable, the one `CreateHostedZone` submitted
//! included, which is what `ChangeBatchSummary$Operation` reports that operation for.
//!
//! The LEDGER is written by the operations that submit a change batch, whatever tier the
//! zone is in: a batch is a fact of what happened to the zone, and the tier decides what a
//! READ may report, never what is recorded. That is also why a read never writes here: it
//! filters the batches the zone already holds.

use crate::ops::types::{
    Change, ChangeBatch, ChangeBatchSummary, ChangeHistoryFeature, FeatureNotEnabled,
    ResourceRecordSet, ResourceRecordSetChange,
};
use crate::state::{count_as_i64, StoredZone, HOSTED_ZONE_TIER_ADVANCED};

/// The `ChangeHistoryFeature$Status` of a zone whose change history can be read
/// (`FeatureEnablement$ENABLED`).
pub const CHANGE_HISTORY_ENABLED: &str = "ENABLED";

/// The `ChangeHistoryFeature$Status` of a zone whose change history cannot be read
/// (`FeatureEnablement$DISABLED`).
pub const CHANGE_HISTORY_DISABLED: &str = "DISABLED";

/// The `ChangeHistoryOperation` of a batch `CreateHostedZone` submitted.
pub const OPERATION_CREATE_HOSTED_ZONE: &str = "CreateHostedZone";

/// The `ChangeHistoryOperation` of a batch `ChangeResourceRecordSets` submitted.
pub const OPERATION_CHANGE_RESOURCE_RECORD_SETS: &str = "ChangeResourceRecordSets";

/// The `ChangeHistorySortOrder` that reports the oldest batch first.
pub const SORT_ORDER_ASCENDING: &str = "ASCENDING";

/// The `ChangeHistorySortOrder` that reports the newest batch first.
pub const SORT_ORDER_DESCENDING: &str = "DESCENDING";

/// The most change batches one zone's history retains: see
/// [`super::change_ledger::MAX_RETAINED_CHANGE_BATCHES`], the module that holds the
/// retention and the eviction enforcing it.
pub use super::change_ledger::MAX_RETAINED_CHANGE_BATCHES;

/// One change inside a recorded batch: what it did, and the record set it did it to.
#[derive(Debug, Clone)]
pub struct RecordedChange {
    /// The `ChangeAction` the change carried.
    pub action: String,
    /// The record set the change wrote or deleted, "in the same form that
    /// `ListResourceRecordSets` returns" (`ResourceRecordSetChange$ResourceRecordSet`) —
    /// which is the form this store holds it in.
    pub record: ResourceRecordSet,
}

/// One change batch in a zone's history, as the operation that submitted it recorded it.
#[derive(Debug, Clone)]
pub struct StoredChangeBatch {
    /// The BARE change id of the batch, the same id `GetChange` resolves and the one
    /// `ChangeResourceRecordSets` reported in `ChangeInfo/Id`.
    pub change_id: String,
    /// The `ChangeHistoryOperation` that submitted it.
    pub operation: String,
    /// When it was submitted, in milliseconds since the Unix epoch.
    pub submitted_at_millis: i64,
    /// The ARN of the principal that submitted it, as the token service reports that
    /// principal; `None` when there was no principal to record.
    pub submitted_by: Option<String>,
    /// The `ChangeBatch` comment, when the submitter gave one.
    pub comment: Option<String>,
    /// The changes the batch carried, in the order it carried them. Empty for a batch an
    /// operation that changes no record set submitted — `CreateHostedZone`, for which
    /// "the value is 0" (`ChangeBatchSummary$ChangeCount`).
    pub changes: Vec<RecordedChange>,
}

impl StoredChangeBatch {
    /// The modelled `ChangeBatchSummary` for this batch.
    ///
    /// `RequestId` is absent: it is "the request ID of the call that submitted the change
    /// batch", the id CloudTrail records for that call, and this emulator answers a
    /// successful call with no such id — so there is no request id to report, and the
    /// member is "absent when there was no request" rather than filled with a value no
    /// caller can correlate with anything.
    pub fn to_summary(&self) -> ChangeBatchSummary {
        ChangeBatchSummary {
            change_id: self.change_id.clone(),
            operation: self.operation.clone(),
            submitted_at: ::aws_smithy_types::DateTime::from_millis(self.submitted_at_millis),
            submitted_by: self.submitted_by.clone(),
            request_id: None,
            comment: self.comment.clone(),
            change_count: count_as_i64(self.changes.len()),
        }
    }

    /// The modelled `ChangeBatch` this batch carried: its comment and its changes.
    pub fn to_change_batch(&self) -> ChangeBatch {
        ChangeBatch {
            comment: self.comment.clone(),
            changes: self
                .changes
                .iter()
                .map(|change| Change {
                    action: change.action.clone(),
                    resource_record_set: change.record.clone(),
                })
                .collect(),
        }
    }

    /// One of this batch's changes as `ListResourceRecordSetChanges` reports it: the change
    /// itself, and the batch's own identity beside it.
    ///
    /// One entry at a time, so a listing builds only the entries of the page it serves.
    pub fn to_record_set_change(&self, change: &RecordedChange) -> ResourceRecordSetChange {
        ResourceRecordSetChange {
            change_id: self.change_id.clone(),
            operation: self.operation.clone(),
            submitted_at: ::aws_smithy_types::DateTime::from_millis(self.submitted_at_millis),
            submitted_by: self.submitted_by.clone(),
            request_id: None,
            action: change.action.clone(),
            resource_record_set: change.record.clone(),
        }
    }

    /// This batch's changes as `ListResourceRecordSetChanges` reports them: one entry per
    /// change, each carrying the batch's own identity beside the change itself.
    ///
    /// Bounded by what ONE batch may carry, which `ChangeResourceRecordSets` clamps before
    /// it accepts a batch at all.
    pub fn to_record_set_changes(&self) -> Vec<ResourceRecordSetChange> {
        self.changes
            .iter()
            .map(|change| self.to_record_set_change(change))
            .collect()
    }
}

/// The batches of a zone's history a read walks: see [`super::change_ledger::readable`].
pub use super::change_ledger::readable;

/// Whether a zone's change history can be read: the zone is in a tier that includes it.
///
/// Read off the tier the zone HOLDS ([`StoredZone::hosted_zone_tier`]), so whatever moves
/// the zone between tiers moves what the history reads report by itself — and a zone that is
/// in no tier at all has no tier that includes the feature.
pub fn is_enabled(zone: &StoredZone) -> bool {
    zone.hosted_zone_tier() == Some(HOSTED_ZONE_TIER_ADVANCED)
}

/// The `ChangeHistoryFeature` a hosted-zone projection reports for this zone: whether the
/// feature is on, and for a zone it is on for, the instant from which the history can be
/// read.
pub fn feature(zone: &StoredZone) -> ChangeHistoryFeature {
    let enabled = is_enabled(zone);
    ChangeHistoryFeature {
        status: Some(
            if enabled {
                CHANGE_HISTORY_ENABLED
            } else {
                CHANGE_HISTORY_DISABLED
            }
            .to_string(),
        ),
        // "Route 53 returns this value only when Status is ENABLED."
        retention_starts_at: enabled
            .then(|| ::aws_smithy_types::DateTime::from_millis(zone.created_at_millis)),
    }
}

/// The modelled `FeatureNotEnabled` (HTTP 403) for a change-history read of a zone whose
/// tier does not include the feature.
///
/// The ONE place this service words that refusal, so the three change-history reads answer
/// it identically. The message "explains which feature isn't turned on"
/// (`FeatureNotEnabled$message`) and names the zone the request asked about, as the request
/// wrote it.
pub fn feature_not_enabled(requested_zone_id: &str) -> FeatureNotEnabled {
    FeatureNotEnabled {
        message: Some(format!(
            "Change History is not turned on for hosted zone {}: move the hosted zone to a \
             tier that includes it",
            crate::state::normalize_zone_id(requested_zone_id)
        )),
    }
}

/// The refusal text a `ChangeHistoryTimeBound` that is not an instant is answered with
/// (`InvalidInput`, HTTP 400).
///
/// The ONE place the two change-history listings word that refusal, so neither can drift
/// from the other: both read their bounds through [`time_bound_millis`], and this is the
/// sentence for the value it cannot read. `member` is the member the value arrived in, taken
/// from the request, and the value is quoted from it.
pub fn unreadable_time_bound_message(member: &str, value: &str) -> String {
    format!("Invalid request: {member} {value:?} is not an ISO 8601 date and time")
}

/// Whether a `SortOrder` asks for the newest batch first.
///
/// A request that names no order is served in [`SORT_ORDER_ASCENDING`], the submission order
/// the history is recorded in.
pub fn is_descending(sort_order: Option<&str>) -> bool {
    sort_order == Some(SORT_ORDER_DESCENDING)
}

/// The instant one `ChangeHistoryTimeBound` names, in milliseconds since the Unix epoch, or
/// `None` for text that is not a timestamp at all.
///
/// The bound is an ISO 8601 instant — the member's modelled `@pattern` admits a UTC `Z` as
/// well as a numeric offset — so it is read through the maintained date-time reader rather
/// than by looking at the text here, in both spellings.
pub fn time_bound_millis(value: &str) -> Option<i64> {
    const FORMATS: [::aws_smithy_types::date_time::Format; 2] = [
        ::aws_smithy_types::date_time::Format::DateTimeWithOffset,
        ::aws_smithy_types::date_time::Format::DateTime,
    ];
    FORMATS.iter().find_map(|format| {
        ::aws_smithy_types::DateTime::from_str(value, *format)
            .ok()
            .and_then(|at| at.to_millis().ok())
    })
}

/// Whether a batch submitted at `submitted_at_millis` lies inside the half-open window a
/// request asked for.
///
/// `SubmittedAfter` and `SubmittedBefore` bound the window the read reports; a request that
/// names neither reports the whole readable history.
pub fn within_window(submitted_at_millis: i64, after: Option<i64>, before: Option<i64>) -> bool {
    after.is_none_or(|from| submitted_at_millis >= from)
        && before.is_none_or(|until| submitted_at_millis <= until)
}
