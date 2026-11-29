// SPDX-License-Identifier: CC0-1.0

//! The configuration IN FORCE on a cluster's NODES: the launch's own configuration with the
//! reconfiguration of the node's instance group applied over it.
//!
//! # The rule this module implements
//!
//! A cluster's launch states the configuration of its applications
//! (`RunJobFlow$Configurations`), and a modification states "a list of new or modified
//! configurations to apply for an instance group"
//! (`InstanceGroupModifyConfig$Configurations`, applied `MERGE` or `OVERWRITE`), so the
//! configuration an application RUNS with on a node is the cluster's own with the
//! specification that node's group has had applied over it — which is the documented way to
//! change the configuration of a cluster that is already running. The reconfigured
//! classification is the file the group's nodes read, so a property it carries is the one in
//! force there and a classification the group does not name is left exactly as the launch
//! set it.
//!
//! What this is read FOR is everything that runs on a node: which metastore a statement of
//! that node's SQL client resolves against ([`super::uses_glue_data_catalog`]), what that
//! client's own `set` command answers ([`super::step_session_config`]), the Hadoop properties
//! its filesystem CLI reports ([`super::hadoop_configuration`]) and the Spark properties a
//! submission is filled in from ([`super::spark_submission`], [`super::spark_step_run`]).
//! What a cluster REPORTS as its `Configurations` is not: that member is the specification
//! the launch was given, which a group's reconfiguration does not rewrite — it is reported on
//! the GROUP, as the configurations it requested and the ones it last successfully applied.
//!
//! A step's command line runs on the cluster's PRIMARY node ([`ClusterRecord::primary_node_key`]),
//! so the group whose specification is read here is the one that runs that node — "valid
//! values are MASTER, CORE or TASK" (`InstanceGroupConfig$InstanceRole` doc).
//!
//! # What the reconfiguration TYPE decides, and where
//!
//! "Type of reconfiguration requested. Valid values are MERGE and OVERWRITE."
//! (`InstanceGroupModifyConfig$ReconfigurationType` doc) is about the specification the GROUP
//! holds: a merge keeps the classifications the group already requested that the modification
//! does not name again and an overwrite is the submitted specification alone, which is applied
//! where that specification is stored ([`InstanceGroupRecord::begin_reconfiguration`]). What
//! this module does with the result is the other relation: the group's applied specification is
//! what is in force on its nodes, over the CLUSTER's own for the classifications it names, so a
//! property the launch set that the group's specification does not name is still the property
//! those nodes read — an overwrite of a group's specification is not a removal of the cluster's.

use super::*;

impl ClusterRecord {
    /// The configuration the applications on this cluster's primary node run with.
    ///
    /// It is the cluster's own configuration with the specification the group that runs that
    /// node has APPLIED over it: a group with a reconfiguration still in flight goes on
    /// running with what it was already running with, because the clock has not made that
    /// reconfiguration due yet ([`InstanceGroupRecord::advance_to`]).
    ///
    /// Bounded by what the store already holds: a cluster's configuration tree is capped when
    /// it is launched ([`MAX_CONFIGURATION_ENTRIES`]) and a group's when it is modified
    /// ([`MAX_INSTANCE_GROUP_CONFIGURATIONS`]), so the merge walks those two and nothing
    /// else.
    #[must_use]
    pub fn node_configurations(&self) -> Vec<Configuration> {
        let mut held = self.configurations.clone();
        for group in self
            .groups
            .iter()
            .filter(|group| group.config.instance_role == instance_group_type::MASTER)
        {
            for applied in applied_configurations(group) {
                match held
                    .iter_mut()
                    .find(|carried| carried.classification == applied.classification)
                {
                    Some(carried) => *carried = reconfigured(carried, applied),
                    None => held.push(applied.clone()),
                }
            }
        }
        held
    }
}

/// The specification `group`'s nodes are RUNNING with: the one the clock has made applied.
///
/// A group with nothing pending is running with the specification it holds, whether that came
/// from the launch or from a reconfiguration the clock has since made due — which is what
/// `advance_to` records as the last successfully applied one. A group whose reconfiguration
/// is still in flight is running with the one it had applied before it, and a group whose
/// FIRST reconfiguration is still in flight has had nothing applied yet.
fn applied_configurations(group: &InstanceGroupRecord) -> &[Configuration] {
    if group.pending_configurations_version.is_some() {
        return group
            .last_successfully_applied_configurations
            .as_deref()
            .unwrap_or_default();
    }
    group.config.configurations.as_deref().unwrap_or_default()
}

/// One classification's file as the reconfiguration leaves it on the node: the properties the
/// group's specification sets over the ones the launch set, and the nested structures the
/// group's names where it names any.
fn reconfigured(carried: &Configuration, applied: &Configuration) -> Configuration {
    let mut properties = carried.properties.clone().unwrap_or_default();
    properties.extend(applied.properties.clone().unwrap_or_default());
    Configuration {
        classification: applied.classification.clone(),
        configurations: applied
            .configurations
            .clone()
            .or_else(|| carried.configurations.clone()),
        properties: (!properties.is_empty()).then_some(properties),
    }
}
