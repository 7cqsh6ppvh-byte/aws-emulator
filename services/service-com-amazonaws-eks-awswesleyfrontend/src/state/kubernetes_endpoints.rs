// SPDX-License-Identifier: CC0-1.0

//! The core `v1` ENDPOINTS of one cluster: the addresses behind each of its
//! Services.
//!
//! # The rule this module implements
//!
//! A Service's endpoints are an object of the API in their own right. The
//! Kubernetes API reference says of `Endpoints` that it "is a collection of
//! endpoints that implement the actual service", and the cluster's endpoints
//! controller keeps one such object per Service that SELECTS pods, named after that
//! Service: "route service traffic to pods with label keys and values matching this
//! selector" (`ServiceSpec$selector`), so the object carries the addresses of
//! exactly the pods that selector names. An `EndpointAddress` is "a single IP
//! address of a network endpoint", and the two lists it is reported in are the ones
//! `EndpointSubset` declares — `addresses`, "IP addresses which offer the related
//! ports that are marked as ready", and `notReadyAddresses`, the same "that are not
//! currently marked as ready" — so whether a pod's address is in the first or the
//! second is READ OFF that pod's own readiness ([`PodObject::is_ready`]), the same
//! answer the pod itself and the workload counting its available replicas report.
//!
//! The ports of a subset are the Service's ports with each `targetPort` RESOLVED
//! against the pod the address belongs to: "Number or name of the port to access on
//! the pods targeted by the service ... If this is a string, it will be looked up as
//! a named port in the target Pod's container ports". Two pods that resolve one
//! Service's ports differently are therefore endpoints of two subsets, which is how
//! the controller groups them.
//!
//! A pod is an endpoint only while it is RUNNING somewhere: a pod the cluster has
//! not addressed yet has no address to report, and one that has reached a terminal
//! phase ([`PodObject::has_concluded`]) is not an endpoint at all — its containers
//! have ended, so it offers nothing — which is why a Service whose pods all ended
//! reports an object with no subsets rather than addresses nothing answers at.
//!
//! # What this server publishes, and what it does not
//!
//! Only the endpoints of a Service with a selector are the CONTROLLER's. For a
//! Service that selects nothing the addresses are whatever a client wrote into the
//! object itself, and for the Service a cluster holds for its own API server
//! (`default/kubernetes`) they are written by the API server, out of the address it
//! is reachable at on the cluster's own network — which this emulator's API server,
//! reached at the published endpoint rather than from inside the cluster, does not
//! have. So this server publishes the endpoints it computes and no others: a read of
//! the endpoints of a Service it publishes none for is answered as a read of an
//! object the cluster does not hold.
//!
//! The objects are MATERIALISED like every other clock-owed fact of this plane
//! ([`ClusterObjects::materialize_service_endpoints`]): the controller owed them
//! from the instant the Service was created, and owes the object a new revision
//! whenever the addresses behind it change — whether or not anybody called — so
//! materialising them on a read changes nothing a later caller would not have seen.
//! They live inside their namespace ([`super::kubernetes_objects`]), so deleting the
//! cluster or the namespace takes them with it.

use super::kubernetes_lists::{listed, ListRequest};
use super::kubernetes_metadata::ObjectMetadata;
use super::kubernetes_objects::{
    new_object_uid, ApiRefusal, ClusterObjects, PodObject, CORE_API_VERSION,
};
use super::kubernetes_services::ServiceObject;
use super::*;
use ::std::collections::BTreeSet;

/// The resource an `Endpoints` object is addressed and refused by. It is its own
/// plural, which is why discovery reports `endpoints` as both forms.
pub const ENDPOINTS_RESOURCE: &str = "endpoints";

/// The `kind` of one `Endpoints` object, and of the list a collection read answers.
pub const ENDPOINTS_KIND: &str = "Endpoints";
const ENDPOINTS_LIST_KIND: &str = "EndpointsList";

/// The `targetRef.kind` an endpoint address names: the pod the address belongs to.
const ENDPOINT_TARGET_KIND: &str = "Pod";

/// One `Endpoints` object the cluster's endpoints controller published for a
/// Service.
///
/// The SUBSETS are stored as the controller last wrote them, so every later read
/// reports the same object and the revision it is reported at changes exactly when
/// the addresses behind the Service did.
#[derive(Debug)]
pub struct EndpointsObject {
    pub uid: String,
    /// The instant the Service these endpoints are of was created, which is when the
    /// controller owed the object.
    pub created_at: SystemTime,
    /// The revision of the write that last stored these subsets.
    pub resource_version: u64,
    /// The subsets last published, in the order [`service_subsets`] computes them.
    pub subsets: Vec<::serde_json::Value>,
}

impl EndpointsObject {
    /// This object as a client reads it. The `subsets` member is left out for a
    /// Service nothing stands behind, which is how the API server reports an
    /// `Endpoints` object with no addresses.
    #[must_use]
    fn to_json(&self, namespace: &str, name: &str) -> ::serde_json::Value {
        let mut object = ::serde_json::json!({
            "kind": ENDPOINTS_KIND,
            "apiVersion": CORE_API_VERSION,
            "metadata": ObjectMetadata::default().render(
                name,
                Some(namespace),
                &self.uid,
                self.created_at,
                self.resource_version,
            ),
        });
        if !self.subsets.is_empty() {
            object["subsets"] = ::serde_json::json!(self.subsets);
        }
        object
    }
}

impl ClusterObjects {
    /// `GET /api/v1/namespaces/{namespace}/endpoints/{name}`.
    pub fn endpoints_json(
        &self,
        namespace: &str,
        name: &str,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let endpoints = self
            .namespace(namespace)?
            .endpoints
            .get(name)
            .ok_or_else(|| ApiRefusal::not_found(ENDPOINTS_RESOURCE, name))?;
        Ok(endpoints.to_json(namespace, name))
    }

    /// `GET /api/v1/namespaces/{namespace}/endpoints`: the namespace's `Endpoints`
    /// objects, as the `EndpointsList` a client reads — one chunk of it
    /// ([`super::kubernetes_lists`]).
    pub fn endpoints_list_json(
        &self,
        namespace: &str,
        request: &ListRequest,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let names: Vec<String> = self
            .namespace(namespace)?
            .endpoints
            .keys()
            .cloned()
            .collect();
        Ok(listed(ENDPOINTS_LIST_KIND, &names, request, |name| {
            self.endpoints_json(namespace, name).ok()
        }))
    }

    /// Materialise what the endpoints controller owes this cluster: one `Endpoints`
    /// object per Service that selects pods, carrying the addresses of the pods it
    /// names right now.
    ///
    /// IDEMPOTENT in what a caller sees: an object whose subsets are already the
    /// ones computed here is left exactly as it is — same uid, same revision — so
    /// repeated reads report one object. A Service whose pods have changed gets a
    /// new revision, which is the write the controller made when they did, and a
    /// Service the cluster no longer holds takes its endpoints with it.
    ///
    /// BOUNDED by what the cluster holds rather than by what a caller sends: the
    /// pass walks the namespaces of one cluster
    /// ([`super::kubernetes_objects::MAX_NAMESPACES_PER_CLUSTER`]), the Services of
    /// each ([`super::kubernetes_services::MAX_SERVICES_PER_NAMESPACE`]) and the pods
    /// of each ([`super::kubernetes_objects::MAX_PODS_PER_NAMESPACE`]), every one of
    /// those ceilings enforced at the create that would exceed it.
    pub fn materialize_service_endpoints(&mut self) {
        // The cluster's own revision counter, which every write below is stamped
        // with — read beside the namespaces rather than through them, so a write
        // this pass makes is a write of the same counter every other object of the
        // cluster is stamped by.
        let versions = &self.versions;
        for (namespace, held) in &mut self.namespaces {
            // What the controller would write for each Service that selects pods,
            // computed before anything is written.
            let published: Vec<(String, SystemTime, Vec<::serde_json::Value>)> = held
                .services
                .iter()
                .filter(|(_, service)| !service.selector.is_empty())
                .map(|(name, service)| {
                    (
                        name.clone(),
                        service.created_at,
                        service_subsets(service, namespace, &held.pods),
                    )
                })
                .collect();
            // The endpoints of a Service the namespace no longer holds: the object
            // follows the Service it is the endpoints of.
            let served: BTreeSet<String> = held.services.keys().cloned().collect();
            held.endpoints.retain(|name, _| served.contains(name));
            for (name, created_at, subsets) in published {
                match held.endpoints.get_mut(&name) {
                    // Already the object the controller would write: it is left
                    // exactly as it is, revision and all, so a read reports what
                    // the last change to the Service's pods wrote.
                    Some(endpoints) if endpoints.subsets == subsets => {}
                    Some(endpoints) => {
                        endpoints.subsets = subsets;
                        endpoints.resource_version = versions.next();
                    }
                    None => {
                        held.endpoints.insert(
                            name,
                            EndpointsObject {
                                uid: new_object_uid(),
                                created_at,
                                resource_version: versions.next(),
                                subsets,
                            },
                        );
                    }
                }
            }
        }
    }
}

/// The ports one pod offers for a Service, in the Service's own order: each as the
/// `(name, port, protocol)` an `EndpointPort` reports.
///
/// It is also what GROUPS the pods into subsets: two pods that resolve a Service's
/// ports differently are endpoints of two subsets, which is how the controller holds
/// them.
pub type OfferedPorts = Vec<(Option<String>, i64, String)>;

/// ONE pod standing behind a Service: the address traffic for the Service reaches it
/// at, and which pod that address belongs to.
///
/// It is the projection-free reading of a backend, so each resource that publishes
/// the backends of a Service renders it in its own shape — an `EndpointAddress` of a
/// subset here, an endpoint of a slice in
/// [`super::kubernetes_endpoint_slices`] — off the one set of pods behind that
/// Service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceBackend {
    /// The namespace the pod lives in, which the reference to it names.
    pub namespace: String,
    /// The pod's own name.
    pub pod: String,
    /// The uid the API server minted for that pod.
    pub uid: String,
    /// The private address the cluster's networking plugin gave the pod.
    pub address: String,
    /// The node the pod runs on, and `None` for a pod placed on none.
    pub node_name: Option<String>,
}

/// The backends of a Service that offer ONE set of ports: the group a subset of its
/// `Endpoints` object and a slice of its EndpointSlices each publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceBackends {
    /// The ports every backend of this group offers, in the Service's own order.
    pub ports: OfferedPorts,
    /// The backends whose pods report READY.
    pub ready: Vec<ServiceBackend>,
    /// The backends whose pods do not.
    pub not_ready: Vec<ServiceBackend>,
}

/// The backends behind `service`: the pods of its namespace its selector names,
/// grouped by the ports each of them resolves the Service's own ports to.
///
/// A pod is one of them only while it stands behind the Service: it carries every
/// label the selector names, the cluster has given it an address, and it has not
/// reached a terminal phase. Which list it goes in is its own readiness, and the
/// groups are ordered by the ports they offer so that two reads of one cluster
/// report them in one order.
///
/// The ONE reading of what a Service sends traffic to, which both resources that
/// publish it are computed from ([`service_subsets`] and
/// [`super::kubernetes_endpoint_slices`]), so the two cannot disagree.
#[must_use]
pub(super) fn service_backends(
    service: &ServiceObject,
    namespace: &str,
    pods: &BTreeMap<String, PodObject>,
) -> Vec<ServiceBackends> {
    // The pods behind the Service, by the ports they offer: `BTreeMap` so the
    // groups are reported in a stable order whatever order the pods were created
    // in. Each group holds the ready and the not-ready backends of that port set.
    let mut grouped: BTreeMap<OfferedPorts, (Vec<ServiceBackend>, Vec<ServiceBackend>)> =
        BTreeMap::new();
    for (name, pod) in pods {
        if pod.has_concluded() || !selects(service, pod) {
            continue;
        }
        let Some(address) = pod.address.as_ref() else {
            continue;
        };
        let backend = ServiceBackend {
            namespace: namespace.to_string(),
            pod: name.clone(),
            uid: pod.uid.clone(),
            address: address.address.clone(),
            node_name: pod.node_name.clone(),
        };
        let group = grouped.entry(resolved_ports(service, pod)).or_default();
        if pod.is_ready() {
            group.0.push(backend);
        } else {
            group.1.push(backend);
        }
    }
    grouped
        .into_iter()
        .map(|(ports, (ready, not_ready))| ServiceBackends {
            ports,
            ready,
            not_ready,
        })
        .collect()
}

/// The subsets behind `service`, as the `Endpoints` object of that Service reports
/// them: one per group of backends offering the same ports
/// ([`service_backends`]).
fn service_subsets(
    service: &ServiceObject,
    namespace: &str,
    pods: &BTreeMap<String, PodObject>,
) -> Vec<::serde_json::Value> {
    service_backends(service, namespace, pods)
        .into_iter()
        .map(|group| {
            let ports: Vec<::serde_json::Value> = group
                .ports
                .into_iter()
                .map(|(name, port, protocol)| {
                    let mut reported = ::serde_json::json!({
                        "port": port,
                        "protocol": protocol,
                    });
                    if let Some(name) = name {
                        reported["name"] = ::serde_json::json!(name);
                    }
                    reported
                })
                .collect();
            let mut subset = ::serde_json::Map::new();
            if !group.ready.is_empty() {
                subset.insert(
                    "addresses".to_string(),
                    ::serde_json::json!(endpoint_addresses(&group.ready)),
                );
            }
            if !group.not_ready.is_empty() {
                subset.insert(
                    "notReadyAddresses".to_string(),
                    ::serde_json::json!(endpoint_addresses(&group.not_ready)),
                );
            }
            if !ports.is_empty() {
                subset.insert("ports".to_string(), ::serde_json::json!(ports));
            }
            ::serde_json::Value::Object(subset)
        })
        .collect()
}

/// `backends` as the `EndpointAddress` list of a subset: "a single IP address of a
/// network endpoint" with the reference to the pod it belongs to beside it.
#[must_use]
fn endpoint_addresses(backends: &[ServiceBackend]) -> Vec<::serde_json::Value> {
    backends
        .iter()
        .map(|backend| {
            let mut endpoint = ::serde_json::json!({
                "ip": backend.address,
                "targetRef": {
                    "kind": ENDPOINT_TARGET_KIND,
                    "namespace": backend.namespace,
                    "name": backend.pod,
                    "uid": backend.uid,
                },
            });
            // "Optional: Node hosting this endpoint. This can be used to determine
            // endpoints local to a node": the node the cluster placed the pod on.
            if let Some(node) = backend.node_name.as_deref() {
                endpoint["nodeName"] = ::serde_json::json!(node);
            }
            endpoint
        })
        .collect()
}

/// The addresses of the pods of `pods` that stand behind `service` and report READY — the
/// `addresses` of its subsets, as one list.
///
/// The same reading [`service_subsets`] publishes, answered as the addresses alone: it is
/// what the cluster's DNS answers for a headless Service, which has no address of its own
/// and is resolved to "the IP addresses of the pods that are backing the Service"
/// ([`super::kubernetes_cluster_dns`]), so the endpoints a client reads and the addresses a
/// lookup inside a pod answers cannot disagree.
#[must_use]
pub fn ready_addresses_behind(
    service: &ServiceObject,
    pods: &BTreeMap<String, PodObject>,
) -> Vec<String> {
    pods.values()
        .filter(|_| !service.selector.is_empty())
        .filter(|pod| !pod.has_concluded() && selects(service, pod) && pod.is_ready())
        .filter_map(|pod| pod.address.as_ref())
        .map(|address| address.address.clone())
        .collect()
}

/// Whether `service` selects `pod`: a selector names a pod when the pod carries
/// every one of its labels with the value the selector states, which is what
/// "pods with label keys and values matching this selector" is.
fn selects(service: &ServiceObject, pod: &PodObject) -> bool {
    service
        .selector
        .iter()
        .all(|(key, value)| pod.metadata.labels.get(key) == Some(value))
}

/// The ports `pod` offers for `service`: each of the Service's ports as
/// `(name, port, protocol)`, with the `targetPort` resolved against the pod — a
/// number taken as it is, and a name "looked up as a named port in the target Pod's
/// container ports".
///
/// A port whose `targetPort` names a port the pod declares none of is NOT offered by
/// that pod: there is nothing behind it there, so the pod is an endpoint of the
/// ports it does offer and of no others.
fn resolved_ports(service: &ServiceObject, pod: &PodObject) -> OfferedPorts {
    service
        .ports
        .iter()
        .filter_map(|port| {
            let resolved = match &port.target_port {
                ::serde_json::Value::Number(number) => number.as_i64(),
                ::serde_json::Value::String(named) => named_container_port(pod, named),
                // A Service port with no `targetPort` of its own targets the port
                // number it answers on, which is the default the API server fills
                // in.
                _ => Some(port.port),
            }?;
            Some((port.name.clone(), resolved, port.protocol.clone()))
        })
        .collect()
}

/// The number of the container port `pod` declares under `name`, and `None` for a
/// pod that declares none — `ContainerPort$name` is "if specified, this must be an
/// IANA_SVC_NAME and unique within the pod", so the first declaration of that name
/// is the one a Service resolves to.
fn named_container_port(pod: &PodObject, name: &str) -> Option<i64> {
    pod.spec
        .get("containers")
        .and_then(::serde_json::Value::as_array)
        .map(|containers| containers.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|container| container.get("ports").and_then(::serde_json::Value::as_array))
        .flatten()
        .find(|port| port.get("name").and_then(::serde_json::Value::as_str) == Some(name))
        .and_then(|port| port.get("containerPort").and_then(::serde_json::Value::as_i64))
}
