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
//! The members a policy of one KIND may not state at all are judged by
//! [`custom_policy_only_violation`](super::custom_policy_only_violation) and
//! [`DefaultPolicyOnlyRequest::violation`](super::DefaultPolicyOnlyRequest::violation)
//! before this rule runs.
//!
//! A configuration that states no target has none to judge a member against —
//! an event-based policy configures an `EventSource` and `Actions` instead — so
//! nothing is refused for one.

use super::*;
use crate::ops::types::Parameters;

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

/// One configuration member whose documentation admits one target resource type.
struct TargetRestrictedMember {
    /// The member's own wire name, which is how the refusal names it.
    name: &'static str,
    /// The resource type its documentation admits.
    admitted_target: &'static str,
    /// Whether a request states it, wherever the request carries it.
    stated: fn(&TargetedConfiguration<'_>) -> bool,
}

impl TargetRestrictedMember {
    /// Whether a policy targeting `targets` may state this member: EVERY target
    /// it states has to be the one this member's documentation admits, so a
    /// configuration is judged on everything it really targets rather than on
    /// one of several types it names.
    fn admits(&self, targets: &[&str]) -> bool {
        targets
            .iter()
            .all(|target| *target == self.admitted_target)
    }
}

/// Every configuration member documented for one target resource type only, in
/// the order the configuration declares them: the `Schedules` members first,
/// then the `Parameters` ones and then the `Exclusions` ones (`PolicyDetails`
/// declares `Schedules` before `Parameters` before `Exclusions`), each in the
/// order its own shape declares it — which is the order the refusal names them
/// in.
const TARGET_RESTRICTED_MEMBERS: [TargetRestrictedMember; 8] = [
    TargetRestrictedMember {
        name: "VariableTags",
        admitted_target: INSTANCE_TARGET,
        stated: variable_tags_stated,
    },
    TargetRestrictedMember {
        name: "Scripts",
        admitted_target: INSTANCE_TARGET,
        stated: scripts_stated,
    },
    TargetRestrictedMember {
        name: "ArchiveRule",
        admitted_target: VOLUME_TARGET,
        stated: archive_rule_stated,
    },
    TargetRestrictedMember {
        name: "ExcludeBootVolume",
        admitted_target: INSTANCE_TARGET,
        stated: exclude_boot_volume_stated,
    },
    TargetRestrictedMember {
        name: "ExcludeDataVolumeTags",
        admitted_target: INSTANCE_TARGET,
        stated: exclude_data_volume_tags_stated,
    },
    TargetRestrictedMember {
        name: "ExcludeBootVolumes",
        admitted_target: VOLUME_TARGET,
        stated: exclude_boot_volumes_stated,
    },
    TargetRestrictedMember {
        name: "ExcludeVolumeTypes",
        admitted_target: VOLUME_TARGET,
        stated: exclude_volume_types_stated,
    },
    TargetRestrictedMember {
        name: "ExcludeTags",
        admitted_target: INSTANCE_TARGET,
        stated: exclude_tags_stated,
    },
];

/// True when any of the configuration's schedules states `VariableTags`.
///
/// Judged on EVERY element of `Schedules` (`@length(min: 1, max: 4)`), as every
/// other schedule rule is, so a policy is refused for whichever of its schedules
/// carries the member.
fn variable_tags_stated(configuration: &TargetedConfiguration<'_>) -> bool {
    configuration
        .schedules()
        .any(|schedule| schedule.variable_tags.is_some())
}

/// True when any of the configuration's schedules states `Scripts` on its
/// creation rule.
///
/// Judged on every element of `Schedules`, as the other schedule members are,
/// and on the `CreateRule` each one carries, which is the structure that
/// declares the member.
fn scripts_stated(configuration: &TargetedConfiguration<'_>) -> bool {
    configuration.schedules().any(|schedule| {
        schedule
            .create_rule
            .as_ref()
            .is_some_and(|create_rule| create_rule.scripts.is_some())
    })
}

/// True when any of the configuration's schedules states an `ArchiveRule`.
fn archive_rule_stated(configuration: &TargetedConfiguration<'_>) -> bool {
    configuration
        .schedules()
        .any(|schedule| schedule.archive_rule.is_some())
}

/// True when the configuration's `Parameters` states `ExcludeBootVolume`.
fn exclude_boot_volume_stated(configuration: &TargetedConfiguration<'_>) -> bool {
    configuration
        .parameters()
        .is_some_and(|parameters| parameters.exclude_boot_volume.is_some())
}

/// True when the configuration's `Parameters` states `ExcludeDataVolumeTags`.
fn exclude_data_volume_tags_stated(configuration: &TargetedConfiguration<'_>) -> bool {
    configuration
        .parameters()
        .is_some_and(|parameters| parameters.exclude_data_volume_tags.is_some())
}

/// True when the configuration's `Exclusions` states `ExcludeBootVolumes`.
fn exclude_boot_volumes_stated(configuration: &TargetedConfiguration<'_>) -> bool {
    configuration
        .exclusions()
        .is_some_and(|exclusions| exclusions.exclude_boot_volumes.is_some())
}

/// True when the configuration's `Exclusions` states `ExcludeVolumeTypes`.
fn exclude_volume_types_stated(configuration: &TargetedConfiguration<'_>) -> bool {
    configuration
        .exclusions()
        .is_some_and(|exclusions| exclusions.exclude_volume_types.is_some())
}

/// True when the configuration's `Exclusions` states `ExcludeTags`.
fn exclude_tags_stated(configuration: &TargetedConfiguration<'_>) -> bool {
    configuration
        .exclusions()
        .is_some_and(|exclusions| exclusions.exclude_tags.is_some())
}

/// The configuration ONE request states for the policy it writes, beside what
/// that policy TARGETS — the input to [`TargetedConfiguration::violation`].
///
/// A request states its configuration in two places, and which one carries a
/// member depends on the kind of policy: a custom policy's configuration is the
/// `PolicyDetails` structure alone, while a default policy's `[Default policies
/// only]` members may be stated in the request body instead. Both places are
/// read here, so one member is judged wherever the request stated it. One
/// request may not state a member in both
/// ([`super::DefaultPolicyOnlyRequest::violation`], which runs first).
pub struct TargetedConfiguration<'request> {
    /// The resource type a DEFAULT policy targets: the kind of default policy
    /// the request asks for, already resolved from the member that named it
    /// ([`default_policy_kind`](super::default_policy_kind)) for a create, and
    /// the kind the addressed policy holds — which an update cannot change —
    /// for an update.
    ///
    /// `None` for a request writing a CUSTOM policy, whose target its
    /// `PolicyDetails$ResourceTypes` states instead.
    pub default_policy_resource_type: Option<&'request str>,
    /// `Exclusions` as the request BODY states it.
    pub body_exclusions: Option<&'request Exclusions>,
    /// The configuration structure the request states, if any.
    pub details: Option<&'request PolicyDetails>,
}

impl TargetedConfiguration<'_> {
    /// Why Amazon Data Lifecycle Manager refuses the configuration this request
    /// states for what the policy TARGETS, or `None` when every member it
    /// states is one the target resource type admits.
    ///
    /// The members judged are the ones listed in this module's documentation,
    /// and they are judged against the target the request itself states: a
    /// request that states a member documented for the other target is refused
    /// naming the target it stated and every member refused for it, and nothing
    /// else of the request.
    ///
    /// Both write paths run it before the first write, so neither an accepted
    /// create nor an accepted update can leave a policy carrying such a member.
    pub fn violation(&self) -> Option<InvalidRequestException> {
        let targets = self.targets();
        if targets.is_empty() {
            return None;
        }
        let refused: Vec<String> = TARGET_RESTRICTED_MEMBERS
            .iter()
            .filter(|member| (member.stated)(self) && !member.admits(&targets))
            .map(|member| member.name.to_string())
            .collect();
        (!refused.is_empty()).then(|| parameters_invalid_for_target(&targets, &refused))
    }

    /// Every resource type the policy this request writes targets: the one kind
    /// of default policy it is, else the types its configuration's
    /// `ResourceTypes` names. The two are ALTERNATIVES, by the kind of policy —
    /// the same reading a stored policy's target is reported by
    /// ([`super::LifecyclePolicyRecord::target_resource_types`]).
    fn targets(&self) -> Vec<&str> {
        if let Some(resource_type) = self.default_policy_resource_type {
            return vec![resource_type];
        }
        self.details
            .and_then(|details| details.resource_types.as_deref())
            .map(|types| types.iter().map(String::as_str).collect())
            .unwrap_or_default()
    }

    /// The schedules this request's configuration carries, none for a request
    /// that states no `Schedules`.
    fn schedules(&self) -> impl Iterator<Item = &Schedule> {
        self.details
            .into_iter()
            .flat_map(|details| details.schedules.iter().flatten())
    }

    /// The optional parameters this request's configuration carries.
    fn parameters(&self) -> Option<&Parameters> {
        self.details.and_then(|details| details.parameters.as_ref())
    }

    /// The exclusion parameters this request states, in whichever of the two
    /// places it stated them.
    fn exclusions(&self) -> Option<&Exclusions> {
        self.body_exclusions
            .or_else(|| self.details.and_then(|details| details.exclusions.as_ref()))
    }
}

/// How Amazon Data Lifecycle Manager states the refusal of parameters that the
/// resource type a policy targets does not admit: the fixed text below, the
/// target the request stated wrapped in braces, and the members refused.
///
/// The message is built from the request — the target is the one the request
/// stated for the policy and the list holds the members it actually stated — so
/// it names the fields the caller has to correct.
fn parameters_invalid_for_target(
    targets: &[&str],
    parameters: &[String],
) -> InvalidRequestException {
    invalid_request(format!(
        "The following parameter(s) are invalid for Resource Type {{{}}}: {}",
        targets.join(", "),
        parameters.join(", ")
    ))
}
