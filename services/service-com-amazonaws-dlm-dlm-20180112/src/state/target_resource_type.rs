// SPDX-License-Identifier: CC0-1.0

//! Which configuration members a policy may state for what it TARGETS.
//!
//! `PolicyDetails$ResourceTypes` is "the target resource type for snapshot and
//! AMI lifecycle policies. Use `VOLUME` to create snapshots of individual
//! volumes or use `INSTANCE` to create multi-volume snapshots from the volumes
//! for an instance", and `Parameters` states what follows from it: "The set of
//! valid parameters depends on the combination of policy type and target
//! resource type" (`smithy_query(query="shape", shape="PolicyDetails")` and
//! `smithy_query(query="shape", shape="Parameters")`).
//!
//! Several configuration members are documented for policies that target ONE of
//! those two resource types only, so a request stating one for a policy that
//! targets the other states a configuration the service cannot apply — the
//! "invalid parameters" the write operations model `InvalidRequestException`
//! for. It is refused before anything is stored, so no stored policy carries a
//! member the resource type it targets admits nowhere and no read reports one.
//!
//! WHICH member states the target is decided by the kind of policy, exactly as
//! it is for the `resourceTypes` filter
//! ([`super::LifecyclePolicyRecord::target_resource_types`]):
//! a CUSTOM policy states it as `PolicyDetails$ResourceTypes`, and a DEFAULT
//! policy as the kind of default policy it is — `CreateLifecyclePolicyRequest$
//! DefaultPolicy` or `PolicyDetails$ResourceType`, "To create a default policy
//! for EBS snapshots ... specify `VOLUME` ... To create a default policy for
//! EBS-backed AMIs ... specify `INSTANCE`". `DefaultPolicyTypeValues` and
//! `ResourceTypeValues` are two enums spelling the same two resource types
//! (`VOLUME`, `INSTANCE`), so one list of restricted members is judged against
//! whichever member the policy's kind states its target in.
//!
//! The members, each with the target its own documentation admits
//! (`smithy_query(query="shape", shape="Schedule")`,
//! `smithy_query(query="shape", shape="CreateRule")`,
//! `smithy_query(query="shape", shape="Parameters")` and
//! `smithy_query(query="shape", shape="Exclusions")`):
//!
//! * `Schedule$VariableTags` — "[AMI policies and snapshot policies that target
//!   instances only] ... Variable tags are only valid for EBS Snapshot
//!   Management – Instance policies", so the policies that take it target
//!   instances;
//! * `CreateRule$Scripts` — "[Custom snapshot policies that target instances
//!   only] Specifies pre and/or post scripts for a snapshot lifecycle policy
//!   that targets instances", stated inside a schedule's `CreateRule`;
//! * `Schedule$ArchiveRule` — "[Custom snapshot policies that target volumes
//!   only] The snapshot archiving rule for the schedule";
//! * `Parameters$ExcludeBootVolume` — "[Custom snapshot policies that target
//!   instances only] Indicates whether to exclude the root volume from
//!   multi-volume snapshot sets";
//! * `Parameters$ExcludeDataVolumeTags` — "[Custom snapshot policies that target
//!   instances only] The tags used to identify data (non-root) volumes to
//!   exclude from multi-volume snapshot sets";
//! * `Exclusions$ExcludeBootVolumes` — "[Default policies for EBS snapshots
//!   only] Indicates whether to exclude volumes that are attached to instances
//!   as the boot volume", so the policies that take it are the default policies
//!   for EBS snapshots, which target volumes;
//! * `Exclusions$ExcludeVolumeTypes` — "[Default policies for EBS snapshots
//!   only] Specifies the volume types to exclude", by that same reading;
//! * `Exclusions$ExcludeTags` — "[Default policies for EBS-backed AMIs only]
//!   Specifies whether to exclude volumes that have specific tags", so the
//!   policies that take it are the default policies for EBS-backed AMIs, which
//!   target instances.
//!
//! Those are every member a policy's configuration carries whose own
//! documentation names one of the two targets: the shapes it is built from
//! (`PolicyDetails`, `Schedule`, the `CreateRule`, the `Parameters` and the
//! `Exclusions` a configuration nests, and the rules each of those nests in
//! turn) carry no other such sentence, so an entry joins the list only when the
//! model documents another member for one target.
//!
//! What those sentences say about the policy TYPE or KIND that takes a member is
//! a different member of the configuration (`PolicyDetails$PolicyType`, and
//! whether the policy is a default one) and is not judged here: this module
//! judges the target resource type alone, which is the fact the refusal names.
//! The type a policy manages is judged by
//! [`WrittenConfiguration::policy_type_violation`] (in [`super::policy_type`])
//! after this rule runs, and the members a policy of one KIND may not state at
//! all by [`custom_policy_only_violation`](super::custom_policy_only_violation)
//! and
//! [`DefaultPolicyOnlyRequest::violation`](super::DefaultPolicyOnlyRequest::violation)
//! before it. The configuration itself, the predicates that read a member out
//! of it, the table walk and the refusal wording are the ones every dimension
//! shares ([`super::configuration_members`]).
//!
//! A configuration that states no target has none to judge a member against —
//! an event-based policy configures an `EventSource` and `Actions` instead — so
//! nothing is refused for one.

use super::configuration_members::*;
use super::*;

/// The resource type a policy targets to "create snapshots of individual
/// volumes" (`smithy_query(query="shape", shape="ResourceTypeValues")`, whose
/// members are `VOLUME` and `INSTANCE`).
///
/// A CUSTOM policy states it as `PolicyDetails$ResourceTypes` and a DEFAULT
/// policy as the kind of default policy it is
/// ([`VOLUME_DEFAULT_POLICY_TYPE`]), which is the default policy "for EBS
/// snapshots": `DefaultPolicyTypeValues` spells the same resource type with the
/// same token, so this is the one constant both are compared against.
const VOLUME_TARGET: &str = "VOLUME";

/// The resource type a policy targets to "create multi-volume snapshots from the
/// volumes for an instance", which for a DEFAULT policy
/// ([`INSTANCE_DEFAULT_POLICY_TYPE`]) is the default policy "for EBS-backed
/// AMIs".
const INSTANCE_TARGET: &str = "INSTANCE";

/// The target a member documented for instances admits, as the one-element set
/// of admitted values its table entry carries.
const INSTANCES_ONLY: &[&str] = &[INSTANCE_TARGET];

/// The same for a member documented for volumes.
const VOLUMES_ONLY: &[&str] = &[VOLUME_TARGET];

/// The member of the policy's configuration this dimension is judged on, as the
/// refusal names it: `PolicyDetails$ResourceTypes` for a custom policy and the
/// identically spelled kind of default policy for a default one, which are two
/// spellings of the resource type the policy targets.
const DECIDING_MEMBER: &str = "Resource Type";

/// Every configuration member documented for one target resource type only, in
/// the order the configuration declares them: the `Schedules` members first,
/// then the `Parameters` ones and then the `Exclusions` ones (`PolicyDetails`
/// declares `Schedules` before `Parameters` before `Exclusions`), each in the
/// order its own shape declares it — which is the order the refusal names them
/// in. Each entry's `name` is the member's own model name, which the refusal
/// spells through the structure that carries it, the request BODY `Exclusions`
/// included.
///
/// No entry of this table contains another: every member it judges is stated
/// inside a structure whose own documentation names no target, so none of them
/// is reported through a container instead.
const TARGET_RESTRICTED_MEMBERS: [RestrictedMember; 8] = [
    RestrictedMember {
        name: "VariableTags",
        admitted: INSTANCES_ONLY,
        container: None,
        stated: variable_tags_stated,
    },
    RestrictedMember {
        name: "Scripts",
        admitted: INSTANCES_ONLY,
        container: None,
        stated: scripts_stated,
    },
    RestrictedMember {
        name: "ArchiveRule",
        admitted: VOLUMES_ONLY,
        container: None,
        stated: archive_rule_stated,
    },
    RestrictedMember {
        name: "ExcludeBootVolume",
        admitted: INSTANCES_ONLY,
        container: None,
        stated: exclude_boot_volume_stated,
    },
    RestrictedMember {
        name: "ExcludeDataVolumeTags",
        admitted: INSTANCES_ONLY,
        container: None,
        stated: exclude_data_volume_tags_stated,
    },
    RestrictedMember {
        name: "ExcludeBootVolumes",
        admitted: VOLUMES_ONLY,
        container: None,
        stated: exclude_boot_volumes_stated,
    },
    RestrictedMember {
        name: "ExcludeVolumeTypes",
        admitted: VOLUMES_ONLY,
        container: None,
        stated: exclude_volume_types_stated,
    },
    RestrictedMember {
        name: "ExcludeTags",
        admitted: INSTANCES_ONLY,
        container: None,
        stated: exclude_tags_stated,
    },
];

impl WrittenConfiguration<'_> {
    /// Why Amazon Data Lifecycle Manager refuses the configuration this request
    /// states for what the policy TARGETS, or `None` when every member it
    /// states is one the target resource type admits.
    ///
    /// The members judged are the ones listed in this module's documentation,
    /// and they are judged against the target of the policy the request writes:
    /// the one the request itself states for a create, and for an update the
    /// one the addressed policy holds, which it cannot change. A request that
    /// states a member documented for the other target is refused naming that
    /// target and every member refused for it, and nothing else of the request.
    ///
    /// Both write paths run it before the first write, so neither an accepted
    /// create nor an accepted update can leave a policy carrying such a member.
    pub fn target_resource_type_violation(&self) -> Option<InvalidRequestException> {
        let targets = self.targets();
        if targets.is_empty() {
            return None;
        }
        let refused = self.refused(&TARGET_RESTRICTED_MEMBERS, &targets);
        (!refused.is_empty())
            .then(|| parameters_invalid_for(DECIDING_MEMBER, &targets, &refused))
    }

    /// Every resource type the policy this request writes targets: the one kind
    /// of default policy it is, else the types its configuration's
    /// `ResourceTypes` names. The two are ALTERNATIVES, by the kind of policy —
    /// the same reading a stored policy's target is reported by
    /// ([`super::LifecyclePolicyRecord::target_resource_types`]).
    ///
    /// The configuration read is the one the facts are the policy's own in
    /// ([`WrittenConfiguration::judged_details`]): the replacement this request
    /// states, else the configuration the policy already holds, so an update
    /// that states no replacement is judged against the target the policy keeps
    /// rather than against no target at all.
    fn targets(&self) -> Vec<&str> {
        if let Some(resource_type) = self.default_policy_resource_type {
            return vec![resource_type];
        }
        self.judged_details()
            .and_then(|details| details.resource_types.as_deref())
            .map(|types| types.iter().map(String::as_str).collect())
            .unwrap_or_default()
    }
}
