// SPDX-License-Identifier: CC0-1.0

//! The ENDPOINTS behind a cluster's Services: the addresses of the pods each
//! Service's selector names.
//!
//! The RULE under test: **the cluster's endpoints controller publishes, for every
//! Service that selects pods, an `Endpoints` object named after that Service, whose
//! subsets carry the addresses of exactly the pods the selector names — a pod whose
//! containers report ready among the `addresses` of the subset, and a pod that has
//! reached a terminal phase in neither list, because its containers have ended and
//! it offers nothing — with the Service's ports resolved against the pod each
//! address belongs to (a numeric `targetPort` as it is, a named one "looked up as a
//! named port in the target Pod's container ports"), each address naming the pod it
//! belongs to and the node that pod runs on; the object FOLLOWS those pods, so a
//! workload that is scaled changes what the Service's endpoints report; a Service
//! that selects nothing has an object with no subsets; and the endpoints of a
//! Service the cluster no longer holds are gone with it.**
//!
//! Two crates have to agree for that to hold — Amazon EKS serves the cluster's
//! Kubernetes API, places the pods and allocates the Service addresses, while Amazon
//! EC2 owns the subnets the nodes sit in and the pool every pod address comes out of
//! (a pod with no address is no endpoint) — so the suite lives here rather than in
//! either of them: what a Service's endpoints report is only real in the assembled
//! emulator.
//!
//! The rows differ along what the rule generalises over: how the Service names the
//! port behind it (by number and by name), how many pods stand behind it (several,
//! then fewer after a scale), whether a pod that carries the labels is running or
//! has ended, and whether the Service selects anything at all.
//!
//! The control-plane harness is the test crate's own (`eks_wire`); the Kubernetes
//! half is one HTTP/1.1 exchange on the port the cluster published.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::eks_wire::{cluster_body, ec2, eks, role_arn, Answer};
use crate::query_wire::elements;

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
pub(crate) const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// How often a clock-owed read is looked at again, and how many times in all:
/// nothing inside the emulator sleeps for a due instant, so a condition is polled
/// rather than waited for, with a deadline far above every span this emulator owes.
pub(crate) const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);
/// See [`POLL_INTERVAL`]: 600 looks at 50ms is a 30-second deadline.
pub(crate) const POLLS: usize = 600;

/// The node group every pod of this suite is placed on.
const NODEGROUP: &str = "serving";

/// The namespace Kubernetes creates with a cluster, which every object here lives
/// in.
const NAMESPACE: &str = "default";

/// The port the pods behind the Service declare under the name the Service targets.
const NAMED_CONTAINER_PORT: i64 = 9090;

/// The port the Service's other port targets by NUMBER, which no container of the
/// pod declares a name for.
const NUMBERED_TARGET_PORT: i64 = 8080;

/// One answer from a cluster's published Kubernetes API address.
#[derive(Debug)]
pub(crate) struct ApiAnswer {
    pub(crate) status: u16,
    pub(crate) body: Value,
}

/// One request to that address, the way a kubeconfig-built client makes it: one
/// HTTP/1.1 exchange on the port the cluster published, presenting the ACCOUNT's own
/// credential — the principal that created the cluster.
pub(crate) fn k8s(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    what: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> ApiAnswer {
    let authority = endpoint
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("{what}: expected an https endpoint, got {endpoint:?}"))
        .to_string();
    let (_, port) = authority
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("{what}: the endpoint must carry a port, got {authority:?}"));
    let port: u16 = port
        .parse()
        .unwrap_or_else(|error| panic!("{what}: {port:?} must be a port: {error}"));
    let payload = body.map(Value::to_string).unwrap_or_default();
    runtime.block_on(async move {
        let mut stream = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap_or_else(|error| panic!("{what}: the published address must accept: {error}"));
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n\
             {payload}",
            crate::eks_wire::account_kubernetes_bearer_token(),
            payload.len()
        );
        stream
            .write_all(request.as_bytes())
            .await
            .unwrap_or_else(|error| panic!("{what}: the request must be written: {error}"));
        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .await
            .unwrap_or_else(|error| panic!("{what}: the answer must be read: {error}"));
        let text = String::from_utf8_lossy(&raw).to_string();
        let (head, answered) = text
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("{what}: expected an HTTP answer, got {text:?}"));
        let status: u16 = head
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse().ok())
            .unwrap_or_else(|| panic!("{what}: expected a status line, got {head:?}"));
        ApiAnswer {
            status,
            body: serde_json::from_str(answered).unwrap_or(Value::Null),
        }
    })
}

/// Poll `read` until `holds` answers true, and answer the last read; panic naming
/// `what` when the deadline passes first.
pub(crate) fn read_until(
    what: &str,
    mut read: impl FnMut() -> Answer,
    holds: impl Fn(&Answer) -> bool,
) -> Answer {
    let mut last = read();
    for _ in 0..POLLS {
        if holds(&last) {
            return last;
        }
        std::thread::sleep(POLL_INTERVAL);
        last = read();
    }
    panic!("expected {what}; the last read answered {last:?}");
}

/// Poll the cluster's API server until `holds` answers true of what `path` reports,
/// and answer that document; panic naming `what` when the deadline passes first.
pub(crate) fn api_until(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    what: &str,
    path: &str,
    holds: impl Fn(&Value) -> bool,
) -> Value {
    let mut last = k8s(runtime, endpoint, what, "GET", path, None);
    for _ in 0..POLLS {
        if last.status == 200 && holds(&last.body) {
            return last.body;
        }
        std::thread::sleep(POLL_INTERVAL);
        last = k8s(runtime, endpoint, what, "GET", path, None);
    }
    panic!("expected {what}; the last read answered {last:?}");
}

/// The account's own default subnets, read from EC2 rather than invented.
pub(crate) fn default_subnets(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) -> Vec<String> {
    let defaults = ec2(
        router,
        runtime,
        "DescribeSubnets",
        &[
            ("Filter.1.Name", "default-for-az"),
            ("Filter.1.Value.1", "true"),
        ],
    );
    assert_eq!(
        defaults.status, 200,
        "setup: DescribeSubnets must succeed, got {defaults:?}"
    );
    let available = elements(&defaults.text, "subnetId");
    assert!(
        available.len() >= 2,
        "setup: the account must have default subnets, got {available:?}"
    );
    vec![available[0].clone(), available[1].clone()]
}

/// The path of the `Endpoints` object named `name`.
fn endpoints_path(name: &str) -> String {
    format!("/api/v1/namespaces/{NAMESPACE}/endpoints/{name}")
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
/// Its container runs a program the emulator PERFORMS, so its containers report
/// ready and the pod runs — which is what makes its address an endpoint of the
/// Service rather than an address of a pod that has ended.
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

/// The addresses one subset reports under `member`, each as `(ip, pod name)`.
fn addressed(subset: &Value, member: &str) -> Vec<(String, String)> {
    subset[member]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| {
            Some((
                entry["ip"].as_str()?.to_string(),
                entry["targetRef"]["name"].as_str()?.to_string(),
            ))
        })
        .collect()
}

/// The pods of the namespace whose name begins with `prefix`, each with the address
/// and the phase it reports.
pub(crate) fn pods(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    what: &str,
    prefix: &str,
) -> Vec<(String, String, String)> {
    let listed = k8s(
        runtime,
        endpoint,
        what,
        "GET",
        &format!("/api/v1/namespaces/{NAMESPACE}/pods"),
        None,
    );
    assert_eq!(
        listed.status, 200,
        "{what}: the pod collection must be served, got {listed:?}"
    );
    listed.body["items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|pod| {
            let name = pod["metadata"]["name"].as_str()?.to_string();
            if !name.starts_with(prefix) {
                return None;
            }
            Some((
                name,
                pod["status"]["podIP"].as_str().unwrap_or_default().to_string(),
                pod["status"]["phase"].as_str().unwrap_or_default().to_string(),
            ))
        })
        .collect()
}

#[test]
fn a_services_endpoints_are_the_addresses_of_the_pods_it_selects() {
    std::thread::Builder::new()
        .name("eks-service-endpoints".to_string())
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
            let cluster = "service-endpoints-host";
            // The cluster runs NO workload of its own: Amazon EKS bootstraps the
            // default networking add-ons into a cluster it creates, and what this
            // suite reads is the endpoints of the Services it creates HERE.
            // "If you set this value to False when creating a cluster, the default
            // networking add-ons will not be installed"
            // (`CreateCluster$bootstrapSelfManagedAddons`).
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
            // THE NODE every pod below is placed on, which is the node each endpoint
            // address names.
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

            // THE RESOURCE IS SERVED AT ALL: a client resolves the kind it was asked
            // for against the core resource list before it addresses anything.
            let resources = k8s(&runtime, &endpoint, "the core resources", "GET", "/api/v1", None);
            assert_eq!(
                resources.status, 200,
                "the core resource list must be served, got {resources:?}"
            );
            let row = resources.body["resources"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .find(|row| row["name"] == json!("endpoints"))
                .cloned()
                .unwrap_or_else(|| {
                    panic!("the core resource list must name endpoints, got {resources:?}")
                });
            assert_eq!(
                (row["kind"].clone(), row["namespaced"].clone()),
                (json!("Endpoints"), json!(true)),
                "the endpoints row names the kind and the scope of the resource, got {row:?}"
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

            // THE ENDPOINTS: both running pods, by the address each of them holds.
            let published = api_until(
                &runtime,
                &endpoint,
                "the Service's endpoints to carry both of its pods",
                &endpoints_path(name),
                |body| {
                    body["subsets"]
                        .as_array()
                        .is_some_and(|subsets| {
                            subsets.len() == 1 && addressed(&subsets[0], "addresses").len() == 2
                        })
                },
            );
            assert_eq!(
                (
                    published["kind"].clone(),
                    published["apiVersion"].clone(),
                    published["metadata"]["name"].clone(),
                    published["metadata"]["namespace"].clone(),
                ),
                (
                    json!("Endpoints"),
                    json!("v1"),
                    json!(name),
                    json!(NAMESPACE)
                ),
                "the object is the Endpoints of the Service, named after it, got {published}"
            );
            assert!(
                published["metadata"]["uid"].is_string()
                    && published["metadata"]["creationTimestamp"].is_string()
                    && published["metadata"]["resourceVersion"].is_string(),
                "the object carries the members the server owns, got {published}"
            );
            let running = pods(&runtime, &endpoint, "the Deployment's pods", &format!("{name}-"));
            let mut expected: Vec<(String, String)> = running
                .iter()
                .filter(|(_, address, _)| !address.is_empty())
                .map(|(pod, address, _)| (address.clone(), pod.clone()))
                .collect();
            expected.sort();
            let subset = published["subsets"][0].clone();
            let mut reported = addressed(&subset, "addresses");
            reported.sort();
            assert_eq!(
                reported, expected,
                "the subset must carry the address of every pod the selector names, each \
                 naming that pod, got {subset}"
            );
            assert!(
                subset["notReadyAddresses"].is_null(),
                "no pod behind it is unready, so no unready address is reported, got {subset}"
            );
            // EVERY ADDRESS NAMES THE NODE ITS POD RUNS ON.
            for entry in subset["addresses"].as_array().cloned().unwrap_or_default() {
                assert_eq!(
                    entry["nodeName"],
                    json!(node_name),
                    "an endpoint names the node its pod runs on, got {entry}"
                );
                assert_eq!(
                    entry["targetRef"]["kind"],
                    json!("Pod"),
                    "an endpoint names the pod it belongs to, got {entry}"
                );
            }
            // THE PORTS: the numbered target as it is, and the named one resolved
            // against the container port the pod declares under that name.
            let mut ports: Vec<(String, i64)> = subset["ports"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|port| {
                    Some((
                        port["name"].as_str()?.to_string(),
                        port["port"].as_i64()?,
                    ))
                })
                .collect();
            ports.sort();
            assert_eq!(
                ports,
                vec![
                    ("named".to_string(), NAMED_CONTAINER_PORT),
                    ("numbered".to_string(), NUMBERED_TARGET_PORT),
                ],
                "each port is the Service's with its targetPort resolved against the pod, \
                 got {subset}"
            );

            // THE OBJECT FOLLOWS THE PODS: a workload scaled DOWN leaves fewer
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
                "the Service's endpoints to follow the pods it is left with",
                &endpoints_path(name),
                |body| {
                    body["subsets"]
                        .as_array()
                        .is_some_and(|subsets| {
                            subsets.len() == 1 && addressed(&subsets[0], "addresses").len() == 1
                        })
                },
            );
            let left = pods(&runtime, &endpoint, "the pod it is left with", &format!("{name}-"));
            let remaining: Vec<(String, String)> = left
                .iter()
                .filter(|(_, address, _)| !address.is_empty())
                .map(|(pod, address, _)| (address.clone(), pod.clone()))
                .collect();
            assert_eq!(
                addressed(&after["subsets"][0], "addresses"),
                remaining,
                "the endpoints must be the pods the workload still runs, got {after}"
            );

            // A POD THAT HAS ENDED IS NO ENDPOINT: it carries the Service's labels
            // and holds an address, but its containers have terminated, so it offers
            // nothing. (Its container runs the program its image declares, which no
            // registry of this emulator answers for, so nothing starts it.)
            let ended = k8s(
                &runtime,
                &endpoint,
                "a pod that has ended",
                "POST",
                &format!("/api/v1/namespaces/{NAMESPACE}/pods"),
                Some(&json!({
                    "metadata": { "name": "web-ended", "labels": { "app": name } },
                    "spec": {
                        "restartPolicy": "Never",
                        "containers": [{
                            "name": "web",
                            "image": "registry.example.com/app:1",
                            "ports": [{ "name": "http", "containerPort": NAMED_CONTAINER_PORT }],
                        }],
                    },
                })),
            );
            assert_eq!(
                ended.status, 201,
                "a pod of the namespace must be created, got {ended:?}"
            );
            let concluded = api_until(
                &runtime,
                &endpoint,
                "the pod to reach a terminal phase with an address of its own",
                &format!("/api/v1/namespaces/{NAMESPACE}/pods/web-ended"),
                |body| {
                    body["status"]["podIP"].is_string()
                        && ["Succeeded", "Failed"]
                            .iter()
                            .any(|phase| body["status"]["phase"] == json!(phase))
                },
            );
            let ended_address = concluded["status"]["podIP"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let still = k8s(
                &runtime,
                &endpoint,
                "the endpoints beside a pod that has ended",
                "GET",
                &endpoints_path(name),
                None,
            );
            let listed: Vec<(String, String)> = still.body["subsets"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .flat_map(|subset| {
                    let mut both = addressed(subset, "addresses");
                    both.extend(addressed(subset, "notReadyAddresses"));
                    both
                })
                .collect();
            assert!(
                !listed
                    .iter()
                    .any(|(address, _)| *address == ended_address),
                "a pod that has ended must be in neither list, got {:?} beside {ended_address}",
                still.body
            );

            // A SERVICE THAT SELECTS NOTHING: the object is published, with no
            // subsets, because nothing stands behind it.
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
                "the endpoints of a Service that selects nothing",
                &endpoints_path(lonely),
                |body| body["metadata"]["name"] == json!(lonely),
            );
            assert!(
                empty["subsets"].is_null(),
                "a Service nothing stands behind reports no subsets, got {empty}"
            );

            // THE COLLECTION carries both of them, and a name the cluster publishes
            // no endpoints for is not found.
            let collection = k8s(
                &runtime,
                &endpoint,
                "the endpoints collection",
                "GET",
                &format!("/api/v1/namespaces/{NAMESPACE}/endpoints"),
                None,
            );
            assert_eq!(
                collection.status, 200,
                "the collection must be served, got {collection:?}"
            );
            assert_eq!(
                collection.body["kind"],
                json!("EndpointsList"),
                "a listing is an EndpointsList, got {collection:?}"
            );
            let mut names: Vec<String> = collection.body["items"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|object| object["metadata"]["name"].as_str().map(str::to_string))
                .collect();
            names.sort();
            assert_eq!(
                names,
                vec![lonely.to_string(), name.to_string()],
                "the collection carries the endpoints of every Service that selects pods, \
                 got {collection:?}"
            );
            let unknown = k8s(
                &runtime,
                &endpoint,
                "a name no Service of the namespace carries",
                "GET",
                &endpoints_path("no-such-service"),
                None,
            );
            assert_eq!(
                unknown.status, 404,
                "a name the cluster publishes no endpoints for is not found, got {unknown:?}"
            );

            // THE ENDPOINTS FOLLOW THE SERVICE: deleting it takes them away.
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
            let gone = k8s(
                &runtime,
                &endpoint,
                "the endpoints of a Service the cluster no longer holds",
                "GET",
                &endpoints_path(lonely),
                None,
            );
            assert_eq!(
                gone.status, 404,
                "the endpoints of a deleted Service are gone with it, got {gone:?}"
            );
        })
        .expect("spawn the eks-service-endpoints thread")
        .join()
        .expect("the eks-service-endpoints thread");
}
