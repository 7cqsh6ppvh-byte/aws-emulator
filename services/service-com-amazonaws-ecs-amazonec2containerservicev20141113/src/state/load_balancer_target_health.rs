// SPDX-License-Identifier: CC0-1.0

//! Which of the registrations a load-balanced service's tasks owe are IN PLACE, and the stage
//! a task of such a service is reported in until its own are.
//!
//! Registering a task with the target group its service binds is task-level work Amazon ECS
//! finishes AFTER the task's containers are up and BEFORE the task is running: the ECS task
//! lifecycle gives that work its own status — "`ACTIVATING`: after a task has reached the
//! RUNNING state, any container-level and task-level work is being performed", of which
//! registering the task with a load balancer target group is one — and `Task$lastStatus`
//! reports it ([`STATUS_ACTIVATING`]). It is the counterpart of the `DEACTIVATING` the task
//! is reported in while the same registration is being taken OUT again
//! ([`STATUS_DEACTIVATING`], [`super::load_balancer_targets`]).
//!
//! So a task whose placement binds a target group is `ACTIVATING` until that very work is
//! done — until the registration it owes has been MADE in each group its placement names —
//! and `RUNNING` from then on. What the load balancer then FINDS about that registration is
//! none of this status's business: `CreateService$healthCheckGracePeriodSeconds` is "the
//! period of time, in seconds, that the Amazon ECS service scheduler ignores unhealthy
//! Elastic Load Balancing, VPC Lattice, and container health checks after a task has first
//! started", and adds that "if your service has more running tasks than desired, unhealthy
//! tasks in the grace period might be stopped to reach the desired count" — a task that has
//! STARTED, and is counted by `Service$runningCount`, "the number of tasks in the cluster
//! that are in the RUNNING state", while the load balancer reports its target anything but
//! healthy. A status that waited for the verdict instead would hold every load-balanced task
//! out of `RUNNING` for as long as that group's checks take to reach one — a cadence and a
//! threshold the target group's own configuration decides — and leave a service whose target
//! nothing answers reporting no running task at all.
//!
//! Whether the registration is in place is asked of the Elastic Load Balancing v2 store,
//! which OWNS it: the group holds exactly the registrations `DescribeTargetHealth` reports
//! (`ELBv2 state::TargetGroupRecord::targets`), so what a task's `ACTIVATING` ends on is
//! exactly what a client reading that group sees appear in it.
//!
//! LOCK ORDER: [`settle_load_balancer_target_health`] takes this store's lock to read the
//! registrations its services need, releases it, reads the Elastic Load Balancing v2 store
//! under that store's own lock, releases that, and only then records what it read here — the
//! one-directional, guard-free discipline every cross-store access of this service follows
//! (see [`super::load_balancer_targets`]).
//!
//! The move out of `ACTIVATING` is owed whether or not anybody calls, so the instant to look
//! again at a registration that is not in place yet is recorded WITH it
//! ([`TaskTargetHealth`]) and is one of the instants the clock pump waits for: nothing is ever
//! slept for here.

use ::std::collections::{BTreeMap, BTreeSet};
use ::std::time::{Duration, SystemTime};

use super::*;

/// How long this store waits before looking again at a registration a task owes that is not in
/// place yet.
///
/// The look costs a read of the other service's store, so a registration this scheduler still
/// owes is looked at again on a span rather than over and over: the reconcile that makes it is
/// what puts it in place ([`super::load_balancer_targets`]), and this is only how often this
/// store asks whether it is there.
pub const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(250);

/// Which of the registrations ONE task owes are in place.
#[derive(Debug, Default, Clone)]
pub struct TaskTargetHealth {
    /// The ARN of each target group that HOLDS this task's registration — the question a
    /// task's move out of `ACTIVATING` turns on
    /// ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::settle_activating_tasks`]).
    pub registered: BTreeSet<String>,
    /// When to look again, for a task that still owes a registration nothing holds yet:
    /// [`LOOK_AGAIN_AFTER`] from the instant it was read. `None` for a task owing none.
    pub look_again_at: Option<SystemTime>,
}

/// Record which of the registrations Amazon ECS owns are IN PLACE — the one call a door, or the
/// clock pump, makes for it
/// ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::load_balancer_target_health`]).
///
/// Reporting only: it reads the Elastic Load Balancing v2 store and writes nothing to it, and
/// what it records here is what that store already answers for every caller.
///
/// Called with NO guard of this store held (see this module's header). Nothing is recorded
/// when the Elastic Load Balancing v2 store is unreachable (the engine is not the shared
/// in-memory one): there is then no target group holding a registration to have determined
/// anything about, so a task waits on nothing.
pub fn settle_load_balancer_target_health<Eng: Send + Sync + 'static>(engine: &Eng) {
    let Some(state) = service_state(engine) else {
        return;
    };
    // The guard this statement takes is a TEMPORARY: it is released at the end of the
    // statement, so nothing below holds it.
    let wanted = state.lock().load_balancer_target_registrations();
    let read = read_target_health(engine, &wanted, SystemTime::now());
    state.lock().load_balancer_target_health = read;
}

/// Which of `wanted` the groups they name HOLD, gathered per task.
///
/// A registration the group holds is in place, whatever health the load balancer's checks have
/// since found for it. One the group does NOT hold is in place exactly when Amazon ECS has
/// already made it ([`TargetRegistration::already_placed`]): from then on the membership of the
/// group is whatever the Elastic Load Balancing callers left there, so a registration one of
/// them took out is nothing the task still waits for — while one this scheduler has not made
/// yet is work it still owes. A binding naming a target group that store does not hold is in
/// place too: there is no group left to register anything into.
fn read_target_health<Eng: Send + Sync + 'static>(
    engine: &Eng,
    wanted: &[TargetRegistration],
    now: SystemTime,
) -> BTreeMap<String, TaskTargetHealth> {
    let mut read: BTreeMap<String, TaskTargetHealth> = BTreeMap::new();
    if wanted.is_empty() {
        return read;
    }
    let Some(state) =
        ::service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::state::service_state(
            engine,
        )
    else {
        return read;
    };
    let look_again = now + LOOK_AGAIN_AFTER;
    let store = state.lock();
    for registration in wanted {
        let held = store.target_groups.get(&registration.target_group_arn);
        let settled = match held {
            Some(group) => {
                // The key the group holds a registration of this target under — a binding that
                // names no port takes the group's own, exactly as the reconcile that makes the
                // registration reads it ([`super::load_balancer_targets`]).
                let key = (
                    registration.target_id.clone(),
                    registration.port.or(group.port),
                );
                group.targets.contains_key(&key) || registration.already_placed
            }
            // A binding naming a group this store does not hold.
            None => true,
        };
        let entry = read.entry(registration.task_arn.clone()).or_default();
        if settled {
            entry
                .registered
                .insert(registration.target_group_arn.clone());
            continue;
        }
        // Still owed: the reconcile that makes it runs on this store's own passes, so the look
        // is owed again one span of this store's own from here rather than over and over. Every
        // binding of this read is looked at again at that same instant.
        entry.look_again_at = Some(look_again);
    }
    read
}

impl ComAmazonawsEcsAmazonec2containerservicev20141113State {
    /// Whether the placement that placed `task` binds an Elastic Load Balancing v2 target
    /// group at all — so the task owes a registration there, and is `ACTIVATING` until that
    /// registration is in place.
    ///
    /// The bindings are the PLACEMENT's, read exactly as the registrations themselves are
    /// ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::load_balancer_target_registrations`]):
    /// a task a task set placed owes the registrations that task set's own `loadBalancers`
    /// name. A `loadBalancers` entry naming a CLASSIC load balancer instead
    /// (`LoadBalancer$loadBalancerName`) names no target group, so it is no registration of
    /// this kind and no task waits on one.
    pub fn task_owes_target_registration(&self, task: &TaskRecord) -> bool {
        let Some(service) = task.service_name.as_deref().and_then(|name| {
            self.services
                .get(&(task.cluster_name.clone(), name.to_string()))
        }) else {
            return false;
        };
        self.placement_load_balancers(service, task)
            .iter()
            .any(|binding| binding.target_group_arn.is_some())
    }

    /// The ARNs of every task this store holds whose placement owes a target registration
    /// ([`Self::task_owes_target_registration`]) — read in one pass, for a caller that is
    /// about to walk the task map mutably.
    pub(super) fn tasks_owing_target_registration(&self) -> HashSet<String> {
        self.tasks
            .values()
            .filter(|task| self.task_owes_target_registration(task))
            .map(|task| task.task_arn.clone())
            .collect()
    }

    /// Whether EVERY registration `task` owes is in place.
    ///
    /// `false` while any binding of its placement is missing from what was recorded for the
    /// task, which is also where a task that has only just come up stands: nothing has been
    /// read about its registration yet, so none of it is known to be in place.
    fn target_registrations_made(&self, task: &TaskRecord) -> bool {
        let Some(service) = task.service_name.as_deref().and_then(|name| {
            self.services
                .get(&(task.cluster_name.clone(), name.to_string()))
        }) else {
            return true;
        };
        let read = self.load_balancer_target_health.get(&task.task_arn);
        self.placement_load_balancers(service, task)
            .iter()
            .filter_map(|binding| binding.target_group_arn.as_deref())
            .all(|arn| read.is_some_and(|held| held.registered.contains(arn)))
    }

    /// When this store owes `task` another look at the registrations it is waiting on, which
    /// is one of the instants the clock pump waits for — `None` for a task that is not waiting
    /// on one.
    pub(super) fn next_target_health_look_at(&self, task: &TaskRecord) -> Option<SystemTime> {
        task.target_health_due_at
            .filter(|_| task.last_status == STATUS_ACTIVATING)
    }

    /// Move every `ACTIVATING` task whose registrations are now in place into `RUNNING`.
    ///
    /// The transition the CLOCK owes such a task: the task-level work Amazon ECS was
    /// finishing for it is finished once each group its placement binds holds the target it
    /// registered, and it was finished at that instant whether or not anybody called — so a
    /// reporting operation may materialise it, and it happens at most once because the status
    /// it moves out of is what selects the task.
    ///
    /// Only a task that OWES a registration ([`Self::task_owes_target_registration`]): a task
    /// reported in this stage for any other reason — the agent on the host that runs it saying
    /// so (`SubmitTaskStateChange`) — is one nothing of this store put there, so it is left
    /// exactly where the report left it.
    pub(super) fn settle_activating_tasks(&mut self, now: SystemTime) {
        // Every `ACTIVATING` task that owes a registration, and whether all of them are in
        // place — read before the task map is walked mutably.
        let waiting: Vec<(String, bool, Option<SystemTime>)> = self
            .tasks
            .values()
            .filter(|task| {
                task.last_status == STATUS_ACTIVATING
                    && task.desired_status == STATUS_RUNNING
                    && self.task_owes_target_registration(task)
            })
            .map(|task| {
                (
                    task.task_arn.clone(),
                    self.target_registrations_made(task),
                    self.load_balancer_target_health
                        .get(&task.task_arn)
                        .and_then(|held| held.look_again_at),
                )
            })
            .collect();
        for (arn, made, look_again_at) in waiting {
            let Some(task) = self.tasks.get_mut(&arn) else {
                continue;
            };
            if !made {
                // Still waiting: the look is owed again one span of this store's own from
                // here, so the pump keeps waking for this task until the registration it owes
                // is in place.
                task.target_health_due_at =
                    Some(look_again_at.unwrap_or_else(|| now + LOOK_AGAIN_AFTER));
                continue;
            }
            task.target_health_due_at = None;
            task.last_status = STATUS_RUNNING.to_string();
            // A task that has only just reached `RUNNING` has not yet shown that the
            // service can KEEP it, which is confirmed one span later and is what the
            // rollout that placed it waits for
            // ([`TaskRecord::kept_running_at`]): the confirmation is owed from HERE,
            // because this is where the task reaches that status.
            task.kept_running_due_at = Some(now + TRANSITION_SPAN);
            task.version += 1;
        }
    }
}
