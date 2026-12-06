// SPDX-License-Identifier: CC0-1.0

//! The DELIVERY half of a cache's events: the Amazon SNS topic a cache cluster's
//! notification configuration names, and the publish every event this service
//! records about that cluster — or about the replication group it belongs to —
//! owes that topic while the configuration is active.
//!
//! `NotificationConfiguration` is "a notification topic and its status.
//! Notification topics are used for publishing ElastiCache events to subscribers
//! using Amazon Simple Notification Service (SNS)", and
//! `NotificationTopicStatus` adds that "notifications are sent only if the status
//! is `active`". So a cluster configured with a topic has every event this
//! service records about it published to that topic, and a client subscribed to
//! the topic learns what happened without reading [`super::EventRecord`] through
//! `DescribeEvents`.
//!
//! The delivery is REAL: the publish is an `SNS:Publish` into the emulated Amazon
//! SNS over the in-process callback, so a queue subscribed to the topic receives
//! the notification through Amazon SNS's own fan-out. Nothing here opens a socket
//! or writes to a subscriber directly — the ARN a caller supplied is not a URL
//! this code dials, it is a topic the publish is routed to INSIDE this process,
//! so the topic has to be one this emulator itself holds or Amazon SNS answers
//! that it does not exist.
//!
//! It is also ASYNCHRONOUS, the way the real service's is: the call that records
//! the event queues the notification it owes ([`ClusterNotification`]) and the
//! publishes are made once the store's lock is released, from
//! [`deliver_cluster_notifications`] — which every call this service serves runs
//! (see `crate::service::query_error_envelope`). A completion the CLOCK owes is
//! published when it falls due ([`publish_when_due`]), because the client these
//! notifications exist for waits on its subscriber rather than calling this
//! service again.
//!
//! That waiting is ONE task per store, however many calls are in flight: every
//! call owes the same work — publish what this store's clock makes due — so a
//! call that finds the watcher already running adds nothing and starts nothing
//! ([`NotifierClaim`]). The delivery therefore does not depend on how busy the
//! service is: no request ever has to leave the completion it just started to
//! whichever call happens to read the cluster next, which for a client that
//! waits on its subscriber would be no call at all.
//!
//! Split out of [`super`], which holds the clusters and the event log the
//! notifications are about.

use super::*;

/// The service namespace of the topic a notification is published to: the ARN
/// field [`topic_region`] holds a configured topic to, and the endpoint prefix
/// the in-process publish is addressed at.
pub const SNS_ARN_VENDOR: &str = "sns";

/// The first word of every published ElastiCache event name: the names are
/// spelled `ElastiCache:<Event>`, which is the form the service's published
/// event list uses and the key a notification's document carries.
pub const EVENT_PREFIX: &str = "ElastiCache:";

/// The event the completion of a cluster's provisioning raises.
///
/// This and the names below are the ElastiCache event list's own entries for the
/// cluster-level occurrences this emulator materialises; each is spelled with
/// [`EVENT_PREFIX`], and the value one occurrence carries is the cluster the
/// event happened to.
pub const EVENT_CACHE_CLUSTER_PROVISIONING_COMPLETE: &str =
    "ElastiCache:CacheClusterProvisioningComplete";

/// The event the completion of a `RebootCacheCluster` raises: "one or more cache
/// nodes of a cluster have been rebooted".
pub const EVENT_CACHE_NODES_REBOOTED: &str = "ElastiCache:CacheNodesRebooted";

/// The event the completion of a modify that ADDS cache nodes raises.
pub const EVENT_ADD_CACHE_NODE_COMPLETE: &str = "ElastiCache:AddCacheNodeComplete";

/// The event the completion of a modify that REMOVES cache nodes raises.
pub const EVENT_REMOVE_CACHE_NODE_COMPLETE: &str = "ElastiCache:RemoveCacheNodeComplete";

/// The event the completion of a modify that moves the cluster onto another cache
/// node type raises — the scaling of a cluster.
pub const EVENT_CACHE_CLUSTER_SCALING_COMPLETE: &str = "ElastiCache:CacheClusterScalingComplete";

/// The event a change to the parameters a cluster runs raises.
pub const EVENT_CACHE_CLUSTER_PARAMETERS_CHANGED: &str = "ElastiCache:CacheClusterParametersChanged";

/// The event a change to the security groups a cluster is attached to raises.
pub const EVENT_CACHE_CLUSTER_SECURITY_GROUP_MODIFIED: &str =
    "ElastiCache:CacheClusterSecurityGroupModified";

/// The event a cluster's deletion raises.
pub const EVENT_DELETE_CACHE_CLUSTER_COMPLETE: &str = "ElastiCache:DeleteCacheClusterComplete";

/// The event the completion of a snapshot of a cluster raises.
pub const EVENT_SNAPSHOT_COMPLETE: &str = "ElastiCache:SnapshotComplete";

/// The event the completion of a replication group's provisioning raises — the
/// group-level counterpart of [`EVENT_CACHE_CLUSTER_PROVISIONING_COMPLETE`].
///
/// A replication group holds no notification configuration of its own: the
/// configuration `CreateReplicationGroup$NotificationTopicArn` asks for is the
/// one its MEMBER CLUSTERS carry and report, so the group's own events go to the
/// topic those members name ([`notified_group_topics`]).
pub const EVENT_CREATE_REPLICATION_GROUP_COMPLETE: &str =
    "ElastiCache:CreateReplicationGroupComplete";

/// The event the completion of a failover of one of a group's shards raises: the
/// node replacement a `TestFailover` begins, whose completion that operation
/// documents as one of the events it leaves behind.
pub const EVENT_FAILOVER_COMPLETE: &str = "ElastiCache:FailoverComplete";

/// How many notifications one store holds waiting to be published.
///
/// A bound on what one client's calls can queue: the queue is drained by every
/// call this service serves, so it is normally only as long as one request's own
/// events. This is the backstop for a store nothing drains, and the OLDEST
/// notification is dropped rather than the newest, so a queue at the bound still
/// delivers what just happened.
const MAX_PENDING_NOTIFICATIONS: usize = 500;

/// How many notifications are taken off the queue at a time. Each publish is an
/// in-process call into Amazon SNS that fans out again to the topic's
/// subscribers, so the work started between two looks at the queue is capped: a
/// request publishes one such batch and leaves the rest to the watcher, which
/// takes batch after batch until the queue is empty.
const NOTIFICATION_BATCH: usize = 50;

/// One notification a recorded cluster event owes, waiting to be published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClusterNotification {
    /// The topic the cluster's `NotificationConfiguration$TopicArn` named.
    pub topic_arn: String,
    /// The document published onto it; see [`notification_document`].
    pub message: String,
}

/// The Region of the Amazon SNS topic `arn` names, or `None` when it names no
/// topic of that service.
///
/// A caller-supplied ARN's Region ends up in the authority of the endpoint the
/// in-process publish is addressed at, so it is read as a Region LABEL through
/// the one place this tree states that grammar
/// (`service_common::arn::region_of`): the only thing an ARN can decide is which
/// Region of this emulator the publish is made in, never what that address is.
pub fn topic_region(arn: &str) -> Option<&str> {
    ::service_common::arn::region_of(arn, SNS_ARN_VENDOR)
}

/// The document a subscriber receives for one cluster event: the published event
/// name keyed to the cluster it happened to.
///
/// The model declares no shape for the notification, so the two parts are the
/// ones the published event list fixes — the `ElastiCache:<Event>` name — and the
/// one the occurrence supplies: the identifier of the cluster the event is about.
pub fn notification_document(event: &str, cache_cluster_id: &str) -> String {
    ::serde_json::json!({ event: cache_cluster_id }).to_string()
}

impl ComAmazonawsElasticacheAmazonelasticachev9State {
    /// Record one cache-cluster event: the entry `DescribeEvents` reports, and —
    /// while the cluster's notification configuration is active — the
    /// notification its topic is owed.
    ///
    /// The ONE place a cluster event becomes real, so no path can record an event
    /// a configured topic is never told about. `event` is the published
    /// `ElastiCache:<Event>` name of the occurrence, or `None` for an occurrence
    /// this service records in its log but the published event list names no
    /// event for (the start of a change, as opposed to its completion).
    pub fn record_cluster_event(
        &mut self,
        cache_cluster_id: &str,
        event: Option<&str>,
        message: impl Into<String>,
        at: SystemTime,
    ) {
        self.record_event(SOURCE_TYPE_CACHE_CLUSTER, cache_cluster_id, message, at);
        if let Some(event) = event {
            self.queue_cluster_notification(cache_cluster_id, event);
        }
    }

    /// Queue the notification the cluster `cache_cluster_id`'s topic is owed for
    /// `event`, if that cluster has a topic configured and ACTIVE.
    ///
    /// "Notifications are sent only if the status is `active`": a cluster whose
    /// notification configuration is `inactive` keeps the binding and is told
    /// nothing, and a cluster with no configuration has nowhere to be told.
    pub fn queue_cluster_notification(&mut self, cache_cluster_id: &str, event: &str) {
        let Some(cluster) = self.cache_clusters.get(cache_cluster_id) else {
            return;
        };
        if cluster.notification_topic_status != NOTIFICATION_STATUS_ACTIVE {
            return;
        }
        let Some(topic_arn) = cluster.notification_topic_arn.clone() else {
            return;
        };
        // A value that is not the ARN of an SNS topic in a Region names nothing
        // this emulator can publish to, so it is skipped here rather than
        // attempted.
        if topic_region(&topic_arn).is_none() {
            return;
        }
        let message = notification_document(event, &cluster.cache_cluster_id);
        self.push_cluster_notification(ClusterNotification { topic_arn, message });
    }

    /// Queue the notification the replication group `replication_group_id`'s
    /// topic is owed for `event`, once per topic its ACTIVE configuration names.
    ///
    /// The same rule as [`Self::queue_cluster_notification`], for the other
    /// resource whose events this service records under a source type of its own:
    /// a group's configuration is the one its member clusters carry, so the gate
    /// is read off them ([`Self::notified_group_topics`]) and the document names
    /// the GROUP the event happened to.
    pub fn queue_replication_group_notification(&mut self, replication_group_id: &str, event: &str) {
        let Some(group) = self.replication_groups.get(replication_group_id) else {
            return;
        };
        let named = group.replication_group_id.clone();
        for topic_arn in self.notified_group_topics(replication_group_id) {
            let message = notification_document(event, &named);
            self.push_cluster_notification(ClusterNotification { topic_arn, message });
        }
    }

    /// The topics the events of the replication group `replication_group_id` are
    /// published to: the ACTIVE configurations its member clusters carry, each
    /// named once however many members name it.
    ///
    /// Empty for a group no member of which has a topic configured and active —
    /// which is a group with nowhere to be told, exactly as for a cluster.
    pub fn notified_group_topics(&self, replication_group_id: &str) -> Vec<String> {
        let Some(group) = self.replication_groups.get(replication_group_id) else {
            return Vec::new();
        };
        let mut topics: Vec<String> = Vec::new();
        for member in group.member_clusters() {
            let Some(cluster) = self.cache_clusters.get(&member) else {
                continue;
            };
            if cluster.notification_topic_status != NOTIFICATION_STATUS_ACTIVE {
                continue;
            }
            let Some(topic_arn) = cluster.notification_topic_arn.as_deref() else {
                continue;
            };
            // As in [`Self::queue_cluster_notification`]: a value that is not the
            // ARN of an SNS topic in a Region names nothing this emulator can
            // publish to.
            if topic_region(topic_arn).is_none() {
                continue;
            }
            if !topics.iter().any(|held| held == topic_arn) {
                topics.push(topic_arn.to_string());
            }
        }
        topics
    }

    /// Queue `notification`, holding the queue to [`MAX_PENDING_NOTIFICATIONS`].
    fn push_cluster_notification(&mut self, notification: ClusterNotification) {
        if self.pending_cluster_notifications.len() >= MAX_PENDING_NOTIFICATIONS {
            // The oldest is dropped, so a queue at its bound still carries the
            // event that just happened.
            ::tracing::warn!(
                topic = %notification.topic_arn,
                "this store holds as many unpublished cluster notifications as it keeps, so the \
                 oldest is dropped",
            );
            self.pending_cluster_notifications.remove(0);
        }
        self.pending_cluster_notifications.push(notification);
    }

    /// Take at most `limit` notifications off the queue, oldest first.
    ///
    /// Taken, not read: a notification this hands back is gone from the queue, so
    /// no later call publishes it a second time.
    fn take_pending_notifications(&mut self, limit: usize) -> Vec<ClusterNotification> {
        let taken = limit.min(self.pending_cluster_notifications.len());
        self.pending_cluster_notifications.drain(..taken).collect()
    }

    /// When the next completion a resource's ACTIVE notification configuration is
    /// told about falls due, or `None` when nothing of this store is waiting on
    /// one.
    ///
    /// What [`publish_when_due`]'s watcher waits for, and — because it is read
    /// under the same lock that gives the watch back — what decides whether that
    /// watcher is still needed. Both resources whose events carry a notification
    /// are weighed: a cluster's own completion, and the completion of work on a
    /// replication group, whose configuration its members carry.
    pub fn next_notified_completion(&self) -> Option<SystemTime> {
        let clusters = self
            .cache_clusters
            .values()
            .filter(|cluster| {
                cluster.pending_event.is_some()
                    && cluster.notification_topic_status == NOTIFICATION_STATUS_ACTIVE
                    && cluster
                        .notification_topic_arn
                        .as_deref()
                        .is_some_and(|arn| topic_region(arn).is_some())
            })
            .filter_map(|cluster| cluster.pending_status.as_ref().map(|pending| pending.due));
        let groups = self
            .replication_groups
            .values()
            .filter(|group| {
                group.pending_event.is_some()
                    && !self
                        .notified_group_topics(&group.replication_group_id)
                        .is_empty()
            })
            .filter_map(|group| group.pending_status.as_ref().map(|pending| pending.due));
        clusters.chain(groups).min()
    }
}

/// Publish the notifications this store's clusters owe, and arrange for the ones
/// a clock-owed completion will raise.
///
/// Every operation this service serves calls this once it has answered (see
/// `crate::service::query_error_envelope`), so an event is delivered by the same
/// call that recorded it.
///
/// The store's lock is taken for the take alone and NEVER held across an await:
/// each publish is an in-process call into Amazon SNS, which must not run under
/// this service's lock.
///
/// A publish Amazon SNS refuses — most often a topic that does not exist, or one
/// no SNS is mounted to hold — is LOGGED, not raised: ElastiCache does not fail a
/// control-plane call because a notification could not be delivered, and this
/// runs after the response has been rendered, so it cannot change what the call
/// answered. Nothing is requeued: delivery is at-most-once.
pub async fn deliver_cluster_notifications<Eng: Send + Sync + 'static>(
    engine: &::std::sync::Arc<Eng>,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) {
    let Some(state) = service_state(&**engine) else {
        // No store: the handler that answered this request has already reported
        // the store's absence with its own modelled fault.
        return;
    };
    let owed = state.lock().take_pending_notifications(NOTIFICATION_BATCH);
    publish(ctx.callback(), &owed).await;
    // The completion the clock still owes a configured cluster is published when
    // it falls due, rather than when somebody next calls; see
    // [`publish_when_due`]. The watcher it needs holds the STORE, not this
    // engine, so nothing of this request is carried into it.
    publish_when_due(&**engine, ctx.callback().clone());
}

/// Publish `notifications`, each to the topic it names.
///
/// The client is built once per Region and reused, so a set of notifications
/// spanning one Region builds one client.
async fn publish(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    notifications: &[ClusterNotification],
) {
    let mut client: Option<(String, ::aws_sdk_sns::Client)> = None;
    for notification in notifications {
        // Re-read from the ARN rather than carried beside it, so the Region a
        // publish is addressed in is always one that came out of the ARN.
        let Some(region) = topic_region(&notification.topic_arn) else {
            continue;
        };
        if client
            .as_ref()
            .is_none_or(|(held, _)| held.as_str() != region)
        {
            client = Some((region.to_string(), sns_client(callback, region)));
        }
        let Some((_, sns)) = client.as_ref() else {
            continue;
        };
        let published = sns
            .publish()
            .topic_arn(&notification.topic_arn)
            .message(&notification.message)
            .send()
            .await;
        if let Err(failure) = published {
            ::tracing::warn!(
                topic = %notification.topic_arn,
                detail = %::aws_smithy_types::error::display::DisplayErrorContext(&failure),
                "a cluster event could not be published to the cluster's notification topic",
            );
        }
    }
}

/// How long past the due instant the task below settles, so the completion is
/// already due when it takes the lock rather than a millisecond short of it.
const SETTLE_SLACK: Duration = Duration::from_millis(50);

/// The longest the watcher below waits before looking at the store again.
///
/// It waits for the due instant the store put on the earliest completion it owes,
/// but never in one stretch: a completion raised while it waits — and the work
/// one call starts while another is still going on is ordinary — is then seen
/// when IT falls due, whatever order the two due instants are in.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(250);

/// Materialise the completions the clock owes this store's configured clusters as
/// they fall due, and publish what each of them raised.
///
/// Returns at once: the waiting runs in a task of its own, because the call that
/// started the work (a create, a reboot, an immediate modify, a snapshot) has to
/// answer while that work is still going on. It exists for the client driven by
/// these NOTIFICATIONS — such a client waits on its subscriber rather than
/// calling this service again, so without it the completion's notification would
/// wait for a status read that never comes.
///
/// It materialises exactly the transitions the clock has already made due,
/// through the same one settle path a status read uses, so what this writes is
/// what a read at the same instant would have written; a completion a reader
/// already settled leaves nothing to publish, because the queue is TAKEN and each
/// notification is therefore published exactly once whichever got there first.
///
/// The work is bounded by the store itself rather than by a ceiling on requests:
/// ONE watcher per store ([`NotifierClaim`]) covers every completion that store
/// owes, it waits only for due instants the store put on those completions —
/// never a duration a request chose, and never in one stretch longer than
/// [`LOOK_AGAIN_AFTER`], so a completion raised while it waits is published when
/// that one falls due — and it ends as soon as the store owes nothing. So a call
/// made while the watcher runs starts no second task, and no call is ever left
/// having to hope that somebody reads the cluster later.
fn publish_when_due<Eng: Send + Sync + 'static>(
    engine: &Eng,
    callback: ::smithy_server_runtime::EmbeddedEmulator,
) {
    // Either nothing is owed to a topic — which is every store with no cluster
    // waiting on a completion its configuration is told about — or the watcher
    // already running owes exactly this work: no task either way.
    let Some(mut watching) = NotifierClaim::claim(engine) else {
        return;
    };
    ::tokio::spawn(async move {
        let mut settled_at: Option<SystemTime> = None;
        while let Some(due) = watching.next_completion() {
            // A completion the settle at its own due instant did not clear is
            // left to the next call that reads the cluster: the watcher only ever
            // moves forward, so it cannot spin on one of them.
            if settled_at.is_some_and(|last| due <= last) {
                break;
            }
            let waiting = due.duration_since(SystemTime::now()).unwrap_or_default();
            if waiting > Duration::ZERO {
                // Not due yet: wait, in slices, and look at the store again —
                // which is what picks up a completion raised meanwhile.
                ::tokio::time::sleep(
                    waiting
                        .min(LOOK_AGAIN_AFTER)
                        .saturating_add(SETTLE_SLACK),
                )
                .await;
                continue;
            }
            settled_at = Some(due);
            // Everything that fell due is published, a bounded batch at a time,
            // so a completion is not left undelivered because many fell due
            // together.
            let mut owed = watching.settle_and_take();
            while !owed.is_empty() {
                publish(&callback, &owed).await;
                owed = watching.take_owed();
            }
        }
    });
}

/// The ONE watch over a store's clock-owed completions, held for as long as the
/// task that took it runs.
///
/// Why one: every call this service serves owes the same work — publish what this
/// store's clock makes due — so a second watcher would wait for the same instants
/// and find the queue already taken. Holding it in the STORE rather than in a
/// count of tasks is what makes the delivery independent of how many requests are
/// in flight.
struct NotifierClaim {
    /// The store being watched, reached the way every handler reaches it.
    state: ::engine::ServiceState<ComAmazonawsElasticacheAmazonelasticachev9State>,
    /// Whether this claim still has the watch to give back.
    held: bool,
}

impl NotifierClaim {
    /// Take the watch over `engine`'s store, or `None` when the store owes no
    /// completion a configured topic is told about, or another task is already
    /// watching it.
    ///
    /// The look and the take are ONE critical section, so two calls cannot both
    /// become the watcher.
    fn claim<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<Self> {
        // No store: the handler that answered this request has already reported
        // the store's absence with its own modelled fault.
        let state = service_state(engine)?;
        {
            let mut store = state.lock();
            if store.cluster_notifier_in_flight || store.next_notified_completion().is_none() {
                return None;
            }
            store.cluster_notifier_in_flight = true;
        }
        Some(Self { state, held: true })
    }

    /// When the next completion the watched store owes a configured topic falls
    /// due, or `None` — in which case the watch is GIVEN BACK here, under the
    /// same lock that read the store, so a completion created after this cannot
    /// find a watcher that was about to stop.
    fn next_completion(&mut self) -> Option<SystemTime> {
        let mut store = self.state.lock();
        match store.next_notified_completion() {
            Some(due) => Some(due),
            None => {
                store.cluster_notifier_in_flight = false;
                self.held = false;
                None
            }
        }
    }

    /// Materialise what the clock has made due and take the first batch of the
    /// notifications that raised, oldest first.
    ///
    /// The lock is taken for this alone and NEVER held across the publish, which
    /// is an in-process call into Amazon SNS.
    fn settle_and_take(&self) -> Vec<ClusterNotification> {
        let mut store = self.state.lock();
        store.settle_all(SystemTime::now());
        store.take_pending_notifications(NOTIFICATION_BATCH)
    }

    /// Take the next batch of notifications the watched store owes, settling
    /// nothing: what the batch before it left behind.
    fn take_owed(&self) -> Vec<ClusterNotification> {
        self.state.lock().take_pending_notifications(NOTIFICATION_BATCH)
    }
}

impl Drop for NotifierClaim {
    /// Give the watch back however the task ended, so a task that stopped early —
    /// or panicked — cannot leave a store nothing watches.
    fn drop(&mut self) {
        if self.held {
            self.state.lock().cluster_notifier_in_flight = false;
        }
    }
}

/// The Amazon SNS client a notification is published through: the IN-PROCESS
/// callback into this same emulator.
///
/// Nothing here opens a socket or leaves the host: the callback is the
/// framework's seam for calling another emulated service, and the `http_client`
/// it hands over dispatches the request inside this process to whichever mounted
/// service claims it. The `endpoint_url` below is therefore an ADDRESS the
/// in-process router reads, never a host any resolver looks up, and `region` is
/// the label [`topic_region`] read out of the topic's own ARN, so a caller cannot
/// steer that authority.
///
/// The credentials are the emulator's own root credentials, which only sign this
/// operation's in-process calls; they are never put in a response or a log.
fn sns_client(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
) -> ::aws_sdk_sns::Client {
    let config = ::aws_sdk_sns::Config::builder()
        .behavior_version(::aws_sdk_sns::config::BehaviorVersion::latest())
        .http_client(callback.http_client())
        .credentials_provider(callback.aws_credentials_provider())
        .region(::aws_sdk_sns::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://{SNS_ARN_VENDOR}.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or
        // watch for a stalled stream, and each of those would need a sleep
        // implementation this client is not given. The same goes for caching the
        // identity: the credentials are handed over directly.
        .retry_config(::aws_sdk_sns::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_sns::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_sns::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_sns::config::StalledStreamProtectionConfig::disabled())
        .build();
    ::aws_sdk_sns::Client::from_conf(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every published event name this service raises, for the tables below.
    const EVENTS: [&str; 11] = [
        EVENT_CACHE_CLUSTER_PROVISIONING_COMPLETE,
        EVENT_CACHE_NODES_REBOOTED,
        EVENT_ADD_CACHE_NODE_COMPLETE,
        EVENT_REMOVE_CACHE_NODE_COMPLETE,
        EVENT_CACHE_CLUSTER_SCALING_COMPLETE,
        EVENT_CACHE_CLUSTER_PARAMETERS_CHANGED,
        EVENT_CACHE_CLUSTER_SECURITY_GROUP_MODIFIED,
        EVENT_DELETE_CACHE_CLUSTER_COMPLETE,
        EVENT_SNAPSHOT_COMPLETE,
        EVENT_CREATE_REPLICATION_GROUP_COMPLETE,
        EVENT_FAILOVER_COMPLETE,
    ];

    /// The document names the event and the cluster it happened to, for every
    /// event this service raises and whatever the cluster is called.
    #[test]
    fn a_document_names_its_event_and_its_cluster() {
        for event in EVENTS {
            assert!(
                event.starts_with(EVENT_PREFIX),
                "case {event:?}: expected a published name spelled {EVENT_PREFIX}<Event>"
            );
            for cluster in ["c", "my-cluster", "cluster-with-a-rather-long-identifier-0001"] {
                let document = notification_document(event, cluster);
                let parsed: ::serde_json::Value =
                    ::serde_json::from_str(&document).unwrap_or_else(|error| {
                        panic!("case {event:?}/{cluster:?}: expected JSON, got {document:?}: {error}")
                    });
                let named = parsed.get(event).and_then(::serde_json::Value::as_str);
                assert_eq!(
                    named,
                    Some(cluster),
                    "case {event:?}/{cluster:?}: expected the event keyed to the cluster, got \
                     {document:?}"
                );
            }
        }
    }

    /// Which values name a topic a publish can be addressed to: an SNS topic ARN
    /// whose Region field is a Region label, and nothing else.
    #[test]
    fn only_an_sns_topic_arn_names_somewhere_to_publish() {
        // (case, value, the Region it names)
        let rows: [(&str, &str, Option<&str>); 7] = [
            (
                "a topic in us-east-1",
                "arn:aws:sns:us-east-1:000000000000:cluster-events",
                Some("us-east-1"),
            ),
            (
                "a topic in another Region",
                "arn:aws:sns:eu-west-3:000000000000:cluster-events",
                Some("eu-west-3"),
            ),
            (
                "a topic in another partition",
                "arn:aws-cn:sns:cn-north-1:000000000000:cluster-events",
                Some("cn-north-1"),
            ),
            (
                "a queue, not a topic",
                "arn:aws:sqs:us-east-1:000000000000:cluster-events",
                None,
            ),
            (
                "a Region field that is not a label",
                "arn:aws:sns:us-east-1/../x:000000000000:cluster-events",
                None,
            ),
            ("no Region at all", "arn:aws:sns::000000000000:topic", None),
            ("not an ARN", "cluster-events", None),
        ];
        for (case, value, expected) in rows {
            assert_eq!(
                topic_region(value),
                expected,
                "case {case:?}: expected {expected:?} for {value:?}"
            );
        }
    }
}
