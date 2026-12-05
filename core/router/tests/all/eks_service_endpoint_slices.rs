// SPDX-License-Identifier: CC0-1.0

//! The ENDPOINT SLICES behind a cluster's Services: the resource a current client
//! reads a Service's backends through.
//!
//! The RULE under test: **the cluster serves the `discovery.k8s.io/v1` group, and its
//! EndpointSlice controller publishes, for every Service that selects pods, one or
//! more `EndpointSlice` objects labelled `kubernetes.io/service-name=<service>` and
//! owned by that Service — each slice holding the endpoints that offer the SAME ports
//! ("ports is the list of network ports exposed by each endpoint in this slice"), each
//! endpoint carrying the `addresses` of exactly one pod the selector names, the
//! `conditions.ready` that pod's own readiness, the `targetRef` naming that pod and
//! the `nodeName` of the node it runs on, with the Service's ports resolved against
//! that pod (a numeric `targetPort` as it is, a named one "looked up as a named port
//! in the target Pod's container ports"). The resource is listed by the group's
//! discovery document, so a client resolves the type at all; the list honours
//! `labelSelector`, which is how a client asks for the slices of one Service; the
//! slices FOLLOW the pods, so a workload that is scaled changes what they report; a
//! Service nothing stands behind still has one slice, with neither endpoints nor
//! ports; and the slices of a Service the cluster no longer holds are gone with it.**
//!
//! The slices and the `Endpoints` object of one Service are two projections of the
//! same backends, so they cannot disagree: every address one reports, the other
//! reports ([`crate::eks_service_endpoints`] pins the `Endpoints` half).
//!
//! Two crates have to agree for the rule to hold — Amazon EKS serves the cluster's
//! Kubernetes API and places the pods, while Amazon EC2 owns the subnets the nodes sit
//! in and the pool every pod address comes out of (a pod with no address is no
//! endpoint) — so the suite lives here rather than in either of them.
//!
//! The rows differ along what the rule generalises over: how the Service names the
//! port behind it (by number and by name), how many pods stand behind it (two, then
//! one after a scale), whether the pods behind one Service resolve its ports alike (a
//! pod that declares the named port and one that does not, which is two slices of one
//! Service), and whether the Service selects anything at all. Every wait is for a
//! CONDITION, re-read until it holds or a generous deadline passes.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};

use crate::eks_service_endpoints::{
    api_until, default_subnets, k8s, pods, read_until, ApiAnswer, BOOT_STACK_SIZE,
};
use crate::eks_wire::{cluster_body, eks, role_arn};

/// The node group every pod of this suite is placed on.
const NODEGROUP: &str = "slicing";

/// The namespace Kubernetes creates with a cluster, which every object here lives in.
const NAMESPACE: &str = "default";

/// The API group the resource lives in, and the version of it a cluster serves.
const GROUP: &str = "discovery.k8s.io";
const GROUP_VERSION: &str = "discovery.k8s.io/v1";

/// The label every slice the controller publishes carries, which a client selects a
/// Service's slices by.
const SERVICE_NAME_LABEL: &str = "kubernetes.io/service-name";

/// The port the pods behind the Service declare under the name the Service targets.
const NAMED_CONTAINER_PORT: i64 = 9090;

/// The port the Service's other port targets by NUMBER, which no container declares a
/// name for.
const NUMBERED_TARGET_PORT: i64 = 8080;

/// The pod a client creates ITSELF behind the same Service, which declares no port
/// under the name the Service targets.
const UNNAMED_POD: &str = "web-unnamed";

/// The path the slices of the namespace are addressed at.
fn slices_path() -> String {
    format!("/apis/{GROUP_VERSION}/namespaces/{NAMESPACE}/endpointslices")
}

/// The path the slices of ONE Service are addressed at: the collection with the
/// `labelSelector` a client asks for a Service's slices with.
fn service_slices_path(service: &str) -> String {
    format!(
        "{}?labelSelector={SERVICE_NAME_LABEL}%3D{service}",
        slices_path()
    )
}

/// A `ClusterIP` Service selecting `app=<name>`, with one port that targets a
/// container port by NUMBER and one that targets it by NAME.
fn service(name: &str) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": { "name": name },
        "spec": {
            "selector": { "app": name },
            "ports": [
                { "name": "numbered", "port": 80, "targetPort": NUMBERED_TARGET_PORT },
                { "name": "named", "port": 443, "targetPort": "http" },
            ],
        },
    })
}

/// A Deployment whose pods carry `app=<name>` and declare the named container port
/// the Service targets.
///
/// Its container runs a program the emulator PERFORMS under a policy that keeps it
/// running, so its containers report ready — which is what makes each address a ready
/// endpoint of the Service.
fn deployment(name: &str, replicas: u64) -> Value {
    json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": { "name": name },
        "spec": {
            "replicas": replicas,
            "selector": { "matchLabels": { "app": name } },
            "template": {
                "metadata": { "labels": { "app": name } },
                "spec": {
                    "containers": [{
                        "name": "web",
                        "image": "registry.example.com/app:1",
                        "command": ["sh", "-c", "echo serving"],
                        "ports": [{ "name": "http", "containerPort": NAMED_CONTAINER_PORT }],
                    }],
                },
            },
        },
    })
}

/// The slices `listed` carries, each as `(name, the endpoints' `(address, pod)` pairs,
/// the `(port name, port)` pairs it reports)`.
type ReportedSlice = (String, Vec<(String, String)>, Vec<(String, i64)>);

/// The slices of a list answer, in the order the list reports them.
fn reported(listed: &Value) -> Vec<ReportedSlice> {
    listed["items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|slice| {
            let mut endpoints: Vec<(String, String)> = slice["endpoints"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|endpoint| {
                    Some((
                        endpoint["addresses"][0].as_str()?.to_string(),
                        endpoint["targetRef"]["name"].as_str()?.to_string(),
                    ))
                })
                .collect();
            endpoints.sort();
            let mut ports: Vec<(String, i64)> = slice["ports"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|port| Some((port["name"].as_str()?.to_string(), port["port"].as_i64()?)))
                .collect();
            ports.sort();
            (
                slice["metadata"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                endpoints,
                ports,
            )
        })
        .collect()
}

/// Whether every endpoint of every slice `listed` carries reports READY, which is
/// what a client waits for before it sends traffic.
fn all_ready(listed: &Value) -> bool {
    listed["items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .flat_map(|slice| {
            slice["endpoints"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
        })
        .all(|endpoint| endpoint["conditions"]["ready"] == json!(true))
}

/// The `(address, pod name)` pairs the `Endpoints` object of `service` reports as
/// ready, which is the other projection of the same backends.
fn endpoints_addresses(answered: &ApiAnswer) -> Vec<(String, String)> {
    let mut addresses: Vec<(String, String)> = answered.body["subsets"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .flat_map(|subset| {
            subset["addresses"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
        })
        .filter_map(|entry| {
            Some((
                entry["ip"].as_str()?.to_string(),
                entry["targetRef"]["name"].as_str()?.to_string(),
            ))
        })
        .collect();
    addresses.sort();
    addresses
}

#[test]
fn a_services_endpoint_slices_carry_the_pods_it_selects() {
    std::thread::Builder::new()
        .name("eks-service-endpoint-slices".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            let subnets = default_subnets(&router, &runtime);
            let cluster = "endpoint-slices-host";
            // The cluster runs NO workload of its own, so what this suite reads is
            // the slices of the Services it creates here.
            let mut body = cluster_body(cluster, &subnets);
            body["bootstrapSelfManagedAddons"] = json!(false);
            let created = eks(&router, &runtime, "POST", "/clusters", Some(body));
            assert_eq!(
                created.status, 200,
                "setup: the cluster must be created, got {created:?} ({})",
                created.message()
            );
            let active = read_until(
                "the cluster to reach ACTIVE with its API server address published",
                || eks(&router, &runtime, "GET", &format!("/clusters/{cluster}"), None),
                |answer| {
                    answer.body["cluster"]["status"] == json!("ACTIVE")
                        && answer.body["cluster"]["endpoint"].is_string()
                },
            );
            let endpoint = active.body["cluster"]["endpoint"]
                .as_str()
                .expect("the published API server address")
                .to_string();
            let nodegroup = eks(
                &router,
                &runtime,
                "POST",
                &format!("/clusters/{cluster}/node-groups"),
                Some(json!({
                    "nodegroupName": NODEGROUP,
                    "nodeRole": role_arn("eksNodeRole"),
                    "subnets": subnets,
                    "scalingConfig": { "minSize": 1, "maxSize": 1, "desiredSize": 1 },
                })),
            );
            assert_eq!(
                nodegroup.status, 200,
                "setup: the node group must be created, got {nodegroup:?} ({})",
                nodegroup.message()
            );
            read_until(
                "the node group to reach ACTIVE",
                || {
                    eks(
                        &router,
                        &runtime,
                        "GET",
                        &format!("/clusters/{cluster}/node-groups/{NODEGROUP}"),
                        None,
                    )
                },
                |answer| answer.body["nodegroup"]["status"] == json!("ACTIVE"),
            );
            let nodes = api_until(
                &runtime,
                &endpoint,
                "the cluster to report the node its node group launched",
                "/api/v1/nodes",
                |body| {
                    body["items"]
                        .as_array()
                        .is_some_and(|items| items.len() == 1)
                },
            );
            let node_name = nodes["items"][0]["metadata"]["name"]
                .as_str()
                .expect("the node's name")
                .to_string();

            // THE TYPE RESOLVES AT ALL: a client reads the group out of the discovery
            // document beside the core one, and the resource out of the group's own.
            let groups = k8s(&runtime, &endpoint, "the served API groups", "GET", "/apis", None);
            assert_eq!(
                groups.status, 200,
                "the group list must be served, got {groups:?}"
            );
            let group = groups.body["groups"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .find(|entry| entry["name"] == json!(GROUP))
                .cloned()
                .unwrap_or_else(|| panic!("the group list must name {GROUP}, got {groups:?}"));
            assert_eq!(
                group["preferredVersion"]["groupVersion"],
                json!(GROUP_VERSION),
                "the group is served at the version its objects carry, got {group}"
            );
            let resources = k8s(
                &runtime,
                &endpoint,
                "the group's resources",
                "GET",
                &format!("/apis/{GROUP_VERSION}"),
                None,
            );
            assert_eq!(
                resources.status, 200,
                "the group's resource list must be served, got {resources:?}"
            );
            let row = resources.body["resources"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .find(|row| row["name"] == json!("endpointslices"))
                .cloned()
                .unwrap_or_else(|| {
                    panic!("the group must list endpointslices, got {resources:?}")
                });
            assert_eq!(
                (
                    row["kind"].clone(),
                    row["namespaced"].clone(),
                    row["singularName"].clone(),
                ),
                (json!("EndpointSlice"), json!(true), json!("endpointslice")),
                "the row names the kind, the scope and the singular of the resource, got {row}"
            );

            // THE SERVICE AND THE WORKLOAD BEHIND IT.
            let name = "web";
            let service_created = k8s(
                &runtime,
                &endpoint,
                "the Service",
                "POST",
                &format!("/api/v1/namespaces/{NAMESPACE}/services"),
                Some(&service(name)),
            );
            assert_eq!(
                service_created.status, 201,
                "setup: the Service must be created, got {service_created:?}"
            );
            let service_uid = service_created.body["metadata"]["uid"]
                .as_str()
                .expect("the Service's uid")
                .to_string();
            let workload = k8s(
                &runtime,
                &endpoint,
                "the Deployment",
                "POST",
                &format!("/apis/apps/v1/namespaces/{NAMESPACE}/deployments"),
                Some(&deployment(name, 2)),
            );
            assert_eq!(
                workload.status, 201,
                "setup: the Deployment must be created, got {workload:?}"
            );

            // THE SLICES: one slice, carrying both running pods by the address each
            // of them holds, asked for the way a client asks for a Service's slices.
            let listed = api_until(
                &runtime,
                &endpoint,
                "the Service's slices to carry both of its pods, ready",
                &service_slices_path(name),
                |body| {
                    let slices = reported(body);
                    slices.len() == 1 && slices[0].1.len() == 2 && all_ready(body)
                },
            );
            assert_eq!(
                listed["kind"].clone(),
                json!("EndpointSliceList"),
                "a listing is an EndpointSliceList, got {listed}"
            );
            assert_eq!(
                listed["apiVersion"].clone(),
                json!(GROUP_VERSION),
                "the list carries the group version its objects do, got {listed}"
            );
            let slice = listed["items"][0].clone();
            let running = pods(&runtime, &endpoint, "the Deployment's pods", &format!("{name}-"));
            let mut expected: Vec<(String, String)> = running
                .iter()
                .filter(|(_, address, _)| !address.is_empty())
                .map(|(pod, address, _)| (address.clone(), pod.clone()))
                .collect();
            expected.sort();
            assert_eq!(
                reported(&listed)[0].1,
                expected,
                "the slice must carry the address of every pod the selector names, each \
                 naming that pod, got {slice}"
            );
            assert_eq!(
                (
                    slice["kind"].clone(),
                    slice["apiVersion"].clone(),
                    slice["addressType"].clone(),
                    slice["metadata"]["namespace"].clone(),
                ),
                (
                    json!("EndpointSlice"),
                    json!(GROUP_VERSION),
                    json!("IPv4"),
                    json!(NAMESPACE),
                ),
                "the object is an EndpointSlice of the group, carrying the family of the \
                 addresses in it, got {slice}"
            );
            let slice_name = slice["metadata"]["name"]
                .as_str()
                .expect("the slice's name")
                .to_string();
            assert!(
                slice_name.starts_with(&format!("{name}-")) && slice_name.len() > name.len() + 1,
                "a slice is named after the Service with a generated suffix, got {slice_name:?}"
            );
            assert_eq!(
                slice["metadata"]["labels"][SERVICE_NAME_LABEL],
                json!(name),
                "every slice carries the label naming the Service it belongs to, got {slice}"
            );
            assert_eq!(
                (
                    slice["metadata"]["ownerReferences"][0]["kind"].clone(),
                    slice["metadata"]["ownerReferences"][0]["name"].clone(),
                    slice["metadata"]["ownerReferences"][0]["uid"].clone(),
                ),
                (json!("Service"), json!(name), json!(service_uid)),
                "a slice is owned by the Service whose backends it publishes, got {slice}"
            );
            assert!(
                slice["metadata"]["uid"].is_string()
                    && slice["metadata"]["creationTimestamp"].is_string()
                    && slice["metadata"]["resourceVersion"].is_string(),
                "the object carries the members the server owns, got {slice}"
            );
            // EVERY ENDPOINT: ready, naming its pod and the node that pod runs on.
            for entry in slice["endpoints"].as_array().cloned().unwrap_or_default() {
                assert_eq!(
                    (
                        entry["conditions"]["ready"].clone(),
                        entry["conditions"]["serving"].clone(),
                        entry["conditions"]["terminating"].clone(),
                    ),
                    (json!(true), json!(true), json!(false)),
                    "an endpoint of a ready pod reports ready and serving, got {entry}"
                );
                assert_eq!(
                    (
                        entry["targetRef"]["kind"].clone(),
                        entry["targetRef"]["namespace"].clone(),
                        entry["nodeName"].clone(),
                    ),
                    (json!("Pod"), json!(NAMESPACE), json!(node_name)),
                    "an endpoint names the pod it belongs to and the node it runs on, got \
                     {entry}"
                );
            }
            // THE PORTS: the numbered target as it is, and the named one resolved
            // against the container port the pod declares under that name.
            assert_eq!(
                reported(&listed)[0].2,
                vec![
                    ("named".to_string(), NAMED_CONTAINER_PORT),
                    ("numbered".to_string(), NUMBERED_TARGET_PORT),
                ],
                "each port is the Service's with its targetPort resolved against the pod, \
                 got {slice}"
            );
            // THE TWO PROJECTIONS AGREE: the `Endpoints` object of the same Service
            // reports the same addresses.
            let endpoints = k8s(
                &runtime,
                &endpoint,
                "the Service's endpoints",
                "GET",
                &format!("/api/v1/namespaces/{NAMESPACE}/endpoints/{name}"),
                None,
            );
            assert_eq!(
                endpoints_addresses(&endpoints),
                expected,
                "the slices and the Endpoints object publish the same backends, got \
                 {endpoints:?} beside {listed}"
            );

            // ONE OBJECT, READ AGAIN AT ITS OWN ADDRESS: the slice the list named is
            // readable by name, under the same name, uid and revision — materialising
            // what the controller owes changes nothing a later caller sees.
            let read = k8s(
                &runtime,
                &endpoint,
                "the slice at its own address",
                "GET",
                &format!("{}/{slice_name}", slices_path()),
                None,
            );
            assert_eq!(
                read.status, 200,
                "a slice must be readable at its own address, got {read:?}"
            );
            assert_eq!(
                (
                    read.body["metadata"]["name"].clone(),
                    read.body["metadata"]["uid"].clone(),
                    read.body["metadata"]["resourceVersion"].clone(),
                ),
                (
                    slice["metadata"]["name"].clone(),
                    slice["metadata"]["uid"].clone(),
                    slice["metadata"]["resourceVersion"].clone(),
                ),
                "a second read reports the same slice, got {read:?} beside {slice}"
            );

            // A POD THAT RESOLVES THE PORTS DIFFERENTLY IS A SLICE OF ITS OWN: it
            // carries the Service's labels but declares no port under the name the
            // Service targets, so it offers only the numbered one.
            let other = k8s(
                &runtime,
                &endpoint,
                "a pod that declares no named port",
                "POST",
                &format!("/api/v1/namespaces/{NAMESPACE}/pods"),
                Some(&json!({
                    "metadata": { "name": UNNAMED_POD, "labels": { "app": name } },
                    "spec": {
                        "restartPolicy": "Always",
                        "containers": [{
                            "name": "web",
                            "image": "registry.example.com/app:1",
                            "command": ["sh", "-c", "echo serving"],
                        }],
                    },
                })),
            );
            assert_eq!(
                other.status, 201,
                "the pod must be created, got {other:?}"
            );
            let grouped = api_until(
                &runtime,
                &endpoint,
                "the Service's backends to be published as two slices",
                &service_slices_path(name),
                |body| reported(body).len() == 2,
            );
            let groups = reported(&grouped);
            let numbered_only: Vec<&ReportedSlice> = groups
                .iter()
                .filter(|(_, _, ports)| {
                    *ports == vec![("numbered".to_string(), NUMBERED_TARGET_PORT)]
                })
                .collect();
            assert_eq!(
                numbered_only.len(),
                1,
                "the pod that offers only the numbered port is one slice of its own, got \
                 {grouped}"
            );
            assert_eq!(
                numbered_only[0]
                    .1
                    .iter()
                    .map(|(_, pod)| pod.clone())
                    .collect::<Vec<String>>(),
                vec![UNNAMED_POD.to_string()],
                "that slice carries exactly the pod that resolves those ports, got {grouped}"
            );

            // THE SLICES FOLLOW THE PODS: a workload scaled DOWN leaves fewer
            // endpoints behind the same Service.
            let scaled = k8s(
                &runtime,
                &endpoint,
                "the Deployment scaled down",
                "PUT",
                &format!("/apis/apps/v1/namespaces/{NAMESPACE}/deployments/{name}"),
                Some(&deployment(name, 1)),
            );
            assert_eq!(
                scaled.status, 200,
                "the Deployment must be scaled down, got {scaled:?}"
            );
            let after = api_until(
                &runtime,
                &endpoint,
                "the slices to follow the pods the workload is left with",
                &service_slices_path(name),
                |body| {
                    reported(body).iter().any(|(_, endpoints, ports)| {
                        ports.len() == 2 && endpoints.len() == 1
                    })
                },
            );
            let left = pods(&runtime, &endpoint, "the pod it is left with", &format!("{name}-"));
            let remaining: Vec<(String, String)> = left
                .iter()
                .filter(|(pod, address, _)| !address.is_empty() && pod != UNNAMED_POD)
                .map(|(pod, address, _)| (address.clone(), pod.clone()))
                .collect();
            let both_ports = reported(&after)
                .into_iter()
                .find(|(_, _, ports)| ports.len() == 2)
                .expect("the slice of the pods that offer both ports");
            assert_eq!(
                both_ports.1, remaining,
                "the slice must carry the pods the workload still runs, got {after}"
            );

            // A SERVICE NOTHING STANDS BEHIND: one slice, with neither endpoints nor
            // ports, so a client can tell it from a Service the cluster does not hold.
            let lonely = "unselected";
            let created = k8s(
                &runtime,
                &endpoint,
                "a Service whose selector names no pod",
                "POST",
                &format!("/api/v1/namespaces/{NAMESPACE}/services"),
                Some(&service(lonely)),
            );
            assert_eq!(
                created.status, 201,
                "the Service must be created, got {created:?}"
            );
            let empty = api_until(
                &runtime,
                &endpoint,
                "the slice of a Service nothing stands behind",
                &service_slices_path(lonely),
                |body| reported(body).len() == 1,
            );
            let empty_slices = reported(&empty);
            assert_eq!(
                (empty_slices[0].1.clone(), empty_slices[0].2.clone()),
                (Vec::new(), Vec::new()),
                "a Service nothing stands behind has a slice with no endpoints and no \
                 ports, got {empty}"
            );

            // THE SELECTOR DECIDES WHAT THE ANSWER CARRIES: the collection carries the
            // slices of both Services, and a selector naming a Service of neither
            // carries none.
            let all = k8s(
                &runtime,
                &endpoint,
                "every slice of the namespace",
                "GET",
                &slices_path(),
                None,
            );
            assert_eq!(
                all.status, 200,
                "the collection must be served, got {all:?}"
            );
            let mut services: Vec<String> = all.body["items"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|slice| {
                    slice["metadata"]["labels"][SERVICE_NAME_LABEL]
                        .as_str()
                        .map(str::to_string)
                })
                .collect();
            services.sort();
            services.dedup();
            assert_eq!(
                services,
                vec![lonely.to_string(), name.to_string()],
                "the collection carries the slices of every Service that selects pods, got \
                 {:?}",
                all.body
            );
            let none = k8s(
                &runtime,
                &endpoint,
                "a selector naming no Service of the namespace",
                "GET",
                &service_slices_path("no-such-service"),
                None,
            );
            assert_eq!(
                (none.status, reported(&none.body).len()),
                (200, 0),
                "a selector nothing matches answers an empty list, got {none:?}"
            );

            // THE SLICES ARE THE CONTROLLER'S, NOT A CLIENT'S: the collection serves
            // the read verbs its row advertises and refuses a write.
            let written = k8s(
                &runtime,
                &endpoint,
                "a client creating a slice itself",
                "POST",
                &slices_path(),
                Some(&json!({
                    "apiVersion": GROUP_VERSION,
                    "kind": "EndpointSlice",
                    "metadata": { "name": "hand-written" },
                    "addressType": "IPv4",
                    "endpoints": [],
                })),
            );
            assert_eq!(
                written.status, 405,
                "a verb the resource does not serve is refused as one, got {written:?}"
            );

            // THE SLICES FOLLOW THE SERVICE: deleting it takes them away.
            let deleted = k8s(
                &runtime,
                &endpoint,
                "deleting the Service",
                "DELETE",
                &format!("/api/v1/namespaces/{NAMESPACE}/services/{lonely}"),
                None,
            );
            assert_eq!(
                deleted.status, 200,
                "the Service must be deleted, got {deleted:?}"
            );
            let gone = api_until(
                &runtime,
                &endpoint,
                "the slices of a Service the cluster no longer holds to be gone",
                &service_slices_path(lonely),
                |body| reported(body).is_empty(),
            );
            assert!(
                reported(&gone).is_empty(),
                "the slices of a deleted Service are gone with it, got {gone}"
            );
        })
        .expect("spawn the eks-service-endpoint-slices thread")
        .join()
        .expect("the eks-service-endpoint-slices thread");
}
