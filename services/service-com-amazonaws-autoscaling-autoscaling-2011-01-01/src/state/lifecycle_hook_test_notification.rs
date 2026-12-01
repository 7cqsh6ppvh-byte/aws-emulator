// SPDX-License-Identifier: CC0-1.0

//! The TEST message a lifecycle hook's notification target is PROVED by, and the refusal of
//! a hook whose role cannot publish to that target.
//!
//! # The rule this module implements
//!
//! A lifecycle hook's notification target is not a value the service merely stores. "When
//! you specify a notification target, Amazon EC2 Auto Scaling sends it a test message. Test
//! messages contain the following additional key-value pair: "Event":
//! "autoscaling:TEST_NOTIFICATION""
//! (`smithy_query(query="doc",shape="PutLifecycleHookType",member="NotificationTargetARN")`),
//! and the role beside it is "the ARN of the IAM role that allows the Auto Scaling group to
//! publish to the specified notification target", "valid only if the notification target is an
//! Amazon SNS topic or an Amazon SQS queue" (same shape, `RoleARN`). So a call that names either
//! half of that pair PUBLISHES the message to the target the hook would stand with, under the
//! role it would stand with, and the publish is part of the call rather than something the next
//! capacity change gets to:
//!
//! * a role the account's own IAM answers may NOT perform the publish on that target makes
//!   the call fail — synchronously, with `ValidationError` and
//!   [`unable_to_publish_message`] — and nothing is written: the hook is not created, and an
//!   existing one keeps every member it carried;
//! * the publish is then MADE, before anything is written, and the target's own service is
//!   what answers it: a target that cannot RECEIVE the message this service sends — a queue
//!   whose ordering requires a message group this service names none of, a target that service
//!   holds no record of — fails the call the same way and stores no hook
//!   ([`undeliverable_target_error`]). A permission the role holds is not delivery: only the
//!   publish landing is;
//! * a role that may publish AND a target that took the message make the call succeed, the
//!   target having received one `autoscaling:TEST_NOTIFICATION` for the group, which is the
//!   only thing that proves the pair is usable before an instance is ever held by the hook.
//!
//! This module is about the targets that pair carries a role FOR. A target this service notifies
//! by INVOKING it carries no role, so what admits its test message is the target's own resource
//! policy ([`super::lifecycle_hook_invoked_target`]) — the same rule, asked of the configuration
//! that governs that kind of target.
//!
//! The rule is the one the model states for the door that PUTS a hook: it is
//! `PutLifecycleHookType$NotificationTargetARN` that carries the sentence about the test
//! message, while the `LifecycleHookSpecification$NotificationTargetARN` a group's create
//! carries states only what the target is for — so the create stores its specifications
//! without proving them, and this module is asked by `PutLifecycleHook`.
//!
//! # Only what IAM ANSWERED is withheld
//!
//! The decision is the one question a service asks before it ACTS UNDER a caller-supplied
//! role, put to IAM itself through the tree's single route to it
//! ([`::service_common::iam_role::role_withholds_action`]): the documents in force — the
//! inline ones, the attached ones and the ceiling a permissions boundary sets — are collected
//! and decided by the service that HOLDS them, so this crate grows no second evaluation of an
//! IAM document.
//!
//! It withholds NOTHING for anything that is not an answer about that role's permissions — an
//! emulator with no IAM mounted, a value naming no role of this account, a role this
//! account's IAM holds no record of (these roles are routinely provisioned out of band), or
//! an answer this emulator could not read — exactly as every other reader of a
//! caller-supplied role in this tree reads those cases, because a refusal has to be grounded
//! in what IAM said.
//!
//! # Delivery
//!
//! The test message travels the way every message of a lifecycle hook does, by the one
//! delivery to a hook's notification target ([`super::lifecycle_hook_notifications`]), so the
//! message that proves the target and the ones its holds owe it reach the same address — and
//! what that address refuses is refused for both. The difference is only WHEN: this one is
//! made while the call is being handled, so its answer decides the call, while a message a
//! hold owes its target is delivered after the hold is a fact and a failure there is logged
//! rather than unwriting a stored hook. A delivery nothing answered at all
//! ([`super::lifecycle_hook_notifications::Delivery::Unanswered`]) withholds nothing, exactly
//! as an unanswered IAM question does.
//!
//! LOCK ORDER: nothing here takes a lock of this service's store, and the hop that decides
//! the publish is made with none held — callers decide between their own critical sections,
//! so no two stores are ever held at once and nothing awaits while either is held.

use std::time::SystemTime;

use super::lifecycle_hook_notifications::{publish_action, PendingTargetMessage};
use super::StoredGroup;

/// Whether IAM ANSWERS that the role `role_arn` names may not publish to `target_arn`.
///
/// `region` is the Region the request was signed for, which is the Region the question is put
/// in. `false` — withhold nothing — for everything that is not such an answer: see this
/// module's own documentation.
pub async fn unpublishable_target(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    target_arn: &str,
    role_arn: &str,
) -> bool {
    // A value naming no target this service publishes to has no publish to authorize, so
    // there is nothing to ask about.
    let Some(action) = publish_action(target_arn) else {
        return false;
    };
    ::service_common::iam_role::role_withholds_action(ctx, region, role_arn, action, target_arn)
        .await
}

/// The refusal a request naming a target the role may not publish to is answered with, or
/// `None` when the publish is one the role may perform — and for everything that is not an
/// answer about that role.
///
/// `ValidationError` is the code Amazon EC2 Auto Scaling answers a request it cannot satisfy
/// with; the operation's own modelled errors are about a quota and about contention, neither
/// of which this is.
pub async fn unpublishable_target_error<E>(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    target_arn: &str,
    role_arn: &str,
) -> Option<crate::scaffolded::Scaffolded<E>> {
    unpublishable_target(ctx, region, target_arn, role_arn)
        .await
        .then(|| {
            crate::scaffolded::Scaffolded::validation_error(unable_to_publish_message(
                target_arn, role_arn,
            ))
        })
}

/// What the caller is told when the test message could not be published: the two ARNs the
/// publish was attempted with, both taken from the request, and the rest fixed text telling
/// the caller which configuration to correct and that the hook was not put.
#[must_use]
pub fn unable_to_publish_message(target_arn: &str, role_arn: &str) -> String {
    format!(
        "Unable to publish test message to notification target {target_arn} using IAM role \
         {role_arn}. Please check your target and role configuration and try to put lifecycle \
         hook again."
    )
}

/// The refusal a request whose target did not RECEIVE the test message is answered with, or
/// `None` when the target's own service took it — and for every delivery that answered nothing
/// at all.
///
/// MAKES the publish: the message is handed to the target's own service over the one delivery
/// to a hook's notification target, and what that service answered is what decides
/// ([`super::lifecycle_hook_notifications::deliver_one`]). `role_arn` is the role the publish
/// stands under, which the sentence names beside the target; it is not re-asked about here,
/// the question about the role having been put to IAM above.
///
/// Called with NO store lock held, so nothing awaits while this service's state is locked.
pub async fn undeliverable_target_error<E>(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    message: &PendingTargetMessage,
    role_arn: &str,
) -> Option<crate::scaffolded::Scaffolded<E>> {
    let delivery = super::lifecycle_hook_notifications::deliver_one(callback, message).await;
    (delivery == super::lifecycle_hook_notifications::Delivery::Refused).then(|| {
        crate::scaffolded::Scaffolded::validation_error(unable_to_publish_message(
            &message.target_arn,
            role_arn,
        ))
    })
}

/// The test message `target_arn` is owed for `group`, or `None` when the value names no
/// target this service delivers a message to at all.
///
/// `request_id` is the id of the call that named the target: the notification reports which
/// request produced it, exactly as the confirmation of a notification configuration does.
#[must_use]
pub fn owed_test_message(
    group: &StoredGroup,
    target_arn: &str,
    request_id: &str,
    at: SystemTime,
) -> Option<PendingTargetMessage> {
    if !super::lifecycle_hook_notifications::notified_target(target_arn) {
        return None;
    }
    Some(PendingTargetMessage {
        target_arn: target_arn.to_string(),
        message: super::sns_notifications::test_notification_document(group, request_id, at),
    })
}

