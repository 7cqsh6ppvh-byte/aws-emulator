// SPDX-License-Identifier: CC0-1.0

//! The members a group holds in an Availability Zone it NO LONGER DECLARES.
//!
//! # The rule this module implements
//!
//! A group's `AvailabilityZones` are "a list of Availability Zones where instances in the
//! Auto Scaling group can be created" and its `VPCZoneIdentifier` is "a comma-separated list
//! of subnet IDs for a virtual private cloud (VPC) where instances in the Auto Scaling group
//! can be created"
//! (`smithy_query(query="doc",shape="UpdateAutoScalingGroupType",member="VPCZoneIdentifier")`),
//! and `AZRebalance` is the process that "balances the number of EC2 instances in the group
//! across the Availability Zones in the region": the zones a group DECLARES are the only
//! zones its capacity may be held in, so a member in a zone the group has stopped declaring
//! is one the group terminates, launching a replacement for the capacity it was providing
//! into a zone the group does declare.
//!
//! It is the group's own doing rather than a later request's: an update that moves a group to
//! another zone or another subnet is served, and the group converges on the declaration it is
//! left with with no further call from anybody — which is how a client migrates a group
//! between subnets or zones. So it is a change the CLOCK owes, materialised by
//! [`AutoScalingState::materialize_due`] like every other.
//!
//! What is NOT moved: a member already on its way out of the group (it is leaving anyway),
//! one parked in `Standby` (it is out of service, and the group's capacity is not met by it),
//! a member of a group whose delete is in progress ([`super::group_deletion`]), and the
//! members of a group that declares no zone at all — there is then no zone to move them to.
//! A group that has suspended a process this needs — [`PROCESS_AZ_REBALANCE`], which is what
//! rebalances the zones, [`super::PROCESS_TERMINATE`], which is what takes an instance out,
//! or [`super::PROCESS_LAUNCH`], which is what puts the replacement in — moves nothing and
//! goes on reporting the member where it is.

use std::time::SystemTime;

use super::{
    AutoScalingState, InstanceLifecycle, InstanceLifecycleChange, StoredGroup, LIFECYCLE_TRANSITION,
    PROCESS_LAUNCH, PROCESS_TERMINATE,
};

/// The process that keeps a group's capacity in the Availability Zones it declares, as the
/// published catalog of scaling processes names it ([`super::SCALING_PROCESS_TYPES`]).
pub const PROCESS_AZ_REBALANCE: &str = "AZRebalance";

/// What the activity of a member the group moved out of a zone it no longer declares records.
///
/// The sentence Amazon EC2 Auto Scaling words that activity with: the instance was taken out
/// of service because the group rebalanced its Availability Zones. Fixed text, with nothing
/// of the request or of this run in it.
pub const ZONE_REBALANCE_REASON: &str = "an instance was taken out of service in response to \
                                         an Availability Zone rebalance of the group";

/// And what asked for the capacity the group then launches: the rebalanced capacity has to be
/// provided in a zone the group declares, which is what the activity of that launch records.
pub const ZONE_REBALANCE_REPLACEMENT_REASON: &str = "an instance was launched in response to \
                                                     an Availability Zone rebalance of the \
                                                     group";

impl StoredGroup {
    /// Whether this group REBALANCES its Availability Zones: the processes that would carry
    /// the rebalance out are all running, and the group is not being taken down.
    #[must_use]
    pub fn rebalances_availability_zones(&self) -> bool {
        !self.is_deleting()
            && !self.is_process_suspended(PROCESS_AZ_REBALANCE)
            && !self.is_process_suspended(PROCESS_TERMINATE)
            && !self.is_process_suspended(PROCESS_LAUNCH)
    }

    /// The members this group holds in a zone it does not declare: the instances a rebalance
    /// moves.
    ///
    /// Empty for a group that declares no zone — there is nowhere to move them to — and for
    /// one every member of which is in a declared zone, which is every group whose
    /// declaration has not changed under it.
    pub fn members_outside_declared_zones(&self) -> Vec<String> {
        if self.availability_zones.is_empty() {
            return Vec::new();
        }
        self.instances
            .iter()
            .filter(|instance| {
                !instance.is_leaving_group()
                    && !instance.is_in_standby()
                    && !self
                        .availability_zones
                        .contains(&instance.availability_zone)
            })
            .map(|instance| instance.instance_id.clone())
            .collect()
    }
}

impl AutoScalingState {
    /// Move every member a group holds outside the zones it declares: terminate it, and let
    /// the group converge on the capacity it is configured for — which launches the
    /// replacement into a zone (and a subnet) the group does declare.
    ///
    /// THE ONE path a rebalance takes, and the same one a failed health check takes a member
    /// out by ([`super::AutoScalingState::replace_unhealthy_instances`]): the instance leaves
    /// through the group's own termination and the replacement comes from the group's own
    /// convergence, so a rebalanced member is terminated, announced and replaced exactly as
    /// any other member the group takes out of service.
    pub fn rebalance_declared_zones<Eng: Send + Sync + 'static>(
        &mut self,
        engine: &Eng,
        now: SystemTime,
    ) {
        // Read out before anything is moved, so no group is borrowed across the termination
        // and the launch below.
        let moving: Vec<(String, Vec<String>)> = self
            .groups
            .values()
            .filter(|group| group.rebalances_availability_zones())
            .map(|group| (group.name.clone(), group.members_outside_declared_zones()))
            .filter(|(_, instance_ids)| !instance_ids.is_empty())
            .collect();
        for (group_name, instance_ids) in moving {
            let Some(group) = self.groups.get(&group_name) else {
                continue;
            };
            let arn = group.arn.clone();
            // The capacity the group is configured for does not change: the instances went
            // out of service under it, so what it is short of is what it launches.
            let desired_capacity = group.desired_capacity;
            let cause = Self::reason_cause(now, ZONE_REBALANCE_REASON);
            let replacement_cause = Self::reason_cause(now, ZONE_REBALANCE_REPLACEMENT_REASON);
            let due = now + LIFECYCLE_TRANSITION;
            self.terminate_group_instances(engine, &group_name, &instance_ids, now, due);
            for instance_id in &instance_ids {
                self.record_instance_lifecycle_change(
                    engine,
                    &InstanceLifecycleChange {
                        kind: InstanceLifecycle::Terminated,
                        group_name: &group_name,
                        group_arn: &arn,
                        instance_id,
                        cause: &cause,
                        start_time: now,
                        due,
                    },
                );
            }
            // The same convergence every change to a group's size goes through, which is what
            // launches the replacements into the group's own declaration — recorded under its
            // own cause, since what it did was launch an instance rather than take one out.
            self.apply_capacity(engine, &group_name, desired_capacity, &replacement_cause, now);
        }
    }
}
