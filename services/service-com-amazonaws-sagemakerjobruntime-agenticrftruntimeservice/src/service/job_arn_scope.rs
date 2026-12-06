// SPDX-License-Identifier: CC0-1.0

//! Whether the `JobArn` a request carries names a job THIS endpoint answers for — the
//! scope of an input ARN, which is a property of the value the request carries and of
//! nothing it resolves to.
//!
//! An ARN is an ADDRESS: beside naming a resource it states the partition and the Region
//! the resource belongs to, and a service endpoint answers for the resources of its own
//! partition and Region only. The resource path says WHAT KIND of resource it names, and
//! for this service that is a job of a category the SageMaker control plane creates jobs
//! under. So a value the member's `@pattern` admits
//! (`^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:job/[a-zA-Z0-9_\-]+/…$`,
//! `smithy_query(query="shape",shape="JobArn")`) can still name a job of somewhere else,
//! or of no category at all: the pattern fixes the vendor field alone and leaves the
//! partition, the Region and the category free, so none of the three rules below can come
//! from the model and each is the service's own.
//!
//! The three, in the order the ARN writes the fields they read, each with the sentence it
//! is refused with:
//!
//! 1. the PARTITION must be the one this emulator serves ([`SERVED_PARTITION`]), which is
//!    the partition of every ARN it mints ([`::emulator_server::emulator_arn`]);
//! 2. the REGION must be the Region serving the call, which the request states in its own
//!    SigV4 credential scope ([`crate::state::serving_region`]);
//! 3. the job CATEGORY — the segment the resource path carries before the job name — must
//!    be one jobs are created under
//!    ([`::service_common::agentic_rft_jobs::JOB_CATEGORIES`], the catalog the control
//!    plane that mints a job and this data plane that serves its rollouts share).
//!
//! All three are decided before the job directory is consulted
//! ([`crate::state::job_exists`]) and before the trajectory a call names is looked up: a
//! call addressed elsewhere, or naming a category no job can have, is told that rather
//! than told that the job or the trajectory does not exist. They are reached through the
//! ONE seam both operation families are served by
//! ([`crate::state::unservable_job_arn_message`]), so no two of the four operations can
//! disagree about which ARNs this endpoint answers for.
//!
//! They live here, beside the other things this service decides about the REQUEST — who
//! may make it ([`super::authorization`]), whether it carries the body its operation
//! requires ([`super::required_payload`]) and how a value that is not an ARN at all is
//! worded (`super::malformed_arn_message`) — rather than with the trajectories
//! `crate::state` holds.

/// The ARN namespace every `JobArn` this service serves carries: this service's
/// `arnNamespace` (`smithy_query(query="service_info")`), which is also the vendor field
/// the member's `@pattern` fixes.
const ARN_VENDOR: &str = "sagemaker";

/// The partition this emulator serves, which is the partition of every ARN it mints
/// (`::emulator_server::emulator_arn`): one endpoint belongs to one partition, so an ARN
/// of another one names a resource it does not answer for.
const SERVED_PARTITION: &str = "aws";

/// How this service refuses an input ARN of a partition it does not serve.
///
/// Built from the ARN exactly as the request spelled it and the partition it spelled, so
/// the sentence says which value was refused and which field of it was not served.
#[must_use]
fn unsupported_partition_message(job_arn: &str, partition: &str) -> String {
    format!("Input arn {job_arn} has unsupported partition {partition}")
}

/// How this service refuses an input ARN addressed to a Region other than the one serving
/// the call.
///
/// Built from the ARN exactly as the request spelled it and the Region the call is served
/// in, so the sentence says both which value was refused and which Region the caller has
/// to address it in.
#[must_use]
pub(crate) fn region_mismatch_message(job_arn: &str, region: &str) -> String {
    format!("Input arn {job_arn} does not match the current region {region}")
}

/// How this service refuses a `JobArn` whose resource path names a category no job is
/// created under.
///
/// Built from the category the ARN spelled and the ARN exactly as the request spelled it,
/// so the sentence says which segment was not recognised and in which value.
#[must_use]
pub(crate) fn unrecognized_job_category_message(category: &str, job_arn: &str) -> String {
    format!("Unrecognized job category '{category}' in ARN: {job_arn}")
}

/// The refusal `job_arn` gets for its partition, and `None` for an ARN of the partition
/// this emulator serves or a value that is no ARN of this service at all.
fn unsupported_partition(job_arn: &str) -> Option<String> {
    let partition = ::service_common::arn::parse_of(job_arn, ARN_VENDOR)?.partition;
    (partition != SERVED_PARTITION).then(|| unsupported_partition_message(job_arn, partition))
}

/// The refusal `job_arn` gets for the Region it is addressed to, and `None` when it is
/// addressed to `region`, the Region serving the call.
///
/// The Region field is read AS SUBMITTED, so the EMPTY field this member's `@pattern`
/// admits (`[a-z0-9\-]*`) is a Region other than the one serving the call like any other:
/// a job is a regional resource, so an ARN that names no Region for it names no job of
/// this endpoint either.
fn misaddressed(job_arn: &str, region: &str) -> Option<String> {
    let named = ::service_common::arn::parse_of(job_arn, ARN_VENDOR)?.region;
    (named != region).then(|| region_mismatch_message(job_arn, region))
}

/// The refusal `job_arn` gets for the category its resource path names, and `None` when
/// that category is one jobs are created under.
fn unrecognized_category(job_arn: &str) -> Option<String> {
    let category = ::service_common::agentic_rft_jobs::job_category_of_arn(job_arn)?;
    (!::service_common::agentic_rft_jobs::is_job_category(category))
        .then(|| unrecognized_job_category_message(category, job_arn))
}

/// The sentence a request whose `JobArn` this endpoint does not answer for is refused
/// with, and `None` for one it does.
///
/// The three rules of this module, in the order of the ARN fields they read, so a value
/// that breaks more than one is told the outermost fact about it.
pub(crate) fn refusal(job_arn: &str, region: &str) -> Option<String> {
    unsupported_partition(job_arn)
        .or_else(|| misaddressed(job_arn, region))
        .or_else(|| unrecognized_category(job_arn))
}
