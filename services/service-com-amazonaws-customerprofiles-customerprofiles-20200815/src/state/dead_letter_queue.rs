// SPDX-License-Identifier: CC0-1.0

//! A domain's dead-letter queue: the Amazon SQS queue Customer Profiles reports ingestion
//! errors to, the publish that proves the service can write to it, and the report an
//! object the service could not ingest is rejected with.
//!
//! `Domain$DeadLetterQueueUrl` is "the URL of the SQS dead letter queue, which is used for
//! reporting errors associated with ingesting data from third party applications. You must
//! set up a policy on the DeadLetterQueue for the SendMessage operation to enable Amazon
//! Connect Customer Profiles to send messages to the DeadLetterQueue"
//! (`smithy_query(query="doc", shape="CreateDomainRequest", member="DeadLetterQueueUrl")`).
//! So the member's whole point is a queue this service can WRITE to, and the operations
//! that configure it ([`CreateDomain`](crate::ops::create_domain),
//! [`UpdateDomain`](crate::ops::update_domain)) prove that by publishing a message to the
//! queue as part of the call: a queue the publish cannot reach is a bad request and
//! nothing is configured against it.
//!
//! The publish is made by the SERVICE, not by the caller, so it is the queue's own resource
//! policy that has to allow it — the service principal [`SERVICE_PRINCIPAL`] performing
//! [`SEND_MESSAGE_ACTION`] on that queue, in the condition context a cross-service call
//! carries (the domain it is made for, and the account that domain belongs to, which is
//! what a policy written for confused-deputy prevention scopes its grant by). That is the
//! ordinary IAM question, so it is answered by the tree's one evaluation of a policy
//! document against a request ([`::service_common::iam_authorization`]) rather than by a
//! reading of its own, and the message itself is then handed to Amazon SQS over the
//! in-process callback: whatever the queue refuses — it does not exist, or it is a FIFO
//! queue, which takes no message that carries no `MessageGroupId` and this publish carries
//! none — is a publish that failed.
//!
//! A read that establishes NOTHING is not evidence of a refusal
//! ([`TestPublish::Unanswered`]): when no Amazon SQS answered the call at all, this decides
//! what the QUEUE said and nothing else, exactly as the Config delivery channel's bucket
//! read does.

use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;

/// The service principal Customer Profiles reaches another service's resource as: the
/// identity a queue's own policy has to grant for this service's publish to land on it.
pub const SERVICE_PRINCIPAL: &str = "profile.amazonaws.com";

/// The IAM action a publish to the dead-letter queue performs on that queue — the one the
/// member's documentation tells a client to "set up a policy on the DeadLetterQueue for".
const SEND_MESSAGE_ACTION: &str = "sqs:SendMessage";

/// The condition key naming the resource a cross-service request was made FOR — the domain
/// the dead-letter queue is configured on — which is what a queue policy written for
/// confused-deputy prevention scopes its grant to.
const SOURCE_ARN_CONDITION_KEY: &str = "aws:SourceArn";

/// The condition key naming the ACCOUNT that resource belongs to.
const SOURCE_ACCOUNT_CONDITION_KEY: &str = "aws:SourceAccount";

/// The body of the message the configuring call publishes: an empty JSON object, which is
/// the service's own probe and carries nothing from the request.
const TEST_MESSAGE_BODY: &str = "{}";

/// The error code the router answers when NO registered service claims a request, so the
/// call reached no Amazon SQS at all. A failure under it establishes nothing about the
/// queue, which is told apart from a queue that answered and refused.
const UNKNOWN_SERVICE_CODE: &str = "UnknownService";

/// The `DataType` a message attribute carrying text declares.
const STRING_ATTRIBUTE_TYPE: &str = "String";

/// The attribute naming the domain whose ingest produced the report.
const DOMAIN_NAME_ATTRIBUTE: &str = "DomainName";

/// The attribute naming the profile object type the rejected object was ingested under.
const OBJECT_TYPE_NAME_ATTRIBUTE: &str = "ObjectTypeName";

/// The attribute carrying WHY the object was rejected.
const MESSAGE_ATTRIBUTE: &str = "Message";

/// One domain's ARN: this service's ARN namespace, the Region the domain belongs to, and
/// the resource path the domain's own operations are bound to.
///
/// This is the `aws:SourceArn` of every call Customer Profiles makes on a domain's behalf,
/// which is what a queue policy scoped to one domain admits the publishes of.
pub fn domain_arn(region: &str, domain_name: &str) -> String {
    ::engine::emulator_arn(super::ARN_SERVICE, region, &format!("domains/{domain_name}"))
}

/// The `BadRequestException` message a configuring call is refused with when its publish to
/// the named queue did not land, as the service words it: fixed text whose single variable
/// part is the `DeadLetterQueueUrl` the request carried. The trailing space is the
/// service's own.
pub fn test_publish_failed(queue_url: &str) -> String {
    format!(
        "Failed to publish test SQS message to your queue: {queue_url}. Please check if the \
         queue has a policy that enables Amazon Connect Customer Profiles to send messages \
         to it. "
    )
}

/// What came of the publish a configuring call makes to the queue it was handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestPublish {
    /// The message landed on the queue, so the service can report ingestion errors there.
    Delivered,
    /// The queue refused it: its policy states no grant for this service, or Amazon SQS
    /// answered the publish with a failure. The configuring call is refused.
    Refused,
    /// No Amazon SQS answered the call at all, so nothing was established about the queue
    /// — which withholds nothing, the queue having said neither yes nor no.
    Unanswered,
}

/// The queue a configured `DeadLetterQueueUrl` NAMES, as `(the ARN of that queue, the
/// address Amazon SQS is called with for it)`, or `None` for a value that names no queue at
/// all.
///
/// The value a request carried is DATA, never a destination. What is read out of it is the
/// queue's identity — its owner and its name, which is all a queue address carries
/// ([`::service_common::sqs_client::queue_arn_of_url`]) — and the address every call below is
/// made with is the one this emulator itself WRITES for that queue in this Region
/// ([`::service_common::sqs_client::queue_url_of_arn`]). So the scheme, host and port a
/// caller sent reach nothing: they are discarded here, the client's endpoint is built from
/// the Region alone, and its transport is the in-process operation callback, which reaches
/// no socket and nothing outside this process.
///
/// A value that names no queue — one carrying no queue name, or whose fields name no queue
/// of any account — is a queue nothing can be published to, which is the refusal the
/// configuring call reports.
fn addressed_queue(region: &str, queue_url: &str) -> Option<(String, String)> {
    let queue_arn = ::service_common::sqs_client::queue_arn_of_url(region, queue_url)?;
    let addressed = ::service_common::sqs_client::queue_url_of_arn(&queue_arn)?;
    Some((queue_arn, addressed))
}

/// Publish the service's probe to the queue the configured `queue_url` names, on behalf of
/// the domain `domain_arn` names, answering what came of it.
///
/// The queue's own policy is read first and the message is handed over only when that
/// document grants this service the publish: a queue that has granted nothing receives
/// nothing, which is what makes the refusal real rather than reported. Both calls are
/// addressed as [`addressed_queue`] resolves the value, so nothing the request carried is a
/// destination.
pub async fn test_publish(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    domain_arn: &str,
    queue_url: &str,
) -> TestPublish {
    let Some((queue_arn, addressed)) = addressed_queue(region, queue_url) else {
        return TestPublish::Refused;
    };
    let client = ::service_common::sqs_client::sqs_client_over_callback(callback, region);
    let answered = client
        .get_queue_attributes()
        .queue_url(&addressed)
        .attribute_names(::aws_sdk_sqs::types::QueueAttributeName::Policy)
        .send()
        .await;
    let policy = match answered {
        Ok(answer) => answer
            .attributes()
            .and_then(|attributes| {
                attributes.get(&::aws_sdk_sqs::types::QueueAttributeName::Policy)
            })
            .cloned()
            // A queue that answered and carries no policy has granted this service
            // nothing: an empty document states no grant.
            .unwrap_or_default(),
        Err(error) => return refusal_or_silence(&error),
    };
    if !grants_publish(&policy, &queue_arn, domain_arn) {
        return TestPublish::Refused;
    }
    // The probe carries no `MessageGroupId`, which is also why a FIFO queue cannot take it:
    // the publish is the same whichever queue it is addressed to.
    match client
        .send_message()
        .queue_url(&addressed)
        .message_body(TEST_MESSAGE_BODY)
        .send()
        .await
    {
        Ok(_) => TestPublish::Delivered,
        Err(error) => refusal_or_silence(&error),
    }
}

/// Whether the queue's own policy `document` grants this service the publish: the service
/// principal performing [`SEND_MESSAGE_ACTION`] on `queue_arn` for the domain `domain_arn`
/// names.
///
/// The service principal holds no identity-based policies, so the queue's resource policy
/// is the only document in force and a queue that states no grant for it receives nothing.
/// The two keys such a grant is scoped by are declared as MODELLED, not merely supplied:
/// this publish knows each of them exactly, so a statement conditioned on one is decided
/// rather than left undecided — which is what makes a grant scoped to another domain's
/// source ARN admit no publish made for this one.
fn grants_publish(document: &str, queue_arn: &str, domain_arn: &str) -> bool {
    use ::service_common::iam_authorization::{is_allowed, resource_decision, Decision, Request};

    let principals = [SERVICE_PRINCIPAL.to_string()];
    let account = ::service_common::arn::parse(domain_arn)
        .map(|arn| arn.account.to_string())
        .unwrap_or_default();
    let context = [
        (SOURCE_ARN_CONDITION_KEY.to_string(), domain_arn.to_string()),
        (SOURCE_ACCOUNT_CONDITION_KEY.to_string(), account),
    ];
    let published = [SOURCE_ARN_CONDITION_KEY, SOURCE_ACCOUNT_CONDITION_KEY];
    let request = Request::new(SEND_MESSAGE_ACTION, queue_arn, &principals)
        .with_context(&context)
        .with_published_keys(&published);
    is_allowed(
        // Nothing attaches an identity-based policy to a service principal: what a service
        // may do to another service's resource comes from that resource's own policy.
        Decision::NotStated,
        resource_decision(document, &request),
    )
}

/// What a failed call to Amazon SQS establishes: a refusal when SQS itself answered it, and
/// nothing at all when no service did.
fn refusal_or_silence(error: &impl ProvideErrorMetadata) -> TestPublish {
    match error.code() {
        Some(code) if code != UNKNOWN_SERVICE_CODE => TestPublish::Refused,
        _ => TestPublish::Unanswered,
    }
}

/// Why one ingested object was rejected into its domain's dead-letter queue instead of
/// being tied to a profile.
///
/// Each class is a fact about the object's KEYS — the values a profile is identified by —
/// so the same classes arise however the object arrived, and the sentence each carries is
/// the service's own fixed text for that class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadLetterReason {
    /// No profile carries any of the object's key values, and the object type it was
    /// ingested under does not allow a profile to be created for it, so there is no
    /// profile for it to belong to.
    ProfileCreationNotAllowed,
    /// Every key value the object carries is held by more than one profile, so no single
    /// profile is identified and the object is tied to none of them.
    KeysBindMoreThanOneProfile,
}

impl DeadLetterReason {
    /// The `Message` attribute the report carries: entirely fixed text per class,
    /// interpolating nothing out of the object or the request.
    pub const fn message(self) -> &'static str {
        match self {
            Self::ProfileCreationNotAllowed => "Profile Creation is not allowed",
            Self::KeysBindMoreThanOneProfile => {
                "All keys of this object are binding to more than one profiles"
            }
        }
    }
}

/// One object a domain's ingest rejected, as the report of it names it.
#[derive(Debug, Clone)]
pub struct RejectedObject {
    /// The domain the ingest was made in.
    pub domain_name: String,
    /// The profile object type the object was ingested under.
    pub object_type_name: String,
    /// The object as the request carried it, which is what the report's body is.
    pub object: String,
    /// Why it was rejected.
    pub reason: DeadLetterReason,
    /// The queue the domain reports its ingestion errors to.
    pub queue_url: String,
}

/// Report `rejected` on the dead-letter queue its domain is configured with: one message
/// whose body is the submitted object and whose attributes name the domain, the object type
/// and the class of rejection.
///
/// The publish is the service's own, made as [`SERVICE_PRINCIPAL`] over the in-process
/// callback and addressed as [`addressed_queue`] resolves the domain's configured value, so
/// here too nothing a request carried is a destination. A queue that cannot be written to
/// drops the report, which is logged and changes nothing about the ingest: the configuring
/// call is where a queue the service cannot reach is refused.
pub async fn report_rejected_object(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    rejected: &RejectedObject,
) {
    let Some((_, addressed)) = addressed_queue(region, &rejected.queue_url) else {
        ::tracing::warn!(
            domain = %rejected.domain_name,
            queue = %rejected.queue_url,
            "a rejected object could not be reported: the domain's dead-letter queue url \
             names no queue"
        );
        return;
    };
    let client = ::service_common::sqs_client::sqs_client_over_callback(callback, region);
    let attribute = |value: &str| {
        ::aws_sdk_sqs::types::MessageAttributeValue::builder()
            .data_type(STRING_ATTRIBUTE_TYPE)
            .string_value(value)
            .build()
    };
    let mut request = client
        .send_message()
        .queue_url(&addressed)
        .message_body(&rejected.object);
    for (name, value) in [
        (DOMAIN_NAME_ATTRIBUTE, rejected.domain_name.as_str()),
        (OBJECT_TYPE_NAME_ATTRIBUTE, rejected.object_type_name.as_str()),
        (MESSAGE_ATTRIBUTE, rejected.reason.message()),
    ] {
        match attribute(value) {
            Ok(value) => request = request.message_attributes(name, value),
            Err(error) => ::tracing::warn!(
                attribute = %name,
                error = %error,
                "an attribute of a dead-letter report could not be carried"
            ),
        }
    }
    if let Err(error) = request.send().await {
        ::tracing::warn!(
            domain = %rejected.domain_name,
            queue = %rejected.queue_url,
            error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
            "a rejected object could not be reported to the domain's dead-letter queue"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A queue policy with one statement, written as a client would send it.
    fn policy(effect: &str, principal: &str, action: &str, condition: Option<&str>) -> String {
        let condition = condition
            .map(|condition| format!(",\"Condition\":{condition}"))
            .unwrap_or_default();
        format!(
            "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"{effect}\",\
             \"Principal\":{{\"Service\":\"{principal}\"}},\"Action\":\"{action}\",\
             \"Resource\":\"{QUEUE}\"{condition}}}]}}"
        )
    }

    /// The queue every row is about.
    const QUEUE: &str = "arn:aws:sqs:us-east-1:000000000000:errors";

    /// The domain the publish is made for.
    const DOMAIN: &str = "arn:aws:profile:us-east-1:000000000000:domains/orders";

    /// RULE: the publish lands only where the queue's own policy grants this service
    /// `sqs:SendMessage` for the domain it is made for.
    ///
    /// The rows differ along what the rule generalises over: whether a statement names this
    /// service at all, its effect, the action it names (exact, wildcard, another one), and
    /// what a condition scopes the grant to (this domain, another domain, this account).
    #[test]
    fn a_publish_is_granted_only_by_the_queues_own_policy() {
        let rows: [(&str, String, bool); 10] = [
            (
                "a grant of the action to this service",
                policy("Allow", SERVICE_PRINCIPAL, "sqs:SendMessage", None),
                true,
            ),
            (
                "a grant through a wildcard action",
                policy("Allow", SERVICE_PRINCIPAL, "sqs:*", None),
                true,
            ),
            (
                "an explicit deny of the action",
                policy("Deny", SERVICE_PRINCIPAL, "sqs:SendMessage", None),
                false,
            ),
            (
                "a grant to another service",
                policy("Allow", "sns.amazonaws.com", "sqs:SendMessage", None),
                false,
            ),
            (
                "a grant of another action",
                policy("Allow", SERVICE_PRINCIPAL, "sqs:ReceiveMessage", None),
                false,
            ),
            (
                "a grant scoped to this domain's source ARN",
                policy(
                    "Allow",
                    SERVICE_PRINCIPAL,
                    "sqs:SendMessage",
                    Some(&format!(
                        "{{\"ArnEquals\":{{\"aws:SourceArn\":\"{DOMAIN}\"}}}}"
                    )),
                ),
                true,
            ),
            (
                "a grant scoped to another domain's source ARN",
                policy(
                    "Allow",
                    SERVICE_PRINCIPAL,
                    "sqs:SendMessage",
                    Some(
                        "{\"ArnEquals\":{\"aws:SourceArn\":\
                         \"arn:aws:profile:us-east-1:000000000000:domains/other\"}}",
                    ),
                ),
                false,
            ),
            (
                "a grant scoped to this account",
                policy(
                    "Allow",
                    SERVICE_PRINCIPAL,
                    "sqs:SendMessage",
                    Some("{\"StringEquals\":{\"aws:SourceAccount\":\"000000000000\"}}"),
                ),
                true,
            ),
            (
                "a grant scoped to another account",
                policy(
                    "Allow",
                    SERVICE_PRINCIPAL,
                    "sqs:SendMessage",
                    Some("{\"StringEquals\":{\"aws:SourceAccount\":\"111122223333\"}}"),
                ),
                false,
            ),
            ("no policy at all", String::new(), false),
        ];
        for (case, document, expected) in rows {
            let actual = grants_publish(&document, QUEUE, DOMAIN);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the publish to be granted {expected}, got {actual}"
            );
        }
    }

    /// RULE: a configured value names a queue by its IDENTITY — the owner and name its
    /// address carries — and what the publish is addressed by is this emulator's own address
    /// for that queue, never the host a caller sent.
    ///
    /// The rows differ along the form the value arrives in: the absolute address a client is
    /// handed, one carrying another account, one carrying no account segment, the origin
    /// form, one whose authority is somewhere else entirely, and values naming no queue at
    /// all.
    #[test]
    fn a_configured_value_is_addressed_as_the_queue_it_names() {
        let account = ::engine::emulator_account_id();
        let rows: [(&str, &str, Option<String>); 7] = [
            (
                "the absolute address a client is handed",
                "https://sqs.us-east-1.amazonaws.com/000000000000/errors",
                Some("https://sqs.us-east-1.amazonaws.com/000000000000/errors".to_string()),
            ),
            (
                "one carrying another account",
                "https://sqs.us-east-1.amazonaws.com/111122223333/errors",
                Some("https://sqs.us-east-1.amazonaws.com/111122223333/errors".to_string()),
            ),
            (
                "one carrying no account segment",
                "https://sqs.us-east-1.amazonaws.com/errors",
                Some(format!("https://sqs.us-east-1.amazonaws.com/{account}/errors")),
            ),
            (
                "the origin form",
                "/000000000000/errors",
                Some("https://sqs.us-east-1.amazonaws.com/000000000000/errors".to_string()),
            ),
            (
                // The authority is discarded: what the publish is addressed by is written
                // from the queue's identity and this Region.
                "one whose authority is somewhere else entirely",
                "http://somewhere.invalid:8080/000000000000/errors",
                Some("https://sqs.us-east-1.amazonaws.com/000000000000/errors".to_string()),
            ),
            ("a value naming no queue at all", "", None),
            ("the root path", "/", None),
        ];
        for (case, configured, expected) in rows {
            let actual = addressed_queue("us-east-1", configured).map(|(_, url)| url);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {configured:?} to be addressed as {expected:?}, got \
                 {actual:?}"
            );
        }
    }

    /// RULE: the refusal a configuring call answers is fixed text whose one variable part
    /// is the queue URL the request carried.
    #[test]
    fn the_refusal_interpolates_only_the_queue_url_the_request_carried() {
        let rows = [
            "https://sqs.us-east-1.amazonaws.com/000000000000/errors",
            "https://sqs.eu-west-1.amazonaws.com/111122223333/errors.fifo",
            "",
        ];
        for queue_url in rows {
            let actual = test_publish_failed(queue_url);
            let expected = format!(
                "Failed to publish test SQS message to your queue: {queue_url}. Please check \
                 if the queue has a policy that enables Amazon Connect Customer Profiles to \
                 send messages to it. "
            );
            assert_eq!(
                actual, expected,
                "case {queue_url:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: each class of rejection carries the service's own fixed sentence for it.
    #[test]
    fn each_rejection_class_carries_its_own_fixed_sentence() {
        let rows = [
            (
                DeadLetterReason::ProfileCreationNotAllowed,
                "Profile Creation is not allowed",
            ),
            (
                DeadLetterReason::KeysBindMoreThanOneProfile,
                "All keys of this object are binding to more than one profiles",
            ),
        ];
        for (reason, expected) in rows {
            let actual = reason.message();
            assert_eq!(
                actual, expected,
                "case {reason:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
