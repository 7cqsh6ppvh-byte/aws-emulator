// SPDX-License-Identifier: CC0-1.0

//! The BAKE TIME a deployment group's deployments hold for and the MANAGED HOOK
//! configuration they run under: the two members of a group's own description
//! that no request of this service names, and the one place what they report is
//! chosen.
//!
//! # The rule this module implements
//!
//! A read of a deployment group describes the group's WHOLE configuration, the
//! members the service supplies itself included — a group reports its bake time
//! and its managed-hook configuration on every read, whatever it was created
//! with. That is what lets a client read the number it compares, sums into a
//! timeout or renders, and dereference the configuration to decide whether a
//! managed-hook role is set, instead of having to tell "the API described
//! nothing" apart from "the group has nothing configured". So a group with
//! NEITHER configured reports both all the same, as the values such a group has:
//! no minutes of bake time ([`NO_BAKE_TIME`]), and the fixed sentinel
//! [`NO_EXECUTION_ROLE`] in place of a role ARN.
//!
//! Neither member is something a caller of this service can set: no member of
//! `CreateDeploymentGroupInput` or `UpdateDeploymentGroupInput` carries a bake
//! time or a managed-hook role
//! (`smithy_query(query="shape",shape="CreateDeploymentGroupInput")`), and no
//! operation of this service writes one, so every group it holds is a group with
//! neither — which is exactly what the two values here describe. A group that
//! could carry either would report what it carries, and nothing else about the
//! projection ([`crate::state::deployment_group_info`], which both
//! `GetDeploymentGroup` and `BatchGetDeploymentGroups` answer from, so a group
//! never describes itself differently per operation) would change.

use crate::ops::types::ManagedHookConfig;

/// The bake time of a deployment group that has none, in the minutes
/// `DeploymentGroupInfo$bakeTime` counts: such a group bakes for no time at all,
/// which is a number a client can compare and sum rather than an absent member.
pub const NO_BAKE_TIME: i32 = 0;

/// The `executionRoleArn` of a deployment group with no managed-hook execution
/// role: a fixed sentinel rather than an omitted member or an empty string, so a
/// client that dereferences the member always reads a string and learns there is
/// no role by comparing it against this one.
pub const NO_EXECUTION_ROLE: &str = "NONE";

/// The `managedHookConfig` every deployment group this service holds reports:
/// the configuration of a group with no managed-hook execution role, carrying
/// [`NO_EXECUTION_ROLE`] where a group with one carries its ARN.
#[must_use]
pub fn managed_hook_config() -> ManagedHookConfig {
    ManagedHookConfig {
        execution_role_arn: Some(NO_EXECUTION_ROLE.to_string()),
    }
}
