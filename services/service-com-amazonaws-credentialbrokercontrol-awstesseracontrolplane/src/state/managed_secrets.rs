// SPDX-License-Identifier: CC0-1.0

//! Where a credential provider's secret material lives: the Secrets Manager
//! secrets this service puts a supplied value into, and the secrets a caller owns
//! that it resolves a reference against.
//!
//! No secret VALUE is ever held in this service's own store. A provider's
//! configuration records a `MANAGED` or an `EXTERNAL` secret:
//!
//! * `MANAGED` — the caller gave the value, and "the service stores it in an AWS
//!   Secrets Manager secret that the service owns", so the create itself puts the
//!   value into a secret named after the provider ([`managed_secret_name`]), as the
//!   JSON document a secret's value is, and records the ARN Secrets Manager
//!   answered with. A client that reads the provider and then reads that secret
//!   finds the material there;
//! * `EXTERNAL` — the caller named a secret of their own, so the create READS it
//!   and records the ARN Secrets Manager answered with, together with the `jsonKey`
//!   the value is read out of. Nothing is written into it: the secret is the
//!   caller's. The read is `GetSecretValue`, which decrypts, because material the
//!   provider cannot read is of no use to it.
//!
//! Secrets Manager is reached the way an emulated service reaches another — through
//! the in-process callback ([`smithy_server_runtime::OperationContext::callback`]) —
//! so this crate names no other service crate.

/// The prefix of every secret this service creates for a provider: its own
/// namespace, so a secret it owns is recognisable among the account's secrets.
const MANAGED_SECRET_PREFIX: &str = "credentialbroker";

/// The purpose segment of the secret holding an API key provider's key.
pub const MANAGED_SECRET_API_KEY: &str = "apikey";

/// The purpose segment of the secret holding an OAuth provider's client secret.
pub const MANAGED_SECRET_CLIENT_SECRET: &str = "clientsecret";

/// The purpose segment of the secret holding the client secret an on-behalf-of
/// token exchange authenticates its own requests with, which is a different client
/// from the provider's own.
pub const MANAGED_SECRET_EXCHANGE_CLIENT_SECRET: &str = "exchangeclientsecret";

/// The JSON key a managed secret holds an API key under.
pub const MANAGED_API_KEY_JSON_KEY: &str = "apiKey";

/// The JSON key a managed secret holds a client secret under.
pub const MANAGED_CLIENT_SECRET_JSON_KEY: &str = "clientSecret";

/// `SecretSource`/`ClientSecretSource` for a secret the service created and owns.
pub const SECRET_SOURCE_MANAGED: &str = "MANAGED";

/// `SecretSource`/`ClientSecretSource` for a secret the caller owns.
pub const SECRET_SOURCE_EXTERNAL: &str = "EXTERNAL";

/// Why the secret material a create named cannot be put where it belongs, or read
/// from where the caller keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretProblem {
    /// Secrets Manager holds no secret the caller's reference names.
    Absent { secret_id: String },
    /// The secret exists but will not decrypt, so its value cannot be read.
    Undecryptable { secret_id: String },
    /// Secrets Manager did not answer. `detail` is for the trace, never the caller.
    Unavailable { detail: String },
}

/// The name of the secret this service creates for one provider's material:
/// its own prefix, the pool the provider belongs to, the provider's name and what
/// the secret holds — a function of the resource rather than of anything else the
/// caller sent.
///
/// Every character of it is one Secrets Manager admits in a secret name (ASCII
/// letters, digits and `/_+=.@-`): a `ProviderName` is `^[a-zA-Z0-9_.-]{1,128}$`
/// (`smithy_query(query="shape", shape="ProviderName")`) and a pool id is
/// `^[a-z0-9]{1,64}$`, so the whole name stays well inside `CreateSecret`'s own
/// 1..512 length.
pub fn managed_secret_name(pool_id: &str, provider_name: &str, purpose: &str) -> String {
    format!("{MANAGED_SECRET_PREFIX}/{pool_id}/{provider_name}/{purpose}")
}

/// The value a managed secret is stored with: the JSON document carrying the
/// caller's material under `json_key`.
///
/// A secret's value is a JSON document, so the material sits in it under a key.
/// That key is the layout of a secret this SERVICE manages rather than a reference
/// the caller supplied, which is why a `MANAGED` secret reports no `jsonKey`.
fn managed_secret_value(json_key: &str, material: &str) -> String {
    ::serde_json::json!({ json_key: material }).to_string()
}

/// Put `material` into the secret named `name` and report that secret's ARN.
///
/// A secret already standing under that name is this provider's own — the name is
/// derived from the provider — so the value goes into it as a new version rather
/// than being refused.
///
/// Call it with NO state guard held: it awaits.
pub async fn store_managed_secret(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
    json_key: &str,
    material: &str,
) -> Result<String, SecretProblem> {
    let client = secrets_manager_client(ctx, region);
    let value = managed_secret_value(json_key, material);
    let created = client.create_secret().name(name).secret_string(&value).send().await;
    match created {
        Ok(answer) => reported_arn(answer.arn, "CreateSecret"),
        Err(error)
            if error
                .as_service_error()
                .is_some_and(|failure| failure.is_resource_exists_exception()) =>
        {
            let put = client
                .put_secret_value()
                .secret_id(name)
                .secret_string(&value)
                .send()
                .await
                .map_err(|error| unavailable(&error))?;
            reported_arn(put.arn, "PutSecretValue")
        }
        Err(error) => Err(unavailable(&error)),
    }
}

/// The ARN of the secret the caller's reference names, as Secrets Manager reports
/// it for a `secretId` that may be the secret's name or its whole ARN.
///
/// Nothing is written: the secret is the caller's. The ARN reported is the one
/// Secrets Manager answered with, never the string the request carried, so a
/// provider is never recorded against a secret nothing holds.
///
/// Call it with NO state guard held: it awaits.
pub async fn referenced_secret_arn(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    secret_id: &str,
) -> Result<String, SecretProblem> {
    match secrets_manager_client(ctx, region)
        .get_secret_value()
        .secret_id(secret_id)
        .send()
        .await
    {
        Ok(answer) => reported_arn(answer.arn, "GetSecretValue"),
        Err(error) => {
            let failure = error.as_service_error();
            if failure.is_some_and(::aws_sdk_secretsmanager::operation::get_secret_value::GetSecretValueError::is_decryption_failure)
            {
                return Err(SecretProblem::Undecryptable {
                    secret_id: secret_id.to_string(),
                });
            }
            if failure.is_some_and(::aws_sdk_secretsmanager::operation::get_secret_value::GetSecretValueError::is_resource_not_found_exception)
            {
                return Err(SecretProblem::Absent {
                    secret_id: secret_id.to_string(),
                });
            }
            Err(unavailable(&error))
        }
    }
}

/// The ARN a Secrets Manager answer reported, or [`SecretProblem::Unavailable`]
/// when it reported none: the provider's configuration names that secret, so there
/// is nothing to record without it.
fn reported_arn(arn: Option<String>, operation: &str) -> Result<String, SecretProblem> {
    arn.ok_or_else(|| SecretProblem::Unavailable {
        detail: format!("{operation} answered with no secret ARN"),
    })
}

/// A failed Secrets Manager call, with what came back rendered for the trace.
fn unavailable<E: ::std::error::Error>(error: &E) -> SecretProblem {
    SecretProblem::Unavailable {
        detail: ::aws_smithy_types::error::display::DisplayErrorContext(error).to_string(),
    }
}

/// The Secrets Manager client a provider's secrets are stored and resolved
/// through: the in-process callback into this same emulator, at the endpoint of
/// the REQUEST's own Region, so the secret lands where the provider's own ARN says
/// the provider is.
fn secrets_manager_client(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> ::aws_sdk_secretsmanager::Client {
    let region = if region.is_empty() {
        super::DEFAULT_REGION.to_string()
    } else {
        region.to_string()
    };
    let config = ::aws_sdk_secretsmanager::Config::builder()
        .behavior_version(::aws_sdk_secretsmanager::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_secretsmanager::config::Region::new(
            region.clone(),
        ))
        .endpoint_url(format!("https://secretsmanager.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or watch
        // for a stalled stream, and each of those would need a sleep implementation
        // this client is not given. The same goes for caching the identity: the
        // credentials are handed over directly.
        .retry_config(::aws_sdk_secretsmanager::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_secretsmanager::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_secretsmanager::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_secretsmanager::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_secretsmanager::Client::from_conf(config)
}
