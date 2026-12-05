// SPDX-License-Identifier: CC0-1.0

//! The event an accepted device position update announces.
//!
//! A tracker created with `EventBridgeEnabled` publishes "position `UPDATE` events from
//! this tracker … to EventBridge" (`CreateTrackerRequest$EventBridgeEnabled`), so a
//! client watching a fleet learns each stored sample through a rule on the bus rather
//! than by polling the device's position. The event names the TRACKER in `resources`
//! and carries, in `detail`, the tracker and device it is about, the instants the sample
//! was taken and accepted at, and the position itself; the bus it goes to and the
//! `source` it carries are the ones every event of this service shares
//! ([`super::location_events`]).
//!
//! Kept beside [`super`] rather than in one operation's file for the reason
//! [`super::position_filtering`] is: what is announced is a sample the TRACKER stored,
//! read off the record the write left behind, so an update the tracker's
//! `PositionFiltering` mode dropped announces nothing — it was never stored, and
//! "location updates are ignored" is the whole of what happened to it.

use super::location_events::{instant_text, properties, BusEvent};
use super::StoredPosition;

use ::serde_json::json;

/// The `detail-type` of the event an accepted position update announces.
///
/// Source: the Amazon EventBridge reference for Amazon Location events, which words
/// the detail type of a position update as `Location Device Position Event`.
pub const DEVICE_POSITION_EVENT_DETAIL_TYPE: &str = "Location Device Position Event";

/// The `EventType` a position update states, from the same reference: a stored sample
/// is an update of what the tracker knows about the device.
pub const DEVICE_POSITION_EVENT_UPDATE: &str = "UPDATE";

/// One stored position sample, as the event announces it.
#[derive(Debug, Clone)]
pub struct DevicePositionEvent {
    /// The ARN of the tracker the sample was stored under: what the event names in
    /// `resources`, and the ARN whose Region the event is published in.
    tracker_arn: String,
    /// The tracker's own name, which the event states in `detail`.
    tracker_name: String,
    /// The sample the tracker stored.
    sample: StoredPosition,
}

impl DevicePositionEvent {
    /// The event the stored `sample` announces for the tracker `tracker_name` /
    /// `tracker_arn`.
    pub fn of(tracker_arn: &str, tracker_name: &str, sample: &StoredPosition) -> Self {
        Self {
            tracker_arn: tracker_arn.to_string(),
            tracker_name: tracker_name.to_string(),
            sample: sample.clone(),
        }
    }

    /// This update as the bus carries it.
    ///
    /// `SampleTime` is the instant the DEVICE's position was determined and
    /// `ReceivedTime` the instant the service accepted it — the two instants the stored
    /// sample holds, rendered the way every timestamp this service reports is.
    /// `Accuracy` and `PositionProperties` are stated only when the update carried
    /// them. The event's own `time` is the instant the update was accepted, which is
    /// when the service observed what the event reports.
    pub fn bus_event(&self) -> BusEvent {
        let mut detail = json!({
            "EventType": DEVICE_POSITION_EVENT_UPDATE,
            "TrackerName": self.tracker_name,
            "DeviceId": self.sample.device_id,
            "SampleTime": instant_text(self.sample.sample_time),
            "ReceivedTime": instant_text(self.sample.received_time),
            "Position": self.sample.position,
        });
        if let Some(horizontal) = self.sample.accuracy {
            detail["Accuracy"] = json!({ "Horizontal": horizontal });
        }
        if !self.sample.position_properties.is_empty() {
            detail["PositionProperties"] = properties(&self.sample.position_properties);
        }
        BusEvent::new(
            DEVICE_POSITION_EVENT_DETAIL_TYPE,
            vec![self.tracker_arn.clone()],
            self.sample.received_time,
            detail,
        )
    }
}
