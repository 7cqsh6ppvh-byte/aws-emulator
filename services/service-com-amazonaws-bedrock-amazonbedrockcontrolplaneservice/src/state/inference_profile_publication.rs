// SPDX-License-Identifier: CC0-1.0

//! PUBLISHING an application inference profile to the inference plane: the projection of a
//! stored profile onto the model that plane RESOLVES it to.
//!
//! WHY. Invoking an inference profile is a data-plane call — `Converse`, `ConverseStream`,
//! `InvokeModel` and `InvokeModelWithResponseStream` all take a profile's ARN as their
//! `modelId` — so the model a profile routes to has to be readable where inference runs.
//! The two planes keep ONE copy of that, in the inference plane's own store, exactly as the
//! guardrail revisions it applies are kept there ([`publish_guardrail_to_inference`]): this
//! service holds the profile RESOURCE (its name, description, tags, status, type and
//! instants), and what it writes across is the routing the profile IS.
//!
//! WHEN. On the create of a profile, so a profile a caller — or a CloudFormation stack
//! declaring `AWS::Bedrock::ApplicationInferenceProfile` — just created is one the next
//! invocation resolves, and the withdrawal on its delete: a profile that is gone routes
//! nothing.

use super::*;

/// Publish `profile` as the inference plane resolves it: the identity a `modelId` names it
/// by, the base model its `modelSource.copyFrom` names, and whether that source is a
/// cross-region profile.
///
/// Answers whether the inference plane's store was reached: an emulator assembled without
/// the Bedrock Runtime data plane resolves no profile, and this control plane's own record
/// of the profile is unaffected either way.
///
/// Call it with NO store of this service held, so two services' stores are never locked at
/// once.
pub fn publish_inference_profile_to_inference<Eng: Send + Sync + 'static>(
    engine: &Eng,
    profile: &InferenceProfileRecord,
) -> bool {
    let Some(model_id) = routed_model_id(profile) else {
        // A profile whose tracked model is no `foundation-model` ARN names no model this
        // plane could invoke, so nothing is published for it rather than an entry that
        // resolves to nothing.
        return false;
    };
    runtime_profiles::publish(
        engine,
        runtime_profiles::ApplicationInferenceProfile {
            arn: profile.arn.clone(),
            id: profile.id.clone(),
            model_id,
            routes_through_inference_profile: copies_a_system_defined_profile(&profile.source_arn),
        },
    )
}

/// Withdraw the profile `arn` names from the inference plane, which the delete of it does.
pub fn withdraw_inference_profile_from_inference<Eng: Send + Sync + 'static>(
    engine: &Eng,
    arn: &str,
) -> bool {
    runtime_profiles::withdraw(engine, arn)
}

/// The base model id a stored profile routes to: the model id of the `FoundationModelArn`
/// the profile's own `models` carries ([`foundation_model_arn`], which is how the create
/// derived that list from the `modelSource` it was given).
fn routed_model_id(profile: &InferenceProfileRecord) -> Option<String> {
    let model_arn = profile.models.first()?.model_arn.as_deref()?;
    let parsed = ::service_common::arn::parse_of(model_arn, ARN_NAMESPACE)?;
    let (resource_type, model_id) = parsed.resource.split_once('/')?;
    (resource_type == FOUNDATION_MODEL_RESOURCE_TYPE).then(|| model_id.to_string())
}

/// Whether a profile's `modelSource.copyFrom` named a SYSTEM-DEFINED (cross-region)
/// inference profile rather than a foundation model — the two forms that member's pattern
/// admits.
///
/// It is what decides the THROUGHPUT an invocation of the profile asks for: a profile copied
/// from a cross-region profile routes through that profile, while one copied from a
/// foundation-model ARN tracks that model's own on-demand invocations.
fn copies_a_system_defined_profile(source_arn: &str) -> bool {
    ::service_common::arn::parse_of(source_arn, ARN_NAMESPACE)
        .is_some_and(|arn| arn.resource_type() == INFERENCE_PROFILE_RESOURCE_TYPE)
}
