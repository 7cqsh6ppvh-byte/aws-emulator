// SPDX-License-Identifier: CC0-1.0

//! The group a FORCED delete is taking down: the state it is reported in while its instances
//! end, and the instant its record goes away.
//!
//! # The rule this module implements
//!
//! `ForceDelete` "specifies that the group is to be deleted along with all instances
//! associated with the group, WITHOUT waiting for all instances to be terminated"
//! (`DeleteAutoScalingGroupType$ForceDelete`), and `AutoScalingGroup$Status` is "the current
//! state of the Auto Scaling group when the DeleteAutoScalingGroup operation is in progress"
//! (`smithy_query(query="doc",shape="AutoScalingGroup",member="Status")`). So a delete that
//! has instances to end does NOT take the group's record with it as it answers: the delete
//! starts, the instances are terminated where they live, and the group goes on being reported
//! — under [`DELETE_IN_PROGRESS`], holding the members it is ending — until those instances
//! have ended. The group's record is gone once they have.
//!
//! Which is what makes the documented way to wait for a group to drain work: a client that
//! polls `DescribeAutoScalingGroups` until the group is no longer reported has, at that
//! instant, no instance of that group left in the account — so the subnets, security groups
//! and VPC it launched them into can be taken down without a dependency violation.
//!
//! The waiting is on Amazon EC2's own record of each instance
//! ([`super::ec2_instances::ended`]), not on a span of this service's own: the instances are
//! the account's own Amazon EC2 instances, and "ended" is the state EC2's clock moves them to
//! ([`ec2::TRANSITION_DELAY`]). A group whose delete left it with no member to wait for is
//! removed by the delete itself, so nothing is reported in this state with nothing left to
//! end.

use std::time::SystemTime;

use ::service_com_amazonaws_ec2_amazonec2::state as ec2;

use super::{ec2_instances, AutoScalingState, LIFECYCLE_TERMINATING};

/// The `AutoScalingGroup$Status` of a group whose delete is in progress, as Amazon EC2 Auto
/// Scaling words it.
///
/// Fixed text: the member reports the state the group is in, which is the same words for
/// every group — nothing of the request or of the group is in it.
pub const DELETE_IN_PROGRESS: &str = "Delete in progress";

impl super::StoredGroup {
    /// Whether this group's delete is in progress: it is being taken down and is reported
    /// only until the instances it is ending have ended.
    ///
    /// THE ONE reading of that state, so every pass that must leave such a group alone — a
    /// convergence that would launch capacity for it, a rebalance that would move its
    /// members ([`super::zone_rebalance`]) — asks the same question.
    #[must_use]
    pub fn is_deleting(&self) -> bool {
        self.status.as_deref() == Some(DELETE_IN_PROGRESS)
    }
}

impl AutoScalingState {
    /// Start the forced delete of `group_name`: the group is reported
    /// [`DELETE_IN_PROGRESS`], maintains no capacity any more, keeps no warm pool, and holds
    /// every member it is ending in `Terminating`.
    ///
    /// The instances themselves are terminated by the caller, where they live
    /// ([`ec2_instances::terminate`]): this is the group's own record of the delete. A delete
    /// is not a capacity change the group can be short of afterwards, so the sizes it
    /// maintains go to zero — nothing is launched into a group that is being taken down — and
    /// the holds its lifecycle hooks had are discarded, because `ForceDelete` "also deletes
    /// any outstanding lifecycle actions associated with the group".
    ///
    /// Does nothing for a name no group answers to.
    pub fn begin_group_deletion(&mut self, group_name: &str) {
        let Some(group) = self.groups.get_mut(group_name) else {
            return;
        };
        group.status = Some(DELETE_IN_PROGRESS.to_string());
        group.min_size = 0;
        group.max_size = 0;
        group.desired_capacity = 0;
        group.owes_launch = false;
        group.launch_retry_due = None;
        group.pending_capacity = None;
        // "If the group has a warm pool, the force delete option also deletes the warm pool"
        // (`DeleteAutoScalingGroup`): the pool's instances are terminated where they live by
        // the caller, and the pool itself goes with the delete rather than being maintained
        // while the group is taken down.
        group.warm_pool = None;
        for instance in &mut group.instances {
            instance.lifecycle_state = LIFECYCLE_TERMINATING.to_string();
            instance.pending_lifecycle_actions.clear();
            instance.held_step = None;
            // Nothing of this service's own clock moves them any further: what the group is
            // waiting for is Amazon EC2 ending them ([`Self::retire_deleted_groups`]).
            instance.transition_due = None;
            instance.health_check_due = None;
        }
    }

    /// Drop every member of a group whose delete is in progress that Amazon EC2 has ENDED,
    /// and the group itself once none is left.
    ///
    /// A change the CLOCK owes, which is why [`AutoScalingState::materialize_due`] retires it
    /// and a REPORTING operation materialises it: the instances end on Amazon EC2's own clock
    /// whether or not anybody calls, and the group's record goes away at the same instant for
    /// every reader.
    pub fn retire_deleted_groups<Eng: Send + Sync + 'static>(&mut self, engine: &Eng) {
        let deleting: Vec<String> = self
            .groups
            .values()
            .filter(|group| group.is_deleting())
            .map(|group| group.name.clone())
            .collect();
        for group_name in deleting {
            let Some(group) = self.groups.get(&group_name) else {
                continue;
            };
            let instance_ids: Vec<String> = group
                .instances
                .iter()
                .map(|instance| instance.instance_id.clone())
                .collect();
            // Read with no group of this store borrowed across Amazon EC2's own store, the
            // order every consumer of that store here takes.
            let ended = ec2_instances::ended(engine, &instance_ids);
            let Some(group) = self.groups.get_mut(&group_name) else {
                continue;
            };
            group
                .instances
                .retain(|instance| !ended.contains(&instance.instance_id));
            if group.instances.is_empty() {
                self.groups.remove(&group_name);
            }
        }
    }

    /// The instant a group whose delete is in progress is next worth looking at: the span
    /// Amazon EC2 takes to end an instance it is shutting down, measured from `now`.
    ///
    /// The clock pump waits for the earliest instant this store owes something at
    /// ([`super::lifecycle_events`]), and what such a group owes is OWED BY AMAZON EC2 — the
    /// instances it terminated reach `terminated` on that service's clock
    /// ([`ec2::TRANSITION_DELAY`]), and this service's record of the group goes away when
    /// they do. So the pump is told to look again then, and a client watching the group's
    /// event stream needs no further Auto Scaling call for the group to disappear.
    #[must_use]
    pub fn deleting_group_due_at(&self, now: SystemTime) -> Option<SystemTime> {
        self.groups
            .values()
            .any(super::StoredGroup::is_deleting)
            .then(|| now + ec2::TRANSITION_DELAY)
    }
}
