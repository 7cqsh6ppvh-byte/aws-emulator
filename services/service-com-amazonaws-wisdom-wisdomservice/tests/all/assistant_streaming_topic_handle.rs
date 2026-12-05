// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the HANDLE an assistant gives a client for its chat-message stream:
//! `integrationConfiguration.topicIntegrationArn`.
//!
//! The rule under test: the member names a topic the service that OWNS topics really holds,
//! so a client that reads it can address that topic through Amazon SNS's own API — publish on
//! it, subscribe an endpoint to it, read its attributes — and one assistant has exactly one
//! such topic, whatever the create's input looks like and however many times the create is
//! retried. The create models no input for the member, so its value is service-chosen and per
//! run: what is asserted here is the modelled FORM (`GenericArn`) and WHICH topic the value
//! resolves to, never a literal ARN.
//!
//! A well-formed ARN is not enough to satisfy that rule, so every case contrasts the reported
//! ARN with a sibling ARN of the same form whose topic Amazon SNS does not hold: that service
//! refuses a publish and a subscribe on the sibling and serves both on the reported one.
//!
//! The harness is the sibling suite's (`crate::assistant_chat_streaming_topic`): this model
//! and Amazon SNS on ONE engine, with an Amazon SNS client over the router's own in-process
//! callback.
//!
//! The tests are TABLES: each row is one create input along an axis the rule generalises over
//! (name form and length, description, tags, encryption configuration, signed Region, and
//! whether the caller supplied an idempotency token), because none of those decides which
//! topic the assistant reports.

use std::collections::BTreeSet;

use regex::Regex;
use serde_json::{json, Value};

use crate::assistant_chat_streaming_topic::{Account, ASSISTANT_TOPIC, REGION};

/// The `@pattern` the model states for `AssistantIntegrationConfiguration$topicIntegrationArn`
/// -> `GenericArn`
/// (`smithy_query(query="shape",shape="AssistantIntegrationConfiguration",model_path="services/service-com-amazonaws-wisdom-wisdomservice/smithy-model/com-amazonaws-wisdom-wisdomservice.json")`).
const GENERIC_ARN_PATTERN: &str =
    "^arn:[a-z-]+?:[a-z-]+?:[a-z0-9-]*?:([0-9]{12})?:[a-zA-Z0-9-:/]+$";

/// The shortest and the longest value the same member's `@length` 1..2048 admits.
const GENERIC_ARN_MIN_LENGTH: usize = 1;
const GENERIC_ARN_MAX_LENGTH: usize = 2048;

/// What a client publishes on the stream it just resolved.
const MESSAGE: &str = "a chat message on the assistant's stream";

/// The protocol whose endpoint is the ARN of an Amazon SQS queue
/// (`SubscribeInput$Protocol`), which is how a client puts the assistant's chat-message
/// stream somewhere it can read it.
const QUEUE_PROTOCOL: &str = "sqs";

/// One subscription of a topic, as a client reads it back from Amazon SNS.
#[derive(Debug, PartialEq, Eq)]
struct Subscribed {
    subscription_arn: Option<String>,
    topic_arn: Option<String>,
    protocol: Option<String>,
    endpoint: Option<String>,
}

/// One create input, and the Region it is signed for.
#[derive(Debug, Clone)]
struct Row {
    label: &'static str,
    region: &'static str,
    body: Value,
}

/// The create inputs the rule holds over: what differs between rows never decides which topic
/// the assistant reports.
fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "minimal create",
            region: REGION,
            body: json!({ "name": "handle-minimal", "type": "AGENT" }),
        },
        Row {
            label: "idempotency token, description and tags",
            region: REGION,
            body: json!({
                "clientToken": "handle-token-1",
                "name": "handle.described_1",
                "type": "AGENT",
                "description": "An assistant, with punctuation. -",
                "tags": { "team": "alpha", "cost-centre": "42" },
            }),
        },
        Row {
            label: "shortest legal name, another Region",
            region: "eu-west-3",
            body: json!({ "name": "h", "type": "AGENT" }),
        },
        Row {
            label: "longest legal name, customer managed key, third Region",
            region: "ap-southeast-2",
            body: json!({
                "name": "h".repeat(255),
                "type": "AGENT",
                "serverSideEncryptionConfiguration": { "kmsKeyId": "alias/aws/wisdom" },
            }),
        },
    ]
}

/// An ARN of the same FORM as `arn` naming a topic of the same account and Region that no
/// assistant was integrated with: the reported topic's name with a suffix nothing provisioned.
fn sibling_arn(arn: &str) -> String {
    let (prefix, name) = arn
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("{arn:?} carries no resource to vary"));
    format!("{prefix}:{name}-not-integrated")
}

/// The ARN of an Amazon SQS queue in `region`, as a `sqs` subscription's endpoint is written.
fn queue_endpoint(region: &str) -> String {
    format!(
        "arn:aws:sqs:{region}:{}:wisdom-chat-stream-sink",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// For every create input, the ARN the assistant reports has the member's modelled form AND
/// names a topic a client can publish on and subscribe an endpoint to through Amazon SNS,
/// while a sibling ARN of the same form is refused there — so the member is a handle on a
/// topic that exists, not a well-formed string.
#[tokio::test]
async fn the_reported_topic_is_one_a_client_can_publish_on_and_subscribe_to() {
    let modelled = Regex::new(GENERIC_ARN_PATTERN).expect("the modelled pattern must compile");

    for row in rows() {
        // One emulator per row, so Amazon SNS starts out holding no topic at all.
        let account = Account::new();
        let case = row.label;
        let created = account.create_assistant(row.region, row.body.clone()).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected HTTP 200, got {} with body {}",
            created.status, created.body
        );
        let reported = created
            .string(ASSISTANT_TOPIC)
            .unwrap_or_else(|| panic!("case {case:?}: no topicIntegrationArn in {}", created.body));

        // The member's modelled form: the pattern and the length `GenericArn` states.
        assert!(
            modelled.is_match(&reported),
            "case {case:?}: expected a value matching {GENERIC_ARN_PATTERN}, got {reported:?}"
        );
        assert!(
            (GENERIC_ARN_MIN_LENGTH..=GENERIC_ARN_MAX_LENGTH).contains(&reported.chars().count()),
            "case {case:?}: expected a value of {GENERIC_ARN_MIN_LENGTH}..={GENERIC_ARN_MAX_LENGTH} \
             characters, got {} in {reported:?}",
            reported.chars().count()
        );

        // A client publishes on the stream it was handed. Nothing is subscribed yet, so this
        // asserts only that the topic is addressable where topics live.
        let published = account
            .sns(row.region)
            .publish()
            .topic_arn(&reported)
            .message(MESSAGE)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: Amazon SNS refused a publish on the reported topic \
                     {reported:?}: {error:?}"
                )
            });
        assert!(
            published.message_id.as_deref().is_some_and(|id| !id.is_empty()),
            "case {case:?}: expected a message id for the publish on {reported:?}, got {:?}",
            published.message_id
        );

        // ... and subscribes an endpoint of its own to it, which is what the member exists for.
        let endpoint = queue_endpoint(row.region);
        let subscribed = account
            .sns(row.region)
            .subscribe()
            .topic_arn(&reported)
            .protocol(QUEUE_PROTOCOL)
            .endpoint(&endpoint)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: Amazon SNS refused a subscribe to the reported topic \
                     {reported:?}: {error:?}"
                )
            });
        let subscription = subscribed.subscription_arn.unwrap_or_default();
        assert!(
            !subscription.is_empty(),
            "case {case:?}: expected a subscription ARN for the subscribe to {reported:?}, \
             got an empty one"
        );
        let listed = account
            .sns(row.region)
            .list_subscriptions_by_topic()
            .topic_arn(&reported)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: Amazon SNS must list the subscriptions of {reported:?}: {error:?}")
            })
            .subscriptions
            .unwrap_or_default();
        let held: Vec<Subscribed> = listed
            .iter()
            .map(|entry| Subscribed {
                subscription_arn: entry.subscription_arn.clone(),
                topic_arn: entry.topic_arn.clone(),
                protocol: entry.protocol.clone(),
                endpoint: entry.endpoint.clone(),
            })
            .collect();
        assert_eq!(
            held,
            vec![Subscribed {
                subscription_arn: Some(subscription.clone()),
                topic_arn: Some(reported.clone()),
                protocol: Some(QUEUE_PROTOCOL.to_string()),
                endpoint: Some(endpoint.clone()),
            }],
            "case {case:?}: expected the assistant's topic {reported:?} to hold exactly the \
             subscription just made, got {held:?}"
        );

        // The CONTROL: a sibling ARN of the same modelled form, naming a topic that service
        // does not hold. It is refused, so serving the reported one is a fact about which
        // topic exists rather than about the shape of the string.
        let sibling = sibling_arn(&reported);
        assert!(
            modelled.is_match(&sibling),
            "case {case:?}: the control {sibling:?} must share the modelled form"
        );
        let resolved = account.resolved_topic(row.region, &sibling).await;
        assert_eq!(
            resolved, None,
            "case {case:?}: expected Amazon SNS to hold no topic under the control \
             {sibling:?}, got {resolved:?}"
        );
        let refused_publish = account
            .sns(row.region)
            .publish()
            .topic_arn(&sibling)
            .message(MESSAGE)
            .send()
            .await;
        match refused_publish {
            Ok(answer) => panic!(
                "case {case:?}: expected Amazon SNS to refuse a publish on the control \
                 {sibling:?}, got {answer:?}"
            ),
            Err(error) => {
                let shown = format!("{error:?}");
                assert!(
                    error.into_service_error().is_not_found_exception(),
                    "case {case:?}: expected the publish on the control {sibling:?} to be \
                     refused as a topic that does not exist, got {shown}"
                );
            }
        }
        let refused_subscribe = account
            .sns(row.region)
            .subscribe()
            .topic_arn(&sibling)
            .protocol(QUEUE_PROTOCOL)
            .endpoint(&endpoint)
            .send()
            .await;
        match refused_subscribe {
            Ok(answer) => panic!(
                "case {case:?}: expected Amazon SNS to refuse a subscribe to the control \
                 {sibling:?}, got {answer:?}"
            ),
            Err(error) => {
                let shown = format!("{error:?}");
                assert!(
                    error.into_service_error().is_not_found_exception(),
                    "case {case:?}: expected the subscribe to the control {sibling:?} to be \
                     refused as a topic that does not exist, got {shown}"
                );
            }
        }
    }
}

/// One create, one topic: a create retried under the same idempotency token reports the very
/// topic the first call reported and leaves that one topic behind, while a create the caller
/// did NOT retry is integrated with a topic of its own. Asserted for every create input,
/// because the token's scope is the request, not the shape of it.
#[tokio::test]
async fn a_retried_create_reports_the_one_topic_the_first_call_provisioned() {
    for row in rows() {
        let account = Account::new();
        let case = row.label;
        // The row's own body, with an idempotency token on it: the rule is about the retry,
        // and the token is what makes the second call one.
        let mut body = row.body.clone();
        body["clientToken"] = json!(format!("retried-{case}"));

        let first = account.create_assistant(row.region, body.clone()).await;
        assert_eq!(
            first.status, 200,
            "case {case:?}: expected HTTP 200 for the create, got {} with body {}",
            first.status, first.body
        );
        let assistant_id = first
            .string("/assistant/assistantId")
            .unwrap_or_else(|| panic!("case {case:?}: no assistantId in {}", first.body));
        let reported = first
            .string(ASSISTANT_TOPIC)
            .unwrap_or_else(|| panic!("case {case:?}: no topicIntegrationArn in {}", first.body));

        let retried = account.create_assistant(row.region, body).await;
        assert_eq!(
            retried.status, 200,
            "case {case:?}: expected HTTP 200 for the retry, got {} with body {}",
            retried.status, retried.body
        );
        let retried_id = retried.string("/assistant/assistantId");
        assert_eq!(
            retried_id.as_deref(),
            Some(assistant_id.as_str()),
            "case {case:?}: expected the retry to answer with assistant {assistant_id:?}, \
             got {retried_id:?}"
        );
        let retried_topic = retried.string(ASSISTANT_TOPIC);
        assert_eq!(
            retried_topic.as_ref(),
            Some(&reported),
            "case {case:?}: expected the retry to report the topic {reported:?}, \
             got {retried_topic:?}"
        );
        let held = account.topics(row.region).await;
        assert_eq!(
            held,
            BTreeSet::from([reported.clone()]),
            "case {case:?}: expected the retry to leave the one topic {reported:?} behind, \
             got {held:?}"
        );

        // And the contrast that keeps the assertion above from being about a value the
        // service answers for everything: a create of its own is integrated with a topic of
        // its own, and both topics exist.
        let other = account
            .create_assistant(
                row.region,
                json!({ "clientToken": format!("other-{case}"), "name": "another-assistant", "type": "AGENT" }),
            )
            .await;
        assert_eq!(
            other.status, 200,
            "case {case:?}: expected HTTP 200 for the second create, got {} with body {}",
            other.status, other.body
        );
        let other_topic = other
            .string(ASSISTANT_TOPIC)
            .unwrap_or_else(|| panic!("case {case:?}: no topicIntegrationArn in {}", other.body));
        assert_ne!(
            other_topic, reported,
            "case {case:?}: expected the second assistant to report a topic of its own, \
             got {reported:?} twice"
        );
        let held = account.topics(row.region).await;
        assert_eq!(
            held,
            BTreeSet::from([reported.clone(), other_topic.clone()]),
            "case {case:?}: expected Amazon SNS to hold exactly the two assistants' topics \
             ({reported:?}, {other_topic:?}), got {held:?}"
        );
        for (owner, topic) in [("retried", &reported), ("second", &other_topic)] {
            let resolved = account.resolved_topic(row.region, topic).await;
            assert_eq!(
                resolved.as_ref(),
                Some(topic),
                "case {case:?}/{owner}: expected Amazon SNS to hold {topic:?}, got {resolved:?}"
            );
        }
    }
}
