// SPDX-License-Identifier: CC0-1.0

//! WHICH security groups a cluster's Amazon EC2 instances are launched BEHIND.
//!
//! One concern of this service's state, and the membership side of the groups a launch names
//! — as against the ingress written ONTO them, which is [`super::managed_security_groups`].
//!
//! A launch names its groups PER ROLE: "the identifier of the Amazon EC2 security group for
//! the master node" beside "a list of additional Amazon EC2 security group IDs for the master
//! node" (`JobFlowInstancesConfig$EmrManagedMasterSecurityGroup`,
//! `$AdditionalMasterSecurityGroups`), and "the identifier of the Amazon EC2 security group
//! for the core and task nodes" beside "a list of additional Amazon EC2 security group IDs
//! for the core and task nodes" (`$EmrManagedSlaveSecurityGroup`,
//! `$AdditionalSlaveSecurityGroups`). So the groups an instance of a cluster is a member of
//! are the ones its own role names: the primary node runs behind the primary group and the
//! primary additions, and every core and task node — whether its capacity came from an
//! instance group or an instance fleet — runs behind the core/task group and the core/task
//! additions.
//!
//! Membership is not this service's resource either: an instance belongs to a group because
//! the launch Amazon EMR made in the service that owns instances named that group
//! ([`super::launch_cluster_instances`] states them as
//! `RunInstancesRequest$SecurityGroupIds`), which is also why `ec2:DescribeInstances` on one
//! of a cluster's nodes reports them. Nothing is stored here that the cluster's own record
//! does not already hold — this is the one reading of that record a launch takes its groups
//! from, so the groups a node comes up behind and the groups
//! `Ec2InstanceAttributes` reports cannot disagree.
//!
//! The service-access group is NOT one of them: it is the group "for the Amazon EMR service
//! to access clusters in VPC private subnets" (`$ServiceAccessSecurityGroup`), so it is the
//! source of traffic the nodes admit rather than a group a node is a member of.

use super::*;

/// The security groups the instances filling each role of one cluster are launched behind, as
/// that cluster's record names them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeSecurityGroups {
    /// The groups the cluster's PRIMARY instances run behind.
    pub master: Vec<String>,
    /// The groups its CORE and TASK instances run behind.
    pub slave: Vec<String>,
}

/// The most security groups one ROLE of a cluster may name.
///
/// A node is launched behind the groups its role names, and AWS publishes a maximum of 16
/// security groups per network interface (Amazon VPC quotas, "Security groups per network
/// interface"), which is also as many as the service that owns instances launches one with
/// — so a role naming more describes a node Amazon EC2 cannot launch. Neither member the
/// launch states them in carries a modelled `@length`, and what a role names is handed to
/// EVERY launch this cluster's collections make, so the bound is held at the launch
/// ([`node_security_group_count_refusal`]) and nothing past it is ever stored.
pub const MAX_SECURITY_GROUPS_PER_NODE: usize = 16;

/// How many security groups one role's two members name together.
fn named_count(managed: Option<&str>, additional: Option<&[String]>) -> usize {
    managed.into_iter().count() + additional.map_or(0, <[String]>::len)
}

/// What a launch naming more groups for one of its roles than a node may be a member of is
/// refused with, or `None` for a launch within the bound.
///
/// The refusal names the MEMBER the groups were stated in and how many it carried, in the
/// shape every ceiling of this launch is refused in (`RunJobFlow`'s own instance-group,
/// fleet and step ceilings).
pub fn node_security_group_count_refusal(instances: &JobFlowInstancesConfig) -> Option<String> {
    for (member, named) in [
        (
            "AdditionalMasterSecurityGroups",
            named_count(
                instances.emr_managed_master_security_group.as_deref(),
                instances.additional_master_security_groups.as_deref(),
            ),
        ),
        (
            "AdditionalSlaveSecurityGroups",
            named_count(
                instances.emr_managed_slave_security_group.as_deref(),
                instances.additional_slave_security_groups.as_deref(),
            ),
        ),
    ] {
        if named > MAX_SECURITY_GROUPS_PER_NODE {
            return Some(format!(
                "{member} carries {named} security groups; a node is launched with at most \
                 {MAX_SECURITY_GROUPS_PER_NODE}"
            ));
        }
    }
    None
}

/// The groups one role is launched behind: the group Amazon EMR manages for it first, then the
/// additional groups the launch listed for it.
///
/// A member that names no group — one the launch left out, or left as whitespace — names
/// nothing, and a group named twice (as the managed group and again as an addition, or twice
/// in the list) makes the instance a member of it once: a launch applies a set of groups, so
/// what a node runs behind is each named group once, in the order the launch states them. The
/// groups already taken are held as a SET, so the reading costs one pass over a list the
/// launch already held to [`MAX_SECURITY_GROUPS_PER_NODE`].
fn behind(managed: Option<&str>, additional: &[String]) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    let mut taken: BTreeSet<&str> = BTreeSet::new();
    for named in managed.into_iter().chain(additional.iter().map(String::as_str)) {
        let group_id = named.trim();
        if group_id.is_empty() || !taken.insert(group_id) {
            continue;
        }
        groups.push(group_id.to_string());
    }
    groups
}

impl NodeSecurityGroups {
    /// The groups `cluster`'s launch named for each of its roles.
    pub fn of(cluster: &ClusterRecord) -> Self {
        // The managed group of each role is read through the one reading of those three
        // members ([`ManagedSecurityGroups::of`]), so the group a node is launched behind and
        // the group Amazon EMR writes its rules onto are the same group.
        let managed = ManagedSecurityGroups::of(cluster);
        Self {
            master: behind(
                managed.master.as_deref(),
                &cluster.instances.additional_master_security_groups,
            ),
            slave: behind(
                managed.slave.as_deref(),
                &cluster.instances.additional_slave_security_groups,
            ),
        }
    }

    /// The groups the instances filling `role` run behind.
    ///
    /// The roles are `MASTER`, `CORE` and `TASK` (`InstanceRoleType`, `InstanceFleetType`),
    /// and the two members a launch states are the primary's and the core/task nodes' — so
    /// every role that is not the primary is a core/task node and takes the second set.
    pub fn for_role(&self, role: &str) -> &[String] {
        if role.eq_ignore_ascii_case(instance_group_type::MASTER) {
            &self.master
        } else {
            &self.slave
        }
    }
}
