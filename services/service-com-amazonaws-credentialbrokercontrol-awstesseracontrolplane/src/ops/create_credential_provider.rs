// SPDX-License-Identifier: CC0-1.0

//! @op CreateCredentialProvider
//!
//! Hand-authored: the stub generator declined this operation because its
//! configuration tree reaches unions with `Unit`-valued members it cannot type
//! (`src/ops/SKIPPED_STUBS.md`). The shapes live in `super::types::provider_types`
//! and `super::types::oauth_configuration_types`; the rules the configuration has
//! to satisfy, and the stored form a read reports, live in
//! `crate::state::provider_configuration`.
//!
//! # Modeled contract for `CreateCredentialProvider`
//!
//! "Creates a CredentialProvider under a parent CredentialProviderPool. The
//! provider type is determined by which member of `providerConfigurationInput` you
//! set: `oauthConfiguration` creates an `OAUTH` provider, `apiKeyConfiguration` an
//! `API_KEY` provider. Set exactly one." Creation is asynchronous: the provider is
//! returned with a transitional `status` and reaches `READY` on its own.
//!
//! ## Input
//!
//! * `credentialProviderPoolIdentifier` (CredentialProviderPoolIdentifier)
//!   **required** — the parent pool, by ARN or by id.
//! * `name` (ProviderName) **required** — "Must be unique among the providers that
//!   currently exist in the same pool."
//! * `clientToken` (ClientToken, @idempotencyToken).
//! * `providerConfigurationInput` (CredentialProviderConfigurationInput)
//!   **required** — "Type-specific input configuration. Exactly one member must be
//!   set."
//! * `tags` (TagMap, len 0..50).
//!
//! ## Output
//!
//! `credentialProviderArn`, `credentialProviderId`, `credentialProviderPoolId`,
//! `name`, `providerType` and `status` are **required**; `providerConfiguration`
//! ("Type-specific resolved configuration with redacted secrets"), `statusReason`,
//! `createdAt`, `updatedAt` and `tags` are reported as the provider holds them.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — "a resource the request depends on refused
//!   access… such as a customer-owned secret"; `ConflictException` (HTTP 409);
//!   `InternalServerException` (HTTP 500); `ResourceNotFoundException` (HTTP 404);
//!   `ServiceQuotaExceededException` (HTTP 402); `ThrottlingException` (HTTP 429);
//!   `ValidationException` (HTTP 400).
//!
//! ```text
//! smithy_query(query="operation",operation="CreateCredentialProvider",model_path="services/service-com-amazonaws-credentialbrokercontrol-awstesseracontrolplane/smithy-model/com-amazonaws-credentialbrokercontrol-awstesseracontrolplane.json")
//! ```

#[allow(unused_imports)]
use super::types::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-credentialbrokercontrol-awstesseracontrolplane.json");

#[smithy_macros::operation_error("com.amazonaws.credentialbrokercontrol#CreateCredentialProvider")]
#[derive(Debug)]
pub enum CreateCredentialProviderErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ConflictException(ConflictException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ServiceQuotaExceededException(ServiceQuotaExceededException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it.
pub type CreateCredentialProviderError =
    crate::scaffolded::Scaffolded<CreateCredentialProviderErrorModeled>;

impl From<CreateCredentialProviderErrorModeled> for CreateCredentialProviderError {
    fn from(modeled: CreateCredentialProviderErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `CreateCredentialProvider` operation.
pub struct CreateCredentialProvider<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> CreateCredentialProvider<Eng> {
    /// Construct the operation from the shared engine (the constructor seam).
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for CreateCredentialProvider<Eng>
{
    type Input = CreateCredentialProviderInput;
    type Output = CreateCredentialProviderOutput;
    type Error = CreateCredentialProviderError;

    const NAME: &'static str = "CreateCredentialProvider";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema =
        super::types::CREATE_CREDENTIAL_PROVIDER_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema =
        super::types::CREATE_CREDENTIAL_PROVIDER_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 202u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(internal_server_error(
                "the credential broker store is unavailable on this engine",
            ));
        };
        let region = crate::state::request_region(ctx.parts());
        let now = ::std::time::SystemTime::now();
        let provider_type = crate::state::provider_configuration::provider_type_of(
            &input.provider_configuration_input,
        );
        let tags = input.tags.clone().unwrap_or_default();

        // What the parent pool contributes, read under the guard and carried out of
        // it: the configuration is resolved against Secrets Manager, which awaits,
        // so no guard may be held across it.
        let pool_context = {
            let mut store = state.lock();
            store.settle(now);
            let Some(pool) =
                store.pool_for_identifier(&input.credential_provider_pool_identifier)
            else {
                return Err(CreateCredentialProviderErrorModeled::ResourceNotFoundException(
                    crate::state::pool_not_found(&input.credential_provider_pool_identifier),
                )
                .into());
            };
            // A pool that is being deleted takes no new provider: the request
            // conflicts with the pool's current state, and nothing is changed.
            if pool.status == crate::state::STATUS_DELETING {
                return Err(CreateCredentialProviderErrorModeled::ConflictException(
                    crate::state::pool_state_conflict(&pool.id, &pool.status),
                )
                .into());
            }
            // An idempotent retry is answered from the store BEFORE any secret
            // material is written, so a retry writes nothing a second time.
            if let Some(client_token) = input.client_token.as_deref() {
                if let Some(held) = store.provider_for_client_token(&pool.id, client_token) {
                    return if held.name == input.name && held.provider_type == provider_type {
                        Ok(held.create_output())
                    } else {
                        Err(CreateCredentialProviderErrorModeled::ValidationException(
                            crate::state::idempotent_parameter_mismatch(client_token),
                        )
                        .into())
                    };
                }
            }
            // A name the pool already holds is refused before anything is written,
            // for the same reason.
            if let Some(held) = pool.provider_named(&input.name) {
                return Err(CreateCredentialProviderErrorModeled::ConflictException(
                    crate::state::provider_name_taken(&input.name, &pool.id, &held.id),
                )
                .into());
            }
            // So is a pool already holding as many providers as it may: a refused
            // create must leave no secret behind it either.
            if pool.providers.len() >= crate::state::PROVIDERS_PER_POOL_QUOTA {
                return Err(
                    CreateCredentialProviderErrorModeled::ServiceQuotaExceededException(
                        crate::state::quota_exceeded(
                            crate::state::PROVIDER_ARN_TYPE,
                            crate::state::PROVIDERS_PER_POOL_QUOTA,
                        ),
                    )
                    .into(),
                );
            }
            crate::state::provider_configuration::PoolContext {
                pool_id: pool.id.clone(),
                encryption_configuration: pool.encryption_configuration.clone(),
                idc_instance_arn: pool
                    .identity_center_configuration
                    .as_ref()
                    .map(|configuration| configuration.idc_instance_arn.clone()),
            }
        };

        let (provider_type, provider_configuration) =
            crate::state::provider_configuration::resolve(
                ctx,
                &region,
                &pool_context,
                &input.name,
                input.provider_configuration_input,
            )
            .await
            .map_err(refused_configuration)?;

        let mut store = state.lock();
        let created = store.create_provider(
            &region,
            now,
            &pool_context.pool_id,
            crate::state::NewProvider {
                name: input.name,
                client_token: input.client_token,
                provider_type,
                provider_configuration,
                tags,
            },
        );
        drop(store);

        match created {
            Ok(provider) => Ok(provider.create_output()),
            Err(refusal) => Err(match refusal.modelled(Some(&pool_context.pool_id)) {
                crate::state::RefusedCreate::Conflict(conflict) => {
                    CreateCredentialProviderErrorModeled::ConflictException(conflict).into()
                }
                crate::state::RefusedCreate::Validation(validation) => {
                    CreateCredentialProviderErrorModeled::ValidationException(validation).into()
                }
                crate::state::RefusedCreate::Quota(quota) => {
                    CreateCredentialProviderErrorModeled::ServiceQuotaExceededException(quota)
                        .into()
                }
            }),
        }
    }
}

/// How a configuration that cannot be stored refuses the create.
fn refused_configuration(
    refusal: crate::state::provider_configuration::ConfigurationRefusal,
) -> CreateCredentialProviderError {
    use crate::state::provider_configuration::ConfigurationRefusal;
    match refusal {
        ConfigurationRefusal::Validation(validation) => {
            CreateCredentialProviderErrorModeled::ValidationException(validation).into()
        }
        ConfigurationRefusal::AccessDenied(denied) => {
            CreateCredentialProviderErrorModeled::AccessDeniedException(denied).into()
        }
        ConfigurationRefusal::Unavailable(detail) => internal_server_error(&detail),
    }
}

/// A server-side failure this operation cannot serve through: the modelled 500.
fn internal_server_error(detail: &str) -> CreateCredentialProviderError {
    ::tracing::error!(
        operation = "CreateCredentialProvider",
        detail = %detail,
        "failed to serve a credential provider create"
    );
    CreateCredentialProviderErrorModeled::InternalServerException(InternalServerException {
        message: "An internal server error occurred. Retry the request.".to_string(),
        retry_after_seconds: None,
    })
    .into()
}
