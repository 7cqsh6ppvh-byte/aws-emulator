// SPDX-License-Identifier: CC0-1.0

//! The OAuth half of a credential provider's configuration: the grant types and
//! session-binding URLs a provider allows, the authorization server it talks to,
//! the client it authenticates as, and its on-behalf-of token exchange.
//!
//! Hand-authored rather than rendered, for the reason `pool_types` gives: the
//! configuration tree reaches unions with `Unit`-valued members (a provider that
//! inherits its pool's encryption, an exchange that sends no client, a subject
//! taken from the caller's Identity Center session), which the stub generator
//! cannot type. Those unions live in `super::wire_unions`.
//!
//! Two things the OUTPUT shapes do not carry are worth stating where the types
//! are, because they are the model's own doing rather than a choice made here:
//!
//! * a vendor's tenant value — a Cognito user pool, an Entra tenant, an Okta
//!   domain, a Salesforce host — has no member in the matching output structure.
//!   AWS folds it into the endpoints it resolves for that vendor;
//! * `oauthDiscovery` reports "the endpoints the service resolved and is using",
//!   and this emulator contacts no authorization server and the model states no
//!   vendor's endpoints, so a read reports the discovery the caller SUPPLIED and
//!   resolves none of its own.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-credentialbrokercontrol-awstesseracontrolplane.json");

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#OAuthCredentialProviderConfigurationInput")]
#[derive(Debug, Clone)]
pub struct OAuthCredentialProviderConfigurationInput {
    pub allowed_grant_types: Option<Vec<String>>,
    pub vendor_configuration_input: Option<OAuthVendorConfigurationInput>,
    pub allowed_session_binding_urls: Option<Vec<String>>,
    pub provider_encryption_configuration: Option<ProviderEncryptionConfiguration>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#OAuthCredentialProviderConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct OAuthCredentialProviderConfigurationOutput {
    pub allowed_grant_types: Vec<String>,
    pub vendor_configuration_output: Option<OAuthVendorConfigurationOutput>,
    pub encryption_configuration: Option<EncryptionConfiguration>,
    pub encryption_source: Option<String>,
    pub identity_center_application_arn: Option<String>,
    pub idc_instance_arn: Option<String>,
    pub allowed_session_binding_urls: Option<Vec<String>>,
    pub callback_urls: Option<Vec<String>>,
}

/// Which authorization server a provider talks to, as a create supplies it. The
/// member that is set fixes the provider's vendor.
#[smithy_macros::smithy(union_for = "com.amazonaws.credentialbrokercontrol#OAuthVendorConfigurationInput")]
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum OAuthVendorConfigurationInput {
    githubConfiguration(GithubOAuthConfigurationInput),
    googleConfiguration(GoogleOAuthConfigurationInput),
    cognitoConfiguration(CognitoOAuthConfigurationInput),
    microsoftConfiguration(MicrosoftOAuthConfigurationInput),
    atlassianConfiguration(AtlassianOAuthConfigurationInput),
    oktaConfiguration(OktaOAuthConfigurationInput),
    slackConfiguration(SlackOAuthConfigurationInput),
    salesforceConfiguration(SalesforceOAuthConfigurationInput),
    linkedinConfiguration(LinkedinOAuthConfigurationInput),
    customConfiguration(CustomOAuthConfigurationInput),
}

/// The same vendor as stored, with client secrets reported as the ARNs of the
/// secrets holding them.
#[smithy_macros::smithy(union_for = "com.amazonaws.credentialbrokercontrol#OAuthVendorConfigurationOutput")]
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum OAuthVendorConfigurationOutput {
    githubConfiguration(GithubOAuthConfigurationOutput),
    googleConfiguration(GoogleOAuthConfigurationOutput),
    cognitoConfiguration(CognitoOAuthConfigurationOutput),
    microsoftConfiguration(MicrosoftOAuthConfigurationOutput),
    atlassianConfiguration(AtlassianOAuthConfigurationOutput),
    oktaConfiguration(OktaOAuthConfigurationOutput),
    slackConfiguration(SlackOAuthConfigurationOutput),
    salesforceConfiguration(SalesforceOAuthConfigurationOutput),
    linkedinConfiguration(LinkedinOAuthConfigurationOutput),
    customConfiguration(CustomOAuthConfigurationOutput),
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#GithubOAuthConfigurationInput")]
#[derive(Debug, Clone, Default)]
pub struct GithubOAuthConfigurationInput {
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#GithubOAuthConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct GithubOAuthConfigurationOutput {
    pub oauth_discovery: Option<OAuthDiscovery>,
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationOutput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#GoogleOAuthConfigurationInput")]
#[derive(Debug, Clone, Default)]
pub struct GoogleOAuthConfigurationInput {
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#GoogleOAuthConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct GoogleOAuthConfigurationOutput {
    pub oauth_discovery: Option<OAuthDiscovery>,
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationOutput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#CognitoOAuthConfigurationInput")]
#[derive(Debug, Clone)]
pub struct CognitoOAuthConfigurationInput {
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationInput>,
    pub user_pool_id: String,
    pub cognito_region: Option<String>,
    pub on_behalf_of_token_exchange_configuration:
        Option<OnBehalfOfTokenExchangeConfigurationInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#CognitoOAuthConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct CognitoOAuthConfigurationOutput {
    pub oauth_discovery: Option<OAuthDiscovery>,
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationOutput>,
    pub on_behalf_of_token_exchange_configuration:
        Option<OnBehalfOfTokenExchangeConfigurationOutput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#MicrosoftOAuthConfigurationInput")]
#[derive(Debug, Clone, Default)]
pub struct MicrosoftOAuthConfigurationInput {
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationInput>,
    pub tenant_id: Option<String>,
    pub on_behalf_of_token_exchange_configuration:
        Option<OnBehalfOfTokenExchangeConfigurationInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#MicrosoftOAuthConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct MicrosoftOAuthConfigurationOutput {
    pub oauth_discovery: Option<OAuthDiscovery>,
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationOutput>,
    pub on_behalf_of_token_exchange_configuration:
        Option<OnBehalfOfTokenExchangeConfigurationOutput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#AtlassianOAuthConfigurationInput")]
#[derive(Debug, Clone, Default)]
pub struct AtlassianOAuthConfigurationInput {
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#AtlassianOAuthConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct AtlassianOAuthConfigurationOutput {
    pub oauth_discovery: Option<OAuthDiscovery>,
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationOutput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#OktaOAuthConfigurationInput")]
#[derive(Debug, Clone)]
pub struct OktaOAuthConfigurationInput {
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationInput>,
    pub okta_domain: String,
    pub on_behalf_of_token_exchange_configuration:
        Option<OnBehalfOfTokenExchangeConfigurationInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#OktaOAuthConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct OktaOAuthConfigurationOutput {
    pub oauth_discovery: Option<OAuthDiscovery>,
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationOutput>,
    pub on_behalf_of_token_exchange_configuration:
        Option<OnBehalfOfTokenExchangeConfigurationOutput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#SlackOAuthConfigurationInput")]
#[derive(Debug, Clone, Default)]
pub struct SlackOAuthConfigurationInput {
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#SlackOAuthConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct SlackOAuthConfigurationOutput {
    pub oauth_discovery: Option<OAuthDiscovery>,
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationOutput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#SalesforceOAuthConfigurationInput")]
#[derive(Debug, Clone)]
pub struct SalesforceOAuthConfigurationInput {
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationInput>,
    pub instance_url: String,
    pub on_behalf_of_token_exchange_configuration:
        Option<OnBehalfOfTokenExchangeConfigurationInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#SalesforceOAuthConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct SalesforceOAuthConfigurationOutput {
    pub oauth_discovery: Option<OAuthDiscovery>,
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationOutput>,
    pub on_behalf_of_token_exchange_configuration:
        Option<OnBehalfOfTokenExchangeConfigurationOutput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#LinkedinOAuthConfigurationInput")]
#[derive(Debug, Clone, Default)]
pub struct LinkedinOAuthConfigurationInput {
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#LinkedinOAuthConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct LinkedinOAuthConfigurationOutput {
    pub oauth_discovery: Option<OAuthDiscovery>,
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationOutput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#CustomOAuthConfigurationInput")]
#[derive(Debug, Clone)]
pub struct CustomOAuthConfigurationInput {
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationInput>,
    pub oauth_discovery: OAuthDiscovery,
    pub on_behalf_of_token_exchange_configuration:
        Option<OnBehalfOfTokenExchangeConfigurationInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#CustomOAuthConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct CustomOAuthConfigurationOutput {
    pub oauth_discovery: Option<OAuthDiscovery>,
    pub client_authentication_configuration: Option<ClientAuthenticationConfigurationOutput>,
    pub on_behalf_of_token_exchange_configuration:
        Option<OnBehalfOfTokenExchangeConfigurationOutput>,
}

/// How the authorization server's endpoints are determined: a discovery document
/// to fetch, or the endpoints stated outright.
#[smithy_macros::smithy(union_for = "com.amazonaws.credentialbrokercontrol#OAuthDiscovery")]
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum OAuthDiscovery {
    discoveryUrl(String),
    authorizationServerMetadata(AuthorizationServerMetadata),
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#AuthorizationServerMetadata")]
#[derive(Debug, Clone, Default)]
pub struct AuthorizationServerMetadata {
    pub issuer: String,
    pub token_endpoint: String,
    pub authorization_endpoint: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#ClientAuthenticationConfigurationInput")]
#[derive(Debug, Clone)]
pub struct ClientAuthenticationConfigurationInput {
    pub client_authentication_method: Option<String>,
    pub client_id: String,
    pub client_secret: Option<ClientSecretInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#ClientAuthenticationConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct ClientAuthenticationConfigurationOutput {
    pub client_authentication_method: Option<String>,
    pub client_id: Option<String>,
    pub client_secret_arn: Option<String>,
    pub client_secret_json_key: Option<String>,
    pub client_secret_source: Option<String>,
}

/// How the client secret is supplied: the value, for the service to store in a
/// secret it owns, or a reference to a secret the caller owns.
#[smithy_macros::smithy(union_for = "com.amazonaws.credentialbrokercontrol#ClientSecretInput")]
#[derive(Debug, Clone)]
pub enum ClientSecretInput {
    clientSecret(String),
    clientSecretReference(SecretReference),
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#OnBehalfOfTokenExchangeConfigurationInput")]
#[derive(Debug, Clone)]
pub struct OnBehalfOfTokenExchangeConfigurationInput {
    pub subject_token_source: SubjectTokenSourceConfiguration,
    pub token_exchange_actor_configuration: Option<TokenExchangeActorConfigurationInput>,
    pub token_exchange_requester_configuration: Option<TokenExchangeRequesterConfigurationInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#OnBehalfOfTokenExchangeConfigurationOutput")]
#[derive(Debug, Clone)]
pub struct OnBehalfOfTokenExchangeConfigurationOutput {
    pub subject_token_source: SubjectTokenSourceConfiguration,
    pub token_exchange_actor_configuration: Option<TokenExchangeActorConfigurationOutput>,
    pub token_exchange_requester_configuration: Option<TokenExchangeRequesterConfigurationOutput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#TokenExchangeActorConfigurationInput")]
#[derive(Debug, Clone, Default)]
pub struct TokenExchangeActorConfigurationInput {
    pub actor_token_content: String,
    pub actor_token_scopes: Option<Vec<String>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#TokenExchangeActorConfigurationOutput")]
#[derive(Debug, Clone, Default)]
pub struct TokenExchangeActorConfigurationOutput {
    pub actor_token_content: String,
    pub actor_token_scopes: Option<Vec<String>>,
}

/// `SubjectTokenSourceConfiguration$credentialProviderSelf`'s value: "Selects this
/// provider's own stored end-user token as the exchange subject. Takes no
/// parameters."
#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#CredentialBrokerSelfSubjectTokenSource")]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CredentialBrokerSelfSubjectTokenSource {}
