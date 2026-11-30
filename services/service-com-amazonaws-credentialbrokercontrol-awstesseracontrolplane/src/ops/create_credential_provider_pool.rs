// SPDX-License-Identifier: CC0-1.0

//! @op CreateCredentialProviderPool
//!
//! Hand-authored: the stub generator declined this operation because its
//! `encryptionConfiguration` is a union with a `Unit`-valued member it cannot type
//! (`src/ops/SKIPPED_STUBS.md`). The shapes it takes and answers with live in
//! `super::types::pool_types`.
//!
//! # Modeled contract for `CreateCredentialProviderPool`
//!
//! "Creates a CredentialProviderPool. The customer provides the pool name; the
//! service generates the pool id and ARN." "Creation is asynchronous. The operation
//! returns the pool with a transitional `status`, and the pool reaches `READY` or
//! `FAILED` on its own; poll `GetCredentialProviderPool` to observe the transition."
//!
//! ## Input
//!
//! * `name` (PoolName, len 1..128, pattern `^[a-zA-Z0-9_.-]{1,128}$`) **required** —
//!   the pool's name, which must not be one the account already holds.
//! * `clientToken` (ClientToken, @idempotencyToken) — SDK-populated idempotency
//!   token for safe retries.
//! * `encryptionConfiguration` (EncryptionConfiguration) — how the pool's cached
//!   tokens are encrypted at rest.
//! * `identityCenterConfiguration` (IdentityCenterConfiguration) — the IAM Identity
//!   Center instance to associate with the pool.
//! * `tags` (TagMap, len 0..50).
//!
//! ## Output
//!
//! `credentialProviderPoolArn`, `credentialProviderPoolId`, `name` and `status` are
//! **required**; `encryptionConfiguration`, `identityCenterConfiguration`,
//! `identityCenterApplicationArn`, `createdAt` and `updatedAt` are reported as the
//! pool holds them.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403), `ConflictException` (HTTP 409),
//!   `InternalServerException` (HTTP 500), `ServiceQuotaExceededException`
//!   (HTTP 402), `ThrottlingException` (HTTP 429), `ValidationException` (HTTP 400).
//!
//! For the full text of any one item ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="operation",operation="CreateCredentialProviderPool",model_path="services/service-com-amazonaws-credentialbrokercontrol-awstesseracontrolplane/smithy-model/com-amazonaws-credentialbrokercontrol-awstesseracontrolplane.json")
//! ```

#[allow(unused_imports)]
use super::types::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-credentialbrokercontrol-awstesseracontrolplane.json");

#[smithy_macros::operation_error("com.amazonaws.credentialbrokercontrol#CreateCredentialProviderPool")]
#[derive(Debug)]
pub enum CreateCredentialProviderPoolErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ConflictException(ConflictException),
    InternalServerException(InternalServerException),
    ServiceQuotaExceededException(ServiceQuotaExceededException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it.
pub type CreateCredentialProviderPoolError =
    crate::scaffolded::Scaffolded<CreateCredentialProviderPoolErrorModeled>;

impl From<CreateCredentialProviderPoolErrorModeled> for CreateCredentialProviderPoolError {
    fn from(modeled: CreateCredentialProviderPoolErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `CreateCredentialProviderPool` operation.
pub struct CreateCredentialProviderPool<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> CreateCredentialProviderPool<Eng> {
    /// Construct the operation from the shared engine (the constructor seam).
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for CreateCredentialProviderPool<Eng>
{
    type Input = CreateCredentialProviderPoolInput;
    type Output = CreateCredentialProviderPoolOutput;
    type Error = CreateCredentialProviderPoolError;

    const NAME: &'static str = "CreateCredentialProviderPool";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema =
        super::types::CREATE_CREDENTIAL_PROVIDER_POOL_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema =
        super::types::CREATE_CREDENTIAL_PROVIDER_POOL_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 202u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(internal_server_error("the credential broker store is \
                unavailable on this engine"));
        };
        let region = crate::state::request_region(ctx.parts());
        let now = ::std::time::SystemTime::now();

        let mut store = state.lock();
        // Whatever the clock owed before this call is materialised first, so a name
        // whose pool has finished deleting is a free name.
        store.settle(now);
        let created = store.create_pool(
            &region,
            now,
            crate::state::NewPool {
                name: input.name,
                client_token: input.client_token,
                encryption_configuration: input.encryption_configuration,
                identity_center_configuration: input.identity_center_configuration,
                tags: input.tags.unwrap_or_default(),
            },
        );
        drop(store);

        match created {
            Ok(pool) => Ok(pool.create_output()),
            Err(refusal) => Err(match refusal.modelled(None) {
                crate::state::RefusedCreate::Conflict(conflict) => {
                    CreateCredentialProviderPoolErrorModeled::ConflictException(conflict).into()
                }
                crate::state::RefusedCreate::Validation(validation) => {
                    CreateCredentialProviderPoolErrorModeled::ValidationException(validation).into()
                }
                crate::state::RefusedCreate::Quota(quota) => {
                    CreateCredentialProviderPoolErrorModeled::ServiceQuotaExceededException(quota)
                        .into()
                }
            }),
        }
    }
}

/// A server-side failure this operation cannot serve through: the modelled 500.
///
/// `detail` says which internal step failed and goes to the log, never to the
/// caller.
fn internal_server_error(detail: &str) -> CreateCredentialProviderPoolError {
    ::tracing::error!(
        operation = "CreateCredentialProviderPool",
        detail = %detail,
        "failed to serve a credential provider pool create"
    );
    CreateCredentialProviderPoolErrorModeled::InternalServerException(InternalServerException {
        message: "An internal server error occurred. Retry the request.".to_string(),
        retry_after_seconds: None,
    })
    .into()
}
