// SPDX-License-Identifier: CC0-1.0

//! The documents in force on the TARGET: whether the resource an occurrence's call acts
//! on withholds that call, beside what the execution role's own permissions say about it.
//!
//! `Target$RoleArn` is "the IAM role that EventBridge Scheduler will use for this target
//! when the schedule is invoked", so an occurrence's call is made BY a principal — the
//! session that role is assumed under — and is authorized the ordinary IAM way. Two kinds
//! of document decide such a call, and AWS evaluates them TOGETHER: the identity-based
//! policies in force on the role ([`super::invocation`] asks IAM for those), and the
//! RESOURCE-BASED policy the resource the call acts on carries. An explicit `Deny` in
//! either refuses the call whatever the other allows — the whole point of a least-trust
//! document on a destination — so a role holding the action in its identity policy still
//! cannot reach a resource whose own policy denies it, and the occurrence fails and is
//! dead-lettered like any other failed invocation.
//!
//! This module answers the resource half, for the resources whose own service publishes
//! the whole document a client wrote and serves a read of it: an Amazon SQS queue
//! (`GetQueueAttributes`'s `Policy`, written by `SetQueueAttributes`), an Amazon SNS topic
//! (`GetTopicAttributes`'s `Policy`, written by `SetTopicAttributes` and `AddPermission`),
//! an Amazon EventBridge event bus (`DescribeEventBus`'s `Policy`, written by
//! `PutPermission`) and an AWS Lambda function (`GetPolicy`'s `Policy`, written by
//! `AddPermission`). It is read by the RESOURCE the call acts on rather than by the kind
//! of target the schedule states, so a UNIVERSAL target whose call acts on one of them is
//! decided by the same document a templated target naming it is.
//!
//! A resource of any other kind is not judged here and withholds nothing: what such a
//! call comes to is the invoked operation's own answer, which is what the invocation
//! reports. The same holds wherever nothing could be read — a resource that did not
//! answer, a document that is not one, an emulator with no such service mounted — since
//! none of those is the destination refusing the call.
//!
//! Each question goes to the service that OWNS the answer, over the in-process callback,
//! and the decision itself is [`::service_common::iam_authorization`], the tree's one
//! evaluation of policy documents against `(action, resource, principal)` — so this
//! service and the destination's own front door read one document alike.

use super::invocation::Access;

/// The attribute Amazon SNS reports a topic's access policy under: `GetTopicAttributes`'s
/// `Policy`, "the JSON serialization of the topic's access control policy".
const TOPIC_POLICY_ATTRIBUTE: &str = "Policy";

/// The refusal the resource-based policy in force on the resource `access` is taken on
/// withholds this invocation's call with, or `None` where it withholds nothing.
///
/// `principals` is every spelling of the principal the call is made by that such a
/// document may name — the session the execution role was assumed under and the role's own
/// ARN — and the first of them is the one a refusal NAMES, which is the session the call
/// was really made as. `region` is the Region the call is made in, which is where the
/// resource is addressed.
pub(crate) async fn withheld_by_resource_policy(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    access: &Access,
    principals: &[String],
) -> Option<String> {
    let policy = resource_policy(callback, region, &access.resource).await?;
    let policy = policy.trim();
    if policy.is_empty() {
        return None;
    }
    // The keys this call ANSWERS for are the ones the access request carries a value for:
    // a statement conditioned on one of them is decided, while one conditioned on a key
    // the call can say nothing about stays undecided and withholds nothing.
    let published: Vec<&str> = access.context.iter().map(|(key, _)| key.as_str()).collect();
    let asked = ::service_common::iam_authorization::Request::new(
        &access.action,
        &access.resource,
        principals,
    )
    .with_context(&access.context)
    .with_published_keys(&published);
    let denied = ::service_common::iam_authorization::resource_decision(policy, &asked)
        == ::service_common::iam_authorization::Decision::Denied;
    if !denied {
        // An ALLOW and a document that says nothing both withhold nothing: within the
        // account a grant from either kind of document authorizes the call, and the
        // identity half is asked for that grant separately ([`super::invocation`]).
        return None;
    }
    let principal = principals.first().map_or("", String::as_str);
    Some(format!(
        "{} {}",
        ::service_common::iam_authorization::not_authorized_to_perform(
            principal,
            &super::invocation::reported_action(&access.action),
            &access.resource,
        ),
        ::service_common::iam_authorization::RESOURCE_POLICY_EXPLICIT_DENY,
    ))
}

/// The resource-based policy the resource `resource_arn` names carries, read from the
/// service that holds it — and `None` for a resource of a kind this module does not read
/// one for, and wherever nothing could be read (see the module docs).
async fn resource_policy(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    resource_arn: &str,
) -> Option<String> {
    let parsed = ::service_common::arn::parse(resource_arn)?;
    let region = ::service_common::arn::region_of(resource_arn, parsed.vendor).unwrap_or(region);
    match parsed.vendor {
        super::invocation::SQS_ARN_NAMESPACE => {
            queue_policy(callback, region, parsed.account, parsed.resource).await
        }
        super::invocation::SNS_ARN_NAMESPACE => {
            topic_policy(callback, region, resource_arn).await
        }
        super::invocation::LAMBDA_ARN_NAMESPACE => {
            function_policy(callback, region, resource_arn).await
        }
        super::event_bridge_target::EVENTS_ARN_NAMESPACE
            if super::event_bridge_target::names_event_bus(&parsed) =>
        {
            event_bus_policy(callback, region, resource_arn).await
        }
        _ => None,
    }
}

/// The `Policy` the queue of `name` in `account` carries, as Amazon SQS reports it.
///
/// A queue is addressed by its url rather than by its ARN, which is resolved the one way
/// this service resolves it ([`super::invocation::served_queue_url`]), so the queue whose
/// policy is read is the queue the invocation itself would reach.
async fn queue_policy(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    account: &str,
    name: &str,
) -> Option<String> {
    let url = super::invocation::served_queue_url(callback, region, account, name).await?;
    let answered = super::invocation::sqs_client(callback, region)
        .get_queue_attributes()
        .queue_url(&url)
        .attribute_names(::aws_sdk_sqs::types::QueueAttributeName::Policy)
        .send()
        .await;
    match answered {
        Ok(answer) => answer
            .attributes()
            .and_then(|attributes| {
                attributes.get(&::aws_sdk_sqs::types::QueueAttributeName::Policy)
            })
            .cloned(),
        Err(error) => {
            unread("queue", &url, &error);
            None
        }
    }
}

/// The `Policy` the topic `topic_arn` carries, as Amazon SNS reports it.
async fn topic_policy(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    topic_arn: &str,
) -> Option<String> {
    let answered = super::invocation::sns_client(callback, region)
        .get_topic_attributes()
        .topic_arn(topic_arn)
        .send()
        .await;
    match answered {
        Ok(answer) => answer
            .attributes()
            .and_then(|attributes| attributes.get(TOPIC_POLICY_ATTRIBUTE))
            .cloned(),
        Err(error) => {
            unread("topic", topic_arn, &error);
            None
        }
    }
}

/// The `Policy` the function `function_arn` carries, as AWS Lambda reports it.
async fn function_policy(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    function_arn: &str,
) -> Option<String> {
    let answered = super::invocation::lambda_client(callback, region)
        .get_policy()
        .function_name(function_arn)
        .send()
        .await;
    match answered {
        Ok(answer) => answer.policy().map(ToString::to_string),
        Err(error) => {
            unread("function", function_arn, &error);
            None
        }
    }
}

/// The `Policy` the event bus `bus_arn` carries, as Amazon EventBridge reports it.
async fn event_bus_policy(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    bus_arn: &str,
) -> Option<String> {
    let answered = ::service_common::eventbridge_client::eventbridge_client(callback, region)
        .describe_event_bus()
        .name(bus_arn)
        .send()
        .await;
    match answered {
        Ok(answer) => answer.policy().map(ToString::to_string),
        Err(error) => {
            unread("event bus", bus_arn, &error);
            None
        }
    }
}

/// Note that the destination's own document could not be read, so it decides nothing here
/// and the call itself answers for the destination.
///
/// The identifier is rendered in its escaped `Debug` form, so a target naming one that
/// carries a newline cannot forge a log line.
fn unread<E, R>(
    kind: &str,
    identifier: &str,
    error: &::aws_smithy_runtime_api::client::result::SdkError<E, R>,
) where
    E: ::std::error::Error + 'static,
    R: ::std::fmt::Debug,
{
    ::tracing::debug!(
        %kind,
        resource = ?identifier,
        error = %::aws_smithy_types::error::display::DisplayErrorContext(error),
        "a schedule's target could not be read for the resource-based policy in force on \
         it, so that policy decides nothing here and the invocation's own call answers \
         for it"
    );
}
