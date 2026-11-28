// SPDX-License-Identifier: CC0-1.0

//! Where an EVENT-MODE crawl learns what changed: the Amazon SQS queue an Amazon S3 target
//! names.
//!
//! # The rule this module implements
//!
//! An Amazon S3 target may name the queue the object-change notifications of its data arrive
//! on — "a valid Amazon SQS ARN" (`S3Target$EventQueueArn`) — and the crawler's
//! `RecrawlPolicy$RecrawlBehavior` decides whether a crawl reads it: of the modelled
//! behaviours, [`RECRAWL_BEHAVIOR_CRAWL_EVENT_MODE`] is the one that crawls from those
//! notifications rather than by listing the whole include path again. Such a crawl therefore
//!
//! * RECEIVES the messages waiting on each queue its targets name,
//! * DELETES every message it received, because a notification the crawl has read is one it
//!   has processed — so the queue a crawl consumed is left with nothing pending and nothing in
//!   flight, and a message nothing could be read out of is drained rather than received for
//!   ever,
//! * and crawls the FOLDERS those notifications named, so each consumed path is reflected on
//!   the table that covers it.
//!
//! The dead-letter queue an S3 target may name beside it (`S3Target$DlqEventQueueArn`) is NOT
//! consumed: it is where the crawler's own machinery would park what it could not handle, not a
//! source of changes, so this module reads the event queue alone.
//!
//! The FIRST crawl of such a crawler is a full listing of its targets — there is no previous
//! crawl for a change to be incremental to — and it drains the queue all the same, so the
//! notifications that arrived before it are not read a second time by the crawl after it. Which
//! of the two a crawl is, is settled by the stored crawler before the walk starts
//! ([`CrawlPlan::of`]).
//!
//! # What a notification names
//!
//! A message body is read as the Amazon S3 event message structure — a `Records` envelope whose
//! records each carry `s3.bucket.name` and `s3.object.key`, the shape this emulator's own object
//! store delivers to a queue — or as the EventBridge envelope of the same change, whose `detail`
//! carries `bucket.name` and `object.key`. A record's key "is URL encoded" in the first form, so
//! it is decoded the way an HTML form value is; the second form carries the key as it is. What
//! the crawl takes from it is the object's FOLDER, which is the slice of the dataset the change
//! happened in, and the crawl re-reads that folder — so a notification of a write and one of a
//! removal are handled by the same reading of the data as it now stands.
//!
//! A body that is not such a notification at all names nothing: it is deleted with the rest and
//! contributes no folder, so one unreadable message neither fails the crawl nor stops the
//! messages behind it from being read.
//!
//! # What bounds the work
//!
//! Everything here is written by callers — how many messages a queue holds, how many records one
//! body carries and how many folders they name between them — so each is bounded before any of
//! it runs: [`MAX_CONSUMED_EVENT_MESSAGES`] messages per crawl, [`MAX_NOTIFICATION_RECORDS`]
//! records per message and [`MAX_CHANGED_FOLDERS`] folders per crawl. A queue holding more is
//! read as far as those bounds and the rest is left on it for the next crawl, so no crawl is
//! unbounded and nothing is dropped.
//!
//! # Whose calls these are
//!
//! A crawl is performed BY Glue acting as the crawler's `Role`, and the queue calls an event-mode
//! crawl makes are the grant a crawler WRITE already decides about: `CreateCrawler` and
//! `UpdateCrawler` refuse a crawler whose role the account's records do not admit
//! [`EVENT_QUEUE_ACTIONS`] on each queue its targets name ([`event_queue_refusal`]), so a stored
//! event-mode crawler is one whose role may consume them. The calls themselves go over the
//! emulator's own in-process callback, through the ONE Amazon SQS client
//! [`::service_common::sqs_client`] builds — no socket is opened and no host is resolved.

use super::*;

/// How many messages ONE crawl receives from the queues its targets name, across all of them.
///
/// CHOSEN, not an AWS quota: a queue holds as many notifications as the writes to the data
/// produced, so what one crawl takes off it is bounded here. Far above a realistic batch of
/// changes between two crawls, and a queue holding more is read this far with the rest left on
/// it, so the next crawl continues where this one stopped.
pub const MAX_CONSUMED_EVENT_MESSAGES: usize = 500;

/// How many records of ONE message body a crawl reads.
///
/// CHOSEN, for the reason [`MAX_CONSUMED_EVENT_MESSAGES`] gives: the `Records` list is written
/// by whoever sent the message, and this is the other factor of the reading's work. Amazon S3
/// publishes one record per object change, so a realistic notification carries one.
pub const MAX_NOTIFICATION_RECORDS: usize = 100;

/// How many DISTINCT folders one crawl's consumed notifications name.
///
/// CHOSEN: it is what the walk below is charged against — each named folder narrows the objects
/// the crawl describes — so the set a crawl holds in memory is bounded rather than left to the
/// queue. A crawl that reached it stops consuming, leaving the rest of the queue for the next
/// crawl.
pub const MAX_CHANGED_FOLDERS: usize = 1_000;

/// How many messages one `ReceiveMessage` asks for: the most that call serves
/// (`ReceiveMessageRequest$MaxNumberOfMessages` is "valid values: 1 to 10"), so a drain costs
/// one call per ten messages.
const EVENT_MESSAGES_PER_RECEIVE: i32 = 10;

/// How long one `ReceiveMessage` waits for a message to arrive: not at all.
///
/// The notifications an event-mode crawl acts on are the ones ALREADY waiting when it started —
/// a change made while the crawl walks belongs to the next one — so the drain takes what is
/// there and no request waits on an empty queue.
const EVENT_RECEIVE_WAIT_SECONDS: i32 = 0;

/// The `Records` member of the Amazon S3 event message structure.
const RECORDS_MEMBER: &str = "Records";

/// The member of one such record holding what the change was about.
const RECORD_S3_MEMBER: &str = "s3";

/// The `detail` of the EventBridge envelope the same change is published in.
const DETAIL_MEMBER: &str = "detail";

/// The member naming the bucket the change happened in, inside either envelope.
const BUCKET_MEMBER: &str = "bucket";

/// The member naming the object the change happened to, inside either envelope.
const OBJECT_MEMBER: &str = "object";

/// The member of `bucket` holding the bucket's name.
const NAME_MEMBER: &str = "name";

/// The member of `object` holding the object's key.
const KEY_MEMBER: &str = "key";

/// The CHANGES one crawl consumed off its targets' event queues: the folders the notifications
/// named, and how many messages were read to find them.
///
/// The folders are what the walk is narrowed to ([`ConsumedObjectChanges::names_folder`]): a
/// crawl driven by its events describes the slices of its data the notifications named and
/// nothing else.
#[derive(Debug, Default, Clone)]
pub struct ConsumedObjectChanges {
    /// Every `(bucket, folder)` a consumed notification named, each once. The folder is the
    /// object's own prefix, ending in the layout's separator, and empty for an object sitting at
    /// the root of its bucket.
    folders: HashSet<(String, String)>,
    /// How many messages the crawl received and deleted, whether or not a folder was read out of
    /// them — reporting only, for the crawl's log.
    messages: usize,
}

impl ConsumedObjectChanges {
    /// Whether a consumed notification named the folder `folder` of `bucket`, which is what
    /// decides whether the objects in it are the ones this crawl describes.
    #[must_use]
    pub fn names_folder(&self, bucket: &str, folder: &str) -> bool {
        self.folders
            .contains(&(bucket.to_string(), folder.to_string()))
    }

    /// How many messages this crawl received and deleted.
    #[must_use]
    pub fn message_count(&self) -> usize {
        self.messages
    }

    /// How many distinct folders the consumed notifications named.
    #[must_use]
    pub fn folder_count(&self) -> usize {
        self.folders.len()
    }

    /// Record the folder of `key` in `bucket` as changed, if there is room left for it.
    fn note(&mut self, bucket: &str, key: &str) {
        if self.folders.len() >= MAX_CHANGED_FOLDERS {
            return;
        }
        self.folders
            .insert((bucket.to_string(), changed_folder(key)));
    }

    /// Whether this crawl has read as much as it reads: either bound reached stops the drain, so
    /// what is left stays on the queue for the next crawl.
    fn is_full(&self) -> bool {
        self.messages >= MAX_CONSUMED_EVENT_MESSAGES || self.folders.len() >= MAX_CHANGED_FOLDERS
    }
}

/// The FOLDER an object key sits in: the key up to and including its last separator, and the
/// empty prefix for a key carrying none.
///
/// The folder is the slice of the dataset a change happened in, and it is what the crawl re-reads
/// — so the same reading places a listed object and a notified one in the same folder.
#[must_use]
pub fn changed_folder(key: &str) -> String {
    match key.rsplit_once('/') {
        Some((folder, _)) => format!("{folder}/"),
        None => String::new(),
    }
}

/// Receive and delete the notifications waiting on the event queues this crawl's targets name,
/// and answer the folders they named.
///
/// Called with NO store guard held, before the data is walked: the queues are consumed first, so
/// what the walk then reads is the data as it stands after every change the crawl was told
/// about.
///
/// A queue this cannot address, or that the object store's own service refuses the call on, is
/// one this crawl read no change from: it is logged against the crawl and the walk goes on, for
/// the reason an unreadable target is ([`super::crawl_source`]) — a crawl reports the data it
/// read rather than failing over a store it was not served.
pub async fn consume_crawl_object_changes(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    plan: &CrawlPlan,
) -> ConsumedObjectChanges {
    let mut consumed = ConsumedObjectChanges::default();
    let queues = plan.event_queues();
    if queues.is_empty() {
        return consumed;
    }
    let client = ::service_common::sqs_client::sqs_client(ctx, region);
    for queue_arn in queues {
        let Some(queue_url) = ::service_common::sqs_client::queue_url_of_arn(&queue_arn) else {
            ::tracing::debug!(
                queue = ?queue_arn,
                "an event-mode crawl's EventQueueArn addresses no queue, so no change was read \
                 from it"
            );
            continue;
        };
        drain_queue(&client, &queue_url, &mut consumed).await;
    }
    ::tracing::debug!(
        crawler = ?plan.crawler_name,
        messages = consumed.message_count(),
        folders = consumed.folder_count(),
        "an event-mode Glue crawl consumed its targets' event queues"
    );
    consumed
}

/// Take one queue's waiting messages, deleting each one that is received, until it serves none or
/// this crawl has read as much as it reads.
async fn drain_queue(
    client: &::aws_sdk_sqs::Client,
    queue_url: &str,
    consumed: &mut ConsumedObjectChanges,
) {
    while !consumed.is_full() {
        let answered = client
            .receive_message()
            .queue_url(queue_url)
            .max_number_of_messages(EVENT_MESSAGES_PER_RECEIVE)
            .wait_time_seconds(EVENT_RECEIVE_WAIT_SECONDS)
            .send()
            .await;
        let messages = match answered {
            Ok(answered) => answered.messages.unwrap_or_default(),
            Err(error) => {
                ::tracing::debug!(
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                    "an event-mode Glue crawl could not receive from its target's event queue"
                );
                return;
            }
        };
        if messages.is_empty() {
            return;
        }
        for message in messages {
            consumed.messages = consumed.messages.saturating_add(1);
            for (bucket, key) in notified_objects(message.body.as_deref().unwrap_or_default()) {
                consumed.note(&bucket, &key);
            }
            // The message is DELETED because the crawl has processed it: whether a change was
            // read out of it or not, it is not a notification the next crawl is told about
            // again.
            let Some(handle) = message.receipt_handle.as_deref() else {
                continue;
            };
            if let Err(error) = client
                .delete_message()
                .queue_url(queue_url)
                .receipt_handle(handle)
                .send()
                .await
            {
                ::tracing::debug!(
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                    "an event-mode Glue crawl could not delete a message it consumed from its \
                     target's event queue"
                );
            }
        }
    }
}

/// The `(bucket, key)` of every object change one message body notifies, in the order the body
/// carries them.
///
/// Both envelopes the same change arrives in are read: the Amazon S3 event message structure's
/// `Records` list, whose keys are URL encoded, and the EventBridge envelope's `detail`, which
/// carries the key as it is. A body that is neither — or that carries no bucket and key —
/// notifies nothing.
#[must_use]
pub fn notified_objects(body: &str) -> Vec<(String, String)> {
    let Ok(document) = ::serde_json::from_str::<::serde_json::Value>(body) else {
        return Vec::new();
    };
    if let Some(records) = document
        .get(RECORDS_MEMBER)
        .and_then(::serde_json::Value::as_array)
    {
        return records
            .iter()
            .take(MAX_NOTIFICATION_RECORDS)
            .filter_map(|record| record_object(record.get(RECORD_S3_MEMBER)?, true))
            .collect();
    }
    document
        .get(DETAIL_MEMBER)
        .and_then(|detail| record_object(detail, false))
        .into_iter()
        .collect()
}

/// The `(bucket, key)` one record's `s3` structure — or one envelope's `detail` — names, or
/// `None` when it names no object.
///
/// `encoded` says whether the key is carried URL encoded, which the `Records` form of a
/// notification states it is ("the object key name … is URL encoded", Amazon S3 User Guide,
/// *Event message structure*): such a key is decoded the way an HTML form value is, so a space
/// published as `+` and a percent-encoded character both read back as the key the object is
/// stored under.
fn record_object(s3: &::serde_json::Value, encoded: bool) -> Option<(String, String)> {
    let bucket = s3
        .get(BUCKET_MEMBER)?
        .get(NAME_MEMBER)?
        .as_str()?
        .to_string();
    let stated = s3.get(OBJECT_MEMBER)?.get(KEY_MEMBER)?.as_str()?;
    let key = if encoded {
        ::smithy_server_runtime::percent_decode(stated)
    } else {
        stated.to_string()
    };
    (!bucket.is_empty() && !key.is_empty()).then_some((bucket, key))
}

impl CrawlPlan {
    /// Every DISTINCT event queue this crawl consumes, in the order its targets name them: the
    /// `EventQueueArn` of each Amazon S3 target that carries one.
    ///
    /// The dead-letter queue beside it is not one of them, for the reason the module docs give.
    /// Deduplicated, because one queue named by two targets is one queue to drain.
    #[must_use]
    pub fn event_queues(&self) -> Vec<String> {
        let mut queues: Vec<String> = Vec::new();
        for target in &self.s3_targets {
            let Some(queue) = target
                .event_queue_arn
                .as_deref()
                .map(str::trim)
                .filter(|queue| !queue.is_empty())
            else {
                continue;
            };
            if !queues.iter().any(|held| held == queue) {
                queues.push(queue.to_string());
            }
        }
        queues
    }
}
