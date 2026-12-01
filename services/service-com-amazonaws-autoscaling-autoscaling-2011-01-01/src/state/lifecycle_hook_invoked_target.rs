// SPDX-License-Identifier: CC0-1.0

//! The notification target this service notifies by INVOKING it — a Lambda function — and what
//! admits that invocation.
//!
//! # The rule this module implements
//!
//! A lifecycle hook's notification target is reached one of two ways, and which way it is
//! decides what the call that puts the hook has to be able to do. A target this service
//! PUBLISHES to is published to under the hook's own role: "the ARN of the IAM role that allows
//! the Auto Scaling group to publish to the specified notification target. Valid ONLY if the
//! notification target is an Amazon SNS topic or an Amazon SQS queue"
//! (`smithy_query(query="doc",shape="PutLifecycleHookType",member="RoleARN")`) — so the role
//! belongs to those two targets and to no other, and the pair is what
//! [`super::lifecycle_hook_test_notification`] proves. A target this service INVOKES — a Lambda
//! function — carries no such role at all: the invocation is made as the service-linked role the
//! group itself is bound to ("the Amazon Resource Name (ARN) of the service-linked role that the
//! Auto Scaling group uses to call other Amazon Web Services service on your behalf",
//! `CreateAutoScalingGroupType$ServiceLinkedRoleARN`, see [`super::service_linked_role`]), so
//! what admits it is the FUNCTION's own resource-based policy — the document
//! `lambda:AddPermission` writes and `lambda:GetPolicy` reports.
//!
//! The test message the target is proved by is part of the call either way — "when you specify a
//! notification target, Amazon EC2 Auto Scaling sends it a test message"
//! (`PutLifecycleHookType$NotificationTargetARN`) — so a function whose policy admits nothing
//! makes the call fail with `ValidationError` and [`unable_to_publish_message`], and stores no
//! hook; a function whose policy admits it makes the call succeed AND the function RUN once with
//! the `autoscaling:TEST_NOTIFICATION` document for the group.
//!
//! # Only what the function's own service ANSWERED is withheld
//!
//! The decision is the ordinary IAM question — may this principal perform this action on this
//! resource? — put to the tree's single evaluation of policy documents
//! ([`::service_common::iam_authorization`]) over the document the function's OWN service
//! reports, so this crate grows no second reading of a resource policy.
//!
//! It withholds nothing for anything that is not an answer about that function's policy: an
//! emulator with no AWS Lambda mounted, or a function whose service answered the read with
//! anything but the absence of a document, leave the grant unjudged — the invocation below is
//! then what decides, and a delivery it refuses is logged rather than unwriting a stored hook. A
//! function its service reports NO policy for is an answer rather than a silence: it admits
//! nothing, so the call is refused.
//!
//! LOCK ORDER: nothing here takes a lock of this service's store, and every hop is made with
//! none held — callers decide between their own critical sections, so nothing awaits while this
//! service's state is locked.

/// The vendor field of a Lambda function's ARN — which is what says a `NotificationTargetARN`
/// names a function at all — and the action IAM publishes for an invocation of it.
///
/// Source: "Actions defined by AWS Lambda" (IAM Service Authorization Reference) — `Invoke`
/// "requires permission for the `lambda:InvokeFunction` action".
pub(crate) const LAMBDA_INVOKE: (&str, &str) = ("lambda", "lambda:InvokeFunction");

/// The error code AWS Lambda's `GetPolicy` answers when there is no document to report, which
/// is also the answer a name no function resolves to earns: either way there is no policy
/// admitting this service anything.
const POLICY_ABSENT_CODE: &str = "ResourceNotFoundException";

/// The condition key naming the resource a cross-service invocation came FROM — the Auto Scaling
/// group whose hook names the function — which is what a grant may scope its statement by.
const SOURCE_ARN_CONDITION_KEY: &str = "aws:SourceArn";

/// The condition key naming the ACCOUNT that group belongs to.
const SOURCE_ACCOUNT_CONDITION_KEY: &str = "aws:SourceAccount";

/// The action the invocation of `target_arn` is authorized by, or `None` for a value that names
/// no target this service notifies by invoking it.
///
/// The vendor field of the ARN is what says which service holds the target, exactly as it is for
/// a target that is PUBLISHED to ([`super::lifecycle_hook_notifications::publish_action`]).
#[must_use]
pub fn invoke_action(target_arn: &str) -> Option<&'static str> {
    (::service_common::arn::vendor(target_arn)? == LAMBDA_INVOKE.0).then_some(LAMBDA_INVOKE.1)
}

/// Whether `target_arn` names the ONE kind of target this service notifies by INVOKING it rather
/// than by publishing to it under the hook's role.
///
/// THE ONE reading of that for every caller: the pairing rule that dispenses with the role for
/// such a target ([`super::lifecycle_hooks`]), the call that proves it, and the delivery that
/// carries its message, so the rule that waives the role and the hop that needs none cannot
/// disagree about which targets they are about. Every other standing target keeps the role.
#[must_use]
pub fn notified_by_invocation(target_arn: &str) -> bool {
    invoke_action(target_arn).is_some()
}

/// The refusal a request whose invoked target admits the invocation of nobody is answered with,
/// or `None` when the invocation is one the group's service-linked role may make — and for
/// everything that is not an answer about that function's policy.
///
/// `service_linked_role_arn` is the role the group calls other services under, and `group_arn`
/// the group the hook belongs to, which is the source such a grant may be scoped by.
///
/// `ValidationError` is the code Amazon EC2 Auto Scaling answers a request it cannot satisfy
/// with; the operation's own modelled errors are about a quota and about contention, neither of
/// which this is.
pub async fn uninvocable_target_error<E>(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    target_arn: &str,
    service_linked_role_arn: &str,
    group_arn: &str,
) -> Option<crate::scaffolded::Scaffolded<E>> {
    uninvocable_target(callback, target_arn, service_linked_role_arn, group_arn)
        .await
        .then(|| {
            crate::scaffolded::Scaffolded::validation_error(unable_to_publish_message(target_arn))
        })
}

/// Whether the function `target_arn` names answers that NOTHING in its resource-based policy
/// admits the invocation this service would make.
///
/// `false` — withhold nothing — for every value that names no function to invoke, and for every
/// read that was not an answer about such a policy: see this module's own documentation.
pub async fn uninvocable_target(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    target_arn: &str,
    service_linked_role_arn: &str,
    group_arn: &str,
) -> bool {
    if invoke_action(target_arn).is_none() {
        return false;
    }
    // The Region ends up in the authority of the endpoint this hop is addressed on, so it is
    // read under the Region grammar of the ARN's own field ([`::service_common::arn::region_of`])
    // rather than as arbitrary text: a field carrying anything else addresses no endpoint, so
    // there is nothing to ask.
    let Some(region) = ::service_common::arn::region_of(target_arn, LAMBDA_INVOKE.0) else {
        return false;
    };
    let Some(document) = function_policy(callback, region, target_arn).await else {
        return false;
    };
    let principals = [
        service_linked_role_arn.to_string(),
        super::service_linked_role::SERVICE_PRINCIPAL.to_string(),
    ];
    let context = [
        (SOURCE_ARN_CONDITION_KEY.to_string(), group_arn.to_string()),
        (
            SOURCE_ACCOUNT_CONDITION_KEY.to_string(),
            ::engine::emulator_account_id().to_string(),
        ),
    ];
    let request = ::service_common::iam_authorization::Request::new(
        LAMBDA_INVOKE.1,
        target_arn,
        &principals,
    )
    .with_context(&context)
    .with_published_keys(&[SOURCE_ARN_CONDITION_KEY, SOURCE_ACCOUNT_CONDITION_KEY]);
    ::service_common::iam_authorization::resource_decision(&document, &request)
        != ::service_common::iam_authorization::Decision::Allowed
}

/// The resource-based policy the function `target_arn` names answers with: the document it
/// carries, the empty document for a function its service reports none for, and `None` for a
/// function its service did not answer about at all — the last being the one case that decides
/// nothing here.
async fn function_policy(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    target_arn: &str,
) -> Option<String> {
    let answered = client(callback, region)
        .get_policy()
        .function_name(target_arn)
        .send()
        .await;
    let error = match answered {
        Ok(reported) => return Some(reported.policy.unwrap_or_default()),
        Err(error) => error,
    };
    if ::aws_smithy_types::error::metadata::ProvideErrorMetadata::code(&error)
        == Some(POLICY_ABSENT_CODE)
    {
        // A function whose service reports no document for it carries none, which admits
        // nothing.
        return Some(String::new());
    }
    ::tracing::warn!(
        target = %target_arn,
        error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
        "this notification target was not judged: nothing answered for its resource-based policy"
    );
    None
}

/// Invoke the function `target_arn` names with `message` as its event, answering what came of
/// the invocation.
///
/// ASYNCHRONOUS ("Event – Invoke the function asynchronously", `Invoke$InvocationType`): a
/// notification of this service is not part of any operation's answer, so nothing waits for what
/// the function returns, exactly as nothing waits for a publish to a topic or a queue. A
/// delivery the function's own service refuses — most often a function that does not exist, or
/// one no such service is mounted to hold — is logged and changes nothing else: the hook stands,
/// and the call that produced the message has already been answered. What admits the invocation
/// is decided before the hook is written ([`uninvocable_target`]) rather than by the answer
/// here, because an asynchronous invocation is QUEUED by that service rather than performed by
/// it: its answer is not the delivery.
pub async fn invoke(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    target_arn: &str,
    message: &str,
) -> super::lifecycle_hook_notifications::Delivery {
    let Some(region) = ::service_common::arn::region_of(target_arn, LAMBDA_INVOKE.0) else {
        return super::lifecycle_hook_notifications::Delivery::Unanswered;
    };
    let invoked = client(callback, region)
        .invoke()
        .function_name(target_arn)
        .invocation_type(::aws_sdk_lambda::types::InvocationType::Event)
        .payload(::aws_smithy_types::Blob::new(message.as_bytes().to_vec()))
        .send()
        .await;
    match invoked {
        Ok(_) => super::lifecycle_hook_notifications::Delivery::Delivered,
        Err(error) => {
            ::tracing::warn!(
                target = %target_arn,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "a message for a lifecycle hook's notification target could not be delivered by \
                 invoking it"
            );
            super::lifecycle_hook_notifications::answered_delivery(&error)
        }
    }
}

/// What the caller is told when the test message could not be published to an invoked target:
/// ONE variable part — the target the request named — and the rest fixed text telling the caller
/// which configuration to correct and that the hook was not put.
///
/// The role has no place in the sentence, because a target this service invokes carries none:
/// the configuration that admits the invocation is the target's own.
#[must_use]
pub fn unable_to_publish_message(target_arn: &str) -> String {
    format!(
        "Unable to publish test message to notification target {target_arn}. Please check your \
         target configuration and try to put lifecycle hook again."
    )
}

/// The AWS Lambda client one hop is made with: the IN-PROCESS callback into this same emulator.
///
/// Configured exactly as the Amazon SNS client a notification is published through
/// ([`super::sns_notifications`]) and for the same reasons: the callback is the framework's seam
/// for calling another emulated service, the `endpoint_url` is an ADDRESS the in-process router
/// reads rather than a host any resolver looks up, and `region` is the label read out of the
/// target's own ARN, so a caller cannot steer that authority. There is nothing to retry, time
/// out, cache an identity for or watch for a stalled stream over that transport — each would
/// need a sleep implementation this client is not given — and the credentials the callback hands
/// over are the emulator's own, which only sign this operation's in-process calls and are never
/// put in a response or a log.
fn client(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
) -> ::aws_sdk_lambda::Client {
    let config = ::aws_sdk_lambda::Config::builder()
        .behavior_version(::aws_sdk_lambda::config::BehaviorVersion::latest())
        .http_client(callback.http_client())
        .credentials_provider(callback.aws_credentials_provider())
        .region(::aws_sdk_lambda::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://lambda.{region}.amazonaws.com"))
        .retry_config(::aws_sdk_lambda::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_lambda::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_lambda::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_lambda::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_lambda::Client::from_conf(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the invocation a notification target is notified BY is the action the target's own
    /// service publishes for it, and only a value naming a function of that service has one.
    ///
    /// The rows span the vendors a notification target may name, the qualified forms of a
    /// function ARN, and the values that name no resource at all.
    #[test]
    fn only_a_function_is_notified_by_being_invoked() {
        let account = ::engine::emulator_account_id();
        let rows: Vec<(&str, String, Option<&str>)> = vec![
            (
                "a function of this account",
                format!("arn:aws:lambda:us-west-2:{account}:function:hook-fn"),
                Some("lambda:InvokeFunction"),
            ),
            (
                "a function qualified by a version",
                format!("arn:aws:lambda:eu-west-1:{account}:function:hook-fn:7"),
                Some("lambda:InvokeFunction"),
            ),
            (
                "a function qualified by an alias",
                format!("arn:aws:lambda:eu-west-1:{account}:function:hook-fn:live"),
                Some("lambda:InvokeFunction"),
            ),
            (
                "a function of another partition",
                format!("arn:aws-us-gov:lambda:us-gov-west-1:{account}:function:hook-fn"),
                Some("lambda:InvokeFunction"),
            ),
            (
                "a queue, which is published to under the hook's role instead",
                format!("arn:aws:sqs:us-west-2:{account}:hook-q"),
                None,
            ),
            (
                "a topic, published to the same way",
                format!("arn:aws:sns:us-west-2:{account}:hook-t"),
                None,
            ),
            ("no ARN at all", "hook-fn".to_string(), None),
            (
                "the empty value a request clears a target with",
                String::new(),
                None,
            ),
        ];
        for (case, target, expected) in rows {
            let actual = invoke_action(&target);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?} for {target:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the sentence a request whose invoked target admits nothing is refused with carries
    /// the target the request named as its only variable part.
    #[test]
    fn the_refusal_names_the_target_and_nothing_else() {
        let rows = [
            format!(
                "arn:aws:lambda:us-west-2:{}:function:hook-fn",
                ::engine::emulator_account_id()
            ),
            "arn:aws:lambda:eu-west-1:000000000000:function:other:3".to_string(),
        ];
        for target in rows {
            let message = unable_to_publish_message(&target);
            assert_eq!(
                message,
                format!(
                    "Unable to publish test message to notification target {target}. Please \
                     check your target configuration and try to put lifecycle hook again."
                ),
                "target {target:?}: unexpected refusal sentence, got {message:?}"
            );
        }
    }
}
