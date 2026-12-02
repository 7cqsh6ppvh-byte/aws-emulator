// SPDX-License-Identifier: CC0-1.0

//! `PutBucketNotificationConfiguration` against a destination that seals its messages under a
//! KMS key Amazon Web Services MANAGES.
//!
//! RULE: a destination carrying a `KmsMasterKeyId` has every message written to it encrypted
//! under that key, and a notification is written by Amazon S3 as its own service principal on
//! behalf of the publishing bucket — so that key's own policy decides whether the publication
//! can be encrypted at all. The policy of a key AWS manages is written by AWS for the service
//! that owns the destination and is not the account's to change, so the Amazon S3 service
//! principal can never hold the operations that seal a message under it: a configuration naming
//! such a destination names one S3 cannot publish to, and the whole call is refused HTTP 400
//! `InvalidArgument` with the fixed message "Unable to validate the following destination
//! configurations" and the numbered `<ArgumentName{n}>`/`<ArgumentValue{n}>` pair naming the
//! destination and the reason. Nothing is stored, and the destination is sent nothing.
//!
//! Which keys those are is the reserved alias NAMESPACE KMS publishes them under — "you can
//! recognize Amazon Web Services aliases because their names have the format
//! `aws/<service-name>`" (`smithy_query(query="doc",shape="ListAliases")`) — so the rule is
//! about the namespace rather than about one service's alias, and a key identifier outside it
//! is no AWS managed key however it is spelled.
//!
//! The rows span what the rule generalises over: the destination's encryption (none at all,
//! which is the control that must still be accepted), the FORM the key identifier takes (the
//! bare alias name and its alias ARN), and WHICH service's predefined alias it is (the
//! destination's own and another service's). The other side of the boundary — a destination on a
//! key the CUSTOMER manages, which is accepted the moment its policy grants the publication — is
//! [`super::notification_destination_encryption`]'s own table.
//!
//! The harness is [`super::object_event_notifications`]'s: every call goes over the wire through
//! a router carrying S3 beside the Amazon SQS the destination lives in, each queue is made with
//! that service's own operations, and the queue is read with `ReceiveMessage` — so what is
//! pinned is what a client and a consumer really see.

use serde_json::json;

use super::object_event_notifications::{queue_arn, Emulator, REGION, XMLNS};

/// The error code S3 answers a container it could not validate with, and the status it carries
/// ("InvalidArgument - Invalid Argument", HTTP 400, from Amazon S3's list of error codes).
const INVALID_ARGUMENT: &str = "InvalidArgument";
const INVALID_ARGUMENT_STATUS: u16 = 400;

/// The `<Message>` that refusal carries, as S3 words it — the same sentence however many
/// destinations failed.
const UNABLE_TO_VALIDATE: &str = "Unable to validate the following destination configurations";

/// The per-destination detail S3 carries for a QUEUE destination whose encryption key will not
/// seal the notification.
const QUEUE_UNENCRYPTABLE: &str = "The message to the SSE queue could not be encrypted using KMS";

/// The event the configuration under test is notified about — immaterial to the rule, which is
/// about the DESTINATION.
const CONFIGURED_EVENT: &str = "s3:ObjectCreated:*";

/// The `Event` of the test notification a validated destination receives.
const TEST_EVENT: &str = "s3:TestEvent";

/// One row: the `KmsMasterKeyId` the destination queue carries, and whether the put naming it
/// is accepted.
struct Row {
    case: &'static str,
    /// The attribute value, or `None` for a queue on the Amazon SQS owned key.
    master_key_id: Option<String>,
    /// Whether the configuration is recorded.
    accepted: bool,
}

/// The table. The alias ARN form is built from this emulator's own account id, so nothing here
/// spells an account by hand.
fn rows() -> Vec<Row> {
    let account = ::engine::emulator_account_id();
    vec![
        Row {
            case: "a queue on the Amazon SQS owned key, which needs no KMS key at all",
            master_key_id: None,
            accepted: true,
        },
        Row {
            case: "a queue on the predefined alias of the service that owns it",
            master_key_id: Some("alias/aws/sqs".to_string()),
            accepted: false,
        },
        Row {
            case: "that same predefined alias named by its alias ARN",
            master_key_id: Some(format!("arn:aws:kms:{REGION}:{account}:alias/aws/sqs")),
            accepted: false,
        },
        Row {
            case: "another service's predefined alias, which AWS manages just as much",
            master_key_id: Some("alias/aws/s3".to_string()),
            accepted: false,
        },
    ]
}

/// The `NotificationConfiguration` naming one queue destination.
fn configuration(arn: &str) -> String {
    format!(
        "<NotificationConfiguration xmlns=\"{XMLNS}\"><QueueConfiguration>\
         <Id>managed-key-destination</Id><Queue>{arn}</Queue>\
         <Event>{CONFIGURED_EVENT}</Event></QueueConfiguration></NotificationConfiguration>"
    )
}

/// RULE: a notification destination that seals its messages under a key Amazon Web Services
/// manages is one S3 cannot publish to, so the configuration naming it is refused and nothing is
/// stored; a destination on no such key is accepted exactly as it always was.
#[tokio::test]
async fn a_destination_on_an_aws_managed_key_is_refused_and_nothing_is_stored() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let bucket = format!("managed-key-destination-bucket-{index}");
        let queue = format!("managed-key-destination-queue-{index}");
        emulator.create_bucket(&bucket).await;
        // The queue carries the grant S3 needs, so nothing but the KEY can refuse the
        // destination.
        let queue_url = emulator.create_queue(&queue).await;
        if let Some(master_key_id) = &row.master_key_id {
            emulator
                .sqs(
                    "SetQueueAttributes",
                    &json!({
                        "QueueUrl": queue_url,
                        "Attributes": { "KmsMasterKeyId": master_key_id },
                    }),
                )
                .await;
        }
        let arn = queue_arn(&queue);

        let answer = emulator
            .s3_xml(
                "PUT",
                &format!("/{bucket}?notification"),
                &configuration(&arn),
            )
            .await;
        let document = answer.text();

        if row.accepted {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: the put must be accepted, got {} with {document}",
                answer.status
            );
            let reported = emulator
                .s3_xml("GET", &format!("/{bucket}?notification"), "")
                .await;
            assert!(
                reported.text().contains(&format!("<Queue>{arn}</Queue>")),
                "case {case:?}: the accepted configuration must be stored, got {}",
                reported.text()
            );
            // The observable half of the validation: a destination that validated carries the
            // test notification S3 published to it.
            let delivered = emulator.delivered(&queue_url).await.unwrap_or_else(|| {
                panic!("case {case:?}: a validated queue destination must receive a test event")
            });
            assert_eq!(
                delivered["Event"].as_str(),
                Some(TEST_EVENT),
                "case {case:?}: expected the test notification, got {delivered}"
            );
            continue;
        }

        assert_eq!(
            answer.status, INVALID_ARGUMENT_STATUS,
            "case {case:?}: the put must be refused, got {} with {document}",
            answer.status
        );
        for expected in [
            format!("<Code>{INVALID_ARGUMENT}</Code>"),
            format!("<Message>{UNABLE_TO_VALIDATE}</Message>"),
            format!("<ArgumentName1>{arn}</ArgumentName1>"),
            format!("<ArgumentValue1>{QUEUE_UNENCRYPTABLE}</ArgumentValue1>"),
        ] {
            assert!(
                document.contains(&expected),
                "case {case:?}: the refusal must carry {expected:?}, got {document}"
            );
        }

        // Nothing stored: "if the message fails, the entire PUT action will fail, and Amazon S3
        // will not add the configuration to your bucket" — the bucket keeps the empty
        // configuration it was created with.
        let reported = emulator
            .s3_xml("GET", &format!("/{bucket}?notification"), "")
            .await;
        assert_eq!(
            reported.status, 200,
            "case {case:?}: reading the configuration back must answer 200, got {} with {}",
            reported.status,
            reported.text()
        );
        assert!(
            !reported.text().contains("<QueueConfiguration>"),
            "case {case:?}: the refused configuration must not be stored, got {}",
            reported.text()
        );

        // And nothing published: the key question is asked BEFORE the test notification, so a
        // destination this refuses is sent nothing at all.
        let delivered = emulator.nothing_delivered(&queue_url).await;
        assert!(
            delivered.is_empty(),
            "case {case:?}: a refused destination must be sent nothing, got {delivered:?}"
        );
    }
}
