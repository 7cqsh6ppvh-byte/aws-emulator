// SPDX-License-Identifier: CC0-1.0

//! The `discovery.k8s.io/v1` ENDPOINT SLICES of one cluster: the backends of each of
//! its Services, as the resource a current client reads them through.
//!
//! # The rule this module implements
//!
//! A Service's backends are published as objects of the API, and `EndpointSlice` is
//! the resource that publishes them: it "represents a subset of the endpoints that
//! implement a service", and the cluster's EndpointSlice controller keeps one or more
//! of them per Service that SELECTS pods — each labelled with the Service it belongs
//! to under [`SERVICE_NAME_LABEL`], which is "the label all EndpointSlices have…
//! `kubernetes.io/service-name`", and owned by that Service. So the slices behind a
//! Service carry exactly the pods its selector names, and a client finds them by
//! selecting on that label.
//!
//! One slice holds the endpoints that offer the SAME ports: `ports` is "the list of
//! network ports exposed by each endpoint in this slice", so two pods that resolve a
//! Service's ports differently belong to two slices — the same grouping the
//! `Endpoints` object of that Service reports as two subsets
//! ([`super::kubernetes_endpoints`]), because both are projections of the one set of
//! pods behind the Service. One reading computes both, so the two resources cannot
//! disagree about which pods a Service sends traffic to.
//!
//! Each endpoint carries what the controller knows about it: `addresses` ("addresses
//! of this endpoint… treated as fungible"), `conditions.ready` — which is "the
//! ready condition of the endpoint", READ OFF the pod's own readiness
//! ([`PodObject::is_ready`]) — `conditions.serving` and `conditions.terminating`
//! beside it, the `targetRef` naming the pod the addresses belong to, and the
//! `nodeName` of the node that pod runs on. The slice's `addressType` is the family
//! those addresses are of, "IPv4" for the addresses this cluster's networking plugin
//! gives its pods ([`super::kubernetes_pod_addressing`]).
//!
//! A pod is an endpoint of a slice under exactly the rule it is an endpoint of the
//! `Endpoints` object under: it has an address, it has not reached a terminal phase,
//! and it carries every label the Service's selector names.
//!
//! # What this server publishes, and what it does not
//!
//! Only the slices of a Service WITH a selector are the controller's — a Service that
//! selects nothing has whatever slices a client wrote itself — so this server
//! publishes the slices it computes and no others, exactly as it publishes the
//! `Endpoints` objects it computes and no others. A Service whose selector names no
//! ready pod at all still has ONE slice, carrying neither endpoints nor ports: the
//! controller publishes a Service's backends whether or not it has any, so a client
//! reading them can tell a Service nothing stands behind from a Service the cluster
//! does not hold.
//!
//! The objects are MATERIALISED like every other clock-owed fact of this plane
//! ([`ClusterObjects::materialize_service_endpoint_slices`]): the controller owed
//! them from the instant the Service was created and owes a slice a new revision
//! whenever the endpoints in it change, whether or not anybody called, so
//! materialising them on a read changes nothing a later caller would not have seen. A
//! slice's NAME is the one the controller generates for it — the Service's name with a
//! suffix, as a generated name is formed — and it is minted once and stored, so every
//! later read of the cluster reports the same slice under the same name.

use super::kubernetes_endpoints::{service_backends, ServiceBackends};
use super::kubernetes_lists::{listed, ListRequest};
use super::kubernetes_metadata::ObjectMetadata;
use super::kubernetes_objects::{new_object_uid, ApiRefusal, ClusterObjects};
use super::kubernetes_services::SERVICE_KIND;
use super::*;

/// The API group the endpoint slices live in.
pub const DISCOVERY_API_GROUP: &str = "discovery.k8s.io";

/// The version of that group this API server serves, which is the one every
/// supported Kubernetes version of Amazon EKS serves.
pub const DISCOVERY_GROUP_VERSION: &str = "v1";

/// `<group>/<version>`, the `apiVersion` every object of the group carries.
pub const DISCOVERY_API_VERSION: &str = "discovery.k8s.io/v1";

/// The `apiVersion` a discovery document itself carries, which is the core one
/// whatever group it describes.
const DISCOVERY_DOCUMENT_API_VERSION: &str = "v1";

/// The resource an `EndpointSlice` is addressed and refused by, and the names
/// discovery reports it under.
pub const ENDPOINT_SLICES_RESOURCE: &str = "endpointslices";
pub const ENDPOINT_SLICE_KIND: &str = "EndpointSlice";
const ENDPOINT_SLICE_LIST_KIND: &str = "EndpointSliceList";
const ENDPOINT_SLICE_SINGULAR: &str = "endpointslice";

/// The label every slice the controller publishes carries: "the label all
/// EndpointSlices have, with the name of the Service they belong to". It is what a
/// client selects a Service's slices by.
pub const SERVICE_NAME_LABEL: &str = "kubernetes.io/service-name";

/// The label naming WHAT publishes a slice, and the value the cluster's own
/// EndpointSlice controller publishes under: "endpointslice.kubernetes.io/managed-by
/// … the controller or entity that manages an EndpointSlice", which lets a client
/// tell a controller's slice from one something else wrote.
const MANAGED_BY_LABEL: &str = "endpointslice.kubernetes.io/managed-by";
const MANAGED_BY_CONTROLLER: &str = "endpointslice-controller.k8s.io";

/// The address family the addresses of a slice are of: `addressType` is "the type of
/// address carried by this EndpointSlice", and the addresses this cluster's
/// networking plugin gives its pods are IPv4 addresses of the node's subnet
/// ([`super::kubernetes_pod_addressing`]).
const ADDRESS_TYPE_IPV4: &str = "IPv4";

/// The `targetRef.kind` an endpoint names: the pod the addresses belong to.
const ENDPOINT_TARGET_KIND: &str = "Pod";

/// How many characters the generated suffix of a slice's name carries.
///
/// A generated name is "a prefix the server appends a random suffix to": the
/// controller names a Service's slices after the Service, and this is the length of
/// the suffix it appends. Taken off the minted object identifier rather than from a
/// source of its own, so one slice has one name for as long as it is held.
const GENERATED_SUFFIX_LENGTH: usize = 5;

/// One `EndpointSlice` the cluster's EndpointSlice controller published for a
/// Service.
///
/// The endpoints and the ports are stored as the controller last wrote them, so every
/// later read reports the same object and the revision it is reported at changes
/// exactly when the endpoints behind the Service did. The PORTS are also what
/// identifies the slice among its Service's: the controller holds the endpoints
/// offering one set of ports in one slice, so a recomputed group is written onto the
/// slice already holding that set.
#[derive(Debug)]
pub struct EndpointSliceObject {
    pub uid: String,
    /// The Service this slice belongs to, which is what its [`SERVICE_NAME_LABEL`]
    /// label reports and what its owner reference names.
    pub service: String,
    /// The instant the Service these endpoints are of was created, which is when the
    /// controller owed the slice.
    pub created_at: SystemTime,
    /// The revision of the write that last stored this slice.
    pub resource_version: u64,
    /// The ports every endpoint of this slice offers, in the Service's own order.
    pub ports: Vec<::serde_json::Value>,
    /// The endpoints themselves, in the order the pods behind the Service are held.
    pub endpoints: Vec<::serde_json::Value>,
}

impl EndpointSliceObject {
    /// This slice as a client reads it.
    ///
    /// `service_uid` is the uid of the Service it belongs to, which its owner
    /// reference names — `None` for a Service the cluster no longer holds, whose
    /// slices this pass has already given up.
    #[must_use]
    fn to_json(
        &self,
        namespace: &str,
        name: &str,
        service_uid: Option<&str>,
    ) -> ::serde_json::Value {
        let metadata = ObjectMetadata {
            labels: [
                (SERVICE_NAME_LABEL.to_string(), self.service.clone()),
                (
                    MANAGED_BY_LABEL.to_string(),
                    MANAGED_BY_CONTROLLER.to_string(),
                ),
            ]
            .into_iter()
            .collect(),
            annotations: BTreeMap::new(),
        };
        let mut metadata = metadata.render(
            name,
            Some(namespace),
            &self.uid,
            self.created_at,
            self.resource_version,
        );
        // "Owner references … tell the control plane which objects depend on
        // others": a slice depends on the Service whose backends it publishes, and
        // the controller that publishes it is the one owner that manages it.
        if let (Some(uid), Some(metadata)) = (service_uid, metadata.as_object_mut()) {
            metadata.insert(
                "ownerReferences".to_string(),
                ::serde_json::json!([{
                    "apiVersion": super::kubernetes_objects::CORE_API_VERSION,
                    "kind": SERVICE_KIND,
                    "name": self.service,
                    "uid": uid,
                    "controller": true,
                    "blockOwnerDeletion": true,
                }]),
            );
        }
        ::serde_json::json!({
            "kind": ENDPOINT_SLICE_KIND,
            "apiVersion": DISCOVERY_API_VERSION,
            "metadata": metadata,
            "addressType": ADDRESS_TYPE_IPV4,
            "endpoints": self.endpoints,
            "ports": self.ports,
        })
    }
}

impl ClusterObjects {
    /// `GET /apis/discovery.k8s.io/v1/namespaces/{namespace}/endpointslices/{name}`.
    pub fn endpoint_slice_json(
        &self,
        namespace: &str,
        name: &str,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let held = self.namespace(namespace)?;
        let slice = held
            .endpoint_slices
            .get(name)
            .ok_or_else(|| ApiRefusal::not_found(ENDPOINT_SLICES_RESOURCE, name))?;
        let service_uid = held
            .services
            .get(&slice.service)
            .map(|service| service.uid.as_str());
        Ok(slice.to_json(namespace, name, service_uid))
    }

    /// `GET /apis/discovery.k8s.io/v1/namespaces/{namespace}/endpointslices`: the
    /// namespace's slices, as the `EndpointSliceList` a client reads — one chunk of
    /// it, holding the slices the request's `labelSelector` asks for
    /// ([`super::kubernetes_lists`]), which is how a client asks for the slices of
    /// ONE Service.
    pub fn endpoint_slice_list_json(
        &self,
        namespace: &str,
        request: &ListRequest,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let names: Vec<String> = self
            .namespace(namespace)?
            .endpoint_slices
            .keys()
            .cloned()
            .collect();
        let mut listing = listed(ENDPOINT_SLICE_LIST_KIND, &names, request, |name| {
            self.endpoint_slice_json(namespace, name).ok()
        });
        // The list of a group's resource carries that group's own `apiVersion`, which
        // is the one every object in it carries.
        listing["apiVersion"] = ::serde_json::json!(DISCOVERY_API_VERSION);
        Ok(listing)
    }

    /// Materialise what the EndpointSlice controller owes this cluster: the slices of
    /// every Service that selects pods, each holding the endpoints that offer one set
    /// of ports.
    ///
    /// IDEMPOTENT in what a caller sees: a slice already holding the endpoints
    /// computed here is left exactly as it is — same name, same uid, same revision —
    /// so repeated reads report one set of slices. A slice whose endpoints have
    /// changed gets a new revision, which is the write the controller made when they
    /// did; a port set no pod offers any more has no slice, because the controller
    /// gives up a slice it has nothing to put in; and a Service the cluster no longer
    /// holds takes its slices with it.
    ///
    /// BOUNDED by what the cluster holds rather than by what a caller sends, exactly
    /// as the `Endpoints` pass beside it is
    /// ([`ClusterObjects::materialize_service_endpoints`]): the namespaces of one
    /// cluster, the Services of each, and the pods of each — so the slices of one
    /// Service are at most the port sets its pods resolve, one per pod at the very
    /// most.
    pub fn materialize_service_endpoint_slices(&mut self) {
        let versions = &self.versions;
        for (namespace, held) in &mut self.namespaces {
            // What the controller would publish for each Service that selects pods,
            // computed before anything is written: the one reading the `Endpoints`
            // objects of this namespace are computed from.
            let published: Vec<(String, SystemTime, Vec<PublishedSlice>)> = held
                .services
                .iter()
                .filter(|(_, service)| !service.selector.is_empty())
                .map(|(name, service)| {
                    (
                        name.clone(),
                        service.created_at,
                        published_slices(&service_backends(service, namespace, &held.pods)),
                    )
                })
                .collect();
            // A slice of a Service the namespace no longer holds goes with it, and so
            // does one whose port set nothing offers any more.
            let served: Vec<(String, Vec<::serde_json::Value>)> = published
                .iter()
                .flat_map(|(name, _, slices)| {
                    slices
                        .iter()
                        .map(|slice| (name.clone(), slice.ports.clone()))
                })
                .collect();
            held.endpoint_slices
                .retain(|_, slice| served.contains(&(slice.service.clone(), slice.ports.clone())));
            for (service, created_at, slices) in published {
                for PublishedSlice { ports, endpoints } in slices {
                    let held_slice = held
                        .endpoint_slices
                        .iter_mut()
                        .find(|(_, slice)| slice.service == service && slice.ports == ports);
                    match held_slice {
                        // Already the slice the controller would publish: left
                        // exactly as it is, revision and all, so a read reports what
                        // the last change to the Service's pods wrote.
                        Some((_, slice)) if slice.endpoints == endpoints => {}
                        Some((_, slice)) => {
                            slice.endpoints = endpoints;
                            slice.resource_version = versions.next();
                        }
                        None => {
                            let uid = new_object_uid();
                            let name = generated_name(&service, &uid);
                            held.endpoint_slices.insert(
                                name,
                                EndpointSliceObject {
                                    uid,
                                    service: service.clone(),
                                    created_at,
                                    resource_version: versions.next(),
                                    ports,
                                    endpoints,
                                },
                            );
                        }
                    }
                }
            }
        }
    }
}

/// What ONE slice the controller publishes holds.
#[derive(Debug)]
struct PublishedSlice {
    /// The ports every endpoint of the slice offers, which is also what identifies
    /// the slice among its Service's.
    ports: Vec<::serde_json::Value>,
    /// The endpoints themselves.
    endpoints: Vec<::serde_json::Value>,
}

/// The slices the controller publishes for the backends `groups` of one Service: one
/// per group of backends offering the same ports.
///
/// A Service the controller has no backend for still has ONE slice, carrying neither
/// endpoints nor ports: the controller publishes a Service's backends whether or not
/// it has any, so a client can tell a Service nothing stands behind from a Service
/// the cluster does not hold at all.
#[must_use]
fn published_slices(groups: &[ServiceBackends]) -> Vec<PublishedSlice> {
    if groups.is_empty() {
        return vec![PublishedSlice {
            ports: Vec::new(),
            endpoints: Vec::new(),
        }];
    }
    groups
        .iter()
        .map(|group| PublishedSlice {
            ports: slice_ports(group),
            endpoints: slice_endpoints(group),
        })
        .collect()
}

/// The name the controller generates for a new slice of `service`: the Service's own
/// name and a suffix taken off the slice's minted identifier, which is the form a
/// generated name takes ("a prefix the server appends a random suffix to").
///
/// Stored with the slice, so the name a client reads a slice under does not change
/// while the slice is held.
#[must_use]
fn generated_name(service: &str, uid: &str) -> String {
    let suffix: String = uid
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(GENERATED_SUFFIX_LENGTH)
        .collect();
    format!("{service}-{suffix}")
}

/// The `ports` of the slice holding `group`: the ports every endpoint of it offers,
/// each as the `EndpointPort` a slice reports — "the name of this port … corresponds
/// to the `Service.ports[].name`", the port number itself and the protocol.
#[must_use]
fn slice_ports(group: &ServiceBackends) -> Vec<::serde_json::Value> {
    group
        .ports
        .iter()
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
        .collect()
}

/// The `endpoints` of the slice holding `group`: one entry per pod behind the
/// Service that offers those ports, with the conditions the controller publishes it
/// under.
///
/// `conditions.ready` is the pod's own readiness; `serving` is "identical to ready
/// except that it is set regardless of the terminating state of endpoints", which for
/// a pod that is not terminating is that same answer; and `terminating` is false,
/// because a pod that has concluded is no endpoint of the Service at all
/// ([`super::kubernetes_endpoints`]).
#[must_use]
fn slice_endpoints(group: &ServiceBackends) -> Vec<::serde_json::Value> {
    group
        .ready
        .iter()
        .map(|backend| (backend, true))
        .chain(group.not_ready.iter().map(|backend| (backend, false)))
        .map(|(backend, ready)| {
            let mut endpoint = ::serde_json::json!({
                "addresses": [backend.address],
                "conditions": {
                    "ready": ready,
                    "serving": ready,
                    "terminating": false,
                },
                "targetRef": {
                    "kind": ENDPOINT_TARGET_KIND,
                    "namespace": backend.namespace,
                    "name": backend.pod,
                    "uid": backend.uid,
                },
            });
            if let Some(node) = backend.node_name.as_deref() {
                endpoint["nodeName"] = ::serde_json::json!(node);
            }
            endpoint
        })
        .collect()
}

/// The `APIGroup` entry of the group in the `APIGroupList` served at `/apis`.
#[must_use]
pub fn api_group_entry() -> ::serde_json::Value {
    ::serde_json::json!({
        "name": DISCOVERY_API_GROUP,
        "versions": [group_version()],
        "preferredVersion": group_version(),
    })
}

/// The `groupVersion`/`version` pair a discovery document names the group's one
/// served version by.
fn group_version() -> ::serde_json::Value {
    ::serde_json::json!({
        "groupVersion": DISCOVERY_API_VERSION,
        "version": DISCOVERY_GROUP_VERSION,
    })
}

/// The `APIGroup` discovery document of the group, which a client reads before it
/// addresses it.
#[must_use]
pub fn api_group_document() -> ::serde_json::Value {
    ::serde_json::json!({
        "kind": "APIGroup",
        "apiVersion": DISCOVERY_DOCUMENT_API_VERSION,
        "name": DISCOVERY_API_GROUP,
        "versions": [group_version()],
        "preferredVersion": group_version(),
    })
}

/// The `APIResourceList` of `discovery.k8s.io/v1`: the resource this server serves in
/// the group and the verbs it serves on it.
///
/// A Kubernetes client resolves the kind it was asked for against THIS document
/// before it addresses anything — a resource the list does not name is one the client
/// reports the server as not having at all — so the list names exactly the resource
/// the routing serves. The slices are the controller's objects rather than a client's,
/// so the verbs are the ones a client READS them with.
#[must_use]
pub fn api_resource_list_document() -> ::serde_json::Value {
    ::serde_json::json!({
        "kind": "APIResourceList",
        "apiVersion": DISCOVERY_DOCUMENT_API_VERSION,
        "groupVersion": DISCOVERY_API_VERSION,
        "resources": [{
            "name": ENDPOINT_SLICES_RESOURCE,
            "singularName": ENDPOINT_SLICE_SINGULAR,
            "namespaced": true,
            "kind": ENDPOINT_SLICE_KIND,
            "verbs": ["get", "list"],
        }],
    })
}
