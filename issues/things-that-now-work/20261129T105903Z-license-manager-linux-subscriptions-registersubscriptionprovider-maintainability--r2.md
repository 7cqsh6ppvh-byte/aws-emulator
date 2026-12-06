Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 3ba10e70324cd09083b2e661b5aeb6da1040504a

# State the in-process AWS SDK client construction once instead of twice in this crate

_Filed: 2026-11-29T10:59:03Z_
_Operation: RegisterSubscriptionProvider | Class: maintainability_

> _Note: this issue was identified against the code base at commit `3ba10e70324cd09083b2e661b5aeb6da1040504a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate reaches two other emulated services over the in-process callback — Secrets Manager (to read the registration's access token) and EC2 (to read the account's instance/AMI inventory for discovery) — and the RULE for how such an in-process client is configured is written out twice, in two different files, with the same eight decisions and the same verbatim justification comment:

- `src/ops/register_subscription_provider.rs:320` `fn secrets_manager_client`
- `src/state/discovery.rs:155` `fn ec2`

Both copies make the identical choices in the identical order: `behavior_version(BehaviorVersion::latest())`, the callback's `http_client()`, the callback's `aws_credentials_provider()`, a regional `Region::new(region)`, a regional `endpoint_url`, `RetryConfig::disabled()`, `TimeoutConfig::disabled()`, `IdentityCache::no_cache()`, `StalledStreamProtectionConfig::disabled()`. Because the rule is stated twice, the two hops can drift: a setting added to or removed from one copy silently leaves the other configuring the same in-process transport differently, and nothing in the crate would notice.

The workspace already treats this exact span as a rule to be stated once per hop, in `service-common` — a crate this one already depends on (`services/.../Cargo.toml:33`) and already uses for `jwt`, `arn` and `page_tokens`. `services/common/src/iam_client.rs` holds "the ONE construction" of the IAM hop and says plainly that services holding their own copy of the builder "are to be MIGRATED onto it" and that "Nothing new should build the client by hand." The fix is to state this crate's in-process client construction in one place (a shared `secretsmanager_client`/`ec2_client` module in `service-common`, following the existing `iam_client`/`s3_client`/`sts_client` pattern, or a single private helper in this crate), so the eight decisions and their justification live once.

The change is behaviour-neutral: both copies already configure the same things the same way, so every response and every existing test stays exactly as it is.

## Evidence

Copy 1 — `services/service-com-amazonaws-licensemanagerlinuxsubscriptions-licensemanagerlinuxsubscriptions/src/ops/register_subscription_provider.rs:320`:
```
fn secrets_manager_client(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> ::aws_sdk_secretsmanager::Client {
    let config = ::aws_sdk_secretsmanager::Config::builder()
        .behavior_version(::aws_sdk_secretsmanager::config::BehaviorVersion::latest())
        .region(::aws_sdk_secretsmanager::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://secretsmanager.{region}.amazonaws.com"))
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .http_client(ctx.callback().http_client())
        // The transport is in-process: there is nothing to retry, time out or watch for a
        // stalled stream, and each of those would need a sleep implementation this client
        // is not given. The same goes for caching the identity: the credentials the
        // callback hands over are used directly.
        .retry_config(::aws_sdk_secretsmanager::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_secretsmanager::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_secretsmanager::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_secretsmanager::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_secretsmanager::Client::from_conf(config)
}
```

Copy 2 — same crate, `src/state/discovery.rs:155`:
```
fn ec2(ctx: &smithy_server_runtime::OperationContext<'_>, region: &str) -> ::aws_sdk_ec2::Client {
    let config = ::aws_sdk_ec2::Config::builder()
        .behavior_version(::aws_sdk_ec2::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_ec2::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://ec2.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or watch for a
        // stalled stream, and each of those would need a sleep implementation this client
        // is not given. The same goes for caching the identity: the credentials the
        // callback hands over are used directly.
        .retry_config(::aws_sdk_ec2::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_ec2::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_ec2::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_ec2::config::StalledStreamProtectionConfig::disabled())
        .build();
    ::aws_sdk_ec2::Client::from_conf(config)
}
```
The justification comment is byte-identical in both, and the two `let config = ...` chains differ only in the SDK crate path and the endpoint host.

The convention this duplicates — `services/common/src/iam_client.rs:3` and `:16-22` (a crate already in this service's `Cargo.toml:33`):
```
//! The ONE construction of the IAM client an emulated service resolves a caller-supplied
//! IAM entity through, so no two services configure that in-process hop differently.
...
//! Services with their own copy of this builder — `iam_client`
//! in `service-com-amazonaws-firehose-firehose-20150804` and in
//! `service-com-amazonaws-cloudformation-cloudformation`, ... — are to be MIGRATED onto it,
//! each in the change that owns its service. Nothing new should build the client by hand.
```
and `services/common/src/iam_client.rs:50-61`, whose chain is the same nine-call shape these two copies repeat.

Test coverage that must stay unchanged by the fix: `tests/all/provider_credential_validation.rs` and `tests/all/credential_lookup_region.rs` drive the Secrets Manager hop (including the Region the secret's ARN names), and `tests/all/discovery_from_ec2.rs`, `tests/all/discovery_hops_ask_a_page_the_owner_serves.rs` and `tests/all/discovery_partial_inventory_read.rs` drive the EC2 hop end to end with EC2 mounted on the same engine.

## Steps to Reproduce

1. Open `services/service-com-amazonaws-licensemanagerlinuxsubscriptions-licensemanagerlinuxsubscriptions/src/ops/register_subscription_provider.rs` at line 320 and read `fn secrets_manager_client` through line 344.
2. Open `services/service-com-amazonaws-licensemanagerlinuxsubscriptions-licensemanagerlinuxsubscriptions/src/state/discovery.rs` at line 155 and read `fn ec2` through line 172.
3. Compare the two: the same nine configuration calls in the same roles and the same four-line justification comment, differing only in the SDK crate path and the endpoint host — one rule written twice in one crate, free to drift.
4. Open `services/common/src/iam_client.rs` (a dependency of this crate, `Cargo.toml:33`) and read lines 1-62: the workspace states each in-process hop's client construction once and says "Nothing new should build the client by hand."
5. Run the crate's suites (`tests/all/provider_credential_validation.rs`, `tests/all/credential_lookup_region.rs`, `tests/all/discovery_from_ec2.rs`) before and after stating the construction once: both hops are configured identically today, so every response and every assertion is unchanged.
