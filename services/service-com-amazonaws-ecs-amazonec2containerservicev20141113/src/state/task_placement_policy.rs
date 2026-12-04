// SPDX-License-Identifier: CC0-1.0

//! WHICH container instance of a cluster a placement is made on, under the placement
//! CONSTRAINTS it is held to and the placement STRATEGY it is ordered by.
//!
//! # The rule this module implements
//!
//! A placement onto a cluster's own capacity chooses among the container instances that may
//! take the task at all — one that accepts a placement
//! ([`ContainerInstanceRecord::accepts_task_placement`]) and that has what the task needs of a
//! host left ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::instance_admits_task`]:
//! the resources it reserves and the host ports it names)
//! — and the request says two things about that choice:
//!
//! * its `placementConstraints` narrow WHICH of them are candidates at all. `memberOf`
//!   ("restrict the selection to a group of valid candidates") carries a cluster query
//!   language expression, and an instance the expression does not hold of is no candidate
//!   ([`super::cluster_query_language`]). A placement left with no candidate places nothing
//!   and reports each instance it was rejected on ([`MEMBER_OF_UNSATISFIED_REASON`]), exactly
//!   as a `distinctInstance` constraint reports the hosts it rejected
//!   ([`super::DISTINCT_INSTANCE_UNSATISFIED_REASON`]).
//! * its `placementStrategy` orders those candidates. `binpack` "places tasks on available
//!   candidates that have the least available amount of the resource that's specified with
//!   the `field` parameter", so two tasks of one placement fill one host before the next is
//!   used; `spread` "spreads placement across available candidates evenly based on the
//!   `field` parameter", so they are put on as many different candidates as there are; and
//!   `random` "randomly places tasks on available candidates", which states no order at all.
//!   The list is walked in order ("the placement strategy objects to use"), so a later entry
//!   only breaks the ties the one before it left.
//!
//! The `field` of a `binpack` entry names a RESOURCE — "for the `binpack` placement strategy,
//! valid values are `cpu` and `memory`" — which is the resource name the agent registers that
//! capacity under ([`RESOURCE_CPU`], [`RESOURCE_MEMORY`]), so the field is read as that
//! resource whatever case the request spelled it in, and that is also the spelling the service
//! REPORTS the strategy back in ([`canonical_placement_strategies`]): the recorded create of a
//! service that binpacks reports the resource's own name rather than the spelling its request
//! carried. An entry whose field names NEITHER resource ranks the candidates by nothing, so
//! the request carrying it is refused ([`placement_strategy_field_violation`]). A `spread`
//! field names the host itself ([`SPREAD_FIELD_INSTANCE_ID`], or `host`, "which has the same
//! effect") or an attribute of the candidates, which is text of the caller's own and is
//! reported as given.
//!
//! Nothing here writes: a policy is a QUESTION about the capacity a cluster holds, so two
//! placements weighed at one instant are weighed against the same hosts.

use super::*;

/// The `PlacementConstraintType` member that narrows the candidates with an expression (the
/// enum's members are `distinctInstance` and `memberOf` — [`PLACEMENT_CONSTRAINT_TYPE_VALUES`]).
pub const PLACEMENT_CONSTRAINT_MEMBER_OF: &str = "memberOf";

/// How many placement CONSTRAINTS one placement may state.
///
/// `RunTask$placementConstraints` and `CreateService$placementConstraints`: "an array of
/// placement constraint objects to use for the task. You can specify up to 10 constraints for
/// each task (including constraints in the task definition and those specified at runtime)",
/// so a REQUEST naming more than that is refused here, and the constraints a placement is held
/// to altogether are bounded by the same maximum where they are prepared
/// ([`MAX_MEMBER_OF_EXPRESSIONS`]).
pub const MAX_PLACEMENT_CONSTRAINTS: usize = 10;

/// How many placement STRATEGY rules one placement may state.
///
/// `CreateService$placementStrategy`: "the placement strategy objects to use for tasks in your
/// service. You can specify a maximum of five strategy rules for each service", and
/// `RunTask$placementStrategy` states the same maximum for one run.
pub const MAX_PLACEMENT_STRATEGIES: usize = 5;

/// The noun each of those two lists is refused by ([`at_most_items_message`], which is the one
/// sentence this API bounds a caller-sized list with).
const PLACEMENT_CONSTRAINT_ENTRIES: &str = "placement constraints";
/// See [`PLACEMENT_CONSTRAINT_ENTRIES`].
const PLACEMENT_STRATEGY_ENTRIES: &str = "placement strategy rules";

/// The refusal a placement earns when the two members that say WHERE it may go state more
/// entries than one placement may, or `None` when both are within the maximums their own docs
/// publish ([`MAX_PLACEMENT_CONSTRAINTS`], [`MAX_PLACEMENT_STRATEGIES`]).
///
/// Weighed before anything either list names is read: the constraints are a predicate to
/// prepare and the strategy is a key per candidate to rank by, so what one request may ask the
/// scheduler to do is bounded by the published maximums rather than by the size of the list it
/// sent. The ONE place this service words that refusal, so `RunTask`, `CreateService` and
/// `UpdateService` cannot drift apart over it.
pub fn placement_policy_bound_violation(
    constraints: Option<&[PlacementConstraint]>,
    strategies: Option<&[PlacementStrategy]>,
) -> Option<String> {
    if constraints.is_some_and(|stated| stated.len() > MAX_PLACEMENT_CONSTRAINTS) {
        return Some(at_most_items_message(
            PLACEMENT_CONSTRAINT_ENTRIES,
            MAX_PLACEMENT_CONSTRAINTS,
        ));
    }
    if strategies.is_some_and(|stated| stated.len() > MAX_PLACEMENT_STRATEGIES) {
        return Some(at_most_items_message(
            PLACEMENT_STRATEGY_ENTRIES,
            MAX_PLACEMENT_STRATEGIES,
        ));
    }
    None
}

/// What `Failure$reason` carries for a task a `memberOf` constraint left unplaced: a FIXED
/// sentence, with nothing of the request in it — the host it names is carried by
/// `Failure$arn`, the way the `distinctInstance` refusal names one
/// ([`DISTINCT_INSTANCE_UNSATISFIED_REASON`]).
pub const MEMBER_OF_UNSATISFIED_REASON: &str = "MemberOf placement constraint unsatisfied.";

/// The `PlacementStrategyType` that packs tasks onto the candidate with the least of a
/// resource left ([`PLACEMENT_STRATEGY_TYPE_VALUES`] holds the three).
pub const PLACEMENT_STRATEGY_BINPACK: &str = "binpack";

/// The `PlacementStrategyType` that spreads tasks evenly over the candidates.
pub const PLACEMENT_STRATEGY_SPREAD: &str = "spread";

/// The `spread` field that names the container instance itself, and the spelling "which has
/// the same effect".
pub const SPREAD_FIELD_INSTANCE_ID: &str = "instanceId";
/// See [`SPREAD_FIELD_INSTANCE_ID`].
pub const SPREAD_FIELD_HOST: &str = "host";

/// The prefix a `spread` field names an ATTRIBUTE of the candidates with, as the member's own
/// doc writes it ("any platform or custom attribute that's applied to a container instance,
/// such as `attribute:ecs.availability-zone`").
const SPREAD_FIELD_ATTRIBUTE_PREFIX: &str = "attribute:";

/// The resource a `binpack` field names, in the spelling the agent registers that capacity
/// under, or `None` for a field that names neither of the two resources the strategy is
/// documented over ("valid values are `cpu` and `memory`").
///
/// Case is not part of the name: the field names a resource rather than carrying text of the
/// caller's own, so `memory` and `MEMORY` are one field.
pub fn binpack_resource(field: Option<&str>) -> Option<&'static str> {
    let field = field?.trim();
    if field.eq_ignore_ascii_case(RESOURCE_CPU) {
        Some(RESOURCE_CPU)
    } else if field.eq_ignore_ascii_case(RESOURCE_MEMORY) {
        Some(RESOURCE_MEMORY)
    } else {
        None
    }
}

/// The placement strategy a service REPORTS, out of the one its request stated.
///
/// A `binpack` entry's `field` names one of the two resources the strategy packs on, so what
/// is reported for it is that resource's own name ([`binpack_resource`]) — the recorded create
/// of a service that binpacks on memory reports the resource name and not the spelling the
/// request carried. Every other entry is reported exactly as it was given: a `spread` field is
/// a host or an attribute name, which is text of the caller's own, and a `random` entry uses
/// no field at all.
pub fn canonical_placement_strategies(strategies: &[PlacementStrategy]) -> Vec<PlacementStrategy> {
    strategies
        .iter()
        .map(|strategy| {
            let canonical = (strategy.r#type.as_deref() == Some(PLACEMENT_STRATEGY_BINPACK))
                .then(|| binpack_resource(strategy.field.as_deref()))
                .flatten();
            match canonical {
                Some(resource) => PlacementStrategy {
                    field: Some(resource.to_string()),
                    ..strategy.clone()
                },
                None => strategy.clone(),
            }
        })
        .collect()
}

/// `InvalidParameterException$message` for a `placementStrategy` whose `binpack` entry names
/// no resource to pack on.
///
/// The two resources are the strategy's own doc — "For the `binpack` placement strategy, valid
/// values are `cpu` and `memory`" — and a `binpack` entry is RANKED by what the candidates
/// have left of the one its field names, so an entry naming neither ranks them by nothing. The
/// one variable part is the field the request carried, quoted as it carried it (empty for an
/// entry that named none at all), which is the value the caller has to change.
pub fn binpack_field_message(field: &str) -> String {
    format!("binpack field '{field}' is invalid.")
}

/// The refusal a `placementStrategy` earns when a `binpack` entry of it names no resource to
/// pack on, or `None` when every entry names a field its own type can be applied against.
///
/// Only `binpack` states which values its field may take; a `spread` field names the host or
/// "any platform or custom attribute that's applied to a container instance", which is open
/// text of the caller's own, and "for the `random` placement strategy, this field is not
/// used". So this is the one field rule there is, and every operation that takes the member —
/// `RunTask`, `CreateService`, `UpdateService` — is held to it before anything is placed or
/// stored. The FIRST offending entry is the one reported, since the sentence quotes one field.
pub fn placement_strategy_field_violation(strategies: &[PlacementStrategy]) -> Option<String> {
    strategies
        .iter()
        .filter(|strategy| strategy.r#type.as_deref() == Some(PLACEMENT_STRATEGY_BINPACK))
        .find(|strategy| binpack_resource(strategy.field.as_deref()).is_none())
        .map(|strategy| binpack_field_message(strategy.field.as_deref().unwrap_or_default()))
}

/// The `memberOf` expressions `constraints` holds a placement to, in the order they were
/// stated.
///
/// A constraint list is a conjunction ("an array of placement constraint objects to use for
/// the task"), so a candidate has to hold of every one of them. An entry carrying no
/// expression narrows nothing: there is no predicate to apply.
pub fn member_of_expressions(constraints: &[PlacementConstraint]) -> Vec<&str> {
    constraints
        .iter()
        .filter(|constraint| constraint.r#type.as_deref() == Some(PLACEMENT_CONSTRAINT_MEMBER_OF))
        .filter_map(|constraint| constraint.expression.as_deref())
        .map(str::trim)
        .filter(|expression| !expression.is_empty())
        .collect()
}

/// The constraints a placement of a REVISION is held to beside the ones the request states:
/// the revision's own `placementConstraints`.
///
/// `RegisterTaskDefinition$placementConstraints` is "an array of placement constraint objects
/// to use for the task ... you can specify a maximum of 10 constraints for each task", and a
/// revision's entries state the same two members a request's do
/// (`TaskDefinitionPlacementConstraint` carries `type` and `expression`) — so a placement of
/// that revision is held to both lists, which is what makes a constraint stated once on the
/// revision apply to every placement of it.
pub fn revision_placement_constraints(
    constraints: &[TaskDefinitionPlacementConstraint],
) -> Vec<PlacementConstraint> {
    constraints
        .iter()
        .map(|constraint| PlacementConstraint {
            r#type: constraint.r#type.clone(),
            expression: constraint.expression.clone(),
        })
        .collect()
}

/// The constraints a placement of `service`'s own tasks is held to: the service's
/// `placementConstraints` and the ones the revision it runs carries.
///
/// A constraint list is a conjunction, and `placementConstraints` is stated on both the service
/// and the revision ([`revision_placement_constraints`]), so a placement of a service's task is
/// held to both lists — which is what makes a constraint stated once on the revision apply to
/// every service that runs it.
///
/// Read ONCE per scheduler pass, because the policy built from it prepares the expressions it
/// states ([`PlacementPolicy::of`]).
pub fn service_placement_constraints(
    service: &ServiceRecord,
    definition: &TaskDefinitionRecord,
) -> Vec<PlacementConstraint> {
    let mut constraints = revision_placement_constraints(&definition.placement_constraints);
    constraints.extend(service.placement_constraints.iter().cloned());
    constraints
}

/// What a placement says about the host it takes: the constraints it is held to, the strategy
/// it is ordered by, and the task group it belongs to.
///
/// Held together because both are answers to one question — which of a cluster's container
/// instances this placement goes on — and because every placement path states them together:
/// a `RunTask` from its own request, a service's scheduler from the service record.
///
/// Built ONCE per placement, which is what keeps the caller's own text out of the walk over a
/// cluster's candidates: the `memberOf` expressions the constraints state are parsed and their
/// pattern tests compiled when the policy is built ([`MemberOfQuery::prepare`]), so weighing a
/// candidate against them only evaluates a prepared tree.
#[derive(Debug, Default)]
pub struct PlacementPolicy<'a> {
    /// `placementConstraints`, which narrow the candidates.
    pub constraints: &'a [PlacementConstraint],
    /// `placementStrategy`, which orders them.
    pub strategies: &'a [PlacementStrategy],
    /// The task GROUP this placement belongs to (`RunTask$group`, and `service:<name>` for a
    /// service's own tasks), which is what a `spread` strategy balances: "service tasks are
    /// spread based on the tasks from that service", so a placement is spread over the hosts
    /// carrying ITS tasks rather than over everything the cluster happens to run. `None`
    /// where the caller states no group, which balances every task on the host instead.
    pub group: Option<&'a str>,
    /// The `memberOf` expressions of [`PlacementPolicy::constraints`], prepared.
    query: MemberOfQuery,
}

impl<'a> PlacementPolicy<'a> {
    /// The policy a request's two members state, with its expressions prepared.
    pub fn of(
        constraints: &'a [PlacementConstraint],
        strategies: &'a [PlacementStrategy],
    ) -> Self {
        Self {
            constraints,
            strategies,
            group: None,
            query: MemberOfQuery::prepare(member_of_expressions(constraints)),
        }
    }

    /// The same policy, for the task group the placement belongs to.
    pub fn for_group(mut self, group: &'a str) -> Self {
        self.group = Some(group);
        self
    }

    /// The prepared `memberOf` expressions this policy narrows the candidates with — read by
    /// the two sides of one question: which hosts a placement MAY use
    /// ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::policy_placement_candidates`])
    /// and why each host it could not use was rejected
    /// ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::placement_failures`]).
    pub fn query(&self) -> &MemberOfQuery {
        &self.query
    }
}

impl ComAmazonawsEcsAmazonec2containerservicev20141113State {
    /// What the container instance `instance` answers a cluster query language expression's
    /// subjects with: its registration's own facts, and the groups of the tasks it still runs.
    fn candidate_instance_facts(
        &self,
        instance: &ContainerInstanceRecord,
    ) -> CandidateInstanceFacts {
        CandidateInstanceFacts {
            attributes: instance
                .attributes
                .iter()
                .map(|attribute| {
                    (
                        attribute.name.clone(),
                        attribute.value.clone().unwrap_or_default(),
                    )
                })
                .collect(),
            agent_connected: instance.agent_connected,
            agent_version: instance.reported_agent_version().map(str::to_string),
            ec2_instance_id: instance.ec2_instance_id.clone(),
            task_groups: self.instance_task_groups(&instance.arn),
        }
    }

    /// The `group` of each task still placed on `instance_arn`, deduplicated — what a
    /// `task:group` expression asks about. A task that has stopped runs there no longer
    /// ([`TaskRecord::is_active`]).
    fn instance_task_groups(&self, instance_arn: &str) -> Vec<String> {
        let mut groups: Vec<String> = self
            .tasks
            .values()
            .filter(|task| {
                task.container_instance_arn.as_deref() == Some(instance_arn) && task.is_active()
            })
            .map(|task| task.group.clone())
            .collect();
        groups.sort();
        groups.dedup();
        groups
    }

    /// Whether `instance` is a candidate under the prepared `query`: every `memberOf`
    /// expression the placement states holds of it.
    ///
    /// `true` for a placement whose query narrows nothing — the facts of the instance are not
    /// even read then — and `false` for an instance one expression does not select, which is
    /// also what a placement stating text this service cannot read leaves
    /// ([`MemberOfQuery`]).
    pub fn instance_satisfies_constraints(
        &self,
        instance: &ContainerInstanceRecord,
        query: &MemberOfQuery,
    ) -> bool {
        if !query.narrows() {
            return true;
        }
        query.selects(&self.candidate_instance_facts(instance))
    }

    /// How many tasks are placed on `instance_arn` that are still wanted running: the load
    /// the scheduler's choice weighs a host by.
    fn instance_task_load(&self, instance_arn: &str) -> i64 {
        let tally = self.container_instance_tally(instance_arn);
        i64::from(tally.running.saturating_add(tally.pending))
    }

    /// That same load counted over ONE task group: how many tasks of `group` still wanted
    /// running `instance_arn` carries, which is what a `spread` balances ("service tasks are
    /// spread based on the tasks from that service") — so a service spread over its hosts is
    /// spread over ITS own tasks and not over the ones another workload left there. Every
    /// task on the host for a placement that names no group.
    fn instance_group_task_load(&self, instance_arn: &str, group: Option<&str>) -> i64 {
        let Some(group) = group else {
            return self.instance_task_load(instance_arn);
        };
        let tally = self.tally_wanted(|task| {
            task.container_instance_arn.as_deref() == Some(instance_arn) && task.group == group
        });
        i64::from(tally.running.saturating_add(tally.pending))
    }
}

/// What ONE pass of the scheduler counted about the candidates it is choosing between: the
/// facts a placement strategy ranks them by, read off the store ONCE for the whole pass.
///
/// Why it exists: a strategy is a LIST, and each entry ranks every candidate — so reading what
/// a candidate carries per entry would walk the task map once per entry per candidate. Counted
/// here instead, so a placement's strategy costs one walk however many entries it states (and
/// the number of entries is itself bounded, [`MAX_PLACEMENT_STRATEGIES`]).
struct CandidateRanking<'a> {
    /// The candidates, in the order the store answered them.
    candidates: Vec<&'a ContainerInstanceRecord>,
    /// How many tasks of the PLACEMENT'S OWN group each of them carries, which is what a
    /// `spread` balances and what a `binpack` breaks its ties by.
    loads: Vec<i64>,
    /// How many tasks of any kind each of them carries: the scheduler's own default order,
    /// which breaks every tie a strategy leaves.
    cluster_loads: Vec<i64>,
    /// What each of them has LEFT of the two resources a `binpack` packs on — the figure
    /// `ContainerInstance$remainingResources` reports, which is what it registered less what
    /// the tasks on it reserve.
    remaining: Vec<TaskReservation>,
}

impl<'a> CandidateRanking<'a> {
    /// Count those facts for `candidates`, for a placement of `group`.
    fn of(
        state: &ComAmazonawsEcsAmazonec2containerservicev20141113State,
        candidates: Vec<&'a ContainerInstanceRecord>,
        group: Option<&str>,
    ) -> Self {
        let loads = candidates
            .iter()
            .map(|instance| state.instance_group_task_load(&instance.arn, group))
            .collect();
        let cluster_loads = candidates
            .iter()
            .map(|instance| state.instance_task_load(&instance.arn))
            .collect();
        let remaining = candidates
            .iter()
            .map(|instance| {
                let reserved = state.reserved_instance_resources(&instance.arn);
                TaskReservation {
                    cpu: remaining_amount(instance, RESOURCE_CPU, reserved.cpu),
                    memory: remaining_amount(instance, RESOURCE_MEMORY, reserved.memory),
                }
            })
            .collect();
        Self {
            candidates,
            loads,
            cluster_loads,
            remaining,
        }
    }

    /// The tasks already placed on the candidates that share candidate `index`'s value of the
    /// `spread` field `field`: the load one BUCKET of that spread carries.
    ///
    /// The field names the host itself ([`SPREAD_FIELD_INSTANCE_ID`], `host`, and anything
    /// that names no attribute), in which case the bucket is that one instance; or an
    /// attribute of the candidates ("such as `attribute:ecs.availability-zone`"), in which
    /// case the bucket is every candidate carrying the same value for it — so spreading over
    /// a zone attribute balances the zones rather than the hosts.
    ///
    /// Read off the loads this pass already counted ([`CandidateRanking`]), so no entry of a
    /// placement's strategy walks the task map again.
    fn spread_bucket_load(&self, index: usize, field: Option<&str>) -> i64 {
        let Some(name) = field
            .map(str::trim)
            .filter(|field| {
                !field.eq_ignore_ascii_case(SPREAD_FIELD_INSTANCE_ID)
                    && !field.eq_ignore_ascii_case(SPREAD_FIELD_HOST)
            })
            .and_then(|field| field.strip_prefix(SPREAD_FIELD_ATTRIBUTE_PREFIX))
        else {
            return self.loads[index];
        };
        let held = instance_attribute_value(self.candidates[index], name);
        self.candidates
            .iter()
            .enumerate()
            .filter(|(_, candidate)| instance_attribute_value(candidate, name) == held)
            .map(|(other, _)| self.loads[other])
            .sum()
    }

    /// How `strategy` ranks candidate `index` among the others: the keys the candidates are
    /// ordered by, SMALLEST first, and none at all for an entry that states no order.
    ///
    /// `binpack` ranks by what the host has LEFT of the resource its field names ("the least
    /// available amount of the resource"), and where two hosts have the same amount left it
    /// takes the one already carrying more tasks: packing means filling a host that is in use
    /// before starting on another. `spread` ranks by the load of the bucket the host is in, so
    /// the emptiest bucket is taken first. `random` "randomly places tasks on available
    /// candidates" and so ranks nothing: the choice is left to the order the candidates are
    /// already in, which keeps one cluster's placements reproducible.
    fn strategy_keys(&self, index: usize, strategy: &PlacementStrategy) -> Vec<i64> {
        match strategy.r#type.as_deref() {
            Some(PLACEMENT_STRATEGY_BINPACK) => match binpack_resource(strategy.field.as_deref()) {
                Some(RESOURCE_CPU) => vec![self.remaining[index].cpu, -self.loads[index]],
                Some(_) => vec![self.remaining[index].memory, -self.loads[index]],
                None => Vec::new(),
            },
            Some(PLACEMENT_STRATEGY_SPREAD) => {
                vec![self.spread_bucket_load(index, strategy.field.as_deref())]
            }
            _ => Vec::new(),
        }
    }

    /// The candidates in the order `strategies` puts them, every tie broken by the service
    /// scheduler's own default — fewest tasks first ("the default for the service scheduler is
    /// spread"), and the instance's own ARN last, so a cluster's placements are deterministic.
    fn ordered(&self, strategies: &[PlacementStrategy]) -> Vec<String> {
        let mut ranked: Vec<(Vec<i64>, i64, String)> = (0..self.candidates.len())
            .map(|index| {
                let keys: Vec<i64> = strategies
                    .iter()
                    .flat_map(|strategy| self.strategy_keys(index, strategy))
                    .collect();
                (
                    keys,
                    self.cluster_loads[index],
                    self.candidates[index].arn.clone(),
                )
            })
            .collect();
        ranked.sort();
        ranked.into_iter().map(|(_, _, arn)| arn).collect()
    }
}

impl ComAmazonawsEcsAmazonec2containerservicev20141113State {
    /// The container instances of `cluster_name` a placement of `launch_type` needing
    /// `needs` may use under `policy`, in the order the scheduler chooses them.
    ///
    /// The ONE reading of a cluster's candidates: the capacity that can take the task at all,
    /// narrowed by the policy's constraints and ordered by its strategy
    /// ([`CandidateRanking`], which counts what each candidate carries ONCE for the whole
    /// pass, so a strategy of several entries costs no second walk of the task map).
    ///
    /// Empty for a launch type that takes no container instance of the cluster at all
    /// ([`needs_registered_capacity`]): a Fargate task runs on capacity AWS owns.
    pub fn policy_placement_candidates(
        &self,
        cluster_name: &str,
        launch_type: Option<&str>,
        needs: &PlacementNeeds,
        policy: &PlacementPolicy<'_>,
    ) -> Vec<String> {
        if !needs_registered_capacity(launch_type) {
            return Vec::new();
        }
        let candidates: Vec<&ContainerInstanceRecord> = self
            .container_instances
            .values()
            .filter(|instance| {
                instance.cluster_name == cluster_name
                    && instance.accepts_task_placement()
                    && self.instance_admits_task(instance, needs)
                    && self.instance_satisfies_constraints(instance, policy.query())
            })
            .collect();
        CandidateRanking::of(self, candidates, policy.group).ordered(policy.strategies)
    }

    /// The container instance a placement of `launch_type` needing `needs` into
    /// `cluster_name` takes under `policy`, and `None` when the cluster offers it none.
    ///
    /// What a placement refused by every host of the cluster reports instead is the same
    /// reading from the other side ([`Self::placement_failures`]).
    pub fn select_task_host_under(
        &self,
        cluster_name: &str,
        launch_type: Option<&str>,
        needs: &PlacementNeeds,
        policy: &PlacementPolicy<'_>,
    ) -> Option<String> {
        self.policy_placement_candidates(cluster_name, launch_type, needs, policy)
            .into_iter()
            .next()
    }
}

/// The value `instance` carries for the attribute `name`, and `None` for an instance that
/// carries none — the reading a `spread` over an attribute buckets the candidates by.
fn instance_attribute_value<'a>(
    instance: &'a ContainerInstanceRecord,
    name: &str,
) -> Option<&'a str> {
    instance
        .attributes
        .iter()
        .find(|attribute| attribute.name == name)
        .and_then(|attribute| attribute.value.as_deref())
}

/// How much of the resource `name` the capacity `instance` registered has LEFT, given the
/// `held` amount the tasks on it reserve: the figure `ContainerInstance$remainingResources`
/// reports and the one a `binpack` placement ranks by.
fn remaining_amount(instance: &ContainerInstanceRecord, name: &str, held: i64) -> i64 {
    registered_resource_amount(instance, name)
        .unwrap_or(0)
        .saturating_sub(held)
        .max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The resource a `binpack` field names, whatever case it was spelled in.
    #[test]
    fn a_binpack_field_names_a_resource_in_any_case() {
        let rows: [(Option<&str>, Option<&str>); 7] = [
            (Some("memory"), Some(RESOURCE_MEMORY)),
            (Some("MEMORY"), Some(RESOURCE_MEMORY)),
            (Some("Memory"), Some(RESOURCE_MEMORY)),
            (Some("cpu"), Some(RESOURCE_CPU)),
            (Some("CPU"), Some(RESOURCE_CPU)),
            (Some("instanceId"), None),
            (None, None),
        ];
        for (field, expected) in rows {
            assert_eq!(
                binpack_resource(field),
                expected,
                "case {field:?}: expected the field to name {expected:?}"
            );
        }
    }

    /// What a service reports for the strategy it was given: the resource name for a
    /// `binpack` entry, and the caller's own text for every other.
    #[test]
    fn a_reported_strategy_names_the_resource_a_binpack_entry_packs_on() {
        let strategy = |r#type: &str, field: Option<&str>| PlacementStrategy {
            r#type: Some(r#type.to_string()),
            field: field.map(str::to_string),
        };
        let given = [
            strategy(PLACEMENT_STRATEGY_BINPACK, Some("memory")),
            strategy(PLACEMENT_STRATEGY_BINPACK, Some("cpu")),
            strategy(PLACEMENT_STRATEGY_SPREAD, Some(SPREAD_FIELD_INSTANCE_ID)),
            strategy(PLACEMENT_STRATEGY_SPREAD, Some("attribute:ecs.availability-zone")),
            strategy("random", None),
        ];
        let reported = canonical_placement_strategies(&given);
        let fields: Vec<Option<&str>> = reported
            .iter()
            .map(|entry| entry.field.as_deref())
            .collect();
        assert_eq!(
            fields,
            vec![
                Some(RESOURCE_MEMORY),
                Some(RESOURCE_CPU),
                Some(SPREAD_FIELD_INSTANCE_ID),
                Some("attribute:ecs.availability-zone"),
                None,
            ],
            "expected the binpack entries to name their resource and the rest to be echoed, \
             got {reported:?}"
        );
    }

    /// Which entries of a strategy list are refused for their field: the `binpack` ones
    /// naming neither resource, whatever the other types' fields carry.
    #[test]
    fn only_a_binpack_entry_naming_no_resource_is_refused() {
        let strategy = |r#type: &str, field: Option<&str>| PlacementStrategy {
            r#type: Some(r#type.to_string()),
            field: field.map(str::to_string),
        };
        let rows: [(&str, Vec<PlacementStrategy>, Option<&str>); 8] = [
            ("no entry at all", Vec::new(), None),
            (
                "binpack on memory",
                vec![strategy(PLACEMENT_STRATEGY_BINPACK, Some("memory"))],
                None,
            ),
            (
                "binpack on the other spelling of a resource",
                vec![strategy(PLACEMENT_STRATEGY_BINPACK, Some("CPU"))],
                None,
            ),
            (
                "binpack on a host attribute",
                vec![strategy(
                    PLACEMENT_STRATEGY_BINPACK,
                    Some("attribute:ecs.availability-zone"),
                )],
                Some("attribute:ecs.availability-zone"),
            ),
            (
                "binpack naming no field",
                vec![strategy(PLACEMENT_STRATEGY_BINPACK, None)],
                Some(""),
            ),
            (
                "spread on a host attribute",
                vec![strategy(
                    PLACEMENT_STRATEGY_SPREAD,
                    Some("attribute:ecs.availability-zone"),
                )],
                None,
            ),
            ("random naming no field", vec![strategy("random", None)], None),
            (
                "a later binpack entry naming no resource",
                vec![
                    strategy(PLACEMENT_STRATEGY_SPREAD, Some(SPREAD_FIELD_INSTANCE_ID)),
                    strategy(PLACEMENT_STRATEGY_BINPACK, Some("slots")),
                ],
                Some("slots"),
            ),
        ];
        for (case, strategies, refused) in rows {
            let violation = placement_strategy_field_violation(&strategies);
            assert_eq!(
                violation,
                refused.map(binpack_field_message),
                "case {case:?}: unexpected verdict for {strategies:?}, got {violation:?}"
            );
        }
    }

    /// The expressions a constraint list holds a placement to: the `memberOf` entries that
    /// carry one.
    #[test]
    fn only_member_of_entries_carrying_an_expression_narrow_the_candidates() {
        let constraints = vec![
            PlacementConstraint {
                r#type: Some(PLACEMENT_CONSTRAINT_MEMBER_OF.to_string()),
                expression: Some("attribute:slot == alpha".to_string()),
            },
            PlacementConstraint {
                r#type: Some(PLACEMENT_CONSTRAINT_MEMBER_OF.to_string()),
                expression: Some("   ".to_string()),
            },
            PlacementConstraint {
                r#type: Some(PLACEMENT_CONSTRAINT_MEMBER_OF.to_string()),
                expression: None,
            },
            PlacementConstraint {
                r#type: Some(PLACEMENT_CONSTRAINT_DISTINCT_INSTANCE.to_string()),
                expression: None,
            },
        ];
        assert_eq!(
            member_of_expressions(&constraints),
            vec!["attribute:slot == alpha"],
            "expected only the entry carrying an expression to narrow the candidates"
        );
    }
}
