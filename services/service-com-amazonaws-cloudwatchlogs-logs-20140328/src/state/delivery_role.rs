// SPDX-License-Identifier: CC0-1.0

//! Whether CloudWatch Logs can ASSUME the role a subscription delivery is configured under.
//!
//! A put that configures a delivery to a streaming destination names the role the service
//! delivers under — `PutSubscriptionFilter$roleArn` is "an IAM role that grants CloudWatch Logs
//! permissions to deliver ingested log events to the destination stream" and
//! `PutDestination$roleArn` the same for the destination's target — and CloudWatch Logs
//! VALIDATES that wiring while it configures it, by assuming the role and delivering a test
//! message to the stream ([`super::subscription_delivery::health_check`] is this emulator's
//! test delivery). A role that cannot be assumed FOR THE RESOURCE being configured carries no
//! test message to the stream, so the put is refused rather than leaving a configuration that
//! can never deliver anything.
//!
//! An assume the service cannot make is any of these, each an answer IAM gave about the role:
//!
//! * IAM holds no role under the name the ARN carries — there is no role to take on and no
//!   trust document to read;
//! * the trust document the role carries admits NEITHER spelling of this service's own
//!   principal ([`service_principals`]);
//! * that document's grant is NARROWED — by the confused-deputy keys this service publishes when
//!   it assumes a delivery role ([`assume_context`]) — to resources other than the one the
//!   configuration is for, so the role is one this service cannot assume for THAT log group or
//!   destination.
//!
//! The question itself is IAM's, asked of IAM the one way the tree asks it
//! ([`service_common::iam_role`]), so a refusal is grounded in what IAM answered: an emulator
//! with no IAM to ask, and an answer this emulator could not read, refuse nothing.

/// The principal CloudWatch Logs assumes a delivery role as, in BOTH spellings a trust policy
/// may name this service under ([`super::SERVICE_PRINCIPAL`]): the global one, and the Regional
/// one a policy written for one Region's resources names. A document naming either names this
/// service, so both are offered to the trust reading — the same pair the other gates that read
/// another service's policy for this one offer ([`super::kms_key_grant`],
/// [`super::lambda_destination`]).
fn service_principals(region: &str) -> [String; 2] {
    [
        super::subscription_delivery::SERVICE_PRINCIPAL.to_string(),
        super::regional_service_principal(region),
    ]
}

/// The condition keys this service publishes when it assumes a delivery role to act for one
/// resource of its own: the account the configuration is made in, and that resource's ARN in the
/// ONE spelling this reading is being taken under. Both keys are spelled where this crate spells
/// them ([`super::SOURCE_ACCOUNT_CONDITION_KEY`], [`super::SOURCE_ARN_CONDITION_KEY`]).
fn assume_context(source_arn: &str) -> [(String, String); 2] {
    [
        (
            super::SOURCE_ACCOUNT_CONDITION_KEY.to_string(),
            ::engine::emulator_account_id().to_string(),
        ),
        (
            super::SOURCE_ARN_CONDITION_KEY.to_string(),
            source_arn.to_string(),
        ),
    ]
}

/// Whether IAM ANSWERED that CloudWatch Logs cannot assume `role_arn` to act for the resource
/// `source_arns` names — the log group a subscription filter delivers from, or the logical
/// destination a `PutDestination` configures.
///
/// The three answers that ground the refusal are the module docs'. `source_arns` holds EVERY
/// spelling a trust document may name that one resource by, which the CALLER states because it
/// is a property of the resource rather than of this reading: a log group is named by two ARN
/// forms, the one ending in the `:*` that covers its streams and the one without
/// ([`crate::state::log_group_source_arn_forms`]), while a logical destination is named by its
/// ARN alone. Both forms of a log group name the same group, so a document scoping its grant to
/// it may use either: the assume is withheld only when NO spelling of this service's principal
/// is granted it under ANY spelling of the resource, which is how the sibling gates that publish
/// a resource ARN as a condition value decide one ([`super::export_destination`],
/// [`super::lambda_destination`]).
pub async fn unassumable(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    role_arn: &str,
    source_arns: &[String],
) -> bool {
    // IAM reporting that this account holds no role under that name: a role that does not
    // exist cannot be assumed, so no test message can be delivered under it. Asked first
    // because the readings below establish nothing about such a role — they judge a STORED
    // trust document, and there is none.
    if ::service_common::iam_role::role_is_absent(ctx, region, role_arn).await {
        return true;
    }
    for principal in service_principals(region) {
        for source_arn in source_arns {
            let context = assume_context(source_arn);
            if !::service_common::iam_role::held_role_assume_is_unauthorized(
                ctx, region, role_arn, &principal, &context,
            )
            .await
            {
                return false;
            }
        }
    }
    true
}

/// The refusal for a configuration whose delivery role CloudWatch Logs cannot assume, or `None`
/// when the role grounds no refusal — the assume is one IAM reports this service can make, it
/// could not be asked, or the destination is not one written to under a role at all.
///
/// The sentence is the service's own for that error class: the test message could not be
/// delivered to the named kind of stream, and the stream's state is what to check. Its variable
/// part is the KIND of stream the configuration names, read with the one reader of that question
/// ([`destination_label`]); nothing of the request's own values is interpolated.
///
/// That wording holds HERE because no test record was ever attempted: an assume this service
/// cannot make leaves the destination's own service with nothing to answer about the write, so
/// there is no authorization answer to state. A write that WAS judged and refused carries that
/// answer instead ([`super::subscription_delivery::undeliverable_under_role_message`]).
pub async fn unassumable_role_message(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    role_arn: &str,
    destination_arn: &str,
    source_arns: &[String],
) -> Option<String> {
    let label = destination_label(destination_arn)?;
    unassumable(ctx, region, role_arn, source_arns)
        .await
        .then(|| super::subscription_delivery::not_active_sentence(label))
}

/// The product name of the stream `destination_arn` names, or `None` for a destination
/// CloudWatch Logs does not assume a caller-named role to write to.
///
/// Both halves are the readers this service already has: which destinations are written to UNDER
/// a caller-named role at all ([`super::subscription_role_required_vendor`] — the two streaming
/// vendors, since a Lambda function is invoked directly and a logical destination carries the
/// role it was created with), and what the kind of destination an ARN names is called
/// ([`super::subscription_delivery::destination_type`]).
pub fn destination_label(destination_arn: &str) -> Option<&'static str> {
    super::subscription_role_required_vendor(destination_arn)?;
    super::subscription_delivery::destination_type(destination_arn)
}
