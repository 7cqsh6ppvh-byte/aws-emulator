// SPDX-License-Identifier: CC0-1.0

//! Where the capability elements this front door publishes on a catalogue record come from —
//! and why not from here.
//!
//! A record of this door's engine-version and orderable-option catalogues carries capability
//! elements no view's model declares a member for, so no handler of this crate can write one:
//! a generated shape is validated against its model shape member for member. They are written
//! at the one seam a response of this door is rendered through, in the crate the three views
//! of this door share — `service_common::rds_front_door_catalog_elements`, whose module
//! documentation states the rule and the published scope of every element — and this service
//! serves every operation behind it from its audited routing table (see
//! [`super::management_events`]). The wrapper is re-exported here so the service module names
//! that seam once.
//!
//! One element that seam publishes is not on the record it is written beside:
//! `FullSnapshotSizeInBytes` reports the full size of the data a DB CLUSTER SNAPSHOT holds,
//! which this service measured when the copy was taken and keeps on its own snapshot record
//! ([`crate::state::ComAmazonawsRdsAmazonrdsv19State::cluster_snapshot_data_bytes`]). So this
//! module also holds the one READER that seam asks for it through ([`DoorRecords`]): the
//! serialize seam sees the response alone, and this is how it reaches the store the response
//! was built from.

use std::sync::Arc;

use ::service_common::rds_front_door_catalog_elements::DoorRecordState;

pub use ::service_common::rds_front_door_catalog_elements::CatalogElementsOperation;

/// This service's answers to the questions the shared serialize seam cannot read off a record
/// it is writing ([`DoorRecordState`]).
///
/// Holds the SHARED engine, exactly as an operation does, and reads this service's store
/// through it ([`crate::state::service_state`]): the seam is handed one of these beside each
/// operation it wraps, so an element it publishes from state is read from the same store the
/// handler answered from.
pub struct DoorRecords<Eng> {
    /// The shared engine, as every operation of this service holds it.
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> DoorRecords<Eng> {
    /// One reader over the shared engine.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: Send + Sync + 'static> DoorRecordState for DoorRecords<Eng> {
    fn snapshot_full_size_in_bytes(&self, snapshot_arn: &str) -> Option<i64> {
        // The size this service measured when the snapshot was taken, read back from the
        // snapshot's own record. A store this engine does not hold answers nothing, which
        // leaves the element absent rather than reporting a size nothing measured.
        crate::state::service_state(&*self.engine)?
            .lock()
            .cluster_snapshot_data_bytes(snapshot_arn)
    }
}
