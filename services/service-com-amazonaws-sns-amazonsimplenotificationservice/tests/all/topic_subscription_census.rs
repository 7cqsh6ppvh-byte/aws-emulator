// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHAT a topic's subscription counters count, driven over the wire
//! through the router the emulator serves in production.
//!
//! RULE under test: **the subscription counters `GetTopicAttributes` reports for a topic —
//! `SubscriptionsPending`, `SubscriptionsConfirmed` and `SubscriptionsDeleted` — are a
//! CENSUS of that topic's own subscriptions by state, not a tally of the subscribes and
//! unsubscribes it has ever seen, so once a topic's subscription lifecycle has completed
//! and it holds no subscription at all, every one of them reads `0` — however many
//! subscriptions were made, over whichever protocols, and however many times they were
//! made and removed.**
//!
//! Each row drives one subscription shape through its whole lifecycle — subscribe,
//! unsubscribe every subscription the topic holds, then poll the counters the way a client
//! waiting for a topic's subscriptions to drain polls them — and the rows differ along what
//! the rule generalises over: how many subscriptions the topic holds, whether SNS confirms
//! them itself (an `sqs` endpoint) or leaves them awaiting confirmation (an `email`
//! endpoint), and how many times one endpoint is subscribed and removed again (which is
//! what tells a census from a tally: three cycles still leave every counter at 0).
//!
//! The waits are poll loops over the CONDITION each row names, bounded by a deadline far
//! above the span this service settles a deletion after, so the suite says nothing about
//! how fast this host runs.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::confirm_subscription::token_of;
use super::subscription_counters::{counters, COUNTER_NAMES};
use super::topics_subscriptions_publish::Sns;

/// How long a row keeps looking for the counters to drain: far above the span this service
/// settles a deletion after, so a loaded host only makes the loop go round again.
const DRAIN_DEADLINE: Duration = Duration::from_secs(60);

/// How long a row waits before looking at the counters again.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// One row: a subscription shape, as the endpoints to subscribe (protocol, endpoint) and
/// how many times each of them is subscribed and removed again.
struct Row {
    case: &'static str,
    /// The topic name this row uses, which a topic name's charset admits.
    topic: &'static str,
    endpoints: &'static [(&'static str, &'static str)],
    cycles: usize,
}

/// The rows: the subscription shapes whose completed lifecycle must leave every counter at
/// 0.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one subscription SNS confirms itself",
            topic: "census-one-confirmed",
            endpoints: &[("sqs", "arn:aws:sqs:us-east-1:000000000000:census-one")],
            cycles: 1,
        },
        Row {
            case: "one subscription awaiting confirmation",
            topic: "census-one-pending",
            endpoints: &[("email", "ops@census-one-pending.example.test")],
            cycles: 1,
        },
        Row {
            case: "two confirmed subscriptions beside one awaiting confirmation",
            topic: "census-mixed",
            endpoints: &[
                ("sqs", "arn:aws:sqs:us-east-1:000000000000:census-mixed-0"),
                ("sqs", "arn:aws:sqs:us-east-1:000000000000:census-mixed-1"),
                ("email", "ops@census-mixed.example.test"),
            ],
            cycles: 1,
        },
        Row {
            case: "one endpoint subscribed and removed three times over",
            topic: "census-cycles",
            endpoints: &[("sqs", "arn:aws:sqs:us-east-1:000000000000:census-cycles")],
            cycles: 3,
        },
    ]
}

/// Subscribe `endpoint` on `topic`, asking for the subscription's ARN whatever the protocol
/// — "Sets whether the response from the Subscribe request includes the subscription ARN,
/// even if the subscription is not yet confirmed" (`SubscribeInput$ReturnSubscriptionArn`
/// doc) — so the lifecycle can remove a subscription awaiting confirmation too.
async fn subscribe(sns: &Sns, case: &str, topic: &str, protocol: &str, endpoint: &str) -> String {
    let answer = sns
        .call(
            "Subscribe",
            &[
                ("TopicArn", topic),
                ("Protocol", protocol),
                ("Endpoint", endpoint),
                ("ReturnSubscriptionArn", "true"),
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

/// Look at `topic`'s counters until every one of them counts nothing, asserting on each
/// read that no counter counts more than the `subscriptions` the lifecycle made.
async fn poll_until_drained(
    sns: &Sns,
    case: &str,
    topic: &str,
    subscriptions: u64,
) -> HashMap<&'static str, u64> {
    let deadline = Instant::now() + DRAIN_DEADLINE;
    loop {
        let seen = counters(sns, case, topic).await;
        for name in COUNTER_NAMES {
            assert!(
                seen[name] <= subscriptions,
                "case {case:?}: {name} must never count more than the {subscriptions} \
                 subscription(s) the topic held, got {seen:?}"
            );
        }
        if COUNTER_NAMES.into_iter().all(|name| seen[name] == 0) {
            return seen;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected every subscription counter to read 0 once the topic \
             holds no subscription, got {seen:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE (see the module docs): the counters are a census of the topic's own subscriptions,
/// so a topic whose subscription lifecycle has completed reports 0 for every one of them.
#[tokio::test]
async fn every_subscription_counter_reads_zero_once_the_topic_holds_no_subscription() {
    let sns = Sns::new();

    // Every row's calls first, so the rows share ONE settling span between them rather
    // than waiting one each.
    let mut draining: Vec<(&'static str, String, u64)> = Vec::new();
    for row in rows() {
        let case = row.case;
        let topic = sns.topic(row.topic).await;

        let fresh = counters(&sns, case, &topic).await;
        for name in COUNTER_NAMES {
            assert_eq!(
                fresh[name], 0,
                "case {case:?}: a topic nothing has subscribed to counts no {name}, got {}",
                fresh[name]
            );
        }

        let mut made: u64 = 0;
        for cycle in 0..row.cycles {
            let mut held = Vec::new();
            for (protocol, endpoint) in row.endpoints {
                held.push(subscribe(&sns, case, &topic, protocol, endpoint).await);
                made += 1;
            }

            // While they are held, the census counts them: a subscription SNS confirms
            // itself is confirmed, one it does not is pending, and neither is deleted.
            let subscribed = counters(&sns, case, &topic).await;
            let confirmed = row
                .endpoints
                .iter()
                .filter(|(protocol, _)| *protocol == "sqs")
                .count() as u64;
            let pending = row.endpoints.len() as u64 - confirmed;
            assert_eq!(
                (
                    subscribed["SubscriptionsConfirmed"],
                    subscribed["SubscriptionsPending"]
                ),
                (confirmed, pending),
                "case {case:?} (cycle {cycle}): the census counts the subscriptions the \
                 topic holds, got {subscribed:?}"
            );

            // A subscription awaiting confirmation is confirmed before it is removed:
            // "Cannot unsubscribe a subscription that is pending confirmation" is how SNS
            // answers an unsubscribe of one, so its lifecycle runs through the token this
            // service minted for it.
            for (at, arn) in held.iter().enumerate() {
                if row.endpoints[at].0 == "sqs" {
                    continue;
                }
                let token = token_of(&sns, case, arn);
                let answer = sns
                    .call(
                        "ConfirmSubscription",
                        &[("TopicArn", &topic), ("Token", &token)],
                    )
                    .await;
                assert_eq!(
                    answer.status, 200,
                    "case {case:?} (cycle {cycle}): ConfirmSubscription expected 200, got \
                     {} / {}",
                    answer.status, answer.body
                );
            }
            let all_confirmed = counters(&sns, case, &topic).await;
            assert_eq!(
                (
                    all_confirmed["SubscriptionsConfirmed"],
                    all_confirmed["SubscriptionsPending"]
                ),
                (row.endpoints.len() as u64, 0),
                "case {case:?} (cycle {cycle}): a confirmed subscription moves from the \
                 pending census to the confirmed one, got {all_confirmed:?}"
            );

            for arn in &held {
                let answer = sns.call("Unsubscribe", &[("SubscriptionArn", arn)]).await;
                assert_eq!(
                    answer.status, 200,
                    "case {case:?} (cycle {cycle}): Unsubscribe expected 200, got {} / {}",
                    answer.status, answer.body
                );
            }

            // The subscriptions the lifecycle removed are gone at once: the topic lists
            // none of them any more.
            let listed = sns
                .call("ListSubscriptionsByTopic", &[("TopicArn", &topic)])
                .await;
            assert_eq!(
                listed.status, 200,
                "case {case:?} (cycle {cycle}): ListSubscriptionsByTopic expected 200, got \
                 {} / {}",
                listed.status, listed.body
            );
            assert!(
                listed.elements("SubscriptionArn").is_empty(),
                "case {case:?} (cycle {cycle}): a topic every subscription was removed from \
                 lists none, got {}",
                listed.body
            );
        }

        draining.push((case, topic, made));
    }

    for (case, topic, made) in &draining {
        // The client's own view: poll until every counter reads 0, which is the census of
        // a topic that holds no subscription — whatever the lifecycle did before.
        let drained = poll_until_drained(&sns, case, topic, *made).await;

        // And that census stands: reading it again reports the same counts, so a client
        // that polled to 0 does not see a phantom subscription afterwards.
        let again = counters(&sns, case, topic).await;
        assert_eq!(
            again, drained,
            "case {case:?}: reading the counters must not change them, got {again:?}"
        );
    }
}
