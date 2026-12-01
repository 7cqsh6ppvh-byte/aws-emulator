// SPDX-License-Identifier: CC0-1.0

//! What the LOAD BALANCER has decided about the targets a load-balanced service's tasks
//! occupy, and the stage a task of such a service is reported in until it has decided.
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
//! So a task whose placement binds a target group is `ACTIVATING` until the load balancer has
//! DETERMINED the health of the registration it owes there, and `RUNNING` only then — which
//! is what makes `Service$runningCount`, "the number of tasks in the cluster that are in the
//! RUNNING state", a count of the tasks the load balancer has finished checking. A client
//! that waits for its service to run the count it asked for and then reads the target group
//! therefore finds a verdict about every target rather than a registration still being
//! checked.
//!
//! The verdict itself is the load balancer's and is never decided here: `initial` is the
//! state the model words as the load balancer "still sending the target the minimum number of
//! health checks required to determine its health status" (`TargetHealth$Reason`), so a
//! registration reported in it is one whose checks have not spoken, and every other state is
//! a verdict — the `healthy` its passing checks found, the `unhealthy` its failing ones
//! decided, or the state of a registration that is leaving the group. The question is asked
//! of the Elastic Load Balancing v2 store through its own reading of a registration's health
//! (`ELBv2 state::TargetGroupRecord::health_determined`), so what holds a task back is
//! exactly what `DescribeTargetHealth` reports for it.
//!
//! LOCK ORDER: [`settle_load_balancer_target_health`] takes this store's lock to read the
//! registrations its services need, releases it, reads the Elastic Load Balancing v2 store
//! under that store's own lock, releases that, and only then records what it read here — the
//! one-directional, guard-free discipline every cross-store access of this service follows
//! (see [`super::load_balancer_targets`]).
//!
//! The move out of `ACTIVATING` is owed whether or not anybody calls, so the instant to look
//! again at an undetermined registration is recorded WITH it ([`TaskTargetHealth`]) and is one
//! of the instants the clock pump waits for: the next check of that registration is the load
//! balancer's own schedule, and nothing is ever slept for here.

use ::std::collections::{BTreeMap, BTreeSet};
use ::std::time::{Duration, SystemTime};

use super::*;

/// How long this store waits before looking again at an undetermined registration whose next
/// check is already due, or which has not been made yet.
///
/// The look costs a read of the other service's store, so a check that is due but has not been
/// performed yet is looked at again on a span rather than over and over: the load balancer's
/// own clock is what performs it ([`settle_load_balancer_target_health`] reads the finding),
/// and this is only how often this store asks.
pub const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(250);

/// What the load balancer has said about the registrations ONE task owes.
#[derive(Debug, Default, Clone)]
pub struct TaskTargetHealth {
    /// The ARN of each target group whose registration of this task the load balancer has
    /// DETERMINED the health of — the question a task's move out of `ACTIVATING` turns on
    /// ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::settle_activating_tasks`]).
    pub determined: BTreeSet<String>,
    /// When to look again, for a task that still owes an undetermined registration: the
    /// earliest instant one of them is next CHECKED at, which is the load balancer's own
    /// schedule, and [`LOOK_AGAIN_AFTER`] from now where that instant has already passed.
    /// `None` for a task nothing is left to determine about.
    pub look_again_at: Option<SystemTime>,
}

/// Record what the load balancer has DETERMINED about the registrations Amazon ECS owns — the
/// one call a door, or the clock pump, makes for it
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

/// What the load balancer says about each of `wanted`, gathered per task.
///
/// A registration the group HOLDS is answered by that group's own reading of its health
/// (`ELBv2 state::TargetGroupRecord::health_determined`). One the group does NOT hold is
/// determined exactly when Amazon ECS has already made it
/// ([`TargetRegistration::already_placed`]): from then on the membership of the group is
/// whatever the Elastic Load Balancing callers left there, so a registration one of them took
/// out is nothing the task still waits for — while one this scheduler has not made yet is
/// work it still owes. A binding naming a target group that store does not hold is determined
/// too: there is no group left to check anything.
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
        let key = held.map(|group| {
            (
                registration.target_id.clone(),
                registration.port.or(group.port),
            )
        });
        let settled = match (held, key.as_ref()) {
            (Some(group), Some(key)) => group
                .health_determined(key, now)
                .unwrap_or(registration.already_placed),
            // A binding naming a group this store does not hold.
            _ => true,
        };
        let entry = read.entry(registration.task_arn.clone()).or_default();
        if settled {
            entry
                .determined
                .insert(registration.target_group_arn.clone());
            continue;
        }
        // The next CHECK of this registration is when the load balancer may determine it, so
        // that is when this store looks again — never sooner than one span of its own, so a
        // check that is due but has not been performed yet is not asked about over and over.
        let next = held
            .and_then(|group| key.as_ref().and_then(|key| group.targets.get(key)))
            .map_or(look_again, |target| target.checks_due_at.max(look_again));
        entry.look_again_at = Some(entry.look_again_at.map_or(next, |held| held.min(next)));
    }
    read
}

impl ComAmazonawsEcsAmazonec2containerservicev20141113State {
    /// Whether the placement that placed `task` binds an Elastic Load Balancing v2 target
    /// group at all — so the task owes a registration there, and is `ACTIVATING` until the
    /// load balancer has determined its health.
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

    /// Whether the load balancer has determined the health of EVERY registration `task` owes.
    ///
    /// `false` while any binding of its placement is missing from what was recorded for the
    /// task, which is also where a task that has only just come up stands: nothing has been
    /// read about its registration yet, so nothing of it is determined.
    fn target_registrations_determined(&self, task: &TaskRecord) -> bool {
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
            .all(|arn| read.is_some_and(|held| held.determined.contains(arn)))
    }

    /// When this store owes `task` another look at the registrations it is waiting on, which
    /// is one of the instants the clock pump waits for — `None` for a task that is not waiting
    /// on one.
    pub(super) fn next_target_health_look_at(&self, task: &TaskRecord) -> Option<SystemTime> {
        task.target_health_due_at
            .filter(|_| task.last_status == STATUS_ACTIVATING)
    }

    /// Move every `ACTIVATING` task whose registrations the load balancer has now determined
    /// into `RUNNING`.
    ///
    /// The transition the CLOCK owes such a task: the task-level work Amazon ECS was
    /// finishing for it is finished once the load balancer has checked the target it
    /// registered, and it was finished at that instant whether or not anybody called — so a
    /// reporting operation may materialise it, and it happens at most once because the status
    /// it moves out of is what selects the task.
    ///
    /// Only a task that OWES a registration ([`Self::task_owes_target_registration`]): a task
    /// reported in this stage for any other reason — the agent on the host that runs it saying
    /// so (`SubmitTaskStateChange`) — is one nothing of this store put there, so it is left
    /// exactly where the report left it.
    pub(super) fn settle_activating_tasks(&mut self, now: SystemTime) {
        // Every `ACTIVATING` task that owes a registration, and whether the load balancer has
        // determined all of them — read before the task map is walked mutably.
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
                    self.target_registrations_determined(task),
                    self.load_balancer_target_health
                        .get(&task.task_arn)
                        .and_then(|held| held.look_again_at),
                )
            })
            .collect();
        for (arn, determined, look_again_at) in waiting {
            let Some(task) = self.tasks.get_mut(&arn) else {
                continue;
            };
            if !determined {
                // Still waiting: the look is owed again at the instant the load balancer's own
                // schedule next decides anything, and never sooner than one span of this
                // store's own, so the pump keeps waking for this task.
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
