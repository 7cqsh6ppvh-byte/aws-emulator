// SPDX-License-Identifier: CC0-1.0

//! The ONE construction of the in-process AWS Security Token Service client an emulated
//! service drives, so no two services configure that hop differently — the sibling of
//! [`crate::iam_client`] for the account's own identities.
//!
//! A service that asks WHO a call of another principal is made as — the identity the session a
//! workload's program signs with speaks for — reaches the token service the way any emulated
//! service reaches another: the AWS SDK driven over the emulator's own in-process transport,
//! through the operation callback ([`smithy_server_runtime::OperationContext::callback`]). The
//! transport is what makes the call in-process: no socket is opened, no name is resolved, and
//! nothing outside this process is reachable from it. The endpoint URL below is addressing for
//! that transport, not a host this process connects to, and it is built from the Region alone —
//! so a Region a request carries selects an endpoint of THIS emulator and can never be an
//! address.
//!
//! The answer is the emulated token service's OWN: it resolves the presented access key id
//! against its session registry, so a call signed as a role session is reported as that
//! session's assumed-role identity and one signed with a long-term key as the identity that key
//! belongs to. Nothing here decides an identity, and nothing here constructs a credential.
//!
//! The copy that predates this module — the client built in
//! `service-com-amazonaws-lambda-awsgirapiservice/src/state/execution/aws_sts.rs` for the
//! token-service half of a running handler's SDK seam — is to be MIGRATED onto it in the change
//! that owns that service, which also carries the interceptors that seam puts on a call.
//! Nothing new should build the client by hand.

use smithy_server_runtime::EmbeddedEmulator;

/// The token-service client a service drives, addressed to `region`.
///
/// The transport is in-process, so there is nothing to retry, time out or watch for a stalled
/// stream — each of those would need a sleep implementation this client is not given — and the
/// credentials the callback hands over are used directly rather than cached. Those credentials
/// are the emulator's own: the caller's `Authorization` header is never forwarded.
#[must_use]
pub fn sts_client(callback: &EmbeddedEmulator, region: &str) -> ::aws_sdk_sts::Client {
    client_signing_with(callback, region, callback.aws_credentials_provider())
}

/// The same client, signing every call it makes as `credentials` rather than with the
/// emulator's own.
///
/// What a service uses when the call it makes is one ANOTHER principal makes through it — a
/// container's own program asking which identity it is running as, say — so the token service
/// reports the identity THAT credential speaks for, exactly as it reports it for any other
/// signed request. The credentials are a session an emulated service minted through the token
/// service; nothing here constructs an access key id or a secret.
#[must_use]
pub fn sts_client_signed_as(
    callback: &EmbeddedEmulator,
    region: &str,
    credentials: ::aws_sdk_sts::config::Credentials,
) -> ::aws_sdk_sts::Client {
    client_signing_with(
        callback,
        region,
        ::aws_sdk_sts::config::SharedCredentialsProvider::new(credentials),
    )
}

/// The ONE builder both constructions above share, so the hop is configured one way whoever
/// the call is signed as.
fn client_signing_with(
    callback: &EmbeddedEmulator,
    region: &str,
    credentials: impl ::aws_sdk_sts::config::ProvideCredentials + 'static,
) -> ::aws_sdk_sts::Client {
    let config = ::aws_sdk_sts::Config::builder()
        .behavior_version(::aws_sdk_sts::config::BehaviorVersion::latest())
        .http_client(callback.http_client())
        .credentials_provider(credentials)
        .region(::aws_sdk_sts::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://sts.{region}.amazonaws.com"))
        .retry_config(::aws_sdk_sts::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_sts::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_sts::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_sts::config::StalledStreamProtectionConfig::disabled())
        .build();
    ::aws_sdk_sts::Client::from_conf(config)
}
