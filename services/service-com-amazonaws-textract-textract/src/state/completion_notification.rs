// SPDX-License-Identifier: CC0-1.0

//! The COMPLETION STATUS an asynchronous job publishes to the Amazon SNS topic its
//! `NotificationChannel` named.
//!
//! # The rule this module implements
//!
//! A `NotificationChannel` is "[t]he Amazon Simple Notification Service (Amazon SNS) topic
//! to which Amazon Textract publishes the completion status of an asynchronous document
//! operation", and its required `SNSTopicArn` is "[t]he Amazon SNS topic that Amazon
//! Textract posts the completion status to" (the modelled `NotificationChannel`). So an
//! asynchronous job started with one owes EXACTLY ONE message to that topic once the job
//! has left `IN_PROGRESS`, and the message is the job's own completion status: which
//! operation started it, the id that operation answered with, the tag the request chose, the
//! terminal status the job reached and the document it was pointed at. A job started
//! WITHOUT a channel owes nothing, and nothing is published for a submit that was refused —
//! the status is the outcome of a job, not of a call.
//!
//! Accepting the channel and publishing nothing is the one thing that must not happen: the
//! event-driven shape the asynchronous API is documented for (`Start*` -> Amazon SNS ->
//! a queue or a function -> `Get*`) leaves such a client waiting forever on a status that
//! was configured and never sent.
//!
//! # What the message carries, and where each member comes from
//!
//! Every member is taken from the job record this service stored ([`CompletionStatus::of`]),
//! so the status and the document it names cannot disagree with what a `Get*` of the same
//! job reports:
//!
//! * `JobId` — the id the `Start*` answered with;
//! * `Status` — the terminal `JobStatus` the job settles into
//!   ([`super::JobOutcome::as_job_status`]), the same value the `Get*` reports from the due
//!   instant on;
//! * `API` — the asynchronous operation that started the job ([`super::JobKind::start_api`]);
//! * `JobTag` — "[a]n identifier that you specify that's included in the completion
//!   notification published to the Amazon SNS topic", so it is carried only when the request
//!   gave one;
//! * `Timestamp` — WHEN the job finished: the instant its terminal transition fell due, in
//!   epoch milliseconds, not the instant the publication was made;
//! * `DocumentLocation` — the `S3Bucket` and `S3ObjectName` of the object the job read,
//!   which is what correlates a status with the document a pipeline submitted.
//!
//! # When it is published, and by whom
//!
//! A job is answered `IN_PROGRESS` and settles a transition span later
//! ([`super::JOB_COMPLETION_DELAY`]), so its outcome is not a fact yet when the `Start*` is
//! answered: publishing then would tell a subscriber that a job had succeeded while a read
//! of it still said `IN_PROGRESS`. The publication is therefore made from a task that
//! resumes at the due instant ([`CompletionStatus::publish_when_due`]) — the one thing in
//! this service that waits for a clock-owed instant, because no later call can carry it: a
//! client driven by the notification makes none. That task holds no lock and nothing of the
//! store, makes exactly one publication and ends, and there is at most one of it per job
//! this service created, which is what makes the status exactly one per job.
//!
//! The tasks in flight are CAPPED at [`MAX_CONCURRENT_COMPLETION_PUBLICATIONS`]: a slot is
//! taken before one is spawned and held inside it until it ends, so the work and the
//! in-process calls this makes cannot grow with the rate starts arrive at. A status that
//! finds no slot is not published and says so in the log, which is the same best-effort
//! answer as an emulator with no Amazon SNS mounted to publish to.
//!
//! Amazon SNS is reached the way every emulated service reaches another: the AWS SDK over
//! the framework's in-process callback, through the ONE client construction
//! [`::service_common::sns_client`] holds — the same transport the document read already uses
//! to reach this emulator's Amazon S3 ([`super::s3_source`]). Nothing here opens a socket or
//! names another service's crate, and the only thing the address is built from is a Region,
//! so no part of a request is a destination. Publication is BEST EFFORT: a failure is traced
//! and the `Start*`'s own answer stands.

use ::std::time::{Duration, SystemTime, UNIX_EPOCH};

use ::smithy_server_runtime::EmbeddedEmulator;

use super::{is_region_like, Job};

/// How many completion statuses this process publishes AT ONCE.
///
/// Each publication waits out the span the store owes the job and then makes one in-process
/// call, so the work in flight grows with the rate starts arrive at unless it is capped. The
/// figure is well above the jobs one caller's starts can have in flight within a single
/// transition span and far below the jobs this store holds at all
/// ([`super::MAX_STORED_JOBS`]), so an ordinary client never meets it and a flood of starts
/// cannot grow this process without limit.
pub const MAX_CONCURRENT_COMPLETION_PUBLICATIONS: usize = 64;

/// The slots those publications take, one each, held until the publication ends.
static PUBLICATION_SLOTS: ::tokio::sync::Semaphore =
    ::tokio::sync::Semaphore::const_new(MAX_CONCURRENT_COMPLETION_PUBLICATIONS);

/// How much past the due instant the status is published.
///
/// The publication must not be made BEFORE the transition is due — a job is not finished
/// until the clock says so — so the task waits for the due instant and this much more, which
/// absorbs the coarseness of a timer without making a notified client's status arrive later
/// than a polling caller's.
const PUBLICATION_SLACK: Duration = Duration::from_millis(50);

/// One job's completion status, rendered from the stored job and waiting to be published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionStatus {
    /// The Region the status is published in: the Region of the topic it is published to.
    region: String,
    /// The topic the status is posted to, as the request's `NotificationChannel` named it.
    topic_arn: String,
    /// The job's own id, which correlates the status with the `Start*` that returned it.
    job_id: String,
    /// The asynchronous operation that started the job.
    api: &'static str,
    /// The tag the request chose, when it chose one.
    job_tag: Option<String>,
    /// The terminal `JobStatus` the job settles into.
    status: &'static str,
    /// The bucket of the object the job read.
    bucket: String,
    /// The key of the object the job read.
    object_name: String,
    /// The instant the job's terminal transition falls due — when it finished, and when
    /// this status may be published.
    due: SystemTime,
}

impl CompletionStatus {
    /// The status `job` owes its notification channel, or `None` for a job that owes none.
    ///
    /// `None` on two counts: a job whose request carried no `NotificationChannel` has no
    /// topic to post to, and a job with no S3 document has no `DocumentLocation` to report —
    /// which an asynchronous job never is, every one of them being started from a
    /// `DocumentLocation`.
    ///
    /// `request_region` is the Region the `Start*` was served in, used only when the topic
    /// ARN carries no Region identifier; it is already narrowed to a value shaped like one
    /// ([`super::request_region`]).
    pub fn of(job: &Job, request_region: &str) -> Option<Self> {
        let channel = job.submission.notification_channel.as_ref()?;
        let object = job.document().s3.as_ref()?;
        Some(Self {
            region: topic_region(&channel.sns_topic_arn, request_region),
            topic_arn: channel.sns_topic_arn.clone(),
            job_id: job.job_id.clone(),
            api: job.kind.start_api(),
            job_tag: job.submission.job_tag.clone(),
            status: job.outcome.as_job_status(),
            bucket: object.bucket.clone(),
            object_name: object.name.clone(),
            due: job.settles_at,
        })
    }

    /// The JSON document the published message carries, as the module docs lay it out.
    fn document(&self) -> ::serde_json::Value {
        let mut members = ::serde_json::Map::new();
        members.insert(
            "JobId".to_string(),
            ::serde_json::Value::from(self.job_id.as_str()),
        );
        members.insert(
            "Status".to_string(),
            ::serde_json::Value::from(self.status),
        );
        members.insert("API".to_string(), ::serde_json::Value::from(self.api));
        // Carried only when the request chose one: a tag the caller did not give is not a
        // tag the notification reports.
        if let Some(job_tag) = &self.job_tag {
            members.insert(
                "JobTag".to_string(),
                ::serde_json::Value::from(job_tag.as_str()),
            );
        }
        members.insert(
            "Timestamp".to_string(),
            ::serde_json::Value::from(epoch_millis(self.due)),
        );
        members.insert(
            "DocumentLocation".to_string(),
            ::serde_json::json!({
                "S3ObjectName": self.object_name.as_str(),
                "S3Bucket": self.bucket.as_str(),
            }),
        );
        ::serde_json::Value::Object(members)
    }

    /// Publish this status once the job's terminal transition has FALLEN DUE, without the
    /// `Start*` that created the job waiting for it.
    ///
    /// Call it with NO store lock held. Nothing about the answer to the `Start*` changes,
    /// whatever becomes of the publication, for the reason the module docs give.
    pub fn publish_when_due(self, callback: EmbeddedEmulator) {
        let Ok(slot) = PUBLICATION_SLOTS.try_acquire() else {
            ::tracing::warn!(
                job_id = %self.job_id,
                "this process is already publishing {MAX_CONCURRENT_COMPLETION_PUBLICATIONS} \
                 job completion statuses, so this one is not published"
            );
            return;
        };
        ::tokio::spawn(async move {
            // Held for the whole publication and given back when this task ends, however it
            // ends, so the cap above counts what is really in flight.
            let _slot = slot;
            let wait = self
                .due
                .duration_since(SystemTime::now())
                .unwrap_or_default()
                .saturating_add(PUBLICATION_SLACK);
            if !wait.is_zero() {
                ::tokio::time::sleep(wait).await;
            }
            self.publish(&callback).await;
        });
    }

    /// Publish this status to the topic it names, in that topic's Region.
    ///
    /// Call it with NO store lock held. Best effort, for the reason the module docs give.
    pub async fn publish(self, callback: &EmbeddedEmulator) {
        let client = ::service_common::sns_client::sns_client(callback, &self.region);
        let published = client
            .publish()
            .topic_arn(&self.topic_arn)
            .message(self.document().to_string())
            .send()
            .await;
        match published {
            Ok(_) => ::tracing::debug!(
                job_id = %self.job_id,
                api = %self.api,
                "an asynchronous job's completion status was published to its topic"
            ),
            // The caller's own value is rendered in its escaped `Debug` form, so a topic ARN
            // carrying a newline cannot forge a log line.
            Err(error) => ::tracing::warn!(
                job_id = %self.job_id,
                topic = ?self.topic_arn,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "an asynchronous job's completion status could not be published to its topic"
            ),
        }
    }
}

/// The Region a status is published in: the Region the topic lives in, which a publish only
/// reaches "topics and endpoints in the same Amazon Web Services Region".
///
/// It is read off the topic ARN the request named, and admitted only when it is shaped like
/// a Region identifier — the value reaches the address the in-process publish is sent to, so
/// nothing else of a caller-supplied ARN is reflected into it. An ARN that carries no such
/// Region leaves the status published in the Region the `Start*` itself was served in.
fn topic_region(topic_arn: &str, request_region: &str) -> String {
    ::service_common::arn::parse(topic_arn)
        .map(|arn| arn.region.to_string())
        .filter(|region| is_region_like(region))
        .unwrap_or_else(|| request_region.to_string())
}

/// `at` as the epoch milliseconds the status's `Timestamp` carries.
fn epoch_millis(at: SystemTime) -> i64 {
    i64::try_from(
        at.duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(i64::MAX)
}
