// SPDX-License-Identifier: CC0-1.0

//! What a name RESOLVES to inside a pod of a cluster, read over the address the cluster
//! itself publishes.
//!
//! The RULE under test: **a pod resolves names through the cluster's own DNS. The kubelet
//! writes the resolver configuration into every container it creates, and for the policy a
//! pod naming none is defaulted to (`dnsPolicy` "ClusterFirst") that configuration names the
//! cluster's DNS Service as the nameserver, the namespace's own search domains
//! (`<namespace>.svc.cluster.local`, `svc.cluster.local`, `cluster.local`) and `ndots:5`,
//! with the pod's own `dnsConfig` merged into it. What that DNS answers is the cluster's own
//! objects: `<service>.<namespace>.svc.cluster.local` is the Service's `clusterIP`, a
//! headless Service resolves to the addresses of the pods behind it, an `ExternalName`
//! Service is an alias of the name it names, and a name of the cluster domain the cluster
//! holds no object for does not exist — so the address a lookup inside a pod answers and the
//! `clusterIP` the API reports for that Service are the same address.**
//!
//! The rows differ along what the rule generalises over: HOW the name is written (fully
//! qualified, bare, with its namespace, written absolute with a trailing dot), WHICH kind of
//! object holds it (a `ClusterIP` Service, the Service the cluster holds for its own API
//! server, an `ExternalName` alias, a headless Service nothing stands behind), which
//! NAMESPACE it lives in, and whether the name resolves at all — beside the pod's own
//! `dnsPolicy`/`dnsConfig`, which is what decides the configuration written into it.
//!
//! The client is the raw, kubeconfig-built one `kubernetes_api.rs` dials with, and the node
//! the pods are scheduled onto is the one `kubernetes_cluster_resources.rs` registers on a
//! node group of the cluster. Every wait is for a CONDITION, re-read until it holds or a
//! generous deadline passes; nothing here measures elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::certificate_authority::REGION;
use crate::kubernetes_api::{dial, ApiAnswer, Kubeconfig};
use crate::kubernetes_cluster_resources::{
    active_nodegroup, instance, published_cluster, register_nodes,
};

/// How long a polled condition is given before the case fails. Generous: the spans these
/// cases wait out are the service's own pod-start and container-run spans, and nothing here
/// measures elapsed time.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often a polled condition is looked at again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The image every pod of this suite runs: a reference no registry this emulator holds
/// answers for, so nothing is decided about the pull and what is under test is what the
/// container's own program resolved.
const IMAGE: &str = "registry.example.com/probe:1";

/// The container every pod of this suite declares.
const CONTAINER: &str = "probe";

/// The namespace the cluster's DNS Service lives in, and the name it carries — the Service
/// every pod's resolver configuration names
/// (`service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_cluster_dns`).
const DNS_SERVICE_PATH: &str = "/api/v1/namespaces/kube-system/services/kube-dns";

/// Which address of the cluster's service block that Service holds, counting the first
/// usable address of the block as 1.
const DNS_SERVICE_ADDRESS_INDEX: usize = 10;

/// Read the pod `pod` of `namespace` back.
async fn read_pod(config: &Kubeconfig, case: &str, namespace: &str, pod: &str) -> ApiAnswer {
    dial(
        config,
        case,
        "GET",
        &format!("/api/v1/namespaces/{namespace}/pods/{pod}"),
        None,
    )
    .await
}

/// Create the pod `pod` in `namespace` with `spec`, and answer what the create reported.
async fn create_pod(
    config: &Kubeconfig,
    case: &str,
    namespace: &str,
    pod: &str,
    spec: Value,
) -> ApiAnswer {
    let created = dial(
        config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{namespace}/pods"),
        Some(&json!({ "metadata": { "name": pod }, "spec": spec })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: the pod {pod:?} must be created, got {created:?}"
    );
    created
}

/// Poll the pod `pod` until it has reached a terminal phase, and answer the last read.
async fn until_concluded(config: &Kubeconfig, case: &str, namespace: &str, pod: &str) -> ApiAnswer {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = read_pod(config, case, namespace, pod).await;
        let phase = read.body["status"]["phase"].clone();
        if phase == json!("Succeeded") || phase == json!("Failed") {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the pod {pod:?} to terminate; the last answer was {read:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Read the log the pod `pod` of `namespace` wrote.
async fn read_log(config: &Kubeconfig, case: &str, namespace: &str, pod: &str) -> String {
    let read = dial(
        config,
        case,
        "GET",
        &format!("/api/v1/namespaces/{namespace}/pods/{pod}/log"),
        None,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the log of {pod:?} must be served, got {read:?}"
    );
    read.text
}

/// A cluster with one node, which is where every pod of this suite runs. The router and the
/// engine come back with the kubeconfig so the caller HOLDS them: the published address is
/// served by this emulator's own listener, which lives as long as they do.
async fn cluster_with_a_node(
    cluster: &str,
    instance_id: &str,
    address: &str,
) -> (
    smithy_server_runtime::MultiServiceRouter,
    std::sync::Arc<engine::InMemoryEngine>,
    Kubeconfig,
) {
    let (router, engine, config) = published_cluster(cluster).await;
    active_nodegroup(&router, cluster, "runners").await;
    register_nodes(
        &engine,
        cluster,
        "runners",
        std::slice::from_ref(&instance(instance_id, "us-west-2a", "t3.medium", address)),
    );
    (router, engine, config)
}

/// The `clusterIP` the API reports for the Service `name` of `namespace`.
async fn cluster_ip(config: &Kubeconfig, case: &str, namespace: &str, name: &str) -> String {
    let read = dial(
        config,
        case,
        "GET",
        &format!("/api/v1/namespaces/{namespace}/services/{name}"),
        None,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the Service {name:?} must be served, got {read:?}"
    );
    read.body["spec"]["clusterIP"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the Service {name:?} holds no clusterIP: {read:?}"))
        .to_string()
}

/// The section of `log` the marker `marker` opens: the lines between it and the next marker.
fn section(case: &str, log: &str, marker: &str) -> String {
    let opened = format!("=== {marker} ===");
    let mut held: Vec<&str> = Vec::new();
    let mut inside = false;
    for line in log.lines() {
        if line == opened {
            inside = true;
            continue;
        }
        if inside && line.starts_with("=== ") {
            break;
        }
        if inside {
            held.push(line);
        }
    }
    assert!(
        inside,
        "case {case:?}: the log carries no {opened:?} section: {log:?}"
    );
    held.join("\n")
}

/// What one lookup of the table must come to.
#[derive(Debug, Clone)]
enum Resolved {
    /// The name resolves, to this address.
    To(String),
    /// The name resolves to nothing, reported under this response code.
    Nothing(&'static str),
}

/// One row: the name a container asks for and what the cluster's DNS must answer.
#[derive(Debug, Clone)]
struct Row {
    case: &'static str,
    /// The section of the log the lookup's own output lands in.
    marker: &'static str,
    /// The name as the container writes it.
    asked: String,
    resolved: Resolved,
}

/// The sentence the lookup pod's script writes for a lookup that exited non-zero, which is
/// how the container's own program reports the status the client answered it with.
const FAILED_SENTENCE: &str = "LOOKUP FAILED";

#[tokio::test]
async fn a_pods_lookup_resolves_the_clusters_services_to_the_address_the_api_reports() {
    let cluster = "cluster-dns-cluster";
    let (router, _engine, config) =
        cluster_with_a_node(cluster, "i-0ddd4444ddd4444dd", "10.0.4.44").await;
    let case = "the cluster's own DNS";

    // The objects the cluster's DNS answers for: a Service with an address, one in another
    // namespace, an alias of the first, and a headless Service nothing stands behind.
    for (namespace, name, spec) in [
        (
            "default",
            "web",
            json!({ "selector": { "app": "web" }, "ports": [{ "port": 80 }] }),
        ),
        (
            "default",
            "lonely",
            json!({
                "clusterIP": "None",
                "selector": { "app": "nothing-here" },
                "ports": [{ "port": 80 }],
            }),
        ),
        (
            "default",
            "alias",
            json!({ "type": "ExternalName", "externalName": "web.default.svc.cluster.local" }),
        ),
        (
            "probe",
            "other",
            json!({ "selector": { "app": "other" }, "ports": [{ "port": 8080 }] }),
        ),
    ] {
        if namespace != "default" {
            let created = dial(
                &config,
                case,
                "POST",
                "/api/v1/namespaces",
                Some(&json!({ "metadata": { "name": namespace } })),
            )
            .await;
            assert!(
                created.status == 201 || created.status == 409,
                "case {case:?}: the namespace {namespace:?} must exist, got {created:?}"
            );
        }
        let created = dial(
            &config,
            case,
            "POST",
            &format!("/api/v1/namespaces/{namespace}/services"),
            Some(&json!({ "metadata": { "name": name }, "spec": spec })),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: the Service {name:?} must be created, got {created:?}"
        );
    }

    let web = cluster_ip(&config, case, "default", "web").await;
    let other = cluster_ip(&config, case, "probe", "other").await;
    let api_server = cluster_ip(&config, case, "default", "kubernetes").await;
    let nameserver = cluster_ip(&config, case, "kube-system", "kube-dns").await;

    // The rows: every one of them is a name a container of the cluster asks for, and the
    // address the API reports for the object that holds it.
    let rows = vec![
        Row {
            case: "a Service by its fully qualified cluster name",
            marker: "FQDN",
            asked: "web.default.svc.cluster.local".to_string(),
            resolved: Resolved::To(web.clone()),
        },
        Row {
            case: "the same Service by its bare name, completed with the pod's search domains",
            marker: "SHORT",
            asked: "web".to_string(),
            resolved: Resolved::To(web.clone()),
        },
        Row {
            case: "a Service of another namespace, named with its namespace",
            marker: "CROSS",
            asked: "other.probe".to_string(),
            resolved: Resolved::To(other.clone()),
        },
        Row {
            case: "the Service the cluster holds for its own API server",
            marker: "APISERVER",
            asked: "kubernetes.default.svc.cluster.local".to_string(),
            resolved: Resolved::To(api_server.clone()),
        },
        Row {
            case: "an ExternalName Service, which is an alias of the name it names",
            marker: "ALIAS",
            asked: "alias".to_string(),
            resolved: Resolved::To(web.clone()),
        },
        Row {
            case: "a headless Service nothing stands behind",
            marker: "HEADLESS",
            asked: "lonely.default.svc.cluster.local".to_string(),
            resolved: Resolved::Nothing("NXDOMAIN"),
        },
        Row {
            case: "a name of the cluster domain the cluster holds no object for",
            marker: "NXD",
            asked: "nothing-here.default.svc.cluster.local".to_string(),
            resolved: Resolved::Nothing("NXDOMAIN"),
        },
        Row {
            case: "a name outside the cluster domain, written absolute",
            marker: "OUTSIDE",
            asked: "www.example.com.".to_string(),
            resolved: Resolved::Nothing("SERVFAIL"),
        },
    ];

    // ONE pod asks every name, the way a client's own probe script does: each lookup writes
    // its block under a marker of its own, and a lookup that exited non-zero says so.
    let script = rows
        .iter()
        .map(|row| {
            format!(
                "echo '=== {} ==='; nslookup {} || echo '{FAILED_SENTENCE}'",
                row.marker, row.asked
            )
        })
        .chain(std::iter::once("echo '=== DONE ==='".to_string()))
        .collect::<Vec<String>>()
        .join("; ");
    let pod = "resolver";
    create_pod(
        &config,
        case,
        "default",
        pod,
        json!({
            "restartPolicy": "Never",
            "containers": [{
                "name": CONTAINER,
                "image": IMAGE,
                "command": ["sh", "-c", script],
            }],
        }),
    )
    .await;

    let concluded = until_concluded(&config, case, "default", pod).await;
    assert_eq!(
        concluded.body["status"]["phase"],
        json!("Succeeded"),
        "case {case:?}: the script ran to the end, so the pod terminated in success, \
         got {concluded:?}"
    );
    assert_eq!(
        concluded.body["status"]["containerStatuses"][0]["state"]["terminated"]["exitCode"],
        json!(0),
        "case {case:?}: the status the script exited with, got {concluded:?}"
    );
    let log = read_log(&config, case, "default", pod).await;

    for row in &rows {
        let Row {
            case,
            marker,
            asked,
            resolved,
        } = row;
        let held = section(case, &log, marker);
        // Every lookup names the server it asked, which is the cluster's DNS Service, and
        // the port it asked it on.
        assert!(
            held.contains(&format!("Server:\t\t{nameserver}")),
            "case {case:?}: the lookup asks the cluster's DNS at {nameserver:?}, got {held:?}"
        );
        assert!(
            held.contains(&format!("Address:\t{nameserver}:53")),
            "case {case:?}: the server's address is written with the port the query went to, \
             got {held:?}"
        );
        match resolved {
            Resolved::To(address) => {
                assert!(
                    held.contains(&format!("Address:\t{address}")),
                    "case {case:?}: expected {asked:?} to resolve to {address:?}, got {held:?}"
                );
                assert!(
                    !held.contains(FAILED_SENTENCE),
                    "case {case:?}: a lookup that resolved exits zero, got {held:?}"
                );
            }
            Resolved::Nothing(code) => {
                assert!(
                    held.contains(&format!(
                        "** server can't find {}: {code}",
                        asked.trim_end_matches('.')
                    )),
                    "case {case:?}: expected {asked:?} to resolve to nothing under {code}, \
                     got {held:?}"
                );
                assert!(
                    held.contains(FAILED_SENTENCE),
                    "case {case:?}: a lookup that resolved nothing exits non-zero, got {held:?}"
                );
            }
        }
    }

    // The address the lookups answered is the one the cluster's DNS Service holds, and that
    // Service sits where Amazon EKS puts it: the tenth address of the cluster's own service
    // block, which is the block DescribeCluster publishes.
    let described = crate::wire::call(
        &router,
        REGION,
        "GET",
        &format!("/clusters/{}", crate::wire::encode_label(cluster)),
        "",
    )
    .await;
    let block = described.body["cluster"]["kubernetesNetworkConfig"]["serviceIpv4Cidr"]
        .as_str()
        .unwrap_or_else(|| panic!("the cluster publishes a service block: {described:?}"))
        .to_string();
    let expected = block
        .parse::<ipnet::IpNet>()
        .unwrap_or_else(|_| panic!("the published block parses: {block:?}"))
        .hosts()
        .nth(DNS_SERVICE_ADDRESS_INDEX - 1)
        .unwrap_or_else(|| panic!("the published block holds that address: {block:?}"))
        .to_string();
    assert_eq!(
        nameserver, expected,
        "the cluster's DNS Service holds address {DNS_SERVICE_ADDRESS_INDEX} of {block:?}"
    );
}

#[tokio::test]
async fn the_kubelet_writes_the_clusters_resolver_configuration_into_every_container() {
    let cluster = "resolver-conf-cluster";
    let (_router, _engine, config) =
        cluster_with_a_node(cluster, "i-0eee5555eee5555ee", "10.0.5.55").await;
    let case = "the resolver configuration";
    let nameserver = cluster_ip(&config, case, "kube-system", "kube-dns").await;

    let probe = dial(
        &config,
        case,
        "POST",
        "/api/v1/namespaces",
        Some(&json!({ "metadata": { "name": "probe" } })),
    )
    .await;
    assert_eq!(
        probe.status, 201,
        "case {case:?}: the namespace must be created, got {probe:?}"
    );

    // The rows differ along what decides the configuration: the pod's namespace, the
    // `dnsPolicy` it was admitted under, and the `dnsConfig` merged into it.
    let rows: Vec<(&str, &str, &str, Value, String)> = vec![
        (
            "a pod of the default namespace, naming no policy at all",
            "default",
            "resolver-default",
            json!({}),
            format!(
                "nameserver {nameserver}\nsearch default.svc.cluster.local svc.cluster.local \
                 cluster.local\noptions ndots:5\n"
            ),
        ),
        (
            "a pod of another namespace, whose first search domain is its own",
            "probe",
            "resolver-probe",
            json!({}),
            format!(
                "nameserver {nameserver}\nsearch probe.svc.cluster.local svc.cluster.local \
                 cluster.local\noptions ndots:5\n"
            ),
        ),
        (
            "a pod that names the policy explicitly",
            "default",
            "resolver-named-policy",
            json!({ "dnsPolicy": "ClusterFirst" }),
            format!(
                "nameserver {nameserver}\nsearch default.svc.cluster.local svc.cluster.local \
                 cluster.local\noptions ndots:5\n"
            ),
        ),
        (
            "a pod whose own dnsConfig is merged into the cluster's",
            "default",
            "resolver-dns-config",
            json!({
                "dnsConfig": {
                    "searches": ["probe.example.internal"],
                    "options": [{ "name": "ndots", "value": "2" }],
                },
            }),
            format!(
                "nameserver {nameserver}\nsearch default.svc.cluster.local svc.cluster.local \
                 cluster.local probe.example.internal\noptions ndots:2\n"
            ),
        ),
        (
            "a pod that ignores the cluster's settings and states its own",
            "default",
            "resolver-policy-none",
            json!({
                "dnsPolicy": "None",
                "dnsConfig": {
                    "nameservers": ["10.9.8.7"],
                    "searches": ["probe.example.internal"],
                },
            }),
            "nameserver 10.9.8.7\nsearch probe.example.internal\noptions ndots:1\n".to_string(),
        ),
        (
            // The published limits a pod's own configuration is held to: at most three
            // nameservers, and an `ndots` between 1 and 15.
            "a pod stating more nameservers and a higher ndots than Kubernetes allows",
            "default",
            "resolver-beyond-the-limits",
            json!({
                "dnsPolicy": "None",
                "dnsConfig": {
                    "nameservers": ["10.9.8.1", "10.9.8.2", "10.9.8.3", "10.9.8.4"],
                    "options": [{ "name": "ndots", "value": "99" }],
                },
            }),
            "nameserver 10.9.8.1\nnameserver 10.9.8.2\nnameserver 10.9.8.3\noptions ndots:15\n"
                .to_string(),
        ),
    ];

    for (case, namespace, pod, spec, expected) in &rows {
        let mut spec = spec.clone();
        spec["restartPolicy"] = json!("Never");
        spec["containers"] = json!([{
            "name": CONTAINER,
            "image": IMAGE,
            // The file the kubelet wrote is read back by the container itself, which is
            // where a client reads one.
            "command": ["sh", "-c", "cat /etc/resolv.conf"],
        }]);
        create_pod(&config, case, namespace, pod, spec).await;
        let concluded = until_concluded(&config, case, namespace, pod).await;
        assert_eq!(
            concluded.body["status"]["phase"],
            json!("Succeeded"),
            "case {case:?}: the container read the file the kubelet wrote, got {concluded:?}"
        );
        let log = read_log(&config, case, namespace, pod).await;
        assert_eq!(
            log, *expected,
            "case {case:?}: expected the configuration the kubelet writes, got {log:?}"
        );
    }
}

#[tokio::test]
async fn the_status_a_container_exits_with_is_the_one_its_lookup_answered() {
    let cluster = "lookup-status-cluster";
    let (_router, _engine, config) =
        cluster_with_a_node(cluster, "i-0fff6666fff6666ff", "10.0.6.66").await;
    let case = "the lookup client's own status";
    let created = dial(
        &config,
        case,
        "POST",
        "/api/v1/namespaces/default/services",
        Some(&json!({
            "metadata": { "name": "web" },
            "spec": { "selector": { "app": "web" }, "ports": [{ "port": 80 }] },
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: the Service must be created, got {created:?}"
    );

    // The rows differ along what the lookup came to, which is the whole of what the
    // container did: a name the cluster holds and one it does not, each asked by the
    // container's own argument vector with no shell between.
    let rows: &[(&str, &str, &str, &str, i64)] = &[
        (
            "a container whose lookup resolved",
            "lookup-resolved",
            "web.default.svc.cluster.local",
            "Succeeded",
            0,
        ),
        (
            "a container whose lookup resolved nothing",
            "lookup-unresolved",
            "nothing-here.default.svc.cluster.local",
            "Failed",
            1,
        ),
    ];

    for (case, pod, asked, phase, status) in rows {
        create_pod(
            &config,
            case,
            "default",
            pod,
            json!({
                "restartPolicy": "Never",
                "containers": [{
                    "name": CONTAINER,
                    "image": IMAGE,
                    "command": ["nslookup", asked],
                }],
            }),
        )
        .await;
        let concluded = until_concluded(&config, case, "default", pod).await;
        assert_eq!(
            concluded.body["status"]["phase"],
            json!(phase),
            "case {case:?}: the phase the lookup's status decides, got {concluded:?}"
        );
        assert_eq!(
            concluded.body["status"]["containerStatuses"][0]["state"]["terminated"]["exitCode"],
            json!(status),
            "case {case:?}: the status the lookup exited with, got {concluded:?}"
        );
    }

    // The Service the cluster's DNS answers at is itself an object a client reads, with the
    // endpoints of the DNS pods the cluster is running behind it.
    let read = dial(&config, case, "GET", DNS_SERVICE_PATH, None).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the cluster's DNS Service must be served, got {read:?}"
    );
    assert_eq!(
        read.body["spec"]["ports"],
        json!([
            { "name": "dns", "protocol": "UDP", "port": 53, "targetPort": 53 },
            { "name": "dns-tcp", "protocol": "TCP", "port": 53, "targetPort": 53 },
        ]),
        "case {case:?}: the ports a cluster's DNS Service answers on, got {read:?}"
    );
}
