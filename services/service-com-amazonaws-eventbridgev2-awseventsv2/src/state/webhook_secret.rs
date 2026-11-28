// SPDX-License-Identifier: CC0-1.0

//! The AWS Secrets Manager secret a webhook EventSource's credential lives in.
//!
//! `WebhookDetails$SecretArn` is "The ARN of the AWS Secrets Manager secret, in
//! your account, that holds the secret", and every member that carries a
//! credential into a webhook configuration documents the same thing of the value
//! it takes: "EventBridge stores the token only in AWS Secrets Manager and never
//! returns it, including from DescribeEventSource"
//! (`WebhookStaticTokenAuthConfiguration$SecretValue`). So the credential is a
//! resource of SECRETS MANAGER, not of this service: it is created there, written
//! there by `RotateWebhookCredentials`, and deleted there when the EventSource
//! that owns it is deleted. This service keeps only the identity of that secret
//! ([`super::EventSource::webhook_secret_arn`]) and no copy of what is in it.
//!
//! Secrets Manager is reached the way every other emulated service here reaches
//! another: the AWS SDK driven over the emulator's own in-process transport,
//! through the operation callback
//! ([`smithy_server_runtime::OperationContext::callback`]). No socket is opened,
//! no name is resolved and nothing outside this process is reachable from it; the
//! endpoint URL below is addressing for that transport rather than a host this
//! process connects to, and the Region in it is read as a Region LABEL
//! ([`::service_common::arn::region_label`]) so caller-supplied text can never
//! name an authority of its own. The credentials are the emulator's OWN — the
//! caller's `Authorization` header is never forwarded — and no credential is ever
//! written to a log.
//!
//! Nothing here may be called with this service's store guard held: every call
//! awaits.

/// The opening of the name every secret of a webhook EventSource is held under.
///
/// `WebhookSecretArn`'s own pattern pins it: the ARN ends
/// `:secret:events-webhook(-preprod)?[!/].+`, so the secret's name begins with
/// `events-webhook` followed by `/` or `!`. A `/` is the separator here because
/// Secrets Manager admits it in a name a caller may create ("must be ASCII
/// letters, digits, or the following characters : /_+=.@-",
/// `CreateSecretRequest$Name`).
pub const SECRET_NAME_PREFIX: &str = "events-webhook";

/// The name the secret of the EventSource with this id is created under.
///
/// A FUNCTION of the resource: the id is the one the EventSource's own ARN
/// carries, which this store hands out once, so no two sources name one secret
/// and a retry for the same source names the same one.
#[must_use]
pub fn webhook_secret_name(event_source_id: &str) -> String {
    format!("{SECRET_NAME_PREFIX}/{event_source_id}")
}

/// What the secret's `Description` says: which EventSource of this service holds
/// the credential, so a client reading their secrets can tell whose it is.
#[must_use]
pub fn secret_description(event_source_arn: &str) -> String {
    format!("Credential of the Amazon EventBridge webhook EventSource {event_source_arn}.")
}

/// Create the secret holding a new webhook EventSource's credential and report
/// the ARN Secrets Manager answered with.
///
/// `kms_key_identifier` is the configuration's own
/// `WebhookEventsSourceConfiguration$KmsKeyIdentifier` — "The AWS KMS key that
/// encrypts the EventSource's secret in AWS Secrets Manager. Omit it to encrypt
/// the secret with the AWS managed key aws/secretsmanager" — so it is handed to
/// Secrets Manager as the key of the secret it creates rather than kept here.
///
/// `Err` carries the rendering of what came back. Every failure is this EMULATOR
/// failing to do what EventBridge does — Secrets Manager not mounted beside this
/// service, or a store that would not take the value — so the create is reported
/// as having failed rather than answered with an EventSource whose credential is
/// nowhere.
pub async fn create_webhook_secret(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
    description: &str,
    kms_key_identifier: Option<&str>,
    secret_string: &str,
) -> Result<String, String> {
    let client = secrets_manager_client(ctx, region).ok_or_else(unaskable_region)?;
    let created = client
        .create_secret()
        .name(name)
        .description(description)
        .set_kms_key_id(kms_key_identifier.map(str::to_string))
        .secret_string(secret_string)
        .send()
        .await
        .map_err(|error| rendered(&error))?;
    reported_arn(created.arn, "CreateSecret")
}

/// Stake the rotated credential as a new VERSION of the EventSource's secret,
/// which is what keeps the `SecretArn` the same across a rotation: "The ARN of
/// the AWS Secrets Manager secret that holds the credential. It doesn't change
/// when the credential is rotated"
/// (`RotateWebhookCredentialsResponse$SecretArn`).
pub async fn stake_webhook_credential(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    secret_id: &str,
    secret_string: &str,
) -> Result<(), String> {
    secrets_manager_client(ctx, region)
        .ok_or_else(unaskable_region)?
        .put_secret_value()
        .secret_id(secret_id)
        .secret_string(secret_string)
        .send()
        .await
        .map_err(|error| rendered(&error))?;
    Ok(())
}

/// Read the credential document the secret currently holds, for the one value a
/// rotation has to keep: the `Username` of an HTTP Basic credential, which "does
/// not change" (`RotateWebhookCredentials`) and which the rotation request
/// carries none of.
///
/// `None` when the secret holds no string value this emulator can read, in which
/// case the rotation writes what it can and nothing of the old document is
/// carried over.
pub async fn stored_credential(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    secret_id: &str,
) -> Option<String> {
    secrets_manager_client(ctx, region)?
        .get_secret_value()
        .secret_id(secret_id)
        .send()
        .await
        .ok()?
        .secret_string
}

/// Delete the secret a deleted EventSource's credential was in, through Secrets
/// Manager's own `DeleteSecret`, which owns a secret's lifecycle: the secret
/// leaves service exactly as any other deleted secret does, on the recovery
/// window that operation applies by default.
pub async fn release_webhook_secret(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    secret_id: &str,
) -> Result<(), String> {
    secrets_manager_client(ctx, region)
        .ok_or_else(unaskable_region)?
        .delete_secret()
        .secret_id(secret_id)
        .send()
        .await
        .map_err(|error| rendered(&error))?;
    Ok(())
}

/// The sentence a Region this emulator cannot ask Secrets Manager in is reported
/// with.
fn unaskable_region() -> String {
    "the request names no Region this emulator can reach AWS Secrets Manager in".to_string()
}

/// What came back from a call, rendered for the sentence a failure is reported
/// with — the whole error chain, which is what says which failure this was.
fn rendered<E: ::std::error::Error>(error: &E) -> String {
    ::aws_smithy_types::error::display::DisplayErrorContext(error).to_string()
}

/// The ARN Secrets Manager answered with, or the failure of an answer that
/// carried none: the recorded ARN is always the one that service allocated, never
/// a value this service built, so an EventSource can never name a secret nothing
/// holds.
fn reported_arn(arn: Option<String>, call: &str) -> Result<String, String> {
    arn.filter(|arn| !arn.is_empty())
        .ok_or_else(|| format!("AWS Secrets Manager answered {call} with no secret ARN"))
}

/// The Secrets Manager client this service drives, addressed to `region`.
///
/// Secrets Manager holds its secrets per Region, so `region` is the Region of the
/// EventSource's own bus: the credential is created where the resource that owns
/// it lives. `None` for a value that is not a Region label, for the reason
/// [`unaskable_region`] gives.
///
/// The transport is in-process, so everything a network client needs and this one
/// cannot have is disabled: retries, timeouts, stalled-stream protection and
/// identity caching each need a sleep implementation the callback transport is not
/// given, and there is nothing behind it to retry.
fn secrets_manager_client(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> Option<::aws_sdk_secretsmanager::Client> {
    let region = ::service_common::arn::region_label(region)?;
    let config = ::aws_sdk_secretsmanager::Config::builder()
        .behavior_version(::aws_sdk_secretsmanager::config::BehaviorVersion::latest())
        .region(::aws_sdk_secretsmanager::config::Region::new(
            region.to_string(),
        ))
        .endpoint_url(format!("https://secretsmanager.{region}.amazonaws.com"))
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .http_client(ctx.callback().http_client())
        .retry_config(::aws_sdk_secretsmanager::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_secretsmanager::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_secretsmanager::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_secretsmanager::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    Some(::aws_sdk_secretsmanager::Client::from_conf(config))
}
