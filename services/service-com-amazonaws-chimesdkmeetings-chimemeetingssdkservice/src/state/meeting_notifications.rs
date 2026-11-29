// SPDX-License-Identifier: CC0-1.0

//! The meeting and attendee events a meeting's `NotificationsConfiguration` is DELIVERED,
//! and the one place this crate delivers them.
//!
//! # The rule this module implements
//!
//! `NotificationsConfiguration` is "the configuration for resource targets to receive
//! notifications when meeting and attendee events occur"
//! (`smithy_query(query="shape",shape="NotificationsConfiguration",
//! model_path="services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/\
//! smithy-model/com-amazonaws-chimesdkmeetings-chimemeetingssdkservice.json")`),
//! and its three members name those targets: an Amazon SNS topic (`SnsTopicArn`), an Amazon
//! SQS queue (`SqsQueueArn`) and a Lambda function (`LambdaFunctionArn`). So every change a
//! call makes to the lifecycle of a meeting that was created with such a configuration — the
//! meeting STARTING and ENDING, and each attendee being ADDED and DELETED — is one record,
//! delivered to each target the configuration names. A meeting whose create named no target
//! is owed nothing, and a call that changed nothing (a replayed create, a delete of a meeting
//! that was already gone, an attendee a second create resolved to the one that already
//! existed) is not a lifecycle change and delivers nothing either.
//!
//! The four events above are the ones a CONTROL-PLANE call makes due: `DeleteMeeting`
//! "deletes all attendees, disconnects all clients, and prevents new clients from joining"
//! and "attendees are automatically deleted when a Amazon Chime SDK meeting is deleted"
//! (`smithy_query(query="doc",shape="DeleteMeeting")`, `…shape="DeleteAttendee"`), so a
//! delete of a meeting that holds attendees reports each attendee's deletion and then the
//! meeting's end. The rest of the Amazon Chime SDK's meeting events report what a client does
//! in the MEDIA session it joined with its `JoinToken` — an attendee joining, leaving,
//! starting video or sharing content — which no control-plane call makes due, so none of them
//! is rendered here; neither is transcription, which has no event in that set.
//!
//! # What a target receives
//!
//! One record per event, in the envelope the Amazon Chime SDK's meeting events carry:
//! [`EVENT_SOURCE`] as its `source` and [`EVENT_DETAIL_TYPE`] as its `detail-type`, the
//! account and Region the meeting belongs to, the instant the record was rendered, and a
//! `detail` naming the event ([`MeetingEvent::event_type`]) and the resources it is about —
//! the meeting's own `MeetingId`, `ExternalMeetingId` and `MediaRegion`, plus the
//! `AttendeeId` and `ExternalUserId` of the attendee for an attendee event. Every value is
//! read off the STORED meeting, so a consumer of the record and a later `GetMeeting` or
//! `GetAttendee` of the same ids report one fact.
//!
//! # How it is sent, and why nothing leaves this process
//!
//! Over the IN-PROCESS callback into this same emulator, the way every emulated service
//! reaches another: Amazon SNS and Amazon SQS through the one client construction this
//! workspace holds ([`::service_common::sns_client`], [`::service_common::sqs_client`]) and
//! Lambda through [`function_client`]. A target ARN a caller supplied is NOT an address this
//! code dials — it names a resource of THIS emulator, which the request is routed to inside
//! this process, so a topic, queue or function this emulator does not hold is answered by its
//! own service that it does not exist. The only part of a target ARN that reaches a URL is
//! its Region, and it reaches one only as a label under the workspace's one Region-label
//! grammar ([`::service_common::arn::region_of`], and
//! [`::service_common::sqs_client::queue_url_of_arn`] for the queue a URL addresses), so no
//! part of a request can re-point that authority. No socket is opened and no name is
//! resolved.
//!
//! A record reaches its targets AFTER the call that caused it, which is what a consumer
//! polling a subscribed queue observes, so the records are handed to a task of their own
//! ([`deliver_detached`]) rather than awaited under this service's store guard. A target that
//! refuses the delivery is TRACED: the call that changed the meeting has already happened and
//! nothing about its answer depends on what the target said.

use super::*;

/// The `source` every record carries: the service principal form a consumer matches an
/// Amazon Chime SDK meeting event on.
pub const EVENT_SOURCE: &str = "aws.chime";

/// The `detail-type` every record carries: the class of event a consumer filters on.
pub const EVENT_DETAIL_TYPE: &str = "Chime Meeting State Change";

/// The `version` of the envelope rendered here, and of the `detail` inside it.
pub const EVENT_VERSION: &str = "0";

/// The `eventType` of the record a meeting that has just been created owes: the meeting
/// has started.
pub const MEETING_STARTED_EVENT: &str = "chime:MeetingStarted";

/// The `eventType` of the record a meeting that has just been deleted owes: `DeleteMeeting`
/// "disconnects all clients, and prevents new clients from joining the meeting", so the
/// meeting has ended.
pub const MEETING_ENDED_EVENT: &str = "chime:MeetingEnded";

/// The `eventType` of the record an attendee that has just been created owes.
pub const ATTENDEE_ADDED_EVENT: &str = "chime:AttendeeAdded";

/// The `eventType` of the record an attendee that has just been removed from its meeting
/// owes — whether `DeleteAttendee` removed it or the deletion of its meeting did.
pub const ATTENDEE_DELETED_EVENT: &str = "chime:AttendeeDeleted";

/// The `time` of a record whose instant the date-time form cannot render: the epoch, in
/// that same form.
///
/// A clock does not reach outside the range RFC 3339 covers, so this is the unreachable arm
/// of [`event_time`] — rendered as a valid instant rather than as an empty member, because a
/// consumer reads `time` as a date and an empty string is not one.
const EPOCH_EVENT_TIME: &str = "1970-01-01T00:00:00Z";

/// The ARN vendor of the target `SnsTopicArn` names.
const TOPIC_VENDOR: &str = "sns";

/// The ARN vendor of the target `SqsQueueArn` names.
const QUEUE_VENDOR: &str = "sqs";

/// The ARN vendor of the target `LambdaFunctionArn` names.
const FUNCTION_VENDOR: &str = "lambda";

/// WHICH lifecycle change one record reports, and the resource it is about.
///
/// An attendee event carries the attendee it reports, so a record naming an attendee cannot
/// be rendered without one and a meeting event cannot carry one by accident.
#[derive(Debug, Clone, Copy)]
pub enum MeetingEvent<'a> {
    /// The meeting was created.
    MeetingStarted,
    /// The meeting was deleted.
    MeetingEnded,
    /// This attendee was created in the meeting.
    AttendeeAdded(&'a Attendee),
    /// This attendee was removed from the meeting.
    AttendeeDeleted(&'a Attendee),
}

impl<'a> MeetingEvent<'a> {
    /// The `detail.eventType` this event is reported as.
    #[must_use]
    pub fn event_type(&self) -> &'static str {
        match self {
            Self::MeetingStarted => MEETING_STARTED_EVENT,
            Self::MeetingEnded => MEETING_ENDED_EVENT,
            Self::AttendeeAdded(_) => ATTENDEE_ADDED_EVENT,
            Self::AttendeeDeleted(_) => ATTENDEE_DELETED_EVENT,
        }
    }

    /// The attendee this event is about, or `None` for an event about the meeting itself.
    #[must_use]
    pub fn attendee(&self) -> Option<&'a Attendee> {
        match self {
            Self::MeetingStarted | Self::MeetingEnded => None,
            Self::AttendeeAdded(attendee) | Self::AttendeeDeleted(attendee) => Some(attendee),
        }
    }
}

/// WHERE one record goes: what the target is, how it is addressed, and the Region of this
/// emulator the delivery is addressed in.
///
/// The Region is read off the target's OWN ARN under the workspace's Region-label grammar,
/// never off a request member, because it reaches the endpoint URL the in-process transport
/// is addressed with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationTarget {
    /// An Amazon SNS topic: the record is PUBLISHED to it.
    Topic {
        /// The topic the record is published to.
        arn: String,
        /// The Region the publish is addressed in.
        region: String,
    },
    /// An Amazon SQS queue: the record is SENT to it, at the url that addresses it.
    Queue {
        /// The queue the record is sent to.
        arn: String,
        /// The url Amazon SQS addresses that queue by.
        url: String,
        /// The Region the send is addressed in.
        region: String,
    },
    /// A Lambda function: the record is the PAYLOAD it is invoked with.
    Function {
        /// The function the record is handed to.
        arn: String,
        /// The Region the invocation is addressed in.
        region: String,
    },
}

impl NotificationTarget {
    /// The targets `configuration` names, in the order the shape declares its members.
    ///
    /// A member naming no resource of its own vendor — a value of another vendor, or one
    /// whose fields address no resource at all — names no target, so it is left out: the
    /// member is `@sensitive` and bounded only by the generic `Arn` pattern, and a value that
    /// addresses nothing this emulator holds cannot be delivered to.
    #[must_use]
    pub fn of(configuration: &NotificationsConfiguration) -> Vec<Self> {
        let mut targets = Vec::new();
        if let Some(arn) = configuration.lambda_function_arn.as_deref() {
            if let Some(region) = ::service_common::arn::region_of(arn, FUNCTION_VENDOR) {
                targets.push(Self::Function {
                    arn: arn.to_string(),
                    region: region.to_string(),
                });
            }
        }
        if let Some(arn) = configuration.sns_topic_arn.as_deref() {
            if let Some(region) = ::service_common::arn::region_of(arn, TOPIC_VENDOR) {
                targets.push(Self::Topic {
                    arn: arn.to_string(),
                    region: region.to_string(),
                });
            }
        }
        if let Some(arn) = configuration.sqs_queue_arn.as_deref() {
            let addressed = ::service_common::arn::region_of(arn, QUEUE_VENDOR)
                .zip(::service_common::sqs_client::queue_url_of_arn(arn));
            if let Some((region, url)) = addressed {
                targets.push(Self::Queue {
                    arn: arn.to_string(),
                    url,
                    region: region.to_string(),
                });
            }
        }
        targets
    }

    /// The ARN of the resource this target names, for the trace of a delivery it refused.
    #[must_use]
    pub fn arn(&self) -> &str {
        match self {
            Self::Topic { arn, .. } | Self::Queue { arn, .. } | Self::Function { arn, .. } => arn,
        }
    }
}

/// One record waiting to be delivered to the targets of one meeting's
/// `NotificationsConfiguration`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingNotification {
    /// WHAT it reports: the `detail.eventType` of the record.
    event_type: &'static str,
    /// WHERE it goes: every target the meeting's configuration names.
    targets: Vec<NotificationTarget>,
    /// The record itself, as a target receives it.
    payload: String,
}

impl MeetingNotification {
    /// The `detail.eventType` of this record.
    #[must_use]
    pub fn event_type(&self) -> &'static str {
        self.event_type
    }

    /// Every target this record is delivered to.
    #[must_use]
    pub fn targets(&self) -> &[NotificationTarget] {
        &self.targets
    }

    /// The record as a target receives it.
    #[must_use]
    pub fn payload(&self) -> &str {
        &self.payload
    }
}

/// The records `events` owes the targets of `stored`, in the order the events happened.
///
/// Empty when the meeting's create named no target at all, or when none of the values it
/// named addresses a resource a delivery could reach: there is nothing to deliver, and
/// nothing is rendered for it. Read the STORED meeting under its guard, so nothing is
/// delivered that the store does not say; the delivery itself happens with the guard
/// released ([`deliver_detached`]).
///
/// `region` is the Region of the CALL, which a record reports only for a stored meeting
/// carrying no ARN to read one off: the Region a record names is the one the meeting itself
/// belongs to — the Region in its own `MeetingArn` ([`meeting_arn`]) — so every record about
/// one meeting reports one Region whichever endpoint a later call reached it at.
#[must_use]
pub fn meeting_notifications<'a>(
    stored: &StoredMeeting,
    events: impl IntoIterator<Item = MeetingEvent<'a>>,
    region: &str,
) -> Vec<MeetingNotification> {
    let targets = stored
        .notifications_configuration
        .as_ref()
        .map(NotificationTarget::of)
        .unwrap_or_default();
    if targets.is_empty() {
        return Vec::new();
    }
    let region = stored
        .meeting
        .meeting_arn
        .as_deref()
        .and_then(|arn| ::service_common::arn::region_of(arn, ARN_NAMESPACE))
        .unwrap_or(region);
    events
        .into_iter()
        .map(|event| MeetingNotification {
            event_type: event.event_type(),
            targets: targets.clone(),
            payload: record(stored, &event, region, SystemTime::now()),
        })
        .collect()
}

/// The record one event is reported as.
fn record(
    stored: &StoredMeeting,
    event: &MeetingEvent<'_>,
    region: &str,
    at: SystemTime,
) -> String {
    let meeting = &stored.meeting;
    let mut detail = ::serde_json::Map::new();
    let mut put = |member: &str, value: &str| {
        detail.insert(
            member.to_string(),
            ::serde_json::Value::String(value.to_string()),
        );
    };
    put("version", EVENT_VERSION);
    put("eventType", event.event_type());
    if let Some(meeting_id) = meeting.meeting_id.as_deref() {
        put("meetingId", meeting_id);
    }
    if let Some(external_meeting_id) = meeting.external_meeting_id.as_deref() {
        put("externalMeetingId", external_meeting_id);
    }
    if let Some(media_region) = meeting.media_region.as_deref() {
        put("mediaRegion", media_region);
    }
    // An attendee event names the attendee it is about, by both the id this service minted
    // and the identity the caller named it with.
    if let Some(attendee) = event.attendee() {
        if let Some(attendee_id) = attendee.attendee_id.as_deref() {
            put("attendeeId", attendee_id);
        }
        if let Some(external_user_id) = attendee.external_user_id.as_deref() {
            put("externalUserId", external_user_id);
        }
    }
    // The instant the event happened, as the epoch milliseconds the `detail` reports it in
    // — the same instant the envelope's `time` renders as a date.
    detail.insert(
        "timestamp".to_string(),
        ::serde_json::Value::from(millis_since_epoch(at)),
    );
    ::serde_json::json!({
        "version": EVENT_VERSION,
        "id": record_id(stored, event, at),
        "detail-type": EVENT_DETAIL_TYPE,
        "source": EVENT_SOURCE,
        "account": ::engine::emulator_account_id(),
        "time": event_time(at),
        "region": region,
        // The meeting and the attendee are named INSIDE the detail, which is where a
        // consumer of an Amazon Chime SDK meeting event reads them.
        "resources": ::serde_json::Value::Array(Vec::new()),
        "detail": ::serde_json::Value::Object(detail),
    })
    .to_string()
}

/// The `id` of one record: unique per record, so a consumer can tell two deliveries apart.
///
/// Derived from the meeting the record is about, the event it reports, the attendee it names
/// and the instant it was rendered, in the UUID form every event id takes. Nothing of it is
/// a value a caller can choose twice: the instant is this process's clock.
fn record_id(stored: &StoredMeeting, event: &MeetingEvent<'_>, at: SystemTime) -> String {
    let attendee = event
        .attendee()
        .and_then(|attendee| attendee.attendee_id.as_deref())
        .unwrap_or_default();
    let digest = Sha256::digest(
        format!(
            "chime meeting event/{}/{}/{attendee}/{}",
            stored.meeting.meeting_arn.as_deref().unwrap_or_default(),
            event.event_type(),
            nanos_since_epoch(at)
        )
        .as_bytes(),
    );
    let mut bytes = [0_u8; 16];
    for (slot, byte) in bytes.iter_mut().zip(digest) {
        *slot = byte;
    }
    ::service_common::uuid_from_random_bytes(bytes)
}

/// `at` as the epoch MILLISECONDS a record's `detail.timestamp` reports.
fn millis_since_epoch(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |elapsed| {
        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
    })
}

/// `at` as the epoch NANOSECONDS a record's id is minted over.
fn nanos_since_epoch(at: SystemTime) -> u128 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos())
}

/// The `time` of one record: the instant it was rendered, in the date-time form an event
/// envelope carries it in.
fn event_time(at: SystemTime) -> String {
    ::aws_smithy_types::DateTime::from(at)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_else(|_| EPOCH_EVENT_TIME.to_string())
}

/// How many deliveries run at once, over the whole store.
///
/// Every call that changes a meeting's lifecycle can start one, so a caller driving calls
/// drives tasks: this permit is what keeps the work in flight bounded however many calls
/// arrive, exactly as this crate bounds every store a caller can grow. A delivery waits for
/// a permit rather than being dropped, because a record the configuration owes a target is a
/// record a consumer is owed.
const CONCURRENT_DELIVERIES: usize = 16;

/// The permits those deliveries take, one per delivery in flight.
static DELIVERIES: ::tokio::sync::Semaphore =
    ::tokio::sync::Semaphore::const_new(CONCURRENT_DELIVERIES);

/// Deliver `notifications` to the targets they name, on a task of its OWN.
///
/// Call it with NO store guard held: the delivery reaches another service's handler, which
/// takes that service's own lock, and a guard held across an await would make a handler's
/// future non-`Send`. Nothing to deliver starts no task; a task that starts takes one of
/// [`CONCURRENT_DELIVERIES`] permits before it delivers, and delivers in the order the
/// records were rendered.
pub fn deliver_detached(
    notifications: Vec<MeetingNotification>,
    callback: &::smithy_server_runtime::EmbeddedEmulator,
) {
    if notifications.is_empty() {
        return;
    }
    let callback = callback.clone();
    ::tokio::spawn(async move {
        // A closed semaphore is not something this process creates, so a permit that cannot
        // be taken leaves the records undelivered rather than delivered twice.
        let Ok(_permit) = DELIVERIES.acquire().await else {
            return;
        };
        for notification in notifications {
            notification.deliver(&callback).await;
        }
    });
}

impl MeetingNotification {
    /// Deliver this record to every target it names, tracing the ones that refused it.
    ///
    /// Each target is answered for on its own: a topic that does not exist does not stop the
    /// queue beside it from receiving the record.
    async fn deliver(&self, callback: &::smithy_server_runtime::EmbeddedEmulator) {
        for target in &self.targets {
            if let Err(message) = self.deliver_to(target, callback).await {
                ::tracing::warn!(
                    event_type = %self.event_type,
                    target = %target.arn(),
                    %message,
                    "a meeting notification could not be delivered to its configured target"
                );
            }
        }
    }

    /// Deliver this record to ONE target, answering why the target did not take it.
    async fn deliver_to(
        &self,
        target: &NotificationTarget,
        callback: &::smithy_server_runtime::EmbeddedEmulator,
    ) -> Result<(), String> {
        match target {
            NotificationTarget::Topic { arn, region } => {
                ::service_common::sns_client::sns_client(callback, region)
                    .publish()
                    .topic_arn(arn)
                    .message(&self.payload)
                    .send()
                    .await
                    .map(|_| ())
                    .map_err(|error| refusal(&error))
            }
            NotificationTarget::Queue { url, region, .. } => {
                ::service_common::sqs_client::sqs_client_over_callback(callback, region)
                    .send_message()
                    .queue_url(url)
                    .message_body(&self.payload)
                    .send()
                    .await
                    .map(|_| ())
                    .map_err(|error| refusal(&error))
            }
            // ASYNCHRONOUSLY: a notification is not a call whose answer this service waits
            // for, and "a success response (202 Accepted) indicates that the request is
            // queued for invocation" (`Invoke$InvocationType`'s `Event` value).
            NotificationTarget::Function { arn, region } => {
                function_client(callback, region)
                    .invoke()
                    .function_name(arn)
                    .invocation_type(::aws_sdk_lambda::types::InvocationType::Event)
                    .payload(::aws_sdk_lambda::primitives::Blob::new(
                        self.payload.clone().into_bytes(),
                    ))
                    .send()
                    .await
                    .map(|_| ())
                    .map_err(|error| refusal(&error))
            }
        }
    }
}

/// Why a target did not take a record: the answer the service that owns the target gave.
fn refusal<E>(error: &E) -> String
where
    E: ::aws_smithy_types::error::metadata::ProvideErrorMetadata,
{
    use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;

    let code = ProvideErrorMetadata::code(error).unwrap_or_default();
    let message = ProvideErrorMetadata::message(error).unwrap_or_default();
    match (code.is_empty(), message.is_empty()) {
        (false, false) => format!("{code}: {message}"),
        (false, true) => code.to_string(),
        (true, false) => message.to_string(),
        (true, true) => "the target did not answer".to_string(),
    }
}

/// The Lambda client a function target is invoked through: the IN-PROCESS callback into this
/// same emulator.
///
/// The `endpoint_url` is an ADDRESS the in-process router reads, never a host any resolver
/// looks up, and `region` is the label read out of the target's own ARN, so a caller cannot
/// steer that authority. There is nothing to retry, time out, cache an identity for or watch
/// for a stalled stream over that transport — each would need a sleep implementation this
/// client is not given — and the credentials the callback hands over are the emulator's own,
/// which only sign this operation's in-process calls and are never put in a response or a
/// log. Built exactly as [`::service_common::sns_client`] builds the Amazon SNS one, and for
/// the same reason; there is no shared construction of this client in the workspace yet.
fn function_client(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
) -> ::aws_sdk_lambda::Client {
    let config = ::aws_sdk_lambda::Config::builder()
        .behavior_version(::aws_sdk_lambda::config::BehaviorVersion::latest())
        .http_client(callback.http_client())
        .credentials_provider(callback.aws_credentials_provider())
        .region(::aws_sdk_lambda::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://{FUNCTION_VENDOR}.{region}.amazonaws.com"))
        .retry_config(::aws_sdk_lambda::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_lambda::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_lambda::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_lambda::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_lambda::Client::from_conf(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Region the stored meeting below belongs to, which is the Region its ARN carries
    /// and so the one every record about it reports.
    const MEETING_REGION: &str = "us-east-1";

    /// A stored meeting carrying `configuration`, as a create persisted one.
    fn stored(configuration: Option<NotificationsConfiguration>) -> StoredMeeting {
        let meeting_id = "9d1a2b3c-4d5e-6f70-8192-a3b4c5d6e7f8";
        StoredMeeting {
            meeting: Meeting {
                meeting_id: Some(meeting_id.to_string()),
                meeting_arn: Some(meeting_arn(meeting_id, MEETING_REGION)),
                external_meeting_id: Some("ext-under-test".to_string()),
                media_region: Some("eu-west-1".to_string()),
                tenant_ids: Some(Vec::new()),
                ..Meeting::default()
            },
            attendees: BTreeMap::new(),
            notifications_configuration: configuration,
            media_placement_network_type: None,
            client_request_token: "tok-under-test".to_string(),
            created_by: MeetingCreateCall::Meeting,
            transcription: None,
        }
    }

    /// An attendee of that meeting, as a create minted one.
    fn attendee() -> Attendee {
        Attendee {
            attendee_id: Some("1f2e3d4c-5b6a-7980-9a8b-7c6d5e4f3a2b".to_string()),
            join_token: Some("0".repeat(64)),
            external_user_id: Some("user-under-test".to_string()),
            capabilities: None,
        }
    }

    /// RULE: each member of a `NotificationsConfiguration` names one resource target — an
    /// Amazon SNS topic, an Amazon SQS queue (addressed by the url its own ARN reads into) or
    /// a Lambda function — addressed in the Region that target's OWN ARN carries; a value
    /// that names no resource of its member's vendor names no target at all.
    ///
    /// The rows differ along which member carries the value and what the value is: a
    /// well-formed ARN of each of the three vendors, a Region of its own per row, another
    /// vendor's ARN in each member, and a value that is no ARN.
    #[test]
    fn each_configured_member_names_the_target_its_own_arn_addresses() {
        let rows: &[(&str, NotificationsConfiguration, Vec<NotificationTarget>)] = &[
            (
                "all three members, each in its own Region",
                NotificationsConfiguration {
                    lambda_function_arn: Some(
                        "arn:aws:lambda:ap-south-1:000000000000:function:notify".to_string(),
                    ),
                    sns_topic_arn: Some("arn:aws:sns:eu-central-1:000000000000:topic".to_string()),
                    sqs_queue_arn: Some("arn:aws:sqs:us-west-2:000000000000:queue".to_string()),
                },
                vec![
                    NotificationTarget::Function {
                        arn: "arn:aws:lambda:ap-south-1:000000000000:function:notify".to_string(),
                        region: "ap-south-1".to_string(),
                    },
                    NotificationTarget::Topic {
                        arn: "arn:aws:sns:eu-central-1:000000000000:topic".to_string(),
                        region: "eu-central-1".to_string(),
                    },
                    NotificationTarget::Queue {
                        arn: "arn:aws:sqs:us-west-2:000000000000:queue".to_string(),
                        url: "https://sqs.us-west-2.amazonaws.com/000000000000/queue".to_string(),
                        region: "us-west-2".to_string(),
                    },
                ],
            ),
            (
                "the queue alone, a FIFO one in another partition",
                NotificationsConfiguration {
                    lambda_function_arn: None,
                    sns_topic_arn: None,
                    sqs_queue_arn: Some(
                        "arn:aws-cn:sqs:cn-north-1:111111111111:orders.fifo".to_string(),
                    ),
                },
                vec![NotificationTarget::Queue {
                    arn: "arn:aws-cn:sqs:cn-north-1:111111111111:orders.fifo".to_string(),
                    url: "https://sqs.cn-north-1.amazonaws.com/111111111111/orders.fifo"
                        .to_string(),
                    region: "cn-north-1".to_string(),
                }],
            ),
            (
                "the topic alone",
                NotificationsConfiguration {
                    lambda_function_arn: None,
                    sns_topic_arn: Some("arn:aws:sns:us-east-2:000000000000:events".to_string()),
                    sqs_queue_arn: None,
                },
                vec![NotificationTarget::Topic {
                    arn: "arn:aws:sns:us-east-2:000000000000:events".to_string(),
                    region: "us-east-2".to_string(),
                }],
            ),
            (
                "every member carrying another vendor's ARN",
                NotificationsConfiguration {
                    lambda_function_arn: Some(
                        "arn:aws:sns:us-east-1:000000000000:topic".to_string(),
                    ),
                    sns_topic_arn: Some("arn:aws:sqs:us-east-1:000000000000:queue".to_string()),
                    sqs_queue_arn: Some(
                        "arn:aws:lambda:us-east-1:000000000000:function:notify".to_string(),
                    ),
                },
                Vec::new(),
            ),
            (
                "a member carrying no ARN at all",
                NotificationsConfiguration {
                    lambda_function_arn: None,
                    sns_topic_arn: Some("notify-me".to_string()),
                    sqs_queue_arn: None,
                },
                Vec::new(),
            ),
            (
                "a configuration naming nothing",
                NotificationsConfiguration::default(),
                Vec::new(),
            ),
        ];
        for (case, configuration, expected) in rows {
            let actual = NotificationTarget::of(configuration);
            assert_eq!(
                &actual, expected,
                "case {case:?}: expected the targets {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the record one lifecycle change is reported as names the event and the resources
    /// it is about — the meeting's id, external id and media Region, and for an attendee event
    /// that attendee's id and external user id — inside the envelope an Amazon Chime SDK
    /// meeting event carries, and EVERY target of the configuration is sent that same record.
    ///
    /// The rows are the four events a control-plane call makes due, so each event's
    /// `eventType` and whether it names an attendee are both covered.
    #[test]
    fn one_record_reports_the_event_and_the_resources_it_is_about() {
        let one = attendee();
        let rows: &[(&str, MeetingEvent<'_>, &str, bool)] = &[
            (
                "the meeting starting",
                MeetingEvent::MeetingStarted,
                MEETING_STARTED_EVENT,
                false,
            ),
            (
                "the meeting ending",
                MeetingEvent::MeetingEnded,
                MEETING_ENDED_EVENT,
                false,
            ),
            (
                "an attendee added",
                MeetingEvent::AttendeeAdded(&one),
                ATTENDEE_ADDED_EVENT,
                true,
            ),
            (
                "an attendee deleted",
                MeetingEvent::AttendeeDeleted(&one),
                ATTENDEE_DELETED_EVENT,
                true,
            ),
        ];
        // One configuration naming all three targets, so a record rendered for one of them is
        // the record every one of them is sent.
        let configuration = NotificationsConfiguration {
            lambda_function_arn: Some(
                "arn:aws:lambda:us-east-1:000000000000:function:notify".to_string(),
            ),
            sns_topic_arn: Some("arn:aws:sns:us-east-1:000000000000:topic".to_string()),
            sqs_queue_arn: Some("arn:aws:sqs:us-east-1:000000000000:queue".to_string()),
        };
        let meeting = stored(Some(configuration));
        for (case, event, event_type, names_an_attendee) in rows {
            let notifications = meeting_notifications(&meeting, [*event], "a-region-of-the-call");
            assert_eq!(
                notifications.len(),
                1,
                "case {case:?}: expected one record for one event, got {notifications:?}"
            );
            let Some(notification) = notifications.first() else {
                panic!("case {case:?}: expected one record, got none");
            };
            assert_eq!(
                notification.targets().len(),
                3,
                "case {case:?}: expected every configured target to be sent the record, got \
                 {:?}",
                notification.targets()
            );
            let record: ::serde_json::Value = ::serde_json::from_str(notification.payload())
                .unwrap_or_else(|error| {
                    panic!(
                        "case {case:?}: expected a JSON record, got {error} for {:?}",
                        notification.payload()
                    )
                });
            for (pointer, expected) in [
                ("/source", ::serde_json::json!(EVENT_SOURCE)),
                ("/detail-type", ::serde_json::json!(EVENT_DETAIL_TYPE)),
                ("/version", ::serde_json::json!(EVENT_VERSION)),
                (
                    "/account",
                    ::serde_json::json!(::engine::emulator_account_id()),
                ),
                // The Region the MEETING belongs to, read off its own ARN rather than taken
                // from the call.
                ("/region", ::serde_json::json!(MEETING_REGION)),
                ("/resources", ::serde_json::json!([])),
                ("/detail/eventType", ::serde_json::json!(event_type)),
                (
                    "/detail/meetingId",
                    ::serde_json::json!(meeting.meeting.meeting_id),
                ),
                (
                    "/detail/externalMeetingId",
                    ::serde_json::json!(meeting.meeting.external_meeting_id),
                ),
                (
                    "/detail/mediaRegion",
                    ::serde_json::json!(meeting.meeting.media_region),
                ),
            ] {
                let actual = record.pointer(pointer).cloned().unwrap_or_default();
                assert_eq!(
                    actual, expected,
                    "case {case:?}: expected {pointer} to be {expected}, got {actual} in {record}"
                );
            }
            assert_eq!(
                notification.event_type(),
                *event_type,
                "case {case:?}: expected the record to report {event_type:?}, got {:?}",
                notification.event_type()
            );
            // An attendee event names the attendee; an event about the meeting names none.
            let attendee_members = [
                ("/detail/attendeeId", ::serde_json::json!(one.attendee_id)),
                (
                    "/detail/externalUserId",
                    ::serde_json::json!(one.external_user_id),
                ),
            ];
            for (pointer, expected) in attendee_members {
                let actual = record.pointer(pointer).cloned();
                let expected = names_an_attendee.then_some(expected);
                assert_eq!(
                    actual, expected,
                    "case {case:?}: expected {pointer} to be {expected:?}, got {actual:?} in \
                     {record}"
                );
            }
            // WHEN it happened, in both forms the envelope carries it, and an id of its own.
            let timestamp = record
                .pointer("/detail/timestamp")
                .cloned()
                .unwrap_or_default();
            assert!(
                timestamp.as_u64().is_some_and(|millis| millis > 0),
                "case {case:?}: expected detail.timestamp to be the event's epoch \
                 milliseconds, got {timestamp} in {record}"
            );
            for pointer in ["/time", "/id"] {
                let actual = record.pointer(pointer).cloned().unwrap_or_default();
                assert!(
                    actual.as_str().is_some_and(|text| !text.is_empty()),
                    "case {case:?}: expected {pointer} to carry a value, got {actual} in {record}"
                );
            }
        }
    }

    /// RULE: a meeting whose create named no target is owed nothing, so no record is rendered
    /// for any event of it.
    #[test]
    fn a_meeting_with_no_configured_target_is_owed_no_record() {
        let one = attendee();
        let rows: &[(&str, Option<NotificationsConfiguration>)] = &[
            ("a create that named no configuration at all", None),
            (
                "a configuration naming no target",
                Some(NotificationsConfiguration::default()),
            ),
            (
                "a configuration whose only value names no resource",
                Some(NotificationsConfiguration {
                    lambda_function_arn: None,
                    sns_topic_arn: None,
                    sqs_queue_arn: Some("arn:aws:sqs:us-east-1:aws:queue".to_string()),
                }),
            ),
        ];
        for (case, configuration) in rows {
            let meeting = stored(configuration.clone());
            let notifications = meeting_notifications(
                &meeting,
                [
                    MeetingEvent::MeetingStarted,
                    MeetingEvent::AttendeeAdded(&one),
                    MeetingEvent::AttendeeDeleted(&one),
                    MeetingEvent::MeetingEnded,
                ],
                MEETING_REGION,
            );
            assert!(
                notifications.is_empty(),
                "case {case:?}: expected no record to be rendered, got {notifications:?}"
            );
        }
    }
}
