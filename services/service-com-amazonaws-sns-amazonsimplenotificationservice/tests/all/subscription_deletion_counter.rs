// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the deletion half of a topic's subscription counters: WHAT
//! `SubscriptionsDeleted` counts, and for how long.
//!
//! RULE: the three computed counters a topic reports are a CENSUS of its own subscriptions
//! — the ones awaiting confirmation, the ones confirmed, and the ones a delete has removed
//! whose deletion has not settled yet — computed from the subscription store and the clock
//! alone, never a tally of the calls the topic has ever seen. `SubscriptionsConfirmed` and
//! `SubscriptionsPending` follow a subscribe or an unsubscribe at once; `SubscriptionsDeleted`
//! counts one removed subscription per `Unsubscribe` that removed one and never more, and
//! counts NONE once those deletions have settled (`state::SUBSCRIPTION_DELETION_SETTLES_AFTER`)
//! — so a topic that holds no subscription reports 0 for every one of the three.
//!
//! The rows are the shared table (`super::subscription_counters::rows`), which differs along
//! what the rule generalises over: how many subscriptions a topic holds, how many of them
//! are unsubscribed, and whether the ones left behind are confirmed (an `sqs` endpoint,
//! which SNS confirms itself) or awaiting confirmation (an `email` endpoint, which it does
//! not).
//!
//! Every call goes over the wire through the router the emulator serves in production.
//! Nothing here waits a span out: the settling is a change the CLOCK owes, so each case
//! reads the instants the topic holds its unsettled deletions at and moves them into the
//! past, which is what the clock would have done — so the suite says nothing about how fast
//! this host runs.

use std::time::SystemTime;

use service_com_amazonaws_sns_amazonsimplenotificationservice::state::SUBSCRIPTION_DELETION_SETTLES_AFTER;

use super::subscription_counters::{counter, counters, rows, subscribe, COUNTER_NAMES};
use super::topics_subscriptions_publish::Sns;

/// How many times a case reads the counters again while asserting the deleted census never
/// counts more than the deletions performed: a client's convergence loop over the counters.
const CONVERGENCE_READS: usize = 5;

/// The instants `topic` holds its unsettled deletions at, read out of the store the
/// counters are computed from.
fn unsettled_deletions(sns: &Sns, case: &str, topic: &str) -> Vec<SystemTime> {
    let store = sns.state();
    let store = store.lock();
    store
        .topics
        .get(topic)
        .map(|held| held.subscriptions_deleting.clone())
        .unwrap_or_else(|| panic!("case {case:?}: the topic must be held"))
}

#[tokio::test]
async fn subscriptions_deleted_counts_the_unsettled_deletions_and_then_none() {
    for row in rows() {
        let case = row.case;
        let sns = Sns::new();
        let topic = sns.topic(row.topic).await;

        // A fresh topic counts nothing at all.
        let fresh = counters(&sns, case, &topic).await;
        for name in COUNTER_NAMES {
            assert_eq!(
                fresh[name], 0,
                "case {case:?}: a fresh topic reports no {name}, got {}",
                fresh[name]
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
                subscribed["SubscriptionsPending"],
                subscribed["SubscriptionsDeleted"]
            ),
            (row.confirmed as u64, row.pending as u64, 0),
            "case {case:?}: the subscribe counters follow the store at once, got \
             {subscribed:?}"
        );

        for arn in confirmed.iter().take(row.unsubscribed) {
            let answer = sns.call("Unsubscribe", &[("SubscriptionArn", arn)]).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: Unsubscribe expected 200, got {} / {}",
                answer.status, answer.body
            );
        }

        // The confirmed and pending counts follow the unsubscribe at once.
        let after = counters(&sns, case, &topic).await;
        assert_eq!(
            after["SubscriptionsConfirmed"],
            row.confirmed_left(),
            "case {case:?}: a removed subscription stops being counted at once, got {after:?}"
        );
        assert_eq!(
            after["SubscriptionsPending"], row.pending as u64,
            "case {case:?}: an unsubscribe of a confirmed endpoint leaves the pending count \
             alone, got {after:?}"
        );

        // The deleted census is a function of the store and the clock alone: it never
        // counts more removals than were performed, however many times a client reads it.
        for read in 0..CONVERGENCE_READS {
            let seen = counter(&sns, case, &topic, "SubscriptionsDeleted").await;
            assert!(
                seen <= row.unsubscribed as u64,
                "case {case:?} (read {read}): the deleted census never counts more \
                 removals than the unsubscribes performed, got {seen}"
            );
        }

        // One removed subscription per `Unsubscribe` that removed one is held against the
        // instant its deletion settles at, and none is held past the span this service
        // settles a deletion after — the bound that makes the census one a polling client
        // converges on.
        let latest = SystemTime::now() + SUBSCRIPTION_DELETION_SETTLES_AFTER;
        let unsettled = unsettled_deletions(&sns, case, &topic);
        assert_eq!(
            unsettled.len(),
            row.unsubscribed,
            "case {case:?}: expected one unsettled deletion per unsubscribe, got \
             {unsettled:?}"
        );
        for (at, settles_at) in unsettled.iter().enumerate() {
            assert!(
                *settles_at <= latest,
                "case {case:?}: deletion {at} must settle within the span, settles at \
                 {settles_at:?}"
            );
        }

        // Once those deletions have settled, the removed subscriptions are the topic's
        // deleted subscriptions no longer: the census counts none, and the other two
        // counters are untouched by the settling.
        sns.settle_the_deletions(case, &topic);
        let settled = counters(&sns, case, &topic).await;
        assert_eq!(
            (
                settled["SubscriptionsDeleted"],
                settled["SubscriptionsConfirmed"],
                settled["SubscriptionsPending"]
            ),
            (0, row.confirmed_left(), row.pending as u64),
            "case {case:?}: a topic whose deletions have settled counts none of them, and \
             the settling leaves the other two alone, got {settled:?}"
        );

        // And that stands: reading the counters again reports the same census.
        let again = counters(&sns, case, &topic).await;
        assert_eq!(
            again, settled,
            "case {case:?}: reading the counters must not change them, got {again:?}"
        );
    }
}

#[tokio::test]
async fn a_removed_subscription_is_gone_from_the_store_the_counters_are_read_from() {
    // The counters report the store: the subscription the unsubscribe removed is no longer
    // readable, and once its deletion has settled the topic counts no deleted subscription
    // either.
    let case = "a removed subscription";
    let sns = Sns::new();
    let topic = sns.topic("deleted-counter-store").await;
    let arn = subscribe(
        &sns,
        case,
        &topic,
        "sqs",
        "arn:aws:sqs:us-east-1:000000000000:deleted-counter-store",
    )
    .await;
    let pending = subscribe(&sns, case, &topic, "email", "ops@example.test").await;
    assert_eq!(
        pending, "pending confirmation",
        "case {case:?}: a subscription awaiting confirmation has no ARN yet, got {pending:?}"
    );

    sns.call("Unsubscribe", &[("SubscriptionArn", &arn)]).await;
    let answer = sns
        .call("GetSubscriptionAttributes", &[("SubscriptionArn", &arn)])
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

    // The pending one is still there — the topic still counts it — while the one deletion
    // is counted at most once and counted no longer once it has settled.
    let still_pending = counter(&sns, case, &topic, "SubscriptionsPending").await;
    assert_eq!(
        still_pending, 1,
        "case {case:?}: the subscription that was not removed must still be counted, got \
         {still_pending}"
    );
    let before_settling = counter(&sns, case, &topic, "SubscriptionsDeleted").await;
    assert!(
        before_settling <= 1,
        "case {case:?}: the deleted census never counts more than the one removal \
         performed, got {before_settling}"
    );
    sns.settle_the_deletions(case, &topic);
    let deleted = counter(&sns, case, &topic, "SubscriptionsDeleted").await;
    assert_eq!(
        deleted, 0,
        "case {case:?}: a settled deletion is no longer one of the topic's deleted \
         subscriptions, got {deleted}"
    );
}
