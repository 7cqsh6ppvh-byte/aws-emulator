// SPDX-License-Identifier: CC0-1.0

//! Whether a FUOTA task's firmware update image can be READ at all under the role that task
//! carries, and the sentence a start is refused with when it cannot.
//!
//! # The rule
//!
//! A FUOTA task names the image to transfer as an `s3://` location
//! (`FirmwareUpdateImage`, "The S3 URI points to a firmware update image that is to be used
//! with a FUOTA task") and the role to fetch it as (`FirmwareUpdateRole`, "The firmware
//! update role that is to be used with a FUOTA task"). Starting the task is the service
//! taking that image: a start is accepted only where the object store HOLDS the object and
//! the permissions in force on that role allow Amazon S3's own read of it, and refused
//! otherwise — so a task whose image or whose role is misconfigured is refused at the start
//! rather than scheduled into a transfer that can never send a fragment.
//!
//! # What establishes what
//!
//! Both halves are asked of the components that HOLD the answer, over the emulator's
//! in-process callback (which opens no socket and reaches nothing outside this process):
//! the object through this workspace's one reading of an `s3://` location
//! ([`::service_common::s3_uri`]), and the role's permissions through its one reading of an
//! Amazon S3 call made under a caller-supplied role
//! ([`::service_common::s3_object_authorization`], which weighs the role's own policies
//! against the bucket's). Nothing here decides either question itself.
//!
//! Only what was ANSWERED refuses a start. An object store that is not there to ask, a role
//! this emulator's IAM holds nothing under and a bucket with no policy establish NOTHING, so
//! the start is accepted: such a role is routinely provisioned out of band, and refusing on
//! evidence this emulator does not have would deny a start AWS permits.

use super::*;

/// The service principal a bucket policy written to open a bucket to this service names the
/// reader by, beside the role's own ARN — the principal the transfer's read is really made
/// under.
const SERVICE_PRINCIPAL: &str = "iotwireless.amazonaws.com";

/// Amazon S3's own read of an object: the call a firmware transfer makes on the image, and
/// so the action the start's authorization is decided for.
const IMAGE_READ_ACTION: &str = "s3:GetObject";

/// The partition an Amazon S3 ARN of the image carries when the task's role ARN names none
/// this emulator can read.
const DEFAULT_PARTITION: &str = "aws";

/// The `ValidationException` body a start is refused with when the task's image cannot be
/// read under its role: the service's own sentence for that error class, whose variable
/// parts are the two halves of the task's own `FirmwareUpdateImage` location and its
/// `FirmwareUpdateRole` — the three facts an operator fixes the task with.
pub fn firmware_image_unreadable(bucket: &str, key: &str, role_arn: &str) -> ValidationException {
    ValidationException {
        message: Some(format!(
            "Unable to find S3 bucket and key, {bucket} and key {key} using IAM role \
             {role_arn}. Please verify the S3 bucket permissions and the trust relationships \
             configured for the role assigned to the FUOTA task."
        )),
    }
}

/// Why the image `image` cannot be read under the role `role_arn`, or `None` when nothing
/// established that it cannot.
///
/// Call it with NO store guard held — it awaits.
pub async fn firmware_image_read_refusal(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    image: &str,
    role_arn: &str,
) -> Option<ValidationException> {
    let (bucket, key) = image_parts(image);
    // The object itself: a location that names no object at all, and one the store ANSWERED
    // that it holds nothing at, are both an image no transfer could ever fetch.
    if ::service_common::s3_uri::object_is_absent(ctx.callback(), region, image).await {
        return Some(firmware_image_unreadable(&bucket, &key, role_arn));
    }
    // The permissions in force on the read: the role's own documents, which IAM decides, and
    // the bucket's own policy, weighed together as a call made within one account is.
    let document = ::service_common::s3_object_authorization::bucket_policy_document(
        ctx.callback(),
        region,
        &bucket,
    )
    .await;
    let withheld = ::service_common::s3_object_authorization::call_decision(
        ctx.callback(),
        region,
        role_arn,
        &[SERVICE_PRINCIPAL.to_string()],
        document.as_deref(),
        IMAGE_READ_ACTION,
        &object_arn(role_arn, &bucket, &key),
    )
    .await
    .is_some_and(|said| said != ::service_common::iam_authorization::Decision::Allowed);
    withheld.then(|| firmware_image_unreadable(&bucket, &key, role_arn))
}

/// The bucket and key the image location `image` spells, as the refusal names them.
///
/// Read by the workspace's one reading of an `s3://` location, which answers the bucket and
/// the path under it. A value that is no such location at all names no bucket, so it is
/// reported as it was given with nothing under it: there is no other reading of it, and the
/// refusal still names the value an operator has to fix.
fn image_parts(image: &str) -> (String, String) {
    ::service_common::s3_uri::bucket_and_prefix(image)
        .unwrap_or_else(|| (image.trim().to_string(), String::new()))
}

/// The ARN the image's object is named by in the statement the read is decided against, in
/// the partition the task's role ARN carries.
fn object_arn(role_arn: &str, bucket: &str, key: &str) -> String {
    let partition = ::service_common::arn::parse(role_arn)
        .map_or(DEFAULT_PARTITION, |parsed| parsed.partition);
    format!("arn:{partition}:s3:::{bucket}/{key}")
}
