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
//!
//! A refused member is NAMED by the one convention this service reports a
//! refused parameter by, whichever layer refused the request: the model's own
//! member name, qualified by the structure that carries it
//! ([`member_path`]) and subscripted onto every collection on the way
//! ([`collection_element`]), so the member a schedule's creation rule states is
//! `PolicyDetails.Schedules[1].CreateRule.Scripts` here exactly as it is in the
//! constraint walk and in the schedule-rule refusals, and one occurrence of a
//! member declared by two structures is told from the other.

use super::*;
use crate::ops::types::{CreateRule, CrossRegionCopyRule, Parameters, Schedule};

/// The wire name of the `PolicyDetails` member that carries a custom policy's
/// optional parameters, which is both the container of the members nested in it
/// and the structure their parameter names are spelled through.
pub(super) const PARAMETERS_MEMBER: &str = "Parameters";

/// The wire name of the member that carries the resources a DEFAULT policy
/// leaves out, which a request may state in its BODY or inside the configuration
/// structure.
const EXCLUSIONS_MEMBER: &str = "Exclusions";

/// The wire name of the `Schedule` member that states when to create, the
/// structure the members nested in it are spelled through.
const CREATE_RULE_MEMBER: &str = "CreateRule";

/// The wire name of the `Schedule` member that carries its cross-Region copy
/// rules, a list whose elements are named by position as every other collection
/// element is ([`collection_element`]).
const CROSS_REGION_COPY_RULES_MEMBER: &str = "CrossRegionCopyRules";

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
    /// The configuration the policy this request writes ALREADY holds, for a
    /// request that updates an existing policy.
    ///
    /// The facts the dimensions are judged on are the policy's OWN — what it
    /// targets and what it manages, neither of which an update may change — so
    /// a request stating no replacement structure is judged against the
    /// configuration the policy keeps, exactly as the stored policy's own reads
    /// read it ([`super::LifecyclePolicyRecord::target_resource_types`],
    /// [`super::LifecyclePolicyRecord::policy_type`]). `None` for a create,
    /// which writes a policy that holds no configuration yet.
    ///
    /// It states those facts only: WHERE this request states a member is read
    /// from [`Self::details`] and [`Self::body_exclusions`] alone, so a member
    /// the stored configuration carries is never refused as one this request
    /// stated.
    pub stored_details: Option<&'request PolicyDetails>,
}

/// One configuration member whose documentation admits some values of the member
/// that decides a dimension.
pub(super) struct RestrictedMember {
    /// The member's own wire name: how another entry of its table names it as
    /// that entry's [`container`](Self::container), and the last segment of
    /// every parameter name a refusal spells it by.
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
    /// WHERE a request states it, as the parameter name of each place that
    /// carries it — the member's own wire name, handed in so one entry states it
    /// once, qualified by the structure it is nested in and subscripted onto
    /// every collection on the way ([`member_path`], [`collection_element`]).
    /// Empty for a request that states it nowhere.
    pub(super) stated: fn(&WrittenConfiguration<'_>, &str) -> Vec<String>,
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
    /// The configuration the FACTS a dimension is judged on are read from: the
    /// replacement structure this request states, else the one the policy it
    /// writes already holds ([`Self::stored_details`]).
    ///
    /// A replacement is "the configuration of the lifecycle policy" and so
    /// restates those facts itself (a custom policy's replacement is refused
    /// without `ResourceTypes` — [`super::omitted_configuration_members`] — and
    /// carries the policy's type by then —
    /// [`super::carry_over_policy_type`]); a request stating none asks for no
    /// change of configuration, so the policy's stored one states them.
    ///
    /// Never read to decide WHERE a request states a member: that is the
    /// request's own statement ([`Self::details`]).
    pub(super) fn judged_details(&self) -> Option<&PolicyDetails> {
        self.details.or(self.stored_details)
    }

    /// The members of `table` this request states that a policy whose deciding
    /// member is `stated` does not admit, in the order the table declares them —
    /// empty when every member it states is one that policy admits.
    ///
    /// Each one is named by the parameter name of the place the request stated it
    /// in, which is the one convention every layer of this service names a
    /// refused parameter by: the model's own member name, qualified by the
    /// structure that carries it and subscripted onto every collection on the way
    /// ([`member_path`], [`collection_element`]). A member stated in SEVERAL
    /// places — one schedule's rule and another's — is a parameter to correct in
    /// each of them, so each place is named, in the order the request states
    /// them.
    pub(super) fn refused(&self, table: &[RestrictedMember], stated: &[&str]) -> Vec<String> {
        table
            .iter()
            .filter(|member| self.judged(table, member, stated) && !member.admits(stated))
            .flat_map(|member| (member.stated)(self, member.name))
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

    /// The schedules this request's configuration carries, each beside the
    /// parameter name of the element it is
    /// (`PolicyDetails.Schedules[1]`) — the spelling
    /// [`schedule_path`](super::schedule_path) gives a schedule for every other
    /// refusal that names one. None for a request that states no `Schedules`.
    fn schedules(&self) -> impl Iterator<Item = (String, &Schedule)> {
        self.details
            .into_iter()
            .flat_map(|details| details.schedules.iter().flatten())
            .enumerate()
            .map(|(position, schedule)| (schedule_path(position), schedule))
    }

    /// Where this request states `member` of the configuration structure itself:
    /// the structure-qualified name, when `stated` reads the member out of it.
    fn in_details(
        &self,
        member: &str,
        stated: impl Fn(&PolicyDetails) -> bool,
    ) -> Vec<String> {
        match self.details {
            Some(details) if stated(details) => vec![policy_details_member(member)],
            _ => Vec::new(),
        }
    }

    /// Where this request states `member` of a SCHEDULE: once per element of
    /// `Schedules` that carries it, each named through that element.
    fn in_schedules(&self, member: &str, stated: impl Fn(&Schedule) -> bool) -> Vec<String> {
        self.schedules()
            .filter(|(_, schedule)| stated(schedule))
            .map(|(path, _)| member_path(&path, member))
            .collect()
    }

    /// Where this request states `member` of a schedule's CREATION RULE, named
    /// through the schedule and the rule that carry it.
    fn in_create_rules(&self, member: &str, stated: impl Fn(&CreateRule) -> bool) -> Vec<String> {
        self.schedules()
            .filter_map(|(path, schedule)| {
                let rule = schedule.create_rule.as_ref()?;
                stated(rule).then(|| member_path(&member_path(&path, CREATE_RULE_MEMBER), member))
            })
            .collect()
    }

    /// Where this request states `member` of a schedule's CROSS-REGION COPY
    /// rule, named through the schedule and the element of
    /// `CrossRegionCopyRules` that carries it: a member of one copy rule is a
    /// different parameter from the same member of the copy rule beside it.
    fn in_copy_rules(
        &self,
        member: &str,
        stated: impl Fn(&CrossRegionCopyRule) -> bool,
    ) -> Vec<String> {
        let mut names = Vec::new();
        for (schedule_path, schedule) in self.schedules() {
            let rules = member_path(&schedule_path, CROSS_REGION_COPY_RULES_MEMBER);
            for (position, _) in schedule
                .cross_region_copy_rules
                .iter()
                .flatten()
                .enumerate()
                .filter(|(_, rule)| stated(rule))
            {
                names.push(member_path(
                    &collection_element(&rules, &element_key(position)),
                    member,
                ));
            }
        }
        names
    }

    /// Where this request states `member` of the configuration's optional
    /// `Parameters`, named through that structure.
    fn in_parameters(&self, member: &str, stated: impl Fn(&Parameters) -> bool) -> Vec<String> {
        match self.parameters() {
            Some(parameters) if stated(parameters) => vec![member_path(
                &policy_details_member(PARAMETERS_MEMBER),
                member,
            )],
            _ => Vec::new(),
        }
    }

    /// Where this request states `member` of its `Exclusions`, named through
    /// whichever of the two places carries that structure — so the refusal points
    /// at the parameter the caller really stated.
    fn in_exclusions(&self, member: &str, stated: impl Fn(&Exclusions) -> bool) -> Vec<String> {
        match self.exclusions() {
            Some((path, exclusions)) if stated(exclusions) => vec![member_path(&path, member)],
            _ => Vec::new(),
        }
    }

    /// The optional parameters this request's configuration carries.
    fn parameters(&self) -> Option<&Parameters> {
        self.details.and_then(|details| details.parameters.as_ref())
    }

    /// The exclusion parameters this request states, beside the parameter name of
    /// whichever of the two places it stated them in: the request BODY member,
    /// else the one nested in the configuration structure. A request stating them
    /// in both places is refused before this rule runs
    /// ([`super::DefaultPolicyOnlyRequest::violation`]).
    fn exclusions(&self) -> Option<(String, &Exclusions)> {
        if let Some(exclusions) = self.body_exclusions {
            return Some((EXCLUSIONS_MEMBER.to_string(), exclusions));
        }
        self.details
            .and_then(|details| details.exclusions.as_ref())
            .map(|exclusions| (policy_details_member(EXCLUSIONS_MEMBER), exclusions))
    }
}

/// How Amazon Data Lifecycle Manager states the refusal of parameters that the
/// policy a request writes does not admit: the fixed text below, the member that
/// decided it (`deciding_member`) and the value the request stated for it,
/// wrapped in braces, then the members refused, each by the parameter name of
/// the place the request stated it in ([`WrittenConfiguration::refused`]).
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

/// Where the configuration states `VariableTags`.
///
/// Judged on EVERY element of `Schedules` (`@length(min: 1, max: 4)`), as every
/// other schedule rule is, so a policy is refused for whichever of its schedules
/// carries the member, and each of them is named through the schedule that
/// carries it. Every predicate below reads a schedule's members the same way.
pub(super) fn variable_tags_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_schedules(member, |schedule| schedule.variable_tags.is_some())
}

/// Where the configuration states the destination of a schedule's creation rule.
pub(super) fn create_rule_location_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_create_rules(member, |create_rule| create_rule.location.is_some())
}

/// Where the configuration states `Scripts` on a schedule's creation rule, which
/// is the structure that declares the member.
pub(super) fn scripts_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_create_rules(member, |create_rule| create_rule.scripts.is_some())
}

/// Where the configuration states a `FastRestoreRule`.
pub(super) fn fast_restore_rule_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_schedules(member, |schedule| schedule.fast_restore_rule.is_some())
}

/// Where the configuration states the snapshot copy `Target` of a cross-Region
/// copy rule.
pub(super) fn copy_rule_target_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_copy_rules(member, |copy_rule| copy_rule.target.is_some())
}

/// Where the configuration states `ShareRules`.
pub(super) fn share_rules_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_schedules(member, |schedule| schedule.share_rules.is_some())
}

/// Where the configuration states an AMI deprecation rule, for a schedule itself
/// or for one of its cross-Region copies: the two members carry the same name and
/// the same sentence, so one entry judges both — and each occurrence is named
/// through the structure that carries it, the schedule's own rules first, so a
/// caller is told which of them to correct.
pub(super) fn deprecate_rule_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    let mut names =
        configuration.in_schedules(member, |schedule| schedule.deprecate_rule.is_some());
    names.extend(configuration.in_copy_rules(member, |copy_rule| copy_rule.deprecate_rule.is_some()));
    names
}

/// Where the configuration states an `ArchiveRule`.
pub(super) fn archive_rule_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_schedules(member, |schedule| schedule.archive_rule.is_some())
}

/// Where the configuration states the target resource type of a custom snapshot
/// or AMI policy.
pub(super) fn resource_types_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_details(member, |details| details.resource_types.is_some())
}

/// Where the configuration states where the resources it backs up live.
pub(super) fn resource_locations_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_details(member, |details| details.resource_locations.is_some())
}

/// Where the configuration states the tag that identifies its targets.
pub(super) fn target_tags_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_details(member, |details| details.target_tags.is_some())
}

/// Where the configuration states schedules of policy-defined actions.
pub(super) fn schedules_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_details(member, |details| details.schedules.is_some())
}

/// Where the configuration states the optional parameters structure.
pub(super) fn parameters_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_details(member, |details| details.parameters.is_some())
}

/// Where the configuration states the event that activates the policy.
pub(super) fn event_source_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_details(member, |details| details.event_source.is_some())
}

/// Where the configuration states the actions performed when it activates.
pub(super) fn actions_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_details(member, |details| details.actions.is_some())
}

/// Where the configuration's `Parameters` states `ExcludeBootVolume`.
pub(super) fn exclude_boot_volume_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_parameters(member, |parameters| parameters.exclude_boot_volume.is_some())
}

/// Where the configuration's `Parameters` states `NoReboot`.
pub(super) fn no_reboot_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_parameters(member, |parameters| parameters.no_reboot.is_some())
}

/// Where the configuration's `Parameters` states `ExcludeDataVolumeTags`.
pub(super) fn exclude_data_volume_tags_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_parameters(member, |parameters| {
        parameters.exclude_data_volume_tags.is_some()
    })
}

/// Where the configuration's `Exclusions` states `ExcludeBootVolumes`.
pub(super) fn exclude_boot_volumes_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_exclusions(member, |exclusions| exclusions.exclude_boot_volumes.is_some())
}

/// Where the configuration's `Exclusions` states `ExcludeVolumeTypes`.
pub(super) fn exclude_volume_types_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_exclusions(member, |exclusions| exclusions.exclude_volume_types.is_some())
}

/// Where the configuration's `Exclusions` states `ExcludeTags`.
pub(super) fn exclude_tags_stated(
    configuration: &WrittenConfiguration<'_>,
    member: &str,
) -> Vec<String> {
    configuration.in_exclusions(member, |exclusions| exclusions.exclude_tags.is_some())
}
