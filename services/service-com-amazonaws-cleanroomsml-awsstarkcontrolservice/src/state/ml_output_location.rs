// SPDX-License-Identifier: CC0-1.0

//! Whether the service access role an ML output configuration carries may WRITE the Amazon S3
//! location that configuration points at.
//!
//! ## The rule this module implements
//!
//! An `MLOutputConfiguration` names the place ML output is stored and the role it is stored
//! UNDER: `MLOutputConfiguration$roleArn` is "the Amazon Resource Name (ARN) of the service
//! access role that is used to store the model artifacts", and
//! `CreateConfiguredAudienceModelRequest$outputConfig` states the requirement on such a role in
//! full — "the IAM Role must have s3:PutObject permission on the destination Amazon S3
//! location". So a configuration is accepted only where the permissions in force on that role
//! admit Amazon S3's own write of the objects under the destination it names, and one they do
//! not is refused with the modelled `AccessDeniedException` (HTTP 403), the error that reports
//! insufficient access, BEFORE anything is persisted — a location that can never receive output
//! is rejected at the call that assigns it rather than at the first job that tries to write.
//!
//! ## What establishes what
//!
//! TWO documents are in force on such a write — the role's own identity-based policies and the
//! destination bucket's own policy — and within one account IAM weighs them together, so both
//! are asked through the workspace's ONE reading of an Amazon S3 call made under a
//! caller-supplied role ([`::service_common::s3_object_authorization`]). Nothing here decides
//! either question itself: the role's documents are decided by the service that HOLDS them and
//! the bucket's by that crate's one evaluation of a policy document.
//!
//! Only what was ANSWERED refuses an assignment. A configuration naming no destination at all,
//! a destination that is no Amazon S3 location, a role this emulator's IAM holds nothing under,
//! a bucket with no policy and an emulator carrying no IAM to ask establish NOTHING, so the
//! assignment stands: such a service access role is routinely provisioned out of band, and
//! refusing on evidence this emulator does not have would deny a call AWS permits.
//!
//! Nothing here holds a store guard: every question is awaited.

use crate::ops::types::MLOutputConfiguration;

/// Amazon S3's own write of one object: the call storing ML output makes, and so the action a
/// configuration's authorization is decided for — the permission
/// `CreateConfiguredAudienceModelRequest$outputConfig` names ("the IAM Role must have
/// s3:PutObject permission on the destination Amazon S3 location").
pub const OUTPUT_WRITE_ACTION: &str = "s3:PutObject";

/// The partition an Amazon S3 ARN of the destination carries when the configuration's role ARN
/// names none this emulator can read.
const DEFAULT_PARTITION: &str = "aws";

/// The sentence Clean Rooms ML words for a role that may not write the output location a
/// configuration names: fixed text with the role ARN and the Amazon S3 URI the request carried,
/// each exactly as it spelled them.
#[must_use]
pub fn output_write_denied_message(role_arn: &str, s3_uri: &str) -> String {
    format!("Role {role_arn} does not have write access to S3 URI {s3_uri}.")
}

/// Why the output configuration `output` cannot be written under the role it carries, or `None`
/// when nothing established that it cannot (see the module docs).
///
/// Call it with NO store guard held — it awaits.
pub async fn withheld_output_write_access(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    output: &MLOutputConfiguration,
) -> Option<String> {
    // A configuration naming no destination points at no location, so there is no write to
    // decide; same for a value that names no Amazon S3 location this emulator can read, which
    // is read through the workspace's ONE reading of an `s3://` URI.
    let s3_uri = &output.destination.as_ref()?.s3_destination.s3_uri;
    let (bucket, prefix) = ::service_common::s3_uri::bucket_and_prefix(s3_uri)?;
    let document = ::service_common::s3_object_authorization::bucket_policy_document(
        ctx.callback(),
        region,
        &bucket,
    )
    .await;
    let withheld = ::service_common::s3_object_authorization::call_decision(
        ctx.callback(),
        region,
        &output.role_arn,
        // The spelling a bucket policy written to open a bucket to the SERVICE names the
        // writer by, beside the role's own ARN.
        &[super::role_authorization::SERVICE_PRINCIPAL.to_string()],
        document.as_deref(),
        OUTPUT_WRITE_ACTION,
        &output_objects_arn(&output.role_arn, &bucket, &prefix),
    )
    .await
    .is_some_and(|said| said != ::service_common::iam_authorization::Decision::Allowed);
    withheld.then(|| output_write_denied_message(&output.role_arn, s3_uri))
}

/// The ARN the objects of the destination are named by in the statement the write is decided
/// against: every object under the prefix the location names, in the partition the
/// configuration's role ARN carries.
///
/// A destination is a PLACE rather than one object — each run writes its own keys under it — so
/// the resource the permission is read for is the prefix followed by Amazon S3's own wildcard,
/// and a location naming a bucket alone is every object of that bucket.
fn output_objects_arn(role_arn: &str, bucket: &str, prefix: &str) -> String {
    let partition = ::service_common::arn::parse(role_arn)
        .map_or(DEFAULT_PARTITION, |parsed| parsed.partition);
    format!("arn:{partition}:s3:::{bucket}/{prefix}*")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The refusal is fixed text plus the two values the request carried, character for
    /// character. The expected sentences are spelled out rather than built from the formatter
    /// under test, so a changed template fails here. The rows differ along the partition and
    /// path of the role and along the form of the location (a prefix, a bucket root, a deep
    /// path).
    #[test]
    fn a_refusal_names_the_role_and_the_location_the_request_carried() {
        for (role_arn, s3_uri, expected) in [
            (
                "arn:aws:iam::000000000000:role/CleanRoomsMLRole",
                "s3://ml-output/runs/",
                "Role arn:aws:iam::000000000000:role/CleanRoomsMLRole does not have write \
                 access to S3 URI s3://ml-output/runs/.",
            ),
            (
                "arn:aws-us-gov:iam::210987654321:role/service-role/writer",
                "s3://ml-output",
                "Role arn:aws-us-gov:iam::210987654321:role/service-role/writer does not have \
                 write access to S3 URI s3://ml-output.",
            ),
            (
                "arn:aws:iam::000000000000:role/writer",
                "s3://bucket.with.dots/deep/path/under/it",
                "Role arn:aws:iam::000000000000:role/writer does not have write access to S3 \
                 URI s3://bucket.with.dots/deep/path/under/it.",
            ),
        ] {
            let stated = output_write_denied_message(role_arn, s3_uri);
            assert_eq!(
                stated, expected,
                "case {role_arn:?}/{s3_uri:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// The objects the permission is read for are those under the destination's prefix, named in
    /// the partition the role's own ARN carries. The rows span the forms a destination takes
    /// and the partitions a role ARN may name.
    #[test]
    fn the_decided_resource_is_every_object_under_the_destination() {
        for (role_arn, bucket, prefix, expected) in [
            (
                "arn:aws:iam::000000000000:role/writer",
                "ml-output",
                "runs/",
                "arn:aws:s3:::ml-output/runs/*",
            ),
            (
                "arn:aws:iam::000000000000:role/writer",
                "ml-output",
                "",
                "arn:aws:s3:::ml-output/*",
            ),
            (
                "arn:aws-us-gov:iam::210987654321:role/writer",
                "ml-output",
                "deep/path",
                "arn:aws-us-gov:s3:::ml-output/deep/path*",
            ),
            (
                "not-an-arn",
                "ml-output",
                "runs/",
                "arn:aws:s3:::ml-output/runs/*",
            ),
        ] {
            let built = output_objects_arn(role_arn, bucket, prefix);
            assert_eq!(
                built, expected,
                "case {role_arn:?}/{bucket:?}/{prefix:?}: expected {expected:?}, got {built:?}"
            );
        }
    }
}
