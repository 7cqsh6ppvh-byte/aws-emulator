// SPDX-License-Identifier: CC0-1.0

//! The topic's `KmsMasterKeyId` is RESOLVED as a message is published, driven over the wire
//! through the real `MultiServiceRouter` with KMS mounted on the same engine — so what a client
//! sees is what this suite asserts.
//!
//! The RULE asserted here: a topic carrying `KmsMasterKeyId` has every message published to it
//! encrypted under that key, and Amazon SNS performs that encryption by asking KMS for a data
//! key under that identifier as the message is published. So an identifier KMS resolves to no
//! key is a data key that is never generated, and the publish is refused in the class KMS
//! answered the data-key call in rather than accepted with a message id: `KMSNotFound` for an
//! identifier that named no key of this endpoint, and `KMSAccessDenied` for one whose account
//! segment names no account at all, which KMS refuses for want of permission before it looks any
//! key up. Amazon SNS words neither refusal itself — the call that failed is its own call to KMS,
//! so the message is KMS's own sentence followed by the metadata block an AWS error carries,
//! naming KMS, the status, KMS's own error code and the id of the one refused call.
//!
//! Configuring the topic is a different question from publishing to it: the identifier is stored
//! as given and read back as given, so each row sets it, reads it back, and only then publishes.
//!
//! The rows differ along what the rule generalises over: the FORM of the identifier that names
//! no key (an alias name, an alias ARN, a key id, a key ARN, a key ARN of another Region, a
//! value in no key-identifier form at all, an ARN whose account segment is no account), which
//! operation put the identifier on the topic (`CreateTopic`, `SetTopicAttributes`) and which
//! operation publishes (`Publish`, `PublishBatch`). The sentence each row expects is asked of
//! KMS itself — the very `GenerateDataKey` call a publish makes — so no wording is written here
//! twice.
//!
//! The lifecycle leg pins that the resolution happens per publish: a topic on an alias that is
//! deleted and created again takes traffic, stops taking it, and takes it again, with the topic
//! never reconfigured in between and with a subscribed queue receiving exactly the messages the
//! accepted publishes wrote.

use serde_json::{json, Value};

use crate::fifo_archive_replay::attribute;
use crate::sqs_subscription_delivery::{
    drain, element, emulator, given_queue, kms, kms_call, sns, sns_call, Emulator,
};
use crate::topic_encryption_key_state::{
    account_of, assert_relayed, given_key, given_topic, publish_through, RELAY_TAIL,
};
use crate::topics_subscriptions_publish::xml_unescape;

/// The Region every call in this suite is signed for, and so the Region the keys and the topics
/// belong to.
const REGION: &str = "us-east-1";

/// The awsQuery code Amazon SNS refuses a publish whose topic key names no key with
/// (`KMSNotFoundException`'s `awsQueryError` code).
const KMS_NOT_FOUND: &str = "KMSNotFound";

/// The awsQuery code Amazon SNS refuses a publish the key withholds with
/// (`KMSAccessDeniedException`'s `awsQueryError` code).
const KMS_ACCESS_DENIED: &str = "KMSAccessDenied";

/// The error code KMS answers a data-key call for an identifier it resolves to no key with.
const KMS_NOT_FOUND_EXCEPTION: &str = "NotFoundException";

/// The error code KMS answers a data-key call it refuses for want of permission with.
const KMS_ACCESS_DENIED_EXCEPTION: &str = "AccessDeniedException";

/// How KMS itself answers the data-key call a publish to a topic on `identifier` makes: its own
/// error code and its own sentence.
///
/// Asked of the service that words it — `GenerateDataKey` is the call Amazon SNS makes to seal
/// one published message — rather than re-worded here, so a row cannot assert a sentence the two
/// services do not share.
async fn generate_data_key_refusal(emulator: &Emulator, identifier: &str) -> (String, String) {
    let (status, parsed) = kms_call(
        emulator,
        "GenerateDataKey",
        &json!({"KeyId": identifier, "KeySpec": "AES_256"}),
    )
    .await;
    assert_eq!(
        status, 400,
        "GenerateDataKey {identifier:?}: expected KMS to refuse the data key, got {status} with \
         {parsed}"
    );
    let code = parsed
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', '/'])
        .next()
        .unwrap_or("<no __type>")
        .to_string();
    let message = parsed
        .get("message")
        .or_else(|| parsed.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("GenerateDataKey {identifier:?}: no message in {parsed}"))
        .to_string();
    (code, message)
}

/// Write `value` as the topic's `KmsMasterKeyId` through `SetTopicAttributes`, the call a client
/// moves an existing topic onto a key with.
async fn set_master_key(emulator: &Emulator, topic: &str, value: &str) {
    sns(
        emulator,
        "SetTopicAttributes",
        &[
            ("TopicArn", topic),
            ("AttributeName", "KmsMasterKeyId"),
            ("AttributeValue", value),
        ],
    )
    .await;
}

/// The `KmsMasterKeyId` the topic reports, or `None` for a topic reporting none.
async fn reported_master_key(emulator: &Emulator, topic: &str) -> Option<String> {
    let answer = sns(emulator, "GetTopicAttributes", &[("TopicArn", topic)]).await;
    attribute(&answer, "KmsMasterKeyId")
}

/// Which operation put the identifier on the topic — the two ways a topic comes to carry one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SetBy {
    /// The attribute was given to `CreateTopic`.
    Create,
    /// The topic was created bare and moved onto the key by `SetTopicAttributes`.
    Update,
}

/// One identifier that names no key, and how it comes to be on the topic.
struct Row {
    case: &'static str,
    /// The `KmsMasterKeyId` the topic carries.
    identifier: String,
    /// The awsQuery code the publish must be refused with.
    refused_with: &'static str,
    /// KMS's own error code the relayed metadata block must report.
    kms_code: &'static str,
    set_by: SetBy,
}

#[tokio::test]
async fn a_publish_is_refused_when_the_topics_key_names_no_key() {
    let emulator = emulator();
    // A key that DOES exist, so what the rows differ in is the IDENTIFIER rather than the key:
    // the account and a well-formed key id are taken from it.
    let (key_id, key_arn) = given_key(&emulator).await;
    let account = account_of(&key_arn);
    // A key id KMS could have issued, of a key this endpoint never held.
    let absent_key_id = "00000000-0000-0000-0000-000000000000";

    let rows: Vec<Row> = vec![
        Row {
            // The form the recorded probe named its key by.
            case: "an alias nobody created",
            identifier: "alias/no-such-alias".to_string(),
            refused_with: KMS_NOT_FOUND,
            kms_code: KMS_NOT_FOUND_EXCEPTION,
            set_by: SetBy::Create,
        },
        Row {
            case: "an alias ARN nobody created",
            identifier: format!("arn:aws:kms:{REGION}:{account}:alias/no-such-alias-arn"),
            refused_with: KMS_NOT_FOUND,
            kms_code: KMS_NOT_FOUND_EXCEPTION,
            set_by: SetBy::Update,
        },
        Row {
            case: "a key id of a key this endpoint never held",
            identifier: absent_key_id.to_string(),
            refused_with: KMS_NOT_FOUND,
            kms_code: KMS_NOT_FOUND_EXCEPTION,
            set_by: SetBy::Create,
        },
        Row {
            case: "a key ARN of a key this endpoint never held",
            identifier: format!("arn:aws:kms:{REGION}:{account}:key/{absent_key_id}"),
            refused_with: KMS_NOT_FOUND,
            kms_code: KMS_NOT_FOUND_EXCEPTION,
            set_by: SetBy::Update,
        },
        Row {
            // A KMS key is a regional resource, so the key this endpoint holds is not the key
            // another Region's ARN names.
            case: "a key ARN of another Region",
            identifier: format!("arn:aws:kms:eu-west-1:{account}:key/{key_id}"),
            refused_with: KMS_NOT_FOUND,
            kms_code: KMS_NOT_FOUND_EXCEPTION,
            set_by: SetBy::Create,
        },
        Row {
            case: "a value in no key-identifier form at all",
            identifier: "not-a-key-identifier".to_string(),
            refused_with: KMS_NOT_FOUND,
            kms_code: KMS_NOT_FOUND_EXCEPTION,
            set_by: SetBy::Update,
        },
        Row {
            // No account's permission can cover a key addressed through an account segment that
            // is no account, so KMS refuses the call before it resolves anything.
            case: "an ARN whose account segment names no account",
            identifier: format!("arn:aws:kms:{REGION}:not-an-account:key/{key_id}"),
            refused_with: KMS_ACCESS_DENIED,
            kms_code: KMS_ACCESS_DENIED_EXCEPTION,
            set_by: SetBy::Create,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        // The sentence this row expects, as KMS answers the very call the publish makes.
        let (kms_code, kms_message) = generate_data_key_refusal(&emulator, &row.identifier).await;
        assert_eq!(
            kms_code, row.kms_code,
            "case {case:?}: expected KMS to refuse the data key {:?}, got {kms_code:?} / \
             {kms_message:?}",
            row.kms_code
        );

        let name = format!("key-resolution-{index}");
        let topic = match row.set_by {
            SetBy::Create => given_topic(&emulator, &name, Some(&row.identifier)).await,
            SetBy::Update => {
                let topic = given_topic(&emulator, &name, None).await;
                set_master_key(&emulator, &topic, &row.identifier).await;
                topic
            }
        };
        // Storing the identifier is accepted and echoed whatever it names: what the key names
        // is decided by the publish, not by the configuration.
        assert_eq!(
            reported_master_key(&emulator, &topic).await.as_deref(),
            Some(row.identifier.as_str()),
            "case {case:?}: the topic must report the identifier it was configured with"
        );

        let (status, code, sentence) = publish_through(&emulator, "TopicArn", &topic, "probe").await;
        assert_eq!(
            (status, code.as_str()),
            (400, row.refused_with),
            "case {case:?}: expected the publish refused 400 / {:?}, got {status} / {code} / \
             {sentence:?}",
            row.refused_with
        );
        assert_relayed(case, &sentence, &kms_message, row.kms_code);

        // Nothing about the topic moved: a refused publish is the key's condition at that
        // moment, not a state the topic was left in.
        assert_eq!(
            reported_master_key(&emulator, &topic).await.as_deref(),
            Some(row.identifier.as_str()),
            "case {case:?}: a refused publish must leave the reported key unchanged"
        );
    }
}

#[tokio::test]
async fn a_batch_publish_is_refused_by_the_same_resolution_of_the_topics_key() {
    let emulator = emulator();
    let identifier = "alias/no-such-batch-alias";
    let (kms_code, kms_message) = generate_data_key_refusal(&emulator, identifier).await;
    assert_eq!(
        kms_code, KMS_NOT_FOUND_EXCEPTION,
        "expected KMS to refuse the data key NotFoundException, got {kms_code:?}"
    );
    let topic = given_topic(&emulator, "batched-absent-key", Some(identifier)).await;

    let (status, text) = sns_call(
        &emulator,
        "PublishBatch",
        &[
            ("TopicArn", topic.as_str()),
            ("PublishBatchRequestEntries.member.1.Id", "one"),
            ("PublishBatchRequestEntries.member.1.Message", "first"),
            ("PublishBatchRequestEntries.member.2.Id", "two"),
            ("PublishBatchRequestEntries.member.2.Message", "second"),
        ],
    )
    .await;
    let code = xml_unescape(&element(&text, "Code"));
    assert_eq!(
        (status, code.as_str()),
        (400, KMS_NOT_FOUND),
        "the whole batch must be refused while the topic's key names no key, got {status} / {text}"
    );
    assert_relayed(
        "a batch published under an alias nobody created",
        &xml_unescape(&element(&text, "Message")),
        &kms_message,
        KMS_NOT_FOUND_EXCEPTION,
    );
    assert!(
        !text.contains("<MessageId>"),
        "a refused batch publishes nothing, so no entry may report a MessageId, got {text}"
    );
}

#[tokio::test]
async fn the_topics_key_is_resolved_on_every_publish_so_a_deleted_alias_stops_the_topic() {
    let emulator = emulator();
    let (key_id, _) = given_key(&emulator).await;
    let alias = "alias/topic-key-comes-and-goes";
    kms(
        &emulator,
        "CreateAlias",
        &json!({"AliasName": alias, "TargetKeyId": key_id}),
    )
    .await;
    let topic = given_topic(&emulator, "alias-lifecycle", Some(alias)).await;
    let (url, queue_arn) = given_queue(&emulator, "alias-lifecycle-subscriber").await;
    sns(
        &emulator,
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

    // (case, the KMS call that opens this leg — `None` for the leg the alias already stands
    //  for — whether the publish must be accepted, the body published)
    let legs: &[(&str, Option<&str>, bool, &str)] = &[
        ("while the alias names the key", None, true, "before"),
        (
            "while the alias is deleted",
            Some("DeleteAlias"),
            false,
            "while absent",
        ),
        (
            "after the alias is created again",
            Some("CreateAlias"),
            true,
            "after",
        ),
    ];

    let mut accepted: Vec<String> = Vec::new();
    for (case, call, present, body) in legs {
        match call {
            Some("DeleteAlias") => {
                kms(&emulator, "DeleteAlias", &json!({"AliasName": alias})).await;
            }
            Some("CreateAlias") => {
                kms(
                    &emulator,
                    "CreateAlias",
                    &json!({"AliasName": alias, "TargetKeyId": key_id}),
                )
                .await;
            }
            Some(other) => panic!("case {case:?}: no leg opens with {other:?}"),
            None => {}
        }
        // The topic is never reconfigured: it goes on reporting the alias throughout.
        assert_eq!(
            reported_master_key(&emulator, &topic).await.as_deref(),
            Some(alias),
            "case {case:?}: the topic must go on reporting the alias it carries"
        );

        let (status, code, sentence) = publish_through(&emulator, "TopicArn", &topic, body).await;
        if *present {
            assert_eq!(
                (status, code.as_str()),
                (200, ""),
                "case {case:?}: the publish must be accepted, got {status} / {code} / {sentence:?}"
            );
            assert!(
                !sentence.is_empty(),
                "case {case:?}: an accepted publish must answer with a MessageId, got \
                 {sentence:?}"
            );
            accepted.push((*body).to_string());
        } else {
            assert_eq!(
                (status, code.as_str()),
                (400, KMS_NOT_FOUND),
                "case {case:?}: a publish under a deleted alias must be refused {KMS_NOT_FOUND}, \
                 got {status} / {code} / {sentence:?}"
            );
            let (_, kms_message) = generate_data_key_refusal(&emulator, alias).await;
            assert_relayed(case, &sentence, &kms_message, KMS_NOT_FOUND_EXCEPTION);
            assert!(
                sentence.ends_with(RELAY_TAIL),
                "case {case:?}: the refusal relays the KMS call that failed, so it must end with \
                 {RELAY_TAIL:?}, got {sentence:?}"
            );
        }
    }

    // Only the accepted publishes wrote anything: a refused one seals and delivers nothing.
    let bodies: Vec<String> = drain(&emulator, &url)
        .await
        .into_iter()
        .map(|(body, _)| body)
        .collect();
    assert_eq!(
        bodies, accepted,
        "the subscriber must receive exactly the messages the accepted publishes wrote"
    );
}
