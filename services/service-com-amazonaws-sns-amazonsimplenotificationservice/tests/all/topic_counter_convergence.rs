// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the CONVERGENCE of a topic's three subscription counters: a client
//! that unsubscribes and then polls `GetTopicAttributes` reaches a consistent view of the
//! topic's subscription state.
//!
//! RULE: `SubscriptionsConfirmed`, `SubscriptionsPending` and `SubscriptionsDeleted` are
//! read-time counts of ONE topic's subscription state, so every change a call makes to that
//! state is reported by them within a span a polling client converges on — the confirmed and
//! pending counts as part of the call, the deleted count no later than the span this service
//! lags it by. A counter a client cannot reach inside a bounded poll is not a count of the
//! topic's state at all.
//!
//! The rows are the shared table (`super::subscription_counters::rows`), which differs along
//! what the rule generalises over: how many subscriptions the topic holds, how many of them
//! are confirmed on subscribe (an `sqs` endpoint) against awaiting confirmation (an `email`
//! endpoint), and how many of the confirmed ones are unsubscribed. The row that unsubscribes
//! nothing has no deletion to converge on, so this suite leaves it to
//! `subscription_deletion_counter`, which asserts the topic counts none.
//!
//! Every call goes over the wire through the router the emulator serves in production, and
//! nothing here reaches into the store: the counters are read the only way a client reads
//! them. The waits are poll loops over the CONDITION each case names, bounded by a deadline
//! far above the span the service lags the deleted count by, so the suite says nothing about
//! how fast this host runs.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::subscription_counters::{counters, rows, subscribe};
use super::topics_subscriptions_publish::Sns;

/// How long a case keeps looking for the counter to take a deletion up: far above the span
/// the service lags the count by, so a loaded host only makes the loop go round again.
const CONVERGENCE_DEADLINE: Duration = Duration::from_secs(60);

/// How long a case waits before looking at the counters again.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// A topic whose subscribes and unsubscribes a row has already performed, waiting for its
/// deleted count to take those deletions up.
struct Unsubscribed {
    case: &'static str,
    arn: String,
    /// One subscription ARN the row removed.
    removed: String,
    confirmed_left: u64,
    pending_left: u64,
    deletions: u64,
}

/// Look at `topic`'s counters until its deleted count has taken `deletions` up, the way a
/// client that unsubscribed and wants the deletion accounted for looks.
async fn poll_until_counted(
    sns: &Sns,
    case: &str,
    topic: &str,
    deletions: u64,
) -> HashMap<&'static str, u64> {
    let deadline = Instant::now() + CONVERGENCE_DEADLINE;
    let mut seen = counters(sns, case, topic).await;
    while seen["SubscriptionsDeleted"] < deletions {
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected SubscriptionsDeleted to reach {deletions} within a \
             client's poll, got {seen:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
        seen = counters(sns, case, topic).await;
    }
    seen
}

#[tokio::test]
async fn the_deleted_count_follows_an_unsubscribe_within_a_clients_poll() {
    let sns = Sns::new();

    // Every row's calls first, so the rows wait out ONE span between them rather than one
    // each.
    let mut waiting: Vec<Unsubscribed> = Vec::new();
    for row in rows() {
        if row.unsubscribed == 0 {
            continue;
        }
        let case = row.case;
        let topic = sns.topic(row.topic).await;

        let fresh = counters(&sns, case, &topic).await;
        for (name, count) in &fresh {
            assert_eq!(
                *count, 0,
                "case {case:?}: a fresh topic counts no {name}, got {count}"
            );
        }

        let mut confirmed = Vec::new();
        for index in 0..row.confirmed {
            confirmed.push(subscribe(&sns, case, &topic, "sqs", &row.queue(index)).await);
        }
        for index in 0..row.pending {
            subscribe(&sns, case, &topic, "email", &row.address(index)).await;
        }

        let subscribed = counters(&sns, case, &topic).await;
        assert_eq!(
            (
                subscribed["SubscriptionsConfirmed"],
                subscribed["SubscriptionsPending"]
            ),
            (row.confirmed as u64, row.pending as u64),
            "case {case:?}: a subscribe is counted as part of the call, got {subscribed:?}"
        );

        for arn in confirmed.iter().take(row.unsubscribed) {
            let answer = sns.call("Unsubscribe", &[("SubscriptionArn", arn)]).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: Unsubscribe expected 200, got {} / {}",
                answer.status, answer.body
            );
        }

        waiting.push(Unsubscribed {
            case,
            arn: topic,
            removed: confirmed[0].clone(),
            confirmed_left: row.confirmed_left(),
            pending_left: row.pending as u64,
            deletions: row.unsubscribed as u64,
        });
    }

    for topic in &waiting {
        let case = topic.case;

        // The removed subscription is gone from the store the counters are read from.
        let answer = sns
            .call(
                "GetSubscriptionAttributes",
                &[("SubscriptionArn", &topic.removed)],
            )
            .await;
        assert_eq!(
            answer.status, 404,
            "case {case:?}: a removed subscription must not be readable, got {} / {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.code(),
            "NotFound",
            "case {case:?}: expected NotFound, got {}",
            answer.body
        );
        assert_eq!(
            answer.element("Message").unwrap_or_default(),
            "Subscription does not exist",
            "case {case:?}: expected SNS's own sentence, got {}",
            answer.body
        );

        // A client's poll: look again until the deleted count has taken every deletion
        // up, which is what makes the three counters one consistent view of the topic.
        let seen = poll_until_counted(&sns, case, &topic.arn, topic.deletions).await;

        // What it converged on is the topic's whole subscription state: the deletions
        // counted exactly once, beside the subscriptions that are still there.
        assert_eq!(
            (
                seen["SubscriptionsDeleted"],
                seen["SubscriptionsConfirmed"],
                seen["SubscriptionsPending"]
            ),
            (topic.deletions, topic.confirmed_left, topic.pending_left),
            "case {case:?}: the three counters must agree on the topic's subscriptions, \
             got {seen:?}"
        );

        // And the converged count stands: reading it again neither advances it nor loses
        // it.
        let again = counters(&sns, case, &topic.arn).await;
        assert_eq!(
            again, seen,
            "case {case:?}: reading the counters must not change them, got {again:?}"
        );
    }
}

#[tokio::test]
async fn a_deletion_is_counted_against_its_own_topic_only() {
    // One topic's unsubscribe is no other topic's deletion: the count follows the
    // subscriptions of the topic it is read from. The untouched topic is read AFTER the
    // deletion has been counted on the topic that owns it, so the assertion waits on the
    // condition rather than on the clock.
    let case = "two topics, one unsubscribe";
    let sns = Sns::new();
    let removed_from = sns.topic("converge-owner").await;
    let untouched = sns.topic("converge-bystander").await;
    let arn = subscribe(
        &sns,
        case,
        &removed_from,
        "sqs",
        "arn:aws:sqs:us-east-1:000000000000:converge-owner",
    )
    .await;
    subscribe(
        &sns,
        case,
        &untouched,
        "sqs",
        "arn:aws:sqs:us-east-1:000000000000:converge-bystander",
    )
    .await;
    let answer = sns.call("Unsubscribe", &[("SubscriptionArn", &arn)]).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: Unsubscribe expected 200, got {} / {}",
        answer.status, answer.body
    );

    let owner = poll_until_counted(&sns, case, &removed_from, 1).await;
    assert_eq!(
        owner["SubscriptionsDeleted"], 1,
        "case {case:?}: the one deletion is counted once, got {owner:?}"
    );

    let bystander = counters(&sns, case, &untouched).await;
    assert_eq!(
        (
            bystander["SubscriptionsDeleted"],
            bystander["SubscriptionsConfirmed"]
        ),
        (0, 1),
        "case {case:?}: a topic nothing was unsubscribed from counts no deletion, got \
         {bystander:?}"
    );
}
