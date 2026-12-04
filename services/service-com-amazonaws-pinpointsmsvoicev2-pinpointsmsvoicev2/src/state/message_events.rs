// SPDX-License-Identifier: CC0-1.0

//! The message-sending EVENT a send publishes to its configuration set's event
//! destinations.
//!
//! `SendTextMessage` is asynchronous: the `MessageId` it answers says only that the request
//! was accepted, and the outcome of the message — whether a carrier took it, or why it was
//! not delivered — is reported on the configuration set's event destinations, which is the
//! service's only delivery-outcome channel. A set holds those destinations
//! ([`crate::state::ConfigurationSet::event_destinations`], created by
//! `CreateEventDestination`), each with the `MatchingEventTypes` that "determine which
//! events to log" and the destination the matching events are written to.
//!
//! This module holds the three readings that publication is:
//!
//! * WHICH event a send ends in ([`text_outcome`]), which the destination number decides:
//!   AWS publishes simulator destination numbers whose outcome is fixed
//!   ([`SIMULATOR_DESTINATIONS`]), and every other number is a message a carrier accepted.
//! * WHICH destinations report it ([`covers`]), which is each destination's own
//!   `MatchingEventTypes` read against the event's type — `ALL` covering every event and
//!   `<FAMILY>_ALL` every event of one family, as the `EventType` enum spells them
//!   (`smithy_query(query="shape",shape="EventType")`).
//! * WHAT is written ([`MessageEvent::record`]): one JSON document per event, whose fixed
//!   parts are the `eventType` / `messageStatus` / `messageStatusDescription` vocabulary and
//!   the `isFinal` marker, and whose variable parts (the ids, the numbers, the country the
//!   destination number is in, the body's own encoding and part count, the `Context` the
//!   send carried and the instants) come from the request and this service's own records.
//!
//! The write itself goes through CloudWatch Logs' own ingest path
//! ([`::service_common::cloudwatch_logs::delivered_into_held_group`]), so a published event
//! and what `FilterLogEvents` reports cannot disagree — and into the group the account
//! already holds, because a `CloudWatchLogsDestination` names a log group of the caller's
//! rather than one this service publishes. Delivery is best effort, as every vended-logs
//! delivery is: a destination whose group is gone loses the record and is traced, and never
//! fails the send the caller has already been answered for.
//!
//! ## What this module covers of the published set, and what it does not
//!
//! * The event a send ENDS in, carrying the `isFinal` marker. The interim events of the same
//!   families (`TEXT_PENDING`, `TEXT_QUEUED` and the rest) are not published here: a
//!   destination watching only a non-terminal type therefore takes nothing, and nothing
//!   reports an interim state the emulator does not model.
//! * The two outcomes [`SIMULATOR_DESTINATIONS`] names, plus the carrier acceptance every
//!   other destination number ends in. AWS publishes further simulator destination numbers,
//!   for other countries and for other outcomes (unreachable, invalid, carrier-blocked); a
//!   send to one of those is reported here as the carrier acceptance it is not, so each is to
//!   be ADDED to that table with its published outcome rather than keyed anywhere else.
//! * `CloudWatchLogsDestination` only. A `KinesisFirehoseDestination` or an `SnsDestination`
//!   takes no record yet and is traced as not delivered to, rather than reported as having
//!   taken the event.

use std::collections::{BTreeMap, HashMap};
use std::time::SystemTime;

use crate::ops::types::EventDestination;

/// What a send's terminal event reports: the `EventType` it is logged under, the
/// `messageStatus` that event carries and the description AWS words for that status.
///
/// The three travel together because they are one vocabulary entry, not three independent
/// values: a record naming one of them names all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextOutcome {
    /// One of the `EventType` enum's `TEXT_*` values.
    pub event_type: &'static str,
    /// The status the message ended in, as the record's `messageStatus`.
    pub message_status: &'static str,
    /// AWS's fixed text for that status, as the record's `messageStatusDescription`.
    pub message_status_description: &'static str,
}

/// The outcome of a text message a phone carrier took: the `TEXT_SUCCESSFUL` event, the
/// `SUCCESSFUL` status, and AWS's fixed text for that status.
pub const TEXT_SUCCESSFUL: TextOutcome = TextOutcome {
    event_type: "TEXT_SUCCESSFUL",
    message_status: "SUCCESSFUL",
    message_status_description: "Message has been accepted by phone carrier",
};

/// The outcome of a text message the receiving phone blocks: `TEXT_BLOCKED` with the
/// `BLOCKED` status and AWS's fixed text for it.
pub const TEXT_BLOCKED: TextOutcome = TextOutcome {
    event_type: "TEXT_BLOCKED",
    message_status: "BLOCKED",
    message_status_description: "Phone has blocked SMS",
};

/// The destination phone numbers whose outcome is PUBLISHED rather than decided by a
/// carrier, in E.164 with the leading `+`: the SMS simulator destination numbers, one per
/// outcome a client tests a send against.
///
/// Source: the simulator destination numbers AWS End User Messaging SMS publishes for
/// testing what a send ends in — one that is taken by a carrier, and one the receiving
/// phone blocks. The published set is larger (other countries, and the unreachable, invalid
/// and carrier-blocked outcomes); this table is where each one belongs as it is established,
/// and a number it does not name ends in the carrier acceptance [`text_outcome`] answers.
/// The numbers are compared as E.164 digits ([`same_number`]), because `PhoneNumber`
/// (`^\+?[1-9][0-9]{1,18}$`) admits the number with or without its `+`.
const SIMULATOR_DESTINATIONS: &[(&str, TextOutcome)] = &[
    ("+46790645100", TEXT_SUCCESSFUL),
    ("+46790645102", TEXT_BLOCKED),
];

/// The outcome a text message to `destination_phone_number` ends in.
///
/// A simulator destination number ends in the outcome AWS publishes for it
/// ([`SIMULATOR_DESTINATIONS`]); every other number is a message a carrier accepted, which
/// is the outcome of a send nothing refused.
#[must_use]
pub fn text_outcome(destination_phone_number: &str) -> TextOutcome {
    SIMULATOR_DESTINATIONS
        .iter()
        .find(|(number, _)| same_number(number, destination_phone_number))
        .map_or(TEXT_SUCCESSFUL, |(_, outcome)| *outcome)
}

/// Whether two `PhoneNumber` values name the same number: that member admits E.164 with or
/// without its leading `+` (`^\+?[1-9][0-9]{1,18}$`), so the `+` is not part of the
/// identity.
#[must_use]
pub fn same_number(left: &str, right: &str) -> bool {
    e164_digits(left) == e164_digits(right)
}

/// One `PhoneNumber` without its optional leading `+`; see [`same_number`].
fn e164_digits(number: &str) -> &str {
    number.strip_prefix('+').unwrap_or(number)
}

/// The ISO 3166-1 alpha-2 code of the country `phone_number` belongs to, or `None` when its
/// digits name no country at all.
///
/// A message-sending event reports the country of the DESTINATION of the message, which is
/// the country whose numbering plan the destination number is in — the country a carrier,
/// the price and a country's own sending rules follow from. That is the number's own leading
/// digits read against the published E.164 country-code assignments
/// ([`::service_common::e164_numbering_plan`]), so every number resolves the same way rather
/// than only the ones a table here happened to name, and this service and every other one
/// that reads a country off a number cannot disagree.
///
/// `PhoneNumber` admits E.164 with or without its leading `+` (`^\+?[1-9][0-9]{1,18}$`),
/// which is the form that reading takes.
#[must_use]
pub fn iso_country_code(phone_number: &str) -> Option<String> {
    ::service_common::e164_numbering_plan::iso_country_code(phone_number)
        .map(ToString::to_string)
}

/// The `MatchingEventTypes` value that covers every event of every family.
const ALL_EVENTS: &str = "ALL";

/// The suffix of the `MatchingEventTypes` value that covers every event of ONE family
/// (`TEXT_ALL`, `VOICE_ALL`, `MEDIA_ALL`, `RCS_ALL` in the `EventType` enum).
const FAMILY_ALL_SUFFIX: &str = "_ALL";

/// Whether `matching_event_types` — one event destination's `MatchingEventTypes`, the
/// "array of event types that determine which events to log" — covers `event_type`.
///
/// Three ways to cover one event, as the `EventType` enum declares them: the type itself,
/// the family's own `<FAMILY>_ALL`, and `ALL`. The family is the part of an event type
/// before its first `_` (`TEXT_SUCCESSFUL` is of the `TEXT` family), so a destination
/// watching one family takes every event of it and none of another's.
#[must_use]
pub fn covers(matching_event_types: &[String], event_type: &str) -> bool {
    let family_all = event_type
        .split_once('_')
        .map(|(family, _)| format!("{family}{FAMILY_ALL_SUFFIX}"));
    matching_event_types.iter().any(|matching| {
        matching == ALL_EVENTS
            || matching == event_type
            || family_all.as_deref() == Some(matching.as_str())
    })
}

/// The version of the event-record layout a published record names, as AWS's own SMS event
/// records carry it.
const EVENT_VERSION: &str = "1.0";

/// One message-sending event, as a destination records it.
///
/// Every variable member is read from the send that produced it — the request's own values
/// and the records this service holds — and the fixed members are the vocabulary one
/// [`TextOutcome`] names.
#[derive(Debug, Clone)]
pub struct MessageEvent {
    /// The `EventType` this event is logged under.
    pub event_type: String,
    /// Whether this is the LAST event of the message: a consumer waits for this marker to
    /// learn the message's outcome.
    pub is_final: bool,
    /// The status the message is in, and AWS's text for it.
    pub message_status: String,
    /// See [`Self::message_status`].
    pub message_status_description: String,
    /// The `MessageId` the send was answered with, which is what a reader filters the
    /// group by.
    pub message_id: String,
    /// The `DestinationPhoneNumber` the send named.
    pub destination_phone_number: String,
    /// The ISO 3166-1 alpha-2 code of the country that number belongs to, where its digits
    /// name one ([`iso_country_code`]).
    pub iso_country_code: Option<String>,
    /// The sender the message went out FROM: the E.164 number where the send's origination
    /// identity names one this account leases, and the sender id where it names one.
    pub origination_phone_number: String,
    /// The `MessageType` the send resolved to, where it has one.
    pub message_type: Option<String>,
    /// The alphabet the body is sent in and how many message parts it occupies
    /// ([`super::message_body`]), where the send carried a body to measure.
    pub message_encoding: Option<&'static str>,
    /// See [`Self::message_encoding`].
    pub total_message_parts: Option<usize>,
    /// The `Context` map the send carried — "you can specify custom data in this field. If
    /// you do, that data is logged to the event destination".
    pub context: BTreeMap<String, String>,
    /// When the event happened, and when the send that produced it was requested.
    pub at: SystemTime,
    /// See [`Self::at`].
    pub requested_at: SystemTime,
}

impl MessageEvent {
    /// This event as the JSON document one log event carries.
    ///
    /// A member whose value the send does not have is left OUT of the document rather than
    /// written as null: a reader of the group selects on a member's value
    /// (`FilterLogEvents` with `{ $.messageId = "…" }`), so a member that is not there is
    /// one the record does not claim.
    #[must_use]
    pub fn record(&self) -> String {
        let mut document = ::serde_json::Map::new();
        document.insert("eventType".to_string(), self.event_type.clone().into());
        document.insert("eventVersion".to_string(), EVENT_VERSION.into());
        document.insert("eventTimestamp".to_string(), epoch_millis(self.at).into());
        document.insert("isFinal".to_string(), self.is_final.into());
        document.insert("messageId".to_string(), self.message_id.clone().into());
        document.insert(
            "messageRequestTimestamp".to_string(),
            epoch_millis(self.requested_at).into(),
        );
        document.insert(
            "destinationPhoneNumber".to_string(),
            self.destination_phone_number.clone().into(),
        );
        document.insert(
            "originationPhoneNumber".to_string(),
            self.origination_phone_number.clone().into(),
        );
        if let Some(iso_country_code) = self.iso_country_code.clone() {
            document.insert("isoCountryCode".to_string(), iso_country_code.into());
        }
        if let Some(message_type) = self.message_type.clone() {
            document.insert("messageType".to_string(), message_type.into());
        }
        if let Some(message_encoding) = self.message_encoding {
            document.insert("messageEncoding".to_string(), message_encoding.into());
        }
        if let Some(total_message_parts) = self.total_message_parts {
            document.insert(
                "totalMessageParts".to_string(),
                ::serde_json::Value::from(
                    u64::try_from(total_message_parts).unwrap_or(u64::MAX),
                ),
            );
        }
        document.insert(
            "messageStatus".to_string(),
            self.message_status.clone().into(),
        );
        document.insert(
            "messageStatusDescription".to_string(),
            self.message_status_description.clone().into(),
        );
        if !self.context.is_empty() {
            let context: ::serde_json::Map<String, ::serde_json::Value> = self
                .context
                .iter()
                .map(|(key, value)| (key.clone(), value.clone().into()))
                .collect();
            document.insert("context".to_string(), context.into());
        }
        ::serde_json::Value::Object(document).to_string()
    }
}

/// An instant in epoch MILLISECONDS, which is the unit AWS's event records stamp their
/// instants in.
fn epoch_millis(at: SystemTime) -> i64 {
    let since_epoch = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(since_epoch.as_millis()).unwrap_or(i64::MAX)
}

/// The TERMINAL event of one accepted text message: the outcome its destination number
/// decides ([`text_outcome`]), carrying the `isFinal` marker because no further event
/// follows it.
///
/// `origination_phone_number` is the sender the message went out from: the E.164 number of
/// the send's origination identity where this account leases one under it, and the sender id
/// where the identity names one.
#[must_use]
pub fn text_message_outcome(
    message: &super::SentMessage,
    origination_phone_number: String,
) -> MessageEvent {
    let outcome = text_outcome(&message.destination_phone_number);
    MessageEvent {
        event_type: outcome.event_type.to_string(),
        is_final: true,
        message_status: outcome.message_status.to_string(),
        message_status_description: outcome.message_status_description.to_string(),
        message_id: message.message_id.clone(),
        destination_phone_number: message.destination_phone_number.clone(),
        iso_country_code: iso_country_code(&message.destination_phone_number),
        origination_phone_number,
        message_type: message.message_type.clone(),
        // The body's own measurements: a send that carried no body has none to report.
        message_encoding: message
            .message_body
            .as_deref()
            .map(super::message_body::encoding),
        total_message_parts: message
            .message_body
            .as_deref()
            .map(super::message_body::parts),
        context: sorted(&message.context),
        at: message.sent_at,
        requested_at: message.sent_at,
    }
}

/// A `Context` map in a stable key order, so one event's record is one document however the
/// request's map was hashed.
fn sorted(context: &HashMap<String, String>) -> BTreeMap<String, String> {
    context
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// The log stream one destination's records go in: the destination that wrote them, within
/// the configuration set that holds it.
///
/// Neither name can carry a `/` (both are `^[A-Za-z0-9_-]+$`), so the two parts cannot run
/// together, and two destinations pointed at ONE log group keep their records apart.
#[must_use]
pub fn log_stream(configuration_set_name: &str, event_destination_name: &str) -> String {
    format!("{configuration_set_name}/{event_destination_name}")
}

/// Publish `event` to every event destination of `destinations` that reports it.
///
/// A destination reports an event when it is enabled — "when set to true events will be
/// logged" — and its `MatchingEventTypes` cover the event's type ([`covers`]). A
/// `CloudWatchLogsDestination` takes the record as one log event in the group its
/// `LogGroupArn` names, in the Region that ARN names; a destination of another kind
/// (Firehose, Amazon SNS) is left to the change that delivers it.
///
/// Call it with NO state guard held: it awaits the write.
pub async fn publish(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    configuration_set_name: &str,
    destinations: &[EventDestination],
    event: &MessageEvent,
) {
    let record = event.record();
    for destination in destinations {
        if !destination.enabled || !covers(&destination.matching_event_types, &event.event_type) {
            continue;
        }
        let Some(cloud_watch_logs) = destination.cloud_watch_logs_destination.as_ref() else {
            // A destination of another kind is one this change does not deliver to, so it
            // takes nothing rather than being reported as having taken the event.
            ::tracing::debug!(
                event_destination = ?destination.event_destination_name,
                "this event destination is not a CloudWatch Logs destination, so the \
                 message event is not published to it"
            );
            continue;
        };
        // The destination names its group by ARN, which carries the Region the group lives
        // in; a value that names no Region at all leaves the send's own Region.
        let Some(log_group) =
            ::service_common::cloudwatch_logs::log_group_of_arn(&cloud_watch_logs.log_group_arn)
        else {
            ::tracing::warn!(
                event_destination = ?destination.event_destination_name,
                "the CloudWatch Logs destination of an event destination names no log group"
            );
            continue;
        };
        let destination_region =
            ::service_common::arn::region_of(&cloud_watch_logs.log_group_arn, "logs")
                .unwrap_or(region);
        let stream = log_stream(configuration_set_name, &destination.event_destination_name);
        let written = ::service_common::cloudwatch_logs::delivered_into_held_group(
            ctx,
            destination_region,
            log_group,
            &stream,
            ::std::slice::from_ref(&record),
        )
        .await;
        if !written {
            ::tracing::warn!(
                event_destination = ?destination.event_destination_name,
                log_group = ?log_group,
                "the log group an event destination names did not take a message event"
            );
        }
    }
}
