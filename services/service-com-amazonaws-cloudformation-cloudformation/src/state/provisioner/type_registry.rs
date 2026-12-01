// SPDX-License-Identifier: CC0-1.0

//! The catalogue entries of the Amazon Bedrock AgentCore family: which provisioner owns each
//! `AWS::BedrockAgentCore::*` resource type a template may declare, beside that family's own
//! type names.
//!
//! One file of [`super`]'s catalogue, reached from [`super::provisioner_for`] for every type
//! its own arms do not name, so adding a type of this family is a change to THIS file and the
//! arms it points at ([`super::bedrock_agentcore`], [`super::bedrock_agentcore_gateways`])
//! rather than to the module root. The names live here too because the registry of recognised
//! types, the return-value catalogue and the primary-identifier table each key an entry by
//! them, and a name and the arm that owns it belong together.

use super::*;

/// The Amazon Bedrock AgentCore resource types a template declares, each created in that
/// control plane by its own API. Every one of them is addressed by an identifier its create
/// MINTS — an `agentRuntimeId`, a `memoryId`, a `gatewayId`, a `targetId` beside its gateway,
/// a `codeInterpreterId` or a `browserId` — which is why
/// [`super::super::template::identity_is_service_assigned`] names all six.
///
/// (`AWS::BedrockAgentCore::WorkloadIdentity` is not here: the name IS its handle, so it is
/// the physical id the naming rules already compute, and its own arms live beside the rest of
/// that service's platform resources — [`super::BEDROCK_AGENTCORE_WORKLOAD_IDENTITY`].)
pub(in crate::state) const BEDROCK_AGENTCORE_RUNTIME: &str = "AWS::BedrockAgentCore::Runtime";
pub(in crate::state) const BEDROCK_AGENTCORE_MEMORY: &str = "AWS::BedrockAgentCore::Memory";
pub(in crate::state) const BEDROCK_AGENTCORE_GATEWAY: &str = "AWS::BedrockAgentCore::Gateway";
pub(in crate::state) const BEDROCK_AGENTCORE_GATEWAY_TARGET: &str =
    "AWS::BedrockAgentCore::GatewayTarget";
pub(in crate::state) const BEDROCK_AGENTCORE_CODE_INTERPRETER: &str =
    "AWS::BedrockAgentCore::CodeInterpreter";
pub(in crate::state) const BEDROCK_AGENTCORE_BROWSER: &str = "AWS::BedrockAgentCore::Browser";

/// The name the published CloudFormation registry gives a CUSTOMER-created browser of that
/// control plane: the sandbox a template declares is a custom one, which is the `-custom`
/// segment its ARN pattern admits and the segment this type's name carries. The same
/// `CreateBrowser`/`GetBrowser`/`DeleteBrowser` resource as [`BEDROCK_AGENTCORE_BROWSER`], so
/// it is the same arms, under the name a template declares it by.
pub(in crate::state) const BEDROCK_AGENTCORE_BROWSER_CUSTOM: &str =
    "AWS::BedrockAgentCore::BrowserCustom";

/// The rest of the family's resource types, each created in that control plane by its own API
/// and provisioned by [`super::bedrock_agentcore_estate`]'s arms.
pub(in crate::state) const BEDROCK_AGENTCORE_BROWSER_PROFILE: &str =
    "AWS::BedrockAgentCore::BrowserProfile";
pub(in crate::state) const BEDROCK_AGENTCORE_CONFIGURATION_BUNDLE: &str =
    "AWS::BedrockAgentCore::ConfigurationBundle";
pub(in crate::state) const BEDROCK_AGENTCORE_CONSENT_PORTAL: &str =
    "AWS::BedrockAgentCore::ConsentPortal";
pub(in crate::state) const BEDROCK_AGENTCORE_DATASET: &str = "AWS::BedrockAgentCore::Dataset";
pub(in crate::state) const BEDROCK_AGENTCORE_EVALUATOR: &str =
    "AWS::BedrockAgentCore::Evaluator";
pub(in crate::state) const BEDROCK_AGENTCORE_GATEWAY_RATE_LIMIT: &str =
    "AWS::BedrockAgentCore::GatewayRateLimit";
pub(in crate::state) const BEDROCK_AGENTCORE_GATEWAY_RULE: &str =
    "AWS::BedrockAgentCore::GatewayRule";
pub(in crate::state) const BEDROCK_AGENTCORE_OAUTH2_CREDENTIAL_PROVIDER: &str =
    "AWS::BedrockAgentCore::OAuth2CredentialProvider";
pub(in crate::state) const BEDROCK_AGENTCORE_ONLINE_EVALUATION_CONFIG: &str =
    "AWS::BedrockAgentCore::OnlineEvaluationConfig";
pub(in crate::state) const BEDROCK_AGENTCORE_POLICY: &str = "AWS::BedrockAgentCore::Policy";
pub(in crate::state) const BEDROCK_AGENTCORE_POLICY_ENGINE: &str =
    "AWS::BedrockAgentCore::PolicyEngine";
pub(in crate::state) const BEDROCK_AGENTCORE_RESOURCE_POLICY: &str =
    "AWS::BedrockAgentCore::ResourcePolicy";
pub(in crate::state) const BEDROCK_AGENTCORE_RUNTIME_ENDPOINT: &str =
    "AWS::BedrockAgentCore::RuntimeEndpoint";

/// Which resource of the rest of that estate `resource_type` is, or `None` for a type that is
/// not one of them.
///
/// The ONE reading of those names, so the registry of recognised types, the return-value
/// catalogue, the primary-identifier table and the provisioning arms cannot disagree about
/// which type is which resource.
pub(in crate::state) fn agentcore_estate_resource_of(
    resource_type: &str,
) -> Option<bedrock_agentcore_estate::Resource> {
    use bedrock_agentcore_estate::Resource;
    let resource = match resource_type {
        BEDROCK_AGENTCORE_BROWSER_PROFILE => Resource::BrowserProfile,
        BEDROCK_AGENTCORE_CONFIGURATION_BUNDLE => Resource::ConfigurationBundle,
        BEDROCK_AGENTCORE_CONSENT_PORTAL => Resource::ConsentPortal,
        BEDROCK_AGENTCORE_DATASET => Resource::Dataset,
        BEDROCK_AGENTCORE_EVALUATOR => Resource::Evaluator,
        BEDROCK_AGENTCORE_GATEWAY_RATE_LIMIT => Resource::GatewayRateLimit,
        BEDROCK_AGENTCORE_GATEWAY_RULE => Resource::GatewayRule,
        BEDROCK_AGENTCORE_OAUTH2_CREDENTIAL_PROVIDER => Resource::Oauth2CredentialProvider,
        BEDROCK_AGENTCORE_ONLINE_EVALUATION_CONFIG => Resource::OnlineEvaluationConfig,
        BEDROCK_AGENTCORE_POLICY => Resource::Policy,
        BEDROCK_AGENTCORE_POLICY_ENGINE => Resource::PolicyEngine,
        BEDROCK_AGENTCORE_RESOURCE_POLICY => Resource::AttachedPolicy,
        BEDROCK_AGENTCORE_RUNTIME_ENDPOINT => Resource::RuntimeEndpoint,
        _ => return None,
    };
    Some(resource)
}

/// Every `AWS::BedrockAgentCore::*` resource type a template may declare, in one list: the
/// catalogue of recognised types ([`crate::state::resource_types`]) and the catalogue of the
/// types this emulator publishes return values for
/// ([`crate::state::template::IMPLEMENTED_RESOURCE_TYPES`]) are each checked against it, so a
/// type this file registers is recognised at submit AND provisioned.
#[cfg(test)]
const EVERY_BEDROCK_AGENTCORE_TYPE: &[&str] = &[
    BEDROCK_AGENTCORE_BROWSER,
    BEDROCK_AGENTCORE_BROWSER_CUSTOM,
    BEDROCK_AGENTCORE_BROWSER_PROFILE,
    BEDROCK_AGENTCORE_CODE_INTERPRETER,
    BEDROCK_AGENTCORE_CONFIGURATION_BUNDLE,
    BEDROCK_AGENTCORE_CONSENT_PORTAL,
    BEDROCK_AGENTCORE_DATASET,
    BEDROCK_AGENTCORE_EVALUATOR,
    BEDROCK_AGENTCORE_GATEWAY,
    BEDROCK_AGENTCORE_GATEWAY_RATE_LIMIT,
    BEDROCK_AGENTCORE_GATEWAY_RULE,
    BEDROCK_AGENTCORE_GATEWAY_TARGET,
    BEDROCK_AGENTCORE_MEMORY,
    BEDROCK_AGENTCORE_OAUTH2_CREDENTIAL_PROVIDER,
    BEDROCK_AGENTCORE_ONLINE_EVALUATION_CONFIG,
    BEDROCK_AGENTCORE_POLICY,
    BEDROCK_AGENTCORE_POLICY_ENGINE,
    BEDROCK_AGENTCORE_RESOURCE_POLICY,
    BEDROCK_AGENTCORE_RUNTIME,
    BEDROCK_AGENTCORE_RUNTIME_ENDPOINT,
    super::BEDROCK_AGENTCORE_WORKLOAD_IDENTITY,
];

/// The provisioner that owns one `AWS::BedrockAgentCore::*` resource type, or `None` for a
/// type that is not one of this family's — which is what leaves every other type to the
/// answer [`super::provisioner_for`] already gave it.
///
/// Each sandbox value names which of the two sandbox types it is, and each estate value which
/// of the rest of the family it is, so the one pair of arms serves both sandboxes and one set
/// of arms serves the estate; the catalogue still lists every provisioned type here.
pub(super) fn agentcore_provisioner_for(resource_type: &str) -> Option<Provisioner> {
    match resource_type {
        BEDROCK_AGENTCORE_RUNTIME => Some(Provisioner::BedrockAgentCoreRuntime),
        BEDROCK_AGENTCORE_MEMORY => Some(Provisioner::BedrockAgentCoreMemory),
        BEDROCK_AGENTCORE_GATEWAY => Some(Provisioner::BedrockAgentCoreGateway),
        BEDROCK_AGENTCORE_GATEWAY_TARGET => Some(Provisioner::BedrockAgentCoreGatewayTarget),
        BEDROCK_AGENTCORE_CODE_INTERPRETER => Some(Provisioner::BedrockAgentCoreSandbox(
            bedrock_agentcore_gateways::Sandbox::CodeInterpreter,
        )),
        BEDROCK_AGENTCORE_BROWSER | BEDROCK_AGENTCORE_BROWSER_CUSTOM => {
            Some(Provisioner::BedrockAgentCoreSandbox(
                bedrock_agentcore_gateways::Sandbox::Browser,
            ))
        }
        other => agentcore_estate_resource_of(other).map(Provisioner::BedrockAgentCoreEstate),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A type this family registers is a type a template may DECLARE: a registered type the
    /// catalogue of recognised types does not carry would be refused at submit with
    /// "Unrecognized resource types", so no stack could ever reach the arms that provision
    /// it.
    #[test]
    fn every_registered_type_is_recognized() {
        for resource_type in EVERY_BEDROCK_AGENTCORE_TYPE {
            assert!(
                crate::state::resource_types::is_recognized(resource_type),
                "case {resource_type:?}: expected the catalogue of recognised types to carry \
                 it, it does not"
            );
        }
    }

    /// And it is a type something PROVISIONS: a recognised type with no provisioner would
    /// deploy as declared-only, and a client that deployed it would read nothing back from
    /// the control plane that is supposed to own it.
    #[test]
    fn every_registered_type_has_a_provisioner() {
        for resource_type in EVERY_BEDROCK_AGENTCORE_TYPE {
            assert!(
                crate::state::provisioner::provisioner_for(resource_type).is_some(),
                "case {resource_type:?}: expected a provisioner, got none"
            );
        }
    }
}
