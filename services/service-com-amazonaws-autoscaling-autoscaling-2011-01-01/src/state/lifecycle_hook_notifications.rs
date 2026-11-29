// SPDX-License-Identifier: CC0-1.0

//! The notification target of a lifecycle hook: the messages this service delivers to it,
//! and the ONE delivery every one of them travels by.
//!
//! # The rule this module implements
//!
//! A lifecycle hook's `NotificationTargetARN` is "the Amazon Resource Name (ARN) of the
//! notification target that Amazon EC2 Auto Scaling uses to NOTIFY YOU when an instance is
//! in a wait state for the lifecycle hook. … This operation uses the JSON format when sending
//! notifications to an Amazon SQS queue"
//! (`smithy_query(query="doc",shape="PutLifecycleHookType",member="NotificationTargetARN")`),
//! and the hook's `NotificationMetadata` is "additional information that you want to include
//! any time Amazon EC2 Auto Scaling sends a message to the notification target" (same shape).
//!
//! So a hook with a target receives a message EVERY time one of its group's instances is put
//! into the wait state that hook holds — not only the one that proves the target when the
//! hook is put ([`super::lifecycle_hook_test_notification`]) — and that message carries the
//! hold itself: the `LifecycleActionToken` a client completes the action with, the group, the
//! hook, the instance, the transition, the hook's own metadata and the two ends of the move
//! the hold stands inside. Without it a client that bootstraps an instance during the wait
//! is never woken and has no token to call `CompleteLifecycleAction` with, which is the whole
//! purpose of the pair.
//!
//! The message reports the SAME hold the EventBridge event for that wait state reports
//! ([`super::lifecycle_actions`]), because both are rendered from the one queued hold: the
//! two reports of one wait cannot disagree, and neither can be produced twice.
//!
//! # Delivery
//!
//! Every message of a lifecycle hook travels the way every notification of this service
//! does: the AWS SDK over the emulator's own in-process callback
//! ([`super::sns_notifications`] for a topic, `service_common::sqs_client` for a queue, and
//! [`super::lifecycle_hook_invoked_target`] for a target that is notified by being INVOKED), so
//! nothing here opens a socket or leaves the host — the ARN a caller supplied is not an
//! address this code dials, it is a resource the request is routed to INSIDE this process, so
//! the target has to be one this emulator itself holds or that target's own service answers
//! that it does not exist. The address is read out of the ARN through the workspace's own
//! readings of it (`service_common::sqs_client::queue_url_of_arn`,
//! `service_common::arn::region_of`), which admit only a Region of the label grammar, an
//! account field that is an account id and a name that is one path segment — so a caller
//! cannot steer the authority a delivery is made to. A delivery the target's own service
//! refuses — most often a target that does not exist, or one no such service is mounted to
//! hold — is logged and changes nothing else: the hold stands, and the call that produced it
//! has already been answered.
//!
//! LOCK ORDER: nothing here takes a lock of this service's store, and every delivery is made
//! with none held — the queued holds are taken out of the store in one critical section and
//! delivered after it ends, so nothing awaits while this service's state is locked.

use super::lifecycle_actions::PendingLifecycleActionEvent;

/// The vendor field of an Amazon SQS ARN, and the action IAM publishes for the delivery of a
/// message to a queue of it.
///
/// Source: "Actions defined by Amazon SQS" (IAM Service Authorization Reference) — the
/// action a `SendMessage` to the queue is authorized by.
pub(crate) const SQS_PUBLISH: (&str, &str) = ("sqs", "sqs:SendMessage");

/// The same pair for an Amazon SNS topic: the vendor field of its ARN, and the action the
/// `Publish` to it is authorized by ("Actions defined by Amazon SNS").
pub(crate) const SNS_PUBLISH: (&str, &str) = ("sns", "sns:Publish");

/// Whether `target_arn` names a target this service delivers a message to at all — one it
/// publishes to under the hook's role, or one it notifies by invoking it
/// ([`super::lifecycle_hook_invoked_target`]).
///
/// A value of any other vendor, and one this emulator reads no ARN out of, names nothing to
/// deliver to, so no message is owed for it.
#[must_use]
pub fn notified_target(target_arn: &str) -> bool {
    publish_action(target_arn).is_some()
        || super::lifecycle_hook_invoked_target::notified_by_invocation(target_arn)
}

/// One message waiting for the notification target of a lifecycle hook: the target it goes
/// to and the document that target receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingTargetMessage {
    /// The `NotificationTargetARN` the hook stands with.
    pub target_arn: String,
    /// The notification, rendered as every notification of this service is.
    pub message: String,
}

/// The action the publish to `target_arn` is authorized by, or `None` for a value that names
/// no target this service publishes a notification to UNDER THE HOOK'S ROLE.
///
/// The vendor field of the ARN is what says which service holds the target, and the two the role
/// is "valid only if" the target is a resource of — an Amazon SNS topic and an Amazon SQS queue
/// (`PutLifecycleHookType$RoleARN`) — each publish one action for the delivery. A value of any
/// other vendor is not published to under a role at all: a function is notified by being INVOKED
/// ([`super::lifecycle_hook_invoked_target`]), and a value this emulator reads no ARN out of
/// names nothing to deliver to.
#[must_use]
pub fn publish_action(target_arn: &str) -> Option<&'static str> {
    match ::service_common::arn::vendor(target_arn)? {
        vendor if vendor == SQS_PUBLISH.0 => Some(SQS_PUBLISH.1),
        vendor if vendor == SNS_PUBLISH.0 => Some(SNS_PUBLISH.1),
        _ => None,
    }
}

/// The message the hook that took `hold` owes its notification target, or `None` when that
/// hook stands with no target this service publishes a notification to.
///
/// Read off the queued hold, so the message reports the action a callback can complete and
/// never a second, invented copy of it.
#[must_use]
pub fn owed_for_hold(hold: &PendingLifecycleActionEvent) -> Option<PendingTargetMessage> {
    let target_arn = hold.notification_target_arn.as_deref()?;
    if !notified_target(target_arn) {
        return None;
    }
    Some(PendingTargetMessage {
        target_arn: target_arn.to_string(),
        message: hold_document(hold),
    })
}

/// The document the notification target of a hook receives for ONE hold.
///
/// Every member is read off the queued hold. `NotificationMetadata` is written only for a
/// hook that carries one, because a hook with none adds nothing to the message — exactly as
/// the EventBridge event for the same hold carries it only then.
fn hold_document(hold: &PendingLifecycleActionEvent) -> String {
    let mut document = ::serde_json::Map::new();
    super::sns_notifications::insert_text(
        &mut document,
        "AccountId",
        ::engine::emulator_account_id(),
    );
    super::sns_notifications::insert_text(&mut document, "RequestId", &hold.request_id);
    super::sns_notifications::insert_text(
        &mut document,
        "AutoScalingGroupName",
        &hold.group_name,
    );
    super::sns_notifications::insert_text(
        &mut document,
        "Service",
        super::sns_notifications::NOTIFICATION_SERVICE,
    );
    super::sns_notifications::insert_text(
        &mut document,
        "Time",
        &super::millisecond_text(hold.due),
    );
    super::sns_notifications::insert_text(&mut document, "LifecycleHookName", &hold.hook_name);
    super::sns_notifications::insert_text(&mut document, "EC2InstanceId", &hold.instance_id);
    super::sns_notifications::insert_text(
        &mut document,
        "LifecycleTransition",
        hold.transition.name(),
    );
    super::sns_notifications::insert_text(&mut document, "LifecycleActionToken", &hold.token);
    if let Some(metadata) = hold.notification_metadata.as_deref() {
        super::sns_notifications::insert_text(&mut document, "NotificationMetadata", metadata);
    }
    super::sns_notifications::insert_text(
        &mut document,
        "Origin",
        hold.instance_move.origin.name(),
    );
    super::sns_notifications::insert_text(
        &mut document,
        "Destination",
        hold.instance_move.destination.name(),
    );
    ::serde_json::Value::Object(document).to_string()
}

/// Deliver every message in `messages` to the notification target it names.
///
/// THE ONE delivery to a lifecycle hook's target: the message a hold owes it and the test
/// message the target is proved by travel the same hop, so two messages of one hook cannot
/// reach two different addresses. Called with NO store lock held — see this module's own
/// documentation.
pub async fn deliver(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    messages: &[PendingTargetMessage],
) {
    for message in messages {
        // Re-read from the ARN rather than carried alongside it, so the target a delivery is
        // addressed to is always one that came out of the ARN.
        let Some(vendor) = ::service_common::arn::vendor(&message.target_arn) else {
            continue;
        };
        if vendor == SNS_PUBLISH.0 {
            // A topic is published to exactly as every other notification of this service is,
            // which is also where the Region the publish is addressed in is read.
            super::sns_notifications::publish(
                callback,
                &[super::sns_notifications::PendingNotification {
                    topic_arn: message.target_arn.clone(),
                    message: message.message.clone(),
                }],
            )
            .await;
            continue;
        }
        if vendor == super::lifecycle_hook_invoked_target::LAMBDA_INVOKE.0 {
            // A function is not published to: it is RUN with the message as its event, which is
            // how this service notifies a target it reaches as its own service-linked role.
            super::lifecycle_hook_invoked_target::invoke(
                callback,
                &message.target_arn,
                &message.message,
            )
            .await;
            continue;
        }
        if vendor != SQS_PUBLISH.0 {
            continue;
        }
        // The url the queue is addressed by, through the workspace's one reading of a queue
        // ARN into one (`service_common::sqs_client`): a value whose fields name no queue is
        // not delivered to, which is what keeps a caller-written ARN from reshaping the
        // address.
        let Some(queue_url) = ::service_common::sqs_client::queue_url_of_arn(&message.target_arn)
        else {
            continue;
        };
        let Some(region) = ::service_common::arn::region_of(&message.target_arn, SQS_PUBLISH.0)
        else {
            continue;
        };
        let sent = ::service_common::sqs_client::sqs_client_over_callback(callback, region)
            .send_message()
            .queue_url(&queue_url)
            .message_body(&message.message)
            .send()
            .await;
        if let Err(error) = sent {
            ::tracing::warn!(
                target = %message.target_arn,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "a message for a lifecycle hook's notification target could not be delivered \
                 to it"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A queue ARN of this emulator's own account, as Amazon SQS mints one.
    fn queue_arn(name: &str) -> String {
        format!(
            "arn:aws:sqs:us-west-2:{}:{name}",
            ::engine::emulator_account_id()
        )
    }

    /// RULE: the publish a notification target receives a message by is the action the
    /// target's OWN service publishes for a delivery to it, and only a target the hook's role
    /// publishes to under that role has one — a target this service INVOKES has none, and
    /// neither has a value naming no target at all.
    ///
    /// The rows span the vendors the member admits and the values that name no target at all.
    #[test]
    fn the_action_a_delivery_needs_is_the_one_the_targets_service_publishes() {
        let rows: &[(&str, String, Option<&str>)] = &[
            (
                "a queue of this account",
                queue_arn("hook-q"),
                Some("sqs:SendMessage"),
            ),
            (
                "a topic of this account",
                format!(
                    "arn:aws:sns:us-west-2:{}:hook-t",
                    ::engine::emulator_account_id()
                ),
                Some("sns:Publish"),
            ),
            (
                "a function, which is notified by being invoked rather than published to",
                "arn:aws:lambda:us-west-2:000000000000:function:hook".to_string(),
                None,
            ),
            ("no ARN at all", "not-an-arn".to_string(), None),
            (
                "the empty value a request clears a target with",
                String::new(),
                None,
            ),
        ];
        for (case, target, expected) in rows {
            let actual = publish_action(target);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?} for {target:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a message is owed to every target this service delivers one to — the two it
    /// publishes to under the hook's role and the one it notifies by invoking it — and to no
    /// value that names no target at all.
    #[test]
    fn a_message_is_owed_to_every_target_this_service_delivers_one_to() {
        let account = ::engine::emulator_account_id();
        let rows: &[(&str, String, bool)] = &[
            ("a queue of this account", queue_arn("hook-q"), true),
            (
                "a topic of this account",
                format!("arn:aws:sns:us-west-2:{account}:hook-t"),
                true,
            ),
            (
                "a function of this account",
                format!("arn:aws:lambda:us-west-2:{account}:function:hook"),
                true,
            ),
            (
                "a bucket, which this service notifies no target of",
                "arn:aws:s3:::hook-bucket".to_string(),
                false,
            ),
            ("no ARN at all", "not-an-arn".to_string(), false),
            (
                "the empty value a request clears a target with",
                String::new(),
                false,
            ),
        ];
        for (case, target, expected) in rows {
            let actual = notified_target(target);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected} for {target:?}, got {actual}"
            );
        }
    }
}
