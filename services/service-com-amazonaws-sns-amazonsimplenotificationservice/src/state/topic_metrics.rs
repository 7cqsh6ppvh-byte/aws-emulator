// SPDX-License-Identifier: CC0-1.0

//! The `AWS/SNS` series a topic publishes about its OWN fan-out: the publishes it accepted,
//! and what each notification those publishes owed came to.
//!
//! # What the series are
//!
//! A publish is not only the `MessageId` the caller is handed: Amazon SNS reports what the
//! topic did with it as the metrics [`NUMBER_OF_MESSAGES_PUBLISHED`],
//! [`NUMBER_OF_NOTIFICATIONS_DELIVERED`], [`NUMBER_OF_NOTIFICATIONS_FAILED`],
//! [`NUMBER_OF_NOTIFICATIONS_FILTERED_OUT`] — beside the sub-metrics that
//! say WHY a notification was withheld ([`FilteredOutUnder`]) — and
//! [`NUMBER_OF_NOTIFICATIONS_REDRIVEN_TO_DLQ`] beside
//! [`NUMBER_OF_NOTIFICATIONS_FAILED_TO_REDRIVE_TO_DLQ`], each dimensioned by the topic
//! it is about
//! ([`TOPIC_NAME_DIMENSION`]). They are what an SNS dashboard plots and what a
//! delivery-health alarm is evaluated against, and they are INDEPENDENT of one another: a
//! message a subscription's filter policy withheld is counted as filtered out and nowhere
//! else, a notification an endpoint refused is counted as failed and not as delivered, and
//! neither absorbs the other — which is the whole reason a client can tell "the filter
//! withheld it" from "the endpoint refused it" rather than seeing one topic with no traffic.
//!
//! # What one observation counts
//!
//! Each of them counts a real event of the publish path, so a `Sum` over a period is what
//! that period carried and a topic nothing published to has no datapoint in it rather than a
//! zero:
//!
//! * one per publish the topic ACCEPTED — the call that was answered with a message id,
//!   whatever its fan-out then came to;
//! * one per subscription the message was OFFERED to whose filter policy did not admit it
//!   ([`crate::state::filter_policy`]), counted for a replayed message as for a published
//!   one, because a replay offers the archived message to the subscription the same way.
//!   The same withholding is counted a SECOND time into the sub-metric of the reason the
//!   policy withheld it ([`FilteredOutUnder`]) — the part of the message the policy was
//!   applied on, or the absence of the attributes it would have read — so an operator can
//!   tell a filter that rejected what it read from one that had nothing to read, rather
//!   than only that something was withheld. The sub-metrics are series of their own, so
//!   neither they nor the aggregate absorbs the other;
//! * one per notification the subscribed endpoint TOOK, and one per notification it did not
//!   — a delivery nothing granted, an endpoint that is not there, or one that refused the
//!   message itself. The outcome is the one the fan-out resolved
//!   ([`crate::ops::publish`]), so what the counters say and what the subscriber holds
//!   cannot disagree. A protocol this emulator has no delivery path for resolves no
//!   outcome, so it is counted in neither: nothing may claim a delivery, or a failure, that
//!   nothing attempted;
//! * one per notification that was MOVED to the dead-letter queue the failing
//!   subscription's own `RedrivePolicy` names, and one per notification that could not be
//!   moved there — the queue is not there, or it takes nothing from this service. A
//!   subscription asking for no redrive has nowhere to move one to, so a failure of its own
//!   is counted in neither: the move is what these count, not the failure that owed it,
//!   which the failed counter already carries;
//! * one per message the topic's own ARCHIVE took on
//!   ([`NUMBER_OF_MESSAGES_ARCHIVE_PROCESSING`]), which is the archiving work a published
//!   message created — a topic that archives nothing creates none.
//!
//! # What one observation MEASURES
//!
//! Not every series is a count. A publish is also SAMPLED: the byte size of the message it
//! carried is observed into [`PUBLISH_SIZE`] in [`BYTES_UNIT`] ([`TopicMeasurement`]), so a
//! `Maximum` over a window is the largest message that window published and an `Average` is
//! the mean one — which is what a client sizing payloads against the topic's
//! `MaximumMessageSize` reads. The size is the one SNS measures a message at
//! ([`crate::state::message_size`]): its body's bytes beside the bytes of the attributes
//! published with it.
//!
//! The contributions of ONE request are accumulated as they happen ([`TopicCounters`]) and
//! published together once that request's fan-out is over, with no store lock held: the
//! counting happens where the decision is made, and the write happens where there is
//! somewhere to write to.
//!
//! # Where they go
//!
//! Into the CloudWatch emulator's OWN metric store — the very series `ListMetrics`,
//! `GetMetricStatistics`, `GetMetricData` and the alarm evaluation read — so one metric has
//! one home and a publisher cannot drift from its readers. They never travel over
//! `PutMetricData`, which reserves the namespaces the services own ("you should not specify
//! a namespace that begins with `AWS/`", `PutMetricData$Namespace`).
//!
//! Nothing here fails a request: the datapoints are published off the answer, so an engine
//! carrying no CloudWatch store, or one at capacity, drops the observation and the request
//! is answered exactly as it was.

use std::time::SystemTime;

use ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801 as cloudwatch;

/// The namespace Amazon SNS publishes a topic's own metrics under.
pub const NAMESPACE: &str = "AWS/SNS";

/// The dimension that names the topic a series belongs to.
pub const TOPIC_NAME_DIMENSION: &str = "TopicName";

/// How many messages were published to the topic.
pub const NUMBER_OF_MESSAGES_PUBLISHED: &str = "NumberOfMessagesPublished";

/// How many notifications of those messages the subscribed endpoints took.
pub const NUMBER_OF_NOTIFICATIONS_DELIVERED: &str = "NumberOfNotificationsDelivered";

/// How many notifications the subscribed endpoints did NOT take.
pub const NUMBER_OF_NOTIFICATIONS_FAILED: &str = "NumberOfNotificationsFailed";

/// How many messages a subscription's filter policy withheld from it.
pub const NUMBER_OF_NOTIFICATIONS_FILTERED_OUT: &str = "NumberOfNotificationsFilteredOut";

/// How many of those were withheld by a policy applied on the message ATTRIBUTES of a
/// message that carried some: the [`NUMBER_OF_NOTIFICATIONS_FILTERED_OUT`] sub-metric of the
/// `MessageAttributes` filtering scope.
pub const NUMBER_OF_NOTIFICATIONS_FILTERED_OUT_MESSAGE_ATTRIBUTES: &str =
    "NumberOfNotificationsFilteredOut-MessageAttributes";

/// How many were withheld because the message carried NO message attribute for a policy
/// applied on them to read.
pub const NUMBER_OF_NOTIFICATIONS_FILTERED_OUT_NO_MESSAGE_ATTRIBUTES: &str =
    "NumberOfNotificationsFilteredOut-NoMessageAttributes";

/// How many were withheld by a policy applied on the message BODY: the
/// [`NUMBER_OF_NOTIFICATIONS_FILTERED_OUT`] sub-metric of the `MessageBody` filtering scope.
pub const NUMBER_OF_NOTIFICATIONS_FILTERED_OUT_MESSAGE_BODY: &str =
    "NumberOfNotificationsFilteredOut-MessageBody";

/// How many notifications SNS MOVED to the dead-letter queue of the subscription whose
/// delivery it gave up on, which is what an alarm on dropped notifications is evaluated
/// against.
pub const NUMBER_OF_NOTIFICATIONS_REDRIVEN_TO_DLQ: &str = "NumberOfNotificationsRedrivenToDlq";

/// How many it could NOT move there, the subscription having named a dead-letter queue that
/// did not take the notification either.
pub const NUMBER_OF_NOTIFICATIONS_FAILED_TO_REDRIVE_TO_DLQ: &str =
    "NumberOfNotificationsFailedToRedriveToDlq";

/// How many messages the topic's message archive is taking on, which is the archiving work
/// the publishes of a window created.
pub const NUMBER_OF_MESSAGES_ARCHIVE_PROCESSING: &str = "NumberOfMessagesArchiveProcessing";

/// The size of the messages published to the topic, sampled per publish rather than counted.
pub const PUBLISH_SIZE: &str = "PublishSize";

/// The unit a count of things is published in: `Count`, the `StandardUnit` value for a
/// number of things.
pub const COUNT_UNIT: &str = "Count";

/// The unit a size is published in: `Bytes`, the `StandardUnit` value for a number of bytes.
pub const BYTES_UNIT: &str = "Bytes";

/// The `StorageResolution` these datapoints are published at, in seconds: the regular
/// resolution, "which CloudWatch stores at 1-minute resolution"
/// (`MetricDatum$StorageResolution`).
const STANDARD_STORAGE_RESOLUTION_SECONDS: i32 = 60;

/// WHY one notification was withheld, which is what decides the filtered-out SUB-METRIC it
/// is reported under beside the aggregate.
///
/// A withholding is reported under the part of the message the policy was applied on — the
/// subscription's `FilterPolicyScope`, whose values are `MessageAttributes` and
/// `MessageBody` ([`crate::state::FILTER_POLICY_SCOPES`]) — except that a policy applied on
/// the message attributes of a message carrying NONE is reported as having had no attributes
/// to read, which is a different operational story from a filter that read the attributes and
/// did not admit them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilteredOutUnder {
    /// A policy applied on the message attributes did not admit the attributes the message
    /// carried: [`NUMBER_OF_NOTIFICATIONS_FILTERED_OUT_MESSAGE_ATTRIBUTES`].
    MessageAttributes,
    /// A policy applied on the message attributes had none to read:
    /// [`NUMBER_OF_NOTIFICATIONS_FILTERED_OUT_NO_MESSAGE_ATTRIBUTES`].
    NoMessageAttributes,
    /// A policy applied on the message body did not admit it:
    /// [`NUMBER_OF_NOTIFICATIONS_FILTERED_OUT_MESSAGE_BODY`].
    MessageBody,
}

impl FilteredOutUnder {
    /// The sub-metric a notification withheld for this reason is counted into.
    #[must_use]
    pub fn metric_name(self) -> &'static str {
        match self {
            Self::MessageAttributes => NUMBER_OF_NOTIFICATIONS_FILTERED_OUT_MESSAGE_ATTRIBUTES,
            Self::NoMessageAttributes => {
                NUMBER_OF_NOTIFICATIONS_FILTERED_OUT_NO_MESSAGE_ATTRIBUTES
            }
            Self::MessageBody => NUMBER_OF_NOTIFICATIONS_FILTERED_OUT_MESSAGE_BODY,
        }
    }
}

/// What the filter policies of ONE fan-out withheld: how many notifications in all, folded by
/// the reason each was withheld for.
///
/// Folded as it is counted, so a fan-out's bookkeeping is bounded by the reasons there ARE
/// rather than by how many subscriptions the message was offered to.
#[derive(Debug, Clone, Default)]
pub struct WithheldNotifications {
    /// How many notifications each reason withheld, for the reasons that withheld any.
    reasons: Vec<(FilteredOutUnder, usize)>,
}

impl WithheldNotifications {
    /// The one notification `reason` withheld.
    #[must_use]
    pub fn one(reason: FilteredOutUnder) -> Self {
        let mut withheld = Self::default();
        withheld.withheld(reason);
        withheld
    }

    /// Count one more notification withheld for `reason`.
    pub fn withheld(&mut self, reason: FilteredOutUnder) {
        if let Some(held) = self.reasons.iter_mut().find(|(held, _)| *held == reason) {
            held.1 += 1;
            return;
        }
        self.reasons.push((reason, 1));
    }

    /// How many notifications were withheld in all, whatever the reason — what the aggregate
    /// [`NUMBER_OF_NOTIFICATIONS_FILTERED_OUT`] counts.
    #[must_use]
    pub fn total(&self) -> usize {
        self.reasons.iter().map(|(_, times)| *times).sum()
    }

    /// How many were withheld for each reason that withheld any.
    pub fn by_reason(&self) -> impl Iterator<Item = (FilteredOutUnder, usize)> + '_ {
        self.reasons.iter().copied()
    }
}

/// Which counter one event of the publish path is counted into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopicActivity {
    /// A publish the topic accepted: [`NUMBER_OF_MESSAGES_PUBLISHED`].
    MessagePublished,
    /// A notification the subscribed endpoint took: [`NUMBER_OF_NOTIFICATIONS_DELIVERED`].
    NotificationDelivered,
    /// A notification the subscribed endpoint did not take:
    /// [`NUMBER_OF_NOTIFICATIONS_FAILED`].
    NotificationFailed,
    /// A message a subscription's filter policy withheld:
    /// [`NUMBER_OF_NOTIFICATIONS_FILTERED_OUT`].
    NotificationFilteredOut,
    /// The same withholding as the sub-metric of the reason it was withheld for, which is
    /// what tells a filter that rejected what it read from one that had nothing to read.
    NotificationFilteredOutUnder(FilteredOutUnder),
    /// A notification that was moved to the dead-letter queue of the subscription whose
    /// delivery was given up on: [`NUMBER_OF_NOTIFICATIONS_REDRIVEN_TO_DLQ`].
    NotificationRedrivenToDlq,
    /// A notification that could not be moved there:
    /// [`NUMBER_OF_NOTIFICATIONS_FAILED_TO_REDRIVE_TO_DLQ`].
    NotificationFailedToRedriveToDlq,
    /// A message the topic's message archive took on:
    /// [`NUMBER_OF_MESSAGES_ARCHIVE_PROCESSING`].
    MessageArchiveProcessing,
}

impl TopicActivity {
    /// The metric this activity is counted into.
    #[must_use]
    pub fn metric_name(self) -> &'static str {
        match self {
            Self::MessagePublished => NUMBER_OF_MESSAGES_PUBLISHED,
            Self::NotificationDelivered => NUMBER_OF_NOTIFICATIONS_DELIVERED,
            Self::NotificationFailed => NUMBER_OF_NOTIFICATIONS_FAILED,
            Self::NotificationFilteredOut => NUMBER_OF_NOTIFICATIONS_FILTERED_OUT,
            Self::NotificationFilteredOutUnder(reason) => reason.metric_name(),
            Self::NotificationRedrivenToDlq => NUMBER_OF_NOTIFICATIONS_REDRIVEN_TO_DLQ,
            Self::NotificationFailedToRedriveToDlq => {
                NUMBER_OF_NOTIFICATIONS_FAILED_TO_REDRIVE_TO_DLQ
            }
            Self::MessageArchiveProcessing => NUMBER_OF_MESSAGES_ARCHIVE_PROCESSING,
        }
    }
}

/// Which series one MEASURED event of the publish path is sampled into — a series whose
/// observations are a measurement rather than a count of 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopicMeasurement {
    /// The byte size of one message published to the topic: [`PUBLISH_SIZE`], observed in
    /// [`BYTES_UNIT`].
    PublishedMessageSize,
}

impl TopicMeasurement {
    /// The metric this measurement is sampled into.
    #[must_use]
    pub fn metric_name(self) -> &'static str {
        match self {
            Self::PublishedMessageSize => PUBLISH_SIZE,
        }
    }

    /// The unit its observations are measured in.
    #[must_use]
    pub fn unit(self) -> &'static str {
        match self {
            Self::PublishedMessageSize => BYTES_UNIT,
        }
    }
}

/// What ONE counter of ONE topic has been contributed so far.
#[derive(Debug, Clone)]
struct Counted {
    /// The topic the counter belongs to, as [`TOPIC_NAME_DIMENSION`] names it.
    topic_name: String,
    /// Which counter it is.
    activity: TopicActivity,
    /// How many events of that kind have been counted into it.
    count: f64,
}

/// What ONE series of ONE topic has been SAMPLED so far: the statistic set of the
/// observations this request made of it.
///
/// Kept as the aggregate rather than as the values, because that is what a datapoint carries:
/// a request that sampled several messages contributes one datapoint whose `Maximum` is the
/// largest it sampled, whose `Minimum` is the smallest and whose `Sum` over `SampleCount` is
/// their mean.
#[derive(Debug, Clone)]
struct Measured {
    /// The topic the series belongs to, as [`TOPIC_NAME_DIMENSION`] names it.
    topic_name: String,
    /// Which series it is.
    measurement: TopicMeasurement,
    /// How many observations have been sampled into it.
    sample_count: f64,
    /// Their sum.
    sum: f64,
    /// The smallest of them.
    minimum: f64,
    /// The largest of them.
    maximum: f64,
}

/// What ONE request has counted into the topics' own counters, folded per (topic, counter)
/// as it is counted.
///
/// Folded rather than kept event by event, so the bookkeeping of a fan-out is bounded by the
/// counters there ARE rather than by how large the fan-out was, and so one request
/// contributes one datapoint per series: its `Sum` is the events the request carried, its
/// `SampleCount` is the same number, and each event counted 1.
#[derive(Debug, Clone, Default)]
pub struct TopicCounters {
    counted: Vec<Counted>,
    /// What it has SAMPLED into the topics' measured series, folded per (topic, series) the
    /// same way.
    measured: Vec<Measured>,
}

impl TopicCounters {
    /// Count `times` events of `activity` on the topic `topic_arn` names.
    ///
    /// A value that is not a topic ARN names no topic to report, and no event counts
    /// nothing: either way nothing is counted.
    pub fn count(&mut self, topic_arn: &str, activity: TopicActivity, times: usize) {
        if times == 0 {
            return;
        }
        let Some(topic_name) = crate::state::topic_name_from_arn(topic_arn) else {
            return;
        };
        let times = count_as_f64(times);
        if let Some(held) = self
            .counted
            .iter_mut()
            .find(|held| held.activity == activity && held.topic_name == topic_name)
        {
            held.count += times;
            return;
        }
        self.counted.push(Counted {
            topic_name: topic_name.to_string(),
            activity,
            count: times,
        });
    }

    /// Count everything ONE fan-out's filter policies withheld on the topic `topic_arn`
    /// names: every withheld notification into the aggregate counter, and each of them into
    /// the sub-metric of the reason it was withheld for ([`FilteredOutUnder`]).
    pub fn count_withheld(&mut self, topic_arn: &str, withheld: &WithheldNotifications) {
        self.count(
            topic_arn,
            TopicActivity::NotificationFilteredOut,
            withheld.total(),
        );
        for (reason, times) in withheld.by_reason() {
            self.count(
                topic_arn,
                TopicActivity::NotificationFilteredOutUnder(reason),
                times,
            );
        }
    }

    /// Sample one observation of `value` into the measured series `measurement` names on the
    /// topic `topic_arn` names.
    ///
    /// A value that is not a topic ARN names no topic to report, so nothing is sampled.
    pub fn measure(&mut self, topic_arn: &str, measurement: TopicMeasurement, value: usize) {
        let Some(topic_name) = crate::state::topic_name_from_arn(topic_arn) else {
            return;
        };
        let value = count_as_f64(value);
        if let Some(held) = self
            .measured
            .iter_mut()
            .find(|held| held.measurement == measurement && held.topic_name == topic_name)
        {
            held.sample_count += 1.0;
            held.sum += value;
            held.minimum = held.minimum.min(value);
            held.maximum = held.maximum.max(value);
            return;
        }
        self.measured.push(Measured {
            topic_name: topic_name.to_string(),
            measurement,
            sample_count: 1.0,
            sum: value,
            minimum: value,
            maximum: value,
        });
    }

    /// Take on everything `other` counted.
    ///
    /// A request that publishes several messages, or replays several, accumulates the whole
    /// request's contributions into one set rather than publishing them a message at a time.
    pub fn absorb(&mut self, other: &Self) {
        for measured in &other.measured {
            if let Some(held) = self.measured.iter_mut().find(|held| {
                held.measurement == measured.measurement && held.topic_name == measured.topic_name
            }) {
                held.sample_count += measured.sample_count;
                held.sum += measured.sum;
                held.minimum = held.minimum.min(measured.minimum);
                held.maximum = held.maximum.max(measured.maximum);
                continue;
            }
            self.measured.push(measured.clone());
        }
        for counted in &other.counted {
            if let Some(held) = self
                .counted
                .iter_mut()
                .find(|held| held.activity == counted.activity && held.topic_name == counted.topic_name)
            {
                held.count += counted.count;
                continue;
            }
            self.counted.push(counted.clone());
        }
    }

    /// Append what has been counted to the CloudWatch metric store of the SAME engine, and
    /// make the alarms watching those series due for evaluation.
    ///
    /// Call it with NO SNS store lock held: it takes CloudWatch's own. An engine carrying no
    /// CloudWatch store has nowhere to publish to, so nothing is published and nothing fails.
    pub fn publish<Eng: Send + Sync + 'static>(&self, engine: &Eng) {
        if self.counted.is_empty() && self.measured.is_empty() {
            return;
        }
        let Some(state) = cloudwatch::state::service_state(engine) else {
            return;
        };
        let at_secs = epoch_secs(SystemTime::now());
        let mut store = state.lock();
        let mut written: Vec<cloudwatch::state::WrittenSeries> = Vec::new();
        for counted in &self.counted {
            // The series identity is the namespace, the metric and the topic's NAME: those
            // are the dimensions a reader selects a topic's series by.
            let key = cloudwatch::state::MetricKey {
                namespace: NAMESPACE.to_string(),
                metric_name: counted.activity.metric_name().to_string(),
                dimensions: [(
                    TOPIC_NAME_DIMENSION.to_string(),
                    counted.topic_name.clone(),
                )]
                .into_iter()
                .collect(),
            };
            let datum = cloudwatch::state::StoredDatum {
                timestamp_secs: at_secs,
                // Every event counted one, so the request's contribution is that many
                // observations of 1: a `Sum` over a window is the events it carried.
                sample_count: counted.count,
                sum: counted.count,
                minimum: 1.0,
                maximum: 1.0,
                unit: Some(COUNT_UNIT.to_string()),
                storage_resolution: STANDARD_STORAGE_RESOLUTION_SECONDS,
            };
            if store.append_datapoints(key.clone(), vec![datum]).is_err() {
                // The metric store holds no more series. The request this observation came
                // off is answered either way; the dropped count is reported where a
                // developer can see it.
                ::tracing::warn!(
                    topic = %counted.topic_name,
                    metric = %counted.activity.metric_name(),
                    "the CloudWatch metric store is at capacity, so this topic's count was \
                     not published"
                );
                continue;
            }
            written.push(cloudwatch::state::WrittenSeries {
                key,
                units: vec![COUNT_UNIT.to_string()],
            });
        }
        for measured in &self.measured {
            let key = cloudwatch::state::MetricKey {
                namespace: NAMESPACE.to_string(),
                metric_name: measured.measurement.metric_name().to_string(),
                dimensions: [(
                    TOPIC_NAME_DIMENSION.to_string(),
                    measured.topic_name.clone(),
                )]
                .into_iter()
                .collect(),
            };
            let unit = measured.measurement.unit().to_string();
            let datum = cloudwatch::state::StoredDatum {
                timestamp_secs: at_secs,
                // The statistic set of what this request sampled, so a `Maximum` over a
                // window is the largest observation it carried rather than a count of them.
                sample_count: measured.sample_count,
                sum: measured.sum,
                minimum: measured.minimum,
                maximum: measured.maximum,
                unit: Some(unit.clone()),
                storage_resolution: STANDARD_STORAGE_RESOLUTION_SECONDS,
            };
            if store.append_datapoints(key.clone(), vec![datum]).is_err() {
                ::tracing::warn!(
                    topic = %measured.topic_name,
                    metric = %measured.measurement.metric_name(),
                    "the CloudWatch metric store is at capacity, so this topic's measurement \
                     was not published"
                );
                continue;
            }
            written.push(cloudwatch::state::WrittenSeries {
                key,
                units: vec![unit],
            });
        }
        // An SNS delivery-health alarm is an alarm on one of these series, so the arriving
        // datapoints are what makes its next evaluation due — exactly as a published
        // datapoint does.
        store.make_alarms_due(&written, at_secs);
    }
}

/// A count of events, or a measured number of bytes, as the value its datapoint carries. Both
/// are bounded by the budgets of one request — its fan-out, and the size ceiling a message is
/// accepted under — so the conversion is exact.
fn count_as_f64(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

/// `at` as the epoch seconds a stored datapoint carries, which is the unit CloudWatch's own
/// readers window by.
fn epoch_secs(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64())
}
