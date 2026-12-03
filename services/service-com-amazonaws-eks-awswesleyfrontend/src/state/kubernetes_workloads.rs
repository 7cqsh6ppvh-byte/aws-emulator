// SPDX-License-Identifier: CC0-1.0

//! The `apps/v1` WORKLOADS one cluster's API server holds: its Deployments and
//! its DaemonSets.
//!
//! A client that builds a kubeconfig out of `Cluster$endpoint` and
//! `Certificate$data` deploys its work by creating an object in this group — a
//! `Deployment` for a workload that runs a number of replicas anywhere in the
//! cluster, a `DaemonSet` for one that runs a pod on every node — so the group is
//! SERVED, with its discovery documents and its collections, rather than answered
//! as a path the server does not have.
//!
//! A workload here is BACKED by the pods it runs, and they are the pods of the
//! namespace ([`super::kubernetes_objects::NamespaceObject::pods`]): creating a
//! Deployment creates its replicas, a DaemonSet gets a pod on each node the
//! cluster holds as nodes come and go, and what the workload REPORTS in its
//! `status` is counted off those pods rather than echoed back from the request. A
//! client that creates a Deployment and then lists the namespace's pods therefore
//! finds them, and each one is scheduled, pulled and started exactly as a pod a
//! client created itself is ([`super::kubernetes_objects`],
//! [`super::kubernetes_image_pull`]).
//!
//! # The workloads Amazon EKS itself installs
//!
//! An EKS-managed add-on is an in-cluster workload: "Amazon EKS add-ons are
//! curated … Kubernetes operational software", and `DescribeAddon` reporting one
//! `ACTIVE` is the claim that its workload runs in the cluster. So the workloads
//! an installed add-on owns are DERIVED from the add-on records the control plane
//! holds ([`managed_workloads`]) — one source for both answers, so an add-on the
//! control plane reports as installed is an add-on whose Deployment or DaemonSet a
//! client finds in the cluster, at the version the add-on was pinned to, and an
//! add-on that was removed takes its workload with it.
//!
//! Amazon EKS also installs add-ons of its own as it CREATES a cluster — the
//! default networking add-ons, which it manages no record for — so those run in
//! the cluster from the instant it is active, whatever its control plane holds
//! ([`bootstrapped_workloads`]): an add-on install of one of them takes over a
//! workload that is already running.

use ::std::collections::{BTreeMap, BTreeSet};
use ::std::time::SystemTime;

use super::kubernetes_lists::{listed, ListRequest};
use super::kubernetes_metadata::ObjectMetadata;
use super::kubernetes_fargate::ClusterCapacity;
use super::kubernetes_objects::{
    generated_name_suffix, manifest_name, new_object_uid, ApiRefusal, ClusterObjects,
    DEFAULT_SERVICE_ACCOUNT,
};
use super::kubernetes_pod_spec::admitted_pod_spec;
use super::kubernetes_resource_versions::admits_write;
use super::ComAmazonawsEksAwswesleyfrontendState as ServiceStore;

/// The API group the workload objects live in.
pub const APPS_API_GROUP: &str = "apps";

/// The version of that group this API server serves, which is the one every
/// workload object a client sends carries in its `apiVersion`.
pub const APPS_GROUP_VERSION: &str = "v1";

/// `<group>/<version>`, the `apiVersion` every object of the group carries.
pub const APPS_API_VERSION: &str = "apps/v1";

/// The `apiVersion` a discovery document itself carries, which is the core one
/// whatever group it describes.
const DISCOVERY_API_VERSION: &str = "v1";

/// The generation the first write of an object's spec is stamped with: Kubernetes
/// counts an object's generations from one.
pub(super) const FIRST_GENERATION: u64 = 1;

/// How many workload objects of ONE resource one namespace holds.
///
/// CHOSEN, not published: Kubernetes puts no limit on workloads and a caller can
/// create them without end, so the store needs a bound of its own. It is far above
/// the handful a cluster of this emulator is driven with.
pub const MAX_WORKLOADS_PER_NAMESPACE: usize = 64;

/// How many replicas ONE Deployment of this server runs.
///
/// CHOSEN, not published: Kubernetes bounds `Deployment$spec.replicas` only by the
/// capacity of the cluster, and every replica of a workload here is a POD in this
/// store — so a create asking for a million replicas would otherwise ask this
/// service to hold a million objects. A request past it is refused rather than
/// served with fewer replicas than it asked for, since a client that asked for a
/// count and was given another would read a workload that is not the one it
/// created. It is far above the handful a cluster of this emulator is driven with,
/// and well under [`super::kubernetes_objects::MAX_PODS_PER_NAMESPACE`].
pub const MAX_REPLICAS_PER_WORKLOAD: u64 = 32;

/// The same bound as a COUNT OF OBJECTS, for the convergence that creates one pod
/// per replica ([`ClusterObjects::run_workload_replicas`]).
///
/// Stated as the published bound itself rather than beside it, so the loop that
/// allocates per replica has a ceiling of its own whatever a stored spec says and
/// the two cannot drift.
const MAX_REPLICAS_PER_WORKLOAD_COUNT: usize = MAX_REPLICAS_PER_WORKLOAD as usize;

/// The number of replicas a Deployment that names none runs: "Replicas is the
/// number of desired pods … Defaults to 1".
pub(super) const DEFAULT_REPLICAS: u64 = 1;

/// The label Kubernetes puts on the pods of one revision of a Deployment, which is
/// what tells the pods of one template apart from the pods of the next.
pub(super) const POD_TEMPLATE_HASH_LABEL: &str = "pod-template-hash";

/// How many characters of the template's derived hash that label carries, which is
/// the length Kubernetes writes it in.
const POD_TEMPLATE_HASH_LEN: usize = 10;

/// The three resources the group serves.
///
/// All of them live in a namespace. The discriminant is part of the key the objects
/// are stored under, so one map holds a namespace's workloads of every resource and a
/// listing walks one resource of it in name order — the way the RBAC objects are
/// held ([`super::kubernetes_rbac::RbacScope`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WorkloadResource {
    DaemonSets,
    Deployments,
    ReplicaSets,
}

impl WorkloadResource {
    /// The resource this path segment addresses, or `None` for a segment the group
    /// does not serve.
    #[must_use]
    pub fn from_segment(segment: &str) -> Option<Self> {
        match segment {
            "daemonsets" => Some(Self::DaemonSets),
            "deployments" => Some(Self::Deployments),
            "replicasets" => Some(Self::ReplicaSets),
            _ => None,
        }
    }

    /// The plural name the resource is addressed by, which is also the name an RBAC
    /// rule names it with.
    #[must_use]
    pub fn resource(self) -> &'static str {
        match self {
            Self::DaemonSets => "daemonsets",
            Self::Deployments => "deployments",
            Self::ReplicaSets => "replicasets",
        }
    }

    /// The `kind` an object of this resource carries.
    #[must_use]
    pub fn kind(self) -> &'static str {
        match self {
            Self::DaemonSets => "DaemonSet",
            Self::Deployments => "Deployment",
            Self::ReplicaSets => "ReplicaSet",
        }
    }

    /// The `kind` of the LIST a collection read is answered with.
    #[must_use]
    fn list_kind(self) -> &'static str {
        match self {
            Self::DaemonSets => "DaemonSetList",
            Self::Deployments => "DeploymentList",
            Self::ReplicaSets => "ReplicaSetList",
        }
    }

    /// The singular name discovery reports for the resource.
    #[must_use]
    fn singular(self) -> &'static str {
        match self {
            Self::DaemonSets => "daemonset",
            Self::Deployments => "deployment",
            Self::ReplicaSets => "replicaset",
        }
    }

    /// The short name a client may address the resource by.
    #[must_use]
    fn short_name(self) -> &'static str {
        match self {
            Self::DaemonSets => "ds",
            Self::Deployments => "deploy",
            Self::ReplicaSets => "rs",
        }
    }

    /// Whether a workload of this resource runs ONE pod per node rather than a
    /// number of replicas the client asked for: "a DaemonSet ensures that all (or
    /// some) nodes run a copy of a pod".
    #[must_use]
    pub(super) fn runs_on_every_node(self) -> bool {
        matches!(self, Self::DaemonSets)
    }

    /// Whether a workload of this resource runs its pods THROUGH ReplicaSets rather
    /// than creating them itself: "a Deployment ... creates ReplicaSets", one per
    /// revision of its pod template, and the ReplicaSets run the pods
    /// ([`super::kubernetes_deployment_rollout`]).
    #[must_use]
    pub(super) fn owns_replica_sets(self) -> bool {
        matches!(self, Self::Deployments)
    }

    /// Whether a workload of this resource creates the pods it runs itself, which is
    /// what the convergence that brings its replicas up to count acts on.
    #[must_use]
    pub(super) fn runs_pods_itself(self) -> bool {
        !self.owns_replica_sets()
    }

    /// Whether this resource has a `scale` subresource — the one representation of a
    /// workload's replica count, which is what `kubectl scale` and an autoscaler
    /// write.
    ///
    /// A workload that runs ONE pod per node has no replica count to read or write
    /// ([`Self::runs_on_every_node`]), so it has no scale: "a DaemonSet ensures that
    /// all (or some) nodes run a copy of a pod", which the nodes decide rather than a
    /// count.
    #[must_use]
    pub fn has_scale(self) -> bool {
        !self.runs_on_every_node()
    }

    /// Every resource the group serves, in the order discovery reports them.
    #[must_use]
    pub(super) fn all() -> [Self; 3] {
        [Self::DaemonSets, Self::Deployments, Self::ReplicaSets]
    }
}

/// The workloads of ONE namespace, keyed by resource and name.
pub type WorkloadScope = BTreeMap<(WorkloadResource, String), WorkloadObject>;

/// One workload object this cluster holds.
#[derive(Debug)]
pub struct WorkloadObject {
    pub uid: String,
    pub created_at: SystemTime,
    /// The revision the write that last stored this workload was stamped with,
    /// which a client hands back to update it
    /// ([`super::kubernetes_resource_versions`]).
    pub resource_version: u64,
    /// The GENERATION of this workload's spec: "a sequence number representing a
    /// specific generation of the desired state", which the server owns and which
    /// rises by one on every change to the spec and on no other write.
    ///
    /// A workload's `status.observedGeneration` is "the generation observed by the
    /// controller", so a client that has changed a workload waits for the two to
    /// agree before it reads the status as the status OF its change. Here the
    /// convergence is made by the call that changed the spec
    /// ([`ClusterObjects::run_workload_replicas`]), so what the controller has
    /// observed is always the generation the store holds.
    pub generation: u64,
    /// The labels and annotations the manifest carried.
    pub metadata: ObjectMetadata,
    /// The workload's `spec` AS ADMITTED: the one the manifest carried, with the
    /// pod template validated the way a pod's own create validates it and the
    /// replica count the server resolved.
    ///
    /// Held whole rather than field by field, because a client reads a workload
    /// back to see what the cluster admitted — its selector, its template and the
    /// containers in it — and the spec a read reports is the spec the create
    /// recorded.
    pub spec: ::serde_json::Value,
    /// The pods this workload runs, by name: the replicas it created, which are
    /// pods of the same namespace. What the workload reports in its `status` is
    /// counted off these.
    pub pods: BTreeSet<String>,
    /// The Amazon EKS add-on that owns this workload — one the control plane
    /// installed ([`managed_workloads`]), or one Amazon EKS installed as it created
    /// the cluster ([`bootstrapped_workloads`]) — and `None` for one a client
    /// created. A managed workload follows its add-on: it is installed with it,
    /// re-rolled when the add-on's version changes and removed with it.
    pub managed_by: Option<String>,
    /// The Deployment this ReplicaSet belongs to, for a ReplicaSet the rollout of a
    /// Deployment created ([`super::kubernetes_deployment_rollout`]), and `None` for
    /// a workload a client created itself. An owned ReplicaSet follows its
    /// Deployment: it is scaled by the rollout and removed with it, and it reports
    /// that Deployment in its `metadata.ownerReferences`.
    pub owned_by: Option<String>,
}

impl WorkloadObject {
    /// The pod template this workload runs, which is where its containers live.
    #[must_use]
    pub(super) fn template(&self) -> &::serde_json::Value {
        static EMPTY: ::std::sync::OnceLock<::serde_json::Value> = ::std::sync::OnceLock::new();
        self.spec
            .get("template")
            .unwrap_or_else(|| EMPTY.get_or_init(|| ::serde_json::json!({})))
    }

    /// How many replicas the workload is to run on a cluster holding `nodes`: the
    /// count the spec asked for, and one per node for a DaemonSet — "the number of
    /// nodes that should be running the daemon pod".
    ///
    /// BOUNDED by the most one workload runs ([`MAX_REPLICAS_PER_WORKLOAD`])
    /// whatever the stored spec states, because every replica is a POD this store
    /// holds: a client's create is refused a greater count
    /// ([`admitted_workload_spec`]) and an add-on's install is refused one against
    /// the `maximum` its published document declares, so this is the store's own
    /// last line and no accepted write ever reaches it.
    #[must_use]
    pub(super) fn desired_replicas(&self, resource: WorkloadResource, nodes: usize) -> usize {
        if resource.runs_on_every_node() {
            return nodes;
        }
        let asked = self
            .spec
            .get("replicas")
            .and_then(::serde_json::Value::as_u64)
            .unwrap_or(DEFAULT_REPLICAS)
            .min(MAX_REPLICAS_PER_WORKLOAD);
        usize::try_from(asked).unwrap_or(MAX_REPLICAS_PER_WORKLOAD_COUNT)
    }
}

/// One `GroupVersionForDiscovery` of this group.
fn group_version() -> ::serde_json::Value {
    ::serde_json::json!({
        "groupVersion": APPS_API_VERSION,
        "version": APPS_GROUP_VERSION,
    })
}

/// The group's entry in the `APIGroupList` served at `/apis`.
#[must_use]
pub fn api_group_entry() -> ::serde_json::Value {
    ::serde_json::json!({
        "name": APPS_API_GROUP,
        "versions": [group_version()],
        "preferredVersion": group_version(),
    })
}

/// The `APIGroup` discovery document of the group, which a client reads before it
/// addresses it.
#[must_use]
pub fn api_group_document() -> ::serde_json::Value {
    ::serde_json::json!({
        "kind": "APIGroup",
        "apiVersion": DISCOVERY_API_VERSION,
        "name": APPS_API_GROUP,
        "versions": [group_version()],
        "preferredVersion": group_version(),
    })
}

/// The `APIResourceList` of `apps/v1`: the resources this server serves in the
/// group, the verbs it serves on each and the short names a client may address them
/// by.
///
/// A Kubernetes client resolves the kind it was asked for against THIS document
/// before it addresses anything, so the list names exactly the resources the
/// routing serves and no others.
#[must_use]
pub fn api_resource_list_document() -> ::serde_json::Value {
    let mut resources: Vec<::serde_json::Value> = Vec::new();
    for resource in WorkloadResource::all() {
        resources.push(::serde_json::json!({
            "name": resource.resource(),
            "singularName": resource.singular(),
            "namespaced": true,
            "kind": resource.kind(),
            "shortNames": [resource.short_name()],
            "verbs": ["create", "delete", "get", "list", "update"],
        }));
        // The workload's SCALE, which is the one subresource this group serves: a
        // client reads it and writes the replica count to it, as `kubectl scale`
        // does. A resource with no replica count of its own has no such row
        // ([`WorkloadResource::has_scale`]).
        if resource.has_scale() {
            resources.push(::serde_json::json!({
                "name": format!("{}/{SCALE_SUBRESOURCE}", resource.resource()),
                "singularName": "",
                "namespaced": true,
                "kind": SCALE_KIND,
                "group": "autoscaling",
                "version": "v1",
                "verbs": ["get", "patch", "update"],
            }));
        }
    }
    ::serde_json::json!({
        "kind": "APIResourceList",
        "apiVersion": DISCOVERY_API_VERSION,
        "groupVersion": APPS_API_VERSION,
        "resources": resources,
    })
}

/// The `spec` of a workload AS THE API SERVER ADMITS IT: the one the manifest
/// carried, with its pod template validated the way a pod's own create validates
/// one and its replica count resolved and bounded.
///
/// A workload with no pod template is a workload with no work, and a template whose
/// pod spec the API server would refuse is refused here too — the template is
/// validated by the pod admission this server already has
/// ([`admitted_pod_spec`]), so a template that is admitted is one whose pods can be
/// created.
///
/// Everything ELSE the manifest stated is kept as it was sent: the API server answers
/// a create with the object it stored, so the selector, the rollout strategy and the
/// revision history a client submitted read back on it — and the strategy is what the
/// rollout of a Deployment is then taken under
/// ([`super::kubernetes_deployment_rollout`]).
fn admitted_workload_spec(
    resource: WorkloadResource,
    name: &str,
    manifest: &::serde_json::Value,
) -> Result<::serde_json::Value, ApiRefusal> {
    let invalid = |detail: &str| {
        ApiRefusal::invalid(format!(
            "{} \"{name}\" is invalid: spec.{detail}",
            resource.kind()
        ))
    };
    let spec = manifest
        .get("spec")
        .and_then(::serde_json::Value::as_object)
        .ok_or_else(|| invalid("template: Required value"))?;
    let mut admitted = spec.clone();
    let template = spec
        .get("template")
        .filter(|template| template.is_object())
        .ok_or_else(|| invalid("template: Required value"))?;
    // The template's pod spec, validated and defaulted exactly as the create of a
    // pod of its own would be: a template with no container list is refused. Its
    // `metadata` is the map every object's metadata is, so a template carrying
    // anything else there is refused rather than stored and read as empty.
    let mut template = template.clone();
    if template
        .get("metadata")
        .is_some_and(|metadata| !metadata.is_null() && !metadata.is_object())
    {
        return Err(invalid("template.metadata: Invalid value: must be a map"));
    }
    let service_account = template
        .get("spec")
        .and_then(|pod| pod.get("serviceAccountName"))
        .and_then(::serde_json::Value::as_str)
        .filter(|account| !account.is_empty())
        .unwrap_or(DEFAULT_SERVICE_ACCOUNT)
        .to_string();
    template["spec"] = admitted_pod_spec(name, &template, &service_account)?;
    // A workload that runs one pod per node has no replica count at all, so a
    // manifest stating one states a member the resource does not have.
    if resource.runs_on_every_node() {
        admitted.remove("replicas");
    } else {
        let replicas = match spec.get("replicas") {
            None | Some(::serde_json::Value::Null) => DEFAULT_REPLICAS,
            Some(asked) => asked
                .as_u64()
                .filter(|asked| *asked <= MAX_REPLICAS_PER_WORKLOAD)
                .ok_or_else(|| {
                    invalid(&format!(
                        "replicas: Invalid value: must be a count of at most \
                         {MAX_REPLICAS_PER_WORKLOAD}"
                    ))
                })?,
        };
        admitted.insert("replicas".to_string(), ::serde_json::json!(replicas));
    }
    admitted.insert("template".to_string(), template);
    Ok(::serde_json::Value::Object(admitted))
}

/// The hash of one pod template: the value the `pod-template-hash` label of the
/// pods of that template carries, and the part of their name that tells one
/// revision's pods from the next one's.
///
/// DERIVED from the template itself through the one stable mixer of this workspace
/// (`service_common::stable_hex_id`), so the same template always names the same
/// revision and a changed template names a new one.
pub(super) fn pod_template_hash(template: &::serde_json::Value) -> String {
    ::service_common::stable_hex_id(&["pod-template", &template.to_string()])
        .chars()
        .take(POD_TEMPLATE_HASH_LEN)
        .collect()
}

impl ClusterObjects {
    /// `POST /apis/apps/v1/namespaces/{namespace}/{resource}`: create the workload
    /// the manifest names, and the pods it runs.
    ///
    /// The pods are created through the same admission every other pod of this
    /// cluster goes through, so they are scheduled onto the cluster's nodes, pull
    /// their images and reach their phases exactly as a client's own pod does.
    pub fn create_workload(
        &mut self,
        resource: WorkloadResource,
        namespace: &str,
        manifest: &::serde_json::Value,
        now: SystemTime,
        capacity: &ClusterCapacity,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let name = manifest_name(manifest, resource.kind())?;
        self.namespace(namespace)?;
        let spec = admitted_workload_spec(resource, &name, manifest)?;
        let metadata = ObjectMetadata::from_manifest(resource.kind(), &name, manifest)?;
        self.admit_into_quotas(
            namespace,
            resource.resource(),
            Some(APPS_API_GROUP),
            &name,
            &super::kubernetes_resource_quotas::object_usage(
                resource.resource(),
                APPS_API_GROUP,
            ),
        )?;
        let resource_version = self.versions.next();
        let held = self.namespace_for_create(namespace, resource.resource(), &name)?;
        if held.workloads.contains_key(&(resource, name.clone())) {
            return Err(ApiRefusal::already_exists(resource.resource(), &name));
        }
        if held
            .workloads
            .keys()
            .filter(|(held_resource, _)| *held_resource == resource)
            .count()
            >= MAX_WORKLOADS_PER_NAMESPACE
        {
            return Err(ApiRefusal::too_many(
                resource.resource(),
                MAX_WORKLOADS_PER_NAMESPACE,
            ));
        }
        held.workloads.insert(
            (resource, name.clone()),
            WorkloadObject {
                uid: new_object_uid(),
                created_at: now,
                resource_version,
                generation: FIRST_GENERATION,
                metadata,
                spec,
                pods: BTreeSet::new(),
                managed_by: None,
                owned_by: None,
            },
        );
        self.run_workload_replicas(resource, namespace, &name, now, capacity);
        // A Deployment runs its pods through a ReplicaSet of its own template
        // ([`super::kubernetes_deployment_rollout`]), so the create is answered with
        // the Deployment as it stands once that ReplicaSet and its pods are there.
        if resource.owns_replica_sets() {
            self.reconcile_workloads(now, capacity);
        }
        self.workload_json(resource, namespace, &name, capacity)
    }

    /// `GET /apis/apps/v1/namespaces/{namespace}/{resource}/{name}`.
    pub fn workload_json(
        &self,
        resource: WorkloadResource,
        namespace: &str,
        name: &str,
        capacity: &ClusterCapacity,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let held = self.namespace(namespace)?;
        let workload = held
            .workloads
            .get(&(resource, name.to_string()))
            .ok_or_else(|| {
                ApiRefusal::not_found_in(resource.resource(), Some(APPS_API_GROUP), name)
            })?;
        // What the workload RUNS, counted off the pods of this namespace: a pod
        // the store no longer holds is not a replica, and a replica is available
        // only while its containers report ready. A Deployment runs its pods through
        // the ReplicaSets it owns, so what IT runs is the pods of those.
        let running: Vec<&super::kubernetes_objects::PodObject> = self
            .workload_pod_names(namespace, resource, name)
            .into_iter()
            .filter_map(|pod| held.pods.get(&pod))
            .collect();
        let ready = running.iter().filter(|pod| pod.is_ready()).count();
        let desired = workload.desired_replicas(resource, capacity.shared_node_count());
        // The pods of the revision the workload's own template names, which is what a
        // Deployment reports as updated: during a rolling update the rest are the
        // pods of the revision it is replacing.
        let updated = match resource.owns_replica_sets() {
            false => running.len(),
            true => self
                .replica_set_pod_names(
                    namespace,
                    &super::kubernetes_deployment_rollout::replica_set_name(
                        name,
                        &pod_template_hash(workload.template()),
                    ),
                )
                .len(),
        };
        let mut metadata = workload.metadata.render(
            name,
            Some(namespace),
            &workload.uid,
            workload.created_at,
            workload.resource_version,
        );
        // The GENERATION of the spec this object stands at, which a client compares
        // against the one the controller has observed
        // ([`WorkloadObject::generation`]).
        if let Some(rendered) = metadata.as_object_mut() {
            rendered.insert(
                "generation".to_string(),
                ::serde_json::json!(workload.generation),
            );
        }
        // The object this one BELONGS to, as Kubernetes reports it: a ReplicaSet a
        // Deployment's rollout created names that Deployment, which is how a client
        // reads which Deployment a ReplicaSet is a revision of.
        if let (Some(rendered), Some(owner)) = (metadata.as_object_mut(), workload.owned_by.as_deref())
        {
            if let Some(deployment) = held
                .workloads
                .get(&(WorkloadResource::Deployments, owner.to_string()))
            {
                rendered.insert(
                    "ownerReferences".to_string(),
                    ::serde_json::json!([{
                        "apiVersion": APPS_API_VERSION,
                        "kind": WorkloadResource::Deployments.kind(),
                        "name": owner,
                        "uid": deployment.uid,
                        "controller": true,
                        "blockOwnerDeletion": true,
                    }]),
                );
            }
        }
        Ok(::serde_json::json!({
            "kind": resource.kind(),
            "apiVersion": APPS_API_VERSION,
            "metadata": metadata,
            "spec": workload.spec,
            "status": workload_status(
                resource,
                workload.generation,
                desired,
                running.len(),
                ready,
                updated,
            ),
        }))
    }

    /// The pods one workload runs, by name: its own, and for a Deployment the pods of
    /// every ReplicaSet it owns — because a Deployment runs its pods through them.
    ///
    /// The ONE reading of what a workload runs, so the count it reports, the pods a
    /// delete takes with it and the replicas a rollout steps on cannot disagree.
    #[must_use]
    pub(super) fn workload_pod_names(
        &self,
        namespace: &str,
        resource: WorkloadResource,
        name: &str,
    ) -> Vec<String> {
        let Some(held) = self.namespaces.get(namespace) else {
            return Vec::new();
        };
        if resource.owns_replica_sets() {
            return held
                .workloads
                .iter()
                .filter(|((held_resource, _), workload)| {
                    *held_resource == WorkloadResource::ReplicaSets
                        && workload.owned_by.as_deref() == Some(name)
                })
                .flat_map(|(_, workload)| workload.pods.iter().cloned())
                .collect();
        }
        held.workloads
            .get(&(resource, name.to_string()))
            .map(|workload| workload.pods.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// The pods ONE ReplicaSet of `namespace` runs, by name — empty for a ReplicaSet
    /// the namespace does not hold.
    #[must_use]
    pub(super) fn replica_set_pod_names(&self, namespace: &str, name: &str) -> Vec<String> {
        self.workload_pod_names(namespace, WorkloadResource::ReplicaSets, name)
    }

    /// The `metadata.ownerReferences` entry the pod `pod` of `namespace` carries: the
    /// workload that RUNS it, and `None` for a pod a client created itself.
    ///
    /// "Owner references ... tell the control plane which objects depend on others":
    /// the object a pod depends on is the one whose convergence created it and whose
    /// delete takes it away, which here is the workload that holds the pod. A
    /// Deployment runs its pods THROUGH a ReplicaSet of its current revision
    /// ([`super::kubernetes_deployment_rollout`]), so the owner such a pod reports is
    /// that ReplicaSet — and the ReplicaSet in turn reports the Deployment, which is
    /// the chain a client walks from a pod to the workload it belongs to.
    ///
    /// It is the CONTROLLER reference: exactly one owner manages the pod, and the
    /// owner's own deletion is blocked until its dependents are gone.
    #[must_use]
    pub(super) fn pod_owner_reference(
        &self,
        namespace: &str,
        pod: &str,
    ) -> Option<::serde_json::Value> {
        let held = self.namespaces.get(namespace)?;
        let ((resource, name), workload) = held
            .workloads
            .iter()
            .find(|((_, _), workload)| workload.pods.contains(pod))?;
        Some(::serde_json::json!({
            "apiVersion": APPS_API_VERSION,
            "kind": resource.kind(),
            "name": name,
            "uid": workload.uid,
            "controller": true,
            "blockOwnerDeletion": true,
        }))
    }

    /// Whether the pod `pod` of `namespace` is a pod of a workload an Amazon EKS
    /// ADD-ON owns, whose containers run software Amazon EKS ships
    /// ([`super::kubernetes_container_run::ContainerRun::Shipped`]).
    ///
    /// A pod belongs to the workload that holds it; for a Deployment that is the
    /// ReplicaSet of one of its revisions, which the Deployment owns — so a pod of a
    /// managed Deployment is reached through its ReplicaSet exactly as the count that
    /// Deployment reports is.
    #[must_use]
    pub(super) fn pod_runs_shipped_software(&self, namespace: &str, pod: &str) -> bool {
        let Some(held) = self.namespaces.get(namespace) else {
            return false;
        };
        held.workloads
            .values()
            .filter(|workload| workload.pods.contains(pod))
            .any(|workload| {
                if workload.managed_by.is_some() {
                    return true;
                }
                // A ReplicaSet is managed where the Deployment it is a revision of is.
                workload.owned_by.as_deref().is_some_and(|owner| {
                    held.workloads
                        .get(&(WorkloadResource::Deployments, owner.to_string()))
                        .is_some_and(|deployment| deployment.managed_by.is_some())
                })
            })
    }

    /// `GET /apis/apps/v1/namespaces/{namespace}/{resource}`: the namespace's
    /// workloads of that resource, as the `<Kind>List` a client reads — one chunk of
    /// it ([`super::kubernetes_lists`]).
    pub fn workload_list_json(
        &self,
        resource: WorkloadResource,
        namespace: &str,
        request: &ListRequest,
        capacity: &ClusterCapacity,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let names: Vec<String> = self
            .namespace(namespace)?
            .workloads
            .keys()
            .filter(|(held, _)| *held == resource)
            .map(|(_, name)| name.clone())
            .collect();
        Ok(listed(resource.list_kind(), &names, request, |name| {
            self.workload_json(resource, namespace, name, capacity).ok()
        }))
    }

    /// `DELETE /apis/apps/v1/namespaces/{namespace}/{resource}/{name}`: remove the
    /// workload and the pods it runs, which is what deleting a workload does to
    /// them.
    ///
    /// A Deployment takes the ReplicaSets it owns with it, and they take their pods:
    /// "deleting a Deployment ... cleans up the ReplicaSets it created".
    pub fn delete_workload(
        &mut self,
        resource: WorkloadResource,
        namespace: &str,
        name: &str,
        capacity: &ClusterCapacity,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let deleted = self.workload_json(resource, namespace, name, capacity)?;
        self.remove_workload(resource, namespace, name);
        Ok(deleted)
    }

    /// `PUT /apis/apps/v1/namespaces/{namespace}/{resource}/{name}`: replace the
    /// workload's spec, which is how a client scales it or rolls a new template out.
    ///
    /// A replaced template is a new revision: a Deployment rolls the new revision
    /// out through a ReplicaSet of its own ([`super::kubernetes_deployment_rollout`]),
    /// and a workload that runs its pods itself replaces them. A replaced replica
    /// count is converged to by creating or removing pods of the same revision.
    ///
    /// A manifest carrying a `metadata.resourceVersion` asks for the write to be
    /// made only while the workload still stands at that revision
    /// ([`super::kubernetes_resource_versions`]), so one carrying a revision it has
    /// moved on from is refused and nothing of the workload or its pods changes.
    pub fn replace_workload(
        &mut self,
        resource: WorkloadResource,
        namespace: &str,
        name: &str,
        manifest: &::serde_json::Value,
        now: SystemTime,
        capacity: &ClusterCapacity,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let spec = admitted_workload_spec(resource, name, manifest)?;
        let metadata = ObjectMetadata::from_manifest(resource.kind(), name, manifest)?;
        let key = (resource, name.to_string());
        let rolled = {
            let held = self
                .namespaces
                .get_mut(namespace)
                .ok_or_else(|| ApiRefusal::not_found("namespaces", namespace))?;
            let workload = held
                .workloads
                .get_mut(&key)
                .ok_or_else(|| {
                    ApiRefusal::not_found_in(resource.resource(), Some(APPS_API_GROUP), name)
                })?;
            admits_write(
                resource.resource(),
                Some(APPS_API_GROUP),
                name,
                workload.resource_version,
                manifest,
            )?;
            let rolled = workload.template() != spec.get("template").unwrap_or(&spec);
            // A write that CHANGES the spec is a new generation of the desired
            // state; one that stores the same spec again is not
            // ([`WorkloadObject::generation`]).
            if workload.spec != spec {
                workload.generation = workload.generation.saturating_add(1);
            }
            workload.spec = spec;
            workload.metadata = metadata;
            workload.resource_version = self.versions.next();
            rolled
        };
        if rolled && resource.runs_pods_itself() {
            self.retire_workload_pods(resource, namespace, name);
        }
        self.run_workload_replicas(resource, namespace, name, now, capacity);
        // The rollout the replacement asked for: the Deployment's new revision gets
        // a ReplicaSet, and the one it replaces starts giving its replicas up.
        if resource.owns_replica_sets() {
            self.reconcile_workloads(now, capacity);
        }
        self.workload_json(resource, namespace, name, capacity)
    }

    /// Bring the pods one workload runs up to the number it is to run: create the
    /// replicas it is short of, and remove the ones it no longer runs.
    ///
    /// A DaemonSet is converged against the NODES a pod can be placed on — one pod
    /// per shared node the cluster holds, so a pod on a node the cluster no longer
    /// holds is removed and a node with no pod of it gets one — and a ReplicaSet
    /// against its replica count. The Fargate capacity of one pod is no node a
    /// daemon runs a copy on ([`super::kubernetes_fargate`]): it runs that one pod.
    ///
    /// A Deployment runs NO pod of its own: its replicas are the pods of the
    /// ReplicaSets it owns, which the rollout scales
    /// ([`super::kubernetes_deployment_rollout`]), so there is nothing to converge
    /// here for one.
    fn run_workload_replicas(
        &mut self,
        resource: WorkloadResource,
        namespace: &str,
        name: &str,
        now: SystemTime,
        capacity: &ClusterCapacity,
    ) {
        if resource.owns_replica_sets() {
            return;
        }
        let key = (resource, name.to_string());
        let Some(held) = self.namespaces.get(namespace) else {
            return;
        };
        let Some(workload) = held.workloads.get(&key) else {
            return;
        };
        let template = workload.template().clone();
        let hash = pod_template_hash(&template);
        // The pods it already runs, and which node each of them is on.
        let running: Vec<(String, Option<String>)> = workload
            .pods
            .iter()
            .filter_map(|pod| {
                held.pods
                    .get(pod)
                    .map(|held| (pod.clone(), held.node_name.clone()))
            })
            .collect();
        let mut create: Vec<(String, Option<String>)> = Vec::new();
        let mut remove: Vec<String> = Vec::new();
        if resource.runs_on_every_node() {
            for node in capacity.shared_nodes() {
                if !running
                    .iter()
                    .any(|(_, on)| on.as_deref() == Some(node.name.as_str()))
                {
                    create.push((
                        format!("{name}-{}", generated_name_suffix()),
                        Some(node.name.clone()),
                    ));
                }
            }
            // A pod of a node the cluster no longer holds is one the daemon set no
            // longer runs: there is no node for it to be a copy on.
            let gone: Vec<String> = running
                .iter()
                .filter(|(_, on)| {
                    on.as_deref()
                        .is_none_or(|on| !capacity.shared_nodes().any(|node| node.name == on))
                })
                .map(|(pod, _)| pod.clone())
                .collect();
            remove.extend(gone);
        } else {
            // The count it converges to, with this store's own ceiling on how many
            // pods ONE workload's convergence may create applied before anything is
            // allocated per replica.
            let desired = workload
                .desired_replicas(resource, capacity.shared_node_count())
                .min(MAX_REPLICAS_PER_WORKLOAD_COUNT);
            for _ in running.len()..desired {
                create.push((format!("{name}-{}", generated_name_suffix()), None));
            }
            for (pod, _) in running.iter().skip(desired) {
                remove.push(pod.clone());
            }
        }
        for pod in remove {
            self.remove_workload_pod(resource, namespace, name, &pod);
        }
        for (pod, node) in create {
            let manifest = replica_manifest(resource, &pod, &hash, node.as_deref(), &template);
            // A replica the namespace cannot take — its service account is gone,
            // the namespace is full — is not created, and the workload reports the
            // replicas it does run rather than a count nothing backs.
            if self.create_pod(namespace, &manifest, now, capacity).is_err() {
                continue;
            }
            if let Some(workload) = self
                .namespaces
                .get_mut(namespace)
                .and_then(|held| held.workloads.get_mut(&(resource, name.to_string())))
            {
                workload.pods.insert(pod);
            }
        }
    }

    /// Remove every pod of one workload, which is what rolling a new revision out
    /// does to the pods of the old one.
    fn retire_workload_pods(
        &mut self,
        resource: WorkloadResource,
        namespace: &str,
        name: &str,
    ) {
        let pods: Vec<String> = self
            .namespaces
            .get(namespace)
            .and_then(|held| held.workloads.get(&(resource, name.to_string())))
            .map(|workload| workload.pods.iter().cloned().collect())
            .unwrap_or_default();
        for pod in pods {
            self.remove_workload_pod(resource, namespace, name, &pod);
        }
    }

    /// Remove one pod of one workload: the pod leaves the namespace and the
    /// workload no longer runs it.
    ///
    /// The ADDRESS it held goes on this cluster's release list: a pod that is gone
    /// holds no address, so the next pass gives it back to the subnet it came out
    /// of ([`super::kubernetes_pod_addressing`]).
    fn remove_workload_pod(
        &mut self,
        resource: WorkloadResource,
        namespace: &str,
        name: &str,
        pod: &str,
    ) {
        let mut released = None;
        if let Some(held) = self.namespaces.get_mut(namespace) {
            released = held.pods.remove(pod).and_then(|removed| removed.address);
            if let Some(workload) = held.workloads.get_mut(&(resource, name.to_string())) {
                workload.pods.remove(pod);
            }
        }
        self.released_addresses.extend(released);
    }

    /// Remove one workload and the pods it runs — and, for a Deployment, the
    /// ReplicaSets it owns, which take their own pods with them.
    fn remove_workload(&mut self, resource: WorkloadResource, namespace: &str, name: &str) {
        if resource.owns_replica_sets() {
            for owned in self.owned_replica_set_names(namespace, name) {
                self.remove_workload(WorkloadResource::ReplicaSets, namespace, &owned);
            }
        }
        self.retire_workload_pods(resource, namespace, name);
        if let Some(held) = self.namespaces.get_mut(namespace) {
            held.workloads.remove(&(resource, name.to_string()));
        }
    }

    /// The ReplicaSets the Deployment `deployment` of `namespace` owns, by name, in
    /// the order the namespace holds them.
    #[must_use]
    pub(super) fn owned_replica_set_names(&self, namespace: &str, deployment: &str) -> Vec<String> {
        let Some(held) = self.namespaces.get(namespace) else {
            return Vec::new();
        };
        held.workloads
            .iter()
            .filter(|((resource, _), workload)| {
                *resource == WorkloadResource::ReplicaSets
                    && workload.owned_by.as_deref() == Some(deployment)
            })
            .map(|((_, name), _)| name.clone())
            .collect()
    }

    /// Bring the workloads of this cluster in line with what each of them is to run:
    /// the ReplicaSets a Deployment's rollout owes
    /// ([`super::kubernetes_deployment_rollout`]), the replicas each ReplicaSet runs,
    /// and one copy per node for a DaemonSet.
    ///
    /// This is controller work the cluster owes continuously rather than a write a
    /// request makes — a DaemonSet gets a copy on a node that has just joined, and
    /// loses the copy of a node that is gone, and a rolling update takes its next
    /// step once the node has taken the replicas of the new revision, whether or not
    /// anybody called — so it runs before any workload is reported and leaves every
    /// caller reading the same cluster.
    pub fn reconcile_workloads(&mut self, now: SystemTime, capacity: &ClusterCapacity) {
        // The rollouts first: they decide how many replicas each ReplicaSet is to
        // run, which is what the convergence below then creates or removes pods for.
        self.reconcile_deployments(now);
        let held: Vec<(String, WorkloadResource, String)> = self
            .namespaces
            .iter()
            .flat_map(|(namespace, held)| {
                held.workloads
                    .keys()
                    .map(move |(resource, name)| (namespace.clone(), *resource, name.clone()))
            })
            .collect();
        for (namespace, resource, name) in held {
            self.run_workload_replicas(resource, &namespace, &name, now, capacity);
        }
    }

    /// Materialise the workloads the cluster's installed add-ons own, as
    /// `managed` names them: install the ones that are missing, re-roll one whose
    /// add-on moved to another version, and remove the workload of an add-on the
    /// cluster no longer holds. The pods each of them runs are converged by
    /// [`Self::reconcile_workloads`], like every other workload's.
    ///
    /// This is controller work the cluster owes continuously rather than a write a
    /// request makes: what it converges to is decided by the add-on records the
    /// control plane already holds, so it was owed at this instant whether or not
    /// anybody called, and two callers read the same cluster.
    pub fn materialize_managed_workloads(&mut self, managed: &[ManagedWorkload], now: SystemTime) {
        // The managed workloads this cluster holds that `managed` no longer names:
        // their add-on is gone, so the workload goes with it.
        //
        // A workload another one OWNS is not one of them: the ReplicaSet of a
        // revision of a managed Deployment carries that Deployment's add-on, and the
        // add-on names the Deployment rather than each revision of it — so what
        // decides whether a revision stays is the rollout that created it
        // ([`super::kubernetes_deployment_rollout`]), which prunes the revisions the
        // Deployment keeps and takes them all when the Deployment goes.
        let stale: Vec<(String, WorkloadResource, String)> = self
            .namespaces
            .iter()
            .flat_map(|(namespace, held)| {
                held.workloads
                    .iter()
                    .filter_map(move |((resource, name), workload)| {
                        let owner = workload.managed_by.as_deref()?;
                        if workload.owned_by.is_some() {
                            return None;
                        }
                        let still_owned = managed.iter().any(|workload| {
                            workload.addon == owner
                                && workload.resource == *resource
                                && workload.name == *name
                                && workload.namespace == *namespace
                        });
                        (!still_owned).then(|| (namespace.clone(), *resource, name.clone()))
                    })
            })
            .collect();
        for (namespace, resource, name) in stale {
            self.remove_workload(resource, &namespace, &name);
        }
        for workload in managed {
            // An add-on is installed into a namespace of the cluster; one whose
            // namespace the cluster does not hold has nowhere to run.
            if !self.namespaces.contains_key(&workload.namespace) {
                continue;
            }
            // The SERVICE ACCOUNT the add-on's install creates in that namespace,
            // which its pods run as: an add-on applies its own account object
            // beside its workload, so a client reads it back among the namespace's
            // service accounts — and a pod of the workload is admitted at all,
            // since a pod naming an account the namespace does not hold is refused
            // ([`super::kubernetes_objects::ClusterObjects::create_pod`]).
            self.materialize_service_account(
                &workload.namespace,
                &workload.service_account,
                now,
            );
            let key = (workload.resource, workload.name.clone());
            let spec = workload.spec();
            let rolled = match self
                .namespaces
                .get_mut(&workload.namespace)
                .and_then(|held| held.workloads.get_mut(&key))
            {
                Some(held) => {
                    let rolled = held.spec != spec;
                    held.spec = spec;
                    // A write of the workload, so it stands at a new revision;
                    // an add-on whose workload has not changed leaves the one it
                    // already stood at, which is what makes converging again
                    // change nothing a client reads.
                    if rolled {
                        held.resource_version = self.versions.next();
                        held.generation = held.generation.saturating_add(1);
                    }
                    rolled
                }
                None => {
                    let resource_version = self.versions.next();
                    let Some(held) = self.namespaces.get_mut(&workload.namespace) else {
                        continue;
                    };
                    held.workloads.insert(
                        key,
                        WorkloadObject {
                            uid: new_object_uid(),
                            created_at: now,
                            resource_version,
                            generation: FIRST_GENERATION,
                            metadata: workload.object_metadata(),
                            spec,
                            pods: BTreeSet::new(),
                            managed_by: Some(workload.addon.clone()),
                            owned_by: None,
                        },
                    );
                    false
                }
            };
            if rolled && workload.resource.runs_pods_itself() {
                self.retire_workload_pods(workload.resource, &workload.namespace, &workload.name);
            }
        }
    }
}

/// The manifest one replica of a workload is created from: the workload's own pod
/// template, named and labelled as the pod of that revision.
///
/// `node` is the node a DaemonSet's copy runs on, which the pod names so the
/// cluster binds it there rather than letting the scheduler choose.
///
/// Every member is built out of the MAP the template holds there, so a template
/// whose `metadata` or `spec` is not an object — which no stored template is, since
/// the create admitted both — yields a manifest with that member empty rather than
/// an index into a value that is not a map.
fn replica_manifest(
    resource: WorkloadResource,
    pod: &str,
    template_hash: &str,
    node: Option<&str>,
    template: &::serde_json::Value,
) -> ::serde_json::Value {
    let member = |name: &str| -> ::serde_json::Map<String, ::serde_json::Value> {
        template
            .get(name)
            .and_then(::serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default()
    };
    let mut metadata = member("metadata");
    metadata.insert("name".to_string(), ::serde_json::json!(pod));
    // The revision the pod is of, which is what tells one Deployment revision's
    // pods from the next one's. A DaemonSet's copies are told apart by their node
    // rather than by a revision label.
    if !resource.runs_on_every_node() {
        let mut labels = metadata
            .get("labels")
            .and_then(::serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        labels.insert(
            POD_TEMPLATE_HASH_LABEL.to_string(),
            ::serde_json::json!(template_hash),
        );
        metadata.insert("labels".to_string(), ::serde_json::Value::Object(labels));
    }
    let mut spec = member("spec");
    if let Some(node) = node {
        spec.insert("nodeName".to_string(), ::serde_json::json!(node));
    }
    ::serde_json::json!({ "metadata": metadata, "spec": spec })
}

/// The `status` a workload reports: the generation of the spec its controller has
/// acted on, how many replicas it is to run, how many it does run, how many of those
/// are available and how many are of its own revision.
///
/// Every number is COUNTED off the pods the workload runs, so a workload reports
/// what the cluster holds for it rather than what its create asked for.
///
/// An OPTIONAL count of the status is left out while it is zero, which is how the API
/// server renders one: every count of `DeploymentStatus` and `ReplicaSetStatus` is an
/// optional member, and of `DaemonSetStatus` the four a daemon set always reports
/// (`currentNumberScheduled`, `numberMisscheduled`, `desiredNumberScheduled` and
/// `numberReady`) are required while the rest are optional — so a client reading a
/// converged workload finds no `unavailableReplicas` at all rather than a zero one.
fn workload_status(
    resource: WorkloadResource,
    generation: u64,
    desired: usize,
    running: usize,
    ready: usize,
    updated: usize,
) -> ::serde_json::Value {
    let unavailable = desired.saturating_sub(ready);
    let mut status = ::serde_json::Map::new();
    // "ObservedGeneration is the most recent generation observed": a workload of
    // this server is converged by the call that changed it, so what the controller
    // has observed is always the generation of the spec the store holds.
    status.insert(
        "observedGeneration".to_string(),
        ::serde_json::json!(generation),
    );
    let optional = |name: &str, count: usize, into: &mut ::serde_json::Map<_, _>| {
        if count > 0 {
            into.insert(name.to_string(), ::serde_json::json!(count));
        }
    };
    match resource {
        WorkloadResource::DaemonSets => {
            // The four required counts, reported whatever they stand at.
            for (name, count) in [
                ("desiredNumberScheduled", desired),
                ("currentNumberScheduled", running),
                ("numberReady", ready),
                ("numberMisscheduled", 0),
            ] {
                status.insert(name.to_string(), ::serde_json::json!(count));
            }
            optional("updatedNumberScheduled", running, &mut status);
            optional("numberAvailable", ready, &mut status);
            optional("numberUnavailable", unavailable, &mut status);
        }
        WorkloadResource::Deployments => {
            optional("replicas", running, &mut status);
            optional("updatedReplicas", updated, &mut status);
            optional("readyReplicas", ready, &mut status);
            optional("availableReplicas", ready, &mut status);
            optional("unavailableReplicas", unavailable, &mut status);
            status.insert(
                "conditions".to_string(),
                ::serde_json::json!([{
                    "type": "Available",
                    "status": if ready >= desired && desired > 0 { "True" } else { "False" },
                    "reason": if ready >= desired && desired > 0 {
                        "MinimumReplicasAvailable"
                    } else {
                        "MinimumReplicasUnavailable"
                    },
                }]),
            );
        }
        // SOURCE: the members `ReplicaSetStatus` declares. Every pod a ReplicaSet
        // runs is of its own template, so the pods it runs are the fully labelled
        // ones. `replicas` is the one count it always reports.
        WorkloadResource::ReplicaSets => {
            status.insert("replicas".to_string(), ::serde_json::json!(running));
            optional("fullyLabeledReplicas", updated, &mut status);
            optional("readyReplicas", ready, &mut status);
            optional("availableReplicas", ready, &mut status);
        }
    }
    ::serde_json::Value::Object(status)
}

// ---------------------------------------------------------------------------
// The `scale` subresource of a workload.
// ---------------------------------------------------------------------------

/// The subresource segment a workload's scale is addressed under.
pub const SCALE_SUBRESOURCE: &str = "scale";

/// The `kind` the scale of a workload is read and written as.
pub const SCALE_KIND: &str = "Scale";

/// The `apiVersion` a `Scale` object carries. The object belongs to the
/// autoscaling group whichever group the workload it scales belongs to, which is
/// what a client deserialises it as.
pub const SCALE_API_VERSION: &str = "autoscaling/v1";

impl ClusterObjects {
    /// `GET /apis/apps/v1/namespaces/{namespace}/{resource}/{name}/scale`: the
    /// workload's replica count as the `Scale` object a client reads.
    ///
    /// `spec.replicas` is the count the workload is to run and `status.replicas` the
    /// count it does run, counted off the pods it holds — the same two readings the
    /// workload's own `status` reports, so the two cannot disagree.
    pub fn workload_scale_json(
        &self,
        resource: WorkloadResource,
        namespace: &str,
        name: &str,
        capacity: &ClusterCapacity,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let held = self.namespace(namespace)?;
        let workload = held
            .workloads
            .get(&(resource, name.to_string()))
            .ok_or_else(|| ApiRefusal::not_found(resource.resource(), name))?;
        let running = self
            .workload_pod_names(namespace, resource, name)
            .into_iter()
            .filter(|pod| held.pods.contains_key(pod))
            .count();
        let desired = workload.desired_replicas(resource, capacity.shared_node_count());
        Ok(::serde_json::json!({
            "kind": SCALE_KIND,
            "apiVersion": SCALE_API_VERSION,
            "metadata": workload.metadata.render(
                name,
                Some(namespace),
                &workload.uid,
                workload.created_at,
                workload.resource_version,
            ),
            "spec": { "replicas": desired },
            "status": {
                "replicas": running,
                // "label query over pods that should match the replicas count. This
                // is same as the label selector but in the string format": the
                // selector the workload was created with, written the way a client
                // hands one to a list request.
                "selector": selector_query(workload),
            },
        }))
    }

    /// `PUT`/`PATCH .../{resource}/{name}/scale`: write the replica count the scale
    /// the client sent names, and converge the workload onto it.
    ///
    /// The count is the one member of a `Scale` a client writes, so this is the same
    /// move replacing the workload's own `spec.replicas` makes
    /// ([`Self::replace_workload`]): the pods the workload is short of are created
    /// and the ones it no longer runs are removed, and a Deployment does it through
    /// the ReplicaSet of its current revision. A write that names no count at all
    /// leaves the workload at the count it stands at and is answered with it.
    ///
    /// A `metadata.resourceVersion` on the scale asks for the write to be made only
    /// while the workload still stands at that revision
    /// ([`super::kubernetes_resource_versions`]), as every other write of this plane
    /// does.
    pub fn scale_workload_to(
        &mut self,
        resource: WorkloadResource,
        namespace: &str,
        name: &str,
        manifest: &::serde_json::Value,
        now: SystemTime,
        capacity: &ClusterCapacity,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        // The count is read and judged BEFORE anything is written, so a scale this
        // server cannot store leaves the workload exactly as it was.
        let asked = scale_replicas(name, manifest)?;
        // The revision a write of the workload is stamped with, drawn only once the
        // write is going to be made: a refused scale, and one that asks for no
        // change, consume no revision of the cluster's own counter.
        let mut resource_version = None;
        {
            let versions = &self.versions;
            let held = self
                .namespaces
                .get_mut(namespace)
                .ok_or_else(|| ApiRefusal::not_found("namespaces", namespace))?;
            let workload = held
                .workloads
                .get_mut(&(resource, name.to_string()))
                .ok_or_else(|| ApiRefusal::not_found(resource.resource(), name))?;
            admits_write(
                resource.resource(),
                Some(APPS_API_GROUP),
                name,
                workload.resource_version,
                manifest,
            )?;
            // A write that names no count asks for no change, so the workload keeps
            // the count — and the revision — it stands at.
            if let Some(replicas) = asked {
                // The count is part of the spec, so a write that really changes it
                // is a new generation of the desired state
                // ([`WorkloadObject::generation`]).
                if workload.spec.get("replicas") != Some(&::serde_json::json!(replicas)) {
                    workload.generation = workload.generation.saturating_add(1);
                }
                workload.spec["replicas"] = ::serde_json::json!(replicas);
                let stamped = *resource_version.get_or_insert_with(|| versions.next());
                workload.resource_version = stamped;
            }
        }
        if asked.is_some() {
            self.run_workload_replicas(resource, namespace, name, now, capacity);
            // The replicas of a Deployment are run by the ReplicaSet of its current
            // revision, which the rollout scales ([`super::kubernetes_deployment_rollout`]).
            if resource.owns_replica_sets() {
                self.reconcile_workloads(now, capacity);
            }
        }
        self.workload_scale_json(resource, namespace, name, capacity)
    }
}

/// The replica count the `Scale` `manifest` names, `None` for one that names none,
/// and the `Status` the API server refuses a count it cannot store with.
///
/// The ceiling is the store's own ([`MAX_REPLICAS_PER_WORKLOAD`]), the same one a
/// workload's own create is held to ([`admitted_workload_spec`]): every replica is a
/// pod this store holds, so a count past it is refused rather than trimmed.
fn scale_replicas(
    name: &str,
    manifest: &::serde_json::Value,
) -> Result<Option<u64>, ApiRefusal> {
    match manifest.get("spec").and_then(|spec| spec.get("replicas")) {
        None | Some(::serde_json::Value::Null) => Ok(None),
        Some(asked) => asked
            .as_u64()
            .filter(|asked| *asked <= MAX_REPLICAS_PER_WORKLOAD)
            .map(Some)
            .ok_or_else(|| {
                ApiRefusal::invalid(format!(
                    "{SCALE_KIND} \"{name}\" is invalid: spec.replicas: Invalid value: {asked}: \
                     must be a count of at most {MAX_REPLICAS_PER_WORKLOAD}"
                ))
            }),
    }
}

/// The workload's pod selector in the string form a `Scale` reports it in:
/// `key=value` pairs separated by commas, in the order the selector holds them —
/// which is the form a client hands a `labelSelector` in.
fn selector_query(workload: &WorkloadObject) -> String {
    let matched = workload
        .spec
        .get("selector")
        .and_then(|selector| selector.get("matchLabels"))
        .and_then(::serde_json::Value::as_object);
    let Some(matched) = matched else {
        return String::new();
    };
    matched
        .iter()
        .filter_map(|(key, value)| {
            value
                .as_str()
                .map(|value| format!("{key}={value}"))
        })
        .collect::<Vec<String>>()
        .join(",")
}

/// One workload an installed Amazon EKS add-on owns.
#[derive(Debug, Clone)]
pub struct ManagedWorkload {
    pub resource: WorkloadResource,
    /// The namespace the add-on was installed into.
    pub namespace: String,
    /// The name of the workload the add-on installs.
    pub name: String,
    /// The container image that workload runs: the add-on's image at the version
    /// the add-on is pinned to.
    pub image: String,
    /// The service account its pods run as: the one the add-on's own install
    /// creates in that namespace ([`AddonWorkloadRow::service_account`]).
    pub service_account: String,
    /// How many replicas it runs, for a workload that is not one per node.
    pub replicas: u64,
    /// The add-on that owns it.
    pub addon: String,
}

impl ManagedWorkload {
    /// The spec this workload runs: one container, running the add-on's image,
    /// selected and labelled by the add-on's own name — which is how the add-on's
    /// workload is labelled in a real cluster — and running as the service account
    /// the add-on's install creates for it, which is the identity a pod identity
    /// association for that add-on names.
    #[must_use]
    fn spec(&self) -> ::serde_json::Value {
        let labels = ::serde_json::json!({ "k8s-app": self.name });
        let mut spec = ::serde_json::json!({
            "selector": { "matchLabels": labels },
            "template": {
                "metadata": { "labels": labels },
                "spec": {
                    "containers": [{ "name": self.name, "image": self.image }],
                    "serviceAccountName": self.service_account,
                },
            },
        });
        if !self.resource.runs_on_every_node() {
            spec["replicas"] = ::serde_json::json!(self.replicas);
        }
        spec
    }

    /// The `metadata` the managed workload carries: the labels a real cluster's
    /// add-on workload carries, naming the add-on that manages it.
    #[must_use]
    fn object_metadata(&self) -> ObjectMetadata {
        ObjectMetadata {
            labels: [
                ("k8s-app".to_string(), self.name.clone()),
                (
                    "app.kubernetes.io/managed-by".to_string(),
                    "eks".to_string(),
                ),
            ]
            .into_iter()
            .collect(),
            annotations: BTreeMap::new(),
        }
    }
}

/// One workload an EKS-managed add-on installs, as the table below states it.
#[derive(Debug, Clone, Copy)]
struct AddonWorkloadRow {
    resource: WorkloadResource,
    /// The name the workload is installed under, which is the name a client reads
    /// it back by.
    name: &'static str,
    /// The image repository it runs out of the Amazon EKS add-on registry.
    repository: &'static str,
    /// The SERVICE ACCOUNT its pods run as, which the add-on's install creates in
    /// the add-on's namespace.
    ///
    /// It is the identity an EKS Pod Identity association for that add-on names, so
    /// it is what decides whether the cluster's admission delivers a credential to
    /// the add-on's pods ([`super::kubernetes_pod_identity`]) — which is why the
    /// add-on's own account is carried here rather than the namespace's default
    /// one. SOURCE: the account each add-on's published install creates, which is
    /// also the account the add-on catalog recommends a pod identity policy for
    /// ([`super::addon_catalog::ADDON_CATALOG_SEEDS`]).
    service_account: &'static str,
    /// How many replicas it runs, for a workload that is not one per node.
    replicas: u64,
}

/// One row of [`MANAGED_ADDON_WORKLOADS`], written as the table reads.
const fn row(
    resource: WorkloadResource,
    name: &'static str,
    repository: &'static str,
    service_account: &'static str,
    replicas: u64,
) -> AddonWorkloadRow {
    AddonWorkloadRow {
        resource,
        name,
        repository,
        service_account,
        replicas,
    }
}

/// The in-cluster workloads each EKS-managed add-on installs: the add-on's name,
/// and one row per workload.
///
/// Taken from what Amazon EKS documents each add-on as installing (the Deployment
/// or DaemonSet a cluster runs the add-on as, under the name a client reads it back
/// by), which is also what `kubectl -n kube-system get deployments,daemonsets`
/// reports on a real cluster. An add-on this table does not carry installs no
/// workload here: a workload named for it would be a claim about objects nothing
/// states.
const MANAGED_ADDON_WORKLOADS: &[(&str, &[AddonWorkloadRow])] = &[
    (
        "vpc-cni",
        &[row(
            WorkloadResource::DaemonSets,
            "aws-node",
            "amazon-k8s-cni",
            "aws-node",
            0,
        )],
    ),
    (
        "kube-proxy",
        &[row(
            WorkloadResource::DaemonSets,
            "kube-proxy",
            "kube-proxy",
            "kube-proxy",
            0,
        )],
    ),
    (
        "coredns",
        &[row(
            WorkloadResource::Deployments,
            "coredns",
            "coredns",
            "coredns",
            2,
        )],
    ),
    (
        "metrics-server",
        // The metrics server is one Deployment, and the chart Amazon EKS builds
        // the add-on from ships a single replica of it ("replicas: 1" in the
        // upstream chart's values) — the number its published configuration
        // document declares as the default of its replica-count key, and the
        // number an install runs unless its `configurationValues` asks for
        // another ([`installed_replica_count`]).
        &[row(
            WorkloadResource::Deployments,
            "metrics-server",
            "metrics-server",
            "metrics-server",
            1,
        )],
    ),
    (
        "eks-pod-identity-agent",
        &[row(
            WorkloadResource::DaemonSets,
            "eks-pod-identity-agent",
            "eks-pod-identity-agent",
            "eks-pod-identity-agent",
            0,
        )],
    ),
    (
        "aws-ebs-csi-driver",
        &[
            row(
                WorkloadResource::Deployments,
                "ebs-csi-controller",
                "aws-ebs-csi-driver",
                "ebs-csi-controller-sa",
                2,
            ),
            row(
                WorkloadResource::DaemonSets,
                "ebs-csi-node",
                "aws-ebs-csi-driver",
                "ebs-csi-node-sa",
                0,
            ),
        ],
    ),
    (
        "aws-efs-csi-driver",
        &[
            row(
                WorkloadResource::Deployments,
                "efs-csi-controller",
                "aws-efs-csi-driver",
                "efs-csi-controller-sa",
                2,
            ),
            row(
                WorkloadResource::DaemonSets,
                "efs-csi-node",
                "aws-efs-csi-driver",
                "efs-csi-node-sa",
                0,
            ),
        ],
    ),
    (
        "aws-mountpoint-s3-csi-driver",
        &[row(
            WorkloadResource::DaemonSets,
            "s3-csi-node",
            "aws-mountpoint-s3-csi-driver",
            "s3-csi-driver-sa",
            0,
        )],
    ),
    (
        "snapshot-controller",
        &[row(
            WorkloadResource::Deployments,
            "snapshot-controller",
            "csi-snapshotter",
            "snapshot-controller",
            2,
        )],
    ),
];

/// The account Amazon EKS publishes its add-on images under, which is the registry
/// a cluster's nodes pull an EKS-managed add-on's image from.
///
/// It is AWS's own registry account rather than this account's, which is why an
/// add-on's image reference names it: a reference naming this account's registry
/// would claim the account holds a repository it does not.
pub(super) const ADDON_REGISTRY_ACCOUNT: &str = "602401143452";

/// The workloads the add-ons the cluster `cluster_name` holds own at `now`, and the
/// ones the add-ons it was BOOTSTRAPPED with run ([`bootstrapped_workloads`]).
///
/// An add-on owns its workloads from the instant its install is applied in the
/// cluster — the instant the clock owes it its terminal status
/// ([`super::AddonRecord::active_at`]) — while that status is one in which its
/// resources ARE applied: `ACTIVE`, and `DEGRADED`, which is the add-on whose
/// resources were applied but which is not healthy. An install that never came up
/// applied nothing, and an add-on whose removal is under way no longer owns them.
#[must_use]
pub fn managed_workloads(
    store: &ServiceStore,
    region: &str,
    cluster_name: &str,
    now: SystemTime,
) -> Vec<ManagedWorkload> {
    let mut workloads = Vec::new();
    for ((addon_region, addon_cluster, addon_name), addon) in &store.addons {
        if addon_region != region || addon_cluster != cluster_name {
            continue;
        }
        if addon.removed_at.is_some() {
            continue;
        }
        // The status the add-on has reached at `now`: the one it carries, or the
        // one its install settles in once the clock has reached the instant that
        // install was owed.
        let status = match addon.active_at {
            Some(due) if now < due => continue,
            Some(_) => addon.install_outcome.status.as_str(),
            None => addon.status.as_str(),
        };
        if !matches!(
            status,
            super::ADDON_STATUS_ACTIVE | super::ADDON_STATUS_DEGRADED
        ) {
            continue;
        }
        let Some((_, rows)) = MANAGED_ADDON_WORKLOADS
            .iter()
            .find(|(name, _)| *name == addon_name)
        else {
            continue;
        };
        for installed in *rows {
            workloads.push(ManagedWorkload {
                resource: installed.resource,
                namespace: addon.namespace.clone(),
                name: installed.name.to_string(),
                image: addon_image(installed.repository, &addon.addon_version, region),
                service_account: installed.service_account.to_string(),
                // How many replicas the install runs: the count its
                // `configurationValues` document asks for, or the count the build
                // ships ([`installed_replica_count`]).
                replicas: installed_replica_count(
                    installed.replicas,
                    addon.configuration_values.as_deref(),
                ),
                addon: addon_name.clone(),
            });
        }
    }
    workloads.extend(bootstrapped_workloads(store, region, cluster_name, now, &workloads));
    workloads
}

/// The add-ons Amazon EKS installs into a cluster as it creates it, unless the
/// create asked it not to.
///
/// "The default networking add-ons include vpc-cni, coredns, and kube-proxy"
/// (`CreateCluster$bootstrapSelfManagedAddons`), which is where this list comes
/// from. They are what [`super::ClusterRecord::bootstrapped_addons`] holds for a
/// cluster created without that member set to `false`.
pub const DEFAULT_NETWORKING_ADDONS: [&str; 3] = ["vpc-cni", "coredns", "kube-proxy"];

/// The workloads the add-ons the cluster was BOOTSTRAPPED with run at `now`, beside
/// the `installed` ones its control plane manages.
///
/// An add-on Amazon EKS installed as it created the cluster runs in it from the
/// instant the cluster's control plane is provisioned — the clock-owed move to
/// `ACTIVE` ([`super::ClusterRecord::active_at`]) — whether or not the control
/// plane holds an add-on record for it, which is why a client reads these
/// workloads off a cluster whose `ListAddons` is empty.
///
/// Each runs the build the catalog publishes as the DEFAULT for the cluster's own
/// Kubernetes version, in the add-on's own default namespace
/// ([`super::AddonCatalogRecord`]) — the same two answers `CreateAddon` resolves
/// when a caller names neither, so what the cluster runs cannot disagree with what
/// the catalog publishes for it. An add-on whose own record already owns a workload
/// here is left to it: an install of a bootstrapped add-on TAKES OVER its
/// workload, so the version pinned by the install is the version the cluster runs,
/// and an install that has not been applied yet leaves the bootstrapped workload
/// running until it is.
#[must_use]
fn bootstrapped_workloads(
    store: &ServiceStore,
    region: &str,
    cluster_name: &str,
    now: SystemTime,
    installed: &[ManagedWorkload],
) -> Vec<ManagedWorkload> {
    let mut workloads = Vec::new();
    let Some(cluster) = store
        .clusters
        .get(&(region.to_string(), cluster_name.to_string()))
    else {
        return workloads;
    };
    // Amazon EKS installs them as it provisions the control plane, so they run from
    // the instant that move is owed — read the way every other owed move of this
    // store is read.
    let provisioned = match cluster.active_at {
        Some(due) => now >= due,
        None => cluster.control_plane_provisioned,
    };
    if !provisioned {
        return workloads;
    }
    let kubernetes_version = cluster
        .version
        .clone()
        .unwrap_or_else(|| super::DEFAULT_KUBERNETES_VERSION.to_string());
    for addon_name in &cluster.bootstrapped_addons {
        if installed.iter().any(|owned| owned.addon == *addon_name) {
            continue;
        }
        let Some((_, rows)) = MANAGED_ADDON_WORKLOADS
            .iter()
            .find(|(name, _)| name == addon_name)
        else {
            continue;
        };
        // The build and the namespace the catalog publishes for this cluster. An
        // add-on the catalog publishes no build of for this Kubernetes version
        // installs nothing here: a workload named for it would claim an image
        // nothing publishes.
        let Some(published) = store.published_addon(addon_name, now) else {
            continue;
        };
        let Some(build) = published.default_build_for(now, &kubernetes_version) else {
            continue;
        };
        for shipped in *rows {
            workloads.push(ManagedWorkload {
                resource: shipped.resource,
                namespace: published.default_namespace.clone(),
                name: shipped.name.to_string(),
                image: addon_image(shipped.repository, &build.addon_version, region),
                service_account: shipped.service_account.to_string(),
                // Nothing configures a self-managed add-on through this API, so it
                // runs the count its build ships.
                replicas: shipped.replicas,
                addon: addon_name.clone(),
            });
        }
    }
    workloads
}

/// How many replicas the Deployment of an add-on named `addon_name` runs when
/// nothing overrides it: the count the add-on's build SHIPS, as
/// [`MANAGED_ADDON_WORKLOADS`] states it — and `None` for an add-on that installs
/// no replicated workload at all, which ships no replica count to publish.
///
/// It is the one source for the count the cluster runs and for the `default` the
/// add-on's published configuration document declares for its replica-count key
/// ([`super::AddonCatalogRecord::shipped_bounds`]): what a client reads out of
/// the schema is what the install runs.
#[must_use]
pub fn shipped_replica_count(addon_name: &str) -> Option<u64> {
    let (_, rows) = MANAGED_ADDON_WORKLOADS
        .iter()
        .find(|(name, _)| *name == addon_name)?;
    rows.iter()
        .find(|installed| !installed.resource.runs_on_every_node())
        .map(|installed| installed.replicas)
}

/// How many replicas an install runs: the count its `configurationValues`
/// document asks for through the replica-count key its schema declares
/// ([`super::addon_catalog::ADDON_REPLICA_COUNT_KEYS`]), or `shipped` — the count
/// the build ships — when the document sets none.
///
/// "The set of configuration values for the add-on" is what the add-on is
/// installed WITH, so a value the document sets is the one the cluster runs: the
/// replicas a client asked for are the replicas it reads back off the workload.
/// The document is read by the ONE reader the add-on write operations read it with
/// ([`super::read_addon_configuration`]), so a document written in YAML states the
/// count exactly as the same document written in JSON does — the form a caller
/// chose is not what decides what the cluster runs, and nothing here reads a
/// document that reader would not.
///
/// The count is whatever that document states, BOUNDED by the most one workload
/// runs ([`MAX_REPLICAS_PER_WORKLOAD`]): an install asking for more replicas than
/// that is REFUSED, because the published document declares that bound as the
/// key's `maximum` and the install is validated against it
/// ([`super::AddonCatalogRecord::configuration_violation`]), so no accepted install
/// reaches this ceiling — it is this STORE's own, because every replica of a
/// workload is a pod the store holds and a document is not what decides how many
/// objects it may be asked for.
#[must_use]
fn installed_replica_count(shipped: u64, configuration_values: Option<&str>) -> u64 {
    let super::AddonConfiguration::Read { document, .. } =
        super::read_addon_configuration(configuration_values)
    else {
        return shipped;
    };
    super::addon_catalog::ADDON_REPLICA_COUNT_KEYS
        .iter()
        .find_map(|key| document.get(*key).and_then(::serde_json::Value::as_u64))
        .unwrap_or(shipped)
        .min(MAX_REPLICAS_PER_WORKLOAD)
}

/// The image an add-on's workload runs: the add-on's repository in the Amazon EKS
/// add-on registry, at the version the add-on is pinned to.
///
/// The registry host is composed by Amazon ECR's own composer of its published
/// spelling, so the reference a pod carries is one that registry reads
/// ([`super::kubernetes_image_pull`]) rather than a host written here. The TAG is
/// the add-on's own version, which is what makes the image a client reads off the
/// workload the version the add-on was pinned to.
#[must_use]
pub fn addon_image(repository: &str, addon_version: &str, region: &str) -> String {
    use ::service_com_amazonaws_ecr_amazonec2containerregistry_v20150921::state as ecr_store;

    format!(
        "{}/eks/{repository}:{addon_version}",
        ecr_store::registry_host(ADDON_REGISTRY_ACCOUNT, region)
    )
}
