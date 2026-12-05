// SPDX-License-Identifier: CC0-1.0

//! The voice-call EVENTS an accepted `SendVoiceMessage` publishes to its configuration set's
//! event destinations.
//!
//! `SendVoiceMessage` is asynchronous: the `MessageId` it answers says only that the call was
//! accepted, and what the call then DID is reported on the event destinations the named
//! configuration set holds — "an event destination is a location that you publish information
//! about your voice calls to", and "if the event destination is enabled, then Amazon Pinpoint
//! sends response data to the specified event destination"
//! (`smithy_query(query="shape",shape="EventDestinationDefinition",model_path="services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/smithy-model/com-amazonaws-pinpointsmsvoice-pinpointsmsvoice.json")`).
//! That publication is this module.
//!
//! It holds the three readings publication is:
//!
//! * WHICH events an accepted call produces ([`call_events`]): the call this emulator places
//!   is dialled, rings, is answered and runs to completion, so it reports those four
//!   `EventType` values ([`COMPLETED_CALL_EVENT_TYPES`]) in the order the call reaches them,
//!   the last one carrying the `isFinal` marker a consumer waits for.
//! * WHICH destinations report one ([`reports`]): a destination whose `Enabled` says so, whose
//!   `MatchingEventTypes` — "the types of events that are sent to the event destination" —
//!   name that event's type. This model's `EventType` enum declares the seven call events and
//!   nothing else (no `ALL`, no per-family value), so covering an event is naming it.
//! * WHAT is written ([`VoiceEvent::record`]): one JSON document per event, whose fixed parts
//!   are the record envelope (`eventType`, `eventVersion`, `eventTimestamp`, `isFinal`) and
//!   whose variable parts — the `MessageId` the send was answered with, the numbers the
//!   request named, the country the destination number belongs to and the account this
//!   emulator serves — come from that send and from this emulator's own state.
//!
//! ## Where a record goes, and how it gets there
//!
//! One hand-over per destination KIND the stored destination names, each through the one
//! construction of that client this workspace holds: an Amazon SNS topic is published to
//! ([`::service_common::sns_client`]), an Amazon Data Firehose delivery stream is handed one
//! data record per event, and a CloudWatch Logs log group takes the records as log events
//! through CloudWatch Logs' own ingest path
//! ([`::service_common::cloudwatch_logs::delivered_into_held_group`]), so a published event
//! and what `FilterLogEvents` reports cannot disagree. The group, the stream and the topic are
//! the ACCOUNT's, named by the ARN the destination carries, so none of them is created here.
//!
//! WHAT A DESTINATION CAN ADDRESS: every hop is the AWS SDK driven over this emulator's own
//! in-process transport, through the operation callback
//! ([`::smithy_server_runtime::OperationContext::callback`]) — no socket is opened, no name is
//! resolved and nothing outside this process is reachable from it. The ARN a caller stored
//! therefore selects a resource OF THIS EMULATOR and can never be an address: each client's
//! endpoint is built from the Region alone, read off that ARN's Region field through the
//! shared ARN reader ([`::service_common::arn::region_of`], which admits only a `[a-z0-9-]`
//! label, so nothing in it can re-point or truncate an authority) and falling back to the
//! Region the send itself was signed for.
//!
//! Delivery is BEST EFFORT, as every publication to a customer-owned destination is: a topic,
//! stream or group the account does not hold takes nothing and is traced, and never fails the
//! send the caller has already been answered for.
//!
//! ## What this module covers of the published set, and what it does not
//!
//! The four events of a call that completes. The other three `EventType` values — `BUSY`,
//! `FAILED` and `NO_ANSWER` — are the outcomes of a call that reached no answer, which this
//! emulator never places: a destination watching only those takes nothing rather than being
//! reported an outcome nothing produced. Each belongs here, as the event a send that ends that
//! way reports, in the change that models such a call.

use std::time::SystemTime;

use super::{EventDestinationRecord, SentVoiceMessage};

/// The version of the event-record layout a published record names, as AWS's own SMS and voice
/// event records carry it.
const EVENT_VERSION: &str = "1.0";

/// The `EventType` values a call that was placed, rang, was answered and ran to completion
/// reports, in the order the call reaches them.
///
/// Source: this model's own `EventType` enum
/// (`smithy_query(query="shape",shape="EventType",model_path="services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/smithy-model/com-amazonaws-pinpointsmsvoice-pinpointsmsvoice.json")`),
/// of whose seven values these four are the progress of a call that ends in an answer; the
/// remaining three (`BUSY`, `FAILED`, `NO_ANSWER`) are the outcomes of one that does not.
/// The LAST value is the call's outcome, which is what carries the `isFinal` marker.
pub const COMPLETED_CALL_EVENT_TYPES: &[&str] =
    &["INITIATED_CALL", "RINGING", "ANSWERED", "COMPLETED_CALL"];

/// One voice-call event, as a destination records it.
///
/// Every variable member is read from the send that produced it and from this emulator's own
/// state; the envelope members are the record layout's own.
#[derive(Debug, Clone)]
pub struct VoiceEvent {
    /// The `EventType` this event is reported under.
    pub event_type: &'static str,
    /// Whether this is the LAST event of the call: a consumer waits for this marker to learn
    /// the call's outcome.
    pub is_final: bool,
    /// The `MessageId` the send was answered with, which is what correlates an event with the
    /// call a client placed.
    pub message_id: String,
    /// The `DestinationPhoneNumber` the send named.
    pub destination_phone_number: String,
    /// The `OriginationPhoneNumber` the send named, where it named one.
    pub origination_phone_number: Option<String>,
    /// The ISO 3166-1 alpha-2 code of the country the destination number belongs to, where its
    /// digits name one ([`iso_country_code`]).
    pub iso_country_code: Option<&'static str>,
    /// The account this emulator serves, which is the account the call was placed by.
    pub aws_account_id: String,
    /// When the event happened.
    pub at: SystemTime,
}

impl VoiceEvent {
    /// This event as the JSON document one record carries.
    ///
    /// A member whose value the send does not have is left OUT of the document rather than
    /// written as null: a reader selects on a member's value (`FilterLogEvents` with
    /// `{ $.messageId = "…" }`, an Amazon SNS subscription filter policy), so a member that is
    /// not there is one the record does not claim.
    #[must_use]
    pub fn record(&self) -> String {
        let mut document = ::serde_json::Map::new();
        document.insert("eventType".to_string(), self.event_type.into());
        document.insert("eventVersion".to_string(), EVENT_VERSION.into());
        document.insert("eventTimestamp".to_string(), epoch_millis(self.at).into());
        document.insert("isFinal".to_string(), self.is_final.into());
        document.insert("messageId".to_string(), self.message_id.clone().into());
        document.insert(
            "destinationPhoneNumber".to_string(),
            self.destination_phone_number.clone().into(),
        );
        if let Some(origination_phone_number) = self.origination_phone_number.clone() {
            document.insert(
                "originationPhoneNumber".to_string(),
                origination_phone_number.into(),
            );
        }
        if let Some(iso_country_code) = self.iso_country_code {
            document.insert("isoCountryCode".to_string(), iso_country_code.into());
        }
        document.insert(
            "awsAccountId".to_string(),
            self.aws_account_id.clone().into(),
        );
        ::serde_json::Value::Object(document).to_string()
    }
}

/// An instant in epoch MILLISECONDS, which is the unit an event record stamps its instants in.
fn epoch_millis(at: SystemTime) -> i64 {
    let since_epoch = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(since_epoch.as_millis()).unwrap_or(i64::MAX)
}

/// The ISO 3166-1 alpha-2 code of the country `phone_number` belongs to, or `None` when its
/// digits name no country at all.
///
/// A call event reports the country of the number the call was placed TO, which is the country
/// whose numbering plan that number is in. That is the number's own leading digits read against
/// the published E.164 country-code assignments ([`::service_common::e164_numbering_plan`]), so
/// every number resolves the same way rather than only the ones a table here happened to name,
/// and this service and every other one that reads a country off a number cannot disagree.
#[must_use]
pub fn iso_country_code(phone_number: &str) -> Option<&'static str> {
    ::service_common::e164_numbering_plan::iso_country_code(phone_number)
}

/// Every event the accepted call `message` produces, in the order the call reaches them.
///
/// The call this emulator places is dialled, rings, is answered and runs to completion
/// ([`COMPLETED_CALL_EVENT_TYPES`]), and the last of those events carries the `isFinal` marker
/// because no further event follows it. Each one reports the send itself: no send is accepted
/// without a `DestinationPhoneNumber` (`ops::send_voice_message` refuses one that binds no
/// usable value), so a record always names the number the call went to.
#[must_use]
pub fn call_events(message: &SentVoiceMessage) -> Vec<VoiceEvent> {
    let destination = message
        .destination_phone_number
        .clone()
        .unwrap_or_default();
    let iso_country_code = iso_country_code(&destination);
    let outcome = COMPLETED_CALL_EVENT_TYPES.len().saturating_sub(1);
    COMPLETED_CALL_EVENT_TYPES
        .iter()
        .enumerate()
        .map(|(position, event_type)| VoiceEvent {
            event_type,
            is_final: position == outcome,
            message_id: message.message_id.clone(),
            destination_phone_number: destination.clone(),
            origination_phone_number: message.origination_phone_number.clone(),
            iso_country_code,
            aws_account_id: ::engine::emulator_account_id().to_string(),
            at: message.sent_at,
        })
        .collect()
}

/// Whether `matching_event_types` — one destination's `MatchingEventTypes`, "the types of
/// events that are sent to the event destination" — covers `event_type`.
///
/// This model's `EventType` enum declares the seven call events and nothing else: there is no
/// `ALL` value and no per-family value, so a destination covers exactly the types it names, and
/// one naming none covers nothing.
#[must_use]
pub fn covers(matching_event_types: &[String], event_type: &str) -> bool {
    matching_event_types
        .iter()
        .any(|matching| matching == event_type)
}

/// Whether `destination` reports the event of type `event_type`.
///
/// Both halves of the stored definition decide it: `Enabled`, because response data is sent to
/// the destination only "if the event destination is enabled" — so a destination that never
/// said it is enabled is not one, which is what an absent member leaves — and
/// `MatchingEventTypes` ([`covers`]).
#[must_use]
pub fn reports(destination: &EventDestinationRecord, event_type: &str) -> bool {
    destination.enabled == Some(true)
        && covers(
            destination.matching_event_types.as_deref().unwrap_or(&[]),
            event_type,
        )
}

/// The log stream one destination's records go in: the destination that wrote them, within the
/// configuration set that holds it.
///
/// A `ConfigurationSetName` is word characters with delimiters
/// (`ops::types::member_form::is_word_characters_with_delimiters`), so it cannot carry the `/`
/// this joins with and two destinations pointed at ONE log group keep their records apart.
#[must_use]
pub fn log_stream(configuration_set_name: &str, event_destination_name: &str) -> String {
    format!("{configuration_set_name}/{event_destination_name}")
}

/// The service namespace an Amazon SNS topic ARN carries, which is also the host its in-process
/// endpoint is addressed by.
const SNS_VENDOR: &str = "sns";

/// The service namespace an Amazon Data Firehose ARN carries.
const FIREHOSE_VENDOR: &str = "firehose";

/// The resource type a delivery stream's ARN names
/// (`arn:<partition>:firehose:<region>:<account>:deliverystream/<name>`).
const DELIVERY_STREAM_RESOURCE_TYPE: &str = "deliverystream";

/// The service namespace a CloudWatch Logs log group ARN carries.
const LOGS_VENDOR: &str = "logs";

/// Publish `events` to every event destination of `destinations` that reports them.
///
/// `region` is the Region the send was signed for, which is where a destination whose ARN names
/// none is reached. Each destination takes the records of exactly the events it reports
/// ([`reports`]), in the order the call reached them, once per destination kind it names.
///
/// The fan-out one send can cause is bounded by the store it reads: a configuration set holds at
/// most `ops::create_configuration_set_event_destination`'s
/// `MAX_EVENT_DESTINATIONS_PER_CONFIGURATION_SET` destinations, and a call produces the
/// [`COMPLETED_CALL_EVENT_TYPES`] events, so no request can make this loop grow without limit.
///
/// Call it with NO state guard held: it awaits every hand-over.
pub async fn publish(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    configuration_set_name: &str,
    destinations: &[EventDestinationRecord],
    events: &[VoiceEvent],
) {
    for destination in destinations {
        let records: Vec<String> = events
            .iter()
            .filter(|event| reports(destination, event.event_type))
            .map(VoiceEvent::record)
            .collect();
        if records.is_empty() {
            continue;
        }
        if let Some(sns) = destination.sns.as_ref() {
            published_to_topic(ctx, region, destination, sns, &records).await;
        }
        if let Some(firehose) = destination.kinesis_firehose.as_ref() {
            published_to_stream(ctx, region, destination, firehose, &records).await;
        }
        if let Some(logs) = destination.cloud_watch_logs.as_ref() {
            published_to_log_group(ctx, region, configuration_set_name, destination, logs, &records)
                .await;
        }
    }
}

/// Publish each record to the Amazon SNS topic `sns` names, one notification per event.
async fn published_to_topic(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    destination: &EventDestinationRecord,
    sns: &super::SnsDest,
    records: &[String],
) {
    let Some(topic_arn) = named(sns.topic_arn.as_deref()) else {
        ::tracing::warn!(
            event_destination = ?destination.name,
            "the Amazon SNS destination of an event destination names no topic"
        );
        return;
    };
    let topic_region = ::service_common::arn::region_of(topic_arn, SNS_VENDOR).unwrap_or(region);
    let client = ::service_common::sns_client::sns_client(ctx.callback(), topic_region);
    for record in records {
        if let Err(error) = client
            .publish()
            .topic_arn(topic_arn)
            .message(record)
            .send()
            .await
        {
            ::tracing::warn!(
                event_destination = ?destination.name,
                topic = ?topic_arn,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the Amazon SNS topic an event destination names did not take a voice event"
            );
        }
    }
}

/// Hand the records to the Amazon Data Firehose delivery stream `firehose` names, one data
/// record each.
///
/// Each record is the document followed by a newline, so what the stream delivers is
/// newline-delimited JSON a consumer reads line by line.
async fn published_to_stream(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    destination: &EventDestinationRecord,
    firehose: &super::KinesisFirehoseDest,
    records: &[String],
) {
    let Some(stream_arn) = named(firehose.delivery_stream_arn.as_deref()) else {
        ::tracing::warn!(
            event_destination = ?destination.name,
            "the Amazon Data Firehose destination of an event destination names no delivery \
             stream"
        );
        return;
    };
    let Some(stream) =
        ::service_common::arn::resource_id_of_type(stream_arn, DELIVERY_STREAM_RESOURCE_TYPE)
            .filter(|name| !name.is_empty())
    else {
        ::tracing::warn!(
            event_destination = ?destination.name,
            delivery_stream = ?stream_arn,
            "the Amazon Data Firehose destination of an event destination names no delivery \
             stream"
        );
        return;
    };
    let batch: Vec<::aws_sdk_firehose::types::Record> = records
        .iter()
        .filter_map(|record| {
            ::aws_sdk_firehose::types::Record::builder()
                .data(::aws_smithy_types::Blob::new(format!("{record}\n")))
                .build()
                .ok()
        })
        .collect();
    if batch.is_empty() {
        return;
    }
    let stream_region =
        ::service_common::arn::region_of(stream_arn, FIREHOSE_VENDOR).unwrap_or(region);
    if let Err(error) = ::service_common::firehose_client::firehose_client(
        ctx.callback(),
        stream_region,
    )
    .put_record_batch()
    .delivery_stream_name(stream)
    .set_records(Some(batch))
    .send()
    .await
    {
        ::tracing::warn!(
            event_destination = ?destination.name,
            delivery_stream = ?stream,
            error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
            "the delivery stream an event destination names did not take the voice events"
        );
    }
}

/// Write the records into the CloudWatch Logs log group `logs` names, one log event each.
///
/// The group is the ACCOUNT's — a `CloudWatchLogsDestination` names a group of the caller's —
/// so the records go into the group CloudWatch Logs already holds and none is created; the
/// STREAM inside it is this publication's own ([`log_stream`]).
async fn published_to_log_group(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    configuration_set_name: &str,
    destination: &EventDestinationRecord,
    logs: &super::CloudWatchLogsDest,
    records: &[String],
) {
    let Some(log_group_arn) = named(logs.log_group_arn.as_deref()) else {
        ::tracing::warn!(
            event_destination = ?destination.name,
            "the CloudWatch Logs destination of an event destination names no log group"
        );
        return;
    };
    let Some(log_group) = ::service_common::cloudwatch_logs::log_group_of_arn(log_group_arn) else {
        ::tracing::warn!(
            event_destination = ?destination.name,
            log_group = ?log_group_arn,
            "the CloudWatch Logs destination of an event destination names no log group"
        );
        return;
    };
    let log_region =
        ::service_common::arn::region_of(log_group_arn, LOGS_VENDOR).unwrap_or(region);
    let stream = log_stream(configuration_set_name, &destination.name);
    let written = ::service_common::cloudwatch_logs::delivered_into_held_group(
        ctx,
        log_region,
        log_group,
        &stream,
        records,
    )
    .await;
    if !written {
        ::tracing::warn!(
            event_destination = ?destination.name,
            log_group = ?log_group,
            "the log group an event destination names did not take the voice events"
        );
    }
}

/// The value a destination member names, or `None` when it names nothing: every member of the
/// three destination shapes is optional, and a blank value names no resource either.
fn named(value: Option<&str>) -> Option<&str> {
    value.filter(|named| !named.trim().is_empty())
}
