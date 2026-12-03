// SPDX-License-Identifier: CC0-1.0

//! `DeploymentGroupInfo`: a deployment group as AWS describes it on the wire, and
//! the `ManagedHookConfig` it carries.
//!
//! This is the ONE `DeploymentGroupInfo` type of this crate — the shape both
//! `GetDeploymentGroup` and `BatchGetDeploymentGroups` answer with — so what it
//! declares is what every read of a deployment group reports.
//!
//! It is declared here rather than beside the other shared shapes because AWS
//! answers with two members the published model snapshot does not declare, and
//! that snapshot is kept exactly as shipped (see
//! `smithy-model/LOCAL-ADDITIONS.md`):
//!
//! * `bakeTime` — the minutes a deployment of the group bakes for, reported on
//!   every read as a number (`0` for a group with no bake time).
//! * `managedHookConfig` — the group's managed-hook configuration, a structure
//!   carrying `executionRoleArn`. The snapshot declares neither the member nor a
//!   `ManagedHookConfig` shape.
//!
//! So the type is generated, like every other modelled shape of this crate, from
//! a model file — the small overlay `smithy-model/local-additions.json`, which
//! restates the members the snapshot declares against the snapshot's own targets,
//! so every length, pattern and default trait is captured as the snapshot spells
//! it, and adds those two. Nothing about the wire is hand-written: the member
//! names, the shape ids and the constraints all come from that file.
//!
//! What the two added members CARRY is not decided here: it is
//! [`crate::state::bake_and_managed_hook`], read where the stored group is
//! projected ([`crate::state::deployment_group_info`]).
//!
//! `tests/all/deployment_group_bake_and_managed_hook.rs` pins both members on the
//! wire, over a set of deployment groups, and holds this overlay to the snapshot's
//! own member list.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// The overlay, read again here so cargo knows this module depends on it.
///
/// `smithy_model!` reads that file during macro expansion, and a file a proc
/// macro reads is invisible to cargo's change detection: without this, an edit to
/// the overlay would leave the already-compiled declaration in place.
/// `include_str!` is the read cargo does see.
const _OVERLAY_MODEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// A deployment group as every read of one reports it.
#[smithy_macros::smithy(shape = "com.amazonaws.codedeploy#DeploymentGroupInfo")]
#[derive(Debug, Clone, Default)]
pub struct DeploymentGroupInfo {
    pub application_name: Option<String>,
    pub deployment_group_id: Option<String>,
    pub deployment_group_name: Option<String>,
    pub deployment_config_name: Option<String>,
    pub ec2_tag_filters: Option<Vec<EC2TagFilter>>,
    pub on_premises_instance_tag_filters: Option<Vec<TagFilter>>,
    pub auto_scaling_groups: Option<Vec<AutoScalingGroup>>,
    pub service_role_arn: Option<String>,
    pub target_revision: Option<RevisionLocation>,
    pub trigger_configurations: Option<Vec<TriggerConfig>>,
    pub alarm_configuration: Option<AlarmConfiguration>,
    pub auto_rollback_configuration: Option<AutoRollbackConfiguration>,
    pub deployment_style: Option<DeploymentStyle>,
    pub outdated_instances_strategy: Option<String>,
    pub blue_green_deployment_configuration: Option<BlueGreenDeploymentConfiguration>,
    pub load_balancer_info: Option<LoadBalancerInfo>,
    pub last_successful_deployment: Option<LastDeploymentInfo>,
    pub last_attempted_deployment: Option<LastDeploymentInfo>,
    pub ec2_tag_set: Option<EC2TagSet>,
    pub on_premises_tag_set: Option<OnPremisesTagSet>,
    pub compute_platform: Option<String>,
    pub ecs_services: Option<Vec<ECSService>>,
    pub ec2_deployment_options: Option<EC2DeploymentOptions>,
    pub termination_hook_enabled: bool,
    /// The minutes the group's deployments bake for. Carries the snapshot's own
    /// `Duration` default, so every answer reports a number.
    pub bake_time: i32,
    /// The group's managed-hook configuration; see the module documentation.
    pub managed_hook_config: Option<ManagedHookConfig>,
}

/// The managed-hook configuration of a deployment group: the role its managed
/// hooks run under, or the sentinel for a group that has none.
#[smithy_macros::smithy(shape = "com.amazonaws.codedeploy#ManagedHookConfig")]
#[derive(Debug, Clone, Default)]
pub struct ManagedHookConfig {
    pub execution_role_arn: Option<String>,
}
