// SPDX-License-Identifier: CC0-1.0

//! Whether the caller is metering from a platform this service meters from, and how each
//! operation that requires one refuses a caller that is not.
//!
//! Two operations of this service are served only to software running inside the buyer's own
//! compute, and both say so in the model's own words:
//!
//! * `MeterUsage` — "your software must use the IAM role for Amazon EC2 ... IAM roles for
//!   service accounts (IRSA) ... Amazon ECS task IAM role ... the AgentCore Runtime execution
//!   role to sign the API call", and "Using EKS Pod Identity, the node role, or long-term
//!   access keys is not supported".
//! * `RegisterUsage` — `PlatformNotSupportedException` is one of its modelled errors:
//!   "Amazon Web Services Marketplace does not support metering usage from the underlying
//!   platform. Currently, Amazon ECS, Amazon EKS, and Fargate are supported."
//!
//! What tells the two apart on the wire is the CREDENTIAL the request is signed with: every
//! one of those roles is assumed by the platform on the workload's behalf and served as a
//! TEMPORARY credential, which SigV4 presents with a security token beside the key id, while
//! an IAM user's long-term access key — the credential a caller outside that compute signs
//! with — presents none. So the reading is "does this request present a security token", taken
//! through the one shared reader of that presentation
//! ([`service_common::sigv4_presentation::presents_a_security_token`]) rather than spelled
//! again here, and nothing of the credential's value is read or echoed.
//!
//! The gate is judged BEFORE anything is resolved from the request: a caller metering from an
//! unsupported platform learns that, rather than being told the product code it sent is
//! unpublished.
//!
//! This is a FIDELITY judgement and not an access control: the emulator verifies every
//! request's signature before a handler runs, so the caller behind this reading is already an
//! authenticated one. What the reading decides is only WHICH of the platforms the model talks
//! about the caller signed from, which is the fact the two refusals above state.

use smithy_server_runtime::OperationContext;

/// How `MeterUsage` refuses a caller it is not served to: entirely fixed text, naming neither
/// the caller nor anything the request carried.
///
/// One sentence for both halves of the refusal, as AWS words it — the caller cannot tell, and
/// does not need to tell, "this identity may not meter" from "this platform cannot meter".
pub const METER_USAGE_UNSUPPORTED_CALLER_MESSAGE: &str =
    "User is not authorized to call MeterUsage or calling from an unsupported platform.";

/// How `RegisterUsage` refuses a caller running outside a container platform: the sentence
/// `PlatformNotSupportedException` carries, entirely fixed text.
pub const REGISTER_USAGE_UNSUPPORTED_PLATFORM_MESSAGE: &str =
    "This operation can only be called from within an ECS task or an EKS pod";

/// Whether this request was signed with the compute platform's own role credential — the
/// temporary credential an EC2 instance role, an ECS task role, an EKS service-account role
/// or an AgentCore execution role is served as.
///
/// A temporary credential travels with a security token; a long-term access key does not, and
/// the model states that such a key cannot meter. The presentation is read through the shared
/// reader, in either of the two places SigV4 puts the token.
#[must_use]
pub fn signed_by_a_platform_role(ctx: &OperationContext<'_>) -> bool {
    let parts = ctx.parts();
    let security_token = parts
        .headers
        .get(::service_common::sigv4_presentation::SECURITY_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok());
    ::service_common::sigv4_presentation::presents_a_security_token(
        security_token,
        parts.uri.query(),
    )
}
