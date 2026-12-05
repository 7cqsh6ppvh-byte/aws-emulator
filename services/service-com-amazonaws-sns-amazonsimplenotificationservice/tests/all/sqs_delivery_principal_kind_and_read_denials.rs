// SPDX-License-Identifier: CC0-1.0

//! A notification reaches a subscribed queue whose own policy ADMITS this service's delivery
//! and refuses other callers — including a policy that refuses the attribute READ this
//! service would like to make about the queue first.
//!
//! The rule asserted here: a delivery is decided by what the queue's policy says about THIS
//! delivery — an `sqs:SendMessage` made by the service principal `sns.amazonaws.com` for the
//! topic the message was published to — and by nothing else. Two things follow, and both are
//! rows below:
//!
//! * the keys that say WHAT KIND of principal is making the call (`aws:PrincipalIsAWSService`,
//!   `aws:PrincipalServiceName`, `aws:ViaAWSService`) are answered, because this delivery IS
//!   that principal: a `Deny` of every caller that is not an AWS service does not cover it,
//!   and a grant conditioned on the service making it does;
//! * a statement about ANOTHER action — a `Deny` of a read of the queue — is not about this
//!   send, so it withholds no notification: AWS's own delivery performs no such read, and
//!   whether this one can report the queue's attributes is not what the delivery is decided
//!   by.
//!
//! The rows differ along what the rule generalises over: which key the statement conditions
//! on, its polarity, the effect it states, and which action it is about — with the delivery
//! observed where a client observes it, on the queue.

use serde_json::{json, Value};

use crate::sqs_subscription_delivery::{
    drain, element, emulator, given_queue_without_policy, set_queue_policy, sns, Emulator,
};

/// The `Allow` of this service's delivery every row carries, pinned — as AWS documents the
/// subscriber policy — to the topic the notification is published to.
fn delivery_grant(queue_arn: &str, topic_arn: &str) -> Value {
    json!({
        "Sid": "AllowSNSDelivery",
        "Effect": "Allow",
        "Principal": {"Service": "sns.amazonaws.com"},
        "Action": "sqs:SendMessage",
        "Resource": queue_arn,
        "Condition": {"ArnEquals": {"aws:SourceArn": topic_arn}},
    })
}

/// The statements one row writes as the queue's `Policy`, built from the queue's ARN and the
/// publishing topic's.
type StatementsOf = fn(&str, &str) -> Value;

/// One published body per row, named after the row so a delivered message identifies its case.
fn body_of(index: usize) -> String {
    format!(r#"{{"delivery":{index}}}"#)
}

#[tokio::test]
async fn a_queue_policy_decides_a_delivery_by_what_it_says_about_that_delivery() {
    // (case, the queue's statements, whether the notification must arrive)
    let rows: &[(&str, StatementsOf, bool)] = &[
        (
            // The shape a policy separates a service delivery from a direct call with: the
            // delivery IS made by an AWS service principal, so the deny does not cover it.
            "a deny of every caller that is not an AWS service",
            |queue, topic| {
                json!([
                    delivery_grant(queue, topic),
                    {
                        "Effect": "Deny",
                        "Principal": "*",
                        "Action": "sqs:SendMessage",
                        "Resource": queue,
                        "Condition": {"Bool": {"aws:PrincipalIsAWSService": "false"}},
                    },
                ])
            },
            true,
        ),
        (
            // The same key the other way round: this delivery IS a service's, so a deny of
            // every call an AWS service makes directly DOES cover it.
            "a deny of every call an AWS service makes directly",
            |queue, topic| {
                json!([
                    delivery_grant(queue, topic),
                    {
                        "Effect": "Deny",
                        "Principal": "*",
                        "Action": "sqs:SendMessage",
                        "Resource": queue,
                        "Condition": {"Bool": {"aws:PrincipalIsAWSService": "true"}},
                    },
                ])
            },
            false,
        ),
        (
            "a grant conditioned on the service principal making the delivery",
            |queue, _topic| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"Service": "sns.amazonaws.com"},
                    "Action": "sqs:SendMessage",
                    "Resource": queue,
                    "Condition": {
                        "StringEquals": {"aws:PrincipalServiceName": "sns.amazonaws.com"},
                    },
                }])
            },
            true,
        ),
        (
            "a grant conditioned on another service principal making the delivery",
            |queue, _topic| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"Service": "sns.amazonaws.com"},
                    "Action": "sqs:SendMessage",
                    "Resource": queue,
                    "Condition": {
                        "StringEquals": {"aws:PrincipalServiceName": "events.amazonaws.com"},
                    },
                }])
            },
            false,
        ),
        (
            // Nothing of this emulator carries a principal's identity forward into a second
            // call, so a grant to a delivery no service made on somebody's behalf stands.
            "a grant to a call no service made on another principal's behalf",
            |queue, _topic| {
                json!([{
                    "Effect": "Allow",
                    "Principal": {"Service": "sns.amazonaws.com"},
                    "Action": "sqs:SendMessage",
                    "Resource": queue,
                    "Condition": {"Bool": {"aws:ViaAWSService": "false"}},
                }])
            },
            true,
        ),
        (
            // The marker a client writes to tell when a new policy version is in force: a
            // condition-free deny of a READ of the queue. It is about another action, so the
            // send it says nothing about still arrives.
            "a condition-free deny of a read of the queue",
            |queue, topic| {
                json!([
                    delivery_grant(queue, topic),
                    {
                        "Effect": "Deny",
                        "Principal": "*",
                        "Action": "sqs:GetQueueAttributes",
                        "Resource": queue,
                    },
                ])
            },
            true,
        ),
        (
            // Both at once, which is the document a data perimeter is rolled out with: the
            // read marker, and the deny of every caller that is not an AWS service.
            "a read marker beside a deny of every caller that is not an AWS service",
            |queue, topic| {
                json!([
                    delivery_grant(queue, topic),
                    {
                        "Effect": "Deny",
                        "Principal": "*",
                        "Action": "sqs:SendMessage",
                        "Resource": queue,
                        "Condition": {"Bool": {"aws:PrincipalIsAWSService": "false"}},
                    },
                    {
                        "Effect": "Deny",
                        "Principal": "*",
                        "Action": "sqs:GetQueueAttributes",
                        "Resource": queue,
                    },
                ])
            },
            true,
        ),
        (
            // A deny of the send ITSELF, read-marker or not, withholds the notification: the
            // rows above must not be passing because denies are ignored.
            "a condition-free deny of the send beside a read marker",
            |queue, topic| {
                json!([
                    delivery_grant(queue, topic),
                    {
                        "Effect": "Deny",
                        "Principal": "*",
                        "Action": ["sqs:SendMessage", "sqs:GetQueueAttributes"],
                        "Resource": queue,
                    },
                ])
            },
            false,
        ),
    ];

    for (index, (case, statements, arrives)) in rows.iter().enumerate() {
        let emulator = emulator();
        let topic = element(
            &sns(
                &emulator,
                "CreateTopic",
                &[("Name", &format!("perimeter-{index}"))],
            )
            .await,
            "TopicArn",
        );
        let (url, arn) =
            given_queue_without_policy(&emulator, &format!("perimeter-queue-{index}")).await;
        subscribe_raw(&emulator, &topic, &arn).await;
        set_queue_policy(
            &emulator,
            &url,
            &json!({"Version": "2012-10-17", "Statement": statements(&arn, &topic)}).to_string(),
        )
        .await;

        let body = body_of(index);
        sns(
            &emulator,
            "Publish",
            &[("TopicArn", &topic), ("Message", &body)],
        )
        .await;

        let delivered: Vec<String> = drain(&emulator, &url)
            .await
            .into_iter()
            .map(|(body, _)| body)
            .collect();
        let expected: Vec<String> = match arrives {
            true => vec![body.clone()],
            false => Vec::new(),
        };
        assert_eq!(
            delivered, expected,
            "case {case:?}: expected the queue to hold {expected:?}, got {delivered:?}"
        );
    }
}

/// Subscribe the queue `queue_arn` to `topic` and ask for raw delivery, so what the queue
/// holds is the published body itself.
async fn subscribe_raw(emulator: &Emulator, topic: &str, queue_arn: &str) {
    let subscription = element(
        &sns(
            emulator,
            "Subscribe",
            &[
                ("TopicArn", topic),
                ("Protocol", "sqs"),
                ("Endpoint", queue_arn),
            ],
        )
        .await,
        "SubscriptionArn",
    );
    assert!(
        subscription.contains(':'),
        "the subscription of {queue_arn} must be confirmed at once, got {subscription:?}"
    );
    sns(
        emulator,
        "SetSubscriptionAttributes",
        &[
            ("SubscriptionArn", &subscription),
            ("AttributeName", "RawMessageDelivery"),
            ("AttributeValue", "true"),
        ],
    )
    .await;
}
