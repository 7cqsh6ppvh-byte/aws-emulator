// SPDX-License-Identifier: CC0-1.0

//! The shapes of the `CredentialProviderPool` resource: the create and the read
//! envelopes, and the configurations they carry.
//!
//! Hand-authored rather than rendered: the stub generator declined every
//! operation of this resource because `EncryptionConfiguration` is a union with a
//! `Unit`-valued member, which it cannot type. That union lives in
//! `super::wire_unions`; everything here is an ordinary structure the attribute
//! macro checks against the model.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-credentialbrokercontrol-awstesseracontrolplane.json");

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#CreateCredentialProviderPoolRequest")]
#[derive(Debug, Clone, Default)]
pub struct CreateCredentialProviderPoolInput {
    pub name: String,
    pub client_token: Option<String>,
    pub encryption_configuration: Option<EncryptionConfiguration>,
    pub identity_center_configuration: Option<IdentityCenterConfiguration>,
    pub tags: Option<std::collections::BTreeMap<String, String>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#CreateCredentialProviderPoolResponse")]
#[derive(Debug, Clone, Default)]
pub struct CreateCredentialProviderPoolOutput {
    pub credential_provider_pool_arn: String,
    pub credential_provider_pool_id: String,
    pub name: String,
    pub status: String,
    pub encryption_configuration: Option<EncryptionConfiguration>,
    pub identity_center_configuration: Option<IdentityCenterConfiguration>,
    pub identity_center_application_arn: Option<String>,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub updated_at: Option<::aws_smithy_types::DateTime>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#GetCredentialProviderPoolRequest")]
#[derive(Debug, Clone, Default)]
pub struct GetCredentialProviderPoolInput {
    pub credential_provider_pool_identifier: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#GetCredentialProviderPoolResponse")]
#[derive(Debug, Clone, Default)]
pub struct GetCredentialProviderPoolOutput {
    pub credential_provider_pool_arn: String,
    pub credential_provider_pool_id: String,
    pub name: String,
    pub status: String,
    pub encryption_configuration: Option<EncryptionConfiguration>,
    pub identity_center_configuration: Option<IdentityCenterConfiguration>,
    pub identity_center_application_arn: Option<String>,
    pub status_reason: Option<String>,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub updated_at: Option<::aws_smithy_types::DateTime>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#IdentityCenterConfiguration")]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IdentityCenterConfiguration {
    pub idc_instance_arn: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.credentialbrokercontrol#CustomerManagedEncryption")]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomerManagedEncryption {
    pub kms_key_identifier: String,
}
