// SPDX-License-Identifier: CC0-1.0

//! @op GetCredentialProvider
//!
//! Hand-authored for the reason `create_credential_provider` gives.
//!
//! # Modeled contract for `GetCredentialProvider`
//!
//! "Retrieves a CredentialProvider of any provider type. Credential material is
//! never returned: the response reports the ARN of the secret holding it."
//! `@readonly`.
//!
//! ## Input
//!
//! * `credentialProviderPoolIdentifier` (CredentialProviderPoolIdentifier)
//!   **required** — the parent pool, by ARN or by id.
//! * `credentialProviderIdentifier` (CredentialProviderIdentifier) **required** —
//!   "Accepts either the provider's ARN or its service-generated ID; both refer to
//!   the same provider."
//!
//! ## Output
//!
//! The persisted provider: `credentialProviderArn`, `credentialProviderId`,
//! `credentialProviderPoolId`, `name`, `providerType` and `status` **required**,
//! plus `providerConfiguration` ("Type-specific configuration. The member that is
//! set matches providerType"), `statusReason`, `createdAt` and `updatedAt`.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403), `InternalServerException` (HTTP 500),
//!   `ResourceNotFoundException` (HTTP 404), `ThrottlingException` (HTTP 429),
//!   `ValidationException` (HTTP 400).
//!
//! ```text
//! smithy_query(query="operation",operation="GetCredentialProvider",model_path="services/service-com-amazonaws-credentialbrokercontrol-awstesseracontrolplane/smithy-model/com-amazonaws-credentialbrokercontrol-awstesseracontrolplane.json")
//! ```

#[allow(unused_imports)]
use super::types::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-credentialbrokercontrol-awstesseracontrolplane.json");

#[smithy_macros::operation_error("com.amazonaws.credentialbrokercontrol#GetCredentialProvider")]
#[derive(Debug)]
pub enum GetCredentialProviderErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it.
pub type GetCredentialProviderError =
    crate::scaffolded::Scaffolded<GetCredentialProviderErrorModeled>;

impl From<GetCredentialProviderErrorModeled> for GetCredentialProviderError {
    fn from(modeled: GetCredentialProviderErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `GetCredentialProvider` operation.
pub struct GetCredentialProvider<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> GetCredentialProvider<Eng> {
    /// Construct the operation from the shared engine (the constructor seam).
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for GetCredentialProvider<Eng>
{
    type Input = GetCredentialProviderInput;
    type Output = GetCredentialProviderOutput;
    type Error = GetCredentialProviderError;

    const NAME: &'static str = "GetCredentialProvider";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema =
        super::types::GET_CREDENTIAL_PROVIDER_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema =
        super::types::GET_CREDENTIAL_PROVIDER_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let _ = ctx;
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(internal_server_error(
                "the credential broker store is unavailable on this engine",
            ));
        };

        let mut store = state.lock();
        // `@readonly`: the only write is materialising what the CLOCK already made
        // due, which is the `READY` this operation is polled for.
        store.settle(::std::time::SystemTime::now());
        // The pool is resolved first, so a pool that does not exist is reported as
        // the missing pool rather than as a missing provider.
        if store
            .pool_for_identifier(&input.credential_provider_pool_identifier)
            .is_none()
        {
            return Err(GetCredentialProviderErrorModeled::ResourceNotFoundException(
                crate::state::pool_not_found(&input.credential_provider_pool_identifier),
            )
            .into());
        }
        // A provider of ANOTHER pool resolves to nothing here, so it is reported
        // exactly as a provider nobody holds — the pool the identifier names is the
        // only place it is looked for.
        let Some(provider) = store.provider_for_identifiers(
            &input.credential_provider_pool_identifier,
            &input.credential_provider_identifier,
        ) else {
            return Err(GetCredentialProviderErrorModeled::ResourceNotFoundException(
                crate::state::provider_not_found(
                    &input.credential_provider_pool_identifier,
                    &input.credential_provider_identifier,
                ),
            )
            .into());
        };
        Ok(provider.get_output())
    }
}

/// A server-side failure this operation cannot serve through: the modelled 500.
fn internal_server_error(detail: &str) -> GetCredentialProviderError {
    ::tracing::error!(
        operation = "GetCredentialProvider",
        detail = %detail,
        "failed to serve a credential provider read"
    );
    GetCredentialProviderErrorModeled::InternalServerException(InternalServerException {
        message: "An internal server error occurred. Retry the request.".to_string(),
        retry_after_seconds: None,
    })
    .into()
}
