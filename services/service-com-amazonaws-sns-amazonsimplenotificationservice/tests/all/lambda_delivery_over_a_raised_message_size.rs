// SPDX-License-Identifier: CC0-1.0

//! What a topic's own `MaximumMessageSize` decides about a publish, end to end: which bodies
//! the topic ACCEPTS, which one it refuses, and that an accepted body reaches the subscribed
//! FUNCTION whole — over the harness `lambda_subscription_delivery.rs` builds (SNS, Lambda and
//! Amazon SQS on one engine), so the delivery is observed where Lambda holds it.
//!
//! The RULE asserted here: the ceiling a publish to a topic is judged against is that topic's
//! own `MaximumMessageSize` — "the maximum size, in bytes, of a message that can be published
//! to the topic. Valid values are 1024 to 1048576 (1 MiB). The default is 262144 (256 KiB)"
//! (`CreateTopicInput$Attributes` doc) — so the attribute moves the ceiling in BOTH directions:
//! a body up to the value the topic reports is accepted, answered with a `MessageId` and
//! delivered to each confirmed subscription byte for byte, and only a body PAST that value is
//! refused `400 InvalidParameter` with `Invalid parameter: Message too long`. The limit the data
//! plane enforces is therefore the same number the control plane reports for the attribute.
//!
//! The rows differ along what the rule generalises over: whether the topic configures the
//! attribute at all, whether the value it configures is above the documented default, between
//! the published bounds or at the documented floor, and how the published body compares to the
//! ceiling in force (inside it, exactly at it, and one byte past it). Each row reads the
//! attribute back before publishing, so a row that passes cannot be one whose topic never held
//! the value, and each accepted row is checked for the DELIVERED bytes (their count and their
//! SHA-256), which is what tells a body delivered whole from one truncated at some other
//! ceiling.
//!
//! The size a message is MEASURED at — its body beside its attributes — is pinned by
//! `validation_rules.rs`; what this suite adds is the ceiling that measurement is compared
//! against and the fan-out of a body larger than the default.

use sha2::{Digest, Sha256};

use crate::lambda_subscription_delivery::{
    emulator, given_function, grant, invoked, publish, quiet, sns, sns_signed, subscribe,
    INVOKE_ACTION, LAMBDA_PROTOCOL, SNS_PRINCIPAL,
};
use crate::platform_applications::entries_of;
use crate::sqs_subscription_delivery::element;

/// The attribute that carries a topic's own ceiling.
const MAXIMUM_MESSAGE_SIZE: &str = "MaximumMessageSize";

/// The documented default of that attribute: "The default is 262144 (256 KiB)"
/// (`CreateTopicInput$Attributes` doc), which is the ceiling a topic configuring none is judged
/// against.
const DOCUMENTED_DEFAULT: usize = 262_144;

/// The published bounds of the attribute's own range: "Valid values are 1024 to 1048576 (1
/// MiB)" (`CreateTopicInput$Attributes` doc) — the smallest and the largest ceiling a topic can
/// be given.
const DOCUMENTED_FLOOR: usize = 1_024;
const DOCUMENTED_CEILING: usize = 1_048_576;

/// The sentence a body past the ceiling in force is refused with, and the code it is refused
/// under, written out here so a change of WORDING fails this suite rather than being followed.
const TOO_LONG_CODE: &str = "InvalidParameter";
const TOO_LONG_SENTENCE: &str = "Invalid parameter: Message too long";

/// One row: the ceiling the topic is created with, the body published to it, and whether that
/// publish is accepted.
struct Row {
    case: &'static str,
    /// The `MaximumMessageSize` the topic carries, and `None` for a topic that configures none
    /// and is therefore judged against the documented default.
    configured: Option<usize>,
    /// The published body's byte count.
    bytes: usize,
    /// Whether the topic takes that body — and so, whether the subscribed function is handed
    /// it.
    accepted: bool,
}

/// The rows, each over a topic of its own.
///
/// The bodies that are DELIVERED are kept inside the span an asynchronous invocation may carry,
/// which is Lambda's own bound rather than this service's: what the rows vary is the SNS
/// ceiling, so the refusals cover the attribute's whole range while the deliveries sit below
/// that unrelated bound.
const ROWS: &[Row] = &[
    Row {
        case: "no attribute, a body at the documented default",
        configured: None,
        bytes: DOCUMENTED_DEFAULT,
        accepted: true,
    },
    Row {
        case: "no attribute, one byte past the documented default",
        configured: None,
        bytes: DOCUMENTED_DEFAULT + 1,
        accepted: false,
    },
    Row {
        case: "a ceiling raised to the documented maximum, a body past the default",
        configured: Some(DOCUMENTED_CEILING),
        bytes: 300_000,
        accepted: true,
    },
    Row {
        case: "a ceiling raised to the documented maximum, a body well past the default",
        configured: Some(DOCUMENTED_CEILING),
        bytes: 600_000,
        accepted: true,
    },
    Row {
        case: "a ceiling raised to the documented maximum, one byte past it",
        configured: Some(DOCUMENTED_CEILING),
        bytes: DOCUMENTED_CEILING + 1,
        accepted: false,
    },
    Row {
        case: "a ceiling between the bounds, a body exactly at it",
        configured: Some(524_288),
        bytes: 524_288,
        accepted: true,
    },
    Row {
        case: "a ceiling between the bounds, one byte past it",
        configured: Some(524_288),
        bytes: 524_289,
        accepted: false,
    },
    Row {
        case: "a ceiling at the documented floor, a body exactly at it",
        configured: Some(DOCUMENTED_FLOOR),
        bytes: DOCUMENTED_FLOOR,
        accepted: true,
    },
    Row {
        case: "a ceiling at the documented floor, one byte past it",
        configured: Some(DOCUMENTED_FLOOR),
        bytes: DOCUMENTED_FLOOR + 1,
        accepted: false,
    },
];

/// A body of exactly `bytes` bytes opening with `marker`, padded with one ASCII letter so its
/// byte count is its character count and no two rows publish the same bytes.
fn body_of(bytes: usize, marker: &str) -> String {
    let mut body = String::with_capacity(bytes);
    body.push_str(marker);
    while body.len() < bytes {
        body.push('x');
    }
    body.truncate(bytes);
    body
}

/// The SHA-256 of `body`, hex-encoded: how a delivered body is compared to the published one
/// without either of them being quoted in an assertion.
fn digest(body: &str) -> String {
    hex::encode(Sha256::digest(body.as_bytes()))
}

/// Every row: the ceiling in force is the topic's own `MaximumMessageSize`, a body inside it is
/// published and delivered whole, and a body past it is refused in the service's own sentence
/// and delivered to nobody.
#[tokio::test]
async fn a_publish_is_judged_against_the_topics_own_maximum_message_size() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let emulator = emulator();

        let name = format!("sized-topic-{index}");
        let configured = row.configured.map(|value| value.to_string());
        let mut created = vec![("Name", name.as_str())];
        if let Some(value) = configured.as_deref() {
            created.push(("Attributes.entry.1.key", MAXIMUM_MESSAGE_SIZE));
            created.push(("Attributes.entry.1.value", value));
        }
        let topic = element(&sns(&emulator, "CreateTopic", &created).await, "TopicArn");

        // What the CONTROL plane reports for the attribute, read before anything is published:
        // the number the rows below hold the data plane to is the one a client reads here.
        let held = entries_of(&sns(&emulator, "GetTopicAttributes", &[("TopicArn", &topic)]).await);
        assert_eq!(
            held.get(MAXIMUM_MESSAGE_SIZE).map(String::as_str),
            configured.as_deref(),
            "case {case:?}: expected the topic to report {configured:?} for \
             {MAXIMUM_MESSAGE_SIZE}, got {:?}",
            held.get(MAXIMUM_MESSAGE_SIZE)
        );

        // The endpoint the accepted bodies have to reach: one function, subscribed over the
        // protocol a topic carrying more than the default may hold, granted the invocation its
        // own policy has to allow.
        let function = format!("sized-probe-{index}");
        let function_arn = given_function(&emulator, &function).await;
        grant(
            &emulator,
            &function,
            "sns-invoke",
            INVOKE_ACTION,
            SNS_PRINCIPAL,
            Some(&topic),
        )
        .await;
        subscribe(&emulator, &topic, LAMBDA_PROTOCOL, &function_arn).await;

        let body = body_of(row.bytes, &format!("row-{index:02}-"));
        assert_eq!(
            body.len(),
            row.bytes,
            "case {case:?}: the row's body must be {} bytes, got {}",
            row.bytes,
            body.len()
        );

        if !row.accepted {
            let (status, answered) =
                sns_signed(&emulator, "Publish", &[("TopicArn", &topic), ("Message", &body)]).await;
            assert_eq!(
                status, 400,
                "case {case:?}: a body of {} bytes is past the ceiling in force and must be \
                 refused, got {status}",
                row.bytes
            );
            assert_eq!(
                (
                    element(&answered, "Code").as_str(),
                    element(&answered, "Message").as_str()
                ),
                (TOO_LONG_CODE, TOO_LONG_SENTENCE),
                "case {case:?}: expected the service's own refusal, got {answered}"
            );
            let events = quiet(&emulator, &function).await;
            assert!(
                events.is_empty(),
                "case {case:?}: a refused publish delivers nothing, got {} event(s)",
                events.len()
            );
            continue;
        }

        let message_id = publish(&emulator, &topic, &[("Message", &body)]).await;
        assert!(
            !message_id.is_empty(),
            "case {case:?}: a body of {} bytes is inside the ceiling in force and must be \
             answered a MessageId",
            row.bytes
        );

        let events = invoked(&emulator, &function, 1).await;
        assert_eq!(
            events.len(),
            1,
            "case {case:?}: expected exactly one invocation of the subscribed function, got {}",
            events.len()
        );
        let record = &events[0]["Records"][0];
        assert_eq!(
            record["Sns"]["MessageId"].as_str(),
            Some(message_id.as_str()),
            "case {case:?}: the event must carry the publish's own MessageId {message_id:?}, got \
             {:?}",
            record["Sns"]["MessageId"].as_str()
        );
        let delivered = record["Sns"]["Message"].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: the event must carry the published message as text")
        });
        assert_eq!(
            delivered.len(),
            body.len(),
            "case {case:?}: the delivered body must be {} bytes, got {}",
            body.len(),
            delivered.len()
        );
        assert_eq!(
            digest(delivered),
            digest(&body),
            "case {case:?}: the delivered body must be the published one byte for byte, got the \
             digest {} for {} bytes",
            digest(delivered),
            delivered.len()
        );
    }
}
