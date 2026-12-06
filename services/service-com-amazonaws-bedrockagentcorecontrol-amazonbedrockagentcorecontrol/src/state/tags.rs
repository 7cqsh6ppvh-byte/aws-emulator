// SPDX-License-Identifier: CC0-1.0

//! The TAGS a resource of this control plane carries: where the tag plane's three
//! operations read and write them, and the resolution of the ARN a request addresses
//! a resource by.
//!
//! A tag belongs to the resource it is on, so it is not stored in a plane of its own:
//! every taggable family already keeps the `tags` map its own create persisted on its
//! record, and the tag plane reads and writes exactly that map. So a tag written
//! through `TagResource` is the same tag a read of the resource reports, and a tag set
//! disappears with the resource that carried it — "when a resource is deleted, the tags
//! associated with that resource are also deleted"
//! (`smithy_query(query="doc",shape="TagResource")`) — without anything having to sweep
//! a second store.
//!
//! ## What the ARN a request addresses resolves to
//!
//! The resource TYPE the ARN carries decides which of four answers a tag call gets
//! ([`TagTarget`]), on the same rule the resource-policy plane of this service is
//! resolved by ([`ResourcePolicyTarget`]), because the conditions a client branches on
//! have different remedies:
//!
//! * a type whose resources carry tags ([`TAGGABLE_ARN_RESOURCES`]), naming a resource
//!   this service holds — the tags are written, reported or removed;
//! * such a type naming no resource this service holds — the 404 this plane answers,
//!   carrying the error code `NotFoundException` ([`tagged_resource_not_found`]):
//!   address a resource that exists;
//! * another resource type OF THIS SERVICE ([`AGENTCORE_RESOURCE_TYPES`]) — the
//!   modelled `ValidationException`: that resource takes no tags through this plane, so
//!   the request is what has to change;
//! * an ARN naming no resource type of this service at all — the modelled
//!   `AccessDeniedException`: nothing of this account is addressed, so the call is
//!   denied rather than reported on.
//!
//! A resource whose deletion has already been ACCEPTED resolves to nothing either: the
//! removal is owed by the clock, so a tag written on it would be gone at an instant no
//! caller chose, and the tags it carried are already on their way out with it.
//!
//! ## A NESTED resource the ARN addresses
//!
//! The resource part of a `TaggableResourcesArn` is a PATH: one `<type>/<id>` pair
//! followed by any number of sub-resource pairs
//! (`([a-z-]+/[^/]+)(?:/[a-z-]+/[^/]+)*`,
//! `smithy_query(query="shape",shape="TaggableResourcesArn")`). So an ARN that nests a
//! sub-resource under its parent addresses THE SUB-RESOURCE, and the tag set it is
//! served against is that sub-resource's own record's — not the parent's, and not a
//! parent whose id happens to carry slashes. An agent runtime's endpoint is the
//! sub-resource this service publishes such an ARN for ([`runtime_endpoint_arn`]), and
//! it carries a tag map of its own ([`AgentRuntimeEndpointRecord`]), so the two tag sets
//! are independent: a write against the runtime's ARN leaves every endpoint's alone, and
//! a write against an endpoint's ARN leaves the runtime's alone.
//!
//! A POLICY is the other sub-resource this service publishes a nested ARN for
//! ([`policy_arn`]), and its own create takes no tag set at all, so this plane tags no
//! policy: an ARN nesting one is the type refusal rather than its engine's tag set.

use super::*;
use crate::ops::types::ServiceQuotaExceededException;

/// Every ARN resource type whose resources carry a tag plane.
///
/// The operation's own documentation states the families: the feature "is currently
/// available only for AgentCore Runtime, Browser, Browser Profile, Code Interpreter
/// tool, and Gateway" (`smithy_query(query="doc",shape="TagResource")`). A MEMORY is
/// served exactly like a gateway, though — recorded behaviour answers a memory ARN
/// with HTTP 200 and the memory's own tag set, the set `CreateMemory.tags` persisted
/// plus whatever this plane has written since — so the documented list is the
/// narrower, stale statement and a memory is taggable here, the same way the browser
/// and the code interpreter are policy-carrying in [`POLICY_CARRYING_TARGETS`].
/// Each family is addressed under the ARN type its own `*Arn` pattern publishes, and
/// the two sandbox families carry two spellings each — the customer-created one and
/// the one this service provides
/// (`smithy_query(query="shape",shape="BrowserArn,CodeInterpreterArn")`:
/// `browser(-custom)?` and `code-interpreter(-custom)?`).
///
/// The bare spellings are listed as taggable and resolve nothing: the sandbox a
/// service-owned ARN names is published under the service's own account segment, and
/// `TaggableResourcesArn` admits only `[0-9]{12}` there
/// (`smithy_query(query="shape",shape="TaggableResourcesArn")`), so no request this
/// plane can carry names one.
///
/// A CONFIGURATION BUNDLE is taggable for the same reason a memory is: its own create
/// takes a tag set (`CreateConfigurationBundle$tags`,
/// `smithy_query(query="operation",operation="CreateConfigurationBundle")`), and recorded
/// behaviour answers a bundle ARN with HTTP 200 and that set rather than refusing the
/// type — so the documented list is the narrower, stale statement here too. A POLICY
/// ENGINE is listed on that same reading: `CreatePolicyEngine` takes a `tags` map of its
/// own (`smithy_query(query="operation",operation="CreatePolicyEngine")`), so an engine is
/// a tag-carrying resource of this service and the set its create persisted is what this
/// plane reports, writes and removes from.
pub const TAGGABLE_ARN_RESOURCES: &[&str] = &[
    POLICY_TARGET_RUNTIME,
    POLICY_TARGET_GATEWAY,
    MEMORY_ARN_RESOURCE,
    BROWSER_ARN_RESOURCE,
    SYSTEM_BROWSER_ARN_RESOURCE,
    BROWSER_PROFILE_ARN_RESOURCE,
    CODE_INTERPRETER_ARN_RESOURCE,
    SYSTEM_CODE_INTERPRETER_ARN_RESOURCE,
    ARN_TYPE_CONFIGURATION_BUNDLE,
    ARN_TYPE_POLICY_ENGINE,
];

/// How many tags one resource holds at most: `TagsMap`'s own ceiling, which the
/// request member carrying a whole tag set is bounded by
/// (`smithy_query(query="shape",shape="TagsMap")` — `len 0..50`).
///
/// It bounds the SET A RESOURCE CARRIES, not one request: a caller tagging in several
/// calls meets the modelled quota rather than growing a resource's tag set past what
/// `ListTagsForResource` can report.
pub const MAX_TAGS_PER_RESOURCE: usize = 50;

/// What the ARN a tag request addressed resolves to — the one classification every
/// tag operation branches on, so none of them answers an ARN differently from the
/// others (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagTarget {
    /// The resource the ARN names, which this service holds and whose type carries
    /// tags: the key its tag set is reached under (`<arn resource type>/<id>`).
    Resolved(String),
    /// A taggable resource type, naming no resource this service holds in the Region
    /// the request was signed for.
    Absent,
    /// A resource type of this service whose resources this plane does not tag.
    OutOfScope,
    /// An ARN naming no resource type of this service at all.
    Unrecognized,
}

/// The not-found answer the tag plane serves for a `resourceArn` it resolves no
/// resource of this account for: HTTP 404 with the error code `NotFoundException`.
///
/// That code is what this plane ANSWERS. The model declares
/// `ResourceNotFoundException` for the three operations
/// (`smithy_query(query="operation",operation="ListTagsForResource,TagResource,UntagResource")`)
/// and no shape named `NotFoundException` at all, so the answer is served through the
/// crate's own not-found channel ([`crate::scaffolded::Scaffolded::not_found`]) rather
/// than renamed to the modelled shape: the code a client branches on is the one the
/// service answers.
///
/// The sentence has no variable part — the ARN is the caller's own value and the
/// remedy, address a resource that exists, does not depend on it — so one answer covers
/// every ARN this plane resolves nothing for, whichever of the three operations asked,
/// and a resource that has been deleted is answered exactly like an id that never
/// existed. It is NOT the sentence the resource-policy plane of this service answers for
/// an unresolvable ARN ([`resource_arn_not_found`]): the two planes are served by
/// different components and word it differently.
pub fn tagged_resource_not_found<E>() -> crate::scaffolded::Scaffolded<E> {
    crate::scaffolded::Scaffolded::not_found(TAGGED_RESOURCE_NOT_FOUND)
}

/// How the tag plane words an ARN it resolves no resource for (see
/// [`tagged_resource_not_found`]).
pub const TAGGED_RESOURCE_NOT_FOUND: &str = "Resource was not found";

/// The modelled validation error for a `resourceArn` that names a resource of this
/// service whose type this plane does not tag.
///
/// It is the member's own refusal ([`field_validation_failed`], the shape this service
/// reports one refused member in), because the remedy is to change the request rather
/// than to create or address anything: no resource of that type takes a tag here,
/// whichever one the ARN named. Shared by every tag operation, so none of them accepts
/// a type another refuses.
pub fn tagging_unsupported_type() -> ValidationException {
    field_validation_failed(
        RESOURCE_ARN_MEMBER,
        "tagging is not supported for this resource type",
    )
}

/// The modelled quota error for a tag write that would leave a resource carrying more
/// tags than [`MAX_TAGS_PER_RESOURCE`].
///
/// `merged` is how many tags the resource would hold once the request's keys were
/// merged into the set it already carries, so the sentence says what the request would
/// have done rather than only what the limit is.
pub fn tag_quota_exceeded(merged: usize) -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: Some(format!(
            "this request would leave the resource holding {merged} tags, more than the \
             maximum of {MAX_TAGS_PER_RESOURCE}"
        )),
    }
}

/// The agent-runtime ENDPOINT a resource path nests, read off the id part of a
/// `runtime/<...>` resource path: the runtime's id and the endpoint's name, for the one
/// nested form this family publishes
/// (`runtime/{agentRuntimeId}/runtime-endpoint/{endpointName}` —
/// [`runtime_endpoint_arn`], `AgentRuntimeEndpointArn`).
///
/// `None` for an id part that nests nothing (the runtime itself) or nests something
/// else: a path of a form this service publishes no resource under names no resource,
/// so it resolves to nothing rather than to the runtime that happens to lead it.
pub fn nested_runtime_endpoint(resource_id: &str) -> Option<(&str, &str)> {
    let (agent_runtime_id, nested) = resource_id.split_once('/')?;
    let (nested_type, endpoint_name) = nested.split_once('/')?;
    (nested_type == RUNTIME_ENDPOINT_ARN_RESOURCE
        && !agent_runtime_id.is_empty()
        && !endpoint_name.is_empty()
        && !endpoint_name.contains('/'))
    .then_some((agent_runtime_id, endpoint_name))
}

/// Whether the id part of a `policy-engine/<...>` resource path NESTS a policy — the one
/// nested form this family publishes
/// (`policy-engine/{policyEngineId}/policy/{policyId}` — [`policy_arn`], `PolicyArn`).
///
/// A predicate rather than the pair it reads, because a nested policy is answered on its
/// TYPE alone (no policy is tagged here, see [`TagTarget`]), so neither the engine nor the
/// policy it names is looked up.
pub fn nests_a_policy(resource_id: &str) -> bool {
    let Some((policy_engine_id, nested)) = resource_id.split_once('/') else {
        return false;
    };
    let Some((nested_type, policy_id)) = nested.split_once('/') else {
        return false;
    };
    nested_type == ARN_TYPE_POLICY
        && !policy_engine_id.is_empty()
        && !policy_id.is_empty()
        && !policy_id.contains('/')
}

impl ComAmazonawsBedrockagentcorecontrolAmazonbedrockagentcorecontrolState {
    /// What `resource_arn` resolves to for the tag plane: the key the resource's tag
    /// set is reached under, or which refusal the ARN earns (see the module docs and
    /// [`TagTarget`]).
    ///
    /// The ARN is resolved rather than parsed loosely: the resource part is the PATH it
    /// carries, whose leading pair names the family and whose further pairs nest a
    /// sub-resource of it (see the module docs), and the whole ARN must be the one this
    /// service publishes for that resource in the Region the request was signed for
    /// ([`runtime_arn`] / [`runtime_endpoint_arn`] / [`gateway_arn`] / [`memory_arn`] /
    /// [`browser_arn`] / [`browser_profile_arn`] / [`code_interpreter_arn`] /
    /// [`configuration_bundle_arn`] / [`policy_engine_arn`]), so a
    /// partition, account or Region that is not this emulator's names no resource here.
    pub fn tag_target(&self, region: &str, resource_arn: &str) -> TagTarget {
        let Some((_, resource)) = resource_arn.rsplit_once(':') else {
            return TagTarget::Unrecognized;
        };
        let Some((resource_type, resource_id)) = resource.split_once('/') else {
            return TagTarget::Unrecognized;
        };
        if !TAGGABLE_ARN_RESOURCES.contains(&resource_type) {
            return if AGENTCORE_RESOURCE_TYPES.contains(&resource_type) {
                TagTarget::OutOfScope
            } else {
                TagTarget::Unrecognized
            };
        }
        // A POLICY nested under its engine is a resource of this service whose own create
        // carries no tag set at all (`CreatePolicy` models no `tags` member,
        // `smithy_query(query="operation",operation="CreatePolicy")`), so this plane tags
        // none of them: the refusal is the type's, as it is for every other untagged
        // family, and does not depend on whether that policy exists.
        if resource_type == ARN_TYPE_POLICY_ENGINE && nests_a_policy(resource_id) {
            return TagTarget::OutOfScope;
        }
        // A resource the clock already owes a removal is on its way out, so the tag
        // plane resolves it no more than a resource that is gone.
        let published = match resource_type {
            POLICY_TARGET_RUNTIME => match nested_runtime_endpoint(resource_id) {
                // The ARN nests an endpoint under its runtime, so what it addresses is
                // that endpoint: it resolves only when the runtime still holds an
                // endpoint of that name.
                Some((agent_runtime_id, endpoint_name)) => self
                    .agent_runtimes
                    .get(agent_runtime_id)
                    .filter(|record| !record.is_deleting())
                    .and_then(|record| record.endpoints.get(endpoint_name))
                    .map(|endpoint| {
                        runtime_endpoint_arn(region, agent_runtime_id, &endpoint.endpoint_name)
                    }),
                None => self
                    .agent_runtimes
                    .get(resource_id)
                    .filter(|record| !record.is_deleting())
                    .map(|_| runtime_arn(region, resource_id)),
            },
            POLICY_TARGET_GATEWAY => self
                .gateways
                .get(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|_| gateway_arn(region, resource_id)),
            MEMORY_ARN_RESOURCE => self
                .memories
                .get(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|_| memory_arn(region, resource_id)),
            BROWSER_ARN_RESOURCE => self
                .browsers
                .get(resource_id)
                .map(|_| browser_arn(region, resource_id)),
            BROWSER_PROFILE_ARN_RESOURCE => self
                .browser_profiles
                .get(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|_| browser_profile_arn(region, resource_id)),
            CODE_INTERPRETER_ARN_RESOURCE => self
                .code_interpreters
                .get(resource_id)
                .map(|_| code_interpreter_arn(region, resource_id)),
            // A bundle is removed by its own delete rather than on the clock, so the
            // one it resolves is the one this account still holds.
            ARN_TYPE_CONFIGURATION_BUNDLE => self
                .configuration_bundles
                .get(resource_id)
                .map(|_| configuration_bundle_arn(region, resource_id)),
            ARN_TYPE_POLICY_ENGINE => self
                .policy_engines
                .get(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|_| policy_engine_arn(region, resource_id)),
            // The sandboxes this service provides are published under an ARN this
            // plane cannot carry (see [`TAGGABLE_ARN_RESOURCES`]).
            _ => None,
        };
        match published {
            Some(published) if published == resource_arn => TagTarget::Resolved(resource.to_string()),
            _ => TagTarget::Absent,
        }
    }

    /// The tag set the resource `target` names carries, as the record that resource
    /// lives on holds it.
    ///
    /// `target` is the resource PATH the ARN carried, so a nested sub-resource reaches
    /// its OWN map rather than its parent's (see the module docs).
    pub fn resource_tags(&self, target: &str) -> Option<&BTreeMap<String, String>> {
        let (resource_type, resource_id) = target.split_once('/')?;
        match resource_type {
            POLICY_TARGET_RUNTIME => match nested_runtime_endpoint(resource_id) {
                Some((agent_runtime_id, endpoint_name)) => self
                    .agent_runtimes
                    .get(agent_runtime_id)
                    .and_then(|record| record.endpoints.get(endpoint_name))
                    .map(|endpoint| &endpoint.tags),
                None => self.agent_runtimes.get(resource_id).map(|r| &r.tags),
            },
            POLICY_TARGET_GATEWAY => self.gateways.get(resource_id).map(|r| &r.tags),
            MEMORY_ARN_RESOURCE => self.memories.get(resource_id).map(|r| &r.tags),
            BROWSER_ARN_RESOURCE => self.browsers.get(resource_id).map(|r| &r.tags),
            BROWSER_PROFILE_ARN_RESOURCE => self.browser_profiles.get(resource_id).map(|r| &r.tags),
            CODE_INTERPRETER_ARN_RESOURCE => self.code_interpreters.get(resource_id).map(|r| &r.tags),
            ARN_TYPE_CONFIGURATION_BUNDLE => {
                self.configuration_bundles.get(resource_id).map(|r| &r.tags)
            }
            ARN_TYPE_POLICY_ENGINE => self.policy_engines.get(resource_id).map(|r| &r.tags),
            _ => None,
        }
    }

    /// The tag set the resource `target` names carries, to write: the one map the
    /// resource's own record holds, so a tag write and every read of that resource see
    /// one tag set. A nested sub-resource is written on its own map, which leaves its
    /// parent's alone (see the module docs).
    pub fn resource_tags_mut(&mut self, target: &str) -> Option<&mut BTreeMap<String, String>> {
        let (resource_type, resource_id) = target.split_once('/')?;
        match resource_type {
            POLICY_TARGET_RUNTIME => match nested_runtime_endpoint(resource_id) {
                Some((agent_runtime_id, endpoint_name)) => self
                    .agent_runtimes
                    .get_mut(agent_runtime_id)
                    .and_then(|record| record.endpoints.get_mut(endpoint_name))
                    .map(|endpoint| &mut endpoint.tags),
                None => self.agent_runtimes.get_mut(resource_id).map(|r| &mut r.tags),
            },
            POLICY_TARGET_GATEWAY => self.gateways.get_mut(resource_id).map(|r| &mut r.tags),
            MEMORY_ARN_RESOURCE => self.memories.get_mut(resource_id).map(|r| &mut r.tags),
            BROWSER_ARN_RESOURCE => self.browsers.get_mut(resource_id).map(|r| &mut r.tags),
            BROWSER_PROFILE_ARN_RESOURCE => {
                self.browser_profiles.get_mut(resource_id).map(|r| &mut r.tags)
            }
            CODE_INTERPRETER_ARN_RESOURCE => {
                self.code_interpreters.get_mut(resource_id).map(|r| &mut r.tags)
            }
            ARN_TYPE_CONFIGURATION_BUNDLE => self
                .configuration_bundles
                .get_mut(resource_id)
                .map(|r| &mut r.tags),
            ARN_TYPE_POLICY_ENGINE => self
                .policy_engines
                .get_mut(resource_id)
                .map(|r| &mut r.tags),
            _ => None,
        }
    }

    /// Materialise every clock-owed removal the tag plane reads across, so a resource
    /// whose removal is already due is gone before a tag call looks for it.
    ///
    /// The removals were owed at this instant whether or not anybody called, which is
    /// why a reporting tag operation performs them too.
    pub fn expire_deleted_taggable_resources(&mut self, now: SystemTime) {
        self.expire_deleted_agent_runtimes(now);
        self.expire_deleted_gateways_and_targets(now);
        self.expire_deleted_memories(now);
        self.expire_deleted_browser_profiles(now);
        self.expire_deleted_policy_engines_and_policies(now);
    }
}
