// SPDX-License-Identifier: CC0-1.0

//! The two policy-WRITING requests as the request boundary reads them: the modelled
//! shapes, with the creation interval's modelled bound withheld from the constraint
//! walk so the handler is what judges that one member.
//!
//! WHY these declarations exist. `CreateRule$Interval` is `@range(min: 1)`, but the
//! value this service MATERIALIZES for a creation rule that stated no interval is
//! [`crate::state::UNSET_RULE_INTERVAL`] — the filler a read of a cron-driven
//! schedule reports, which is therefore a value this API's own responses carry. The
//! configuration a read reports has to be one the create and the update accept back
//! (the ordinary read-modify-write flow), so that filler must REACH the handler,
//! which is the layer that knows it states no interval at all; a member whose
//! `@range` the boundary walk can see is refused before any handler runs. So the
//! member carries `skip_validation`, and the handler judges what a request DID state
//! against the documented domain instead — the supported value set
//! [`crate::state::SUPPORTED_CREATE_RULE_INTERVALS`], which is narrower than the
//! modelled bound anyway.
//!
//! WHY they are declared HERE rather than taken from `src/ops/types/`. The generated
//! copies of these shapes are rendered from the model and rewritten by every model
//! update, which takes `skip_validation` back off; this module is hand-written, so an
//! update neither overwrites nor deletes it. Its `mod` line lives in
//! `src/ops/types_local/mod.rs` for the same reason — `types/mod.rs` carries
//! `@generated`.
//!
//! Everything else about these shapes is the MODEL's, captured by the same derive the
//! generated copies use: the shape ids, the member names, the HTTP bindings and every
//! other member's constraints, checked member for member against the model at compile
//! time. Only the one member's constraints are withheld from the walk, and nothing
//! about the wire is hand-written. Each shape converts to the modelled one every other
//! layer — the cross-member rules, the record and every read projection — already
//! speaks, so the handler holds the modelled input from its first line on.

use crate::ops::types::{
    Action, CreateRule, CreateLifecyclePolicyInput, CrossRegionCopyConfiguration,
    CrossRegionCopyRule, CrossRegionCopyTarget, ArchiveRule, DeprecateRule, EventSource,
    Exclusions, FastRestoreRule, Parameters, PolicyDetails, RetainRule, Schedule, Script,
    ShareRule, Tag, UpdateLifecyclePolicyInput,
};

smithy_macros::smithy_model!("smithy-model/com-amazonaws-dlm-dlm-20180112.json");

/// `CreateRule` as the boundary reads it: the modelled shape with `Interval`'s
/// modelled `@range` withheld from the constraint walk, so the value the service
/// materializes for a rule that stated none reaches the handler.
#[smithy_macros::smithy(
    shape = "com.amazonaws.dlm#CreateRule",
    skip_validation = ["Interval"]
)]
#[derive(Debug, Clone, Default)]
pub struct BoundaryCreateRule {
    pub location: Option<String>,
    pub interval: Option<i32>,
    pub interval_unit: Option<String>,
    pub times: Option<Vec<String>>,
    pub cron_expression: Option<String>,
    pub scripts: Option<Vec<Script>>,
}

impl BoundaryCreateRule {
    /// This rule as the modelled shape every other layer speaks.
    fn into_modelled(self) -> CreateRule {
        CreateRule {
            location: self.location,
            interval: self.interval,
            interval_unit: self.interval_unit,
            times: self.times,
            cron_expression: self.cron_expression,
            scripts: self.scripts,
        }
    }
}

/// `Schedule`, carrying the creation rule above.
#[smithy_macros::smithy(shape = "com.amazonaws.dlm#Schedule")]
#[derive(Debug, Clone, Default)]
pub struct BoundarySchedule {
    pub name: Option<String>,
    pub copy_tags: Option<bool>,
    pub tags_to_add: Option<Vec<Tag>>,
    pub variable_tags: Option<Vec<Tag>>,
    pub create_rule: Option<BoundaryCreateRule>,
    pub retain_rule: Option<RetainRule>,
    pub fast_restore_rule: Option<FastRestoreRule>,
    pub cross_region_copy_rules: Option<Vec<CrossRegionCopyRule>>,
    pub share_rules: Option<Vec<ShareRule>>,
    pub deprecate_rule: Option<DeprecateRule>,
    pub archive_rule: Option<ArchiveRule>,
}

impl BoundarySchedule {
    /// This schedule as the modelled shape.
    fn into_modelled(self) -> Schedule {
        Schedule {
            name: self.name,
            copy_tags: self.copy_tags,
            tags_to_add: self.tags_to_add,
            variable_tags: self.variable_tags,
            create_rule: self.create_rule.map(BoundaryCreateRule::into_modelled),
            retain_rule: self.retain_rule,
            fast_restore_rule: self.fast_restore_rule,
            cross_region_copy_rules: self.cross_region_copy_rules,
            share_rules: self.share_rules,
            deprecate_rule: self.deprecate_rule,
            archive_rule: self.archive_rule,
        }
    }
}

/// `PolicyDetails`, carrying the schedules above.
#[smithy_macros::smithy(shape = "com.amazonaws.dlm#PolicyDetails")]
#[derive(Debug, Clone, Default)]
pub struct BoundaryPolicyDetails {
    pub policy_type: Option<String>,
    pub resource_types: Option<Vec<String>>,
    pub resource_locations: Option<Vec<String>>,
    pub target_tags: Option<Vec<Tag>>,
    pub schedules: Option<Vec<BoundarySchedule>>,
    pub parameters: Option<Parameters>,
    pub event_source: Option<EventSource>,
    pub actions: Option<Vec<Action>>,
    pub policy_language: Option<String>,
    pub resource_type: Option<String>,
    pub create_interval: Option<i32>,
    pub retain_interval: Option<i32>,
    pub copy_tags: Option<bool>,
    pub cross_region_copy_targets: Option<Vec<CrossRegionCopyTarget>>,
    pub cross_region_copy_configuration: Option<CrossRegionCopyConfiguration>,
    pub extend_deletion: Option<bool>,
    pub exclusions: Option<Exclusions>,
}

impl BoundaryPolicyDetails {
    /// This configuration as the modelled shape the record stores and every read
    /// projects.
    fn into_modelled(self) -> PolicyDetails {
        PolicyDetails {
            policy_type: self.policy_type,
            resource_types: self.resource_types,
            resource_locations: self.resource_locations,
            target_tags: self.target_tags,
            schedules: self
                .schedules
                .map(|schedules| {
                    schedules
                        .into_iter()
                        .map(BoundarySchedule::into_modelled)
                        .collect()
                }),
            parameters: self.parameters,
            event_source: self.event_source,
            actions: self.actions,
            policy_language: self.policy_language,
            resource_type: self.resource_type,
            create_interval: self.create_interval,
            retain_interval: self.retain_interval,
            copy_tags: self.copy_tags,
            cross_region_copy_targets: self.cross_region_copy_targets,
            cross_region_copy_configuration: self.cross_region_copy_configuration,
            extend_deletion: self.extend_deletion,
            exclusions: self.exclusions,
        }
    }
}

/// `CreateLifecyclePolicyRequest`, carrying the configuration above.
#[smithy_macros::smithy(shape = "com.amazonaws.dlm#CreateLifecyclePolicyRequest")]
#[derive(Debug, Clone, Default)]
pub struct BoundaryCreateLifecyclePolicyInput {
    pub execution_role_arn: String,
    pub description: String,
    pub state: String,
    pub policy_details: Option<BoundaryPolicyDetails>,
    pub tags: Option<std::collections::HashMap<String, String>>,
    pub default_policy: Option<String>,
    pub policy_class: Option<String>,
    pub create_interval: Option<i32>,
    pub retain_interval: Option<i32>,
    pub copy_tags: Option<bool>,
    pub extend_deletion: Option<bool>,
    pub cross_region_copy_targets: Option<Vec<CrossRegionCopyTarget>>,
    pub cross_region_copy_configuration: Option<CrossRegionCopyConfiguration>,
    pub exclusions: Option<Exclusions>,
}

impl BoundaryCreateLifecyclePolicyInput {
    /// This request as the modelled input the handler serves.
    pub fn into_modelled(self) -> CreateLifecyclePolicyInput {
        CreateLifecyclePolicyInput {
            execution_role_arn: self.execution_role_arn,
            description: self.description,
            state: self.state,
            policy_details: self.policy_details.map(BoundaryPolicyDetails::into_modelled),
            tags: self.tags,
            default_policy: self.default_policy,
            policy_class: self.policy_class,
            create_interval: self.create_interval,
            retain_interval: self.retain_interval,
            copy_tags: self.copy_tags,
            extend_deletion: self.extend_deletion,
            cross_region_copy_targets: self.cross_region_copy_targets,
            cross_region_copy_configuration: self.cross_region_copy_configuration,
            exclusions: self.exclusions,
        }
    }
}

/// `UpdateLifecyclePolicyRequest`, carrying the same configuration.
#[smithy_macros::smithy(shape = "com.amazonaws.dlm#UpdateLifecyclePolicyRequest")]
#[derive(Debug, Clone, Default)]
pub struct BoundaryUpdateLifecyclePolicyInput {
    pub policy_id: String,
    pub execution_role_arn: Option<String>,
    pub state: Option<String>,
    pub description: Option<String>,
    pub policy_details: Option<BoundaryPolicyDetails>,
    pub create_interval: Option<i32>,
    pub retain_interval: Option<i32>,
    pub copy_tags: Option<bool>,
    pub extend_deletion: Option<bool>,
    pub cross_region_copy_targets: Option<Vec<CrossRegionCopyTarget>>,
    pub cross_region_copy_configuration: Option<CrossRegionCopyConfiguration>,
    pub exclusions: Option<Exclusions>,
}

impl BoundaryUpdateLifecyclePolicyInput {
    /// This request as the modelled input the handler serves.
    pub fn into_modelled(self) -> UpdateLifecyclePolicyInput {
        UpdateLifecyclePolicyInput {
            policy_id: self.policy_id,
            execution_role_arn: self.execution_role_arn,
            state: self.state,
            description: self.description,
            policy_details: self.policy_details.map(BoundaryPolicyDetails::into_modelled),
            create_interval: self.create_interval,
            retain_interval: self.retain_interval,
            copy_tags: self.copy_tags,
            extend_deletion: self.extend_deletion,
            cross_region_copy_targets: self.cross_region_copy_targets,
            cross_region_copy_configuration: self.cross_region_copy_configuration,
            exclusions: self.exclusions,
        }
    }
}
