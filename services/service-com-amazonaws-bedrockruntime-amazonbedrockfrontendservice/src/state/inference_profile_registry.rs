// SPDX-License-Identifier: CC0-1.0

//! The APPLICATION inference profiles this data plane can invoke a model THROUGH, as the
//! Bedrock control plane published them.
//!
//! WHY THEY LIVE HERE. An inference profile is a CONTROL-plane resource, but invoking one
//! is a data-plane call: `Converse`, `ConverseStream`, `InvokeModel` and
//! `InvokeModelWithResponseStream` all take a profile's ARN as their `modelId`, so the
//! model a profile routes to has to be readable on the inference path. As with the
//! guardrail revisions this plane applies ([`super::guardrail_registry`]), the one home
//! for that projection is this service's own store: the engine keys state by type, the
//! control plane writes a profile here on the call that creates it and withdraws it on the
//! call that deletes it, and the two planes cannot drift into disagreeing about whether a
//! profile exists.
//!
//! WHAT AN ENTRY HOLDS. Only what RESOLUTION needs: the identity the request names the
//! profile by, the base model its `modelSource.copyFrom` names — which is the inventory key
//! the invocation is served from — and whether that source is a cross-region (system
//! defined) inference profile, which is what decides whether the invocation asks for
//! on-demand throughput of that model
//! ([`super::ComAmazonawsBedrockruntimeAmazonbedrockfrontendserviceState::resolve_model_for_invocation`]).
//! Everything else a profile carries — its name, description, tags, status, type and
//! timestamps — is the control plane's and stays there.
//!
//! HOW MANY ARE HELD. One entry per profile that plane holds, which its own per-account
//! profile quota bounds; [`MAX_PUBLISHED_PROFILES`] is this plane's own ceiling beside it,
//! so no publication can grow this store without limit even if that quota changes.

/// The ARN resource type an application inference profile carries, as the control plane's
/// `InferenceProfileArn` pattern spells it beside `inference-profile`
/// (`smithy_query(query="shape",shape="InferenceProfileArn",
/// model_path="services/service-com-amazonaws-bedrock-amazonbedrockcontrolplaneservice/\
/// smithy-model/com-amazonaws-bedrock-amazonbedrockcontrolplaneservice.json")`).
pub const APPLICATION_PROFILE_RESOURCE_TYPE: &str = "application-inference-profile";

/// The most application inference profiles this plane holds a resolution for.
///
/// The EMULATOR's bound, not an AWS quota: the control plane enforces its own per-account
/// profile quota ahead of every create, and this is the ceiling on what one publication can
/// add here regardless — a publication past it is refused, and that plane's own record of
/// the profile is unaffected.
pub const MAX_PUBLISHED_PROFILES: usize = 10_000;

/// One application inference profile, as this data plane resolves a `modelId` through it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationInferenceProfile {
    /// `inferenceProfileArn` — the identity a `modelId` names the profile by, as the
    /// control plane minted it.
    pub arn: String,
    /// `inferenceProfileId` — the resource half of that ARN.
    pub id: String,
    /// The base model id the profile's `modelSource.copyFrom` names: the inventory key an
    /// invocation addressed to this profile is served from.
    pub model_id: String,
    /// Whether `modelSource.copyFrom` named a system-defined (cross-region) inference
    /// profile rather than a foundation model.
    ///
    /// A profile copied from a cross-region profile routes through that profile, which is
    /// how a model that is offered for no on-demand invocation is invoked at all; one
    /// copied from a foundation-model ARN asks for on-demand throughput of that model, so
    /// it is refused exactly where the bare model id would be.
    pub routes_through_inference_profile: bool,
}

/// Publish `profile` as this plane resolves it, replacing whatever stood under its ARN.
///
/// The Bedrock CONTROL plane calls this on the create of an application inference profile,
/// so a profile a caller (or a CloudFormation stack) just created is one the next
/// invocation resolves. Answers whether the store was reached and the entry held: an
/// emulator assembled without this data plane resolves no profile, and the control plane's
/// own record is unaffected either way.
///
/// Call it with NO store of the calling service held, so two services' stores are never
/// locked at once.
pub fn publish<Eng: Send + Sync + 'static>(
    engine: &Eng,
    profile: ApplicationInferenceProfile,
) -> bool {
    let Some(state) = super::service_state(engine) else {
        return false;
    };
    let mut store = state.lock();
    let known = store.application_inference_profiles.contains_key(&profile.arn);
    if !known && store.application_inference_profiles.len() >= MAX_PUBLISHED_PROFILES {
        return false;
    }
    store
        .application_inference_profiles
        .insert(profile.arn.clone(), profile);
    true
}

/// Withdraw the profile `arn` names, which the control plane's delete of it does: a profile
/// that is gone routes nothing.
pub fn withdraw<Eng: Send + Sync + 'static>(engine: &Eng, arn: &str) -> bool {
    let Some(state) = super::service_state(engine) else {
        return false;
    };
    state.lock().application_inference_profiles.remove(arn);
    true
}

/// The profile `arn` names, or `None` where this plane holds none under it.
#[must_use]
pub fn resolve<Eng: Send + Sync + 'static>(
    engine: &Eng,
    arn: &str,
) -> Option<ApplicationInferenceProfile> {
    let state = super::service_state(engine)?;
    let store = state.lock();
    store.application_inference_profiles.get(arn).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a published profile is resolved by the ARN it was published under, and a
    /// withdrawn one is resolved by nothing.
    #[test]
    fn a_published_profile_is_resolved_by_its_arn() {
        let engine = ::std::sync::Arc::new(::engine::InMemoryEngine::new());
        let arn = "arn:aws:bedrock:us-east-1:000000000000:application-inference-profile/abc123";
        assert!(publish(
            &*engine,
            ApplicationInferenceProfile {
                arn: arn.to_string(),
                id: "abc123".to_string(),
                model_id: "amazon.nova-micro-v1:0".to_string(),
                routes_through_inference_profile: true,
            }
        ));

        // (case, identifier, resolves)
        let rows: [(&str, &str, bool); 3] = [
            ("the ARN it was published under", arn, true),
            ("the bare profile id", "abc123", false),
            (
                "another profile's ARN",
                "arn:aws:bedrock:us-east-1:000000000000:application-inference-profile/def456",
                false,
            ),
        ];
        for (case, identifier, expected) in rows {
            let actual = resolve(&*engine, identifier).is_some();
            assert_eq!(
                actual, expected,
                "case {case:?}: {identifier} expected resolved={expected}, got {actual}"
            );
        }

        assert!(withdraw(&*engine, arn));
        let actual = resolve(&*engine, arn);
        assert!(
            actual.is_none(),
            "case \"withdrawn\": a withdrawn profile resolves to nothing, got {actual:?}"
        );
    }
}
