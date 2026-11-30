// SPDX-License-Identifier: CC0-1.0

//! @op CreateIngressPoint
//! Implemented: mints an `IngressPointId`, stores the ingress endpoint — its name, its type,
//! the rule set and traffic policy attached to it, its TLS policy, its network configuration,
//! how it authenticates a sender and its tags — in this service's state, and returns the
//! stored id. The endpoint reports `PROVISIONING` until that status falls due and `ACTIVE`
//! after; `GetIngressPoint` reads it all back. `ClientToken` (`@idempotencyToken`) makes a
//! retry return the id the first call minted; the same token presented with a different
//! request is refused with the modelled `ConflictException`.
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `CreateIngressPoint::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back:
//!
//! ```ignore
//!     let state = crate::state::service_state(&*self.engine)
//!         .ok_or(/* a modelled server error */)?;
//!     state.lock().your_field = /* ... */;
//! ```
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `CreateIngressPoint`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-mailmanager-mailmanagersvc/smithy-model/com-amazonaws-mailmanager-mailmanagersvc.json")
//! ```
//!
//! Provision a new ingress endpoint resource.
//!
//! ## Input
//!
//! * `ClientToken` (IdempotencyToken, len 1..128, @idempotencyToken) — A unique token that
//!   Amazon SES uses to recognize subsequent retries of the same request.
//! * `IngressPointConfiguration` (IngressPointConfiguration) — If you choose an Authenticated
//!   ingress endpoint, you must configure either an SMTP password or a secret ARN.
//! * `IngressPointName` (IngressPointName, len 3..63, pattern ^[A-Za-z0-9_\-]+$) **required**
//!   — A user friendly name for an ingress endpoint resource.
//! * `NetworkConfiguration` (NetworkConfiguration) — Specifies the network configuration for
//!   the ingress point. This allows you to create an IPv4-only, Dual-Stack, or PrivateLink
//!   type of ingress point. If not specified, the default network type is IPv4-only.
//! * `RuleSetId` (RuleSetId, len 1..100) **required** — The identifier of an existing rule
//!   set that you attach to an ingress endpoint resource.
//! * `Tags` (TagList, len 0..200) — The tags used to organize, track, or control access for
//!   the resource. For example, { "tags": {"key1":"value1", "key2":"value2"} }.
//! * `TlsPolicy` (TlsPolicy, one of: FIPS | OPTIONAL | REQUIRED) — The Transport Layer
//!   Security (TLS) policy for the ingress point. The FIPS value is only valid in US and
//!   Canada regions.
//! * `TrafficPolicyId` (TrafficPolicyId, len 1..100) **required** — The identifier of an
//!   existing traffic policy that you attach to an ingress endpoint resource.
//! * `Type` (IngressPointType, one of: AUTH | MTLS | OPEN) **required** — The type of the
//!   ingress endpoint to create.
//!
//! ## Output
//!
//! * `IngressPointId` (IngressPointId, len 1..100) **required** — The unique identifier for a
//!   previously created ingress endpoint.
//!
//! ## Errors
//!
//! * `ConflictException` (HTTP 409) — The request configuration has conflicts. For details,
//!   see the accompanying error message.
//! * `ServiceQuotaExceededException` (HTTP 402) — Occurs when an operation exceeds a
//!   predefined service quota or limit.
//! * `ValidationException` (HTTP 400) — The request validation has failed. For details, see
//!   the accompanying error message.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `CreateIngressPointError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-mailmanager-mailmanagersvc.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `CreateIngressPointError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.mailmanager#CreateIngressPoint")]
#[derive(Debug)]
pub enum CreateIngressPointErrorModeled {
    ConflictException(ConflictException),
    ServiceQuotaExceededException(ServiceQuotaExceededException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::create_ingress_point::CreateIngressPointError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type CreateIngressPointError = crate::scaffolded::Scaffolded<CreateIngressPointErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<CreateIngressPointErrorModeled> for CreateIngressPointError {
    fn from(modeled: CreateIngressPointErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `CreateIngressPoint` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct CreateIngressPoint<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> CreateIngressPoint<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for CreateIngressPoint<Eng>
{
    type Input = CreateIngressPointInput;
    type Output = CreateIngressPointOutput;
    type Error = CreateIngressPointError;

    const NAME: &'static str = "CreateIngressPoint";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::CREATE_INGRESS_POINT_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::CREATE_INGRESS_POINT_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            // Unreachable in this emulator: the service is always mounted on the shared
            // `InMemoryEngine`. Answered with the modelled `ValidationException` rather
            // than a 501, which would claim the operation is unwritten; this operation
            // models no retryable error, so the refusal says the request was not served.
            return Err(CreateIngressPointErrorModeled::ValidationException(
                ValidationException {
                    message: Some(crate::state::STORE_UNAVAILABLE.to_string()),
                },
            )
            .into());
        };

        let region = crate::state::request_region(ctx);
        let now = crate::state::now_millis();
        let mut store = state.lock();

        let fingerprint = crate::state::create_ingress_point_fingerprint(&input);

        // `ClientToken` is `@idempotencyToken`: a retry must observe the first call's
        // outcome rather than provision a second ingress endpoint, so the token is resolved
        // before anything is written. A token presented with a DIFFERENT request is not a
        // retry and is refused as the conflict it is, rather than being answered with the
        // endpoint the first request created.
        if let Some(recorded) = input
            .client_token
            .as_deref()
            .and_then(|token| store.ingress_point_idempotency.get(token))
        {
            if recorded.fingerprint == fingerprint {
                return Ok(CreateIngressPointOutput {
                    ingress_point_id: recorded.resource_id.clone(),
                });
            }
            return Err(CreateIngressPointErrorModeled::ConflictException(ConflictException {
                message: Some(format!(
                    "ClientToken was already used to create ingress point {} with different \
                     parameters.",
                    recorded.resource_id
                )),
            })
            .into());
        }

        // `RuleSetId` is "the identifier of an EXISTING rule set that you attach to an ingress
        // endpoint resource" and `TrafficPolicyId` is the same for a traffic policy, so a
        // create that names one this store does not hold attaches nothing and is refused
        // instead of persisting an endpoint whose rule set or policy resolves to nothing. This
        // operation models no `ResourceNotFoundException`, so the refusal is the modelled
        // `ValidationException`, carrying the sentence each resource kind states a miss in.
        if !store.rule_sets.contains_key(&input.rule_set_id) {
            return Err(CreateIngressPointErrorModeled::ValidationException(
                ValidationException {
                    message: Some(crate::state::rule_set_not_found_message(&input.rule_set_id)),
                },
            )
            .into());
        }
        if !store.traffic_policies.contains_key(&input.traffic_policy_id) {
            return Err(CreateIngressPointErrorModeled::ValidationException(
                ValidationException {
                    message: Some(crate::state::traffic_policy_not_found_message(
                        &input.traffic_policy_id,
                    )),
                },
            )
            .into());
        }

        // The authentication an `AUTH` endpoint cannot be created without: "If you choose an
        // Authenticated ingress endpoint, you must configure either an SMTP password or a
        // secret ARN" (`CreateIngressPointRequest$IngressPointConfiguration`). The message is
        // that documented requirement, which is what the request failed.
        let authenticates_senders = matches!(
            input.ingress_point_configuration,
            Some(IngressPointConfiguration::SmtpPassword(_))
                | Some(IngressPointConfiguration::SecretArn(_))
        );
        if input.r#type == crate::state::INGRESS_POINT_TYPE_AUTH && !authenticates_senders {
            return Err(CreateIngressPointErrorModeled::ValidationException(
                ValidationException {
                    message: Some(
                        "If you choose an Authenticated ingress endpoint, you must configure \
                         either an SMTP password or a secret ARN."
                            .to_string(),
                    ),
                },
            )
            .into());
        }

        // "The FIPS value is only valid in US and Canada regions"
        // (`CreateIngressPointRequest$TlsPolicy`): a FIPS endpoint asked for in any other
        // region is refused rather than created under a policy that region cannot serve. The
        // region is the one the request was signed for, and the US and Canada regions are
        // exactly those whose code names the `us` or `ca` geography, across every partition
        // (`us-east-1`, `us-gov-west-1`, `ca-central-1`).
        if input.tls_policy.as_deref() == Some(crate::state::TLS_POLICY_FIPS)
            && !is_us_or_canada_region(&region)
        {
            return Err(CreateIngressPointErrorModeled::ValidationException(
                ValidationException {
                    message: Some(
                        "The FIPS value is only valid in US and Canada regions.".to_string(),
                    ),
                },
            )
            .into());
        }

        // The per-account ingress-endpoint quota. Checked AFTER the idempotency lookup, so a
        // retry of a create that already succeeded is never refused by a quota it did not
        // consume, and BEFORE any insert, so a refused create stores nothing.
        if store.ingress_points.len() >= crate::state::MAX_INGRESS_POINTS {
            return Err(CreateIngressPointErrorModeled::ServiceQuotaExceededException(
                ServiceQuotaExceededException {
                    message: Some(format!(
                        "The maximum number of ingress points ({}) has been reached. Delete an \
                         ingress point before creating another.",
                        crate::state::MAX_INGRESS_POINTS
                    )),
                },
            )
            .into());
        }

        let auth = match input.ingress_point_configuration {
            // The password itself is not retained: it is `@sensitive` and nothing reports it
            // back, so the record keeps the version a read reports it under.
            Some(IngressPointConfiguration::SmtpPassword(_)) => {
                Some(crate::state::IngressPointAuthRecord::SmtpPassword {
                    version: crate::state::FIRST_SMTP_PASSWORD_VERSION,
                })
            }
            Some(IngressPointConfiguration::SecretArn(secret_arn)) => {
                Some(crate::state::IngressPointAuthRecord::SecretArn(secret_arn))
            }
            Some(IngressPointConfiguration::TlsAuthConfiguration(configuration)) => Some(
                crate::state::IngressPointAuthRecord::TlsAuthConfiguration(configuration),
            ),
            None => None,
        };

        let ingress_point_id = store.mint_ingress_point_id(now);
        let record = crate::state::IngressPointRecord {
            ingress_point_arn: crate::state::ingress_point_arn(&region, &ingress_point_id),
            ingress_point_id: ingress_point_id.clone(),
            ingress_point_name: input.ingress_point_name,
            ingress_point_type: input.r#type,
            rule_set_id: input.rule_set_id,
            traffic_policy_id: input.traffic_policy_id,
            tls_policy: input
                .tls_policy
                .unwrap_or_else(|| crate::state::DEFAULT_TLS_POLICY.to_string()),
            network_configuration: input
                .network_configuration
                .unwrap_or_else(crate::state::default_network_configuration),
            auth,
            created_at_millis: now,
            // A created ingress endpoint has never been updated, so its
            // `LastUpdatedTimestamp` is its creation instant.
            last_updated_at_millis: now,
            // Provisioning starts with this call, so the endpoint reports `PROVISIONING` to a
            // caller that reads it straight away and `ACTIVE` once that span has passed.
            active_at_millis: now.saturating_add(crate::state::INGRESS_POINT_PROVISIONING_MILLIS),
            tags: input.tags.unwrap_or_default(),
        };

        if let Some(token) = input.client_token {
            store.ingress_point_idempotency.insert(
                token,
                crate::state::IdempotentCreate {
                    resource_id: ingress_point_id.clone(),
                    fingerprint,
                },
            );
        }
        store
            .ingress_points
            .insert(ingress_point_id.clone(), record);

        Ok(CreateIngressPointOutput { ingress_point_id })
    }
}

/// Whether `region` names a region in the US or Canada geography, which is where the model
/// documents the `FIPS` `TlsPolicy` as valid.
///
/// An AWS region code opens with its geography, and the partition a region belongs to is
/// written after it (`us-east-1`, `us-gov-west-1`, `us-iso-east-1`, `ca-central-1`), so the
/// geography is the first segment of the code.
fn is_us_or_canada_region(region: &str) -> bool {
    matches!(region.split('-').next(), Some("us") | Some("ca"))
}
