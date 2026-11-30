// SPDX-License-Identifier: CC0-1.0

//! The shapes of the `CredentialProvider` resource: the create and the read
//! envelopes, the configuration union that decides a provider's type, and the API
//! key configuration.
//!
//! Hand-authored rather than rendered, for the reason `pool_types` gives. The
//! OAuth half of the configuration lives in `super::oauth_configuration_types`.
//!
//! A union's Rust variant is named after the Smithy member it stands for, as the
//! attribute macro expects (`fileBatchJobIdentifier`-style), so the member a wire
//! document sets and the variant a handler matches cannot drift apart.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-credentialbrokercontrol-awstesseracontrolplane.json");

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#CreateCredentialProviderRequest")]
#[derive(Debug, Clone)]
pub struct CreateCredentialProviderInput {
    pub credential_provider_pool_identifier: String,
    pub name: String,
    pub client_token: Option<String>,
    pub provider_configuration_input: CredentialProviderConfigurationInput,
    pub tags: Option<std::collections::BTreeMap<String, String>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#CreateCredentialProviderResponse")]
#[derive(Debug, Clone, Default)]
pub struct CreateCredentialProviderOutput {
    pub credential_provider_arn: String,
    pub credential_provider_id: String,
    pub credential_provider_pool_id: String,
    pub name: String,
    pub provider_type: String,
    pub status: String,
    pub provider_configuration: Option<CredentialProviderConfigurationOutput>,
    pub status_reason: Option<String>,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub updated_at: Option<::aws_smithy_types::DateTime>,
    pub tags: Option<std::collections::BTreeMap<String, String>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#GetCredentialProviderRequest")]
#[derive(Debug, Clone, Default)]
pub struct GetCredentialProviderInput {
    pub credential_provider_pool_identifier: String,
    pub credential_provider_identifier: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#GetCredentialProviderResponse")]
#[derive(Debug, Clone, Default)]
pub struct GetCredentialProviderOutput {
    pub credential_provider_arn: String,
    pub credential_provider_id: String,
    pub credential_provider_pool_id: String,
    pub name: String,
    pub provider_type: String,
    pub status: String,
    pub provider_configuration: Option<CredentialProviderConfigurationOutput>,
    pub status_reason: Option<String>,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub updated_at: Option<::aws_smithy_types::DateTime>,
}

/// The configuration a create or an update supplies. The member that is set is
/// what fixes the provider's `providerType`.
#[smithy_macros::smithy(union_for = "com.amazonaws.credentialbrokercontrol#CredentialProviderConfigurationInput")]
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum CredentialProviderConfigurationInput {
    oauthConfiguration(OAuthCredentialProviderConfigurationInput),
    apiKeyConfiguration(ApiKeyCredentialProviderConfigurationInput),
}

/// The configuration as stored. The member that is set matches the provider's
/// `providerType`, and no secret value is ever in it.
#[smithy_macros::smithy(union_for = "com.amazonaws.credentialbrokercontrol#CredentialProviderConfigurationOutput")]
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum CredentialProviderConfigurationOutput {
    oauthConfiguration(OAuthCredentialProviderConfigurationOutput),
    apiKeyConfiguration(ApiKeyCredentialProviderConfigurationOutput),
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#ApiKeyCredentialProviderConfigurationInput")]
#[derive(Debug, Clone)]
pub struct ApiKeyCredentialProviderConfigurationInput {
    pub api_key_secret_input: Option<ApiKeySecretInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#ApiKeyCredentialProviderConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct ApiKeyCredentialProviderConfigurationOutput {
    pub api_key_secret_output: Option<ApiKeySecretOutput>,
}

/// How the provider's API key is supplied: the value, for the service to store in
/// a secret it owns, or a reference to a secret the caller owns.
#[smithy_macros::smithy(union_for = "com.amazonaws.credentialbrokercontrol#ApiKeySecretInput")]
#[derive(Debug, Clone)]
pub enum ApiKeySecretInput {
    apiKey(String),
    apiKeySecretReference(SecretReference),
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#ApiKeySecretOutput")]
#[derive(Debug, Clone, Default)]
pub struct ApiKeySecretOutput {
    pub api_key_secret_arn: String,
    pub api_key_secret_source: String,
    pub api_key_secret_json_key: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#SecretReference")]
#[derive(Debug, Clone, Default)]
pub struct SecretReference {
    pub secret_id: String,
    pub json_key: String,
}
