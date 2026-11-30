// SPDX-License-Identifier: CC0-1.0

//! The event a geofence crossing announces, and how it reaches the account's event
//! bus.
//!
//! Amazon Location evaluates a reported position against a collection's geofences and
//! "publishes one of the following events to Amazon EventBridge: ENTER … EXIT …" (the
//! `BatchEvaluateGeofences` doc), so a crossing is not reported in the operation's own
//! answer at all — "this operation always returns an empty response because geofences
//! are asynchronously evaluated" — and a rule on that bus is what a client learns the
//! crossing through. The event goes onto the DEFAULT bus of the account, with `source`
//! [`EVENT_SOURCE`] and `detail-type` [`GEOFENCE_EVENT_DETAIL_TYPE`], naming the
//! geofence COLLECTION in `resources` and carrying, in `detail`, which crossing it is,
//! the geofence and device it is about, and the position that was evaluated.
//!
//! Every member of the event is read off the evaluation that produced it — the stored
//! geofence's own id and properties ([`super::geofence_evaluation`] decided the
//! crossing against the stored geometry) and the position the request reported for the
//! device — so an event cannot announce a geofence the collection does not hold.
//!
//! Publication is BEST EFFORT, as an asynchronous announcement is: the membership the
//! evaluation recorded is already committed and the operation's own answer does not
//! depend on a bus being mounted, so a publication that could not be made is logged
//! and nothing is retried — an emulator with no event bus mounted serves this
//! operation exactly as it would with one.
//!
//! Nothing here opens a socket: EventBridge is reached the way any emulated service
//! reaches another, through the request's own in-process callback
//! ([`::service_common::eventbridge_client`] is the workspace's one construction of
//! that hop).

use std::collections::BTreeMap;

use ::serde_json::{json, Value};

use super::geofence_evaluation::{DeviceObservation, GeofenceCrossing};
use super::EpochMillis;

/// The `source` every Amazon Location event carries.
///
/// Source: the Amazon EventBridge reference for Amazon Location events, which names
/// `aws.geo` as the source of a geofence event — the service's own ARN namespace,
/// which is also the vendor field of every ARN this service mints.
pub const EVENT_SOURCE: &str = "aws.geo";

/// The `detail-type` of the event a geofence crossing announces, from the same
/// reference.
pub const GEOFENCE_EVENT_DETAIL_TYPE: &str = "Location Geofence Event";

/// The bus an AWS service's own events go to: the account's default event bus.
pub const DEFAULT_EVENT_BUS: &str = "default";

/// How many entries one `PutEvents` request carries.
///
/// The bound the service this publishes to declares: its `PutEventsRequestEntryList`
/// is `length 1..10`, so a crossing set larger than that is published over several
/// requests rather than one the bus would refuse.
const MAX_PUT_EVENTS_ENTRIES: usize = 10;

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
        }
    }

    /// The geofence collection ARN the event names in `resources`.
    pub fn collection_arn(&self) -> &str {
        &self.collection_arn
    }

    /// The Region the event is published in: the Region of the collection the
    /// crossing happened in, read off that collection's own ARN, which is the one
    /// place a stored resource's Region is kept.
    pub fn region(&self) -> String {
        ::service_common::arn::parse(&self.collection_arn)
            .map(|parsed| parsed.region.to_string())
            .filter(|region| !region.is_empty())
            .unwrap_or_else(|| super::DEFAULT_REGION.to_string())
    }

    /// WHEN the crossing was determined, which the event's `time` states.
    pub fn at(&self) -> EpochMillis {
        self.at
    }

    /// The event's `detail`.
    ///
    /// `SampleTime` is the instant the DEVICE's position was determined, rendered the
    /// way every timestamp member this service reports is rendered
    /// ([`::service_common::date_time_json::date_time_text`]), so the text in an
    /// event and the text in a response agree. `Accuracy`, `GeofenceProperties` and
    /// `PositionProperties` are stated only when there is something to state: the
    /// update carried an accuracy or properties, or the crossed geofence carries
    /// properties.
    pub fn detail(&self) -> Value {
        let mut detail = json!({
            "EventType": self.crossing.event_type,
            "GeofenceId": self.crossing.geofence_id,
            "DeviceId": self.observation.device_id,
            "SampleTime": sample_time_text(self.observation.sample_time),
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
        detail
    }
}

/// One property map as the event states it.
fn properties(properties: &BTreeMap<String, String>) -> Value {
    Value::Object(
        properties
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect(),
    )
}

/// A sample instant as the event's `SampleTime` states it.
///
/// An instant with no date-time rendering at all (one outside the range the formatter
/// can express) is stated as the epoch milliseconds it is, rather than being dropped
/// from an event a consumer reads the sample time off.
fn sample_time_text(millis: EpochMillis) -> Value {
    match ::service_common::date_time_json::date_time_text(&super::to_date_time(millis)) {
        Some(text) => Value::String(text),
        None => json!(millis),
    }
}

/// Announce `events` on the default event bus of each event's own Region.
///
/// Called by the handler AFTER it has released the store's lock: a lock over state
/// shared between requests may not be held across an await. Nothing is spawned — the
/// announcement is made on the request's own task — so a crossing is on the bus by the
/// time the operation answers and nothing can be left unannounced by a task that never
/// ran.
pub async fn publish(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    events: &[GeofenceEvent],
) {
    if events.is_empty() {
        return;
    }
    // One client per Region the events name: the bus an event goes to is the one in
    // the Region the collection it was evaluated in lives in.
    let mut regions: BTreeMap<String, Vec<&GeofenceEvent>> = BTreeMap::new();
    for event in events {
        regions.entry(event.region()).or_default().push(event);
    }
    for (region, events) in regions {
        let client = ::service_common::eventbridge_client::eventbridge_client(callback, &region);
        for window in events.chunks(MAX_PUT_EVENTS_ENTRIES) {
            let mut request = client.put_events();
            for event in window {
                let entry = ::aws_sdk_eventbridge::types::PutEventsRequestEntry::builder()
                    .event_bus_name(DEFAULT_EVENT_BUS)
                    .source(EVENT_SOURCE)
                    .detail_type(GEOFENCE_EVENT_DETAIL_TYPE)
                    // The event's `time` is when the crossing was determined, not
                    // when it was published: `PutEventsRequestEntry$Time` is "the
                    // time stamp of the event, per RFC3339. If no time stamp is
                    // provided, the time stamp of the PutEvents call is used."
                    .time(::aws_sdk_eventbridge::primitives::DateTime::from_millis(
                        event.at(),
                    ))
                    .resources(event.collection_arn())
                    .detail(event.detail().to_string())
                    .build();
                request = request.entries(entry);
            }
            match request.send().await {
                Ok(answer) if answer.failed_entry_count() == 0 => {}
                Ok(answer) => ::tracing::warn!(
                    failed_entry_count = answer.failed_entry_count(),
                    "the event bus refused a geofence event"
                ),
                Err(error) => ::tracing::warn!(
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                    "a geofence event could not be published to the event bus"
                ),
            }
        }
    }
}
