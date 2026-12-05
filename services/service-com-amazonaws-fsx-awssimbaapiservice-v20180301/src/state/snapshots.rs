// SPDX-License-Identifier: CC0-1.0

//! The snapshot slice of this service's state: the records `CreateSnapshot` writes of a
//! stored volume, and what `DescribeSnapshots` reads.
//!
//! A snapshot is a resource of its own — "the system-generated, unique ID of the snapshot"
//! (`Snapshot$SnapshotId`) — so it is minted and stored here rather than folded into the
//! volume's record, and it belongs to the volume it was taken of: a snapshot of a volume
//! that is gone would be a point in time of nothing, so the records go when the volume
//! does, which is also what keeps this store bounded by the live volumes.
//!
//! The lifecycle follows the same clock-owed pattern as every other slice here: AWS
//! documents that `CreateSnapshot` "creates a new OpenZFS snapshot with an assigned ID, and
//! an initial lifecycle state of CREATING" and "returns while the snapshot's lifecycle state
//! is still CREATING", so a new record starts in `CREATING` with its transition to
//! `AVAILABLE` stored as due and materialised by whichever later call observes it.

use std::collections::BTreeMap;
use std::time::{Instant, SystemTime};

use crate::ops::types::Snapshot;

use super::{
    epoch_date_time, tag_list, within_error_message_length,
    ComAmazonawsFsxAwssimbaapiserviceV20180301State, DescribedRecord, PendingTransition,
    TransitionTarget, FILTER_VOLUME_ID, ONTAP_FILTER_FILE_SYSTEM_ID,
};

/// `SnapshotLifecycle` members this slice uses, from the modelled enum
/// (`smithy_query(query="shape", shape="SnapshotLifecycle")`: PENDING | CREATING | DELETING |
/// AVAILABLE | FAILED). A snapshot a client asks for starts `CREATING` ("Amazon FSx is
/// creating the snapshot") and becomes `AVAILABLE` ("the snapshot is fully available"); the
/// other members describe work this slice never starts.
pub const SNAPSHOT_LIFECYCLE_CREATING: &str = "CREATING";
/// See [`SNAPSHOT_LIFECYCLE_CREATING`].
pub const SNAPSHOT_LIFECYCLE_AVAILABLE: &str = "AVAILABLE";
/// See [`SNAPSHOT_LIFECYCLE_CREATING`]. "`DELETING` - Amazon FSx is deleting the snapshot."
pub const SNAPSHOT_LIFECYCLE_DELETING: &str = "DELETING";

/// The `SnapshotType` of a snapshot of an OpenZFS volume, from the modelled enum
/// (`smithy_query(query="shape", shape="SnapshotType")`: ONTAP | OPENZFS).
pub const SNAPSHOT_TYPE_OPENZFS: &str = "OPENZFS";
/// See [`SNAPSHOT_TYPE_OPENZFS`]: the type of a snapshot of an ONTAP volume.
pub const SNAPSHOT_TYPE_ONTAP: &str = "ONTAP";

/// The resource type a snapshot's `ResourceARN` names, as the leading `<type>` of an FSx
/// ARN (one of [`super::FSX_RESOURCE_TYPES`]).
pub const SNAPSHOT_RESOURCE_TYPE: &str = "snapshot";

/// The modelled `SnapshotFilterName`s `DescribeSnapshots` selects snapshots by
/// (`smithy_query(query="shape", shape="SnapshotFilterName")`: file-system-id | volume-id),
/// which its `Filters` member documents as "you can filter by the `file-system-id` or by
/// `volume-id`".
pub const SNAPSHOT_FILTER_NAMES: &[&str] = &[ONTAP_FILTER_FILE_SYSTEM_ID, FILTER_VOLUME_ID];

/// The largest page `DescribeSnapshots` returns, from the modelled `Snapshots` list's own
/// `length max 50` (`smithy_query(query="operation", operation="DescribeSnapshots")`).
pub const MAX_SNAPSHOTS_PER_PAGE: usize = 50;

/// The most snapshots this store holds for ONE volume.
///
/// CHOSEN, not published by AWS in the model: the modelled `ServiceLimit` enum
/// (`smithy_query(query="shape", shape="ServiceLimit")`) names no snapshot limit at all, so
/// the store — which a caller grows one entry per `CreateSnapshot` — is bounded at the most
/// ONE page of `DescribeSnapshots` can report ([`MAX_SNAPSHOTS_PER_PAGE`], which is also the
/// most `SnapshotIds` can name in one request).
///
/// A create past it is refused with `BadRequest` ("a generic error indicating a failure with
/// a client request") rather than with the modelled `ServiceLimitExceeded`: that error's
/// `Limit` member is REQUIRED and the enum above has no value naming snapshots, so there is
/// no limit value to report.
pub const MAX_SNAPSHOTS_PER_VOLUME: usize = MAX_SNAPSHOTS_PER_PAGE;

/// The most snapshots this store holds AT ALL, across every volume.
///
/// [`MAX_SNAPSHOTS_PER_VOLUME`] alone does not bound the store: a caller can hold many
/// volumes at once, so this is the number of point-in-time records this process is willing
/// to hold for one account — the same bound the sibling slice of point-in-time copies
/// carries ([`super::MAX_BACKUPS`]) — and a create past it is refused with the same
/// `BadRequest`; deleting snapshots, or the volumes they are of, makes room again.
pub const MAX_SNAPSHOTS: usize = super::MAX_BACKUPS;

/// One stored snapshot. Mirrors the modelled `Snapshot` shape so
/// [`SnapshotRecord::to_snapshot`] is a projection and never a second source of truth.
#[derive(Debug, Clone)]
pub struct SnapshotRecord {
    pub snapshot_id: String,
    pub name: String,
    /// The volume this snapshot is of; the record is removed with it.
    pub volume_id: String,
    /// The file system that volume belongs to, which is what the `file-system-id` filter of
    /// `DescribeSnapshots` selects on. Read off the volume at this call rather than stored
    /// twice: the volume cannot move between file systems.
    pub file_system_id: String,
    pub lifecycle: String,
    /// The modelled `Snapshot$SnapshotType`, which is the type of the volume it is of.
    pub snapshot_type: String,
    pub creation_time: SystemTime,
    pub resource_arn: String,
    pub tags: BTreeMap<String, String>,
    pub pending: Option<PendingTransition>,
}

impl SnapshotRecord {
    /// This record as the modelled `Snapshot` shape. Every member comes from the stored
    /// record, so a response can never disagree with what a later read sees.
    pub fn to_snapshot(&self) -> Snapshot {
        Snapshot {
            resource_arn: Some(self.resource_arn.clone()),
            snapshot_id: Some(self.snapshot_id.clone()),
            name: Some(self.name.clone()),
            volume_id: Some(self.volume_id.clone()),
            creation_time: Some(epoch_date_time(self.creation_time)),
            lifecycle: Some(self.lifecycle.clone()),
            snapshot_type: Some(self.snapshot_type.clone()),
            // Nothing failed: a snapshot this slice stores either owes the clock its
            // transition or has completed it, so there is no reason to explain.
            lifecycle_transition_reason: None,
            tags: tag_list(&self.tags),
            // "A list of administrative actions ... that are in process or waiting to be
            // processed": the operations that start one against a snapshot
            // (`CopySnapshotAndUpdateVolume`, `RestoreVolumeFromSnapshot`) are still 501, so
            // no action is running on it.
            administrative_actions: None,
            // The ONTAP configuration of a snapshot belongs to a snapshot of an ONTAP
            // volume; this store holds only OpenZFS volumes
            // (`CreateStorageVirtualMachine` is still 501), so there is none to report.
            ontap_configuration: None,
        }
    }
}

impl DescribedRecord for SnapshotRecord {
    fn filtered_value(&self, filter_name: &str) -> Option<&str> {
        match filter_name {
            ONTAP_FILTER_FILE_SYSTEM_ID => Some(self.file_system_id.as_str()),
            FILTER_VOLUME_ID => Some(self.volume_id.as_str()),
            _ => None,
        }
    }
}

/// [`ComAmazonawsFsxAwssimbaapiserviceV20180301State::insert_snapshot`] refused the record,
/// and which bound it refused against. See [`MAX_SNAPSHOTS_PER_VOLUME`] for which error the
/// caller answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotCountLimitReached {
    /// The volume already holds [`MAX_SNAPSHOTS_PER_VOLUME`].
    PerVolume,
    /// The store already holds [`MAX_SNAPSHOTS`].
    Store,
}

impl ComAmazonawsFsxAwssimbaapiserviceV20180301State {
    /// Apply every snapshot lifecycle transition the clock has already made due. Called from
    /// [`ComAmazonawsFsxAwssimbaapiserviceV20180301State::settle_due_transitions`], which
    /// every handler runs.
    pub(super) fn settle_due_snapshot_transitions(&mut self, now: Instant) {
        let mut removed: Vec<String> = Vec::new();
        for (id, record) in &mut self.snapshots {
            let Some(pending) = record.pending else {
                continue;
            };
            if pending.due > now {
                continue;
            }
            match pending.target {
                TransitionTarget::Available => {
                    record.lifecycle = SNAPSHOT_LIFECYCLE_AVAILABLE.to_string();
                    record.pending = None;
                }
                TransitionTarget::Removed => removed.push(id.clone()),
            }
        }
        for id in removed {
            self.snapshots.remove(&id);
        }
    }

    /// Store a newly created snapshot, refusing once its volume holds
    /// [`MAX_SNAPSHOTS_PER_VOLUME`] or the store holds [`MAX_SNAPSHOTS`].
    ///
    /// The ONE write path for a new record, so neither bound can be bypassed by a later
    /// operation that also mints snapshots (`CopySnapshotAndUpdateVolume`, say). Replacing a
    /// record that is already stored is not growth, so it is always allowed.
    pub fn insert_snapshot(
        &mut self,
        record: SnapshotRecord,
    ) -> Result<(), SnapshotCountLimitReached> {
        if self.snapshots.contains_key(&record.snapshot_id) {
            self.snapshots.insert(record.snapshot_id.clone(), record);
            return Ok(());
        }
        if self.snapshots.len() >= MAX_SNAPSHOTS {
            return Err(SnapshotCountLimitReached::Store);
        }
        if self.snapshot_count_of_volume(&record.volume_id) >= MAX_SNAPSHOTS_PER_VOLUME {
            return Err(SnapshotCountLimitReached::PerVolume);
        }
        self.snapshots.insert(record.snapshot_id.clone(), record);
        Ok(())
    }

    /// How many stored snapshots are of `volume_id`.
    pub fn snapshot_count_of_volume(&self, volume_id: &str) -> usize {
        self.snapshots
            .values()
            .filter(|record| record.volume_id == volume_id)
            .count()
    }

    /// Move one stored snapshot into `DELETING` and let the clock remove it, answering the
    /// record as it now stands.
    ///
    /// `None` when the store holds no such snapshot, which the caller answers with the
    /// modelled `SnapshotNotFound`. A snapshot that is ALREADY deleting is answered as it
    /// stands rather than moved again, so a retried delete answers as the first one did.
    pub fn begin_snapshot_deletion(&mut self, snapshot_id: &str) -> Option<&SnapshotRecord> {
        let record = self.snapshots.get_mut(snapshot_id)?;
        if record.lifecycle != SNAPSHOT_LIFECYCLE_DELETING {
            record.lifecycle = SNAPSHOT_LIFECYCLE_DELETING.to_string();
            record.pending = Some(PendingTransition::due_now_plus_span(
                TransitionTarget::Removed,
            ));
        }
        Some(record)
    }

    /// Remove every snapshot of `volume_id`.
    ///
    /// A snapshot is a point in time OF a volume, so the records go when the volume does —
    /// which is also what keeps this store bounded by the live volumes.
    pub fn remove_snapshots_of_volume(&mut self, volume_id: &str) {
        self.snapshots
            .retain(|_, record| record.volume_id != volume_id);
    }

    /// Mint the next `SnapshotId`.
    ///
    /// Shaped to the modelled `SnapshotId` pattern `^((fs)?volsnap-[0-9a-f]{8,})$` with
    /// `length 11..28`: `fsvolsnap-` plus 17 lowercase hex digits, the form AWS documents as
    /// "the system-generated, unique ID of the snapshot".
    pub fn mint_snapshot_id(&mut self) -> String {
        self.next_snapshot_id_counter += 1;
        format!("fsvolsnap-{:017x}", self.next_snapshot_id_counter)
    }
}

/// The `SnapshotNotFound$Message` for a snapshot this store holds nothing for, as asked
/// about by the operation named in `action`.
///
/// FSx words this error class the way it words the other snapshot refusals beside it
/// ([`snapshot_volume_not_found_message`]): one FIXED sentence saying what could not be done
/// and that the snapshot is not found, with NO variable part at all. The lookup is reported
/// against the supplied parameters as a whole — `DescribeSnapshots` is asked about a LIST of
/// ids — so the requested identifier is never echoed into it, unlike the resource-naming
/// templates of the file-system and ONTAP families ([`super::ontap_not_found_message`]).
/// Clamped to the modelled `ErrorMessage` `length 1..256`.
pub fn snapshot_not_found_message(action: SnapshotLookup) -> String {
    within_error_message_length(format!(
        "Unable to {} snapshot because the snapshot is not found",
        action.verb()
    ))
}

/// Which operation looked a snapshot up and found nothing: its verb is the only part of
/// [`snapshot_not_found_message`] that differs between them, so a caller names the operation
/// rather than writing the sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotLookup {
    /// The read, `DescribeSnapshots`.
    Describe,
    /// The delete, `DeleteSnapshot`.
    Delete,
}

impl SnapshotLookup {
    /// The action as AWS writes it in the sentence.
    fn verb(self) -> &'static str {
        match self {
            Self::Describe => "describe",
            Self::Delete => "delete",
        }
    }
}

/// The `BadRequest$Message` `CreateSnapshot` answers when the `VolumeId` it was given names
/// no volume this account holds.
///
/// The sentence AWS words that refusal with, which names no identifier: the request already
/// carries the one id it asked about, so the refusal states the rule it broke and nothing of
/// what the store does or does not hold. Clamped to the modelled `ErrorMessage`
/// `length 1..256`.
pub fn snapshot_volume_not_found_message() -> String {
    within_error_message_length(
        "Unable to create a snapshot because the volume was not found".to_string(),
    )
}

/// The `BadRequest$Message` for a create that would hold more snapshots than
/// [`MAX_SNAPSHOTS_PER_VOLUME`] of one volume, or more than [`MAX_SNAPSHOTS`] in all,
/// worded once beside the bounds themselves.
pub fn snapshot_count_limit_message(limit: SnapshotCountLimitReached) -> String {
    match limit {
        SnapshotCountLimitReached::PerVolume => within_error_message_length(format!(
            "This volume already has the maximum of {MAX_SNAPSHOTS_PER_VOLUME} snapshots."
        )),
        SnapshotCountLimitReached::Store => within_error_message_length(format!(
            "This account already has the maximum of {MAX_SNAPSHOTS} snapshots in this Region."
        )),
    }
}

/// The `BadRequest$Message` for a `DescribeSnapshots` `Filter` whose name this listing does
/// not select by, from the shared wording in
/// [`super::unsupported_filter_name_message_for`] with this listing's own accepted names.
pub fn unsupported_snapshot_filter_name_message(filter_name: &str) -> String {
    super::unsupported_filter_name_message_for(
        "DescribeSnapshots",
        SNAPSHOT_FILTER_NAMES,
        filter_name,
    )
}

/// The pagination scope of one `DescribeSnapshots` listing, from the shared
/// [`super::filtered_page_scope`] under this listing's own name.
pub fn snapshots_page_scope(selected: &[String], filters: &[(String, Vec<String>)]) -> String {
    super::filtered_page_scope("snapshots", selected, filters)
}

/// The ARN of a stored snapshot.
///
/// A snapshot is named within the volume it is of, which is what the IAM resource of a
/// snapshot action is written as: `snapshot/<volume id>/<snapshot id>` under this service's
/// own ARN prefix ([`super::fsx_arn`]).
pub fn snapshot_arn(region: &str, volume_id: &str, snapshot_id: &str) -> String {
    super::fsx_arn(
        region,
        SNAPSHOT_RESOURCE_TYPE,
        &format!("{volume_id}/{snapshot_id}"),
    )
}
