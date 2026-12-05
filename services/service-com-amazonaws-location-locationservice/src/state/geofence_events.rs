// SPDX-License-Identifier: CC0-1.0

//! The event a geofence crossing announces.
//!
//! Amazon Location evaluates a reported position against a collection's geofences and
//! "publishes one of the following events to Amazon EventBridge: ENTER … EXIT …" (the
//! `BatchEvaluateGeofences` doc), so a crossing is not reported in the operation's own
//! answer at all — "this operation always returns an empty response because geofences
//! are asynchronously evaluated" — and a rule on that bus is what a client learns the
//! crossing through. The event names in `resources` the geofence COLLECTION the crossing
//! was evaluated in and, when the position was reported to a TRACKER, that tracker as
//! well — both resources take part in the crossing, and either is what a rule filtering
//! on `resources` names it by. In `detail` it carries which crossing it is, the geofence
//! and device it is about, and the position that was evaluated; the bus it goes to and
//! the `source` it carries are the ones every event of this service shares
//! ([`super::location_events`]).
//!
//! A crossing is announced whether or not the tracker that reported the position has
//! `EventBridgeEnabled`: "You do not need enable this feature to get `ENTER` and `EXIT`
//! events for geofences with this tracker. Those events are always sent to EventBridge"
//! (`CreateTrackerRequest$EventBridgeEnabled`).
//!
//! Every member of the event is read off the evaluation that produced it — the stored
//! geofence's own id and properties ([`super::geofence_evaluation`] decided the
//! crossing against the stored geometry) and the position the request reported for the
//! device — so an event cannot announce a geofence the collection does not hold.

use super::geofence_evaluation::{DeviceObservation, GeofenceCrossing};
use super::location_events::{instant_text, properties, BusEvent};
use super::EpochMillis;

use ::serde_json::json;

/// The `detail-type` of the event a geofence crossing announces.
///
/// Source: the Amazon EventBridge reference for Amazon Location events, which words
/// the detail type of a crossing as `Location Geofence Event`.
pub const GEOFENCE_EVENT_DETAIL_TYPE: &str = "Location Geofence Event";

/// One geofence crossing, as the event announces it.
#[derive(Debug, Clone)]
pub struct GeofenceEvent {
    /// The ARN of the geofence collection the crossing was evaluated in: what the
    /// event names in `resources`, and the ARN whose Region the event is published
    /// in.
    collection_arn: String,
    /// The crossing itself.
    crossing: GeofenceCrossing,
    /// The device position that was evaluated.
    observation: DeviceObservation,
    /// When the crossing was determined, which is the instant the event states.
    at: EpochMillis,
    /// The ARN of the tracker the position was reported to, when it was reported to
    /// one: a crossing a tracker's own position update produced is about that tracker
    /// too, so the event names it beside the collection. A crossing asked for directly
    /// (`BatchEvaluateGeofences`, where "you do not need to have a Tracker associated
    /// with the DeviceID") has no tracker to name.
    tracker_arn: Option<String>,
}

impl GeofenceEvent {
    /// The event `crossing` announces, for the device position `observation`
    /// reported, evaluated in the collection `collection_arn` names at `at`.
    pub fn of(
        collection_arn: &str,
        crossing: GeofenceCrossing,
        observation: &DeviceObservation,
        at: EpochMillis,
    ) -> Self {
        Self {
            collection_arn: collection_arn.to_string(),
            crossing,
            observation: observation.clone(),
            at,
            tracker_arn: None,
        }
    }

    /// The same event, naming the tracker the position was reported to.
    pub fn reported_by(mut self, tracker_arn: &str) -> Self {
        self.tracker_arn = Some(tracker_arn.to_string());
        self
    }

    /// This crossing as the bus carries it.
    ///
    /// `SampleTime` is the instant the DEVICE's position was determined, rendered the
    /// way every timestamp this service reports is. `Accuracy`, `GeofenceProperties`
    /// and `PositionProperties` are stated only when there is something to state: the
    /// update carried an accuracy or properties, or the crossed geofence carries
    /// properties.
    pub fn bus_event(&self) -> BusEvent {
        let mut detail = json!({
            "EventType": self.crossing.event_type,
            "GeofenceId": self.crossing.geofence_id,
            "DeviceId": self.observation.device_id,
            "SampleTime": instant_text(self.observation.sample_time),
            "Position": self.observation.position,
        });
        if let Some(horizontal) = self.observation.accuracy {
            detail["Accuracy"] = json!({ "Horizontal": horizontal });
        }
        if !self.crossing.geofence_properties.is_empty() {
            detail["GeofenceProperties"] = properties(&self.crossing.geofence_properties);
        }
        if !self.observation.position_properties.is_empty() {
            detail["PositionProperties"] = properties(&self.observation.position_properties);
        }
        let mut resources = vec![self.collection_arn.clone()];
        resources.extend(self.tracker_arn.clone());
        BusEvent::new(GEOFENCE_EVENT_DETAIL_TYPE, resources, self.at, detail)
    }
}
