// SPDX-License-Identifier: CC0-1.0

//! The ONE construction of the in-process Amazon EKS Auth client a service EXCHANGES a pod's
//! projected service account token through, so no two services configure that hop differently —
//! the sibling of [`crate::sts_client`] for the credential a pod identity association vends.
//!
//! `AssumeRoleForPodIdentity` is what the EKS Pod Identity agent on a node calls: it presents the
//! projected token of a pod and is answered "the Amazon Web Services Signature Version 4 type of
//! temporary credentials" of the role the cluster's association binds that pod's service account
//! to. A service that runs a pod's own program therefore reaches EKS Auth the way any emulated
//! service reaches another: the AWS SDK driven over the emulator's own in-process transport,
//! through the operation callback ([`smithy_server_runtime::OperationContext::callback`]). The
//! transport is what makes the exchange in-process: no socket is opened, no name is resolved, and
//! nothing outside this process is reachable from it. The endpoint URL below is addressing for
//! that transport rather than a host this process connects to, and it is built from the Region
//! alone — no part of a caller's request is a destination.

use smithy_server_runtime::EmbeddedEmulator;

/// The EKS Auth client a service drives, addressed to `region`.
///
/// The call is the AGENT's rather than any caller's, so it is signed with the emulator's own
/// credentials — the caller's `Authorization` header is never forwarded — and what decides the
/// answer is the TOKEN the exchange presents. The transport is in-process, so there is nothing to
/// retry, time out or watch for a stalled stream, each of which would need a sleep implementation
/// this client is not given.
#[must_use]
pub fn eks_auth_client(callback: &EmbeddedEmulator, region: &str) -> ::aws_sdk_eksauth::Client {
    let config = ::aws_sdk_eksauth::Config::builder()
        .behavior_version(::aws_sdk_eksauth::config::BehaviorVersion::latest())
        .http_client(callback.http_client())
        .credentials_provider(callback.aws_credentials_provider())
        .region(::aws_sdk_eksauth::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://eks-auth.{region}.amazonaws.com"))
        .retry_config(::aws_sdk_eksauth::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_eksauth::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_eksauth::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_eksauth::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_eksauth::Client::from_conf(config)
}
