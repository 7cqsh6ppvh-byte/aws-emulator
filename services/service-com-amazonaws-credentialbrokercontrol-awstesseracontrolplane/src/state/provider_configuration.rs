// SPDX-License-Identifier: CC0-1.0

//! A credential provider's configuration: the type the create's configuration
//! union fixes, the rules that configuration has to satisfy, and the stored form a
//! read reports.
//!
//! One place, reached by the create, so the provider type, the refusals and the
//! stored configuration cannot differ between the operations that write a provider
//! and those that report one:
//!
//! * "The provider type is determined by which member of
//!   `providerConfigurationInput` you set: `oauthConfiguration` creates an `OAUTH`
//!   provider, `apiKeyConfiguration` an `API_KEY` provider";
//! * what a create has to carry, which the model states as prose rather than as
//!   `@required` ("On create, `allowedGrantTypes` and `vendorConfigurationInput`
//!   are required (enforced by the service)", "on create `apiKeySecretInput` is
//!   required", "`allowedSessionBindingUrls` … Required when `allowedGrantTypes`
//!   includes `AUTHORIZATION_CODE`", "`CLIENT_SECRET_BASIC` and
//!   `CLIENT_SECRET_POST` both require a `clientSecret`");
//! * the stored configuration, which is the INPUT with every secret value replaced
//!   by the ARN of the Secrets Manager secret holding it ([`super::managed_secrets`])
//!   — "reads return only the ARN of the secret, never the key".
//!
//! Two members the stored form leaves absent, both because the model's own output
//! shapes leave no honest room for them: `oauthDiscovery` reports the discovery the
//! caller SUPPLIED and nothing resolved, since this emulator calls no authorization
//! server, and `identityCenterApplicationArn` reports no application, since none is
//! created.

use crate::ops::types::{
    AccessDeniedException, ApiKeyCredentialProviderConfigurationOutput, ApiKeySecretInput,
    ApiKeySecretOutput, AtlassianOAuthConfigurationOutput,
    ClientAuthenticationConfigurationInput, ClientAuthenticationConfigurationOutput,
    ClientSecretInput, CognitoOAuthConfigurationOutput, CredentialProviderConfigurationInput,
    CredentialProviderConfigurationOutput, CustomOAuthConfigurationOutput, EncryptionConfiguration,
    GithubOAuthConfigurationOutput, GoogleOAuthConfigurationOutput,
    LinkedinOAuthConfigurationOutput, MicrosoftOAuthConfigurationOutput,
    NoTokenExchangeRequesterClientOutput, OAuthCredentialProviderConfigurationOutput,
    OAuthVendorConfigurationInput, OAuthVendorConfigurationOutput,
    OktaOAuthConfigurationOutput, OnBehalfOfTokenExchangeConfigurationInput,
    OnBehalfOfTokenExchangeConfigurationOutput, ProviderEncryptionConfiguration,
    SalesforceOAuthConfigurationOutput, SlackOAuthConfigurationOutput,
    TokenExchangeActorConfigurationOutput, TokenExchangeRequesterConfigurationInput,
    TokenExchangeRequesterConfigurationOutput, ValidationException,
};

use super::managed_secrets::{
    managed_secret_name, referenced_secret_arn, store_managed_secret, SecretProblem,
    MANAGED_API_KEY_JSON_KEY, MANAGED_CLIENT_SECRET_JSON_KEY, MANAGED_SECRET_API_KEY,
    MANAGED_SECRET_CLIENT_SECRET, MANAGED_SECRET_EXCHANGE_CLIENT_SECRET, SECRET_SOURCE_EXTERNAL,
    SECRET_SOURCE_MANAGED,
};
use super::{
    invalid_field_value, missing_required_field, ENCRYPTION_SOURCE_INHERITED,
    ENCRYPTION_SOURCE_PROVIDER_OVERRIDE, PROVIDER_TYPE_API_KEY, PROVIDER_TYPE_OAUTH,
    REASON_INVALID_SECRET_REFERENCE,
};

/// The grant whose consent flow ends at one of the provider's session-binding
/// URLs, which is why that list is required with it (`GrantType`'s own values).
const GRANT_AUTHORIZATION_CODE: &str = "AUTHORIZATION_CODE";

/// `ClientAuthenticationMethod` for a client that sends no secret.
const CLIENT_AUTHENTICATION_NONE: &str = "NONE";

/// The method a client authentication configuration that named none uses:
/// "Optional: when omitted, the service defaults to CLIENT_SECRET_BASIC."
const DEFAULT_CLIENT_AUTHENTICATION_METHOD: &str = "CLIENT_SECRET_BASIC";

/// Why a configuration cannot be stored, as the modelled failure it is answered
/// with.
#[derive(Debug, Clone)]
pub enum ConfigurationRefusal {
    /// The configuration itself cannot be served: the modelled 400.
    Validation(ValidationException),
    /// A dependency the caller configured refused access: the modelled 403,
    /// whose `reason` says it was the dependency rather than this service.
    AccessDenied(AccessDeniedException),
    /// Secrets Manager did not answer, so the material could not be put where it
    /// belongs: the modelled 500. The detail is for the trace, never the caller.
    Unavailable(String),
}

/// What the pool a provider is created in contributes to that provider's stored
/// configuration: its encryption configuration, which a provider inherits unless
/// it overrides it, and the Identity Center instance it is associated with.
#[derive(Debug, Clone, Default)]
pub struct PoolContext {
    pub pool_id: String,
    pub encryption_configuration: Option<EncryptionConfiguration>,
    pub idc_instance_arn: Option<String>,
}

/// The provider type the configuration member a create set fixes: "The provider
/// type is determined by which member of `providerConfigurationInput` you set:
/// `oauthConfiguration` creates an `OAUTH` provider, `apiKeyConfiguration` an
/// `API_KEY` provider."
///
/// Read without resolving anything, so a create that only has to REPLAY an earlier
/// one can compare types without storing secret material again.
pub fn provider_type_of(input: &CredentialProviderConfigurationInput) -> &'static str {
    match input {
        CredentialProviderConfigurationInput::oauthConfiguration(_) => PROVIDER_TYPE_OAUTH,
        CredentialProviderConfigurationInput::apiKeyConfiguration(_) => PROVIDER_TYPE_API_KEY,
    }
}

/// The provider type and the stored configuration a create's
/// `providerConfigurationInput` resolves to.
///
/// Call it with NO state guard held: it awaits, because resolving a secret is a
/// call to Secrets Manager.
pub async fn resolve(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    pool: &PoolContext,
    provider_name: &str,
    input: CredentialProviderConfigurationInput,
) -> Result<(String, CredentialProviderConfigurationOutput), ConfigurationRefusal> {
    match input {
        CredentialProviderConfigurationInput::apiKeyConfiguration(api_key) => {
            let Some(secret_input) = api_key.api_key_secret_input else {
                return Err(ConfigurationRefusal::Validation(missing_required_field(
                    "providerConfigurationInput.apiKeyConfiguration.apiKeySecretInput",
                    "an API key provider is created with the API key material it holds",
                )));
            };
            let stored = resolve_api_key_secret(ctx, region, pool, provider_name, secret_input)
                .await?;
            Ok((
                PROVIDER_TYPE_API_KEY.to_string(),
                CredentialProviderConfigurationOutput::apiKeyConfiguration(
                    ApiKeyCredentialProviderConfigurationOutput {
                        api_key_secret_output: Some(stored),
                    },
                ),
            ))
        }
        CredentialProviderConfigurationInput::oauthConfiguration(oauth) => {
            let Some(allowed_grant_types) = oauth.allowed_grant_types else {
                return Err(ConfigurationRefusal::Validation(missing_required_field(
                    "providerConfigurationInput.oauthConfiguration.allowedGrantTypes",
                    "an OAuth provider is created with the grant types it is allowed to use",
                )));
            };
            let Some(vendor) = oauth.vendor_configuration_input else {
                return Err(ConfigurationRefusal::Validation(missing_required_field(
                    "providerConfigurationInput.oauthConfiguration.vendorConfigurationInput",
                    "an OAuth provider is created with the configuration of the authorization \
                     server it talks to",
                )));
            };
            if allowed_grant_types
                .iter()
                .any(|grant| grant == GRANT_AUTHORIZATION_CODE)
                && oauth.allowed_session_binding_urls.is_none()
            {
                return Err(ConfigurationRefusal::Validation(missing_required_field(
                    "providerConfigurationInput.oauthConfiguration.allowedSessionBindingUrls",
                    "a provider allowing the AUTHORIZATION_CODE grant is created with the return \
                     URLs it accepts at the end of a user consent flow",
                )));
            }
            let (encryption_configuration, encryption_source) =
                provider_encryption(pool, oauth.provider_encryption_configuration);
            let vendor_configuration_output =
                resolve_vendor(ctx, region, pool, provider_name, vendor).await?;
            Ok((
                PROVIDER_TYPE_OAUTH.to_string(),
                CredentialProviderConfigurationOutput::oauthConfiguration(
                    OAuthCredentialProviderConfigurationOutput {
                        allowed_grant_types,
                        vendor_configuration_output: Some(vendor_configuration_output),
                        encryption_configuration,
                        encryption_source,
                        // No Identity Center application is created for a pool, so
                        // none is reported for a provider of one.
                        identity_center_application_arn: None,
                        idc_instance_arn: pool.idc_instance_arn.clone(),
                        allowed_session_binding_urls: oauth.allowed_session_binding_urls,
                        // "Redirect URIs to register with the authorization server":
                        // nothing registers any, so a read reports none.
                        callback_urls: None,
                    },
                ),
            ))
        }
    }
}

/// Which key a provider's cached tokens are encrypted under, and whether that is
/// the pool's or the provider's own.
///
/// "A provider either uses its own customer-managed KMS key or inherits whatever
/// the parent pool uses", and `encryptionSource` says "whether
/// encryptionConfiguration comes from the pool or the provider override".
fn provider_encryption(
    pool: &PoolContext,
    override_configuration: Option<ProviderEncryptionConfiguration>,
) -> (Option<EncryptionConfiguration>, Option<String>) {
    match override_configuration {
        Some(ProviderEncryptionConfiguration::CustomerManaged(key)) => (
            Some(EncryptionConfiguration::CustomerManaged(key)),
            Some(ENCRYPTION_SOURCE_PROVIDER_OVERRIDE.to_string()),
        ),
        // An omitted override and an explicit `inheritFromPool` are the same
        // provider: one that uses whatever the pool uses.
        Some(ProviderEncryptionConfiguration::InheritFromPool(_)) | None => {
            let inherited = pool.encryption_configuration.clone();
            let source = inherited
                .is_some()
                .then(|| ENCRYPTION_SOURCE_INHERITED.to_string());
            (inherited, source)
        }
    }
}

/// Where the provider's API key ends up, and how a read reports it.
async fn resolve_api_key_secret(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    pool: &PoolContext,
    provider_name: &str,
    secret_input: ApiKeySecretInput,
) -> Result<ApiKeySecretOutput, ConfigurationRefusal> {
    match secret_input {
        ApiKeySecretInput::apiKey(material) => {
            let name = managed_secret_name(&pool.pool_id, provider_name, MANAGED_SECRET_API_KEY);
            let arn =
                store_managed_secret(ctx, region, &name, MANAGED_API_KEY_JSON_KEY, &material)
                    .await
                    .map_err(refused("apiKeyConfiguration.apiKeySecretInput.apiKey"))?;
            Ok(ApiKeySecretOutput {
                api_key_secret_arn: arn,
                api_key_secret_source: SECRET_SOURCE_MANAGED.to_string(),
                // The JSON layout of a secret the service manages is the service's
                // own, so there is no caller-supplied key to report.
                api_key_secret_json_key: None,
            })
        }
        ApiKeySecretInput::apiKeySecretReference(reference) => {
            let arn = referenced_secret_arn(ctx, region, &reference.secret_id)
                .await
                .map_err(refused(
                    "apiKeyConfiguration.apiKeySecretInput.apiKeySecretReference.secretId",
                ))?;
            Ok(ApiKeySecretOutput {
                api_key_secret_arn: arn,
                api_key_secret_source: SECRET_SOURCE_EXTERNAL.to_string(),
                api_key_secret_json_key: Some(reference.json_key),
            })
        }
    }
}

/// The vendor configuration as stored: the same vendor the create named, with the
/// client secrets it carried replaced by the ARNs of the secrets holding them.
async fn resolve_vendor(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    pool: &PoolContext,
    provider_name: &str,
    vendor: OAuthVendorConfigurationInput,
) -> Result<OAuthVendorConfigurationOutput, ConfigurationRefusal> {
    // Each arm maps one vendor's input to its output twin. A vendor's own tenant
    // value — a Cognito user pool, an Entra tenant, an Okta domain, a Salesforce
    // host — has no member in that output shape, so it is carried by none.
    Ok(match vendor {
        OAuthVendorConfigurationInput::githubConfiguration(vendor) => {
            OAuthVendorConfigurationOutput::githubConfiguration(GithubOAuthConfigurationOutput {
                oauth_discovery: None,
                client_authentication_configuration: resolve_client_authentication(
                    ctx,
                    region,
                    pool,
                    provider_name,
                    MANAGED_SECRET_CLIENT_SECRET,
                    vendor.client_authentication_configuration,
                )
                .await?,
            })
        }
        OAuthVendorConfigurationInput::googleConfiguration(vendor) => {
            OAuthVendorConfigurationOutput::googleConfiguration(GoogleOAuthConfigurationOutput {
                oauth_discovery: None,
                client_authentication_configuration: resolve_client_authentication(
                    ctx,
                    region,
                    pool,
                    provider_name,
                    MANAGED_SECRET_CLIENT_SECRET,
                    vendor.client_authentication_configuration,
                )
                .await?,
            })
        }
        OAuthVendorConfigurationInput::atlassianConfiguration(vendor) => {
            OAuthVendorConfigurationOutput::atlassianConfiguration(
                AtlassianOAuthConfigurationOutput {
                    oauth_discovery: None,
                    client_authentication_configuration: resolve_client_authentication(
                        ctx,
                        region,
                        pool,
                        provider_name,
                        MANAGED_SECRET_CLIENT_SECRET,
                        vendor.client_authentication_configuration,
                    )
                    .await?,
                },
            )
        }
        OAuthVendorConfigurationInput::slackConfiguration(vendor) => {
            OAuthVendorConfigurationOutput::slackConfiguration(SlackOAuthConfigurationOutput {
                oauth_discovery: None,
                client_authentication_configuration: resolve_client_authentication(
                    ctx,
                    region,
                    pool,
                    provider_name,
                    MANAGED_SECRET_CLIENT_SECRET,
                    vendor.client_authentication_configuration,
                )
                .await?,
            })
        }
        OAuthVendorConfigurationInput::linkedinConfiguration(vendor) => {
            OAuthVendorConfigurationOutput::linkedinConfiguration(
                LinkedinOAuthConfigurationOutput {
                    oauth_discovery: None,
                    client_authentication_configuration: resolve_client_authentication(
                        ctx,
                        region,
                        pool,
                        provider_name,
                        MANAGED_SECRET_CLIENT_SECRET,
                        vendor.client_authentication_configuration,
                    )
                    .await?,
                },
            )
        }
        OAuthVendorConfigurationInput::cognitoConfiguration(vendor) => {
            OAuthVendorConfigurationOutput::cognitoConfiguration(CognitoOAuthConfigurationOutput {
                oauth_discovery: None,
                client_authentication_configuration: resolve_client_authentication(
                    ctx,
                    region,
                    pool,
                    provider_name,
                    MANAGED_SECRET_CLIENT_SECRET,
                    vendor.client_authentication_configuration,
                )
                .await?,
                on_behalf_of_token_exchange_configuration: resolve_token_exchange(
                    ctx,
                    region,
                    pool,
                    provider_name,
                    vendor.on_behalf_of_token_exchange_configuration,
                )
                .await?,
            })
        }
        OAuthVendorConfigurationInput::microsoftConfiguration(vendor) => {
            OAuthVendorConfigurationOutput::microsoftConfiguration(
                MicrosoftOAuthConfigurationOutput {
                    oauth_discovery: None,
                    client_authentication_configuration: resolve_client_authentication(
                        ctx,
                        region,
                        pool,
                        provider_name,
                        MANAGED_SECRET_CLIENT_SECRET,
                        vendor.client_authentication_configuration,
                    )
                    .await?,
                    on_behalf_of_token_exchange_configuration: resolve_token_exchange(
                        ctx,
                        region,
                        pool,
                        provider_name,
                        vendor.on_behalf_of_token_exchange_configuration,
                    )
                    .await?,
                },
            )
        }
        OAuthVendorConfigurationInput::oktaConfiguration(vendor) => {
            OAuthVendorConfigurationOutput::oktaConfiguration(OktaOAuthConfigurationOutput {
                oauth_discovery: None,
                client_authentication_configuration: resolve_client_authentication(
                    ctx,
                    region,
                    pool,
                    provider_name,
                    MANAGED_SECRET_CLIENT_SECRET,
                    vendor.client_authentication_configuration,
                )
                .await?,
                on_behalf_of_token_exchange_configuration: resolve_token_exchange(
                    ctx,
                    region,
                    pool,
                    provider_name,
                    vendor.on_behalf_of_token_exchange_configuration,
                )
                .await?,
            })
        }
        OAuthVendorConfigurationInput::salesforceConfiguration(vendor) => {
            OAuthVendorConfigurationOutput::salesforceConfiguration(
                SalesforceOAuthConfigurationOutput {
                    oauth_discovery: None,
                    client_authentication_configuration: resolve_client_authentication(
                        ctx,
                        region,
                        pool,
                        provider_name,
                        MANAGED_SECRET_CLIENT_SECRET,
                        vendor.client_authentication_configuration,
                    )
                    .await?,
                    on_behalf_of_token_exchange_configuration: resolve_token_exchange(
                        ctx,
                        region,
                        pool,
                        provider_name,
                        vendor.on_behalf_of_token_exchange_configuration,
                    )
                    .await?,
                },
            )
        }
        OAuthVendorConfigurationInput::customConfiguration(vendor) => {
            OAuthVendorConfigurationOutput::customConfiguration(CustomOAuthConfigurationOutput {
                // The one vendor whose endpoints the caller states, so the one
                // whose discovery a read has to report.
                oauth_discovery: Some(vendor.oauth_discovery),
                client_authentication_configuration: resolve_client_authentication(
                    ctx,
                    region,
                    pool,
                    provider_name,
                    MANAGED_SECRET_CLIENT_SECRET,
                    vendor.client_authentication_configuration,
                )
                .await?,
                on_behalf_of_token_exchange_configuration: resolve_token_exchange(
                    ctx,
                    region,
                    pool,
                    provider_name,
                    vendor.on_behalf_of_token_exchange_configuration,
                )
                .await?,
            })
        }
    })
}

/// The client credentials as stored: the method and the client id as supplied, and
/// the secret as the ARN of the secret holding it.
///
/// `purpose` names which of a provider's clients this is, so the provider's own
/// client and the one its token exchange authenticates with keep separate secrets.
async fn resolve_client_authentication(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    pool: &PoolContext,
    provider_name: &str,
    purpose: &str,
    input: Option<ClientAuthenticationConfigurationInput>,
) -> Result<Option<ClientAuthenticationConfigurationOutput>, ConfigurationRefusal> {
    let Some(input) = input else {
        return Ok(None);
    };
    let method = input
        .client_authentication_method
        .unwrap_or_else(|| DEFAULT_CLIENT_AUTHENTICATION_METHOD.to_string());
    // "CLIENT_SECRET_BASIC and CLIENT_SECRET_POST both require a clientSecret":
    // a client that authenticates with a secret cannot be stored without one.
    if method != CLIENT_AUTHENTICATION_NONE && input.client_secret.is_none() {
        return Err(ConfigurationRefusal::Validation(missing_required_field(
            "clientAuthenticationConfiguration.clientSecret",
            &format!("a client authenticating with {method} is created with its client secret"),
        )));
    }
    let (client_secret_arn, client_secret_json_key, client_secret_source) = match input
        .client_secret
    {
        None => (None, None, None),
        Some(ClientSecretInput::clientSecret(material)) => {
            let name = managed_secret_name(&pool.pool_id, provider_name, purpose);
            let arn = store_managed_secret(
                ctx,
                region,
                &name,
                MANAGED_CLIENT_SECRET_JSON_KEY,
                &material,
            )
            .await
            .map_err(refused("clientAuthenticationConfiguration.clientSecret"))?;
            (Some(arn), None, Some(SECRET_SOURCE_MANAGED.to_string()))
        }
        Some(ClientSecretInput::clientSecretReference(reference)) => {
            let arn = referenced_secret_arn(ctx, region, &reference.secret_id)
                .await
                .map_err(refused(
                    "clientAuthenticationConfiguration.clientSecret.clientSecretReference.secretId",
                ))?;
            (
                Some(arn),
                Some(reference.json_key),
                Some(SECRET_SOURCE_EXTERNAL.to_string()),
            )
        }
    };
    Ok(Some(ClientAuthenticationConfigurationOutput {
        client_authentication_method: Some(method),
        client_id: Some(input.client_id),
        client_secret_arn,
        client_secret_json_key,
        client_secret_source,
    }))
}

/// The on-behalf-of token exchange configuration as stored.
async fn resolve_token_exchange(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    pool: &PoolContext,
    provider_name: &str,
    input: Option<OnBehalfOfTokenExchangeConfigurationInput>,
) -> Result<Option<OnBehalfOfTokenExchangeConfigurationOutput>, ConfigurationRefusal> {
    let Some(input) = input else {
        return Ok(None);
    };
    let requester = match input.token_exchange_requester_configuration {
        None => None,
        Some(TokenExchangeRequesterConfigurationInput::NoClient(_)) => Some(
            TokenExchangeRequesterConfigurationOutput::NoClient(
                NoTokenExchangeRequesterClientOutput {},
            ),
        ),
        Some(
            TokenExchangeRequesterConfigurationInput::RequesterClientAuthenticationConfiguration(
                client,
            ),
        ) => {
            let stored = resolve_client_authentication(
                ctx,
                region,
                pool,
                provider_name,
                MANAGED_SECRET_EXCHANGE_CLIENT_SECRET,
                Some(client),
            )
            .await?;
            stored.map(
                TokenExchangeRequesterConfigurationOutput::RequesterClientAuthenticationConfiguration,
            )
        }
    };
    Ok(Some(OnBehalfOfTokenExchangeConfigurationOutput {
        // The subject source is one shape for input and output, so it is stored as
        // the create stated it.
        subject_token_source: input.subject_token_source,
        token_exchange_actor_configuration: input.token_exchange_actor_configuration.map(|actor| {
            TokenExchangeActorConfigurationOutput {
                actor_token_content: actor.actor_token_content,
                actor_token_scopes: actor.actor_token_scopes,
            }
        }),
        token_exchange_requester_configuration: requester,
    }))
}

/// How a secret that cannot be stored or read refuses the create, for the member
/// `field` that named it.
fn refused(field: &str) -> impl Fn(SecretProblem) -> ConfigurationRefusal + '_ {
    move |problem| match problem {
        SecretProblem::Absent { secret_id } => {
            ConfigurationRefusal::Validation(invalid_secret_reference(
                field,
                &format!(
                    "{secret_id} names no secret in AWS Secrets Manager in this account and Region"
                ),
            ))
        }
        SecretProblem::Undecryptable { secret_id } => {
            // The secret exists and this service may not read it, which is a denial
            // reported by a dependency the caller configured rather than by this
            // service — exactly what `reason` distinguishes.
            ConfigurationRefusal::AccessDenied(AccessDeniedException {
                message: format!(
                    "The secret {secret_id} could not be decrypted. Check that this service may \
                     use the AWS KMS key the secret is encrypted with."
                ),
                reason: Some(SECRET_ACCESS_DENIED.to_string()),
            })
        }
        SecretProblem::Unavailable { detail } => ConfigurationRefusal::Unavailable(detail),
    }
}

/// `AccessDeniedReason` for a secret the caller configured that this service may
/// not read.
const SECRET_ACCESS_DENIED: &str = "SECRET_ACCESS_DENIED";

/// The `ValidationException` for a secret reference that cannot be resolved.
fn invalid_secret_reference(field: &str, detail: &str) -> ValidationException {
    let mut refusal = invalid_field_value(field, detail);
    refusal.reason = REASON_INVALID_SECRET_REFERENCE.to_string();
    refusal
}
