// SPDX-License-Identifier: CC0-1.0

//! What a queue policy conditioned on the RESOURCE A DELIVERY IS MADE FOR decides: the keys
//! `aws:SourceArn` and `aws:SourceAccount`, which a grant to — or a refusal of — another
//! service's hand-over is scoped by.
//!
//! The rule under test: the gate answers a condition key it knows the value of from the state
//! that owns it, so a statement conditioned on one reaches a definite outcome. A call another
//! service makes AS ITS OWN SERVICE PRINCIPAL is recorded, under the credential the emulator
//! minted for that one call, with the resource it is calling for and that resource's account
//! (`service_common::service_principal_calls`) — so for such a call the two keys carry those
//! values, and for a client's OWN request, which is made for no other resource, they carry
//! none. A `Deny` written on the resource a delivery acts for therefore covers the deliveries
//! of other resources and not the ones it pins, instead of covering every caller because the
//! key was unanswered.
//!
//! Nothing here is seeded into the queue's own store: the queue is created and its `Policy`
//! written through this service's own operations, and the delivery is marked the way the
//! calling service marks one — by the credential the call presents, which is the one thing
//! about a request a client cannot choose for itself.
//!
//! The rows differ along what the rule generalises over: which key the statement conditions
//! on, whether the value it names is the resource the call is really made for, the operator's
//! polarity, and whether the call is a service's delivery or a client's own send.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::json;

use crate::support::{
    account, attribute_count, call, create_ok, emulator_over_engine, expected_arn, message_of, ok,
    REGION,
};

/// The service principal a notification fan-out is made as: the principal a queue policy names
/// to let an Amazon SNS topic deliver to it.
const SERVICE_PRINCIPAL: &str = "sns.amazonaws.com";

/// The access key id every request of this suite presents, as the shared harness signs them:
/// the id a delivery's record is written under, so that record answers for these calls.
const PRESENTED_KEY_ID: &str = "AKIDTEST";

/// How long the record of one in-flight call stays readable — well past one in-process call,
/// as the calling service's own slack is.
const IN_FLIGHT_SLACK: Duration = Duration::from_secs(60);

/// Record that the requests signed with [`PRESENTED_KEY_ID`] are the service principal's own
/// calls on behalf of `source_arn` — exactly what the calling service records for a call it
/// makes itself, under the credential it minted for it.
fn delivering_for(engine: &Arc<engine::InMemoryEngine>, source_arn: &str) {
    let now = SystemTime::now();
    engine
        .state::<service_common::service_principal_calls::ServicePrincipalCalls>()
        .lock()
        .remember(
            PRESENTED_KEY_ID,
            service_common::service_principal_calls::ServicePrincipalCall {
                principal: SERVICE_PRINCIPAL.to_string(),
                source_arn: source_arn.to_string(),
                source_account: account().to_string(),
                expires_at: now + IN_FLIGHT_SLACK,
            },
            now,
        );
}

/// Forget that record, as the calling service does as soon as its call returns: the same
/// request is then a client's own.
fn done_delivering(engine: &Arc<engine::InMemoryEngine>) {
    engine
        .state::<service_common::service_principal_calls::ServicePrincipalCalls>()
        .lock()
        .forget(PRESENTED_KEY_ID);
}

/// The ARN of a topic of this account called `name`, which is the resource a notification
/// fan-out is made for.
fn topic_arn(name: &str) -> String {
    format!("arn:aws:sns:{REGION}:{}:{name}", account())
}

/// A queue policy carrying one `Deny` of the send conditioned on `condition`.
fn deny_unless(queue_arn: &str, condition: serde_json::Value) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Deny",
            "Principal": "*",
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
            "Condition": condition,
        }],
    })
    .to_string()
}

/// The condition one row writes into its `Deny`, built from the ARN of the topic the delivery
/// is made for and the ARN of another topic.
type ConditionOf = fn(&str, &str) -> serde_json::Value;

/// One row: the case, the condition the `Deny` carries, whether the call is recorded as this
/// service's delivery for the subscribed topic, and whether the send is allowed.
type Row = (&'static str, ConditionOf, bool, bool);

/// A queue policy's `Deny` conditioned on the resource a call is made for decides a service's
/// delivery from that resource, and a client's own send from the key's absence.
#[tokio::test]
async fn a_source_resource_condition_decides_a_service_delivery() {
    let (router, engine) = emulator_over_engine();
    let subscribed = topic_arn("orders");
    let elsewhere = topic_arn("invoices");

    let rows: &[Row] = &[
        (
            // Pinned to the very topic the delivery is made for, so the deny covers nothing.
            "a deny of every delivery not made for the subscribed topic",
            |subscribed, _| json!({"ArnNotEquals": {"aws:SourceArn": subscribed}}),
            true,
            true,
        ),
        (
            "a deny of every delivery not made for another topic",
            |_, elsewhere| json!({"ArnNotEquals": {"aws:SourceArn": elsewhere}}),
            true,
            false,
        ),
        (
            "a deny of every delivery made for the subscribed topic",
            |subscribed, _| json!({"ArnEquals": {"aws:SourceArn": subscribed}}),
            true,
            false,
        ),
        (
            "a deny of every delivery made for another topic",
            |_, elsewhere| json!({"ArnEquals": {"aws:SourceArn": elsewhere}}),
            true,
            true,
        ),
        (
            // The account the resource belongs to is the other key such a statement is scoped
            // by, and a delivery of this account's own topic carries it.
            "a deny of every delivery not made for a resource of this account",
            |_, _| json!({"StringNotEquals": {"aws:SourceAccount": account()}}),
            true,
            true,
        ),
        (
            // A client's own request is made for no other resource, so it carries no value for
            // the key — which is a fact about the request, so the negated comparison holds and
            // the deny covers it.
            "a deny of every call not made for the subscribed topic, met by a client's send",
            |subscribed, _| json!({"ArnNotEquals": {"aws:SourceArn": subscribed}}),
            false,
            false,
        ),
        (
            "a deny of every call made for the subscribed topic, met by a client's send",
            |subscribed, _| json!({"ArnEquals": {"aws:SourceArn": subscribed}}),
            false,
            true,
        ),
    ];

    for (index, (case, condition, as_a_delivery, allowed)) in rows.iter().enumerate() {
        let name = format!("source-condition-{index}");
        let url = create_ok(&router, &name, &json!({})).await;
        let arn = expected_arn(&name);
        ok(
            &router,
            "SetQueueAttributes",
            json!({
                "QueueUrl": url,
                "Attributes": {
                    "Policy": deny_unless(&arn, condition(&subscribed, &elsewhere)),
                },
            }),
        )
        .await;
        match as_a_delivery {
            true => delivering_for(&engine, &subscribed),
            false => done_delivering(&engine),
        }

        let (status, answer) = call(
            &router,
            "SendMessage",
            &json!({"QueueUrl": url, "MessageBody": format!("body of {case}")}),
        )
        .await;
        done_delivering(&engine);

        if *allowed {
            assert_eq!(
                status, 200,
                "case {case:?}: the conditioned deny must not cover this call, got {status} \
                 with {answer}"
            );
            assert_eq!(
                attribute_count(&router, &url, "ApproximateNumberOfMessages").await,
                1,
                "case {case:?}: an allowed send must leave its message in the queue"
            );
            continue;
        }
        assert_eq!(
            status, 403,
            "case {case:?}: the conditioned deny must refuse this call, got {status} with \
             {answer}"
        );
        assert!(
            message_of(&answer).ends_with("with an explicit deny in a resource-based policy"),
            "case {case:?}: expected the explicit-deny refusal, got {}",
            message_of(&answer)
        );
        assert_eq!(
            attribute_count(&router, &url, "ApproximateNumberOfMessages").await,
            0,
            "case {case:?}: a refused send must enqueue nothing"
        );
    }
}
