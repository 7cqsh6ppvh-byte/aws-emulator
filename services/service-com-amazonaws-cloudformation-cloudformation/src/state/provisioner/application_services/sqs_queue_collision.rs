// SPDX-License-Identifier: CC0-1.0

//! The `AWS::SQS::Queue` provider's own question about a queue that is ALREADY THERE, and the
//! sentence it reports one with.
//!
//! One file of [`super::super`]'s per-type arms, beside that type's create in [`super`], and a
//! concern of its own because it is asked BEFORE the create rather than being something the
//! create's answer says: a resource provider answers a create of a resource that already exists
//! as a failure of its own ([`QUEUE_ALREADY_EXISTS`], reported under the
//! [`crate::state::provisioning::HANDLER_ERROR_ALREADY_EXISTS`] class), rather than passing on
//! whatever the owning service makes of the second create — which for Amazon SQS depends on the
//! attributes the request states (`CreateQueue` "returns [`QueueNameExists`] only if the request
//! includes attributes whose values differ from those of the existing queue"), so the owning
//! service's own answer alone would report a collision for one declaration and a completed
//! resource for another naming the very same queue.
//!
//! CloudFormation's pre-deployment existence stage does not reach this type at all
//! ([`crate::state::early_validation`]): a queue is known by the url Amazon SQS REPORTS, which
//! is no value a template fixes, so the collision is this provider's to find and the failed
//! resource's own event is where it is reported.

use super::*;

/// How this provider words a create it will not make because Amazon SQS already holds a queue
/// under the name the declaration asked for.
///
/// Fixed text carrying no part of the request: the provider found the collision itself, so there
/// is no call of its own to number and no message of the owning service's to pass on — the same
/// position the object store's provider reports a bucket name in use from
/// ([`crate::state::provisioning::s3_bucket`]). What names the resource is the event the
/// sentence is quoted in, which carries the logical id and the type.
pub(super) const QUEUE_ALREADY_EXISTS: &str =
    "Queue creation failed because the queue already exists";

/// Refuse the create of a queue called `queue_name` where Amazon SQS already holds one, and
/// answer `Ok(())` where the create is this provider's to make.
///
/// The question is Amazon SQS's own `GetQueueUrl`, which is how a client asks whether a queue of
/// a name is there ("Returns the URL of an existing Amazon SQS queue"): a url answered is a queue
/// already there, and the modelled `QueueDoesNotExist` is the answer that there is none.
///
/// Any OTHER refusal of that read establishes nothing about whether a queue is there — it is
/// Amazon SQS refusing the read itself — so the create is made and that service's own answer to
/// the CREATE is what the resource reports, rather than a diagnostic about a read the declaration
/// never asked for.
pub(super) async fn refuse_a_queue_that_is_already_there(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    queue_name: &str,
) -> Result<(), Refusal> {
    let read = call_json_rpc(
        ctx,
        SQS_SIGNING_NAME,
        region,
        AWS_JSON_1_0,
        &format!("{SQS_TARGET_PREFIX}.GetQueueUrl"),
        &serde_json::json!({ "QueueName": queue_name }),
    )
    .await;
    match read {
        // A url: Amazon SQS holds a queue of this name, so the create is one this provider
        // answers as a resource that already exists.
        Ok(_) => Err(Refusal {
            code: crate::state::provisioning::HANDLER_ERROR_ALREADY_EXISTS.to_string(),
            message: QUEUE_ALREADY_EXISTS.to_string(),
        }),
        // `QueueDoesNotExist` — and every other answer, which says nothing either way — leaves
        // the create to be made.
        Err(_) => Ok(()),
    }
}
