// SPDX-License-Identifier: CC0-1.0

//! The ROLLOUT of a Deployment: the ReplicaSet it runs each revision of its pod
//! template through, and the steps that replace one revision with the next.
//!
//! A Deployment does not run pods of its own. "A Deployment manages a ReplicaSet,
//! which in turn manages the Pods": the controller materialises ONE ReplicaSet per
//! revision of the Deployment's pod template, and that ReplicaSet is what runs the
//! replicas ([`super::kubernetes_workloads`]). So a client that applies a Deployment
//! and then lists `replicasets` finds the Deployment's current ReplicaSet, and after
//! a template change finds the previous one beside it — which is what
//! `kubectl rollout`, a rollback and anything reconciling on ReplicaSets read.
//!
//! # The steps a rolling update takes
//!
//! The default strategy is a ROLLING UPDATE, which is bounded at both ends: at most
//! `maxSurge` replicas may exist beyond the count the Deployment asks for, and at
//! most `maxUnavailable` of that count may be missing. So the new revision's
//! ReplicaSet is scaled UP only as far as the surge allows, and the old one is
//! scaled DOWN only as far as the replicas already standing allow — which is what
//! keeps a Service in front of the Deployment from losing all of its endpoints while
//! the revisions change places. One step is taken per pass, and a pass is the
//! controller work the cluster owes continuously
//! ([`ClusterObjects::reconcile_workloads`]), so a rollout advances as the clock
//! makes each new replica's own move due rather than all at once.
//!
//! The `Recreate` strategy is the other one Kubernetes defines: "all existing Pods
//! are killed before new ones are created", so the old ReplicaSets are scaled to
//! none first and the new one takes the whole count once they are gone.
//!
//! # What is kept
//!
//! A ReplicaSet the Deployment has scaled to none is KEPT as the revision it is, up
//! to the Deployment's `revisionHistoryLimit` — "the number of old ReplicaSets to
//! retain to allow rollback", which defaults to 10 — and the ones beyond it are
//! given up, so a client can read which revision a Deployment came from without the
//! store growing without end.

use ::std::collections::BTreeSet;
use ::std::time::SystemTime;

use super::kubernetes_metadata::ObjectMetadata;
use super::kubernetes_objects::{new_object_uid, ClusterObjects};
use super::kubernetes_workloads::{
    pod_template_hash, WorkloadObject, WorkloadResource, MAX_REPLICAS_PER_WORKLOAD,
    POD_TEMPLATE_HASH_LABEL,
};

/// The `spec.strategy.type` value that KILLS a Deployment's existing pods before the
/// pods of the next revision are created. The other value Kubernetes defines is the
/// rolling update, which is "the default value".
const STRATEGY_RECREATE: &str = "Recreate";

/// The `maxSurge` and `maxUnavailable` a rolling update that names neither is bounded
/// by: "the default value is 25%" for both.
const DEFAULT_ROLLOUT_BOUND: &str = "25%";

/// How many of a Deployment's old ReplicaSets are kept when it names no limit of its
/// own: "defaults to 10" (`DeploymentSpec.revisionHistoryLimit`).
const DEFAULT_REVISION_HISTORY_LIMIT: usize = 10;

/// The most old ReplicaSets of one Deployment this store keeps, whatever
/// `revisionHistoryLimit` a spec names.
///
/// CHOSEN, not published: every kept ReplicaSet is an object of the namespace, which
/// is bounded in its own right
/// ([`super::kubernetes_workloads::MAX_WORKLOADS_PER_NAMESPACE`]), so a spec asking
/// to keep more revisions than that is held to this — the Kubernetes default, which
/// is what a spec naming no limit keeps anyway.
const MAX_REVISION_HISTORY_LIMIT: usize = DEFAULT_REVISION_HISTORY_LIMIT;

/// The name the ReplicaSet of one revision of a Deployment carries: the Deployment's
/// own name and the hash of the pod template that revision is
/// ([`pod_template_hash`]) — the way Kubernetes names one, so the pods it runs are
/// named `<deployment>-<revision>-<suffix>`.
#[must_use]
pub(super) fn replica_set_name(deployment: &str, template_hash: &str) -> String {
    format!("{deployment}-{template_hash}")
}

/// What one of a Deployment's ReplicaSets stands at, as the rollout reads it.
#[derive(Debug)]
struct Revision {
    name: String,
    created_at: SystemTime,
    /// The replicas its spec asks for, which is what the rollout scales.
    replicas: usize,
    /// How many of the pods it runs the node has TAKEN, which is what the rollout
    /// counts a replica standing in for one of the previous revision by
    /// ([`super::kubernetes_objects::PodObject::has_been_taken`]).
    taken: usize,
}

impl ClusterObjects {
    /// Take every Deployment of this cluster one step along its rollout: materialise
    /// the ReplicaSet of its current pod template, scale that one up and the ones it
    /// replaces down as far as the strategy allows, and give up the revisions beyond
    /// what it keeps.
    ///
    /// This is controller work the cluster owes continuously rather than a write a
    /// request makes: what it converges to is decided by the Deployments the store
    /// already holds and by the moves the clock has already made due for their pods,
    /// so it was owed at this instant whether or not anybody called, and two callers
    /// read the same cluster.
    pub(super) fn reconcile_deployments(&mut self, now: SystemTime) {
        let deployments: Vec<(String, String)> = self
            .namespaces
            .iter()
            .flat_map(|(namespace, held)| {
                held.workloads
                    .keys()
                    .filter(|(resource, _)| resource.owns_replica_sets())
                    .map(move |(_, name)| (namespace.clone(), name.clone()))
            })
            .collect();
        for (namespace, name) in deployments {
            self.reconcile_deployment(&namespace, &name, now);
        }
    }

    /// One Deployment's step, as [`Self::reconcile_deployments`] takes it.
    fn reconcile_deployment(&mut self, namespace: &str, deployment: &str, now: SystemTime) {
        let Some(held) = self.namespaces.get(namespace) else {
            return;
        };
        let Some(held_deployment) = held
            .workloads
            .get(&(WorkloadResource::Deployments, deployment.to_string()))
        else {
            return;
        };
        let spec = held_deployment.spec.clone();
        let template = held_deployment.template().clone();
        let labels = held_deployment.metadata.clone();
        let managed_by = held_deployment.managed_by.clone();
        // The count it asks for, held to the most one workload of this store runs —
        // the same ceiling the create of a workload is refused past.
        let desired = held_deployment
            .desired_replicas(WorkloadResource::Deployments, 0)
            .min(replica_ceiling());
        let current = replica_set_name(deployment, &pod_template_hash(&template));
        self.materialize_revision(
            namespace,
            deployment,
            &current,
            &spec,
            &template,
            &labels,
            managed_by.as_deref(),
            now,
        );
        let revisions = self.revisions_of(namespace, deployment);
        for (name, replicas) in rollout_targets(&spec, desired, &current, &revisions) {
            self.scale_revision(namespace, &name, replicas);
        }
        self.prune_revision_history(namespace, deployment, &current, revision_history_limit(&spec));
    }

    /// Materialise the ReplicaSet of the Deployment's CURRENT pod template, for a
    /// revision the namespace does not hold one of yet.
    ///
    /// A Deployment whose first revision this is runs the whole count at once —
    /// there is no previous revision to take replicas from, so there is nothing to
    /// step through; a revision that REPLACES one starts at no replicas and is scaled
    /// up by the rollout.
    #[allow(clippy::too_many_arguments)]
    fn materialize_revision(
        &mut self,
        namespace: &str,
        deployment: &str,
        name: &str,
        spec: &::serde_json::Value,
        template: &::serde_json::Value,
        labels: &ObjectMetadata,
        managed_by: Option<&str>,
        now: SystemTime,
    ) {
        let key = (WorkloadResource::ReplicaSets, name.to_string());
        let replaces = !self.owned_replica_set_names(namespace, deployment).is_empty();
        if self
            .namespaces
            .get(namespace)
            .is_some_and(|held| held.workloads.contains_key(&key))
        {
            return;
        }
        let replicas = if replaces {
            0
        } else {
            spec.get("replicas")
                .and_then(::serde_json::Value::as_u64)
                .unwrap_or_default()
                .min(MAX_REPLICAS_PER_WORKLOAD)
        };
        let template_hash = pod_template_hash(template);
        // The ReplicaSet's own spec: the replicas it is to run, the selector the
        // Deployment states narrowed to this revision, and the template it is of —
        // which is what a client reads back off the object.
        let mut selector = spec
            .get("selector")
            .and_then(::serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut match_labels = selector
            .get("matchLabels")
            .and_then(::serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        match_labels.insert(
            POD_TEMPLATE_HASH_LABEL.to_string(),
            ::serde_json::json!(template_hash),
        );
        selector.insert(
            "matchLabels".to_string(),
            ::serde_json::Value::Object(match_labels),
        );
        let replica_set_spec = ::serde_json::json!({
            "replicas": replicas,
            "selector": ::serde_json::Value::Object(selector),
            "template": template,
        });
        // Its labels are the Deployment's, plus the revision it is of: that is what
        // tells one revision's ReplicaSet from the next one's.
        let mut metadata = labels.clone();
        metadata
            .labels
            .insert(POD_TEMPLATE_HASH_LABEL.to_string(), template_hash);
        let resource_version = self.versions.next();
        let Some(held) = self.namespaces.get_mut(namespace) else {
            return;
        };
        held.workloads.insert(
            key,
            WorkloadObject {
                uid: new_object_uid(),
                created_at: now,
                resource_version,
                generation: super::kubernetes_workloads::FIRST_GENERATION,
                metadata,
                spec: replica_set_spec,
                pods: BTreeSet::new(),
                managed_by: managed_by.map(str::to_string),
                owned_by: Some(deployment.to_string()),
            },
        );
    }

    /// What the ReplicaSets of one Deployment stand at, oldest revision first — the
    /// order a rolling update gives replicas up in.
    fn revisions_of(&self, namespace: &str, deployment: &str) -> Vec<Revision> {
        let Some(held) = self.namespaces.get(namespace) else {
            return Vec::new();
        };
        let mut revisions: Vec<Revision> = self
            .owned_replica_set_names(namespace, deployment)
            .into_iter()
            .filter_map(|name| {
                let workload = held
                    .workloads
                    .get(&(WorkloadResource::ReplicaSets, name.clone()))?;
                Some(Revision {
                    created_at: workload.created_at,
                    replicas: workload.desired_replicas(WorkloadResource::ReplicaSets, 0),
                    taken: workload
                        .pods
                        .iter()
                        .filter_map(|pod| held.pods.get(pod))
                        .filter(|pod| pod.has_been_taken())
                        .count(),
                    name,
                })
            })
            .collect();
        revisions.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.name.cmp(&right.name))
        });
        revisions
    }

    /// Scale one ReplicaSet to `replicas`, which is the one write a rollout step
    /// makes: the object has been written, so it stands at a new revision — and a
    /// step that changes nothing writes nothing, which is what makes converging again
    /// change nothing a client reads.
    fn scale_revision(&mut self, namespace: &str, name: &str, replicas: usize) {
        let key = (WorkloadResource::ReplicaSets, name.to_string());
        let stands_at = self
            .namespaces
            .get(namespace)
            .and_then(|held| held.workloads.get(&key))
            .map(|workload| workload.desired_replicas(WorkloadResource::ReplicaSets, 0));
        if stands_at == Some(replicas) || stands_at.is_none() {
            return;
        }
        let resource_version = self.versions.next();
        if let Some(workload) = self
            .namespaces
            .get_mut(namespace)
            .and_then(|held| held.workloads.get_mut(&key))
        {
            workload.spec["replicas"] = ::serde_json::json!(replicas);
            workload.resource_version = resource_version;
            // The count is part of the ReplicaSet's spec, so a step of the rollout
            // is a new generation of that object's desired state.
            workload.generation = workload.generation.saturating_add(1);
        }
    }

    /// Give up the revisions of one Deployment beyond the `kept` most recent ones
    /// that run nothing: a ReplicaSet scaled to none and holding no pod is a revision
    /// kept for a rollback, and the ones past the limit are not kept at all.
    ///
    /// The CURRENT revision is never given up, whatever it runs.
    fn prune_revision_history(
        &mut self,
        namespace: &str,
        deployment: &str,
        current: &str,
        kept: usize,
    ) {
        let mut spent: Vec<(SystemTime, String)> = {
            let Some(held) = self.namespaces.get(namespace) else {
                return;
            };
            self.owned_replica_set_names(namespace, deployment)
                .into_iter()
                .filter(|name| name != current)
                .filter_map(|name| {
                    let workload = held
                        .workloads
                        .get(&(WorkloadResource::ReplicaSets, name.clone()))?;
                    let runs_nothing = workload.pods.is_empty()
                        && workload.desired_replicas(WorkloadResource::ReplicaSets, 0) == 0;
                    runs_nothing.then_some((workload.created_at, name))
                })
                .collect()
        };
        if spent.len() <= kept {
            return;
        }
        spent.sort();
        let given_up = spent.len() - kept;
        for (_, name) in spent.into_iter().take(given_up) {
            self.delete_replica_set_of_deployment(namespace, &name);
        }
    }

    /// Remove one of a Deployment's own ReplicaSets, which runs nothing by the time
    /// the history gives it up.
    fn delete_replica_set_of_deployment(&mut self, namespace: &str, name: &str) {
        if let Some(held) = self.namespaces.get_mut(namespace) {
            held.workloads
                .remove(&(WorkloadResource::ReplicaSets, name.to_string()));
        }
    }
}

/// The most replicas one workload of this store runs, as a count.
fn replica_ceiling() -> usize {
    usize::try_from(MAX_REPLICAS_PER_WORKLOAD).unwrap_or(usize::MAX)
}

/// How many replicas each of a Deployment's ReplicaSets is to run after ONE step of
/// its rollout.
///
/// `current` is the ReplicaSet of the Deployment's own pod template and `revisions`
/// what its ReplicaSets stand at, oldest first. The step is the one the Kubernetes
/// deployment controller takes: the current revision is scaled up as far as the
/// surge allows, and the ones it replaces are scaled down as far as the replicas the
/// node has already taken allow — oldest revision first. A Deployment with nothing to
/// replace is simply scaled to the count it asks for, which is what makes a create
/// and a scale immediate.
fn rollout_targets(
    spec: &::serde_json::Value,
    desired: usize,
    current: &str,
    revisions: &[Revision],
) -> Vec<(String, usize)> {
    let standing = revisions
        .iter()
        .find(|revision| revision.name == current)
        .map_or(0, |revision| revision.replicas);
    let replaced: Vec<&Revision> = revisions
        .iter()
        .filter(|revision| revision.name != current)
        .collect();
    let replaced_total: usize = replaced.iter().map(|revision| revision.replicas).sum();
    let mut targets: Vec<(String, usize)> = Vec::new();
    if recreates(spec) {
        // "All existing Pods are killed before new ones are created": the replaced
        // revisions give every replica up first, and the current one takes the whole
        // count once they have.
        for revision in &replaced {
            targets.push((revision.name.clone(), 0));
        }
        let target = if replaced_total == 0 { desired } else { standing };
        targets.push((current.to_string(), target));
        return targets;
    }
    if replaced_total == 0 {
        targets.push((current.to_string(), desired));
        return targets;
    }
    let (surge, unavailable) = rollout_bounds(spec, desired);
    // Scaling UP: the replicas standing across every revision may go as far as the
    // count asked for plus the surge, and the current revision no further than the
    // count itself.
    let allowed = desired.saturating_add(surge);
    let step_up = allowed
        .saturating_sub(replaced_total.saturating_add(standing))
        .min(desired.saturating_sub(standing));
    targets.push((current.to_string(), standing + step_up));
    // Scaling DOWN: what the Deployment must keep standing is the count asked for
    // less the replicas it may be without, and what the node has already taken over
    // and above that is what the replaced revisions may give up.
    let taken: usize = revisions.iter().map(|revision| revision.taken).sum();
    let mut budget = taken.saturating_sub(desired.saturating_sub(unavailable));
    for revision in replaced {
        let given_up = budget.min(revision.replicas);
        budget -= given_up;
        targets.push((revision.name.clone(), revision.replicas - given_up));
    }
    targets
}

/// Whether the Deployment's strategy KILLS the old revision's pods before the new
/// one's are created, which is what `Recreate` states. Any other value — and a spec
/// naming none — is the rolling update Kubernetes defaults to.
fn recreates(spec: &::serde_json::Value) -> bool {
    spec.get("strategy")
        .and_then(|strategy| strategy.get("type"))
        .and_then(::serde_json::Value::as_str)
        .is_some_and(|stated| stated == STRATEGY_RECREATE)
}

/// The `(maxSurge, maxUnavailable)` the Deployment's rolling update is bounded by, as
/// counts of replicas.
///
/// Each is "an absolute number or a percentage of desired pods", and the two round
/// the other way: the surge is rounded UP and the count that may be unavailable DOWN,
/// so neither bound is exceeded. A spec naming neither gets the Kubernetes default of
/// 25% for both.
fn rollout_bounds(spec: &::serde_json::Value, desired: usize) -> (usize, usize) {
    let stated = |member: &str| -> Option<&::serde_json::Value> {
        spec.get("strategy")
            .filter(|_| !recreates(spec))
            .and_then(|strategy| strategy.get(STRATEGY_ROLLING_UPDATE_MEMBER))
            .and_then(|rolling| rolling.get(member))
    };
    (
        rollout_bound(stated("maxSurge"), desired, true),
        rollout_bound(stated("maxUnavailable"), desired, false),
    )
}

/// The member of `spec.strategy` the rolling update's own bounds are stated in.
const STRATEGY_ROLLING_UPDATE_MEMBER: &str = "rollingUpdate";

/// One rolling-update bound as a count of replicas: the absolute number it states, or
/// the share of `desired` a percentage states — rounded up for the surge and down for
/// the count that may be unavailable.
fn rollout_bound(stated: Option<&::serde_json::Value>, desired: usize, up: bool) -> usize {
    let share = |percent: u64| -> usize {
        let scaled = desired.saturating_mul(usize::try_from(percent).unwrap_or(0));
        if up {
            scaled.div_ceil(100)
        } else {
            scaled / 100
        }
    };
    let percentage = |text: &str| -> Option<usize> {
        let percent = text.strip_suffix('%')?.parse::<u64>().ok()?;
        Some(share(percent))
    };
    let bound = match stated {
        None | Some(::serde_json::Value::Null) => None,
        Some(::serde_json::Value::Number(number)) => number
            .as_u64()
            .map(|absolute| usize::try_from(absolute).unwrap_or(usize::MAX)),
        Some(::serde_json::Value::String(text)) => match text.strip_suffix('%') {
            Some(_) => percentage(text),
            // An absolute number may equally travel as a string, which is what the
            // member's int-or-string reading means.
            None => text
                .parse::<u64>()
                .ok()
                .map(|absolute| usize::try_from(absolute).unwrap_or(usize::MAX)),
        },
        Some(_) => None,
    };
    bound
        .or_else(|| percentage(DEFAULT_ROLLOUT_BOUND))
        .unwrap_or_default()
        .min(replica_ceiling())
}

/// How many of a Deployment's spent revisions it keeps: the `revisionHistoryLimit` it
/// states, else the Kubernetes default, held to the most this store keeps.
fn revision_history_limit(spec: &::serde_json::Value) -> usize {
    spec.get("revisionHistoryLimit")
        .and_then(::serde_json::Value::as_u64)
        .and_then(|limit| usize::try_from(limit).ok())
        .unwrap_or(DEFAULT_REVISION_HISTORY_LIMIT)
        .min(MAX_REVISION_HISTORY_LIMIT)
}
