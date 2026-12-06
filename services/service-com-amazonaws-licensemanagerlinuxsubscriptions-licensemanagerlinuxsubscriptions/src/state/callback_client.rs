// SPDX-License-Identifier: CC0-1.0

//! Building another emulated service's AWS SDK client over the in-process callback, stated
//! ONCE for every hop this crate makes.
//!
//! Two things this service does are calls to ANOTHER service of the same emulator: a
//! registration reads the provider access token out of the secret its `SecretArn` names
//! (Secrets Manager, from `crate::ops::register_subscription_provider`), and a discovery
//! pass reads the account's instance and AMI inventory from the service that owns it (Amazon
//! EC2, from [`super::discovery`]). Each is made the way the framework documents a handler
//! reaching another emulated service
//! ([`smithy_server_runtime::OperationContext::callback`]) — an AWS SDK client over the
//! callback's own HTTP client and credentials — so neither opens a socket or leaves this
//! process, and this crate names no other service's crate.
//!
//! The client CONFIGURATION is the same for both, so it is stated here and nowhere else: the
//! transport is in-process, which means there is nothing to retry, time out or watch for a
//! stalled stream, and each of those would need a sleep implementation the callback
//! transport is not given. The same goes for caching the identity: the credentials the
//! callback hands over are used directly, and they only sign that in-process call — they
//! never appear in a response.
//!
//! The only caller-influenced value that reaches a client's AUTHORITY is the Region, and
//! every call site narrows it first (the registration's through
//! `service_common::arn::region_of`, the pass's to a Region the account's settings name), so
//! no request can re-point a client at a host of its own choosing: it reaches this
//! emulator's own services and nothing else.

/// One other service's client over the in-process callback, addressing that service's
/// endpoint in `region`.
///
/// `$sdk` is the SDK crate (`aws_sdk_ec2`), `$callback` the [`EmbeddedEmulator`] to call
/// through ([`smithy_server_runtime::OperationContext::callback`], or a clone of it held
/// outside a request), `$endpoint` that service's endpoint prefix and `$region` the
/// already-narrowed Region the hop is addressed in.
///
/// A macro rather than a function because each SDK crate names its own `Config` type, so the
/// builders cannot be one function — but they are one piece of configuration, and a setting
/// added to or taken off it has to reach every hop at once.
///
/// [`EmbeddedEmulator`]: smithy_server_runtime::EmbeddedEmulator
macro_rules! callback_client {
    ($sdk:ident, $callback:expr, $endpoint:literal, $region:expr) => {{
        let callback = $callback;
        let region: &str = $region;
        let config = ::$sdk::Config::builder()
            .behavior_version(::$sdk::config::BehaviorVersion::latest())
            .http_client(callback.http_client())
            .credentials_provider(callback.aws_credentials_provider())
            .region(::$sdk::config::Region::new(region.to_string()))
            .endpoint_url(format!("https://{}.{region}.amazonaws.com", $endpoint))
            .retry_config(::$sdk::config::retry::RetryConfig::disabled())
            .timeout_config(::$sdk::config::timeout::TimeoutConfig::disabled())
            .identity_cache(::$sdk::config::IdentityCache::no_cache())
            .stalled_stream_protection(::$sdk::config::StalledStreamProtectionConfig::disabled())
            .build();
        ::$sdk::Client::from_conf(config)
    }};
}

pub(crate) use callback_client;
