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
//! ## Which families carry tags
//!
//! A family of this control plane carries tags exactly when its OWN CREATE takes a
//! `tags` map ([`TAGGABLE_ARN_RESOURCES`]): that map is the set its create persisted, so
//! the tag plane is where a client reads it back, adds to it and removes from it. A
//! family whose create takes no such member holds no tag set at all, and a tag call
//! naming one is refused as a type this plane does not tag
//! ([`tagging_unsupported_type`]).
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
//! Which answer such a path earns is decided by the resource it ADDRESSES, not by the one
//! leading it. A POLICY is the other sub-resource this service publishes a nested ARN for
//! ([`policy_arn`]), and its own create takes no tag set at all, so this plane tags no
//! policy: an ARN nesting one earns the TYPE refusal ([`UNTAGGED_NESTED_ARN_RESOURCES`])
//! rather than its engine's tag set, whether or not that policy exists. A path nesting a
//! sub-resource type this service publishes nothing under names no resource at all, and so
//! resolves to nothing (the 404 above).

use super::*;
use crate::ops::types::ServiceQuotaExceededException;

/// Every ARN resource type whose resources carry a tag plane.
///
/// The operation's own documentation states the families: the feature "is currently
/// available only for AgentCore Runtime, Browser, Browser Profile, Code Interpreter
/// tool, and Gateway" (`smithy_query(query="doc",shape="TagResource")`), and three more
/// families are served on RECORDED behaviour: a memory, a configuration bundle and a
/// policy engine are each answered with HTTP 200 and the tag set that family's create
/// persisted rather than refused, so for those three the documented list is the narrower,
/// stale statement — the same way the browser and the code interpreter are
/// policy-carrying in [`POLICY_CARRYING_TARGETS`]. Each of the three takes a tag set on
/// its own create
/// (`smithy_query(query="shape",shape="CreateMemoryInput,CreateConfigurationBundleRequest,CreatePolicyEngineRequest")`),
/// which is what a later recording of another such family would be read against: a family
/// this plane has not been observed serving stays refused, whatever its create declares.
///
/// Each family is addressed under the ARN type its own `*Arn` pattern publishes, and
/// the two sandbox families carry two spellings each — the customer-created one and
/// the one this service provides
/// (`smithy_query(query="shape",shape="BrowserArn,CodeInterpreterArn")`:
/// `browser(-custom)?` and `code-interpreter(-custom)?`).
///
/// The bare sandbox spellings are listed as taggable and resolve nothing: the sandbox a
/// service-owned ARN names is published under the service's own account segment, and
/// `TaggableResourcesArn` admits only `[0-9]{12}` there
/// (`smithy_query(query="shape",shape="TaggableResourcesArn")`), so no request this
/// plane can carry names one.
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

/// The nested resource types this service PUBLISHES an ARN for whose own create takes no
/// `tags` map: a POLICY of a policy engine, whose create declares no such member
/// (`smithy_query(query="shape",shape="CreatePolicyRequest")`).
///
/// A path nesting one addresses a resource of this service that carries no tag set, so the
/// refusal is the TYPE's ([`tagging_unsupported_type`]) and does not depend on whether that
/// resource exists — unlike a path nesting a type this service publishes nothing under,
/// which names no resource at all and so resolves to nothing.
const UNTAGGED_NESTED_ARN_RESOURCES: &[&str] = &[ARN_TYPE_POLICY];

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

/// The SUB-RESOURCE a resource path nests, read off the id part of the path: the
/// identifier of the resource it lives under, the ARN resource type the nested resource
/// is published as, and its own identifier — the one further `<type>/<id>` pair a
/// `TaggableResourcesArn` can carry
/// (`runtime/{agentRuntimeId}/runtime-endpoint/{endpointName}` — [`runtime_endpoint_arn`],
/// `policy-engine/{policyEngineId}/policy/{policyId}` — [`policy_arn`]).
///
/// `None` for an id part that nests nothing (the leading resource itself) and for one
/// that nests a deeper path: this service publishes no resource under a deeper one, so
/// such a value names nothing rather than the resource that happens to lead it.
///
/// ONE reading of the nesting, so the two nested forms this service publishes cannot be
/// read apart: a sub-resource with a tag set of its own is reached through it
/// ([`Self::resource_tags`]) and one whose type carries none is refused through it
/// ([`UNTAGGED_NESTED_ARN_RESOURCES`]).
fn nested_sub_resource(resource_id: &str) -> Option<(&str, &str, &str)> {
    let (parent_id, nested) = resource_id.split_once('/')?;
    let (nested_type, nested_id) = nested.split_once('/')?;
    (!parent_id.is_empty()
        && !nested_type.is_empty()
        && !nested_id.is_empty()
        && !nested_id.contains('/'))
    .then_some((parent_id, nested_type, nested_id))
}

impl ComAmazonawsBedrockagentcorecontrolAmazonbedrockagentcorecontrolState {
    /// What `resource_arn` resolves to for the tag plane: the key the resource's tag
    /// set is reached under, or which refusal the ARN earns (see the module docs and
    /// [`TagTarget`]).
    ///
    /// The ARN is resolved rather than parsed loosely: the resource part is the PATH it
    /// carries, whose leading pair names the family and whose further pair nests a
    /// sub-resource of it (see the module docs), and the whole ARN must be the one this
    /// service publishes for that resource in the Region the request was signed for —
    /// which is that path in this emulator's own partition, account and Region, the form
    /// every `*_arn` reading of this service's patterns renders ([`runtime_arn`],
    /// [`runtime_endpoint_arn`], [`gateway_arn`], [`memory_arn`], [`policy_engine_arn`] and
    /// their siblings) — so a partition, account or Region that is not this emulator's
    /// names no resource here.
    ///
    /// Whether this service HOLDS the resource that path names is the one question
    /// [`Self::resource_tags`] answers, so the tag set a call is served against and the
    /// resolution that admitted the call cannot disagree.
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
        // A path nesting a resource type of this service whose own create takes no tag set
        // is answered on that TYPE, as every other untagged family is, and does not depend
        // on whether the resource it names exists.
        if nested_sub_resource(resource_id).is_some_and(|(_, nested_type, _)| {
            UNTAGGED_NESTED_ARN_RESOURCES.contains(&nested_type)
        }) {
            return TagTarget::OutOfScope;
        }
        let published = ::engine::emulator_arn(ARN_SERVICE, region, resource);
        if published == resource_arn && self.resource_tags(resource).is_some() {
            TagTarget::Resolved(resource.to_string())
        } else {
            TagTarget::Absent
        }
    }

    /// The tag set the resource `target` names carries, as the record that resource
    /// lives on holds it; `None` for a path naming no resource this service still holds.
    ///
    /// `target` is the resource PATH the ARN carried, so a nested sub-resource reaches
    /// its OWN map rather than its parent's (see the module docs).
    ///
    /// A resource the clock already owes a removal is on its way out, so its tag set is
    /// reached no more than that of a resource that is gone: a tag written on it would be
    /// gone at an instant no caller chose.
    pub fn resource_tags(&self, target: &str) -> Option<&BTreeMap<String, String>> {
        let (resource_type, resource_id) = target.split_once('/')?;
        match (resource_type, nested_sub_resource(resource_id)) {
            // The ARN nests an endpoint under its runtime, so what it addresses is that
            // endpoint: it resolves only when the runtime still holds an endpoint of
            // that name.
            (POLICY_TARGET_RUNTIME, Some((runtime, RUNTIME_ENDPOINT_ARN_RESOURCE, endpoint))) => {
                self.agent_runtimes
                    .get(runtime)
                    .filter(|record| !record.is_deleting())
                    .and_then(|record| record.endpoints.get(endpoint))
                    .map(|endpoint| &endpoint.tags)
            }
            (POLICY_TARGET_RUNTIME, None) => self
                .agent_runtimes
                .get(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|record| &record.tags),
            (POLICY_TARGET_GATEWAY, None) => self
                .gateways
                .get(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|record| &record.tags),
            (MEMORY_ARN_RESOURCE, None) => self
                .memories
                .get(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|record| &record.tags),
            // A browser, a code interpreter and a configuration bundle are each removed by
            // their own delete rather than on the clock, so the one a path resolves is
            // the one this account still holds.
            (BROWSER_ARN_RESOURCE, None) => {
                self.browsers.get(resource_id).map(|record| &record.tags)
            }
            (BROWSER_PROFILE_ARN_RESOURCE, None) => self
                .browser_profiles
                .get(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|record| &record.tags),
            (CODE_INTERPRETER_ARN_RESOURCE, None) => self
                .code_interpreters
                .get(resource_id)
                .map(|record| &record.tags),
            (ARN_TYPE_CONFIGURATION_BUNDLE, None) => self
                .configuration_bundles
                .get(resource_id)
                .map(|record| &record.tags),
            (ARN_TYPE_POLICY_ENGINE, None) => self
                .policy_engines
                .get(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|record| &record.tags),
            // A path of a form this service publishes no resource under, and the sandboxes
            // this service provides, whose ARN this plane cannot carry (see
            // [`TAGGABLE_ARN_RESOURCES`]).
            _ => None,
        }
    }

    /// The tag set the resource `target` names carries, to write: the one map the
    /// resource's own record holds, so a tag write and every read of that resource see
    /// one tag set. A nested sub-resource is written on its own map, which leaves its
    /// parent's alone (see the module docs).
    ///
    /// The same resolution [`Self::resource_tags`] reads with, so no resource is written
    /// that a read of the same path does not report.
    pub fn resource_tags_mut(&mut self, target: &str) -> Option<&mut BTreeMap<String, String>> {
        let (resource_type, resource_id) = target.split_once('/')?;
        match (resource_type, nested_sub_resource(resource_id)) {
            (POLICY_TARGET_RUNTIME, Some((runtime, RUNTIME_ENDPOINT_ARN_RESOURCE, endpoint))) => {
                self.agent_runtimes
                    .get_mut(runtime)
                    .filter(|record| !record.is_deleting())
                    .and_then(|record| record.endpoints.get_mut(endpoint))
                    .map(|endpoint| &mut endpoint.tags)
            }
            (POLICY_TARGET_RUNTIME, None) => self
                .agent_runtimes
                .get_mut(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|record| &mut record.tags),
            (POLICY_TARGET_GATEWAY, None) => self
                .gateways
                .get_mut(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|record| &mut record.tags),
            (MEMORY_ARN_RESOURCE, None) => self
                .memories
                .get_mut(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|record| &mut record.tags),
            (BROWSER_ARN_RESOURCE, None) => self
                .browsers
                .get_mut(resource_id)
                .map(|record| &mut record.tags),
            (BROWSER_PROFILE_ARN_RESOURCE, None) => self
                .browser_profiles
                .get_mut(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|record| &mut record.tags),
            (CODE_INTERPRETER_ARN_RESOURCE, None) => self
                .code_interpreters
                .get_mut(resource_id)
                .map(|record| &mut record.tags),
            (ARN_TYPE_CONFIGURATION_BUNDLE, None) => self
                .configuration_bundles
                .get_mut(resource_id)
                .map(|record| &mut record.tags),
            (ARN_TYPE_POLICY_ENGINE, None) => self
                .policy_engines
                .get_mut(resource_id)
                .filter(|record| !record.is_deleting())
                .map(|record| &mut record.tags),
            _ => None,
        }
    }

    /// Materialise every clock-owed removal the tag plane reads across, so a resource
    /// whose removal is already due is gone before a tag call looks for it.
    ///
    /// The removals were owed at this instant whether or not anybody called, which is
    /// why a reporting tag operation performs them too. One call per taggable family
    /// whose delete is owed by the clock rather than performed by the call itself.
    pub fn expire_deleted_taggable_resources(&mut self, now: SystemTime) {
        self.expire_deleted_agent_runtimes(now);
        self.expire_deleted_gateways_and_targets(now);
        self.expire_deleted_memories(now);
        self.expire_deleted_browser_profiles(now);
        self.expire_deleted_policy_engines_and_policies(now);
    }
}
