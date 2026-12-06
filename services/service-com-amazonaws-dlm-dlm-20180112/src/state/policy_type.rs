// SPDX-License-Identifier: CC0-1.0

//! Which configuration members a policy may state for what it MANAGES.
//!
//! `PolicyDetails$PolicyType` is "the type of policy ... Specify
//! `EBS_SNAPSHOT_MANAGEMENT` to create a lifecycle policy that manages the
//! lifecycle of Amazon EBS snapshots. Specify `IMAGE_MANAGEMENT` to create a
//! lifecycle policy that manages the lifecycle of EBS-backed AMIs. Specify
//! `EVENT_BASED_POLICY` to create an event-based policy that performs specific
//! actions when a defined event occurs", and `Parameters` states what follows
//! from it: "The set of valid parameters depends on the combination of policy
//! type and target resource type" (`smithy_query(query="shape",
//! shape="PolicyDetails")` and `smithy_query(query="shape",
//! shape="Parameters")`).
//!
//! Several configuration members are documented for policies of ONE of those
//! types only, so a request stating one for a policy of another type states a
//! configuration the service cannot apply — the "invalid parameters" the write
//! operations model `InvalidRequestException` for. It is refused before anything
//! is stored, so no stored policy carries a member the type of policy holding it
//! admits nowhere and no read reports one.
//!
//! This is the policy-TYPE half of the sentence family whose target-resource-type
//! half [`super::target_resource_type`] judges, built from the same
//! configuration, predicates, table walk and refusal wording
//! ([`super::configuration_members`]); the half about the KIND of policy — a
//! DEFAULT policy against a custom one — is judged by
//! [`custom_policy_only_violation`](super::custom_policy_only_violation) and
//! [`DefaultPolicyOnlyRequest::violation`](super::DefaultPolicyOnlyRequest::violation)
//! before this rule runs. The type a policy MANAGES is a different fact from
//! what it TARGETS, so a member restricted on both counts is judged on both: a
//! schedule's `ArchiveRule` is for "[Custom snapshot policies that target volumes
//! only]", which is this rule for the type and that rule for the target.
//!
//! The members, each with the policy type its own documentation admits
//! (`smithy_query(query="shape", shape="PolicyDetails")`,
//! `smithy_query(query="shape", shape="Schedule")`,
//! `smithy_query(query="shape", shape="CreateRule")`,
//! `smithy_query(query="shape", shape="CrossRegionCopyRule")`,
//! `smithy_query(query="shape", shape="ShareRule")`,
//! `smithy_query(query="shape", shape="FastRestoreRule")`,
//! `smithy_query(query="shape", shape="DeprecateRule")`,
//! `smithy_query(query="shape", shape="ArchiveRule")` and
//! `smithy_query(query="shape", shape="Parameters")`):
//!
//! * `PolicyDetails$ResourceLocations`, `PolicyDetails$TargetTags`,
//!   `PolicyDetails$Schedules` and `PolicyDetails$Parameters` — "[Custom
//!   snapshot and AMI policies only]", so the two snapshot and AMI management
//!   types admit them and an event-based policy, which "performs specific
//!   actions when a defined event occurs", admits none of them;
//! * `PolicyDetails$ResourceTypes` — "[Custom snapshot policies only] The target
//!   resource type for snapshot and AMI lifecycle policies", whose own sentence
//!   names both of those types, so both admit it, by the same reading as the
//!   members above (it is also the member an AMI policy states its target in —
//!   [`super::omitted_configuration_members`] requires it of one);
//! * `PolicyDetails$EventSource` and `PolicyDetails$Actions` — "[Event-based
//!   policies only]", the mirror image: the event-based type alone admits them;
//! * `CreateRule$Location` — "[Custom snapshot policies only] Specifies the
//!   destination for snapshots created by the policy", stated inside a
//!   schedule's `CreateRule`;
//! * `CreateRule$Scripts` — "[Custom snapshot policies that target instances
//!   only]";
//! * `Schedule$FastRestoreRule` — "[Custom snapshot policies only] The rule for
//!   enabling fast snapshot restore";
//! * `CrossRegionCopyRule$Target` — "[Custom snapshot policies only] The target
//!   Region or the Amazon Resource Name (ARN) of the target Outpost for the
//!   snapshot copies", with the note "Use this parameter for snapshot policies
//!   only";
//! * `Schedule$ShareRules` — `ShareRule` is "[Custom snapshot policies only]
//!   Specifies a rule for sharing snapshots across Amazon Web Services
//!   accounts";
//! * `Schedule$DeprecateRule` and `CrossRegionCopyRule$DeprecateRule` — both
//!   "[Custom AMI policies only] The AMI deprecation rule", one for the schedule
//!   and one "for cross-Region AMI copies created by the rule". They are one
//!   member name to correct, so one entry judges both;
//! * `Schedule$ArchiveRule` — "[Custom snapshot policies that target volumes
//!   only] The snapshot archiving rule for the schedule";
//! * `Parameters$ExcludeBootVolume` and `Parameters$ExcludeDataVolumeTags` —
//!   "[Custom snapshot policies that target instances only]";
//! * `Parameters$NoReboot` — "[Custom AMI policies only] Indicates whether
//!   targeted instances are rebooted when the lifecycle policy runs".
//!
//! Those are every member a policy's configuration carries whose own
//! documentation names a policy type. The members a sentence admits for BOTH
//! snapshot and AMI management are not judged against each other, so an entry
//! joins the list only where the documentation really narrows the type:
//! `Schedule$VariableTags` ("[AMI policies and snapshot policies that target
//! instances only]") and `Schedule$CrossRegionCopyRules` ("[Custom snapshot and
//! AMI policies only]") are stated inside members already refused for the
//! event-based type, so they add nothing of their own;
//! `CrossRegionCopyRule$TargetRegion` opens "[Custom AMI policies only]" but its
//! own note admits it for a snapshot policy — "For snapshot policies created
//! before the `Target` parameter was introduced, this parameter indicates the
//! target Region for snapshot copies" — so no type refuses it. The `Exclusions`
//! members name a kind of DEFAULT policy and the resource type it targets
//! ("[Default policies for EBS snapshots only]"), which is the rule
//! [`super::target_resource_type`] judges.
//!
//! A member nested inside a container the policy's type may not state at all is
//! NOT named a second time — the container is the parameter the caller has to
//! remove, so an event-based policy carrying schedules is refused for
//! `PolicyDetails.Schedules` and not for every rule inside them — which is what
//! the [`container`](super::configuration_members::RestrictedMember) of a table
//! entry states.
//!
//! Each refused member is named by the parameter-name convention
//! [`super::configuration_members`] spells every one of them through, so the
//! member of a schedule's creation rule is
//! `PolicyDetails.Schedules[1].CreateRule.Scripts` and the two structures that
//! declare a `DeprecateRule` are told apart by the path the refusal names.

use super::configuration_members::*;
use super::*;

/// The two policy types that manage snapshots and AMIs on a schedule, which are
/// the "custom snapshot and AMI policies" the documentation admits a
/// configuration's scheduling members for.
const SNAPSHOT_AND_IMAGE_TYPES: &[&str] = &[SNAPSHOT_POLICY_TYPE, IMAGE_POLICY_TYPE];

/// The type whose policies "manage the lifecycle of Amazon EBS snapshots": the
/// "custom snapshot policies" of the documented sentences.
///
/// It is the type `PolicyDetails$PolicyType`'s own documentation names as the
/// one a configuration stating no type describes ("The default is
/// `EBS_SNAPSHOT_MANAGEMENT`"), which is what [`DEFAULT_POLICY_TYPE`] holds; it
/// is aliased here under the name the sentences this module enforces use for
/// it, since "default" also names a DLM default policy, which is a different
/// fact about a policy.
const SNAPSHOT_POLICY_TYPE: &str = DEFAULT_POLICY_TYPE;

/// The set of admitted types of a member documented for snapshot policies alone.
const SNAPSHOT_TYPE_ONLY: &[&str] = &[SNAPSHOT_POLICY_TYPE];

/// The same for a member documented for AMI policies alone: the type whose
/// policies "manage the lifecycle of EBS-backed AMIs".
const IMAGE_TYPE_ONLY: &[&str] = &[IMAGE_POLICY_TYPE];

/// The same for a member documented for event-based policies alone: the type of
/// a policy that "performs specific actions when a defined event occurs".
const EVENT_BASED_TYPE_ONLY: &[&str] = &[EVENT_BASED_POLICY_TYPE];

/// The member of the policy's configuration this dimension is judged on, as the
/// refusal names it.
const DECIDING_MEMBER: &str = "Policy Type";

/// Every configuration member documented for some policy types only, in the
/// order the configuration declares them — the `PolicyDetails` members in the
/// order that shape declares them, each followed by the members nested inside
/// it in the order their own shapes declare them — which is the order the
/// refusal names them in. Each entry's `name` is the member's own model name,
/// which the refusal spells through the structure that carries it.
const TYPE_RESTRICTED_MEMBERS: [RestrictedMember; 17] = [
    RestrictedMember {
        name: RESOURCE_TYPES_MEMBER,
        admitted: SNAPSHOT_AND_IMAGE_TYPES,
        container: None,
        stated: resource_types_stated,
    },
    RestrictedMember {
        name: "ResourceLocations",
        admitted: SNAPSHOT_AND_IMAGE_TYPES,
        container: None,
        stated: resource_locations_stated,
    },
    RestrictedMember {
        name: "TargetTags",
        admitted: SNAPSHOT_AND_IMAGE_TYPES,
        container: None,
        stated: target_tags_stated,
    },
    RestrictedMember {
        name: SCHEDULES_MEMBER,
        admitted: SNAPSHOT_AND_IMAGE_TYPES,
        container: None,
        stated: schedules_stated,
    },
    RestrictedMember {
        name: "Location",
        admitted: SNAPSHOT_TYPE_ONLY,
        container: Some(SCHEDULES_MEMBER),
        stated: create_rule_location_stated,
    },
    RestrictedMember {
        name: "Scripts",
        admitted: SNAPSHOT_TYPE_ONLY,
        container: Some(SCHEDULES_MEMBER),
        stated: scripts_stated,
    },
    RestrictedMember {
        name: "FastRestoreRule",
        admitted: SNAPSHOT_TYPE_ONLY,
        container: Some(SCHEDULES_MEMBER),
        stated: fast_restore_rule_stated,
    },
    RestrictedMember {
        name: "Target",
        admitted: SNAPSHOT_TYPE_ONLY,
        container: Some(SCHEDULES_MEMBER),
        stated: copy_rule_target_stated,
    },
    RestrictedMember {
        name: "ShareRules",
        admitted: SNAPSHOT_TYPE_ONLY,
        container: Some(SCHEDULES_MEMBER),
        stated: share_rules_stated,
    },
    RestrictedMember {
        name: "DeprecateRule",
        admitted: IMAGE_TYPE_ONLY,
        container: Some(SCHEDULES_MEMBER),
        stated: deprecate_rule_stated,
    },
    RestrictedMember {
        name: "ArchiveRule",
        admitted: SNAPSHOT_TYPE_ONLY,
        container: Some(SCHEDULES_MEMBER),
        stated: archive_rule_stated,
    },
    RestrictedMember {
        name: PARAMETERS_MEMBER,
        admitted: SNAPSHOT_AND_IMAGE_TYPES,
        container: None,
        stated: parameters_stated,
    },
    RestrictedMember {
        name: "ExcludeBootVolume",
        admitted: SNAPSHOT_TYPE_ONLY,
        container: Some(PARAMETERS_MEMBER),
        stated: exclude_boot_volume_stated,
    },
    RestrictedMember {
        name: "NoReboot",
        admitted: IMAGE_TYPE_ONLY,
        container: Some(PARAMETERS_MEMBER),
        stated: no_reboot_stated,
    },
    RestrictedMember {
        name: "ExcludeDataVolumeTags",
        admitted: SNAPSHOT_TYPE_ONLY,
        container: Some(PARAMETERS_MEMBER),
        stated: exclude_data_volume_tags_stated,
    },
    RestrictedMember {
        name: "EventSource",
        admitted: EVENT_BASED_TYPE_ONLY,
        container: None,
        stated: event_source_stated,
    },
    RestrictedMember {
        name: "Actions",
        admitted: EVENT_BASED_TYPE_ONLY,
        container: None,
        stated: actions_stated,
    },
];

impl WrittenConfiguration<'_> {
    /// Why Amazon Data Lifecycle Manager refuses the configuration this request
    /// states for what the policy MANAGES, or `None` when every member it states
    /// is one the policy type admits.
    ///
    /// The members judged are the ones listed in this module's documentation,
    /// and they are judged against the type the policy the request writes
    /// manages: a request that states a member documented for another type is
    /// refused naming that type and every member refused for it, and nothing
    /// else of the request.
    ///
    /// Both write paths run it before the first write, so neither an accepted
    /// create nor an accepted update can leave a policy carrying such a member.
    pub fn policy_type_violation(&self) -> Option<InvalidRequestException> {
        let managed = [self.managed_policy_type()];
        let refused = self.refused(&TYPE_RESTRICTED_MEMBERS, &managed);
        (!refused.is_empty()).then(|| parameters_invalid_for(DECIDING_MEMBER, &managed, &refused))
    }

    /// The `PolicyTypeValues` the policy this request writes MANAGES: the type
    /// the kind of default policy it is manages, else the type its configuration
    /// states, else the type `PolicyDetails$PolicyType`'s own documented default
    /// names ("The default is `EBS_SNAPSHOT_MANAGEMENT`") — which is the type
    /// [`super::materialized_policy_details`] stores for a configuration that
    /// states none, so a member is judged against the type the policy will be
    /// stored with.
    ///
    /// On an update the type the addressed policy holds is carried onto a
    /// replacement configuration stating none
    /// ([`super::carry_over_policy_type`]) before this runs, and a request
    /// stating no replacement is read from the configuration the policy already
    /// holds ([`WrittenConfiguration::judged_details`]), so the type read here
    /// is the policy's own either way.
    fn managed_policy_type(&self) -> &str {
        if let Some(resource_type) = self.default_policy_resource_type {
            return default_policy_managed_type(Some(resource_type));
        }
        self.judged_details()
            .and_then(|details| details.policy_type.as_deref())
            .unwrap_or(SNAPSHOT_POLICY_TYPE)
    }
}
