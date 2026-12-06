// SPDX-License-Identifier: CC0-1.0

//! The core/v1 ResourceQuotas one cluster's API server holds: the limits a
//! namespace is held to, what it reports as used, and the admission that refuses a
//! create those limits do not leave room for.
//!
//! A ResourceQuota is how a namespace of a shared cluster is held to a share of it:
//! a client creates one through the published API server address, the quota
//! controller reports in `status.hard` and `status.used` what the namespace is
//! limited to and what it holds, and the admission plugin refuses a create whose
//! usage would take the namespace past one of those limits. So the resource is
//! SERVED — the discovery document names it, which is what a client resolves the
//! kind against before it sends a manifest — and the limits are ENFORCED, because a
//! quota nothing enforces is a guardrail that silently does not exist.
//!
//! What a quota reports is COUNTED off the objects the namespace holds rather than
//! stored beside them, so two callers read the same usage and a quota created after
//! the objects reports them too. The counting walks the objects of ONE namespace
//! ([`super::kubernetes_objects::NamespaceObject`]), bounded by what that namespace
//! may hold, and the quotas of one namespace are bounded by
//! [`MAX_RESOURCE_QUOTAS_PER_NAMESPACE`] with at most [`MAX_QUOTA_LIMITS`] limits
//! each.

use super::kubernetes_lists::{listed, ListRequest};
use super::kubernetes_metadata::{invalid_member, ObjectMetadata};
use super::kubernetes_objects::{
    deleted_status_json, manifest_name, new_object_uid, qualified_resource, ApiRefusal,
    ClusterObjects, CORE_API_VERSION,
};
use super::kubernetes_resource_versions::admits_write;
use super::*;

/// The resource a ResourceQuota is addressed and refused by.
pub const RESOURCE_QUOTAS_RESOURCE: &str = "resourcequotas";

/// The `kind` a ResourceQuota object carries.
pub const RESOURCE_QUOTA_KIND: &str = "ResourceQuota";

/// How many ResourceQuotas one namespace holds.
///
/// CHOSEN, not published: Kubernetes puts no limit on how many quotas a namespace
/// holds, and every one of them is consulted by every create addressed at that
/// namespace, so the store needs a bound of its own. It is far above the handful a
/// namespace of this emulator is driven with.
pub const MAX_RESOURCE_QUOTAS_PER_NAMESPACE: usize = 16;

/// How many limits ONE quota states.
///
/// CHOSEN, not published: `spec.hard` is an open map, and every entry of it is a
/// usage this server counts off the namespace on every create, so the map is held
/// to a length before anything is stored. It is far above the handful of compute
/// and object limits a quota of this emulator is driven with.
pub const MAX_QUOTA_LIMITS: usize = 32;

/// The compute resources a quota limits, in the two forms Kubernetes limits each of
/// them in — the requests a pod's containers ask for and the limits they declare.
///
/// SOURCE: the resource names the quota documentation lists for compute resources
/// ("limits.cpu", "limits.memory", "limits.ephemeral-storage", "requests.cpu",
/// "requests.memory", "requests.ephemeral-storage", with "cpu" and "memory" as the
/// older spellings of the two request limits).
const COMPUTE_RESOURCES: [&str; 3] = ["cpu", "memory", "ephemeral-storage"];

/// The member of a container's `resources` each form of a compute limit is counted
/// off.
const REQUESTS_PREFIX: &str = "requests.";
/// See [`REQUESTS_PREFIX`].
const LIMITS_PREFIX: &str = "limits.";

/// The prefix the object-count form of a quota limit carries: "count/<resource>" (or
/// "count/<resource>.<group>" outside the core group).
const COUNT_PREFIX: &str = "count/";

/// One ResourceQuota: the limits a client stated for a namespace.
///
/// What the namespace USES is not held here: it is counted off the objects the
/// namespace holds whenever the quota is reported or consulted
/// ([`ClusterObjects::quota_usage`]), so a quota never reports a usage the objects
/// do not back.
#[derive(Debug)]
pub struct ResourceQuotaObject {
    pub uid: String,
    pub created_at: SystemTime,
    /// The revision the write that last stored this quota was stamped with, which a
    /// client hands back to update it ([`super::kubernetes_resource_versions`]).
    pub resource_version: u64,
    /// The labels and annotations the manifest carried.
    pub metadata: ObjectMetadata,
    /// `spec.hard`: the limit each named resource is held to, as the quantity the
    /// manifest stated it in.
    pub hard: BTreeMap<String, Quantity>,
}

impl ResourceQuotaObject {
    /// This quota as the object a client reads: the limits it was created with, and
    /// the `status` the quota controller reports — `hard`, the limits in force, and
    /// `used`, what the namespace holds against each of them.
    #[must_use]
    fn to_json(
        &self,
        namespace: &str,
        name: &str,
        used: &BTreeMap<String, Quantity>,
    ) -> ::serde_json::Value {
        let rendered = |limits: &BTreeMap<String, Quantity>| -> ::serde_json::Value {
            ::serde_json::Value::Object(
                limits
                    .iter()
                    .map(|(resource, quantity)| {
                        (resource.clone(), ::serde_json::json!(quantity.rendered()))
                    })
                    .collect(),
            )
        };
        ::serde_json::json!({
            "kind": RESOURCE_QUOTA_KIND,
            "apiVersion": CORE_API_VERSION,
            "metadata": self.metadata.render(
                name,
                Some(namespace),
                &self.uid,
                self.created_at,
                self.resource_version,
            ),
            "spec": { "hard": rendered(&self.hard) },
            "status": { "hard": rendered(&self.hard), "used": rendered(used) },
        })
    }
}

impl ClusterObjects {
    /// `POST /api/v1/namespaces/{namespace}/resourcequotas`: store the quota the
    /// manifest states and answer it as the object that was stored, with the usage
    /// the namespace already holds against it.
    pub fn create_resource_quota(
        &mut self,
        namespace: &str,
        manifest: &::serde_json::Value,
        now: SystemTime,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let name = manifest_name(manifest, RESOURCE_QUOTA_KIND)?;
        let hard = stated_limits(&name, manifest)?;
        let metadata = ObjectMetadata::from_manifest(RESOURCE_QUOTA_KIND, &name, manifest)?;
        // A quota is itself an object a quota can limit the count of, so the create
        // is admitted against the quotas already in force.
        self.admit_into_quotas(
            namespace,
            RESOURCE_QUOTAS_RESOURCE,
            None,
            &name,
            &object_usage(RESOURCE_QUOTAS_RESOURCE, ""),
        )?;
        let resource_version = self.versions.next();
        let held = self.namespace_for_create(namespace, RESOURCE_QUOTAS_RESOURCE, &name)?;
        if held.resource_quotas.contains_key(&name) {
            return Err(ApiRefusal::already_exists(RESOURCE_QUOTAS_RESOURCE, &name));
        }
        if held.resource_quotas.len() >= MAX_RESOURCE_QUOTAS_PER_NAMESPACE {
            return Err(ApiRefusal::too_many(
                RESOURCE_QUOTAS_RESOURCE,
                MAX_RESOURCE_QUOTAS_PER_NAMESPACE,
            ));
        }
        held.resource_quotas.insert(
            name.clone(),
            ResourceQuotaObject {
                uid: new_object_uid(),
                created_at: now,
                resource_version,
                metadata,
                hard,
            },
        );
        self.resource_quota_json(namespace, &name)
    }

    /// `PUT /api/v1/namespaces/{namespace}/resourcequotas/{name}`: replace the
    /// limits the quota states, keeping the identity the create minted for it.
    ///
    /// A manifest carrying a `metadata.resourceVersion` asks for the write to be
    /// made only while the object still stands at that revision
    /// ([`super::kubernetes_resource_versions`]), so one carrying a revision the
    /// object has moved on from is refused and the stored quota is left as it was.
    pub fn replace_resource_quota(
        &mut self,
        namespace: &str,
        name: &str,
        manifest: &::serde_json::Value,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let named = manifest_name(manifest, RESOURCE_QUOTA_KIND)?;
        if named != name {
            return Err(ApiRefusal::bad_request(format!(
                "the name of the object ({named}) does not match the name on the URL ({name})"
            )));
        }
        let hard = stated_limits(name, manifest)?;
        let metadata = ObjectMetadata::from_manifest(RESOURCE_QUOTA_KIND, name, manifest)?;
        let held = self
            .namespaces
            .get_mut(namespace)
            .ok_or_else(|| ApiRefusal::not_found("namespaces", namespace))?;
        let quota = held
            .resource_quotas
            .get_mut(name)
            .ok_or_else(|| ApiRefusal::not_found(RESOURCE_QUOTAS_RESOURCE, name))?;
        admits_write(
            RESOURCE_QUOTAS_RESOURCE,
            // The core group, which a refusal names no group for.
            None,
            name,
            quota.resource_version,
            manifest,
        )?;
        let resource_version = self.versions.next();
        quota.resource_version = resource_version;
        quota.metadata = metadata;
        quota.hard = hard;
        self.resource_quota_json(namespace, name)
    }

    /// `GET /api/v1/namespaces/{namespace}/resourcequotas/{name}`.
    pub fn resource_quota_json(
        &self,
        namespace: &str,
        name: &str,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let quota = self
            .namespace(namespace)?
            .resource_quotas
            .get(name)
            .ok_or_else(|| ApiRefusal::not_found(RESOURCE_QUOTAS_RESOURCE, name))?;
        let used = self.quota_usage(namespace, quota.hard.keys());
        Ok(quota.to_json(namespace, name, &used))
    }

    /// `GET /api/v1/namespaces/{namespace}/resourcequotas`: the namespace's quotas,
    /// as the `ResourceQuotaList` a client reads — one chunk of it
    /// ([`super::kubernetes_lists`]).
    pub fn resource_quota_list_json(
        &self,
        namespace: &str,
        request: &ListRequest,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let names: Vec<String> = self
            .namespace(namespace)?
            .resource_quotas
            .keys()
            .cloned()
            .collect();
        Ok(listed("ResourceQuotaList", &names, request, |name| {
            self.resource_quota_json(namespace, name).ok()
        }))
    }

    /// `DELETE /api/v1/namespaces/{namespace}/resourcequotas/{name}`: give the quota
    /// up, answered with the `Status` a delete is answered with. What the namespace
    /// holds is not touched: a quota that is gone limits nothing from then on.
    pub fn delete_resource_quota(
        &mut self,
        namespace: &str,
        name: &str,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let held = self
            .namespaces
            .get_mut(namespace)
            .ok_or_else(|| ApiRefusal::not_found("namespaces", namespace))?;
        held.resource_quotas
            .remove(name)
            .ok_or_else(|| ApiRefusal::not_found(RESOURCE_QUOTAS_RESOURCE, name))?;
        Ok(deleted_status_json(RESOURCE_QUOTAS_RESOURCE, name, None))
    }

    /// What the namespace USES against each of the `limits` named: counted off the
    /// objects it holds, never stored.
    ///
    /// Reading only, like every other count this plane reports.
    #[must_use]
    pub(super) fn quota_usage<'limit>(
        &self,
        namespace: &str,
        limits: impl Iterator<Item = &'limit String>,
    ) -> BTreeMap<String, Quantity> {
        let mut used = BTreeMap::new();
        for limit in limits {
            used.insert(limit.clone(), self.used_against(namespace, limit));
        }
        used
    }

    /// What the namespace holds against ONE limit: the count of the objects of the
    /// resource an object-count limit names, or the compute usage of the pods it
    /// holds.
    #[must_use]
    fn used_against(&self, namespace: &str, limit: &str) -> Quantity {
        match QuotaLimit::of(limit) {
            QuotaLimit::Objects {
                resource,
                api_group,
            } => Quantity::count(self.held_object_count(namespace, resource, api_group)),
            QuotaLimit::Compute { member, resource } => {
                let Some(held) = self.namespaces.get(namespace) else {
                    return Quantity::ZERO;
                };
                let mut total = Quantity::ZERO;
                for pod in held.pods.values() {
                    if !pod.holds_quota() {
                        continue;
                    }
                    total = total.sum(&pod_compute_usage(&pod.spec, member, resource));
                }
                total
            }
            QuotaLimit::Unknown => Quantity::ZERO,
        }
    }

    /// How many objects of one resource the namespace holds, for the object-count
    /// form of a quota limit.
    ///
    /// A resource this API server does not hold holds nothing, which is what a limit
    /// naming it reports as used — the count comes from the objects of this store and
    /// is never invented.
    #[must_use]
    fn held_object_count(&self, namespace: &str, resource: &str, api_group: &str) -> usize {
        let Some(held) = self.namespaces.get(namespace) else {
            return 0;
        };
        match (api_group, resource) {
            // A pod that has concluded is charged to no quota, exactly as a pod of
            // it is counted for every other limit ([`PodObject::holds_quota`]).
            ("", "pods") => held.pods.values().filter(|pod| pod.holds_quota()).count(),
            ("", "services") => held.services.len(),
            ("", "configmaps") => held.config_maps.len(),
            ("", "serviceaccounts") => held.service_accounts.len(),
            ("", "resourcequotas") => held.resource_quotas.len(),
            // The claims on persistent storage the namespace holds, which is the
            // object-count limit a quota on storage names
            // ([`super::kubernetes_persistent_volumes`]).
            (
                "",
                super::kubernetes_persistent_volumes::PERSISTENT_VOLUME_CLAIMS_RESOURCE,
            ) => held.persistent_volume_claims.len(),
            (super::kubernetes_workloads::APPS_API_GROUP, resource) => {
                match super::kubernetes_workloads::WorkloadResource::from_segment(resource) {
                    Some(workload) => held
                        .workloads
                        .keys()
                        .filter(|(held, _)| *held == workload)
                        .count(),
                    None => 0,
                }
            }
            (super::kubernetes_rbac::RBAC_API_GROUP, resource) => {
                match super::kubernetes_rbac::RbacResource::from_segment(resource) {
                    Some(rbac) if rbac.is_namespaced() => {
                        held.rbac.keys().filter(|(held, _)| *held == rbac).count()
                    }
                    _ => 0,
                }
            }
            (
                super::kubernetes_autoscaling::AUTOSCALING_API_GROUP,
                super::kubernetes_autoscaling::HORIZONTAL_POD_AUTOSCALERS_RESOURCE,
            ) => held.autoscalers.len(),
            _ => 0,
        }
    }

    /// `Ok(())` when every quota in force in `namespace` leaves room for the object
    /// being created, else the `Status` the quota admission refuses that create with.
    ///
    /// `resource`, `api_group` and `name` are what the create addresses, and `usage`
    /// what the object would add to the namespace — one entry per usage it charges,
    /// keyed the way a quota's own limits are read ([`QuotaLimit`]). The refusal
    /// names the quota that denied it and, for each limit that left no room, what was
    /// requested, what is used and what the limit is — the sentence the quota
    /// admission plugin refuses a create with.
    ///
    /// Reading only: nothing is reserved or spent here. A namespace holding no quota
    /// admits everything, which is why this costs nothing where no quota is in force.
    pub(super) fn admit_into_quotas(
        &self,
        namespace: &str,
        resource: &str,
        api_group: Option<&str>,
        name: &str,
        usage: &BTreeMap<QuotaLimit, Quantity>,
    ) -> Result<(), ApiRefusal> {
        let Some(held) = self.namespaces.get(namespace) else {
            return Ok(());
        };
        if held.resource_quotas.is_empty() {
            return Ok(());
        }
        for (quota_name, quota) in &held.resource_quotas {
            // The limits this create charges against, and what it would add to each:
            // a limit the object charges nothing against cannot be exceeded by it,
            // which is why a quota on one resource never refuses a create of another.
            let mut exceeded: Vec<(String, Quantity, Quantity, Quantity)> = Vec::new();
            for (limit, hard) in &quota.hard {
                let Some(requested) = usage.get(&QuotaLimit::of(limit)) else {
                    continue;
                };
                let used = self.used_against(namespace, limit);
                if used.sum(requested).exceeds(hard) {
                    exceeded.push((limit.clone(), *requested, used, *hard));
                }
            }
            if exceeded.is_empty() {
                continue;
            }
            return Err(ApiRefusal::forbidden(
                format!(
                    "{resource} \"{name}\" is forbidden: exceeded quota: {quota_name}, \
                     requested: {}, used: {}, limited: {}",
                    stated(&exceeded, |(_, requested, _, _)| *requested),
                    stated(&exceeded, |(_, _, used, _)| *used),
                    stated(&exceeded, |(_, _, _, hard)| *hard),
                ),
                Some((qualified_resource(resource, api_group), name.to_string())),
            ));
        }
        Ok(())
    }
}

/// One list of a refusal's quantities, as the quota admission writes one:
/// `<resource>=<quantity>` per exceeded limit, in the order the limits are named.
fn stated(
    exceeded: &[(String, Quantity, Quantity, Quantity)],
    of: impl Fn(&(String, Quantity, Quantity, Quantity)) -> Quantity,
) -> String {
    exceeded
        .iter()
        .map(|entry| format!("{}={}", entry.0, of(entry).rendered()))
        .collect::<Vec<String>>()
        .join(",")
}

/// The usage one object of `resource` in `api_group` charges against the quotas of
/// its namespace: one of that resource, under the key an object-count limit naming
/// it is read as.
#[must_use]
pub(super) fn object_usage(
    resource: &'static str,
    api_group: &'static str,
) -> BTreeMap<QuotaLimit, Quantity> {
    [(
        QuotaLimit::Objects {
            resource,
            api_group,
        },
        Quantity::count(1),
    )]
    .into_iter()
    .collect()
}

/// The usage one POD charges: one pod, and the compute resources its containers ask
/// for and declare — each under both the key the limit is named by.
#[must_use]
pub(super) fn pod_usage(spec: &::serde_json::Value) -> BTreeMap<QuotaLimit, Quantity> {
    let mut usage = object_usage("pods", "");
    for resource in COMPUTE_RESOURCES {
        for member in [ComputeMember::Requests, ComputeMember::Limits] {
            let charged = pod_compute_usage(spec, member, resource);
            if charged.is_zero() {
                continue;
            }
            usage.insert(QuotaLimit::Compute { member, resource }, charged);
        }
    }
    usage
}

/// Which member of a container's `resources` a compute limit is counted off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ComputeMember {
    Requests,
    Limits,
}

impl ComputeMember {
    /// The member of `Container.resources` this is.
    #[must_use]
    fn member(self) -> &'static str {
        match self {
            Self::Requests => "requests",
            Self::Limits => "limits",
        }
    }
}

/// What ONE limit of a quota is about, as its resource name is read.
///
/// The ONE reading of a limit's name, so the usage a quota REPORTS and the usage the
/// admission CHARGES against it cannot be read differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum QuotaLimit {
    /// How many objects of one resource the namespace may hold: `count/<resource>`,
    /// and the older spellings Kubernetes defines for a few core resources
    /// (`pods`, `services`, `configmaps`, `resourcequotas`).
    Objects {
        resource: &'static str,
        api_group: &'static str,
    },
    /// How much of one compute resource the namespace's pods may ask for or declare.
    Compute {
        member: ComputeMember,
        resource: &'static str,
    },
    /// A limit this server counts nothing against: a resource it does not hold, or a
    /// name no quota resource is spelled as.
    Unknown,
}

impl QuotaLimit {
    /// What the limit named `limit` is about.
    ///
    /// The object-count forms are read first, because `pods` is a count of objects
    /// and `requests.cpu` is a compute usage; a name neither form spells is
    /// [`Self::Unknown`], which nothing is charged against and which reports a usage
    /// of none.
    #[must_use]
    pub fn of(limit: &str) -> Self {
        let counted = limit.strip_prefix(COUNT_PREFIX).unwrap_or(limit);
        // `<resource>.<group>` outside the core group, `<resource>` inside it: the
        // group is the whole of the name after the first separator, since a group
        // name carries separators of its own.
        let (resource, api_group) = match counted.split_once('.') {
            Some((resource, api_group)) => (resource, api_group),
            None => (counted, ""),
        };
        if let Some(objects) = object_limit(resource, api_group) {
            return objects;
        }
        for (prefix, member) in [
            (REQUESTS_PREFIX, ComputeMember::Requests),
            (LIMITS_PREFIX, ComputeMember::Limits),
        ] {
            if let Some(resource) = limit.strip_prefix(prefix) {
                if let Some(resource) = compute_resource(resource) {
                    return Self::Compute { member, resource };
                }
            }
        }
        // "cpu" and "memory" are the older spellings of the two request limits, as
        // the quota documentation states them.
        match compute_resource(limit) {
            Some(resource) => Self::Compute {
                member: ComputeMember::Requests,
                resource,
            },
            None => Self::Unknown,
        }
    }
}

/// The object-count limit `resource` in `api_group` names, and `None` for a name
/// that is no object count of this server.
///
/// The names are the resources this API server holds in a namespace, read as the
/// static strings the limit is keyed by — so one spelling of a resource is one key,
/// whichever form the limit was written in.
fn object_limit(resource: &str, api_group: &str) -> Option<QuotaLimit> {
    const CORE_RESOURCES: [&str; 5] = [
        "pods",
        "services",
        "configmaps",
        "serviceaccounts",
        "resourcequotas",
    ];
    let (resource, api_group): (&'static str, &'static str) = match api_group {
        "" => (*CORE_RESOURCES.iter().find(|held| **held == resource)?, ""),
        super::kubernetes_workloads::APPS_API_GROUP => (
            super::kubernetes_workloads::WorkloadResource::from_segment(resource)?.resource(),
            super::kubernetes_workloads::APPS_API_GROUP,
        ),
        super::kubernetes_rbac::RBAC_API_GROUP => {
            let rbac = super::kubernetes_rbac::RbacResource::from_segment(resource)?;
            if !rbac.is_namespaced() {
                return None;
            }
            (rbac.resource(), super::kubernetes_rbac::RBAC_API_GROUP)
        }
        super::kubernetes_autoscaling::AUTOSCALING_API_GROUP
            if resource == super::kubernetes_autoscaling::HORIZONTAL_POD_AUTOSCALERS_RESOURCE =>
        {
            (
                super::kubernetes_autoscaling::HORIZONTAL_POD_AUTOSCALERS_RESOURCE,
                super::kubernetes_autoscaling::AUTOSCALING_API_GROUP,
            )
        }
        _ => return None,
    };
    Some(QuotaLimit::Objects {
        resource,
        api_group,
    })
}

/// The compute resource `named` is, as the static string a limit of it is keyed by,
/// and `None` for a resource name that is not one of them.
fn compute_resource(named: &str) -> Option<&'static str> {
    COMPUTE_RESOURCES
        .into_iter()
        .find(|resource| *resource == named)
}

/// What one pod asks for or declares of one compute resource, as the quota counts it:
/// the sum over its containers, and at least the most any single init container asks
/// for — "the highest of any particular resource request or limit defined on all init
/// containers … and the sum of all app containers", which is what a pod is charged.
#[must_use]
fn pod_compute_usage(
    spec: &::serde_json::Value,
    member: ComputeMember,
    resource: &str,
) -> Quantity {
    let declared = |containers: &str| -> Vec<Quantity> {
        spec.get(containers)
            .and_then(::serde_json::Value::as_array)
            .map(|containers| containers.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|container| {
                container
                    .get("resources")
                    .and_then(|resources| resources.get(member.member()))
                    .and_then(|stated| stated.get(resource))
                    .and_then(::serde_json::Value::as_str)
                    .and_then(Quantity::parse)
                    .unwrap_or(Quantity::ZERO)
            })
            .collect()
    };
    let containers = declared("containers")
        .iter()
        .fold(Quantity::ZERO, |total, declared| total.sum(declared));
    let initialising = declared("initContainers")
        .into_iter()
        .fold(Quantity::ZERO, |most, declared| {
            if declared.exceeds(&most) {
                declared
            } else {
                most
            }
        });
    if initialising.exceeds(&containers) {
        initialising
    } else {
        containers
    }
}

/// The `spec.hard` map a quota manifest states, as the object will hold it.
///
/// A value that is not a Kubernetes quantity is a limit nothing can be held to, so
/// the manifest is refused rather than stored with that entry dropped — a client
/// that reads the quota back finds every limit it sent.
fn stated_limits(
    name: &str,
    manifest: &::serde_json::Value,
) -> Result<BTreeMap<String, Quantity>, ApiRefusal> {
    let stated = manifest
        .get("spec")
        .and_then(|spec| spec.get("hard"))
        .filter(|hard| !hard.is_null());
    let Some(stated) = stated else {
        return Ok(BTreeMap::new());
    };
    let stated = stated.as_object().ok_or_else(|| {
        invalid_member(
            RESOURCE_QUOTA_KIND,
            name,
            "spec.hard",
            "must be a map of resource names to quantities",
        )
    })?;
    if stated.len() > MAX_QUOTA_LIMITS {
        return Err(ApiRefusal::invalid(format!(
            "{RESOURCE_QUOTA_KIND} \"{name}\" is invalid: spec.hard: Too many: {}: must have at \
             most {MAX_QUOTA_LIMITS} items",
            stated.len()
        )));
    }
    let mut limits = BTreeMap::new();
    for (resource, value) in stated {
        // A quantity travels as a string or, for a whole number, as that number:
        // both are the same quantity, and a value in any other shape is none.
        let quantity = match value {
            ::serde_json::Value::String(text) => Quantity::parse(text),
            ::serde_json::Value::Number(number) => number.as_i64().map(Quantity::count_signed),
            _ => None,
        };
        let quantity = quantity.ok_or_else(|| {
            invalid_member(
                RESOURCE_QUOTA_KIND,
                name,
                &format!("spec.hard[{resource}]"),
                "must be a quantity",
            )
        })?;
        limits.insert(resource.clone(), quantity);
    }
    Ok(limits)
}

/// One Kubernetes QUANTITY, as the number of thousandths of its unit — the precision
/// the smallest suffix Kubernetes writes a compute quantity in ("m", a milli-unit)
/// needs, so `100m` of CPU and `128Mi` of memory are held in one representation and
/// can be added and compared.
///
/// The FORM it was written in travels with it, because a quantity reads back in the
/// form it was stated in: a sum of binary quantities is reported with a binary
/// suffix (`700Mi`) and a sum of decimal ones with a decimal suffix (`300m`), which
/// is what a client reads off a quota's `used`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quantity {
    /// The value, in thousandths of the resource's unit.
    milli: i128,
    /// Whether the quantity was written with one of the binary suffixes.
    binary: bool,
}

/// The suffixes a quantity is written with, and the factor each multiplies the
/// number by.
///
/// SOURCE: the quantity grammar apimachinery states — the binary suffixes `Ki`
/// through `Ei`, the decimal suffixes `n` through `E`, and the decimal exponent
/// `e<n>`/`E<n>` read separately below.
const BINARY_SUFFIXES: [&str; 6] = ["Ki", "Mi", "Gi", "Ti", "Pi", "Ei"];
/// See [`BINARY_SUFFIXES`].
const DECIMAL_SUFFIXES: [&str; 6] = ["k", "M", "G", "T", "P", "E"];
/// The suffixes smaller than the unit, and the power of ten each divides by.
const FRACTIONAL_SUFFIXES: [(&str, u32); 3] = [("m", 3), ("u", 6), ("n", 9)];

impl Quantity {
    /// No quantity at all, which is what a resource nothing asks for is used for.
    pub const ZERO: Self = Self {
        milli: 0,
        binary: false,
    };

    /// A count of objects as a quantity, which is how an object-count limit is
    /// compared with what the namespace holds.
    #[must_use]
    pub fn count(objects: usize) -> Self {
        Self {
            milli: i128::try_from(objects).unwrap_or(i128::MAX / 1000) * 1000,
            binary: false,
        }
    }

    /// The same, for a whole number a manifest stated as a JSON number.
    #[must_use]
    fn count_signed(value: i64) -> Self {
        Self {
            milli: i128::from(value) * 1000,
            binary: false,
        }
    }

    /// The quantity `text` states, and `None` for text that is no Kubernetes
    /// quantity: an empty value, a number this representation cannot hold, or a
    /// suffix the grammar does not have.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let digits = text
            .find(|character: char| !matches!(character, '0'..='9' | '.' | '+' | '-'))
            .unwrap_or(text.len());
        let (number, suffix) = text.split_at(digits);
        let (sign, number) = match number.strip_prefix('-') {
            Some(number) => (-1i128, number),
            None => (1i128, number.strip_prefix('+').unwrap_or(number)),
        };
        if number.is_empty() {
            return None;
        }
        let (whole, fraction) = match number.split_once('.') {
            Some((whole, fraction)) => (whole, fraction),
            None => (number, ""),
        };
        if fraction.contains('.') || whole.contains(['+', '-']) || fraction.contains(['+', '-']) {
            return None;
        }
        // The digits as ONE integer, with the fraction's length remembered: the value
        // is that integer divided by ten to that power, so nothing is read through a
        // floating-point number.
        let mut mantissa: i128 = 0;
        for character in whole.chars().chain(fraction.chars()) {
            let digit = i128::from(character.to_digit(10)?);
            mantissa = mantissa.checked_mul(10)?.checked_add(digit)?;
        }
        let divisor = 10i128.checked_pow(u32::try_from(fraction.len()).ok()?)?;
        let (multiplier, divides_by, binary) = factor(suffix)?;
        let milli = sign
            .checked_mul(mantissa)?
            .checked_mul(1000)?
            .checked_mul(multiplier)?
            .checked_div(divisor.checked_mul(divides_by)?)?;
        Some(Self { milli, binary })
    }

    /// This quantity plus `other`, in the form the first quantity that states one was
    /// written in — a sum of binary quantities is a binary quantity.
    #[must_use]
    pub fn sum(&self, other: &Self) -> Self {
        Self {
            milli: self.milli.saturating_add(other.milli),
            binary: self.binary || other.binary,
        }
    }

    /// Whether this quantity is MORE than `limit`, which is what takes a create past
    /// a quota: a usage equal to the limit is within it.
    #[must_use]
    pub fn exceeds(&self, limit: &Self) -> bool {
        self.milli > limit.milli
    }

    /// Whether this is no quantity at all.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.milli == 0
    }

    /// This quantity in thousandths of its unit, which is what a RATIO of two
    /// quantities is taken over ([`super::kubernetes_autoscaling`] divides a
    /// measured usage by the one an autoscaler is targeting).
    #[must_use]
    pub fn milli_units(&self) -> i128 {
        self.milli
    }

    /// This quantity shared equally over `over` things, which is what the AVERAGE of
    /// a collection of quantities is — the form it was written in travels with it,
    /// like a sum's.
    ///
    /// An average over nothing is no quantity at all, since there is nothing to
    /// share it over — which is also what keeps the division total.
    #[must_use]
    pub fn averaged(&self, over: usize) -> Self {
        let shared = i128::try_from(over)
            .ok()
            .filter(|over| *over > 0)
            .and_then(|over| self.milli.checked_div(over));
        match shared {
            Some(milli) => Self {
                milli,
                binary: self.binary,
            },
            None => Self::ZERO,
        }
    }

    /// This quantity as a WHOLE PERCENTAGE of `whole`, and `None` when `whole` is no
    /// quantity a share can be taken of — nothing is a share of nothing, and a
    /// quantity below none is no whole either.
    ///
    /// Truncated rather than rounded, the way a utilisation is computed from a usage
    /// and a request. Total: the division cannot be reached with a divisor of none,
    /// and a numerator below none is no share.
    #[must_use]
    pub fn percentage_of(&self, whole: &Self) -> Option<i64> {
        if whole.milli <= 0 {
            return None;
        }
        let share = self.milli.max(0).saturating_mul(100).checked_div(whole.milli)?;
        i64::try_from(share).ok()
    }

    /// This quantity as a client reads it: the canonical form Kubernetes writes a
    /// quantity in — the largest suffix of its own form that still leaves a whole
    /// number, and the milli-unit suffix for a value that is not a whole one.
    #[must_use]
    pub fn rendered(&self) -> String {
        if self.milli % 1000 != 0 {
            return format!("{}m", self.milli);
        }
        let units = self.milli / 1000;
        if units == 0 {
            return "0".to_string();
        }
        let (step, suffixes): (i128, [&str; 6]) = if self.binary {
            (1024, BINARY_SUFFIXES)
        } else {
            (1000, DECIMAL_SUFFIXES)
        };
        let mut scaled = units;
        let mut written = String::new();
        for suffix in suffixes {
            if scaled % step != 0 {
                break;
            }
            scaled /= step;
            written = suffix.to_string();
        }
        format!("{scaled}{written}")
    }
}

/// The `(multiplier, divisor, binary)` one quantity suffix states, and `None` for a
/// suffix the grammar does not have.
fn factor(suffix: &str) -> Option<(i128, i128, bool)> {
    if suffix.is_empty() {
        return Some((1, 1, false));
    }
    if let Some(index) = BINARY_SUFFIXES.iter().position(|held| *held == suffix) {
        return Some((1024i128.checked_pow(u32::try_from(index).ok()? + 1)?, 1, true));
    }
    if let Some(index) = DECIMAL_SUFFIXES.iter().position(|held| *held == suffix) {
        return Some((
            1000i128.checked_pow(u32::try_from(index).ok()? + 1)?,
            1,
            false,
        ));
    }
    if let Some((_, power)) = FRACTIONAL_SUFFIXES
        .into_iter()
        .find(|(held, _)| *held == suffix)
    {
        return Some((1, 10i128.checked_pow(power)?, false));
    }
    // The decimal exponent: `e<n>` or `E<n>`, which multiplies by ten to that power
    // — or divides by it for a negative one.
    let exponent = suffix.strip_prefix('e').or_else(|| suffix.strip_prefix('E'))?;
    let (negative, digits) = match exponent.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, exponent.strip_prefix('+').unwrap_or(exponent)),
    };
    let power = u32::try_from(digits.parse::<u64>().ok()?).ok()?;
    let scale = 10i128.checked_pow(power)?;
    if negative {
        Some((1, scale, false))
    } else {
        Some((scale, 1, false))
    }
}
