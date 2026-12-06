// SPDX-License-Identifier: CC0-1.0

//! The reads and the table the suites over a topic's subscription counters share.
//!
//! `GetTopicAttributes` computes three counters for a topic — `SubscriptionsConfirmed`,
//! `SubscriptionsPending` and `SubscriptionsDeleted` — and every suite that drives them
//! needs the same reads of those three, the same `Subscribe` call and the same table of
//! subscription shapes, so they live here once rather than once per suite:
//! `subscription_deletion_counter` asserts WHAT the deleted census counts and for how long,
//! and `topic_counter_convergence` asserts that a client polling the counters converges on
//! it.
//!
//! This module holds no test of its own: automod compiles it as one module of the crate's
//! single test target, so every suite reaches it as `super::subscription_counters::…`.

use std::collections::HashMap;

use super::topics_subscriptions_publish::{attribute_map, Sns};

/// The three counters SNS computes for a topic rather than storing, as
/// `GetTopicAttributesResponse$Attributes` names them.
pub(crate) const COUNTER_NAMES: [&str; 3] = [
    "SubscriptionsConfirmed",
    "SubscriptionsPending",
    "SubscriptionsDeleted",
];

/// The three computed counters of `topic`, as the counts `GetTopicAttributes` reports.
pub(crate) async fn counters(sns: &Sns, case: &str, topic: &str) -> HashMap<&'static str, u64> {
    let answer = sns.call("GetTopicAttributes", &[("TopicArn", topic)]).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: GetTopicAttributes expected 200, got {} / {}",
        answer.status, answer.body
    );
    let reported = attribute_map(&answer);
    COUNTER_NAMES
        .into_iter()
        .map(|name| {
            let value = reported.get(name).cloned().unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected a {name} counter, got {}",
                    answer.body
                )
            });
            let count = value
                .parse()
                .unwrap_or_else(|_| panic!("case {case:?}: {name} must be a count, got {value:?}"));
            (name, count)
        })
        .collect()
}

/// One counter of `topic`, as a number.
pub(crate) async fn counter(sns: &Sns, case: &str, topic: &str, name: &str) -> u64 {
    let counters = counters(sns, case, topic).await;
    *counters
        .get(name)
        .unwrap_or_else(|| panic!("case {case:?}: {name} is not one of {COUNTER_NAMES:?}"))
}

/// Subscribe `endpoint` on `topic` and hand back what `Subscribe` answered: the
/// subscription's ARN for a protocol SNS confirms itself, and its pending-confirmation
/// sentence for one it does not.
pub(crate) async fn subscribe(
    sns: &Sns,
    case: &str,
    topic: &str,
    protocol: &str,
    endpoint: &str,
) -> String {
    let answer = sns
        .call(
            "Subscribe",
            &[
                ("TopicArn", topic),
                ("Protocol", protocol),
                ("Endpoint", endpoint),
            ],
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: Subscribe {protocol} {endpoint} expected 200, got {} / {}",
        answer.status, answer.body
    );
    answer
        .element("SubscriptionArn")
        .unwrap_or_else(|| panic!("case {case:?}: no SubscriptionArn in {}", answer.body))
}

/// One row of the shared table: how many `sqs` endpoints (which SNS confirms itself) and
/// how many `email` endpoints (which it leaves awaiting confirmation) a topic holds, and
/// how many of the confirmed ones are unsubscribed.
pub(crate) struct Row {
    pub(crate) case: &'static str,
    /// The topic name this row uses, which a topic name's charset admits.
    pub(crate) topic: &'static str,
    pub(crate) confirmed: usize,
    pub(crate) pending: usize,
    pub(crate) unsubscribed: usize,
}

impl Row {
    /// The `sqs` queue ARN this row's `index`-th confirmed endpoint subscribes.
    pub(crate) fn queue(&self, index: usize) -> String {
        format!("arn:aws:sqs:us-east-1:000000000000:{}-{index}", self.topic)
    }

    /// The address this row's `index`-th endpoint awaiting confirmation subscribes.
    pub(crate) fn address(&self, index: usize) -> String {
        format!("ops{index}@{}.example.test", self.topic)
    }

    /// How many subscriptions of this row's topic are still confirmed after its
    /// unsubscribes.
    pub(crate) fn confirmed_left(&self) -> u64 {
        (self.confirmed - self.unsubscribed) as u64
    }
}

/// The subscription shapes a counter suite spans: the rows differ along what the counters
/// generalise over — how many subscriptions a topic holds, how many of them SNS confirms
/// itself against leaves awaiting confirmation, and how many of the confirmed ones are
/// unsubscribed (none of them, one of them, every one).
pub(crate) fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the only subscription of a topic",
            topic: "deleted-counter-only",
            confirmed: 1,
            pending: 0,
            unsubscribed: 1,
        },
        Row {
            case: "one confirmed subscription, beside one awaiting confirmation",
            topic: "deleted-counter-one-each",
            confirmed: 1,
            pending: 1,
            unsubscribed: 1,
        },
        Row {
            case: "one of two confirmed subscriptions, beside one pending",
            topic: "deleted-counter-one-of-two",
            confirmed: 2,
            pending: 1,
            unsubscribed: 1,
        },
        Row {
            case: "every confirmed subscription, beside two pending",
            topic: "deleted-counter-every-confirmed",
            confirmed: 3,
            pending: 2,
            unsubscribed: 3,
        },
        Row {
            case: "none of them",
            topic: "deleted-counter-none",
            confirmed: 2,
            pending: 1,
            unsubscribed: 0,
        },
    ]
}
