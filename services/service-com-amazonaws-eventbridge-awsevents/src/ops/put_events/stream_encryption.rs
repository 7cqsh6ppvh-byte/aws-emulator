// SPDX-License-Identifier: CC0-1.0

//! The ENCRYPTION a Kinesis data stream target carries, and what it asks of the
//! role EventBridge writes the record as.
//!
//! The rule the services follow: a data stream whose `EncryptionType` is `KMS`
//! has every record written to it encrypted under the customer managed key its
//! `KeyId` names, and Amazon Kinesis performs that encryption by calling
//! `kms:GenerateDataKey` FOR THE PRODUCER — so that key is a second authority in
//! force over a delivery to such a stream, beside the `kinesis:PutRecord` the
//! target's role has to be allowed, and a key that withholds the data key from
//! that role is a record that is not written however freely the write itself is
//! granted.
//!
//! WHICH identity it is asked for follows from the identity the delivery is made
//! as: a data stream is one of the kinds EventBridge invokes AS THE ROLE the
//! target names ("for EC2 instances, Kinesis data streams, Step Functions state
//! machines and API Gateway APIs, EventBridge relies on IAM roles that you specify
//! in the `RoleARN` argument in `PutTargets`"), so the key is asked for that role
//! and the role's identity-based policies are in force over the use beside the
//! key's own policy — where a queue's and a topic's key is asked for this
//! service's own principal, the identity those deliveries are made as
//! ([`crate::state::target_encryption`] takes both decisions).
//!
//! A refusal is the delivery FAILING rather than one nobody attempted: nothing is
//! written, the event goes to the target's dead-letter queue and it is counted on
//! `FailedInvocations` like any other failed invocation, under the class the
//! relayed answer's own error code belongs to — the PERMISSION one
//! ([`crate::state::NO_PERMISSIONS`]), as every refusal a key decided is.
//!
//! Split out of the parent for length: it is one target kind's own concern, and
//! nothing of the dispatch passes depends on how it reaches its verdict.

use super::*;

/// What the stream a target names encrypts its records under: the customer managed
/// key its `KeyId` names, and `None` for a stream that encrypts with no such key.
#[derive(Debug, Clone)]
pub(super) struct StreamEncryption {
    /// The key identifier the stream reports, in whatever form a client gave it
    /// (`StreamDescriptionSummary$KeyId`: "a globally unique identifier, a fully
    /// specified ARN to either an alias or a key, or an alias name prefixed by
    /// `alias/`"), for a stream whose `EncryptionType` is `KMS`.
    key: Option<String>,
}

/// What the stream `stream_arn` names answered when the encryption that decides a
/// delivery to it was read, or `None` for a stream that did not answer the read at
/// all.
///
/// The last case is told apart from a stream that answered and encrypts with no
/// customer managed key because the two mean different things for a delivery, the
/// reason [`super::read_queue_attributes`] gives: a stream that answered and
/// reports no key asks nothing of any key, while a stream that did not answer is
/// one nothing is known about — the `PutRecord` that follows then reports what
/// such a stream answers rather than a verdict read off a configuration this never
/// saw.
///
/// Read through the stream's OWN `DescribeStreamSummary`, so what decides a
/// delivery is what a client's last `StartStreamEncryption` or
/// `StopStreamEncryption` left on the stream. Called through
/// [`Clients::stream_encryption`], which is what makes one request read one stream
/// once.
pub(super) async fn read_stream_encryption(
    client: &::aws_sdk_kinesis::Client,
    stream_arn: &str,
) -> Option<StreamEncryption> {
    let answered = client
        .describe_stream_summary()
        .stream_arn(stream_arn)
        .send()
        .await;
    match answered {
        Ok(answer) => {
            let summary = answer.stream_description_summary();
            // "The encryption type used. This value is one of the following: KMS,
            // NONE" (`StreamDescriptionSummary$EncryptionType`), so a stream
            // encrypts under its `KeyId` only while it reports the first.
            let encrypted = summary.is_some_and(|summary| {
                summary.encryption_type()
                    == Some(&::aws_sdk_kinesis::types::EncryptionType::Kms)
            });
            Some(StreamEncryption {
                key: summary
                    .filter(|_| encrypted)
                    .and_then(|summary| summary.key_id())
                    .filter(|key| !key.is_empty())
                    .map(str::to_string),
            })
        }
        Err(error) => {
            ::tracing::warn!(
                stream = %stream_arn,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "an EventBridge target stream's encryption could not be read"
            );
            None
        }
    }
}

/// Why the key the stream `stream_arn` names encrypts its records under does not
/// let this delivery be written, as the invocation outcome that records it — or
/// `None` for a stream on no customer managed key and for one whose key admits the
/// target's role.
///
/// The decision is KMS's OWN, taken for the ROLE the target names
/// ([`crate::state::target_encryption::role_generate_data_key_refusal`]): the
/// key's own policy and the role's identity-based policies are the two authorities
/// over such a use, either of which can grant it, and an explicit deny in either
/// refuses it — so `PutRolePolicy` and `PutKeyPolicy` each let the deliveries
/// resume with nothing else changed. A target naming no role at all shows nothing
/// here: there is no identity whose documents could be weighed, so the
/// `PutRecord` that follows decides the delivery.
///
/// What the delivery SEES is Amazon Kinesis's refusal of the `kinesis:PutRecord`
/// wrapping KMS's refusal of the `kms:GenerateDataKey` — the one nesting every
/// encrypted target's refusal carries ([`super::nested_key_refusal_message`]),
/// with this service's own block — and the condition is the class that answer's
/// code belongs to ([`super::delivery_condition`]), which for Amazon Kinesis's
/// `KMSAccessDeniedException` is the PERMISSION one.
pub(super) fn stream_key_refusal(
    stores: &Stores<'_>,
    encryption: Option<&StreamEncryption>,
    region: &str,
    stream_arn: &str,
    handover: &Handover<'_>,
) -> Option<crate::state::InvocationOutcome> {
    let identifier = encryption?.key.as_deref()?;
    // The role the record is written as, which a data stream target names: the
    // same `RoleArn` the write itself is authorized against
    // ([`super::invoked_under_target_role`] holds for this kind).
    let role_arn = handover
        .target
        .role_arn
        .as_deref()
        .filter(|arn| !arn.is_empty())?;
    let attempt = crate::state::DeliveryAttempt {
        rule: handover.rule,
        target_id: &handover.target.id,
        action: TargetKind::Stream.action(),
        resource: stream_arn,
    };
    let refused = crate::state::target_encryption::role_generate_data_key_refusal(
        stores.kms,
        stores.iam,
        region,
        identifier,
        role_arn,
        &crate::state::delivery_session_principal(role_arn, &attempt),
        &crate::state::target_encryption::via_service(KINESIS_ARN_NAMESPACE, region),
    )?;
    ::tracing::warn!(
        stream = %stream_arn,
        rule = %handover.rule,
        "an EventBridge delivery was withheld: the key the target stream encrypts its records \
         under does not allow this target's role to generate a data key under it"
    );
    Some(crate::state::InvocationOutcome::Failed {
        code: delivery_condition(KINESIS_KMS_ACCESS_DENIED_CODE).to_string(),
        message: nested_key_refusal_message(
            &refused,
            KINESIS_SERVICE_NAME,
            KINESIS_KMS_ACCESS_DENIED_STATUS,
            KINESIS_KMS_ACCESS_DENIED_CODE,
        ),
    })
}

/// The service name Amazon Kinesis's own error metadata carries, as the AWS SDK
/// reports it for that client.
const KINESIS_SERVICE_NAME: &str = "Kinesis";

/// The error code Amazon Kinesis answers a write whose encryption key refused it,
/// and the status that answer carries:
/// `smithy_query(query="shape", shape="KMSAccessDeniedException",
/// model_path="services/service-com-amazonaws-kinesis-kinesis-20131202/smithy-model/com-amazonaws-kinesis-kinesis-20131202.json")`
/// — the error `PutRecord` declares for a key "that you don't have access to".
const KINESIS_KMS_ACCESS_DENIED_CODE: &str = "KMSAccessDeniedException";
const KINESIS_KMS_ACCESS_DENIED_STATUS: u16 = 400;
