// SPDX-License-Identifier: CC0-1.0

//! The DATABASE USER a submission runs as, for the submissions that
//! authenticate with Secrets Manager.
//!
//! The Data API documents three authorization combinations, and each one decides
//! a different thing about the database user a statement runs as. A submission
//! carrying `DbUser` names it; one carrying neither runs as the user its IAM
//! identity maps to ([`super::caller_database_user`]); and one carrying
//! `SecretArn` runs as the user the SECRET holds — "the specified secret
//! contains credentials to connect to the database you specify"
//! (`ExecuteStatement$secretArn`), whose `username` is that user.
//!
//! So the user is resolved where the submission is accepted, like every other
//! fact about where a statement runs ([`super::data_plane`]): the execution runs
//! on a blocking pool, where there is no request to ask anything over, so the
//! answer has to travel with it. The secret itself belongs to Secrets Manager,
//! and it is read the way this crate reaches every other service — the AWS SDK
//! over the in-process callback, so the hop opens no socket and leaves no
//! process.
//!
//! Nothing is invented from silence: a submission whose secret this emulator
//! holds nothing for, or whose value carries no `username`, resolves to NO user,
//! and the session functions then report none rather than a user nobody
//! authenticated as.

use super::Connection;

/// The `username` entry of a secret's JSON document, which is the database user
/// the Data API connects as. Source: `ExecuteStatement$secretArn` — "the
/// specified secret contains credentials to connect to the database you
/// specify", whose documented form holds the user name and the password.
const USERNAME_ENTRY: &str = "username";

/// The Secrets Manager vendor field a secret's ARN carries, which is what says
/// the value names a secret at all.
const SECRETS_MANAGER_VENDOR: &str = "secretsmanager";

/// The database user the submission `connection` authenticates as.
///
/// `region` is the Region the submit request was signed for, which is where a
/// secret named by anything but an ARN of its own is resolved.
pub async fn database_user(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    connection: &Connection,
    region: &str,
) -> String {
    if let Some(named) = &connection.db_user {
        return named.clone();
    }
    let Some(secret_arn) = &connection.secret_arn else {
        return String::new();
    };
    secret_username(ctx, secret_arn, region)
        .await
        .unwrap_or_default()
}

/// The `username` the secret `secret_arn` holds, or `None` when this emulator
/// answered no value for it.
async fn secret_username(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    secret_arn: &str,
    region: &str,
) -> Option<String> {
    // A secret is resolved only in the Region that holds it, which its own ARN
    // names; a value that is not an ARN names a secret of the Region the
    // request itself was addressed in.
    let secret_region =
        ::service_common::arn::region_of(secret_arn, SECRETS_MANAGER_VENDOR).unwrap_or(region);
    let answer = secrets_manager(ctx, secret_region)
        .get_secret_value()
        .secret_id(secret_arn)
        .send()
        .await;
    let retrieved = match answer {
        Ok(retrieved) => retrieved,
        Err(_error) => {
            ::tracing::debug!(
                "no value was answered for a submission's secret, so the database user it \
                 authenticates as is not established"
            );
            return None;
        }
    };
    let document = retrieved.secret_string()?;
    let ::serde_json::Value::Object(entries) =
        ::serde_json::from_str::<::serde_json::Value>(document).ok()?
    else {
        return None;
    };
    let username = entries
        .get(USERNAME_ENTRY)
        .and_then(::serde_json::Value::as_str)?;
    (!username.is_empty()).then(|| username.to_string())
}

/// The Secrets Manager client a secret is read through.
///
/// `region` is the Region that holds the secret. The client is given the
/// callback's own HTTP client, so the endpoint URL below is only the address
/// that transport routes on IN PROCESS: no socket is opened, no name is resolved
/// and nothing leaves this process. The credentials are the callback's, which
/// sign this in-process hop and never appear in a response. The transport is
/// in-process, so there is nothing to retry, time out or watch for a stalled
/// stream.
fn secrets_manager(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> ::aws_sdk_secretsmanager::Client {
    let config = ::aws_sdk_secretsmanager::Config::builder()
        .behavior_version(::aws_sdk_secretsmanager::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_secretsmanager::config::Region::new(
            region.to_string(),
        ))
        .endpoint_url(format!("https://secretsmanager.{region}.amazonaws.com"))
        .retry_config(::aws_sdk_secretsmanager::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_secretsmanager::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_secretsmanager::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_secretsmanager::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_secretsmanager::Client::from_conf(config)
}
