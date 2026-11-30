// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the deletion half of a topic's subscription counters: WHEN an
//! `Unsubscribe` is taken up by `SubscriptionsDeleted`.
//!
//! RULE: the three computed counters a topic reports are a function of its subscription
//! store and of the clock alone. `SubscriptionsConfirmed` and `SubscriptionsPending` follow
//! a subscribe or an unsubscribe at once, while the deletion a call performed is taken up
//! by `SubscriptionsDeleted` once the clock has made it due, no later than the span this
//! service lags that count by (`state::SUBSCRIPTION_DELETION_SETTLES_AFTER`): the count
//! never reports more deletions than the unsubscribes performed, however many times a
//! client looks, and every deletion is counted exactly once the clock has made it due —
//! never a number that is lost, and never one a polling client cannot reach.
//!
//! The rows are the shared table (`super::subscription_counters::rows`), which differs along
//! what the rule generalises over: how many subscriptions a topic holds, how many of them
//! are unsubscribed, and whether the ones left behind are confirmed (an `sqs` endpoint,
//! which SNS confirms itself) or awaiting confirmation (an `email` endpoint, which it does
//! not).
//!
//! Every call goes over the wire through the router the emulator serves in production.
//! Nothing here waits a span out: the change is one the CLOCK owes, so each case reads the
//! instants the topic holds its uncounted deletions at and moves them into the past, which
//! is what the clock would have done — so the suite says nothing about how fast this host
//! runs.

use std::time::SystemTime;

use service_com_amazonaws_sns_amazonsimplenotificationservice::state::SUBSCRIPTION_DELETION_SETTLES_AFTER;

use super::subscription_counters::{counter, counters, rows, subscribe, COUNTER_NAMES};
use super::topics_subscriptions_publish::Sns;

/// How many times a case reads the counters again while asserting the deleted count never
/// runs ahead of the deletions performed: a client's convergence loop over the counters.
const CONVERGENCE_READS: usize = 5;

/// What the store the counters are computed from holds for `topic`: how many of its
/// deletions the count has already taken up, and the instants it holds the rest against.
fn deletion_store(sns: &Sns, case: &str, topic: &str) -> (u64, Vec<SystemTime>) {
    let store = sns.state();
    let store = store.lock();
    store
        .topics
        .get(topic)
        .map(|held| {
            (
                held.subscriptions_deleted,
                held.subscriptions_deleting.clone(),
            )
        })
        .unwrap_or_else(|| panic!("case {case:?}: the topic must be held"))
}

#[tokio::test]
async fn an_unsubscribe_is_counted_into_subscriptions_deleted_once_the_clock_makes_it_due() {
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

        // The deleted count is a function of the store and the clock alone: it never runs
        // ahead of the deletions performed, however many times a client reads it.
        for read in 0..CONVERGENCE_READS {
            let seen = counter(&sns, case, &topic, "SubscriptionsDeleted").await;
            assert!(
                seen <= row.unsubscribed as u64,
                "case {case:?} (read {read}): the deleted count never reports more \
                 deletions than the unsubscribes performed, got {seen}"
            );
        }

        if row.unsubscribed == 0 {
            // Nothing was deleted, so nothing is ever counted — and the topic holds no
            // deletion waiting to be.
            let (counted, settling) = deletion_store(&sns, case, &topic);
            assert_eq!(
                (counted, settling.len()),
                (0, 0),
                "case {case:?}: a topic nothing was unsubscribed from counts no deletion \
                 and holds none settling"
            );
            continue;
        }

        // Each deletion is accounted for exactly once — either already counted or held
        // against the instant the count is due to take it up — and no deletion is held
        // past the span this service lags the count by, which is the bound that makes the
        // count one a polling client converges on.
        let latest_due = SystemTime::now() + SUBSCRIPTION_DELETION_SETTLES_AFTER;
        let (counted, settling) = deletion_store(&sns, case, &topic);
        assert_eq!(
            counted + settling.len() as u64,
            row.unsubscribed as u64,
            "case {case:?}: expected one deletion per unsubscribe, got {counted} counted \
             beside {settling:?}"
        );
        for (at, due) in settling.iter().enumerate() {
            assert!(
                *due <= latest_due,
                "case {case:?}: deletion {at} must come due within the span, due at {due:?}"
            );
        }

        // Once the clock has made them due, the count reports them — every one, exactly
        // once.
        sns.make_the_deletions_due(case, &topic);
        let deleted = counter(&sns, case, &topic, "SubscriptionsDeleted").await;
        assert_eq!(
            deleted, row.unsubscribed as u64,
            "case {case:?}: every deletion is counted exactly once, got {deleted}"
        );

        // And the count stays where the clock put it: reading it again neither advances it
        // nor loses it, and the other two counters are untouched by the settling.
        let settled = counters(&sns, case, &topic).await;
        assert_eq!(
            (
                settled["SubscriptionsDeleted"],
                settled["SubscriptionsConfirmed"],
                settled["SubscriptionsPending"]
            ),
            (
                row.unsubscribed as u64,
                row.confirmed_left(),
                row.pending as u64
            ),
            "case {case:?}: reading the counters must not change them, and the settling \
             leaves the other two alone, got {settled:?}"
        );
    }
}

#[tokio::test]
async fn a_removed_subscription_is_gone_from_the_store_the_counters_are_read_from() {
    // The counters report the store: the subscription the unsubscribe removed is no longer
    // readable, whatever the deleted count has taken up so far.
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

    // The pending one is still there — the topic still counts it — and the deletion is
    // taken up once the clock has made it due.
    let still_pending = counter(&sns, case, &topic, "SubscriptionsPending").await;
    assert_eq!(
        still_pending, 1,
        "case {case:?}: the subscription that was not removed must still be counted, got \
         {still_pending}"
    );
    let before_due = counter(&sns, case, &topic, "SubscriptionsDeleted").await;
    assert!(
        before_due <= 1,
        "case {case:?}: the deleted count never runs ahead of the one deletion performed, \
         got {before_due}"
    );
    sns.make_the_deletions_due(case, &topic);
    let deleted = counter(&sns, case, &topic, "SubscriptionsDeleted").await;
    assert_eq!(
        deleted, 1,
        "case {case:?}: the one deletion is counted exactly once, got {deleted}"
    );
}
