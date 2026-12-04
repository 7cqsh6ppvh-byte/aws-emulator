// SPDX-License-Identifier: CC0-1.0

//! What a target is handed when its `InputTransformer` renders the JSON STRING a
//! message is written as rather than an object or an array — end to end over the
//! wire (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through
//! the real `MultiServiceRouter` with Amazon SNS and Amazon SQS on the same engine,
//! so the rendering is read where a consumer reads it: as the notification's
//! `Message` on the queue subscribed to the rule's topic target, and as the body on
//! a queue target.
//!
//! The RULE asserted here: an `InputTemplate` "can also be valid JSON with varibles
//! in quotes or out" (`InputTransformer$InputTemplate`), so a message is a template
//! as the QUOTED string it is — and what that template renders is its own
//! characters, with each placeholder standing for the TEXT its value reads as,
//! delivered to the target as the message it reads as. A template that states no
//! JSON document at all is refused where the target is configured, and never
//! reaches a delivery
//! (`tests/all/input_template_states_a_json_document.rs` is the suite for that
//! half). Only an input that PROMISED a document and does not render one is refused
//! at delivery and dead-lettered (`tests/all/transformed_input_is_json.rs` is the
//! suite for that one).
//!
//! The tables span the class rather than the one recorded case: the rows differ
//! along the FORM of the template (a quoted string, the quoted lines a message is
//! written as, a structured object), along how
//! many LINES the message is written over and how the break between them is written,
//! along how many placeholders it carries
//! and WHERE they stand, and along the kind of target the rendering is handed to (a
//! topic read through its subscription, a queue read directly).
//!
//! The harness (the router with EventBridge, Amazon SNS, Amazon SQS and the other
//! services a target lives in on one engine, and the queue, topic and rule
//! fixtures) is `tests/all/target_dispatch.rs`'s and
//! `tests/all/topic_target_policy_authorization.rs`'s.

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::SERVICE_PRINCIPAL;

use crate::target_dispatch::{
    drain, emulator, given_queue, given_queue_with_policy, given_rule, invocations, publish,
    Emulator,
};
use crate::topic_target_policy_authorization::{given_topic, granting_sns, PolicyFor};

/// The rule every row below publishes through, and the id of its one target.
const RULE: &str = "text-rendering";
const TARGET_ID: &str = "t1";

/// The paths every template below fills from: the two members the published event
/// carries in its detail (`target_dispatch`'s `DETAIL`).
fn paths() -> Value {
    json!({ "order": "$.detail.orderId", "amount": "$.detail.amount" })
}

/// The values those paths select, so a row states what it expects as the text the
/// event supplies rather than as a literal of one run.
const ORDER: &str = "A-1";
const AMOUNT: &str = "7";

/// The `Policy` a topic needs for EventBridge to publish to it: the service
/// principal allowed `sns:Publish` on that topic.
///
/// `pub(crate)` because the sibling suite that reads the ENVELOPE such a publish
/// arrives in (`topic_target_notification_envelope`) needs the same topic.
pub(crate) fn granting_events() -> PolicyFor {
    Box::new(|topic_arn: &str| {
        json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": {"Service": SERVICE_PRINCIPAL},
                "Action": "sns:Publish",
                "Resource": topic_arn,
            }],
        })
        .to_string()
    })
}

/// The `Message` of each notification that reached `url`, as a consumer of the
/// subscribed queue reads it off the body Amazon SNS sent.
async fn notified(emulator: &Emulator, case: &str, url: &str) -> Vec<String> {
    drain(emulator, url)
        .await
        .iter()
        .map(|message| {
            let body = message["Body"].as_str().unwrap_or_default();
            let notification: Value = serde_json::from_str(body).unwrap_or_else(|error| {
                panic!("case {case:?}: the delivered body is no notification ({error}): {body:?}")
            });
            notification["Message"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the notification carries no Message: {notification}")
                })
                .to_string()
        })
        .collect()
}

/// One row: what the template is, and the text one event renders through it.
struct Row {
    case: &'static str,
    template: &'static str,
    /// The message the target is handed, built from the values the event supplies
    /// rather than written out as one run's literal.
    rendered: fn() -> String,
}

/// The rows both tests below drive: every FORM of template a transformation
/// renders, the quoted string a message is written as and the structured document
/// alike.
fn rows() -> Vec<Row> {
    vec![
        Row {
            // The member's own example of a message, as the JSON string a
            // template states it with: the placeholders stand for the text their
            // values read as, and the quotes the template writes around its own
            // text are characters the target receives.
            case: "a quoted message",
            template: "\"order <order> taken\"",
            rendered: || format!("\"order {ORDER} taken\""),
        },
        Row {
            // The multi-line message a notification is written as: the break
            // between the lines is escaped as a JSON string literal carries it,
            // and those two characters are the characters the target receives.
            case: "a quoted message written over two lines",
            template: "\"line one <order>\\nline two\"",
            rendered: || format!("\"line one {ORDER}\\nline two\""),
        },
        Row {
            case: "a quoted message over three lines carrying two placeholders",
            template: "\"Order: <order>\\nAmount: <amount>\\n--\"",
            rendered: || format!("\"Order: {ORDER}\\nAmount: {AMOUNT}\\n--\""),
        },
        Row {
            // The multi-line notification a template delivers as the quoted LINES it
            // is written as: JSON text is a sequence of values, so each line is one
            // of them, and what the target receives is those lines with their own
            // quotes and the break between them.
            case: "a message written as the quoted lines it delivers",
            template: "\"Order <order> is <amount>\"\n\"Matched by <aws.events.rule-name>\"",
            rendered: || format!("\"Order {ORDER} is {AMOUNT}\"\n\"Matched by {RULE}\""),
        },
        Row {
            case: "two quoted lines carrying no placeholder",
            template: "\"first\"\n\"second\"",
            rendered: || "\"first\"\n\"second\"".to_string(),
        },
        Row {
            // A placeholder EventBridge fills from the DELIVERY stands in a
            // message as it stands in a document.
            case: "a message carrying a placeholder of the reserved namespace",
            template: "\"<aws.events.rule-name> saw <order>\"",
            rendered: || format!("\"{RULE} saw {ORDER}\""),
        },
        Row {
            // The contrast: a template that OPENS an object states a document,
            // and the document it renders is what the target is handed.
            case: "a structured object template",
            template: "{\"o\": \"<order>\", \"n\": <amount>}",
            rendered: || format!("{{\"o\": \"{ORDER}\", \"n\": {AMOUNT}}}"),
        },
    ]
}

/// RULE: the rendering is handed to an SNS topic target as the message it reads
/// as, whatever form the template is written in — the text arrives as the
/// notification's `Message` on the queue subscribed to the topic.
#[tokio::test]
async fn a_rendering_reaches_a_topic_target_as_the_message_it_reads_as() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let emulator = emulator();
        // The queue the notification is observed on: it grants Amazon SNS's own
        // send, which is what that service decides the notification against.
        let (subscriber_url, subscriber_arn) = given_queue_with_policy(
            &emulator,
            &format!("text-subscriber-{index}"),
            Some(&granting_sns),
        )
        .await;
        let policy = granting_events();
        let topic_arn = given_topic(
            &emulator,
            case,
            &format!("text-topic-{index}"),
            &subscriber_arn,
            Some(&policy),
        )
        .await;
        given_rule(
            &emulator,
            RULE,
            json!([{
                "Id": TARGET_ID,
                "Arn": topic_arn,
                "InputTransformer": {
                    "InputPathsMap": paths(),
                    "InputTemplate": row.template,
                },
            }]),
        )
        .await;

        publish(&emulator).await;

        let messages = notified(&emulator, case, &subscriber_url).await;
        let expected = (row.rendered)();
        assert_eq!(
            messages,
            vec![expected.clone()],
            "case {case:?}: expected the template {:?} to reach the topic's subscriber as \
             {expected:?}, got {messages:?}",
            row.template
        );
        let recorded = invocations(&emulator);
        assert_eq!(
            recorded.len(),
            1,
            "case {case:?}: expected the one handover to be recorded, got {recorded:?}"
        );
    }
}

/// RULE: the same rendering reaches a QUEUE target as its message body, so what a
/// transformation renders is decided by the template rather than by the kind of
/// target it is handed to.
#[tokio::test]
async fn a_rendering_reaches_a_queue_target_as_its_message_body() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let emulator = emulator();
        let (url, arn) = given_queue(&emulator, &format!("text-target-{index}")).await;
        given_rule(
            &emulator,
            RULE,
            json!([{
                "Id": TARGET_ID,
                "Arn": arn,
                "InputTransformer": {
                    "InputPathsMap": paths(),
                    "InputTemplate": row.template,
                },
            }]),
        )
        .await;

        publish(&emulator).await;

        let bodies: Vec<String> = drain(&emulator, &url)
            .await
            .iter()
            .map(|message| message["Body"].as_str().unwrap_or_default().to_string())
            .collect();
        let expected = (row.rendered)();
        assert_eq!(
            bodies,
            vec![expected.clone()],
            "case {case:?}: expected the template {:?} to deliver {expected:?}, got {bodies:?}",
            row.template
        );
    }
}
