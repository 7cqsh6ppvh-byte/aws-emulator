// SPDX-License-Identifier: CC0-1.0

//! What a consumer subscribed to a rule's SNS topic target actually reads, end to
//! end over the wire (`awsJson1_1`, `POST /` with `X-Amz-Target:
//! AWSEvents.<Operation>`) through the real `MultiServiceRouter` with Amazon SNS
//! and Amazon SQS on the same engine: the NOTIFICATION the topic fans out to its
//! subscribed queue, read off that queue's message body.
//!
//! The RULE asserted here: EventBridge hands a topic target its input as the
//! published MESSAGE and nothing else, so the notification Amazon SNS delivers is
//! the standard envelope around it — `Type` "Notification", the `TopicArn` of the
//! topic the target names, a `MessageId`, the input as `Message` — and NO
//! `Subject` member, because the publish EventBridge makes carries none and
//! "Subject" is part of a notification only when the publish supplied one.
//!
//! The table spans the class rather than one case: the rows differ along WHICH
//! member decides the target's input — none at all, a constant `Input`, an
//! `InputPath` selecting a part of the event, and an `InputTransformer` rendering
//! a document, one quoted line or several quoted lines (JSON text is a sequence of
//! values, so a message written over quoted lines is one value per line).
//!
//! WHICH templates `PutTargets` accepts, and that it stores each as submitted, is
//! the sibling suite `tests/all/input_template_states_a_json_document.rs`'s table;
//! what each form RENDERS is
//! `tests/all/plain_text_input_template_delivery.rs`'s.
//!
//! The harness (the router with EventBridge, Amazon SNS, Amazon SQS and the other
//! services a target lives in on one engine, and the queue, topic and rule
//! fixtures) is `tests/all/target_dispatch.rs`'s and
//! `tests/all/topic_target_policy_authorization.rs`'s.

use serde_json::{json, Value};

use crate::plain_text_input_template_delivery::granting_events;
use crate::target_dispatch::{
    drain, emulator, given_queue_with_policy, given_rule, publish, DETAIL_TYPE, SOURCE,
};
use crate::topic_target_policy_authorization::{given_topic, granting_sns};

/// The rule every row below publishes through, and the id of its one target.
const RULE: &str = "notification-envelope";
const TARGET_ID: &str = "t1";

/// The members of the published event's detail (`target_dispatch`'s `DETAIL`), as
/// the text a rendering reads them as — so a row states what it expects from what
/// the event supplies rather than as a literal of one run.
const ORDER: &str = "A-1";
const AMOUNT: &str = "7";

/// The paths a transformer below fills its placeholders from.
fn paths() -> Value {
    json!({ "order": "$.detail.orderId", "amount": "$.detail.amount" })
}

/// What a row expects the notification's `Message` to be.
enum Expect {
    /// Exactly this text, character for character — which is what a template
    /// written as quoted lines of a message delivers.
    Text(String),
    /// This JSON document, whatever whitespace it is written with.
    Document(Value),
    /// The published event's own envelope, which the target is handed when it
    /// states no input member of its own.
    Envelope,
}

/// One row of the delivery table: the member that decides the target's input, and
/// the message that input reads as.
struct Row {
    case: &'static str,
    /// The input members merged into the target beside its `Id` and `Arn`.
    shaping: Value,
    expect: Expect,
}

/// A transformer rendering `template` from [`paths`].
fn transformer(template: &str) -> Value {
    json!({
        "InputTransformer": { "InputPathsMap": paths(), "InputTemplate": template },
    })
}

fn delivery_rows() -> Vec<Row> {
    vec![
        Row {
            // The target that reshapes nothing is handed the whole event.
            case: "no input member at all",
            shaping: json!({}),
            expect: Expect::Envelope,
        },
        Row {
            case: "a constant Input document",
            shaping: json!({ "Input": "{\"ok\": true}" }),
            expect: Expect::Document(json!({ "ok": true })),
        },
        Row {
            case: "an InputPath selecting the event's detail",
            shaping: json!({ "InputPath": "$.detail" }),
            expect: Expect::Document(json!({ "orderId": ORDER, "amount": 7 })),
        },
        Row {
            case: "a transformer rendering a structured document",
            shaping: transformer("{\"o\": \"<order>\", \"n\": <amount>}"),
            expect: Expect::Document(json!({ "o": ORDER, "n": 7 })),
        },
        Row {
            case: "a transformer rendering one quoted line",
            shaping: transformer("\"Order <order> taken\""),
            expect: Expect::Text(format!("\"Order {ORDER} taken\"")),
        },
        Row {
            // The multi-line notification a template delivers as the quoted LINES
            // it is written as, one of them filled from the reserved namespace
            // EventBridge fills itself.
            case: "a transformer rendering two quoted lines",
            shaping: transformer(
                "\"Order <order> is <amount>\"\n\"Matched by <aws.events.rule-name>\"",
            ),
            expect: Expect::Text(format!(
                "\"Order {ORDER} is {AMOUNT}\"\n\"Matched by {RULE}\""
            )),
        },
    ]
}

/// `target` with the members of `shaping` merged into it.
fn shaped(mut target: Value, shaping: &Value) -> Value {
    let members = target
        .as_object_mut()
        .expect("the target under construction is an object");
    for (name, value) in shaping.as_object().into_iter().flatten() {
        members.insert(name.clone(), value.clone());
    }
    target
}

/// RULE: whatever decides a topic target's input, that input arrives as the
/// `Message` of a notification carrying `Type` "Notification", the target topic's
/// `TopicArn` and a `MessageId` — and no `Subject`, because EventBridge publishes
/// the input alone.
#[tokio::test]
async fn a_topic_target_notification_carries_the_input_and_no_subject() {
    for (index, row) in delivery_rows().into_iter().enumerate() {
        let case = row.case;
        let emulator = emulator();
        // The queue the notification is observed on: it grants Amazon SNS's own
        // send, which is what that service decides the notification against.
        let (subscriber_url, subscriber_arn) = given_queue_with_policy(
            &emulator,
            &format!("envelope-subscriber-{index}"),
            Some(&granting_sns),
        )
        .await;
        let policy = granting_events();
        let topic_arn = given_topic(
            &emulator,
            case,
            &format!("envelope-topic-{index}"),
            &subscriber_arn,
            Some(&policy),
        )
        .await;
        let target = shaped(json!({ "Id": TARGET_ID, "Arn": topic_arn }), &row.shaping);
        given_rule(&emulator, RULE, json!([target])).await;

        let event_id = publish(&emulator).await;

        let delivered = drain(&emulator, &subscriber_url).await;
        assert_eq!(
            delivered.len(),
            1,
            "case {case:?}: expected the one notification on the subscribed queue, \
             got {delivered:?}"
        );
        let body = delivered[0]["Body"].as_str().unwrap_or_default();
        let notification: Value = serde_json::from_str(body).unwrap_or_else(|error| {
            panic!("case {case:?}: the delivered body is no notification ({error}): {body:?}")
        });
        assert_eq!(
            notification["Type"],
            json!("Notification"),
            "case {case:?}: expected a Notification envelope, got {notification}"
        );
        assert_eq!(
            notification["TopicArn"],
            json!(topic_arn),
            "case {case:?}: expected the envelope to name {topic_arn:?}, got {notification}"
        );
        assert!(
            notification["MessageId"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "case {case:?}: expected the envelope to carry a MessageId, got {notification}"
        );
        assert!(
            notification.get("Subject").is_none(),
            "case {case:?}: expected no Subject member, got {notification}"
        );
        let message = notification["Message"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the notification carries no Message: {notification}")
            })
            .to_string();
        match &row.expect {
            Expect::Text(expected) => assert_eq!(
                &message, expected,
                "case {case:?}: expected the Message to be {expected:?}, got {message:?}"
            ),
            Expect::Document(expected) => {
                let read: Value = serde_json::from_str(&message).unwrap_or_else(|error| {
                    panic!("case {case:?}: the Message is no document ({error}): {message:?}")
                });
                assert_eq!(
                    &read, expected,
                    "case {case:?}: expected the Message to state {expected}, got {read}"
                );
            }
            Expect::Envelope => {
                let read: Value = serde_json::from_str(&message).unwrap_or_else(|error| {
                    panic!("case {case:?}: the Message is no envelope ({error}): {message:?}")
                });
                assert_eq!(
                    read["id"],
                    json!(event_id),
                    "case {case:?}: expected the published event's own envelope, got {read}"
                );
                assert_eq!(
                    read["source"],
                    json!(SOURCE),
                    "case {case:?}: expected the envelope's source, got {read}"
                );
                assert_eq!(
                    read["detail-type"],
                    json!(DETAIL_TYPE),
                    "case {case:?}: expected the envelope's detail-type, got {read}"
                );
            }
        }
    }
}

