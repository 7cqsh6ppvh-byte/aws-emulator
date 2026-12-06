// SPDX-License-Identifier: CC0-1.0

//! What `Ref` returns for one of the rest of the Amazon Bedrock AgentCore ESTATE and what
//! `Fn::GetAtt` reads off it — one concern of [`super`], carried here so that family's rows
//! live together.
//!
//! Source for each row: the AgentCore control-plane model, whose creates publish the members
//! a CloudFormation resource of that type returns and whose `@pattern`s fix the form of each
//! identifier and ARN. `Ref` returns the type's primary identifier — for every type of this
//! family whose create answers an ARN of the resource ITSELF, that ARN, which carries each
//! label the resource's own calls bind, the resource it lives under among them; for the two
//! that publish no ARN of their own (a gateway's rate limit and its rule), the PAIR of the
//! gateway and the resource's own id — and `Fn::GetAtt` reads the identifier, the ARN and the
//! status.
//!
//! Every identifier here is a STAND-IN: that control plane MINTS the id each of its creates
//! answers, so what a declaration is resolved against until the create has answered is
//! computed here, and [`crate::state::provisioning`] then re-points it — and the attributes
//! built around it — at what the create really answered
//! ([`crate::state::provisioner::bedrock_agentcore_estate`]). The STATUS such a read reports
//! is a value of the type — one only that control plane can state, so what is computed here is
//! a stand-in for it too, and the deployment publishes the status that service reports once the
//! resource is up. The other members those responses carry that describe a resource's running
//! state (a timestamp, a failure reason, a portal's URL) are no property of the type and are
//! not carried.

use super::*;

use crate::state::provisioner::bedrock_agentcore_estate::{Resource, STATUS_ATTRIBUTE};

/// The token vault every credential provider of this control plane is held in, which its
/// ARN nests the provider under
/// (`CredentialProviderArnType`: `…:token-vault/<vault>/oauth2credentialprovider/<name>`).
const AGENTCORE_TOKEN_VAULT: &str = "default";

/// The ARN path segment an OAuth2 credential provider of that vault is addressed under, as
/// that same pattern spells it.
const OAUTH2_CREDENTIAL_PROVIDER_SEGMENT: &str = "oauth2credentialprovider";

/// The ARN path segment one POLICY of a policy engine is addressed under
/// (`PolicyArn`: `…:policy-engine/<engine>/policy/<policy>`).
const POLICY_SEGMENT: &str = "policy";

/// The ARN path segment one ENDPOINT of an agent runtime is addressed under
/// (`AgentRuntimeEndpointArn`: `…:runtime/<runtime>/runtime-endpoint/<endpoint>`).
const RUNTIME_ENDPOINT_SEGMENT: &str = "runtime-endpoint";

/// The salt the stand-in for a gateway RULE's id is derived under: a `GatewayRuleId` is a
/// 36-character `8-4-4-4-12` hexadecimal value and carries no label at all, so the stand-in
/// is one of that form derived under a salt of its own.
const GATEWAY_RULE_ID_SALT: &str = "bedrock-agentcore/gateway-rule";

/// What `Ref` returns for a resource of one of these types, and what `Fn::GetAtt` reads off
/// it, where `resource_kind` is which of them the declaration is.
pub(super) fn estate_return_values(
    resource_kind: Resource,
    name: &str,
    region: &str,
    properties: &Value,
    scope: &Scope<'_>,
    budget: &mut Budget,
) -> (String, BTreeMap<String, String>) {
    let mut attributes = BTreeMap::new();
    // The status this type publishes, where it publishes one: the state only the control plane
    // can state, which is re-pointed at what that service reports once the resource is up
    // ([`crate::state::provisioner::bedrock_agentcore_estate::agentcore_estate_ready_attributes`]).
    if resource_kind
        .attribute_names()
        .contains(&STATUS_ATTRIBUTE)
    {
        attributes.insert(
            STATUS_ATTRIBUTE.to_string(),
            service_assigned_document(name, STATUS_ATTRIBUTE),
        );
    }
    // The resource this one lives under, as the declaration states it: a `Ref` to a gateway,
    // a policy engine or a runtime of the same stack carries what that type publishes as its
    // identity by the time this is read, so it is reduced to the label the parent's own calls
    // bind — the identifier itself, or the one the ARN a type whose identity is its ARN
    // publishes carries
    // ([`crate::state::provisioner::bedrock_agentcore_estate::referenced_identifier`]).
    let parent = resource_kind
        .parent_property()
        .and_then(|property| properties.get(property))
        .and_then(|value| text(value, scope, 0, budget))
        .map(|named| {
            crate::state::provisioner::bedrock_agentcore_estate::referenced_identifier(&named)
                .to_string()
        })
        .unwrap_or_default();
    match resource_kind {
        // A `BrowserProfileId` is `^[a-zA-Z][a-zA-Z0-9_]{0,47}-[a-zA-Z0-9]{10}$` — the agent
        // runtime's label alphabet — and the ARN nests the profile under
        // `browser-profile/`, which is the identity this type's `Ref` returns.
        Resource::BrowserProfile => {
            let id = minted_id(name, 'p');
            let arn = estate_arn(resource_kind, region, &id);
            attributes.insert("ProfileId".to_string(), id);
            attributes.insert("ProfileArn".to_string(), arn.clone());
            (arn, attributes)
        }
        // A `ConfigurationBundleId` is `^[a-zA-Z][a-zA-Z0-9-_]{0,99}-[a-zA-Z0-9]{10}$` — the
        // memory's label alphabet — and the create also answers the `versionId` of the first
        // version it cut, a `ConfigurationBundleVersion` (`8-4-4-4-12` hexadecimal). This
        // type's `Ref` returns the bundle's ARN, which carries that id as its last segment.
        Resource::ConfigurationBundle => {
            let id = minted_id(name, 'b');
            let arn = estate_arn(resource_kind, region, &id);
            attributes.insert("BundleId".to_string(), id);
            attributes.insert("BundleArn".to_string(), arn.clone());
            attributes.insert(
                "VersionId".to_string(),
                generated_uuid(resource_kind.arn_segment(), name),
            );
            (arn, attributes)
        }
        // A `ConsentPortalIdType` is `^[a-zA-Z0-9\-_]{1,50}-[A-Za-z0-9]{10}$`, and the ARN
        // built around it is the identity this type's `Ref` returns.
        Resource::ConsentPortal => {
            let id = minted_id(name, 'c');
            let arn = estate_arn(resource_kind, region, &id);
            attributes.insert("ConsentPortalId".to_string(), id);
            attributes.insert("ConsentPortalArn".to_string(), arn.clone());
            (arn, attributes)
        }
        // A `DatasetId` is `^[a-zA-Z0-9_-]{1,110}$`. This type's `Ref` returns the dataset's
        // ARN, which carries that id as its last segment.
        Resource::Dataset => {
            let id = minted_id(name, 'd');
            let arn = estate_arn(resource_kind, region, &id);
            attributes.insert("DatasetId".to_string(), id);
            attributes.insert("DatasetArn".to_string(), arn.clone());
            (arn, attributes)
        }
        // An `EvaluatorId` a customer created is
        // `^[a-zA-Z][a-zA-Z0-9-_]{0,99}-[a-zA-Z0-9]{10}$` (the other two forms its pattern
        // admits name a built-in or a third-party evaluator, which no template declares), and
        // the ARN built around it is the identity this type's `Ref` returns.
        Resource::Evaluator => {
            let id = minted_id(name, 'e');
            let arn = estate_arn(resource_kind, region, &id);
            attributes.insert("EvaluatorId".to_string(), id);
            attributes.insert("EvaluatorArn".to_string(), arn.clone());
            (arn, attributes)
        }
        // A rate limit is addressed by the GATEWAY holding it and its own `rateLimitId`, so
        // its identity is the pair. That id is the one member of this family a declaration may
        // state itself (`rateLimitId` is no `@required` member of the create, and
        // `^[a-zA-Z0-9][a-zA-Z0-9\-_\.]{0,62}[a-zA-Z0-9]$` is a name a caller chooses), so a
        // declaration that states one is resolved against it.
        Resource::GatewayRateLimit => {
            let id = declared_identifier(resource_kind, properties, scope, budget)
                .unwrap_or_else(|| minted_id(name, 'r'));
            attributes.insert("RateLimitId".to_string(), id.clone());
            (composite_identity_pair(&parent, &id), attributes)
        }
        // A rule is addressed the same way, by a `GatewayRuleId` the control plane mints —
        // 36 characters of `8-4-4-4-12` hexadecimal, which carries no label — and publishes
        // the ARN of the gateway it governs beside it.
        Resource::GatewayRule => {
            let id = generated_uuid(GATEWAY_RULE_ID_SALT, name);
            attributes.insert("RuleId".to_string(), id.clone());
            attributes.insert(
                "GatewayArn".to_string(),
                ::emulator_server::emulator_arn(
                    AGENTCORE_ARN_SERVICE,
                    region,
                    &format!("{}/{parent}", resource_kind.arn_segment()),
                ),
            );
            (composite_identity_pair(&parent, &id), attributes)
        }
        // A credential provider is NAMED, not id'd: `CreateOauth2CredentialProvider` takes a
        // `name` (`^[a-zA-Z0-9\-_]+$`, which CloudFormation's generated
        // `<stack>-<logical id>-<unique id>` name is inside) and every call on one takes it.
        // The ARN nests the provider under the token vault holding it, and that ARN — which
        // the create answers as the provider's `@required` identity — is what this type's
        // `Ref` returns, with the name as its last path segment.
        Resource::Oauth2CredentialProvider => {
            let arn = ::emulator_server::emulator_arn(
                AGENTCORE_ARN_SERVICE,
                region,
                &format!(
                    "{}/{AGENTCORE_TOKEN_VAULT}/{OAUTH2_CREDENTIAL_PROVIDER_SEGMENT}/{name}",
                    resource_kind.arn_segment()
                ),
            );
            attributes.insert("Name".to_string(), name.to_string());
            attributes.insert("CredentialProviderArn".to_string(), arn.clone());
            (arn, attributes)
        }
        // An `OnlineEvaluationConfigId` is `^[a-zA-Z][a-zA-Z0-9-_]{0,99}-[a-zA-Z0-9]{10}$`,
        // and the ARN built around it is the identity this type's `Ref` returns.
        Resource::OnlineEvaluationConfig => {
            let id = minted_id(name, 'o');
            let arn = estate_arn(resource_kind, region, &id);
            attributes.insert("OnlineEvaluationConfigId".to_string(), id);
            attributes.insert("OnlineEvaluationConfigArn".to_string(), arn.clone());
            (arn, attributes)
        }
        // A policy is addressed by the policy ENGINE evaluating it and its own `policyId`. A
        // `ResourceId` of that plane is `^[A-Za-z][A-Za-z0-9_]*-[a-z0-9_]{10}$` — the agent
        // runtime's label alphabet, with a lower-case suffix — and the ARN nests the policy
        // under its engine, so that one ARN carries both labels and is the identity this
        // type's `Ref` returns.
        Resource::Policy => {
            let id = minted_id(name, 'p');
            let arn = ::emulator_server::emulator_arn(
                AGENTCORE_ARN_SERVICE,
                region,
                &format!(
                    "{}/{parent}/{POLICY_SEGMENT}/{id}",
                    resource_kind.arn_segment()
                ),
            );
            attributes.insert("PolicyId".to_string(), id);
            attributes.insert("PolicyArn".to_string(), arn.clone());
            (arn, attributes)
        }
        // The ENGINE those policies are evaluated by, under a `ResourceId` of the same form.
        // This type's `Ref` returns the engine's ARN, which carries that id as its last
        // segment.
        Resource::PolicyEngine => {
            let id = minted_id(name, 'e');
            let arn = estate_arn(resource_kind, region, &id);
            attributes.insert("PolicyEngineId".to_string(), id);
            attributes.insert("PolicyEngineArn".to_string(), arn.clone());
            (arn, attributes)
        }
        // A resource policy is a DOCUMENT attached to another AgentCore resource: it has no
        // identifier of its own and publishes no return value, and the ARN its declaration
        // states — the one label every call on one binds — is what its `Ref` returns.
        Resource::AttachedPolicy => (
            declared_identifier(resource_kind, properties, scope, budget)
                .unwrap_or_else(|| name.to_string()),
            attributes,
        ),
        // An endpoint is addressed by the agent RUNTIME serving it and its own NAME (an
        // `EndpointName`, `^[a-zA-Z][a-zA-Z0-9_]{0,47}$`), and the ARN the create answers nests
        // it under that runtime — so that ARN carries both labels and is what this type's
        // `Ref` returns. The create also answers the ARN of the runtime it serves and the
        // runtime version it points at, which for an endpoint of a runtime a template has just
        // declared is that runtime's first; the `id` the control plane mints for the endpoint
        // is an `AgentRuntimeEndpointId`
        // (`^[a-zA-Z][a-zA-Z0-9_]{0,99}-[a-zA-Z0-9]{10}$`) that only its READ reports.
        Resource::RuntimeEndpoint => {
            let endpoint = agentcore_label(name, runtime_label_char, false, 'e');
            let runtime_arn = ::emulator_server::emulator_arn(
                AGENTCORE_ARN_SERVICE,
                region,
                &format!("{}/{parent}", resource_kind.arn_segment()),
            );
            let endpoint_arn = format!("{runtime_arn}/{RUNTIME_ENDPOINT_SEGMENT}/{endpoint}");
            attributes.insert("AgentRuntimeEndpointArn".to_string(), endpoint_arn.clone());
            attributes.insert("AgentRuntimeArn".to_string(), runtime_arn);
            attributes.insert("Id".to_string(), minted_id(&endpoint, 'e'));
            attributes.insert(
                "TargetVersion".to_string(),
                FIRST_AGENTCORE_RUNTIME_VERSION.to_string(),
            );
            (endpoint_arn, attributes)
        }
    }
}

/// The stand-in for an identifier this control plane MINTS: the resource's name reduced to
/// the alphabet that identifier's own pattern admits, plus the ten-character suffix every one
/// of this family's identifiers ends in.
///
/// Every identifier of this estate is drawn from [`runtime_label_char`]'s alphabet — the
/// alphanumerics and `_` — which is the narrowest of the forms these patterns admit and so is
/// inside all of them (`DatasetId` and `ConfigurationBundleId` also admit `-`, a `ResourceId`
/// of the policy plane does not). It is also the alphabet every NAME member of the family
/// admits (`DatasetName`, `CustomEvaluatorName`, `EvaluationConfigName` and `PolicyName` are
/// each `[a-zA-Z][a-zA-Z0-9_]*`), which matters because the LABEL half of this identifier is
/// the name a declaration that states none is created under
/// ([`crate::state::provisioner::bedrock_agentcore_estate`]): a label carrying a `-` would be
/// a name those members refuse.
fn minted_id(name: &str, fallback: char) -> String {
    generated_service_id(
        &agentcore_label(name, runtime_label_char, false, fallback),
        name,
        AGENTCORE_ID_SUFFIX_CHARS,
    )
}

/// The ARN a resource of this type carries, built on the path segment its own `arnReference`
/// pattern nests one under.
fn estate_arn(resource_kind: Resource, region: &str, id: &str) -> String {
    ::emulator_server::emulator_arn(
        AGENTCORE_ARN_SERVICE,
        region,
        &format!("{}/{id}", resource_kind.arn_segment()),
    )
}

/// The identifier the DECLARATION states for this resource, resolved through the template's
/// intrinsics; `None` where it states none or the type takes none.
fn declared_identifier(
    resource_kind: Resource,
    properties: &Value,
    scope: &Scope<'_>,
    budget: &mut Budget,
) -> Option<String> {
    let property = match resource_kind {
        Resource::GatewayRateLimit => "RateLimitId",
        Resource::AttachedPolicy => {
            crate::state::provisioner::bedrock_agentcore_estate::RESOURCE_ARN_PROPERTY
        }
        _ => return None,
    };
    properties
        .get(property)
        .and_then(|value| text(value, scope, 0, budget))
        .filter(|stated| !stated.is_empty())
}
