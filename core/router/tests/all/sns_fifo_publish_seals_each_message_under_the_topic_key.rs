// SPDX-License-Identifier: CC0-1.0

//! A publish to a FIFO Amazon SNS topic encrypted with a customer managed KMS key, driven over
//! the assembled `MultiServiceRouter` with KMS, SNS and Amazon SQS mounted on one engine — so
//! what a client sees is what this suite asserts.
//!
//! The RULE asserted here: a topic carrying `KmsMasterKeyId` has every message published to it
//! sealed under a data key Amazon SNS asks KMS to generate under that key, whatever the TYPE of
//! the topic — and a data key is generated only under a SYMMETRIC ENCRYPTION key ("for
//! encrypting, decrypting, re-encrypting, and generating data keys, the KeyUsage must be
//! ENCRYPT_DECRYPT", `smithy_query(query="doc",shape="InvalidKeyUsageException")`; "you must use
//! a symmetric encryption KMS key to encrypt data keys. You cannot use an asymmetric KMS key or
//! a key in a custom key store", `smithy_query(query="doc",shape="GenerateDataKey")`). So a FIFO
//! topic whose key is of any other kind takes no message at all: the publish is refused 400
//! `ParameterValueInvalid`, relaying KMS's own sentence and its `InvalidKeyUsageException`, the
//! subscribed FIFO queue receives nothing, and none of the FIFO ordering state the topic owns is
//! spent — no `SequenceNumber` is handed out and no deduplication token is remembered — while a
//! FIFO topic on a symmetric encryption key publishes, sequences and delivers normally.
//!
//! What this adds to its sibling
//! `core/router/tests/all/sns_publish_refuses_a_topic_key_that_seals_no_data_key.rs`, which
//! asserts the same rule over STANDARD topics, is the topic type the rule generalises over and
//! the FIFO state that a refusal must leave untouched: the sequence run advances once per
//! ACCEPTED message, and a refused publish remembers no `MessageDeduplicationId`, so the same
//! publish repeated once the topic stands on a symmetric key is delivered rather than swallowed
//! as a duplicate of the refused one.
//!
//! The rows differ along what the rule generalises over: the KIND of key the FIFO topic names
//! (the symmetric encryption spec that does seal messages, the asymmetric RSA and
//! elliptic-curve specs, and an HMAC spec — the specs and usages `CreateKey` admits,
//! `smithy_query(query="doc",shape="CreateKeyRequest",member="KeySpec")`, including specs the
//! recorded probe never named), the FORM the topic names its key by (a key id, a key ARN, an
//! alias name) and which operation writes the message (`Publish` and `PublishBatch`, both of
//! which seal a message under the topic's key and both of which sequence a FIFO topic).
//!
//! The delivery legs read what a subscribed queue holds by POLLING it, so no outcome depends on
//! how fast the host runs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode};

/// The Region every call here is signed for, and so the Region the keys, the topics and the
/// queues belong to.
const REGION: &str = "us-east-1";

/// How long a poll waits between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How long a queue that must have taken NOTHING is watched for: an absence has no arrival to
/// poll for, so it is re-read over a window instead of once. Many times [`POLL_INTERVAL`], so
/// the window stays a window on a loaded host.
const EMPTY_WINDOW: Duration = Duration::from_secs(1);

/// How long an arrival is given before the suite gives up: far longer than any clock-owed
/// transition on this path, so a loaded host cannot decide the outcome.
const DEADLINE: Duration = Duration::from_secs(60);

/// The metadata block an AWS error carries, which a relayed KMS refusal ends with.
const RELAY_TAIL: &str = "; Proxy: null)";

/// KMS's own error code for a key that cannot perform the operation asked of it, which the
/// relayed metadata block reports.
const KMS_INVALID_KEY_USAGE: &str = "InvalidKeyUsageException";

/// The awsQuery error code a publish refused for the topic's key kind answers with: the code
/// `InvalidParameterValueException` carries
/// (`smithy_query(query="shape",shape="InvalidParameterValueException")`).
const PARAMETER_VALUE_INVALID: &str = "ParameterValueInvalid";

/// The service principal Amazon SNS delivers to a subscribed queue as, which a queue policy has
/// to grant for a notification to reach the queue at all.
const SNS_PRINCIPAL: &str = "sns.amazonaws.com";

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_kms_trentservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One SNS operation over its awsQuery wire, with whatever status it answered.
async fn sns(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-03-31");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sns.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("sns"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One SNS operation that must succeed, answering its XML body.
async fn sns_ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = sns(router, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from SNS {action}, got {status} with {body}"
    );
    body
}

/// One awsJson call, over the target prefix the service's protocol names.
async fn json_call(
    router: &MultiServiceRouter,
    service: &str,
    target_prefix: &str,
    version: &str,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", format!("application/x-amz-json-{version}"))
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(service))
        .body(Bytes::from(
            serde_json::to_vec(request).expect("the request serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// One KMS operation that must succeed.
async fn kms_ok(router: &MultiServiceRouter, case: &str, operation: &str, request: Value) -> Value {
    let (status, parsed) =
        json_call(router, "kms", "TrentService", "1.1", operation, &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from KMS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One Amazon SQS operation that must succeed.
async fn sqs_ok(router: &MultiServiceRouter, case: &str, operation: &str, request: Value) -> Value {
    let (status, parsed) = json_call(router, "sqs", "AmazonSQS", "1.0", operation, &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from SQS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One kind of KMS key a topic can be put on: the key spec and the key usage `CreateKey` minted
/// it with, which together decide whether a data key can be generated under it.
#[derive(Debug, Clone, Copy)]
struct KeyKind {
    /// The `KeySpec` the key was created with.
    key_spec: &'static str,
    /// The `KeyUsage` the key was created with — "the KeyUsage value of an asymmetric key must
    /// be SIGN_VERIFY, ENCRYPT_DECRYPT or KEY_AGREEMENT" and an HMAC key's must be
    /// GENERATE_VERIFY_MAC (`smithy_query(query="doc",shape="CreateKeyRequest",member="KeyUsage")`).
    key_usage: &'static str,
}

/// The symmetric encryption kind, which is the ONE kind a data key is generated under — the
/// control every refusing row is read against.
const SYMMETRIC: KeyKind = KeyKind {
    key_spec: "SYMMETRIC_DEFAULT",
    key_usage: "ENCRYPT_DECRYPT",
};

/// The elliptic-curve signing kind: a key whose usage is not encryption and decryption at all,
/// which is the kind the recorded probe put its FIFO topic on.
const ECC_SIGNING: KeyKind = KeyKind {
    key_spec: "ECC_NIST_P256",
    key_usage: "SIGN_VERIFY",
};

/// Why no data key can be generated under a key of some kind, as KMS words it. `None` for a kind
/// a data key IS generated under.
#[derive(Debug, Clone, Copy)]
enum NoDataKey {
    /// The key's usage is not encryption and decryption at all, which KMS words naming the key,
    /// its usage and the operation that usage is not valid for.
    WrongUsage,
    /// The usage is encryption and decryption, but the key's material is not a symmetric
    /// encryption key, which KMS words in fixed text naming no key.
    NotSymmetric,
}

impl NoDataKey {
    /// KMS's own sentence for this class, for the key `key` of the kind `kind`.
    fn sentence(self, key: &Key, kind: KeyKind) -> String {
        match self {
            Self::WrongUsage => format!(
                "{} key usage is {} which is not valid for GenerateDataKey.",
                key.arn, kind.key_usage
            ),
            // Fixed text naming no key: what is wrong is the KIND of key the topic named, and
            // the caller already holds that key's identifier.
            Self::NotSymmetric => {
                "You cannot generate a data key with an asymmetric CMK".to_string()
            }
        }
    }
}

/// The kinds of key a FIFO topic can be put on, and what a publish to such a topic must answer.
///
/// `ECC_NIST_P256` with `SIGN_VERIFY` is the row the recorded probe named; the others are the
/// rest of the class, including specs that probe never named.
const KINDS: &[(KeyKind, Option<NoDataKey>)] = &[
    (SYMMETRIC, None),
    (ECC_SIGNING, Some(NoDataKey::WrongUsage)),
    (
        KeyKind {
            key_spec: "ECC_NIST_P521",
            key_usage: "SIGN_VERIFY",
        },
        Some(NoDataKey::WrongUsage),
    ),
    (
        KeyKind {
            key_spec: "RSA_2048",
            key_usage: "ENCRYPT_DECRYPT",
        },
        Some(NoDataKey::NotSymmetric),
    ),
    (
        KeyKind {
            key_spec: "HMAC_384",
            key_usage: "GENERATE_VERIFY_MAC",
        },
        Some(NoDataKey::WrongUsage),
    ),
];

/// Both operations that write a message to a topic: each resolves the topic's key and asks KMS
/// for the data key before it accepts anything, and each sequences a FIFO topic's message.
const WRITERS: &[&str] = &["Publish", "PublishBatch"];

/// Which spelling of a key's identity the topic's `KmsMasterKeyId` names it by: the forms KMS
/// resolves a `KeyId` member in — "a key ID, key ARN, alias name, or alias ARN"
/// (`smithy_query(query="doc",shape="GenerateDataKeyRequest",member="KeyId")`).
#[derive(Debug, Clone, Copy)]
enum NamedBy {
    KeyId,
    KeyArn,
    Alias,
}

/// The forms a topic's `KmsMasterKeyId` can name its key by, with how each reads.
const NAMINGS: &[(&str, NamedBy)] = &[
    ("a key id", NamedBy::KeyId),
    ("a key ARN", NamedBy::KeyArn),
    ("an alias name", NamedBy::Alias),
];

/// A customer managed key this suite minted, in each of the forms a topic can name it by.
struct Key {
    id: String,
    arn: String,
    alias: String,
}

impl Key {
    /// The spelling `named_by` asks for.
    fn named(&self, named_by: NamedBy) -> &str {
        match named_by {
            NamedBy::KeyId => &self.id,
            NamedBy::KeyArn => &self.arn,
            NamedBy::Alias => &self.alias,
        }
    }
}

/// A key KMS minted for this suite with the spec and usage `kind` names, with an alias of its
/// own pointing at it.
async fn given_key(router: &MultiServiceRouter, case: &str, alias: &str, kind: KeyKind) -> Key {
    let created = kms_ok(
        router,
        case,
        "CreateKey",
        json!({"KeySpec": kind.key_spec, "KeyUsage": kind.key_usage}),
    )
    .await;
    let metadata = &created["KeyMetadata"];
    assert_eq!(
        (
            metadata["KeySpec"].as_str(),
            metadata["KeyUsage"].as_str(),
            metadata["KeyState"].as_str(),
        ),
        (
            Some(kind.key_spec),
            Some(kind.key_usage),
            // The kind is what this suite varies, so the key is created in the one state that
            // admits cryptographic operations: nothing else may decide the publish.
            Some("Enabled"),
        ),
        "case {case:?}: expected KMS to report the key it was asked for, got {created}"
    );
    let key = Key {
        id: metadata["KeyId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no KeyMetadata.KeyId in {created}"))
            .to_string(),
        arn: metadata["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no KeyMetadata.Arn in {created}"))
            .to_string(),
        alias: alias.to_string(),
    };
    kms_ok(
        router,
        case,
        "CreateAlias",
        json!({"AliasName": alias, "TargetKeyId": key.id}),
    )
    .await;
    key
}

/// A FIFO topic called `<name>.fifo` encrypted under the key `master_key_id` names, in whatever
/// form that identifier spells it.
///
/// `content_based_deduplication` says whether the topic derives each message's
/// `MessageDeduplicationId` from its body, which is how a publish to it needs no deduplication
/// token of its own. Answers the topic's ARN.
async fn given_fifo_topic(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    master_key_id: &str,
    content_based_deduplication: bool,
) -> String {
    let mut members: Vec<(String, String)> = vec![
        ("Name".to_string(), format!("{name}.fifo")),
        ("Attributes.entry.1.key".to_string(), "FifoTopic".to_string()),
        ("Attributes.entry.1.value".to_string(), "true".to_string()),
        (
            "Attributes.entry.2.key".to_string(),
            "KmsMasterKeyId".to_string(),
        ),
        (
            "Attributes.entry.2.value".to_string(),
            master_key_id.to_string(),
        ),
    ];
    if content_based_deduplication {
        members.push((
            "Attributes.entry.3.key".to_string(),
            "ContentBasedDeduplication".to_string(),
        ));
        members.push(("Attributes.entry.3.value".to_string(), "true".to_string()));
    }
    let borrowed: Vec<(&str, &str)> = members
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let created = sns_ok(router, case, "CreateTopic", &borrowed).await;
    element(&created, "TopicArn")
}

/// The queue policy AWS documents for a queue subscribed to an SNS topic: the service principal,
/// allowed `sqs:SendMessage` on that queue.
fn grant_to_sns(queue_arn: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowSNSDelivery",
            "Effect": "Allow",
            "Principal": {"Service": SNS_PRINCIPAL},
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
        }],
    })
    .to_string()
}

/// A FIFO queue called `<name>.fifo` a FIFO topic may deliver to, carrying the policy that
/// grants the delivery: its url and the ARN a subscription names it by.
async fn given_fifo_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> (String, String) {
    let created = sqs_ok(
        router,
        case,
        "CreateQueue",
        json!({
            "QueueName": format!("{name}.fifo"),
            "Attributes": {"FifoQueue": "true", "ContentBasedDeduplication": "true"},
        }),
    )
    .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let reported = sqs_ok(
        router,
        case,
        "GetQueueAttributes",
        json!({"QueueUrl": url, "AttributeNames": ["QueueArn"]}),
    )
    .await;
    let arn = reported["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {reported}"))
        .to_string();
    sqs_ok(
        router,
        case,
        "SetQueueAttributes",
        json!({"QueueUrl": url, "Attributes": {"Policy": grant_to_sns(&arn)}}),
    )
    .await;
    (url, arn)
}

/// Subscribe the FIFO queue `queue_arn` to `topic`, delivering the body the publisher sent
/// rather than an envelope around it.
async fn subscribe(router: &MultiServiceRouter, case: &str, topic: &str, queue_arn: &str) {
    let subscribed = sns_ok(
        router,
        case,
        "Subscribe",
        &[
            ("TopicArn", topic),
            ("Protocol", "sqs"),
            ("Endpoint", queue_arn),
            ("Attributes.entry.1.key", "RawMessageDelivery"),
            ("Attributes.entry.1.value", "true"),
        ],
    )
    .await;
    assert!(
        element(&subscribed, "SubscriptionArn").contains(':'),
        "case {case:?}: an SQS subscription is confirmed at once, got {subscribed}"
    );
}

/// What one write of a message to a FIFO topic answered.
#[derive(Debug)]
struct Written {
    /// The HTTP status of the answer.
    status: u16,
    /// The awsQuery error code, or `""` on a success envelope.
    code: String,
    /// The message ids the answer reports — none, for a refused write.
    message_ids: Vec<String>,
    /// The `SequenceNumber`s the answer reports: one per message a FIFO topic sequenced.
    sequence_numbers: Vec<String>,
    /// The refusal sentence, or `""` on a success envelope.
    sentence: String,
}

/// Write `body` to the FIFO topic `topic` through the operation `writer` names, in the message
/// group `group` and under the deduplication token `deduplication_id` where the row carries one.
async fn write_message(
    router: &MultiServiceRouter,
    writer: &str,
    topic: &str,
    body: &str,
    group: &str,
    deduplication_id: Option<&str>,
) -> Written {
    let mut members: Vec<(String, String)> = match writer {
        "Publish" => vec![
            ("TopicArn".to_string(), topic.to_string()),
            ("Message".to_string(), body.to_string()),
            ("MessageGroupId".to_string(), group.to_string()),
        ],
        "PublishBatch" => vec![
            ("TopicArn".to_string(), topic.to_string()),
            (
                "PublishBatchRequestEntries.member.1.Id".to_string(),
                "only".to_string(),
            ),
            (
                "PublishBatchRequestEntries.member.1.Message".to_string(),
                body.to_string(),
            ),
            (
                "PublishBatchRequestEntries.member.1.MessageGroupId".to_string(),
                group.to_string(),
            ),
        ],
        other => panic!("no writer called {other:?}"),
    };
    if let Some(deduplication_id) = deduplication_id {
        let member = match writer {
            "Publish" => "MessageDeduplicationId".to_string(),
            _ => "PublishBatchRequestEntries.member.1.MessageDeduplicationId".to_string(),
        };
        members.push((member, deduplication_id.to_string()));
    }
    let borrowed: Vec<(&str, &str)> = members
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let (status, text) = sns(router, writer, &borrowed).await;
    let (code, sentence) = if status == 200 {
        (String::new(), String::new())
    } else {
        (
            elements(&text, "Code").into_iter().next().unwrap_or_default(),
            elements(&text, "Message")
                .into_iter()
                .next()
                .unwrap_or_default(),
        )
    };
    Written {
        status,
        code,
        message_ids: elements(&text, "MessageId"),
        sequence_numbers: elements(&text, "SequenceNumber"),
        sentence,
    }
}

/// Assert that `message` is KMS's own sentence for the class the publish was refused in, relayed
/// with the metadata block of the KMS call that failed: the refusing service, the status it
/// refused with and KMS's OWN error code.
fn assert_relayed(case: &str, message: &str, sentence: &str) {
    assert!(
        message.starts_with(sentence),
        "case {case:?}: expected the refusal to open with KMS's own sentence {sentence:?}, got \
         {message:?}"
    );
    let metadata = format!(
        " (Service: AWSKMS; Status Code: 400; Error Code: {KMS_INVALID_KEY_USAGE}; Request ID: "
    );
    assert!(
        message[sentence.len()..].starts_with(&metadata),
        "case {case:?}: expected the relayed metadata block {metadata:?} after the sentence, got \
         {message:?}"
    );
    assert!(
        message.ends_with(RELAY_TAIL),
        "case {case:?}: expected the relayed metadata block to end with {RELAY_TAIL:?}, got \
         {message:?}"
    );
}

/// The `SequenceNumber` a FIFO publish was answered, as the number it is: "a large,
/// non-consecutive number that Amazon SNS assigns to each message … The length of SequenceNumber
/// is 128 bits" (`smithy_query(query="doc",shape="PublishResponse",member="SequenceNumber")`), so
/// a plain decimal of that scale carrying no leading zero.
fn sequence_number(case: &str, written: &Written) -> u128 {
    assert_eq!(
        written.sequence_numbers.len(),
        1,
        "case {case:?}: a publish to a FIFO topic is answered exactly one SequenceNumber, got \
         {written:?}"
    );
    let reported = &written.sequence_numbers[0];
    assert!(
        reported.len() >= 20 && !reported.starts_with('0'),
        "case {case:?}: expected a large SequenceNumber written as a plain decimal, got \
         {reported:?}"
    );
    reported
        .parse::<u128>()
        .unwrap_or_else(|_| panic!("case {case:?}: SequenceNumber {reported:?} is not a number"))
}

/// One look at the queue at `url`: the bodies it handed over, which may be none, each taken off
/// the queue, paired with the message group the queue reports for it.
async fn taken_off(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<(String, String)> {
    let answer = sqs_ok(
        router,
        case,
        "ReceiveMessage",
        json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "MessageSystemAttributeNames": ["All"],
        }),
    )
    .await;
    let messages = answer["Messages"].as_array().cloned().unwrap_or_default();
    let mut held = Vec::new();
    for message in messages {
        let group = message["Attributes"]["MessageGroupId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        held.push((
            message["Body"].as_str().unwrap_or_default().to_string(),
            group,
        ));
        let receipt = message["ReceiptHandle"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no ReceiptHandle in {message}"));
        sqs_ok(
            router,
            case,
            "DeleteMessage",
            json!({"QueueUrl": url, "ReceiptHandle": receipt}),
        )
        .await;
    }
    held
}

/// POLL the queue at `url` until it has handed over `expected` messages, answering them in the
/// order they were received. The wait is for the CONDITION rather than for a time.
async fn received(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    expected: usize,
) -> Vec<(String, String)> {
    let deadline = Instant::now() + DEADLINE;
    let mut held: Vec<(String, String)> = Vec::new();
    loop {
        held.extend(taken_off(router, case, url).await);
        if held.len() >= expected {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {expected} message(s) on the queue, got {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The messages that ever turn up on the queue at `url` while it is watched over
/// [`EMPTY_WINDOW`]: what a queue that must hold nothing is asserted empty by. An absence has no
/// arrival to poll for, so it is re-read over a window instead of once.
///
/// The window is abandoned the moment a body turns up, which is what the caller asserts on.
async fn nothing_arrives(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
) -> Vec<(String, String)> {
    let until = Instant::now() + EMPTY_WINDOW;
    let mut seen: Vec<(String, String)> = Vec::new();
    loop {
        seen.extend(taken_off(router, case, url).await);
        if !seen.is_empty() || Instant::now() >= until {
            return seen;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A FIFO topic is judged by the same key condition every other topic is: a key no data key can
/// be generated under takes no message, whichever operation writes it and whichever form the
/// topic names the key by.
#[tokio::test]
async fn a_fifo_publish_is_refused_when_the_topics_key_seals_no_data_key() {
    let router = build_router();

    for (index, (kind, no_data_key)) in KINDS.iter().enumerate() {
        // The FORM the topic names its key by is rotated across the kinds, so every form is
        // exercised on an accepted kind and on a refused one without minting a key per pair.
        let (naming, named_by) = NAMINGS[index % NAMINGS.len()];
        for writer in WRITERS {
            let case = format!(
                "{writer} to a FIFO topic naming its {} / {} key by {naming}",
                kind.key_spec, kind.key_usage
            );
            let slug = format!("{index}-{}", writer.to_lowercase());
            let key = given_key(&router, &case, &format!("alias/fifo-data-key-{slug}"), *kind).await;
            let topic = given_fifo_topic(
                &router,
                &case,
                &format!("fifo-sse-kind-{slug}"),
                key.named(named_by),
                true,
            )
            .await;

            let written =
                write_message(&router, writer, &topic, "sealed", "orders", None).await;
            match no_data_key {
                None => {
                    assert_eq!(
                        (written.status, written.code.as_str()),
                        (200, ""),
                        "case {case:?}: a write to a FIFO topic on a symmetric encryption key \
                         must be accepted, got {written:?}"
                    );
                    assert_eq!(
                        written.message_ids.len(),
                        1,
                        "case {case:?}: an accepted write reports one MessageId, got {written:?}"
                    );
                    sequence_number(&case, &written);
                }
                Some(no_data_key) => {
                    assert_eq!(
                        (written.status, written.code.as_str()),
                        (400, PARAMETER_VALUE_INVALID),
                        "case {case:?}: expected the write refused {PARAMETER_VALUE_INVALID} at \
                         HTTP 400, got {written:?}"
                    );
                    assert!(
                        written.message_ids.is_empty(),
                        "case {case:?}: a refused write seals nothing, so it must report no \
                         MessageId, got {written:?}"
                    );
                    assert!(
                        written.sequence_numbers.is_empty(),
                        "case {case:?}: a refused write sequences nothing, so it must report no \
                         SequenceNumber, got {written:?}"
                    );
                    assert_relayed(&case, &written.sentence, &no_data_key.sentence(&key, *kind));
                }
            }
        }
    }
}

/// Two FIFO topics side by side, one on an elliptic-curve signing key and one on a symmetric
/// encryption key: the first takes nothing and delivers nothing, while the second publishes,
/// sequences and delivers — the key each topic carries decides its own publishes and nothing
/// about the other's.
#[tokio::test]
async fn a_fifo_topic_on_a_signing_key_delivers_nothing_while_its_symmetric_twin_delivers() {
    let router = build_router();
    let case = "twin FIFO topics on an ECC signing key and a symmetric encryption key";

    let signing = given_key(&router, case, "alias/fifo-twin-signing", ECC_SIGNING).await;
    let symmetric = given_key(&router, case, "alias/fifo-twin-symmetric", SYMMETRIC).await;
    let signing_topic =
        given_fifo_topic(&router, case, "fifo-twin-signing", &signing.arn, true).await;
    let symmetric_topic =
        given_fifo_topic(&router, case, "fifo-twin-symmetric", &symmetric.arn, true).await;
    let (signing_url, signing_queue) = given_fifo_queue(&router, case, "fifo-twin-signing").await;
    let (symmetric_url, symmetric_queue) =
        given_fifo_queue(&router, case, "fifo-twin-symmetric").await;
    subscribe(&router, case, &signing_topic, &signing_queue).await;
    subscribe(&router, case, &symmetric_topic, &symmetric_queue).await;

    // The topic on the signing key: refused, with nothing sequenced and nothing to deliver.
    let refused = write_message(
        &router,
        "Publish",
        &signing_topic,
        "under the signing key",
        "orders",
        None,
    )
    .await;
    assert_eq!(
        (refused.status, refused.code.as_str()),
        (400, PARAMETER_VALUE_INVALID),
        "case {case:?}: the publish to the topic on the signing key must be refused, got \
         {refused:?}"
    );
    assert_relayed(
        case,
        &refused.sentence,
        &NoDataKey::WrongUsage.sentence(&signing, ECC_SIGNING),
    );

    // The symmetric twin, one message per group: each is accepted, sequenced and delivered with
    // the group it was published in.
    let published: &[(&str, &str)] = &[
        ("first of orders", "orders"),
        ("second of orders", "orders"),
        ("only of shipments", "shipments"),
    ];
    let mut numbers: Vec<u128> = Vec::new();
    for (body, group) in published {
        let written = write_message(&router, "Publish", &symmetric_topic, body, group, None).await;
        assert_eq!(
            (written.status, written.code.as_str()),
            (200, ""),
            "case {case:?}: the publish of {body:?} to the symmetric twin must be accepted, got \
             {written:?}"
        );
        numbers.push(sequence_number(case, &written));
    }
    assert!(
        numbers.windows(2).all(|pair| pair[0] < pair[1]),
        "case {case:?}: the sequence run only moves forward, so each message's number must be \
         above the last, got {numbers:?}"
    );

    let held = received(&router, case, &symmetric_url, published.len()).await;
    assert_eq!(
        held,
        published
            .iter()
            .map(|(body, group)| ((*body).to_string(), (*group).to_string()))
            .collect::<Vec<_>>(),
        "case {case:?}: the symmetric twin's subscriber must receive every message in the group \
         it was published in, got {held:?}"
    );

    let withheld = nothing_arrives(&router, case, &signing_url).await;
    assert!(
        withheld.is_empty(),
        "case {case:?}: a refused publish seals and delivers nothing, so the queue subscribed to \
         the topic on the signing key must stay empty, got {withheld:?}"
    );
}

/// A refused publish spends none of the FIFO state the topic owns: the sequence run advances
/// once per ACCEPTED message, and no deduplication token is remembered for a message that was
/// never published — so moving the topic onto a symmetric encryption key and repeating the same
/// publish delivers it rather than swallowing it as a duplicate.
#[tokio::test]
async fn a_refused_fifo_publish_spends_no_sequence_number_and_remembers_no_deduplication_token() {
    let router = build_router();
    let case = "a FIFO topic moved off a signing key onto a symmetric encryption key";

    let signing = given_key(&router, case, "alias/fifo-spends-signing", ECC_SIGNING).await;
    let symmetric = given_key(&router, case, "alias/fifo-spends-symmetric", SYMMETRIC).await;
    // Neither topic derives its deduplication token from the body, so every publish below
    // carries its own: the token is what this test follows.
    let accepting = given_fifo_topic(&router, case, "fifo-spends-twin", &symmetric.arn, false).await;
    let refusing = given_fifo_topic(&router, case, "fifo-spends-moved", &signing.arn, false).await;
    let (url, queue_arn) = given_fifo_queue(&router, case, "fifo-spends-moved").await;
    subscribe(&router, case, &refusing, &queue_arn).await;

    // Two accepted publishes to the other topic measure the unit the run advances by, without
    // anything being refused in between.
    let first = write_message(&router, "Publish", &accepting, "one", "orders", Some("d1")).await;
    let second = write_message(&router, "Publish", &accepting, "two", "orders", Some("d2")).await;
    let (first, second) = (
        sequence_number(case, &first),
        sequence_number(case, &second),
    );
    let step = second - first;
    assert!(
        step > 0,
        "case {case:?}: the run must advance for each accepted message, got {first} then {second}"
    );

    // Three refusals, each asking for a data key the topic's key cannot generate.
    for attempt in 1..=3 {
        let refused = write_message(
            &router,
            "Publish",
            &refusing,
            "withheld",
            "orders",
            Some("withheld-token"),
        )
        .await;
        assert_eq!(
            (refused.status, refused.code.as_str()),
            (400, PARAMETER_VALUE_INVALID),
            "case {case:?} (attempt {attempt}): the publish must be refused, got {refused:?}"
        );
        assert!(
            refused.sequence_numbers.is_empty(),
            "case {case:?} (attempt {attempt}): a refused publish is answered no SequenceNumber, \
             got {refused:?}"
        );
    }

    // The next ACCEPTED message gets the number the run was already at, advanced by that same
    // unit: the refusals in between spent nothing.
    let third = write_message(&router, "Publish", &accepting, "three", "orders", Some("d3")).await;
    let third = sequence_number(case, &third);
    assert_eq!(
        third - second,
        step,
        "case {case:?}: the run advances once per accepted message, so the refusals must leave no \
         gap: got {second} then {third} against a unit of {step}"
    );

    // The client's own fix, through the topic's own attribute: the refused publishes remembered
    // no token, so the same message under the same token is published and DELIVERED.
    sns_ok(
        &router,
        case,
        "SetTopicAttributes",
        &[
            ("TopicArn", refusing.as_str()),
            ("AttributeName", "KmsMasterKeyId"),
            ("AttributeValue", symmetric.arn.as_str()),
        ],
    )
    .await;
    let accepted = write_message(
        &router,
        "Publish",
        &refusing,
        "withheld",
        "orders",
        Some("withheld-token"),
    )
    .await;
    assert_eq!(
        (accepted.status, accepted.code.as_str()),
        (200, ""),
        "case {case:?}: the publish after the topic was moved onto a symmetric encryption key \
         must be accepted, got {accepted:?}"
    );
    let held = received(&router, case, &url, 1).await;
    assert_eq!(
        held,
        vec![("withheld".to_string(), "orders".to_string())],
        "case {case:?}: a token no accepted publish ever used cannot suppress this message, so \
         the subscriber must receive it, got {held:?}"
    );

    // And the token the ACCEPTED publish did remember suppresses the next copy: it is answered
    // the ids of the copy that was delivered, and the subscriber receives nothing more.
    let duplicate = write_message(
        &router,
        "Publish",
        &refusing,
        "withheld",
        "orders",
        Some("withheld-token"),
    )
    .await;
    assert_eq!(
        (
            duplicate.status,
            duplicate.message_ids.clone(),
            duplicate.sequence_numbers.clone()
        ),
        (200, accepted.message_ids, accepted.sequence_numbers),
        "case {case:?}: a duplicate is accepted with the ids of the copy that was delivered, got \
         {duplicate:?}"
    );
    let trailing = nothing_arrives(&router, case, &url).await;
    assert!(
        trailing.is_empty(),
        "case {case:?}: a duplicate is not delivered, so nothing more may reach the subscriber, \
         got {trailing:?}"
    );
}
