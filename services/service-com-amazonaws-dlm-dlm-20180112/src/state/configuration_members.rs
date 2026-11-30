// SPDX-License-Identifier: CC0-1.0

//! The configuration ONE request states for the policy it writes, and which of
//! its members a documented "[... only]" sentence admits.
//!
//! `PolicyDetails` declares the members of every kind of policy at once, and the
//! documentation is what says which policies take each one — "[Custom snapshot
//! policies that target instances only]", "[Custom AMI policies only]",
//! "[Event-based policies only]". Each such sentence names ONE fact about the
//! policy that decides it, and each fact is one DIMENSION judged as a table of
//! [`RestrictedMember`]: the resource type the policy targets
//! ([`WrittenConfiguration::target_resource_type_violation`], in
//! [`super::target_resource_type`]) and the type it manages
//! ([`WrittenConfiguration::policy_type_violation`], in
//! [`super::policy_type`]).
//!
//! The configuration itself, the predicate that says WHERE a request states each
//! member, the walk that collects the refused ones and the wording of the
//! refusal live here once, so a member is read out of a request in one place
//! however many dimensions judge it — a schedule's `ArchiveRule` is "[Custom
//! snapshot policies that target volumes only]", which is one member of two
//! tables — and the two refusals read the same way.

use super::*;
use crate::ops::types::{Parameters, Schedule};

/// One request's whole statement of the configuration a policy is written with,
/// beside the facts about that policy the dimensions are judged against.
///
/// A request states its configuration in two places, and which one carries a
/// member depends on the kind of policy: a custom policy's configuration is the
/// `PolicyDetails` structure alone, while a default policy's `[Default policies
/// only]` members may be stated in the request body instead. Both places are
/// read here, so one member is judged wherever the request stated it. One
/// request may not state a member in both
/// ([`super::DefaultPolicyOnlyRequest::violation`], which runs first).
pub struct WrittenConfiguration<'request> {
    /// The kind of DEFAULT policy the request writes — which decides both what
    /// such a policy targets and what it manages — already resolved from the
    /// member that named it ([`super::default_policy_kind`]) for a create, and
    /// the kind the addressed policy holds, which an update cannot change, for
    /// an update.
    ///
    /// `None` for a request writing a CUSTOM policy, whose `PolicyDetails`
    /// states those facts itself.
    pub default_policy_resource_type: Option<&'request str>,
    /// `Exclusions` as the request BODY states it.
    pub body_exclusions: Option<&'request Exclusions>,
    /// The configuration structure the request states, if any.
    pub details: Option<&'request PolicyDetails>,
}

/// One configuration member whose documentation admits some values of the member
/// that decides a dimension.
pub(super) struct RestrictedMember {
    /// The member's own wire name, which is how the refusal names it.
    pub(super) name: &'static str,
    /// The values its documentation admits, of the member the dimension's table
    /// is judged on — a resource type, a policy type.
    pub(super) admitted: &'static [&'static str],
    /// The configuration member this one is stated INSIDE, for a member nested
    /// in one that the same table also judges: the container's own admission
    /// decides whether this member is judged at all, so a member inside a
    /// refused container is not named a second time. `None` for a member no
    /// entry of its table contains.
    pub(super) container: Option<&'static str>,
    /// Whether a request states it, wherever the request carries it.
    pub(super) stated: fn(&WrittenConfiguration<'_>) -> bool,
}

impl RestrictedMember {
    /// Whether a policy the dimension's member states as `stated` may state this
    /// one: EVERY value it states has to be one this member's documentation
    /// admits, so a configuration is judged on everything it really is rather
    /// than on one of several values it names.
    fn admits(&self, stated: &[&str]) -> bool {
        stated.iter().all(|value| self.admitted.contains(value))
    }
}

impl WrittenConfiguration<'_> {
    /// The members of `table` this request states that a policy whose deciding
    /// member is `stated` does not admit, by their own wire names and in the
    /// order the table declares them — empty when every member it states is one
    /// that policy admits.
    pub(super) fn refused(&self, table: &[RestrictedMember], stated: &[&str]) -> Vec<String> {
        table
            .iter()
            .filter(|member| {
                self.judged(table, member, stated)
                    && (member.stated)(self)
                    && !member.admits(stated)
            })
            .map(|member| member.name.to_string())
            .collect()
    }

    /// Whether `member` is judged at all: a member nested in a container the
    /// same table refuses is reported through that container alone.
    fn judged(&self, table: &[RestrictedMember], member: &RestrictedMember, stated: &[&str]) -> bool {
        member.container.is_none_or(|container| {
            table
                .iter()
                .find(|entry| entry.name == container)
                .is_none_or(|entry| entry.admits(stated))
        })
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
/// policy a request writes does not admit: the fixed text below, the member that
/// decided it (`deciding_member`) and the value the request stated for it,
/// wrapped in braces, then the members refused.
///
/// One wording for every dimension, naming the fact the refusal is about:
/// `Parameters` documents the facts together — "the set of valid parameters
/// depends on the combination of policy type and target resource type" — so the
/// two refusals differ only in which of them this request fell outside. The
/// message is built from the request, so it names the fields the caller has to
/// correct.
pub(super) fn parameters_invalid_for(
    deciding_member: &str,
    stated: &[&str],
    parameters: &[String],
) -> InvalidRequestException {
    invalid_request(format!(
        "The following parameter(s) are invalid for {deciding_member} {{{}}}: {}",
        stated.join(", "),
        parameters.join(", ")
    ))
}

/// True when any of the configuration's schedules states `VariableTags`.
///
/// Judged on EVERY element of `Schedules` (`@length(min: 1, max: 4)`), as every
/// other schedule rule is, so a policy is refused for whichever of its schedules
/// carries the member. Every predicate below reads a schedule's members the same
/// way.
pub(super) fn variable_tags_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .schedules()
        .any(|schedule| schedule.variable_tags.is_some())
}

/// True when any of the configuration's schedules states its creation rule's
/// destination.
pub(super) fn create_rule_location_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration.schedules().any(|schedule| {
        schedule
            .create_rule
            .as_ref()
            .is_some_and(|create_rule| create_rule.location.is_some())
    })
}

/// True when any of the configuration's schedules states `Scripts` on its
/// creation rule, which is the structure that declares the member.
pub(super) fn scripts_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration.schedules().any(|schedule| {
        schedule
            .create_rule
            .as_ref()
            .is_some_and(|create_rule| create_rule.scripts.is_some())
    })
}

/// True when any of the configuration's schedules states a `FastRestoreRule`.
pub(super) fn fast_restore_rule_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .schedules()
        .any(|schedule| schedule.fast_restore_rule.is_some())
}

/// True when any cross-Region copy rule of any schedule states its snapshot
/// copy `Target`.
pub(super) fn copy_rule_target_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration.schedules().any(|schedule| {
        schedule
            .cross_region_copy_rules
            .iter()
            .flatten()
            .any(|copy_rule| copy_rule.target.is_some())
    })
}

/// True when any of the configuration's schedules states `ShareRules`.
pub(super) fn share_rules_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .schedules()
        .any(|schedule| schedule.share_rules.is_some())
}

/// True when any of the configuration's schedules states an AMI deprecation
/// rule, for the schedule itself or for one of its cross-Region copies: the two
/// members carry the same name and the same sentence, so one of them stated
/// anywhere states the member.
pub(super) fn deprecate_rule_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration.schedules().any(|schedule| {
        schedule.deprecate_rule.is_some()
            || schedule
                .cross_region_copy_rules
                .iter()
                .flatten()
                .any(|copy_rule| copy_rule.deprecate_rule.is_some())
    })
}

/// True when any of the configuration's schedules states an `ArchiveRule`.
pub(super) fn archive_rule_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .schedules()
        .any(|schedule| schedule.archive_rule.is_some())
}

/// True when the configuration states the target resource type of a custom
/// snapshot or AMI policy.
pub(super) fn resource_types_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .details
        .is_some_and(|details| details.resource_types.is_some())
}

/// True when the configuration states where the resources it backs up live.
pub(super) fn resource_locations_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .details
        .is_some_and(|details| details.resource_locations.is_some())
}

/// True when the configuration states the tag that identifies its targets.
pub(super) fn target_tags_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .details
        .is_some_and(|details| details.target_tags.is_some())
}

/// True when the configuration states schedules of policy-defined actions.
pub(super) fn schedules_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .details
        .is_some_and(|details| details.schedules.is_some())
}

/// True when the configuration states the optional parameters structure.
pub(super) fn parameters_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration.parameters().is_some()
}

/// True when the configuration states the event that activates the policy.
pub(super) fn event_source_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .details
        .is_some_and(|details| details.event_source.is_some())
}

/// True when the configuration states the actions performed when it activates.
pub(super) fn actions_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .details
        .is_some_and(|details| details.actions.is_some())
}

/// True when the configuration's `Parameters` states `ExcludeBootVolume`.
pub(super) fn exclude_boot_volume_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .parameters()
        .is_some_and(|parameters| parameters.exclude_boot_volume.is_some())
}

/// True when the configuration's `Parameters` states `NoReboot`.
pub(super) fn no_reboot_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .parameters()
        .is_some_and(|parameters| parameters.no_reboot.is_some())
}

/// True when the configuration's `Parameters` states `ExcludeDataVolumeTags`.
pub(super) fn exclude_data_volume_tags_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .parameters()
        .is_some_and(|parameters| parameters.exclude_data_volume_tags.is_some())
}

/// True when the configuration's `Exclusions` states `ExcludeBootVolumes`.
pub(super) fn exclude_boot_volumes_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .exclusions()
        .is_some_and(|exclusions| exclusions.exclude_boot_volumes.is_some())
}

/// True when the configuration's `Exclusions` states `ExcludeVolumeTypes`.
pub(super) fn exclude_volume_types_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .exclusions()
        .is_some_and(|exclusions| exclusions.exclude_volume_types.is_some())
}

/// True when the configuration's `Exclusions` states `ExcludeTags`.
pub(super) fn exclude_tags_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration
        .exclusions()
        .is_some_and(|exclusions| exclusions.exclude_tags.is_some())
}
