// SPDX-License-Identifier: CC0-1.0

//! The hop that puts an Amazon Location event on the account's event bus, and the
//! parts every one of those events shares.
//!
//! Amazon Location announces what it observes about a device asynchronously rather
//! than in an operation's own answer: a geofence crossing is published as a
//! [`super::geofence_events::GEOFENCE_EVENT_DETAIL_TYPE`] event and an accepted
//! position update as a
//! [`super::device_position_events::DEVICE_POSITION_EVENT_DETAIL_TYPE`] one, both on
//! the DEFAULT bus of the account with `source` [`EVENT_SOURCE`], so a rule on that
//! bus is what a client learns either through. What differs between the two is the
//! detail type, the resource the event is about and the members of `detail`; what they
//! share — the source, the bus, the Region an event is published in and the batching
//! the bus's own `PutEvents` bound imposes — is here, written once, so the two kinds
//! cannot drift apart on any of it.
//!
//! Publication is BEST EFFORT, as an asynchronous announcement is: the state the event
//! reports is already committed and the operation's own answer does not depend on a bus
//! being mounted, so a publication that could not be made is logged and nothing is
//! retried — an emulator with no event bus mounted serves these operations exactly as
//! it would with one.
//!
//! Nothing here opens a socket: EventBridge is reached the way any emulated service
//! reaches another, through the request's own in-process callback
//! ([`::service_common::eventbridge_client`] is the workspace's one construction of
//! that hop).

use std::collections::BTreeMap;

use ::serde_json::{json, Value};

use super::EpochMillis;

/// The `source` every Amazon Location event carries.
///
/// Source: the Amazon EventBridge reference for Amazon Location events, which names
/// `aws.geo` as the source of this service's events — the service's own ARN namespace,
/// which is also the vendor field of every ARN this service mints.
pub const EVENT_SOURCE: &str = "aws.geo";

/// The bus an AWS service's own events go to: the account's default event bus.
pub const DEFAULT_EVENT_BUS: &str = "default";

/// How many entries one `PutEvents` request carries.
///
/// The bound the service this publishes to declares: its `PutEventsRequestEntryList`
/// is `length 1..10`, so a set of events larger than that is published over several
/// requests rather than one the bus would refuse.
const MAX_PUT_EVENTS_ENTRIES: usize = 10;

/// One Amazon Location event, ready for the bus: what it is about, when, and what it
/// states.
#[derive(Debug, Clone)]
pub struct BusEvent {
    /// The event's `detail-type`.
    detail_type: &'static str,
    /// The ARNs of the resources the event is about: what it names in `resources`. The
    /// FIRST is the resource the event is primarily about, and the one whose Region it
    /// is published in.
    resource_arns: Vec<String>,
    /// The instant the event states in `time` — when the service observed what the
    /// event reports, not when it was published.
    at: EpochMillis,
    /// The event's `detail`.
    detail: Value,
}

impl BusEvent {
    /// The event of `detail_type` about the resources `resource_arns` name, observed at
    /// `at`, stating `detail`.
    pub fn new(
        detail_type: &'static str,
        resource_arns: Vec<String>,
        at: EpochMillis,
        detail: Value,
    ) -> Self {
        Self {
            detail_type,
            resource_arns,
            at,
            detail,
        }
    }

    /// The Region the event is published in: the Region of the resource it is about,
    /// read off that resource's own ARN, which is the one place a stored resource's
    /// Region is kept.
    fn region(&self) -> String {
        self.resource_arns
            .first()
            .and_then(|arn| ::service_common::arn::parse(arn))
            .map(|parsed| parsed.region.to_string())
            .filter(|region| !region.is_empty())
            .unwrap_or_else(|| super::DEFAULT_REGION.to_string())
    }
}

/// One property map as an event states it.
///
/// Shared by both kinds of event: a geofence's own `GeofenceProperties` and an
/// update's `PositionProperties` are the same `len 0..3` string map, and an event
/// states either the same way.
pub fn properties(properties: &BTreeMap<String, String>) -> Value {
    Value::Object(
        properties
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect(),
    )
}

/// An instant as an event's `detail` states it.
///
/// Rendered the way every timestamp member this service reports is rendered
/// ([`::service_common::date_time_json::date_time_text`]), so the text in an event and
/// the text in a response agree. An instant with no date-time rendering at all (one
/// outside the range the formatter can express) is stated as the epoch milliseconds it
/// is, rather than being dropped from an event a consumer reads that instant off.
pub fn instant_text(millis: EpochMillis) -> Value {
    match ::service_common::date_time_json::date_time_text(&super::to_date_time(millis)) {
        Some(text) => Value::String(text),
        None => json!(millis),
    }
}

/// Announce `events` on the default event bus of each event's own Region.
///
/// Called by the handler AFTER it has released the store's lock: a lock over state
/// shared between requests may not be held across an await. Nothing is spawned — the
/// announcement is made on the request's own task — so what the handler committed is on
/// the bus by the time the operation answers and nothing can be left unannounced by a
/// task that never ran.
pub async fn publish(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    events: &[BusEvent],
) {
    if events.is_empty() {
        return;
    }
    // One client per Region the events name: the bus an event goes to is the one in
    // the Region the resource it is about lives in.
    let mut regions: BTreeMap<String, Vec<&BusEvent>> = BTreeMap::new();
    for event in events {
        regions.entry(event.region()).or_default().push(event);
    }
    for (region, events) in regions {
        let client = ::service_common::eventbridge_client::eventbridge_client(callback, &region);
        for window in events.chunks(MAX_PUT_EVENTS_ENTRIES) {
            let mut request = client.put_events();
            for event in window {
                let mut entry = ::aws_sdk_eventbridge::types::PutEventsRequestEntry::builder()
                    .event_bus_name(DEFAULT_EVENT_BUS)
                    .source(EVENT_SOURCE)
                    .detail_type(event.detail_type)
                    // The event's `time` is when the service observed what the event
                    // reports, not when it was published:
                    // `PutEventsRequestEntry$Time` is "the time stamp of the event,
                    // per RFC3339. If no time stamp is provided, the time stamp of
                    // the PutEvents call is used."
                    .time(::aws_sdk_eventbridge::primitives::DateTime::from_millis(
                        event.at,
                    ))
                    .detail(event.detail.to_string());
                // Every resource the event is about, in the order the event names
                // them.
                for resource_arn in &event.resource_arns {
                    entry = entry.resources(resource_arn);
                }
                request = request.entries(entry.build());
            }
            match request.send().await {
                Ok(answer) if answer.failed_entry_count() == 0 => {}
                Ok(answer) => ::tracing::warn!(
                    failed_entry_count = answer.failed_entry_count(),
                    "the event bus refused an Amazon Location event"
                ),
                Err(error) => ::tracing::warn!(
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                    "an Amazon Location event could not be published to the event bus"
                ),
            }
        }
    }
}
