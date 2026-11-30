// SPDX-License-Identifier: CC0-1.0

//! @op GetCredentialProviderPool
//!
//! Hand-authored for the reason `create_credential_provider_pool` gives.
//!
//! # Modeled contract for `GetCredentialProviderPool`
//!
//! "Retrieves a CredentialProviderPool by identifier. The response does not include
//! the pool's tags; call `ListTagsForResource` for those." `@readonly`.
//!
//! ## Input
//!
//! * `credentialProviderPoolIdentifier` (CredentialProviderPoolIdentifier, len
//!   1..256) **required** — "Accepts either the pool's ARN or its service-generated
//!   ID; both refer to the same pool."
//!
//! ## Output
//!
//! The persisted pool: `credentialProviderPoolArn`, `credentialProviderPoolId`,
//! `name` and `status` **required**, plus `encryptionConfiguration`,
//! `identityCenterConfiguration`, `identityCenterApplicationArn`, `statusReason`,
//! `createdAt` and `updatedAt`.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403), `InternalServerException` (HTTP 500),
//!   `ResourceNotFoundException` (HTTP 404) — "The requested resource does not
//!   exist… A resource that was deleted, or that is still being created, can also be
//!   reported this way", `ThrottlingException` (HTTP 429), `ValidationException`
//!   (HTTP 400).
//!
//! ```text
//! smithy_query(query="operation",operation="GetCredentialProviderPool",model_path="services/service-com-amazonaws-credentialbrokercontrol-awstesseracontrolplane/smithy-model/com-amazonaws-credentialbrokercontrol-awstesseracontrolplane.json")
//! ```

#[allow(unused_imports)]
use super::types::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-credentialbrokercontrol-awstesseracontrolplane.json");

#[smithy_macros::operation_error("com.amazonaws.credentialbrokercontrol#GetCredentialProviderPool")]
#[derive(Debug)]
pub enum GetCredentialProviderPoolErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it.
pub type GetCredentialProviderPoolError =
    crate::scaffolded::Scaffolded<GetCredentialProviderPoolErrorModeled>;

impl From<GetCredentialProviderPoolErrorModeled> for GetCredentialProviderPoolError {
    fn from(modeled: GetCredentialProviderPoolErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `GetCredentialProviderPool` operation.
pub struct GetCredentialProviderPool<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> GetCredentialProviderPool<Eng> {
    /// Construct the operation from the shared engine (the constructor seam).
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for GetCredentialProviderPool<Eng>
{
    type Input = GetCredentialProviderPoolInput;
    type Output = GetCredentialProviderPoolOutput;
    type Error = GetCredentialProviderPoolError;

    const NAME: &'static str = "GetCredentialProviderPool";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema =
        super::types::GET_CREDENTIAL_PROVIDER_POOL_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema =
        super::types::GET_CREDENTIAL_PROVIDER_POOL_OUTPUT_SCHEMA;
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
        // due — the `READY` a create is owed, and the removal an accepted delete is
        // owed — which is what a poller of this operation is told to watch for.
        // Nothing here depends on this call having been made.
        store.settle(::std::time::SystemTime::now());
        let Some(pool) = store.pool_for_identifier(&input.credential_provider_pool_identifier)
        else {
            return Err(GetCredentialProviderPoolErrorModeled::ResourceNotFoundException(
                crate::state::pool_not_found(&input.credential_provider_pool_identifier),
            )
            .into());
        };
        Ok(pool.get_output())
    }
}

/// A server-side failure this operation cannot serve through: the modelled 500.
fn internal_server_error(detail: &str) -> GetCredentialProviderPoolError {
    ::tracing::error!(
        operation = "GetCredentialProviderPool",
        detail = %detail,
        "failed to serve a credential provider pool read"
    );
    GetCredentialProviderPoolErrorModeled::InternalServerException(InternalServerException {
        message: "An internal server error occurred. Retry the request.".to_string(),
        retry_after_seconds: None,
    })
    .into()
}
