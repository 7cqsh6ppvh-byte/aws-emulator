// SPDX-License-Identifier: CC0-1.0

//! What evaluating a reported device position against a collection's geofences
//! DECIDES: which of the collection's geofences enclose the position, which
//! crossings that is against the membership the collection last observed for the
//! same device, and the membership the observation leaves behind.
//!
//! Kept beside [`super`] rather than in one operation's file because the membership
//! is state of the geofence COLLECTION — "the last geofence that a device was
//! observed within is tracked for 30 days after the most recent device position
//! update" (the `BatchEvaluateGeofences` doc) — so a collection that is deleted takes
//! the memberships observed under it with it, and every evaluation of a position
//! against a stored geofence asks the same containment question
//! ([`super::geofence_reach`], which measures a device against the geometry a
//! geofence write persisted).
//!
//! A crossing is the only thing an evaluation reports: a device that was already
//! inside a geofence and still is, and one that was outside and still is, are not
//! events — which is what makes an evaluation of the same position twice announce
//! the crossing once.

use std::collections::{BTreeMap, BTreeSet};

use super::{geofence_reach, EpochMillis, GeofenceCollection, StoredPosition};

/// The `EventType` of a crossing INTO a geofence, as the geofence event states it.
///
/// Source: the Amazon EventBridge reference for Amazon Location geofence events,
/// which words the `detail.EventType` of an entry as `ENTER` — the same spelling the
/// model's `ForecastedGeofenceEventType` uses for a forecast of the same crossing
/// ([`super::FORECASTED_EVENT_ENTER`]).
pub const GEOFENCE_EVENT_ENTER: &str = "ENTER";

/// The `EventType` of a crossing OUT of a geofence, worded from the same reference as
/// [`GEOFENCE_EVENT_ENTER`].
pub const GEOFENCE_EVENT_EXIT: &str = "EXIT";

/// How long a device's last observed geofence membership is kept.
///
/// Source: the `BatchEvaluateGeofences` doc — "The last geofence that a device was
/// observed within is tracked for 30 days after the most recent device position
/// update." A membership older than that is forgotten, so the next position reported
/// for the device is the first observation of it again: a device inside a geofence
/// enters it rather than staying in it.
pub const DEVICE_GEOFENCE_RETENTION_MILLIS: EpochMillis = 30 * 24 * 60 * 60 * 1_000;

/// Emulator memory bound, NOT an AWS quota: devices one collection keeps an observed
/// membership for, the least recently observed evicted first. The real service bounds
/// this with the retention window above; this cap exists so repeated evaluations
/// naming fresh device ids cannot grow the in-memory store without limit, and is
/// chosen large enough that a client never meets it in a normal session. It is
/// applied by [`GeofenceCollection::evaluate_device_position`], which is the only
/// writer of this map.
pub const MAX_EVALUATED_DEVICES_PER_COLLECTION: usize = 1_000;

/// What a collection last observed about ONE device.
#[derive(Debug, Clone, Default)]
pub struct DeviceGeofenceState {
    /// The `GeofenceId`s of the geofences that enclosed the device at that
    /// observation.
    pub inside: BTreeSet<String>,
    /// When the observation was made, which is what
    /// [`DEVICE_GEOFENCE_RETENTION_MILLIS`] is measured from.
    pub observed_at: EpochMillis,
}

/// One device position an evaluation is asked about: the members of the
/// `DevicePositionUpdate` that reported it, with the position already read against
/// the WGS 84 domain.
#[derive(Debug, Clone)]
pub struct DeviceObservation {
    /// `DevicePositionUpdate$DeviceId` — "The DeviceID is used as a string to
    /// represent the device", so nothing resolves it to a tracker.
    pub device_id: String,
    /// `DevicePositionUpdate$SampleTime`: when the device's position was determined,
    /// which the event reports rather than when the evaluation ran.
    pub sample_time: EpochMillis,
    /// WGS 84 `[longitude, latitude]`.
    pub position: [f64; 2],
    /// `PositionalAccuracy$Horizontal` in metres, when the update carried one.
    /// Evaluation itself ignores it: "Geofence evaluation uses the given device
    /// position. It does not account for the optional Accuracy of a
    /// DevicePositionUpdate."
    pub accuracy: Option<f64>,
    /// `DevicePositionUpdate$PositionProperties` — "added to any geofence event the
    /// update may trigger".
    pub position_properties: BTreeMap<String, String>,
}

impl StoredPosition {
    /// This stored sample as the observation an evaluation is asked about.
    ///
    /// A position a tracker stored is evaluated against the geofence collections that
    /// tracker consumes, so the facts the evaluation measures are the ones the sample
    /// holds: the device, the instant its position was determined, the position
    /// itself, the accuracy evaluation ignores and the properties the event it may
    /// trigger carries. Here rather than in the operation's file because the
    /// conversion is between two of this module's own records, and both writers of a
    /// position — the tracker write and the direct evaluation — must evaluate the same
    /// facts.
    pub fn observation(&self) -> DeviceObservation {
        DeviceObservation {
            device_id: self.device_id.clone(),
            sample_time: self.sample_time,
            position: self.position,
            accuracy: self.accuracy,
            position_properties: self.position_properties.clone(),
        }
    }
}

/// One crossing an evaluation found: which geofence was crossed, which way, and the
/// properties that geofence carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeofenceCrossing {
    /// [`GEOFENCE_EVENT_ENTER`] or [`GEOFENCE_EVENT_EXIT`].
    pub event_type: &'static str,
    /// The `GeofenceId` of the geofence that was crossed.
    pub geofence_id: String,
    /// The crossed geofence's own `GeofenceProperties`, which the event carries.
    pub geofence_properties: BTreeMap<String, String>,
}

impl GeofenceCollection {
    /// Evaluate `observation` against every geofence of this collection and answer
    /// the crossings it is, recording the membership the observation leaves behind.
    ///
    /// A geofence encloses the device or it does not ([`super::geofence_reach`]); the
    /// crossing is the DIFFERENCE from the membership last observed for the same
    /// device, so a device that stays inside or stays outside contributes nothing. A
    /// membership older than [`DEVICE_GEOFENCE_RETENTION_MILLIS`] is not a previous
    /// observation at all.
    ///
    /// The crossings are reported in the collection's own `GeofenceId` order, because
    /// that is the order its geofences are keyed in.
    pub fn evaluate_device_position(
        &mut self,
        observation: &DeviceObservation,
        evaluated_at: EpochMillis,
    ) -> Vec<GeofenceCrossing> {
        // A membership whose observation has aged out of the retention window is
        // gone: the device is seen for the first time again, so no geofence it was
        // inside of can be exited by this observation.
        let previous = self
            .device_geofences
            .get(&observation.device_id)
            .filter(|state| {
                evaluated_at.saturating_sub(state.observed_at) <= DEVICE_GEOFENCE_RETENTION_MILLIS
            })
            .map(|state| state.inside.clone())
            .unwrap_or_default();

        let mut inside = BTreeSet::new();
        let mut crossings = Vec::new();
        for (geofence_id, geofence) in &self.geofences {
            let was_inside = previous.contains(geofence_id);
            let Some(reach) = geofence_reach(observation.position, &geofence.geometry) else {
                // A geofence whose stored geometry names no coordinates this service
                // can measure against — a Geobuf encoding, which is stored and
                // reported back byte for byte and decoded nowhere — cannot be
                // evaluated, so it contributes no crossing and the membership it had
                // is carried forward rather than read as an exit. Logged with the id
                // rendered through `Debug` so a value carrying control characters
                // cannot forge a line of the emulator's log.
                ::tracing::warn!(
                    collection = ?self.name,
                    geofence_id = ?geofence_id,
                    "skipping a geofence whose stored geometry names no boundary to evaluate a device against"
                );
                if was_inside {
                    inside.insert(geofence_id.clone());
                }
                continue;
            };
            if reach.inside {
                inside.insert(geofence_id.clone());
            }
            let event_type = match (was_inside, reach.inside) {
                (false, true) => GEOFENCE_EVENT_ENTER,
                (true, false) => GEOFENCE_EVENT_EXIT,
                // Inside and still inside, or outside and still outside: no
                // crossing, so no event.
                _ => continue,
            };
            crossings.push(GeofenceCrossing {
                event_type,
                geofence_id: geofence_id.clone(),
                geofence_properties: geofence.properties.clone(),
            });
        }

        self.record_device_geofences(
            &observation.device_id,
            DeviceGeofenceState {
                inside,
                observed_at: evaluated_at,
            },
        );
        crossings
    }

    /// Record `state` as what this collection last observed about `device_id`,
    /// dropping the memberships the retention window has aged out and applying
    /// [`MAX_EVALUATED_DEVICES_PER_COLLECTION`].
    ///
    /// Forgetting an aged-out membership is work the CLOCK already owed at
    /// `state.observed_at`, whether or not anything evaluated a position then; the
    /// eviction past the bound is this emulator's own.
    fn record_device_geofences(&mut self, device_id: &str, state: DeviceGeofenceState) {
        self.device_geofences.retain(|_, held| {
            state.observed_at.saturating_sub(held.observed_at) <= DEVICE_GEOFENCE_RETENTION_MILLIS
        });
        if self.device_geofences.len() >= MAX_EVALUATED_DEVICES_PER_COLLECTION
            && !self.device_geofences.contains_key(device_id)
        {
            self.evict_least_recently_observed_device();
        }
        self.device_geofences.insert(device_id.to_string(), state);
    }

    /// Drop the device whose observation is the oldest, to make room under
    /// [`MAX_EVALUATED_DEVICES_PER_COLLECTION`].
    fn evict_least_recently_observed_device(&mut self) {
        let stale = self
            .device_geofences
            .iter()
            .min_by_key(|(_, state)| state.observed_at)
            .map(|(device_id, _)| device_id.clone());
        if let Some(device_id) = stale {
            // Logged because this discards an observed membership on an otherwise
            // successful evaluation, with the id rendered through `Debug` for the
            // reason the skip above gives.
            ::tracing::warn!(
                collection = ?self.name,
                device_id = ?device_id,
                max_evaluated_devices_per_collection = MAX_EVALUATED_DEVICES_PER_COLLECTION,
                "evicting the least recently observed device membership to stay within the emulator's per-collection bound"
            );
            self.device_geofences.remove(&device_id);
        }
    }
}
