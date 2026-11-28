// SPDX-License-Identifier: CC0-1.0

//! A write of a message to an Amazon SNS topic encrypted with a customer managed KMS key is
//! refused when that key cannot have a data key generated under it at all, driven over the
//! assembled `MultiServiceRouter` with KMS, SNS and Amazon SQS mounted on one engine — so what
//! a client sees is what this suite asserts.
//!
//! The RULE asserted here: a topic carrying `KmsMasterKeyId` has every message published to it
//! sealed under a data key Amazon SNS asks KMS to generate under that key, and a data key is
//! generated only under a SYMMETRIC ENCRYPTION key — "for encrypting, decrypting,
//! re-encrypting, and generating data keys, the KeyUsage must be ENCRYPT_DECRYPT"
//! (`smithy_query(query="doc",shape="InvalidKeyUsageException")`) and "you must use a symmetric
//! encryption KMS key to encrypt data keys. You cannot use an asymmetric KMS key or a key in a
//! custom key store" (`smithy_query(query="doc",shape="GenerateDataKey")`). So a topic whose key
//! is of any other kind takes no message, whatever state that key is in: the publish is refused
//! 400 `ParameterValueInvalid`, the class a request member whose value "doesn't abide by the
//! specification" is answered in
//! (`smithy_query(query="shape",shape="InvalidParameterValueException")`), and nothing is
//! reported as published.
//!
//! Amazon SNS does not word that refusal itself: the call that failed is its own call to KMS, so
//! the message is KMS's OWN sentence for the class — the fixed text KMS answers a data key asked
//! of an asymmetric key with, and for a key whose usage is not encryption and decryption at all
//! the sentence naming that usage and the operation it is not valid for — followed by the
//! metadata block an AWS error carries, naming KMS as the refusing service, the status it
//! refused with, KMS's own `InvalidKeyUsageException` code and the id of the ONE refused call.
//!
//! The rows differ along what the rule generalises over: the KIND of key the topic names — the
//! key spec and the key usage it was created with, over the asymmetric RSA and elliptic-curve
//! specs, an HMAC spec and the symmetric encryption spec that does seal messages — the FORM the
//! topic names its key by (a key id, a key ARN, an alias name) and which operation writes the
//! message (`Publish` and `PublishBatch`, both of which seal a message under the topic's key).
//! The key specs and usages are the ones KMS's own `CreateKey` admits
//! (`smithy_query(query="doc",shape="CreateKeyRequest",member="KeySpec")`), and the rows include
//! specs the recorded probe never named.
//!
//! The recovery leg is a client's own fix: `SetTopicAttributes` moves the topic onto a symmetric
//! encryption key and the same publish is accepted, with a message id of the shape SNS mints —
//! so the refusal was the key's own kind at the moment of the publish and not a state the topic
//! was left in.
//!
//! These rows live in this crate rather than beside the SNS crate's own
//! `tests/all/topic_encryption_key_state.rs` siblings because that crate still roots its
//! integration tests at a hand-declared `tests/all.rs`, which a fix may not edit; the router's
//! `tests/all/` picks a new suite up with nothing to declare. The delivery leg reads what a
//! subscribed queue holds by POLLING it, so no outcome depends on how fast the host runs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{element, elements, form_encode};

/// The Region every call here is signed for, and so the Region the keys and the topics belong
/// to.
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

/// A customer managed key this suite minted, in each of the forms a topic can name it by.
struct Key {
    id: String,
    arn: String,
    alias: String,
}

/// Which spelling of a key's identity the topic's `KmsMasterKeyId` names it by: the forms KMS
/// resolves a `KeyId` member in — "a key ID, key ARN, alias name, or alias ARN"
/// (`smithy_query(query="doc",shape="GenerateDataKeyRequest",member="KeyId")`).
#[derive(Debug, Clone, Copy)]
enum NamedBy {
    KeyId,
    KeyArn,
    Alias,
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

/// A topic called `name` whose messages are encrypted under the key `master_key_id` names, in
/// whatever form that identifier spells it. Answers the topic's ARN.
async fn given_encrypted_topic(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    master_key_id: &str,
) -> String {
    let created = sns_ok(
        router,
        case,
        "CreateTopic",
        &[
            ("Name", name),
            ("Attributes.entry.1.key", "KmsMasterKeyId"),
            ("Attributes.entry.1.value", master_key_id),
        ],
    )
    .await;
    element(&created, "TopicArn")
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

/// Why no data key can be generated under a key of some kind, as KMS words it: the half of the
/// key record that decided it. `None` for a kind a data key IS generated under.
#[derive(Debug, Clone, Copy)]
enum NoDataKey {
    /// The key's usage is not encryption and decryption at all, which KMS words naming the
    /// usage and the operation it is not valid for.
    WrongUsage,
    /// The usage is encryption and decryption, but the key's material is not a symmetric
    /// encryption key, which KMS words naming the key spec.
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

/// The symmetric encryption kind, which is the ONE kind a data key is generated under — the
/// control every refusing row is read against.
const SYMMETRIC: KeyKind = KeyKind {
    key_spec: "SYMMETRIC_DEFAULT",
    key_usage: "ENCRYPT_DECRYPT",
};

/// The kinds of key a topic can be put on, and what a publish to such a topic must answer.
///
/// The specs and usages are the ones `CreateKey` admits
/// (`smithy_query(query="doc",shape="CreateKeyRequest",member="KeySpec")`): the symmetric
/// encryption spec, the asymmetric RSA specs in each of their two usages, an elliptic-curve
/// spec and an HMAC spec. `RSA_2048` with `ENCRYPT_DECRYPT` is the row the recorded probe
/// named; the others are the rest of the class.
const KINDS: &[(KeyKind, Option<NoDataKey>)] = &[
    (SYMMETRIC, None),
    (
        KeyKind {
            key_spec: "RSA_2048",
            key_usage: "ENCRYPT_DECRYPT",
        },
        Some(NoDataKey::NotSymmetric),
    ),
    (
        KeyKind {
            key_spec: "RSA_4096",
            key_usage: "ENCRYPT_DECRYPT",
        },
        Some(NoDataKey::NotSymmetric),
    ),
    (
        KeyKind {
            key_spec: "RSA_2048",
            key_usage: "SIGN_VERIFY",
        },
        Some(NoDataKey::WrongUsage),
    ),
    (
        KeyKind {
            key_spec: "ECC_NIST_P256",
            key_usage: "SIGN_VERIFY",
        },
        Some(NoDataKey::WrongUsage),
    ),
    (
        KeyKind {
            key_spec: "ECC_NIST_P384",
            key_usage: "KEY_AGREEMENT",
        },
        Some(NoDataKey::WrongUsage),
    ),
    (
        KeyKind {
            key_spec: "HMAC_256",
            key_usage: "GENERATE_VERIFY_MAC",
        },
        Some(NoDataKey::WrongUsage),
    ),
];

/// Both operations that write a message to a topic: each resolves the topic's key and asks KMS
/// for the data key before it accepts anything.
const WRITERS: &[&str] = &["Publish", "PublishBatch"];

/// The forms a topic's `KmsMasterKeyId` can name its key by, with how each reads.
const NAMINGS: &[(&str, NamedBy)] = &[
    ("a key id", NamedBy::KeyId),
    ("a key ARN", NamedBy::KeyArn),
    ("an alias name", NamedBy::Alias),
];

/// What one write of `body` to `topic` through the operation `writer` names answered: its HTTP
/// status, the awsQuery error code (`""` on a success envelope), the message ids it reports and
/// the refusal sentence it carries (`""` on a success envelope).
async fn write_message(
    router: &MultiServiceRouter,
    writer: &str,
    topic: &str,
    body: &str,
) -> (u16, String, Vec<String>, String) {
    let members: Vec<(&str, &str)> = match writer {
        "Publish" => vec![("TopicArn", topic), ("Message", body)],
        "PublishBatch" => vec![
            ("TopicArn", topic),
            ("PublishBatchRequestEntries.member.1.Id", "only"),
            ("PublishBatchRequestEntries.member.1.Message", body),
        ],
        other => panic!("no writer called {other:?}"),
    };
    let (status, text) = sns(router, writer, &members).await;
    let (code, sentence) = if status == 200 {
        (String::new(), String::new())
    } else {
        (
            elements(&text, "Code").into_iter().next().unwrap_or_default(),
            unescape(
                &elements(&text, "Message")
                    .into_iter()
                    .next()
                    .unwrap_or_default(),
            ),
        )
    };
    (status, code, elements(&text, "MessageId"), sentence)
}

/// The text of an XML element as it was written, with the entities an awsQuery envelope escapes
/// decoded — a relayed KMS sentence carries no markup of its own.
fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The id of the ONE refused KMS call the relayed metadata block names, which is how an operator
/// correlates the refusal with that call.
fn relayed_request_id(case: &str, message: &str) -> String {
    let marker = "Request ID: ";
    let at = message
        .find(marker)
        .unwrap_or_else(|| panic!("case {case:?}: no {marker:?} in the relayed message {message:?}"))
        + marker.len();
    let rest = &message[at..];
    rest[..rest
        .find(';')
        .unwrap_or_else(|| panic!("case {case:?}: no terminated request id in {message:?}"))]
        .to_string()
}

/// Assert that `message` is KMS's own sentence for the class the publish was refused in, relayed
/// with the metadata block of the KMS call that failed: the refusing service, the status it
/// refused with and KMS's OWN error code.
///
/// Answers the id of the refused call, so a caller can assert it names ONE call.
fn assert_relayed(case: &str, message: &str, sentence: &str) -> String {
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
    let request_id = relayed_request_id(case, message);
    assert!(
        !request_id.is_empty(),
        "case {case:?}: the relayed block must name the refused KMS call, got {message:?}"
    );
    request_id
}

/// Whether `id` has the shape of the message id Amazon SNS mints: a hyphenated UUID of
/// 8-4-4-4-12 lowercase hexadecimal digits.
fn is_uuid_shaped(id: &str) -> bool {
    let groups: Vec<&str> = id.split('-').collect();
    groups.len() == 5
        && groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|group| group.chars().all(|digit| digit.is_ascii_hexdigit()))
}

#[tokio::test]
async fn a_publish_is_refused_when_the_topics_key_generates_no_data_key() {
    let router = build_router();

    for (index, (kind, no_data_key)) in KINDS.iter().enumerate() {
        // The FORM the topic names its key by is rotated across the kinds, so every form is
        // exercised on an accepted kind and on a refused one without minting a key per pair.
        let (naming, named_by) = NAMINGS[index % NAMINGS.len()];
        for writer in WRITERS {
            let case = format!(
                "{writer} on a topic naming its {} / {} key by {naming}",
                kind.key_spec, kind.key_usage
            );
            let slug = format!("{index}-{}", writer.to_lowercase());
            let key = given_key(&router, &case, &format!("alias/data-key-{slug}"), *kind).await;
            let topic = given_encrypted_topic(
                &router,
                &case,
                &format!("sse-kind-{slug}"),
                key.named(named_by),
            )
            .await;

            let (status, code, ids, sentence) =
                write_message(&router, writer, &topic, "sealed under the topic's key").await;
            match no_data_key {
                None => {
                    assert_eq!(
                        (status, code.as_str()),
                        (200, ""),
                        "case {case:?}: a write under a symmetric encryption key must be \
                         accepted, got {status} / {code} / {sentence:?}"
                    );
                    assert_eq!(
                        ids.len(),
                        1,
                        "case {case:?}: an accepted write must report one MessageId, got {ids:?}"
                    );
                }
                Some(no_data_key) => {
                    assert_eq!(
                        (status, code.as_str()),
                        (400, PARAMETER_VALUE_INVALID),
                        "case {case:?}: expected the write refused {PARAMETER_VALUE_INVALID} at \
                         HTTP 400, got {status} / {code} / {sentence:?}"
                    );
                    assert!(
                        ids.is_empty(),
                        "case {case:?}: a refused write seals nothing, so it must report no \
                         MessageId, got {ids:?}"
                    );
                    assert_relayed(&case, &sentence, &no_data_key.sentence(&key, *kind));
                }
            }
        }
    }
}

/// Each refusal relays ONE KMS call of its own, so repeating the publish names a new refused
/// call every time and reports no message id at all.
#[tokio::test]
async fn each_refusal_of_the_same_topic_relays_a_call_of_its_own() {
    let router = build_router();
    let case = "a topic on an asymmetric key, published to repeatedly";
    let kind = KeyKind {
        key_spec: "RSA_3072",
        key_usage: "ENCRYPT_DECRYPT",
    };
    let key = given_key(&router, case, "alias/data-key-repeated", kind).await;
    let topic = given_encrypted_topic(&router, case, "sse-kind-repeated", &key.arn).await;

    let mut refused_calls: Vec<String> = Vec::new();
    for attempt in 1..=3 {
        let case = format!("{case} (attempt {attempt})");
        let (status, code, ids, sentence) =
            write_message(&router, "Publish", &topic, "sealed under the topic's key").await;
        assert_eq!(
            (status, code.as_str()),
            (400, PARAMETER_VALUE_INVALID),
            "case {case:?}: every attempt must be refused the same way, got {status} / {code} / \
             {sentence:?}"
        );
        assert!(
            ids.is_empty(),
            "case {case:?}: a refused publish reports no MessageId, got {ids:?}"
        );
        let request_id = assert_relayed(
            &case,
            &sentence,
            &NoDataKey::NotSymmetric.sentence(&key, kind),
        );
        assert!(
            !refused_calls.contains(&request_id),
            "case {case:?}: each refusal relays one KMS call of its own, so the id \
             {request_id:?} must not be reported twice, got {refused_calls:?}"
        );
        refused_calls.push(request_id);
    }
}

/// A queue called `name`, carrying the queue policy an SNS subscriber needs: its url and the ARN
/// a subscription names it by.
async fn given_queue(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let created = sqs_ok(router, case, "CreateQueue", json!({"QueueName": name})).await;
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
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowSNSDelivery",
            "Effect": "Allow",
            "Principal": {"Service": "sns.amazonaws.com"},
            "Action": "sqs:SendMessage",
            "Resource": arn,
        }],
    })
    .to_string();
    sqs_ok(
        router,
        case,
        "SetQueueAttributes",
        json!({"QueueUrl": url, "Attributes": {"Policy": policy}}),
    )
    .await;
    (url, arn)
}

/// One look at the queue at `url`: the bodies it handed over, which may be none, each taken off
/// the queue.
async fn taken_off(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let answer = sqs_ok(
        router,
        case,
        "ReceiveMessage",
        json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    let messages = answer["Messages"].as_array().cloned().unwrap_or_default();
    let mut bodies = Vec::new();
    for message in messages {
        bodies.push(message["Body"].as_str().unwrap_or_default().to_string());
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
    bodies
}

/// POLL the queue at `url` until it has handed over `expected` messages, answering their bodies
/// in the order they were received. The wait is for the CONDITION rather than for a time.
async fn received(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    expected: usize,
) -> Vec<String> {
    let deadline = Instant::now() + DEADLINE;
    let mut held: Vec<String> = Vec::new();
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

/// The bodies that ever turn up on the queue at `url` while it is watched over
/// [`EMPTY_WINDOW`]: what a queue that must hold nothing is asserted empty by. An absence has no
/// arrival to poll for, so it is re-read over a window instead of once.
///
/// The window is abandoned the moment a body turns up, which is what the caller asserts on.
async fn nothing_arrives(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let until = Instant::now() + EMPTY_WINDOW;
    let mut seen: Vec<String> = Vec::new();
    loop {
        seen.extend(taken_off(router, case, url).await);
        if !seen.is_empty() || Instant::now() >= until {
            return seen;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The topic's key is read from the topic's own persisted attributes at each publish, so moving
/// the topic onto a symmetric encryption key is a client's own fix: the refused publish delivers
/// nothing, and the next one is accepted and reaches the subscriber.
#[tokio::test]
async fn moving_the_topic_onto_a_symmetric_key_lets_the_same_publish_through() {
    let router = build_router();
    let case = "a queue subscribed to a topic moved between key kinds";
    let asymmetric = given_key(
        &router,
        case,
        "alias/data-key-moved-asymmetric",
        KeyKind {
            key_spec: "RSA_2048",
            key_usage: "ENCRYPT_DECRYPT",
        },
    )
    .await;
    let symmetric = given_key(&router, case, "alias/data-key-moved-symmetric", SYMMETRIC).await;
    let topic = given_encrypted_topic(&router, case, "sse-kind-moved", &asymmetric.arn).await;
    let (url, queue_arn) = given_queue(&router, case, "sse-kind-subscriber").await;
    let subscription = sns_ok(
        &router,
        case,
        "Subscribe",
        &[
            ("TopicArn", topic.as_str()),
            ("Protocol", "sqs"),
            ("Endpoint", queue_arn.as_str()),
            ("Attributes.entry.1.key", "RawMessageDelivery"),
            ("Attributes.entry.1.value", "true"),
        ],
    )
    .await;
    assert!(
        element(&subscription, "SubscriptionArn").contains(':'),
        "case {case:?}: an SQS subscription is confirmed at once, got {subscription}"
    );

    // Under the asymmetric key: refused, and the subscriber takes nothing.
    let (status, code, ids, sentence) =
        write_message(&router, "Publish", &topic, "under the asymmetric key").await;
    assert_eq!(
        (status, code.as_str()),
        (400, PARAMETER_VALUE_INVALID),
        "case {case:?}: the publish under the asymmetric key must be refused, got {status} / \
         {code} / {sentence:?}"
    );
    assert!(
        ids.is_empty(),
        "case {case:?}: a refused publish reports no MessageId, got {ids:?}"
    );
    let delivered = nothing_arrives(&router, case, &url).await;
    assert!(
        delivered.is_empty(),
        "case {case:?}: a refused publish seals and delivers nothing, so the subscriber must stay \
         empty, got {delivered:?}"
    );

    // The client's own fix, through the topic's own attribute.
    sns_ok(
        &router,
        case,
        "SetTopicAttributes",
        &[
            ("TopicArn", topic.as_str()),
            ("AttributeName", "KmsMasterKeyId"),
            ("AttributeValue", symmetric.arn.as_str()),
        ],
    )
    .await;
    let body = "under the symmetric key";
    let (status, code, ids, sentence) = write_message(&router, "Publish", &topic, body).await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "case {case:?}: the publish after the topic was moved onto a symmetric encryption key \
         must be accepted, got {status} / {code} / {sentence:?}"
    );
    let message_id = ids.first().cloned().unwrap_or_default();
    assert!(
        is_uuid_shaped(&message_id),
        "case {case:?}: an accepted publish reports a UUID-shaped MessageId, got {ids:?}"
    );
    let held = received(&router, case, &url, 1).await;
    assert_eq!(
        held,
        vec![body.to_string()],
        "case {case:?}: only the message sealed under the symmetric encryption key may arrive, \
         got {held:?}"
    );

    // And back again: the key the topic carries at the moment of the publish is what decides it.
    sns_ok(
        &router,
        case,
        "SetTopicAttributes",
        &[
            ("TopicArn", topic.as_str()),
            ("AttributeName", "KmsMasterKeyId"),
            ("AttributeValue", asymmetric.arn.as_str()),
        ],
    )
    .await;
    let (status, code, ids, sentence) =
        write_message(&router, "Publish", &topic, "back on the asymmetric key").await;
    assert_eq!(
        (status, code.as_str()),
        (400, PARAMETER_VALUE_INVALID),
        "case {case:?}: moving the topic back onto the asymmetric key must refuse the publish \
         again, got {status} / {code} / {sentence:?}"
    );
    assert!(
        ids.is_empty(),
        "case {case:?}: a refused publish reports no MessageId, got {ids:?}"
    );
    let trailing = nothing_arrives(&router, case, &url).await;
    assert!(
        trailing.is_empty(),
        "case {case:?}: the refused publishes must deliver nothing at all, got {trailing:?}"
    );
}
