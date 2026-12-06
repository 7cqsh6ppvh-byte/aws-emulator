// SPDX-License-Identifier: CC0-1.0

//! Whether a trigger's DESTINATION lets this service reach it — the one reading of the
//! CodeCommit -> destination authorization boundary, consulted wherever a trigger's record
//! is sent.
//!
//! # The rule this module implements
//!
//! A repository trigger is delivered by CODECOMMIT ITSELF, as its own service principal
//! ([`super::SERVICE_PRINCIPAL`]) and on behalf of the repository the trigger is on — a
//! trigger carries no role for the service to assume, and `RepositoryTrigger` has no member
//! for one (`smithy_query(query="shape",shape="RepositoryTrigger")`). So what admits the
//! delivery is the DESTINATION's own resource-based policy: the document the destination's
//! service reports for it, evaluated for that service principal, on the action the delivery
//! performs, over the destination, with the REPOSITORY's ARN as the `aws:SourceArn` such a
//! grant is scoped by. A destination whose policy states no such grant — including one that
//! carries no policy at all, and a name that resolves to no resource, which carry nothing —
//! admits nothing, so its trigger did not run.
//!
//! For a function destination that is Lambda's `AddPermission`/`GetPolicy` document and the
//! `lambda:InvokeFunction` action: granting CodeCommit permission to invoke the function is
//! what an operator does before relying on the trigger, and `TestRepositoryTriggers` is how
//! they check it — which is why the test has to answer the question rather than assume it.
//! [`grant_of`] is the question itself, written over the action and the destination rather
//! than over one destination kind, so the other destination a trigger may name — an Amazon
//! SNS topic — is a reader of this same decision rather than a second reading of it.
//!
//! For a TOPIC destination TWO documents are in force, and the delivery needs both
//! ([`topic_publish_grant`]). The first is the topic's OWN access policy, on the action the
//! delivery performs on it ([`PUBLISH_ACTION`]): a publish Amazon SNS accepts is one that
//! policy admits, so a topic whose document states no grant to this service principal is a
//! topic the record is never published to — which is the permission an operator adds to a
//! topic before relying on a trigger that names it. The second is the policy of the KEY the
//! topic seals its messages under: a topic carrying `KmsMasterKeyId` has every message
//! published to it encrypted under that customer managed key, and the key is reached as this
//! service's own principal through Amazon SNS — which is why the permissions AWS documents on
//! such a key are `kms:GenerateDataKey*` and `kms:Decrypt` for this principal
//! ([`SEALING_OPERATIONS`]). A key whose own policy admits this principal neither of them
//! seals nothing, so the record is never published either. A topic on no customer managed key
//! has no such key document in force, and its access policy alone decides.
//!
//! A topic's access policy is scoped by the condition keys the PUBLISH carries
//! ([`publish_context`]): the repository the delivery is made for and the account that owns it,
//! which is also the account Amazon SNS's own topic policies are written against
//! ([`SOURCE_OWNER_CONDITION_KEY`]) — so the document SNS generates for a topic whose owner
//! has set none admits a delivery made for a repository of that same account, and a document
//! its owner wrote admits exactly what it states.
//!
//! The policy is read FROM THE OWNING SERVICE rather than held a second time here, so a
//! permission added or removed there takes effect on the next delivery; and the decision is
//! [`::service_common::iam_authorization`], the tree's one evaluation of policy documents,
//! so this service and every other one handed the same document decide alike.
//!
//! What a read establishes is one of three things ([`InvocationGrant`]): the destination's
//! policy admits this service, the owning service ANSWERED something that admits it nothing,
//! or nothing answered at all — in which case nothing is established here and the delivery
//! itself is what reports how it went.
//!
//! Every hop travels the in-process callback into this same emulator — on the client the
//! sending module builds for a function ([`super::trigger_notifications`]), and on the one
//! built here for a topic's key: it opens no socket and cannot leave this process,
//! and the ARNs it carries are request members of a call this emulator serves itself rather
//! than a destination anything dials. The Region each hop is addressed in is the LABEL read
//! out of the destination's own ARN, so no part of a request can be an authority.

use ::service_common::iam_authorization::{resource_decision, Decision, Request};

/// The IAM action a delivery to a FUNCTION destination performs on that function.
pub const INVOKE_FUNCTION_ACTION: &str = "lambda:InvokeFunction";

/// The IAM action a delivery to a TOPIC destination performs on that topic: the record is
/// PUBLISHED to it, which is the permission the topic's own access policy has to state for
/// this service.
pub const PUBLISH_ACTION: &str = "sns:Publish";

/// The condition key naming the resource a cross-service request was made FOR — the
/// repository whose trigger is being delivered — which is what a grant to a service principal
/// is scoped by.
const SOURCE_ARN_CONDITION_KEY: &str = "aws:SourceArn";

/// The condition key naming the ACCOUNT that resource belongs to: the other key such a grant
/// is scoped by.
const SOURCE_ACCOUNT_CONDITION_KEY: &str = "aws:SourceAccount";

/// The condition key naming the account a PUBLISH is made on behalf of, as Amazon SNS's own
/// topic policies name it: the document SNS generates for a topic whose owner has set none is
/// written against it, so a delivery made for a repository of the topic's own account is one
/// that document admits.
const SOURCE_OWNER_CONDITION_KEY: &str = "AWS:SourceOwner";

/// The topic attribute carrying the topic's own access policy, as `GetTopicAttributes` reports
/// it — the document its owner set, or the one Amazon SNS generates for a topic whose owner
/// set none.
const POLICY_ATTRIBUTE: &str = "Policy";

/// The condition key naming the service a KMS request was made THROUGH, whose value is that
/// service's regional endpoint name: a trigger's record is sealed as Amazon SNS publishes it,
/// so the key is reached through that service rather than asked of KMS by this one.
const VIA_SERVICE_CONDITION_KEY: &str = "kms:ViaService";

/// The IAM actions sealing ONE record under a customer managed key performs: the data key the
/// record is encrypted under is generated, and a data key already in use is decrypted to seal
/// another record under it — which is why the permissions AWS documents on the key of a topic
/// a repository trigger publishes to are `kms:GenerateDataKey*` and `kms:Decrypt`. A grant
/// withheld on either withholds the record.
///
/// Each is spelled as the IAM action it is, since the key policy is what names them.
const SEALING_OPERATIONS: [&str; 2] = ["kms:GenerateDataKey", "kms:Decrypt"];

/// The topic attribute naming the customer managed key a topic seals its messages under, as
/// `GetTopicAttributes` reports it.
const KMS_MASTER_KEY_ID_ATTRIBUTE: &str = "KmsMasterKeyId";

/// The error code the owning service refuses a read of a policy that is not there with, which
/// is the answer both a resource holding no policy and a name resolving to no resource earn.
///
/// For a delivery those are the same thing — there is no document granting this service
/// anything — so that answer is read as the absence of a grant rather than as a failed read.
const POLICY_ABSENT_CODE: &str = "ResourceNotFoundException";

/// The `failureMessage` of a trigger whose destination this service could not reach.
///
/// One FIXED sentence, naming nothing of the request: CodeCommit does not tell the three
/// conditions it covers apart — a destination it is not permitted to act on, a destination
/// whose encryption key it cannot use, and a destination that is not there — so a trigger
/// that did not run for any of them is reported with this one wording rather than with the
/// answer the destination's own service gave.
pub const DESTINATION_INACCESSIBLE_MESSAGE: &str = "AWS CodeCommit does not have access to \
     the destination, the destination's KMS key or the destination does not exist.";

/// What reading a destination's grant of this service's delivery established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvocationGrant {
    /// The destination's resource-based policy admits this service's delivery.
    Admitted,
    /// The owning service ANSWERED that there is no such destination, or that the policy it
    /// holds for it admits this service's delivery nothing.
    Withheld,
    /// Nothing answered: the read failed in a way nothing can be concluded from, so nothing
    /// about the destination was established and the delivery itself reports how it went.
    Unanswered,
}

/// Read whether the function at `function_arn` admits an invocation this service makes for
/// the repository whose ARN is `repository_arn`.
///
/// `client` is the in-process Lambda client of the Region the function's own ARN names, which
/// is the one the delivery is made on ([`super::trigger_notifications`]).
///
/// Call it with this service's store guard RELEASED: the read reaches another service's
/// handler, which takes that service's own lock.
pub async fn function_invocation_grant(
    client: &::aws_sdk_lambda::Client,
    function_arn: &str,
    repository_arn: &str,
) -> InvocationGrant {
    let document = match client.get_policy().function_name(function_arn).send().await {
        Ok(reported) => reported.policy.unwrap_or_default(),
        Err(error)
            if ::aws_smithy_types::error::metadata::ProvideErrorMetadata::code(&error)
                == Some(POLICY_ABSENT_CODE) =>
        {
            // Nothing to evaluate: a function holding no policy, and a name no function
            // resolves to, both grant this service nothing.
            return InvocationGrant::Withheld;
        }
        Err(error) => {
            ::tracing::warn!(
                destination = %function_arn,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "nothing answered about the resource policy of a trigger's function \
                 destination; its grant is left unread"
            );
            return InvocationGrant::Unanswered;
        }
    };
    grant_of(
        &document,
        INVOKE_FUNCTION_ACTION,
        function_arn,
        repository_arn,
    )
}

/// Read whether the record a trigger sends to the topic at `topic_arn` may be PUBLISHED to it:
/// whether every document in force over that publish admits this service the delivery made for
/// the repository whose ARN is `repository_arn`.
///
/// `attributes` are the attributes that topic reports, read by
/// [`super::trigger_topic_destination`], which carry both documents: the topic's own access
/// policy, and the identifier of the key it seals its messages under.
/// `region` is the Region the topic's own ARN names, which is the one the delivery is
/// addressed in and the endpoint the key is asked of.
///
/// The access policy is read FIRST, because a publish the topic does not admit is one no key
/// is ever asked about. [`InvocationGrant::Admitted`] for a topic whose policy admits the
/// publish and which is on no customer managed key: no key policy is in force over such a
/// record. [`InvocationGrant::Unanswered`] wherever nothing of the kind can be shown, so a
/// record is never withheld on a guess — no KMS to ask, an identifier naming no key, a key
/// Amazon Web Services manages (whose policy AWS writes for the service that owns it) and a
/// key no cryptographic operation can use right now at all, which is a different failure from
/// a permission the key withholds and one the publish itself reports.
///
/// Call it with this service's store guard RELEASED: the reads reach other services' handlers,
/// which take those services' own locks.
pub async fn topic_publish_grant(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    topic_arn: &str,
    attributes: &::std::collections::HashMap<String, String>,
    repository_arn: &str,
) -> InvocationGrant {
    let document = attributes
        .get(POLICY_ATTRIBUTE)
        .map(String::as_str)
        .unwrap_or_default();
    if topic_policy_grant(document, topic_arn, repository_arn) == InvocationGrant::Withheld {
        return InvocationGrant::Withheld;
    }
    let master_key_id = attributes
        .get(KMS_MASTER_KEY_ID_ATTRIBUTE)
        .map(|value| value.trim())
        // An empty `KmsMasterKeyId` is how a caller takes a topic OFF its key, so it is no key
        // identifier and nothing is asked of KMS for it.
        .filter(|value| !value.is_empty());
    let Some(master_key_id) = master_key_id else {
        return InvocationGrant::Admitted;
    };
    sealing_grant(callback, region, master_key_id, repository_arn).await
}

/// What the KEY the topic seals its messages under says about this service's record: whether
/// its own policy admits this principal every operation sealing one record performs.
///
/// The use is one Amazon SNS makes for this service rather than one asked of KMS directly, so
/// it is judged as arriving THROUGH that service — the value of [`VIA_SERVICE_CONDITION_KEY`]
/// a key policy scoped by it is written against. The principal is a SERVICE, so the key's own
/// policy is the only document in force (see the module docs), and a key carrying only the
/// policy `CreateKey` writes for the account root admits this record nothing until a statement
/// names the principal.
async fn sealing_grant(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    master_key_id: &str,
    repository_arn: &str,
) -> InvocationGrant {
    let Some((key_arn, policy)) = judged_key(callback, region, master_key_id).await else {
        return InvocationGrant::Unanswered;
    };
    let mut context = source_context(repository_arn);
    context.push((
        VIA_SERVICE_CONDITION_KEY.to_string(),
        format!(
            "{}.{region}.amazonaws.com",
            super::TRIGGER_DESTINATION_TOPIC_NAMESPACE
        ),
    ));
    let withheld = SEALING_OPERATIONS
        .iter()
        .any(|action| stated_by(&policy, action, &key_arn, &context) == InvocationGrant::Withheld);
    if withheld {
        InvocationGrant::Withheld
    } else {
        InvocationGrant::Admitted
    }
}

/// What KMS holds for the key `master_key_id` names: the key's own ARN and the policy attached
/// to it, or `None` when nothing KMS stated decides the seal (see [`topic_publish_grant`]).
///
/// Two reads, because the decision needs both: WHO manages the key and what state it is in
/// (`DescribeKey`) and the key policy itself (`GetKeyPolicy`).
async fn judged_key(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    master_key_id: &str,
) -> Option<(String, String)> {
    let client = kms_client(callback, region);
    let described = match client.describe_key().key_id(master_key_id).send().await {
        Ok(described) => described,
        Err(error) => return unstated_key(master_key_id, &error),
    };
    let metadata = described.key_metadata()?;
    // "The manager of the KMS key. KMS keys in your Amazon Web Services account are either
    // customer managed or Amazon Web Services managed" (`KeyMetadata$KeyManager`): the policy
    // of a key Amazon Web Services manages is written by AWS for the service that uses the
    // key, so no statement of this account's is asked for. A key that is not ENABLED can take
    // no cryptographic operation at all right now, which is a different failure from a
    // permission the key withholds, and the publish reports that one itself.
    if metadata.key_manager() != Some(&::aws_sdk_kms::types::KeyManagerType::Customer)
        || metadata.key_state() != Some(&::aws_sdk_kms::types::KeyState::Enabled)
    {
        return None;
    }
    let key_arn = metadata.arn()?.to_string();
    match client.get_key_policy().key_id(master_key_id).send().await {
        Ok(answer) => answer.policy.map(|policy| (key_arn, policy)),
        Err(error) => unstated_key(master_key_id, &error),
    }
}

/// Note that KMS did not state the facts of the key `master_key_id` names, and so that the key
/// decides nothing about the record.
///
/// Worth a line to an operator, because a deployment with no KMS to ask is one where this half
/// of the decision does not run at all; the identifier is rendered in its escaped `Debug` form,
/// so one carrying a newline cannot forge a log line.
fn unstated_key<E: ::std::error::Error + 'static, R: ::std::fmt::Debug>(
    master_key_id: &str,
    failure: &::aws_sdk_kms::error::SdkError<E, R>,
) -> Option<(String, String)> {
    ::tracing::debug!(
        kms_key = ?master_key_id,
        error = %::aws_smithy_types::error::display::DisplayErrorContext(failure),
        "a repository trigger's topic destination names an encryption key KMS did not state \
         its facts for, so the key decides nothing here and the delivery answers for it"
    );
    None
}

/// The KMS client the key of a topic destination is asked about, over the IN-PROCESS callback
/// into this same emulator, addressed in `region`.
///
/// The `endpoint_url` is an ADDRESS the in-process router reads, never a host any resolver
/// looks up, and `region` is the label read out of the destination's own ARN, so a caller
/// cannot steer that authority. There is nothing to retry, time out, cache an identity for or
/// watch for a stalled stream over that transport — each would need a sleep implementation this
/// client is not given — and the credentials the callback hands over are the emulator's own,
/// which only sign this operation's in-process calls and are never put in a response or a log.
///
/// It is built here rather than taken from a request's context because a trigger's record is
/// delivered on a task of its own, with no operation context to build one from
/// ([`super::trigger_notifications::deliver_all_detached`]).
fn kms_client(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
) -> ::aws_sdk_kms::Client {
    let config = ::aws_sdk_kms::Config::builder()
        .behavior_version(::aws_sdk_kms::config::BehaviorVersion::latest())
        .http_client(callback.http_client())
        .credentials_provider(callback.aws_credentials_provider())
        .region(::aws_sdk_kms::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://kms.{region}.amazonaws.com"))
        .retry_config(::aws_sdk_kms::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_kms::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_kms::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_kms::config::StalledStreamProtectionConfig::disabled())
        .build();
    ::aws_sdk_kms::Client::from_conf(config)
}

/// What `document` — the topic's own access policy — says about this service publishing one
/// record to the topic at `topic_arn` for the repository at `repository_arn`.
///
/// The same IAM question [`grant_of`] asks of a function's policy, on the action a publish
/// performs and under the keys a publish carries ([`publish_context`]), so the two destinations
/// a trigger may name are judged on one reading rather than two.
pub fn topic_policy_grant(
    document: &str,
    topic_arn: &str,
    repository_arn: &str,
) -> InvocationGrant {
    stated_by(
        document,
        PUBLISH_ACTION,
        topic_arn,
        &publish_context(repository_arn),
    )
}

/// What `document` — the destination's own resource-based policy — says about this service
/// performing `action` on `destination_arn` for the repository at `repository_arn`.
///
/// The ordinary IAM question (may this principal perform this action on this resource?),
/// answered by the shared evaluation of policy documents. The principal is a SERVICE, which
/// holds no identity-based policies of its own, so the destination's resource policy is the
/// only document in force and with nothing stated the implicit deny stands.
///
/// The keys such a grant is scoped by are both supplied and DECLARED as modelled, so a
/// statement conditioned on them is decided rather than left undecided, and a grant narrowed
/// to one repository admits that repository's deliveries alone.
fn grant_of(
    document: &str,
    action: &str,
    destination_arn: &str,
    repository_arn: &str,
) -> InvocationGrant {
    stated_by(
        document,
        action,
        destination_arn,
        &source_context(repository_arn),
    )
}

/// The condition keys a delivery made for the repository at `repository_arn` carries: the
/// repository itself and the account it belongs to, which are the keys a grant to a service
/// principal is scoped by. An ARN naming no account declares an empty value rather than a
/// guess.
fn source_context(repository_arn: &str) -> Vec<(String, String)> {
    vec![
        (
            SOURCE_ARN_CONDITION_KEY.to_string(),
            repository_arn.to_string(),
        ),
        (
            SOURCE_ACCOUNT_CONDITION_KEY.to_string(),
            source_account(repository_arn),
        ),
    ]
}

/// The condition keys a PUBLISH made for the repository at `repository_arn` carries: the two
/// keys every delivery is scoped by ([`source_context`]), and the account the publish is made
/// on behalf of under the name Amazon SNS's own topic policies give it
/// ([`SOURCE_OWNER_CONDITION_KEY`]).
fn publish_context(repository_arn: &str) -> Vec<(String, String)> {
    let mut context = source_context(repository_arn);
    context.push((
        SOURCE_OWNER_CONDITION_KEY.to_string(),
        source_account(repository_arn),
    ));
    context
}

/// The account the repository at `repository_arn` belongs to, which is the account on whose
/// behalf its triggers are delivered. An ARN naming none answers an empty value rather than a
/// guess.
fn source_account(repository_arn: &str) -> String {
    ::service_common::arn::parse(repository_arn)
        .map(|arn| arn.account.to_string())
        .unwrap_or_default()
}

/// What one resource-based `document` states about this service performing `action` on
/// `resource_arn` under `context` — the ONE evaluation every document in force on a delivery
/// is read by, so a function's own policy and a topic's encryption key cannot be judged on
/// different terms.
///
/// Every key `context` carries is also DECLARED as modelled, so a statement conditioned on one
/// is decided rather than left undecided.
fn stated_by(
    document: &str,
    action: &str,
    resource_arn: &str,
    context: &[(String, String)],
) -> InvocationGrant {
    let principals = [super::SERVICE_PRINCIPAL.to_string()];
    let published: Vec<&str> = context.iter().map(|(key, _)| key.as_str()).collect();
    let request = Request::new(action, resource_arn, &principals)
        .with_context(context)
        .with_published_keys(&published);
    if resource_decision(document, &request) == Decision::Allowed {
        InvocationGrant::Admitted
    } else {
        InvocationGrant::Withheld
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The repository every grant below is scoped to, and the function it is granted on.
    const REPOSITORY_ARN: &str = "arn:aws:codecommit:us-east-1:000000000000:MyDemoRepo";
    const OTHER_REPOSITORY_ARN: &str = "arn:aws:codecommit:us-east-1:000000000000:OtherRepo";
    const FUNCTION_ARN: &str = "arn:aws:lambda:us-east-1:000000000000:function:on-change";

    /// One statement document, as Lambda's `AddPermission` renders the grant it stores.
    fn policy(principal: &str, action: &str, resource: &str, condition: Option<&str>) -> String {
        let condition = condition
            .map(|condition| format!(",\"Condition\":{condition}"))
            .unwrap_or_default();
        format!(
            "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Sid\":\"cc\",\"Effect\":\"Allow\",\
             \"Principal\":{{\"Service\":\"{principal}\"}},\"Action\":\"{action}\",\
             \"Resource\":\"{resource}\"{condition}}}]}}"
        )
    }

    /// A grant admits a delivery only when it names this service, the action the delivery
    /// performs, the destination it is made to and the repository it is made for: the rows
    /// differ along which of those four the statement names, and along the form the
    /// `aws:SourceArn` scope takes.
    #[test]
    fn a_grant_admits_only_what_it_names() {
        let arn_like = |value: &str| format!("{{\"ArnLike\":{{\"AWS:SourceArn\":\"{value}\"}}}}");
        let rows: Vec<(&str, String, InvocationGrant)> = vec![
            (
                "a grant to this service, scoped to this repository",
                policy(
                    "codecommit.amazonaws.com",
                    INVOKE_FUNCTION_ACTION,
                    FUNCTION_ARN,
                    Some(&arn_like(REPOSITORY_ARN)),
                ),
                InvocationGrant::Admitted,
            ),
            (
                "a grant to this service, scoped to no repository at all",
                policy(
                    "codecommit.amazonaws.com",
                    INVOKE_FUNCTION_ACTION,
                    FUNCTION_ARN,
                    None,
                ),
                InvocationGrant::Admitted,
            ),
            (
                "a grant whose repository scope is a wildcard the repository matches",
                policy(
                    "codecommit.amazonaws.com",
                    INVOKE_FUNCTION_ACTION,
                    FUNCTION_ARN,
                    Some(&arn_like("arn:aws:codecommit:us-east-1:000000000000:*")),
                ),
                InvocationGrant::Admitted,
            ),
            (
                "a grant scoped to another repository",
                policy(
                    "codecommit.amazonaws.com",
                    INVOKE_FUNCTION_ACTION,
                    FUNCTION_ARN,
                    Some(&arn_like(OTHER_REPOSITORY_ARN)),
                ),
                InvocationGrant::Withheld,
            ),
            (
                "a grant to another service principal",
                policy(
                    "sns.amazonaws.com",
                    INVOKE_FUNCTION_ACTION,
                    FUNCTION_ARN,
                    None,
                ),
                InvocationGrant::Withheld,
            ),
            (
                "a grant of another action",
                policy(
                    "codecommit.amazonaws.com",
                    "lambda:GetFunction",
                    FUNCTION_ARN,
                    None,
                ),
                InvocationGrant::Withheld,
            ),
            (
                "a grant on another function",
                policy(
                    "codecommit.amazonaws.com",
                    INVOKE_FUNCTION_ACTION,
                    "arn:aws:lambda:us-east-1:000000000000:function:other",
                    None,
                ),
                InvocationGrant::Withheld,
            ),
            (
                "no policy at all",
                String::new(),
                InvocationGrant::Withheld,
            ),
        ];
        for (case, document, expected) in rows {
            let read = grant_of(
                &document,
                INVOKE_FUNCTION_ACTION,
                FUNCTION_ARN,
                REPOSITORY_ARN,
            );
            assert_eq!(
                read, expected,
                "case {case:?}: expected {expected:?}, got {read:?} for {document}"
            );
        }
    }
}
