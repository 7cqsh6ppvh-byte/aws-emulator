// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of the rest of the Amazon Bedrock AgentCore ESTATE a
//! template declares: the browser profile, the configuration bundle, the consent portal, the
//! dataset, the evaluator, a gateway's rate limit and rule, the OAuth2 credential provider,
//! the online evaluation config, the policy engine and its policies, the resource policy on
//! an AgentCore resource and a runtime's endpoint.
//!
//! One file of [`super`]'s per-type arms, beside the runtime's and the memory's
//! ([`super::bedrock_agentcore`], whose shared readers every arm here uses) and the
//! gateway's, its targets' and the sandboxes' ([`super::bedrock_agentcore_gateways`]).
//!
//! ## Why these resources are really created
//!
//! Infrastructure as code is how an AgentCore estate is normally made, and every API a client
//! calls next addresses one of these resources by the identifier the control plane MINTED for
//! it — `GetDataset` the `datasetId`, `GetEvaluator` the `evaluatorId`, `GetPolicy` the
//! policy engine and the `policyId`, `GetAgentRuntimeEndpoint` the runtime and the endpoint's
//! name. A stack that reported one of them created while nothing created it publishes an
//! identifier that resolves to nothing, so the readiness wait and the first call a client
//! makes with the deployed stack fail against a resource the stack said it had.
//!
//! ## One descriptor per type
//!
//! Every type of this family is the same four calls on a different binding: a create that
//! answers the resource's own identifier, a read that reports its status and configuration, a
//! delete, and — for the ones whose create answers a transient status — a readiness wait on
//! that read. So each type is a [`Descriptor`] and the arms below are one set, rather than
//! thirteen near-copies that could drift apart.
//!
//! ## What the declaration is
//!
//! Every property of these types is the API member of the same name with a lower-cased
//! initial, all the way down, so the declared document IS the request once its member names
//! are re-cased ([`super::bedrock_agentcore::agentcore_members`]). Three kinds of property
//! are lifted out of that walk: the tag map, which travels as each create's own `tags`
//! member; the one member CloudFormation decides, the resource's NAME; and a property whose
//! own KEYS are data rather than member names ([`Descriptor::keyed_maps`]), whose keys are
//! carried through untouched while its values are re-cased like any other document.
//!
//! No `clientToken` is sent by any arm. That member is an `@idempotencyToken`, so a token
//! derived from the resource would make the create of a REPLACEMENT resource replay the one
//! the stack already had instead of making a new one.

use super::*;

/// Which resource of this family one declaration is. The arms below are told which, so the
/// one set serves them all; the catalogue of the type names lives beside the rest of the
/// family's ([`super::type_registry`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::state) enum Resource {
    /// `AWS::BedrockAgentCore::BrowserProfile`.
    BrowserProfile,
    /// `AWS::BedrockAgentCore::ConfigurationBundle`.
    ConfigurationBundle,
    /// `AWS::BedrockAgentCore::ConsentPortal`.
    ConsentPortal,
    /// `AWS::BedrockAgentCore::Dataset`.
    Dataset,
    /// `AWS::BedrockAgentCore::Evaluator`.
    Evaluator,
    /// `AWS::BedrockAgentCore::GatewayRateLimit`.
    GatewayRateLimit,
    /// `AWS::BedrockAgentCore::GatewayRule`.
    GatewayRule,
    /// `AWS::BedrockAgentCore::OAuth2CredentialProvider`.
    Oauth2CredentialProvider,
    /// `AWS::BedrockAgentCore::OnlineEvaluationConfig`.
    OnlineEvaluationConfig,
    /// `AWS::BedrockAgentCore::Policy`.
    Policy,
    /// `AWS::BedrockAgentCore::PolicyEngine`.
    PolicyEngine,
    /// `AWS::BedrockAgentCore::ResourcePolicy`: the policy document ATTACHED to another
    /// resource of this control plane, named here for what it is rather than after the enum
    /// it is a variant of.
    AttachedPolicy,
    /// `AWS::BedrockAgentCore::RuntimeEndpoint`.
    RuntimeEndpoint,
}

/// One call of the control plane: the operation its own model names, the HTTP method and the
/// URI its `@http` binding spells, with `{parent}` standing for the identifier of the
/// resource this one lives under and `{id}` for the resource's own.
#[derive(Debug, Clone, Copy)]
struct Call {
    operation: &'static str,
    method: &'static str,
    uri: &'static str,
}

/// Where one of these resources takes the identity a client addresses it by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Identity {
    /// The identifier the control plane MINTED, read off the create's answer under this
    /// attribute.
    Minted(&'static str),
    /// The ARN the control plane minted, read off the create's answer under this attribute:
    /// the identity this type's `Ref` returns, whose LAST path segment is the identifier its
    /// own calls bind.
    MintedArn(&'static str),
    /// The NAME the resource was created under, which is what every call on one takes.
    Named,
    /// A value the DECLARATION states: the resource a document is attached to.
    Declared(&'static str),
}

/// Everything one type of this family differs from the others in.
#[derive(Debug, Clone, Copy)]
struct Descriptor {
    /// The three calls a stack makes on one of these resources.
    create: Call,
    read: Call,
    delete: Call,
    /// The member a read and a delete carry the resource's identifier in, for a type whose
    /// calls are bound to a fixed URI and take it in the BODY rather than as a URI label.
    identifier_member: Option<&'static str>,
    /// The property naming the resource this one lives UNDER, for a type whose calls bind it
    /// as the `{parent}` label — and whose identity is therefore the PAIR of the two.
    parent_property: Option<&'static str>,
    /// The property the declaration states the resource's name in, and the request member
    /// that name travels as, for a type whose create takes one.
    name: Option<(&'static str, &'static str)>,
    /// The properties whose own KEYS are data rather than member names, as
    /// `(property, member)`.
    keyed_maps: &'static [(&'static str, &'static str)],
    /// Whether the values inside those keyed maps are marshalled as TEXT, for a type whose
    /// registry schema types them as strings: a number or a boolean a template states inside
    /// such a property reaches the service as its own textual spelling
    /// ([`with_text_leaves`]), which is what a read of the deployed resource then reports.
    text_valued_maps: bool,
    /// Whether the tag set reaches the create as its own `tags` map.
    takes_tags: bool,
    /// The members an answered resource reports, as `(attribute, member)` — the values this
    /// type publishes as return values, in the order the attribute map holds them.
    attributes: &'static [(&'static str, &'static str)],
    /// Where the resource's identity comes from.
    identity: Identity,
    /// The status the control plane reports this resource READY in, for a type whose create
    /// answers a transient one; `None` for a type whose create leaves nothing to wait for.
    ready: Option<&'static str>,
    /// The statuses it is still SETTLING in.
    settling: &'static [&'static str],
    /// The member that read reports the diagnosis of a FAILED resource in.
    failure: Diagnosis,
    /// The properties the read reports back under the type's own names, for drift detection.
    reported: &'static [(&'static str, &'static str)],
    /// What a refusal and a failed read call this kind of resource.
    described: &'static str,
}

/// How one of these reads reports WHY the control plane put a resource in a failed status:
/// the three spellings this family's answers use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Diagnosis {
    /// `failureReason`, a sentence.
    FailureReason,
    /// `statusReason`, a sentence.
    StatusReason,
    /// `statusReasons`, a LIST of them.
    StatusReasons,
    /// The read reports none.
    None,
}

/// The member a `statusReason` answer carries that diagnosis in.
const STATUS_REASON_MEMBER: &str = "statusReason";

/// The plain `Name` property of the types whose API member is `name`.
const NAME_PROPERTY: &str = "Name";

/// The statuses every one of these families still reports a resource SETTLING in: the two
/// each of those status enums documents for a resource its own service is still working on
/// (`CREATING` and `UPDATING`).
const ESTATE_SETTLING: &[&str] = &["CREATING", "UPDATING"];

/// The status a browser profile is reported ready in (`BrowserProfileStatus$READY`, beside
/// `SAVING`, `DELETING` and `DELETED`).
const PROFILE_READY: &str = "READY";

/// The one status a browser profile still settles in: the one that family documents for a
/// profile whose state the service is writing back (`BrowserProfileStatus$SAVING`).
const PROFILE_SETTLING: &[&str] = &["SAVING"];

/// The status the dataset, evaluator, consent-portal, gateway rate-limit, gateway rule,
/// online-evaluation-config, policy and policy-engine families report a resource ready in —
/// that spelling of ready (`DatasetStatus$ACTIVE` and its siblings).
const ESTATE_ACTIVE: &str = "ACTIVE";

impl Resource {
    /// Everything this type differs from the rest of the family in.
    ///
    /// Source for each row: the operation's own `@http` binding, the members its response
    /// publishes and the values of its status enum, as the AgentCore control-plane model
    /// declares them.
    fn descriptor(self) -> Descriptor {
        match self {
            // `CreateBrowserProfile` answers the `profileId` it minted and the ARN built
            // around it, with the profile already `READY`.
            Self::BrowserProfile => Descriptor {
                create: Call {
                    operation: "CreateBrowserProfile",
                    method: "PUT",
                    uri: "/browser-profiles",
                },
                read: Call {
                    operation: "GetBrowserProfile",
                    method: "GET",
                    uri: "/browser-profiles/{id}",
                },
                delete: Call {
                    operation: "DeleteBrowserProfile",
                    method: "DELETE",
                    uri: "/browser-profiles/{id}",
                },
                identifier_member: None,
                parent_property: None,
                name: Some((NAME_PROPERTY, "name")),
                keyed_maps: &[],
                text_valued_maps: false,
                takes_tags: true,
                attributes: &[("ProfileArn", "profileArn"), ("ProfileId", "profileId")],
                identity: Identity::Minted("ProfileId"),
                ready: Some(PROFILE_READY),
                settling: PROFILE_SETTLING,
                failure: Diagnosis::None,
                reported: &[(NAME_PROPERTY, "name"), ("Description", "description")],
                described: "a browser profile",
            },
            // `CreateConfigurationBundle` is bound to a URI of its own
            // (`POST /configuration-bundles/create`) while the read and the delete address
            // one bundle by the `bundleId` it minted. Its `components` map is keyed by
            // COMPONENT IDENTIFIER — caller-chosen data, not member names — so that property
            // travels with its keys untouched. Neither the create nor the read reports a
            // status, so there is nothing for a readiness wait to read.
            Self::ConfigurationBundle => Descriptor {
                create: Call {
                    operation: "CreateConfigurationBundle",
                    method: "POST",
                    uri: "/configuration-bundles/create",
                },
                read: Call {
                    operation: "GetConfigurationBundle",
                    method: "GET",
                    uri: "/configuration-bundles/{id}",
                },
                delete: Call {
                    operation: "DeleteConfigurationBundle",
                    method: "DELETE",
                    uri: "/configuration-bundles/{id}",
                },
                identifier_member: None,
                parent_property: None,
                name: Some(("BundleName", "bundleName")),
                keyed_maps: &[("Components", "components")],
                text_valued_maps: true,
                takes_tags: true,
                attributes: &[
                    ("BundleArn", "bundleArn"),
                    ("BundleId", "bundleId"),
                    ("VersionId", "versionId"),
                ],
                identity: Identity::MintedArn("BundleArn"),
                ready: None,
                settling: &[],
                failure: Diagnosis::None,
                reported: &[
                    ("BundleName", "bundleName"),
                    ("Description", "description"),
                ],
                described: "a configuration bundle",
            },
            // The consent portal's three calls are bound to URIs of their own under
            // `/identities/` and carry the portal's identifier in the BODY. Its create
            // answers `202 Accepted` with the portal `CREATING`, so the resource is held open
            // until that service reports it `ACTIVE`.
            Self::ConsentPortal => Descriptor {
                create: Call {
                    operation: "CreateConsentPortal",
                    method: "POST",
                    uri: "/identities/CreateConsentPortal",
                },
                read: Call {
                    operation: "GetConsentPortal",
                    method: "POST",
                    uri: "/identities/GetConsentPortal",
                },
                delete: Call {
                    operation: "DeleteConsentPortal",
                    method: "POST",
                    uri: "/identities/DeleteConsentPortal",
                },
                identifier_member: Some("consentPortalIdentifier"),
                parent_property: None,
                name: Some((NAME_PROPERTY, "name")),
                keyed_maps: &[],
                text_valued_maps: false,
                takes_tags: true,
                attributes: &[
                    ("ConsentPortalArn", "consentPortalArn"),
                    ("ConsentPortalId", "consentPortalId"),
                ],
                identity: Identity::Minted("ConsentPortalId"),
                ready: Some(ESTATE_ACTIVE),
                settling: ESTATE_SETTLING,
                failure: Diagnosis::StatusReason,
                reported: &[
                    (NAME_PROPERTY, "name"),
                    ("Description", "description"),
                    ("ExecutionRoleArn", "executionRoleArn"),
                ],
                described: "a consent portal",
            },
            // `CreateDataset` "returns immediately with status CREATING. Poll GetDataset
            // until status transitions to ACTIVE or CREATE_FAILED", so the resource's
            // creation is held open until that service reports it `ACTIVE`.
            Self::Dataset => Descriptor {
                create: Call {
                    operation: "CreateDataset",
                    method: "POST",
                    uri: "/datasets",
                },
                read: Call {
                    operation: "GetDataset",
                    method: "GET",
                    uri: "/datasets/{id}",
                },
                delete: Call {
                    operation: "DeleteDataset",
                    method: "DELETE",
                    uri: "/datasets/{id}",
                },
                identifier_member: None,
                parent_property: None,
                name: Some(("DatasetName", "datasetName")),
                keyed_maps: &[],
                text_valued_maps: false,
                takes_tags: true,
                attributes: &[("DatasetArn", "datasetArn"), ("DatasetId", "datasetId")],
                identity: Identity::Minted("DatasetId"),
                ready: Some(ESTATE_ACTIVE),
                settling: ESTATE_SETTLING,
                failure: Diagnosis::FailureReason,
                reported: &[
                    ("DatasetName", "datasetName"),
                    ("Description", "description"),
                    ("SchemaType", "schemaType"),
                ],
                described: "a dataset",
            },
            // `CreateEvaluator` is bound to a URI of its own (`POST /evaluators/create`) and
            // answers `202 Accepted` with the evaluator `CREATING`.
            Self::Evaluator => Descriptor {
                create: Call {
                    operation: "CreateEvaluator",
                    method: "POST",
                    uri: "/evaluators/create",
                },
                read: Call {
                    operation: "GetEvaluator",
                    method: "GET",
                    uri: "/evaluators/{id}",
                },
                delete: Call {
                    operation: "DeleteEvaluator",
                    method: "DELETE",
                    uri: "/evaluators/{id}",
                },
                identifier_member: None,
                parent_property: None,
                name: Some(("EvaluatorName", "evaluatorName")),
                keyed_maps: &[],
                text_valued_maps: false,
                takes_tags: true,
                attributes: &[
                    ("EvaluatorArn", "evaluatorArn"),
                    ("EvaluatorId", "evaluatorId"),
                ],
                identity: Identity::Minted("EvaluatorId"),
                ready: Some(ESTATE_ACTIVE),
                settling: ESTATE_SETTLING,
                failure: Diagnosis::None,
                reported: &[
                    ("EvaluatorName", "evaluatorName"),
                    ("Description", "description"),
                    ("Level", "level"),
                ],
                described: "an evaluator",
            },
            // A rate limit is a child of a GATEWAY: every call on one binds the gateway
            // beside the `rateLimitId`, so this resource's identity is the two joined.
            Self::GatewayRateLimit => Descriptor {
                create: Call {
                    operation: "CreateGatewayRateLimit",
                    method: "POST",
                    uri: "/gateways/{parent}/rate-limits",
                },
                read: Call {
                    operation: "GetGatewayRateLimit",
                    method: "GET",
                    uri: "/gateways/{parent}/rate-limits/{id}",
                },
                delete: Call {
                    operation: "DeleteGatewayRateLimit",
                    method: "DELETE",
                    uri: "/gateways/{parent}/rate-limits/{id}",
                },
                identifier_member: None,
                parent_property: Some(GATEWAY_PROPERTY),
                name: None,
                keyed_maps: &[],
                text_valued_maps: false,
                takes_tags: false,
                attributes: &[("RateLimitId", "rateLimitId")],
                identity: Identity::Minted("RateLimitId"),
                ready: Some(ESTATE_ACTIVE),
                settling: ESTATE_SETTLING,
                failure: Diagnosis::None,
                reported: &[("Description", "description")],
                described: "a gateway rate limit",
            },
            // A rule is a child of a gateway the same way, under the `ruleId` that service
            // minted for it.
            Self::GatewayRule => Descriptor {
                create: Call {
                    operation: "CreateGatewayRule",
                    method: "POST",
                    uri: "/gateways/{parent}/rules",
                },
                read: Call {
                    operation: "GetGatewayRule",
                    method: "GET",
                    uri: "/gateways/{parent}/rules/{id}",
                },
                delete: Call {
                    operation: "DeleteGatewayRule",
                    method: "DELETE",
                    uri: "/gateways/{parent}/rules/{id}",
                },
                identifier_member: None,
                parent_property: Some(GATEWAY_PROPERTY),
                name: None,
                keyed_maps: &[],
                text_valued_maps: false,
                takes_tags: false,
                attributes: &[("GatewayArn", "gatewayArn"), ("RuleId", "ruleId")],
                identity: Identity::Minted("RuleId"),
                ready: Some(ESTATE_ACTIVE),
                settling: ESTATE_SETTLING,
                failure: Diagnosis::None,
                reported: &[("Description", "description")],
                described: "a gateway rule",
            },
            // The credential provider's three calls are bound under `/identities/` and carry
            // the provider's NAME in the body: that name is the identity, since every call on
            // one takes it.
            Self::Oauth2CredentialProvider => Descriptor {
                create: Call {
                    operation: "CreateOauth2CredentialProvider",
                    method: "POST",
                    uri: "/identities/CreateOauth2CredentialProvider",
                },
                read: Call {
                    operation: "GetOauth2CredentialProvider",
                    method: "POST",
                    uri: "/identities/GetOauth2CredentialProvider",
                },
                delete: Call {
                    operation: "DeleteOauth2CredentialProvider",
                    method: "POST",
                    uri: "/identities/DeleteOauth2CredentialProvider",
                },
                identifier_member: Some("name"),
                parent_property: None,
                name: Some((NAME_PROPERTY, "name")),
                keyed_maps: &[],
                text_valued_maps: false,
                takes_tags: true,
                attributes: &[
                    ("CredentialProviderArn", "credentialProviderArn"),
                    (NAME_PROPERTY, "name"),
                ],
                identity: Identity::Named,
                ready: Some(PROFILE_READY),
                settling: ESTATE_SETTLING,
                failure: Diagnosis::FailureReason,
                reported: &[
                    (NAME_PROPERTY, "name"),
                    ("CredentialProviderVendor", "credentialProviderVendor"),
                ],
                described: "an OAuth2 credential provider",
            },
            // `CreateOnlineEvaluationConfig` is bound to a URI of its own
            // (`POST /online-evaluation-configs/create`) and answers `202 Accepted` with the
            // configuration `CREATING`.
            Self::OnlineEvaluationConfig => Descriptor {
                create: Call {
                    operation: "CreateOnlineEvaluationConfig",
                    method: "POST",
                    uri: "/online-evaluation-configs/create",
                },
                read: Call {
                    operation: "GetOnlineEvaluationConfig",
                    method: "GET",
                    uri: "/online-evaluation-configs/{id}",
                },
                delete: Call {
                    operation: "DeleteOnlineEvaluationConfig",
                    method: "DELETE",
                    uri: "/online-evaluation-configs/{id}",
                },
                identifier_member: None,
                parent_property: None,
                name: Some((
                    "OnlineEvaluationConfigName",
                    "onlineEvaluationConfigName",
                )),
                keyed_maps: &[],
                text_valued_maps: false,
                takes_tags: true,
                attributes: &[
                    ("OnlineEvaluationConfigArn", "onlineEvaluationConfigArn"),
                    ("OnlineEvaluationConfigId", "onlineEvaluationConfigId"),
                ],
                identity: Identity::Minted("OnlineEvaluationConfigId"),
                ready: Some(ESTATE_ACTIVE),
                settling: ESTATE_SETTLING,
                failure: Diagnosis::FailureReason,
                reported: &[
                    ("OnlineEvaluationConfigName", "onlineEvaluationConfigName"),
                    ("Description", "description"),
                    ("EvaluationExecutionRoleArn", "evaluationExecutionRoleArn"),
                ],
                described: "an online evaluation config",
            },
            // A policy is a child of a POLICY ENGINE: every call on one binds the engine
            // beside the `policyId`, so this resource's identity is the two joined.
            Self::Policy => Descriptor {
                create: Call {
                    operation: "CreatePolicy",
                    method: "POST",
                    uri: "/policy-engines/{parent}/policies",
                },
                read: Call {
                    operation: "GetPolicy",
                    method: "GET",
                    uri: "/policy-engines/{parent}/policies/{id}",
                },
                delete: Call {
                    operation: "DeletePolicy",
                    method: "DELETE",
                    uri: "/policy-engines/{parent}/policies/{id}",
                },
                identifier_member: None,
                parent_property: Some(POLICY_ENGINE_PROPERTY),
                name: Some((NAME_PROPERTY, "name")),
                keyed_maps: &[],
                text_valued_maps: false,
                takes_tags: false,
                attributes: &[("PolicyArn", "policyArn"), ("PolicyId", "policyId")],
                identity: Identity::Minted("PolicyId"),
                ready: Some(ESTATE_ACTIVE),
                settling: ESTATE_SETTLING,
                failure: Diagnosis::StatusReasons,
                reported: &[(NAME_PROPERTY, "name"), ("Description", "description")],
                described: "a policy",
            },
            // The ENGINE those policies are evaluated by, addressed by the `policyEngineId`
            // the control plane minted. This type's `Ref` returns the engine's ARN, which
            // carries that id as its last segment.
            Self::PolicyEngine => Descriptor {
                create: Call {
                    operation: "CreatePolicyEngine",
                    method: "POST",
                    uri: "/policy-engines",
                },
                read: Call {
                    operation: "GetPolicyEngine",
                    method: "GET",
                    uri: "/policy-engines/{id}",
                },
                delete: Call {
                    operation: "DeletePolicyEngine",
                    method: "DELETE",
                    uri: "/policy-engines/{id}",
                },
                identifier_member: None,
                parent_property: None,
                name: Some((NAME_PROPERTY, "name")),
                keyed_maps: &[],
                text_valued_maps: false,
                takes_tags: true,
                attributes: &[
                    ("PolicyEngineArn", "policyEngineArn"),
                    ("PolicyEngineId", "policyEngineId"),
                ],
                identity: Identity::MintedArn("PolicyEngineArn"),
                ready: Some(ESTATE_ACTIVE),
                settling: ESTATE_SETTLING,
                failure: Diagnosis::StatusReasons,
                reported: &[(NAME_PROPERTY, "name"), ("Description", "description")],
                described: "a policy engine",
            },
            // A resource policy is a DOCUMENT on another AgentCore resource: it carries no
            // identifier of its own, and the ARN it is attached to — which the declaration
            // states — is the one label `PutResourcePolicy`, `GetResourcePolicy` and
            // `DeleteResourcePolicy` each bind.
            Self::AttachedPolicy => Descriptor {
                create: Call {
                    operation: "PutResourcePolicy",
                    method: "PUT",
                    uri: "/resourcepolicy/{id}",
                },
                read: Call {
                    operation: "GetResourcePolicy",
                    method: "GET",
                    uri: "/resourcepolicy/{id}",
                },
                delete: Call {
                    operation: "DeleteResourcePolicy",
                    method: "DELETE",
                    uri: "/resourcepolicy/{id}",
                },
                identifier_member: None,
                parent_property: None,
                name: None,
                keyed_maps: &[],
                text_valued_maps: false,
                takes_tags: false,
                attributes: &[],
                identity: Identity::Declared(RESOURCE_ARN_PROPERTY),
                ready: None,
                settling: &[],
                failure: Diagnosis::None,
                reported: &[("Policy", "policy")],
                described: "a resource policy",
            },
            // An endpoint is a child of an agent RUNTIME, addressed by the runtime and the
            // endpoint's own NAME — the two labels `GetAgentRuntimeEndpoint` and
            // `DeleteAgentRuntimeEndpoint` bind — so this resource's identity is the two
            // joined. Its create answers `202 Accepted` with the endpoint `CREATING`: it
            // serves no invocation in that status.
            Self::RuntimeEndpoint => Descriptor {
                create: Call {
                    operation: "CreateAgentRuntimeEndpoint",
                    method: "PUT",
                    uri: "/runtimes/{parent}/runtime-endpoints/",
                },
                read: Call {
                    operation: "GetAgentRuntimeEndpoint",
                    method: "GET",
                    uri: "/runtimes/{parent}/runtime-endpoints/{id}/",
                },
                delete: Call {
                    operation: "DeleteAgentRuntimeEndpoint",
                    method: "DELETE",
                    uri: "/runtimes/{parent}/runtime-endpoints/{id}/",
                },
                identifier_member: None,
                parent_property: Some(AGENT_RUNTIME_PROPERTY),
                name: Some((NAME_PROPERTY, "name")),
                keyed_maps: &[],
                text_valued_maps: false,
                takes_tags: true,
                attributes: &[
                    ("AgentRuntimeArn", "agentRuntimeArn"),
                    ("AgentRuntimeEndpointArn", "agentRuntimeEndpointArn"),
                    ("TargetVersion", "targetVersion"),
                ],
                identity: Identity::Named,
                ready: Some(PROFILE_READY),
                settling: ESTATE_SETTLING,
                failure: Diagnosis::FailureReason,
                reported: &[(NAME_PROPERTY, "name"), ("Description", "description")],
                described: "an agent runtime endpoint",
            },
        }
    }

    /// The names of the values this type publishes as return values, for the return-value
    /// catalogue ([`super::super::template::return_values`]), which takes them as a static
    /// slice — so they are listed here beside the `(attribute, member)` pairs the arms read
    /// them off an answer with, and [`tests::attribute_names_are_the_descriptors_attributes`]
    /// is what keeps the two from drifting apart.
    pub(in crate::state) fn attribute_names(self) -> &'static [&'static str] {
        match self {
            Self::BrowserProfile => &["ProfileArn", "ProfileId"],
            Self::ConfigurationBundle => &["BundleArn", "BundleId", "VersionId"],
            Self::ConsentPortal => &["ConsentPortalArn", "ConsentPortalId"],
            Self::Dataset => &["DatasetArn", "DatasetId"],
            Self::Evaluator => &["EvaluatorArn", "EvaluatorId"],
            Self::GatewayRateLimit => &["RateLimitId"],
            Self::GatewayRule => &["GatewayArn", "RuleId"],
            Self::Oauth2CredentialProvider => &["CredentialProviderArn", NAME_PROPERTY],
            Self::OnlineEvaluationConfig => {
                &["OnlineEvaluationConfigArn", "OnlineEvaluationConfigId"]
            }
            Self::Policy => &["PolicyArn", "PolicyId"],
            Self::PolicyEngine => &["PolicyEngineArn", "PolicyEngineId"],
            Self::AttachedPolicy => &[],
            Self::RuntimeEndpoint => &[
                "AgentRuntimeArn",
                "AgentRuntimeEndpointArn",
                "TargetVersion",
            ],
        }
    }

    /// The path segment this type's resources live under: the one its own `arnReference`
    /// pattern nests a resource of the type beneath (`:browser-profile/…`, `:dataset/…`,
    /// `:policy-engine/…`), which is what the ARN a declaration is resolved against until the
    /// create has answered is built on
    /// ([`super::super::template::return_values`]).
    ///
    /// A rate limit and a resource policy publish no ARN of their own — the first is reported
    /// under its gateway and its own id, the second is a document on another resource — so
    /// what they answer here is the segment their own calls are bound under instead.
    pub(in crate::state) fn arn_segment(self) -> &'static str {
        match self {
            Self::BrowserProfile => "browser-profile",
            Self::ConfigurationBundle => "configuration-bundle",
            Self::ConsentPortal => "consent-portal",
            Self::Dataset => "dataset",
            Self::Evaluator => "evaluator",
            Self::GatewayRateLimit | Self::GatewayRule => "gateway",
            Self::Oauth2CredentialProvider => "token-vault",
            Self::OnlineEvaluationConfig => "online-evaluation-config",
            Self::Policy | Self::PolicyEngine => "policy-engine",
            Self::AttachedPolicy => "resourcepolicy",
            Self::RuntimeEndpoint => "runtime",
        }
    }

    /// The attribute carrying this type's own identity, where its `Ref` returns a value the
    /// control plane minted rather than the name the declaration states.
    pub(in crate::state) fn id_attribute(self) -> Option<&'static str> {
        match self.descriptor().identity {
            Identity::Minted(attribute) | Identity::MintedArn(attribute) => Some(attribute),
            Identity::Named | Identity::Declared(_) => None,
        }
    }

    /// The property naming the resource one of these lives under, where it has a parent.
    pub(in crate::state) fn parent_property(self) -> Option<&'static str> {
        self.descriptor().parent_property
    }

    /// Whether this type's identity is the one the control plane MINTED, which no naming rule
    /// could have computed.
    pub(in crate::state) fn identity_is_minted(self) -> bool {
        matches!(
            self.descriptor().identity,
            Identity::Minted(_) | Identity::MintedArn(_)
        )
    }
}

/// The property a gateway's rate limit and rule state the gateway they belong to in, which is
/// the `gatewayIdentifier` every call on one binds as its URI label.
pub(in crate::state) const GATEWAY_PROPERTY: &str = "GatewayIdentifier";

/// The property a policy states the engine it is evaluated by in, which is the
/// `policyEngineId` every call on one binds as its URI label.
pub(in crate::state) const POLICY_ENGINE_PROPERTY: &str = "PolicyEngineId";

/// The property a runtime endpoint states the agent runtime it serves in, which is the
/// `agentRuntimeId` every call on one binds as its URI label.
pub(in crate::state) const AGENT_RUNTIME_PROPERTY: &str = "AgentRuntimeId";

/// The property a resource policy states the ARN of the resource it is attached to in, which
/// is the one label every call on one binds — and this resource's identity.
pub(in crate::state) const RESOURCE_ARN_PROPERTY: &str = "ResourceArn";

/// The identifier the control plane's own calls bind, read off a value that NAMES one of its
/// resources: the value as it stands, or — where it is the resource's ARN — the identifier that
/// ARN carries, which is its last path segment.
///
/// A reference to a resource of this estate resolves to whatever that type publishes as its
/// identity, and for a type whose primary identifier is the ARN the control plane minted
/// (`Identity::MintedArn`) that is the ARN rather than the label its calls take. So both forms
/// name the same resource and both are reduced here to the one label a URI binds. An identifier
/// that is not an ARN carries no `arn:` prefix and is answered as it stands.
pub(in crate::state) fn referenced_identifier(named: &str) -> &str {
    if named.starts_with("arn:") {
        named.rsplit('/').next().unwrap_or(named)
    } else {
        named
    }
}

/// Create the resource one of these declarations asks for, so a client that deployed the
/// stack reads it back through that type's own read by the identifier the stack published.
pub(super) async fn create_agentcore_estate_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let descriptor = resource_kind.descriptor();
    let declared = &resource.properties;
    // The parent is read off the DECLARATION, not off the identity: the declaration is the
    // resolved request — a reference to a gateway, a policy engine or a runtime of the same
    // stack carries the identifier that service minted by now — while the identity the naming
    // rules computed is only a stand-in until this create answers.
    let parent = descriptor
        .parent_property
        .map(|property| {
            let named = declared_scalar(declared, property);
            referenced_identifier(&named).to_string()
        })
        .unwrap_or_default();
    let name = estate_name(&descriptor, declared, resource);
    let mut request = estate_request(&descriptor, declared, name.as_deref())?;
    if descriptor.takes_tags {
        if let Some(tags) = agentcore_tags(declared, propagated) {
            request.insert("tags".to_string(), tags);
        }
    }
    // A document attached to another resource is addressed by that resource's ARN, which the
    // declaration states: there is no identifier to mint and nothing to put it under.
    let declared_identity = match descriptor.identity {
        Identity::Declared(property) => declared_scalar(declared, property),
        Identity::Minted(_) | Identity::MintedArn(_) | Identity::Named => String::new(),
    };
    let answered = call_rest_json_named(
        ctx,
        AGENTCORE_SIGNING_NAME,
        region,
        descriptor.create.operation,
        descriptor.create.method,
        &bound_uri(descriptor.create.uri, &parent, &declared_identity),
        Some(&Value::Object(request)),
    )
    .await?;
    let attributes = reported_attributes(&answered, descriptor.attributes);
    let own = match descriptor.identity {
        Identity::Minted(attribute) | Identity::MintedArn(attribute) => attributes
            .get(attribute)
            .cloned()
            .ok_or_else(|| no_identifier_answered(descriptor.described))?,
        Identity::Named => name.unwrap_or_default(),
        Identity::Declared(_) => declared_identity,
    };
    Ok(Created {
        physical_resource_id: Some(estate_identity(&descriptor, &parent, &own)),
        attributes,
    })
}

/// Whether the control plane has finished bringing up the resource a stack created.
///
/// A type whose create leaves nothing to wait for — one that reports no status at all —
/// answers ready without asking anything, which is what the create already said.
pub(super) async fn agentcore_estate_readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<Readiness, Refusal> {
    let descriptor = resource_kind.descriptor();
    let Some(ready) = descriptor.ready else {
        return Ok(Readiness::Ready);
    };
    let Some(answered) =
        read_agentcore_estate_resource(ctx, region, resource_kind, physical_resource_id).await?
    else {
        return Ok(Readiness::Failed(format!(
            "the Amazon Bedrock AgentCore control plane holds no {} {physical_resource_id}",
            descriptor.described
        )));
    };
    Ok(agentcore_readiness(
        &format!("{} {physical_resource_id}", descriptor.described),
        &reported_text(&answered, STATUS_MEMBER).unwrap_or_default(),
        ready,
        descriptor.settling,
        diagnosis(&answered, descriptor.failure),
    ))
}

/// Delete the resource a stack created, by the identity it was created under.
pub(super) async fn delete_agentcore_estate_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let descriptor = resource_kind.descriptor();
    let Some((parent, own)) = estate_identity_parts(&descriptor, physical_resource_id) else {
        return Ok(());
    };
    match estate_call(
        ctx,
        region,
        &descriptor,
        descriptor.delete,
        &parent,
        &own,
    )
    .await
    {
        Ok(_) => Ok(()),
        // One the control plane no longer holds is already in the state the delete asks for.
        Err(refusal) if refusal.code == AGENTCORE_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// Whether the control plane has finished REMOVING the resource a stack deleted: these
/// deletes answer with the resource in a `DELETING` status, so it is still there when the
/// delete answers and the deletion is finished once that service no longer holds it.
pub(super) async fn agentcore_estate_removal(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<Removal, Refusal> {
    match read_agentcore_estate_resource(ctx, region, resource_kind, physical_resource_id).await? {
        None => Ok(Removal::Gone),
        Some(answered) => Ok(Removal::Pending(
            reported_text(&answered, STATUS_MEMBER).unwrap_or_else(|| "DELETING".to_string()),
        )),
    }
}

/// The resource's configuration as the control plane reports it, for drift detection.
pub(super) async fn describe_agentcore_estate_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let descriptor = resource_kind.descriptor();
    Ok(
        read_agentcore_estate_resource(ctx, region, resource_kind, physical_resource_id)
            .await?
            .map(|answered| reported_as_properties(&answered, descriptor.reported)),
    )
}

/// The resource the control plane holds under `physical_resource_id`, or `None` where it
/// holds none — judged on that service's own not-found CODE and never on a message, which
/// carries the request's own values.
async fn read_agentcore_estate_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let descriptor = resource_kind.descriptor();
    let Some((parent, own)) = estate_identity_parts(&descriptor, physical_resource_id) else {
        return Ok(None);
    };
    match estate_call(ctx, region, &descriptor, descriptor.read, &parent, &own).await {
        Ok(answered) => Ok(Some(answered)),
        Err(refusal) if refusal.code == AGENTCORE_RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// Make one of this family's READ or DELETE calls on the resource `(parent, own)` names.
///
/// A type whose calls bind the identifier as a URI label carries it there; one whose calls
/// are bound to a fixed URI carries it in the one BODY member that call takes it in
/// ([`Descriptor::identifier_member`]).
async fn estate_call(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    descriptor: &Descriptor,
    call: Call,
    parent: &str,
    own: &str,
) -> Result<Value, Refusal> {
    let body = descriptor.identifier_member.map(|member| {
        let mut request = Map::new();
        request.insert(member.to_string(), Value::String(own.to_string()));
        Value::Object(request)
    });
    call_rest_json_named(
        ctx,
        AGENTCORE_SIGNING_NAME,
        region,
        call.operation,
        call.method,
        &bound_uri(call.uri, parent, own),
        body.as_ref(),
    )
    .await
}

/// The NAME one of these resources is created under, for a type whose create takes one: the
/// name its declaration states, or — for a declaration that states none — what
/// CloudFormation's naming rules computed for the resource.
///
/// For a type whose identity IS that name the computed value is the name itself, taken whole:
/// the generated `<stack>-<logical id>-<unique id>` identifier is already inside the alphabet
/// those name members admit, and for a CHILD resource it is the resource's own half of the
/// identity rather than the parent's. For every other type the computed identifier is a
/// minted-looking `<label>-<suffix>`, whose LABEL half is the name
/// ([`agentcore_name`]).
fn estate_name(
    descriptor: &Descriptor,
    declared: &Value,
    resource: &StoredResource,
) -> Option<String> {
    let (property, _) = descriptor.name?;
    let stated = declared_scalar(declared, property);
    if !stated.is_empty() {
        return Some(stated);
    }
    if descriptor.identity != Identity::Named {
        return Some(agentcore_name(declared, property, resource));
    }
    let identity = resource.physical_resource_id.as_str();
    let own = match descriptor.parent_property {
        Some(_) => template::composite_identity_pair_parts(identity)
            .map(|(_, own)| own)
            .unwrap_or(identity),
        None => identity,
    };
    Some(own.to_string())
}

/// One declared property document as the request members this create takes: the whole
/// document re-cased, with the tag map and the name CloudFormation decides left out, each
/// data-keyed map carried with its own KEYS untouched, and the name put under the member the
/// create takes it as.
fn estate_request(
    descriptor: &Descriptor,
    declared: &Value,
    name: Option<&str>,
) -> Result<Map<String, Value>, Refusal> {
    let mut omitted: Vec<&str> = vec![TAGS_PROPERTY];
    if let Some((property, _)) = descriptor.name {
        omitted.push(property);
    }
    if let Identity::Declared(property) = descriptor.identity {
        omitted.push(property);
    }
    if let Some(property) = descriptor.parent_property {
        omitted.push(property);
    }
    for (property, _) in descriptor.keyed_maps {
        omitted.push(property);
    }
    let mut request = agentcore_members(declared, &[], &omitted)?;
    for (property, member) in descriptor.keyed_maps {
        if let Some(map) = declared.get(*property).and_then(Value::as_object) {
            let mut carried = Map::new();
            for (key, value) in map {
                let value = camel_cased(value, 0)?;
                let value = if descriptor.text_valued_maps {
                    with_text_leaves(value, MAX_PROPERTY_DEPTH)
                } else {
                    value
                };
                carried.insert(key.clone(), value);
            }
            request.insert((*member).to_string(), Value::Object(carried));
        }
    }
    if let (Some((_, member)), Some(name)) = (descriptor.name, name) {
        request.insert(member.to_string(), Value::String(name.to_string()));
    }
    Ok(request)
}

/// How deep into a declared property this marshalling descends.
///
/// The document below is the TEMPLATE's, so how deeply it nests is the stack author's
/// choice, and recursion on a caller-controlled depth is what a bound is for: past this
/// depth the subtree is carried exactly as it came, which is what the request would hold if
/// nothing marshalled it at all. It is far past the nesting a template of this family
/// carries and is stated so no declaration can drive the walk deeper than this.
const MAX_PROPERTY_DEPTH: usize = 64;

/// One declared value with every scalar LEAF as its own textual spelling
/// ([`crate::state::scalar_text`]): the marshalling a property whose schema types its values
/// as strings goes through, so a number or a boolean a template states inside one reaches
/// the service as text.
///
/// Objects and arrays are the structure of the property and are kept, walked to the leaves
/// so a nested value is marshalled the way a top-level one is. A null leaf has no textual
/// spelling — JSON's null is the absence of a value rather than a value — so it is carried
/// as it came, and so is a subtree at `remaining_depth` zero.
fn with_text_leaves(value: Value, remaining_depth: usize) -> Value {
    let Some(deeper) = remaining_depth.checked_sub(1) else {
        return value;
    };
    match value {
        Value::Object(members) => Value::Object(
            members
                .into_iter()
                .map(|(name, member)| (name, with_text_leaves(member, deeper)))
                .collect(),
        ),
        Value::Array(values) => Value::Array(
            values
                .into_iter()
                .map(|element| with_text_leaves(element, deeper))
                .collect(),
        ),
        Value::Null => Value::Null,
        scalar => match crate::state::scalar_text(&scalar) {
            Some(text) => Value::String(text),
            None => scalar,
        },
    }
}

/// One URI with its labels bound: the parent's identifier and the resource's own, each
/// escaped as a single path segment ([`percent_encoded`]) so a value carrying URI structure
/// addresses one resource rather than another path.
fn bound_uri(uri: &str, parent: &str, own: &str) -> String {
    uri.replace("{parent}", &percent_encoded(parent))
        .replace("{id}", &percent_encoded(own))
}

/// The physical resource id of one of these resources: the identifier it was created under,
/// or — for a type whose every call binds the resource it lives under BESIDE it — the pair of
/// the two, which is the type's primary identifier.
fn estate_identity(descriptor: &Descriptor, parent: &str, own: &str) -> String {
    match descriptor.parent_property {
        Some(_) => template::composite_identity_pair(parent, own),
        None => own.to_string(),
    }
}

/// The parent's identifier and the LABEL the resource's own calls bind, read back out of a
/// physical id ([`estate_identity`]); `None` for a value that is not one of this type's
/// identities, which is what keeps a call from being addressed with a value of another shape.
///
/// For a type whose identity is the ARN the control plane minted, that label is the ARN's
/// last path segment — the identifier the ARN carries, which is what its own calls take.
fn estate_identity_parts(descriptor: &Descriptor, identity: &str) -> Option<(String, String)> {
    let (parent, own) = match descriptor.parent_property {
        Some(_) => template::composite_identity_pair_parts(identity)
            .map(|(parent, own)| (parent.to_string(), own.to_string()))?,
        None => (String::new(), identity.to_string()),
    };
    let own = match descriptor.identity {
        Identity::MintedArn(_) => referenced_identifier(&own).to_string(),
        Identity::Minted(_) | Identity::Named | Identity::Declared(_) => own,
    };
    Some((parent, own))
}

/// Why the control plane put a resource in the status it reports, as that family's own answer
/// spells it.
fn diagnosis(answered: &Value, reported: Diagnosis) -> Option<String> {
    match reported {
        Diagnosis::FailureReason => reported_text(answered, FAILURE_REASON_MEMBER),
        Diagnosis::StatusReason => reported_text(answered, STATUS_REASON_MEMBER),
        Diagnosis::StatusReasons => status_reasons(answered),
        Diagnosis::None => None,
    }
}

/// Every resource of this family, so a check that must hold for all of them is made for all
/// of them — and so adding a type to the enum adds it to those checks.
#[cfg(test)]
const EVERY_ESTATE_RESOURCE: &[Resource] = &[
    Resource::BrowserProfile,
    Resource::ConfigurationBundle,
    Resource::ConsentPortal,
    Resource::Dataset,
    Resource::Evaluator,
    Resource::GatewayRateLimit,
    Resource::GatewayRule,
    Resource::Oauth2CredentialProvider,
    Resource::OnlineEvaluationConfig,
    Resource::Policy,
    Resource::PolicyEngine,
    Resource::AttachedPolicy,
    Resource::RuntimeEndpoint,
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The published names and the `(attribute, member)` pairs the arms read an answer with
    /// are two spellings of one list — the catalogue takes a static slice, the arms take the
    /// pairs — so a name added to one and not the other would make a resource answer an
    /// attribute its type's schema does not declare, or the reverse.
    #[test]
    fn attribute_names_are_the_descriptors_attributes() {
        for resource_kind in EVERY_ESTATE_RESOURCE {
            let published = resource_kind.attribute_names();
            let read: Vec<&str> = resource_kind
                .descriptor()
                .attributes
                .iter()
                .map(|(attribute, _)| *attribute)
                .collect();
            assert_eq!(
                published, read,
                "case {resource_kind:?}: expected the published names to be the attributes \
                 the arms read off an answer ({read:?}), got {published:?}"
            );
        }
    }

    /// Those names are in the order the attribute map holds them, which is the order the
    /// return-value catalogue and the resource schema are both built in.
    #[test]
    fn attribute_names_are_in_the_order_the_attribute_map_holds_them() {
        for resource_kind in EVERY_ESTATE_RESOURCE {
            let published = resource_kind.attribute_names();
            let mut sorted = published.to_vec();
            sorted.sort_unstable();
            assert_eq!(
                published, sorted,
                "case {resource_kind:?}: expected the names in attribute-map order, got \
                 {published:?}"
            );
        }
    }

    /// A type whose every call binds the resource it lives under states that parent, and the
    /// identity it is addressed by is the PAIR of the two — which is what the deletes and the
    /// reads split back apart.
    #[test]
    fn a_child_resources_identity_is_the_pair_its_calls_bind() {
        for resource_kind in EVERY_ESTATE_RESOURCE {
            let descriptor = resource_kind.descriptor();
            let identity = estate_identity(&descriptor, "a-parent", "an-own-id");
            let parts = estate_identity_parts(&descriptor, &identity);
            let expected = Some(("a-parent".to_string(), "an-own-id".to_string()));
            let expected = match descriptor.parent_property {
                Some(_) => expected,
                None => Some((String::new(), "an-own-id".to_string())),
            };
            assert_eq!(
                parts, expected,
                "case {resource_kind:?}: expected the identity {identity:?} to split into \
                 {expected:?}, got {parts:?}"
            );
        }
    }

    /// Every label of every call of every type is bound: a `{parent}` or an `{id}` left in a
    /// URI would address a path that names no resource at all.
    #[test]
    fn every_call_binds_every_label_it_carries() {
        for resource_kind in EVERY_ESTATE_RESOURCE {
            let descriptor = resource_kind.descriptor();
            for call in [descriptor.create, descriptor.read, descriptor.delete] {
                let bound = bound_uri(call.uri, "a-parent", "an-own-id");
                assert!(
                    !bound.contains('{') && !bound.contains('}'),
                    "case {:?}: expected {:?} to bind every label, got {bound:?}",
                    resource_kind,
                    call.operation
                );
            }
        }
    }
}
