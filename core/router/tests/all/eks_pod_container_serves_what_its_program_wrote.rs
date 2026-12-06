// SPDX-License-Identifier: CC0-1.0

//! A pod whose container's program runs a web SERVER: the server answers at the pod's own
//! address, out of the documents that program wrote.
//!
//! The RULE under test: **a container whose declared program runs a web server in the
//! foreground is running that server, and the server answers at the pod's address on the port it
//! listens on. `PodStatus$podIP` is "an IP address allocated to the pod. Routable at least
//! within the cluster" — on Amazon EKS a secondary private address of its node's own elastic
//! network interface, which is the address a load balancer registers as an `ip` target of a
//! Kubernetes workload — so a request to that `address:port` is answered by the documents the
//! container's own program wrote in the directory the server serves: the file the path names,
//! the directory's own index document for a request for a directory holding one, and the status
//! a static server answers for a path its document root holds nothing at. A port no server of
//! the pod listens on is answered by nothing at all, and so is every port of a pod whose
//! program started no server. The server is the pod's: giving the pod up stops it, so the
//! address it answered at answers nothing afterwards.**
//!
//! Three crates have to agree for that to hold — Amazon EKS serves the cluster's Kubernetes API,
//! schedules the pod and runs its containers, Amazon EC2 owns the subnets and the node interface
//! the pod's address is taken on, and the register the answer is read back through is the one
//! every workload of this emulator publishes in — so the suite lives here rather than in any one
//! of them.
//!
//! The rows differ along what the rule generalises over: WHICH server of the catalog the program
//! runs (the small server's own invocation, the same applet through the multi-call binary, an
//! interpreter's own HTTP server module, and the full server under the foreground command its
//! image declares), the PORT it listens on and the DIRECTORY it serves, what the program wrote
//! there (a page at the root, a second document beside it, and nothing at all), and a program
//! that starts no server.
//!
//! Every wait is for a CONDITION, re-read until it holds or a generous deadline passes; nothing
//! here measures elapsed time.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_pod_servers::ServedAddresses;
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::eks_wire::{cluster_body, ec2, eks, iam, role_arn, Answer};
use crate::query_wire::elements;

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// How often a clock-owed read is looked at again, and how many times in all: nothing inside the
/// emulator sleeps for a due instant, so a condition is polled rather than waited for, with a
/// deadline far above every span this emulator owes.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);
/// See [`POLL_INTERVAL`]: 600 looks at 50ms is a 30-second deadline.
const POLLS: usize = 600;

/// The AWS-managed policy AWS documents for an Amazon EKS node role.
const WORKER_NODE_POLICY: &str = "arn:aws:iam::aws:policy/AmazonEKSWorkerNodePolicy";

/// The image every pod of this suite runs: a reference no registry this emulator holds answers
/// for, so nothing is decided about the pull and what is under test is what the container's own
/// program did.
const IMAGE: &str = "registry.example.com/serving:1";

/// The node group the cluster of this suite runs its pods on.
const NODEGROUP: &str = "servers";

/// One answer from a cluster's published Kubernetes API address.
#[derive(Debug)]
struct ApiAnswer {
    status: u16,
    body: Value,
}

/// One request to that address, the way a kubeconfig-built client makes it: one HTTP/1.1
/// exchange on the port the cluster published, presenting the ACCOUNT's own credential — the
/// principal that created the cluster.
fn k8s(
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
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or_else(|| panic!("{what}: expected a status line, got {head:?}"));
        ApiAnswer {
            status,
            body: serde_json::from_str(answered).unwrap_or(Value::Null),
        }
    })
}

/// Poll `read` until `holds` answers true, and answer the last read; panic naming `what` when the
/// deadline passes first.
fn read_until(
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

/// The account's own default subnets, read from EC2 rather than invented.
fn default_subnets(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) -> Vec<String> {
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

/// Create the node role the cluster's node group runs under.
fn node_role(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "ec2.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }]
    })
    .to_string();
    let created = iam(
        router,
        runtime,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    );
    assert_eq!(
        created.status, 200,
        "setup: the node role {name:?} must be created, got {created:?}"
    );
    let attached = iam(
        router,
        runtime,
        "AttachRolePolicy",
        &[("RoleName", name), ("PolicyArn", WORKER_NODE_POLICY)],
    );
    assert_eq!(
        attached.status, 200,
        "setup: {WORKER_NODE_POLICY} must attach to {name:?}, got {attached:?}"
    );
    role_arn(name)
}

/// Create the cluster `name` with one node group running under `role`, wait for the node group to
/// be ACTIVE and for the cluster's API server to report its node, and answer the address the
/// cluster published.
fn cluster_with_a_node(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    name: &str,
    role: &str,
    subnets: &[String],
) -> String {
    let created = eks(
        router,
        runtime,
        "POST",
        "/clusters",
        Some(cluster_body(name, subnets)),
    );
    assert_eq!(
        created.status, 200,
        "setup: the cluster {name:?} must be created, got {created:?} ({})",
        created.message()
    );
    let active = read_until(
        "the cluster to reach ACTIVE with its API server address published",
        || eks(router, runtime, "GET", &format!("/clusters/{name}"), None),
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
        router,
        runtime,
        "POST",
        &format!("/clusters/{name}/node-groups"),
        Some(json!({
            "nodegroupName": NODEGROUP,
            "nodeRole": role,
            "subnets": subnets,
            "scalingConfig": { "minSize": 1, "maxSize": 1, "desiredSize": 1 },
        })),
    );
    assert_eq!(
        nodegroup.status, 200,
        "setup: the node group of {name:?} must be created, got {nodegroup:?} ({})",
        nodegroup.message()
    );
    read_until(
        "the node group to reach ACTIVE",
        || {
            eks(
                router,
                runtime,
                "GET",
                &format!("/clusters/{name}/node-groups/{NODEGROUP}"),
                None,
            )
        },
        |answer| answer.body["nodegroup"]["status"] == json!("ACTIVE"),
    );
    for _ in 0..POLLS {
        let nodes = k8s(
            runtime,
            &endpoint,
            "the cluster's nodes",
            "GET",
            "/api/v1/nodes",
            None,
        );
        if nodes.body["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
        {
            return endpoint;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    panic!("setup: the cluster {name:?} must report the node its node group launched");
}

/// What one row expects of the server its pod's container runs.
struct Served {
    /// The port the server listens on, which is the port of the pod's address it answers at.
    port: i32,
    /// What it answers for each path asked of it: the status, and the body where it serves one.
    answers: &'static [(&'static str, u16, &'static str)],
    /// Whether the server answers out of documents this emulator HOLDS — false for one over a
    /// directory the container's program wrote nothing in, whose documents came with the image.
    holds_what_it_serves: bool,
}

/// One row: the pod, the program its container declares, and what must answer at its address.
struct Row {
    case: &'static str,
    pod: &'static str,
    /// `spec.containers[0].command`.
    command: &'static [&'static str],
    /// The server it runs, and `None` for a program that starts none.
    served: Option<Served>,
}

/// The rows. The server invocations are written out of the catalog of static web servers this
/// workspace holds (`service_common::static_web_servers`), whose ports and document roots are
/// each server's shipped configuration's own.
const ROWS: &[Row] = &[
    Row {
        case: "the small server over the page its program wrote",
        pod: "serves-applet",
        command: &[
            "sh",
            "-c",
            "mkdir -p /www && printf '%s\\n' 'the applet page' > /www/index.html && \
             exec httpd -f -p 8080 -h /www",
        ],
        served: Some(Served {
            port: 8080,
            answers: &[
                // The directory's own index document answers a request for the directory.
                ("/", 200, "the applet page\n"),
                ("/index.html", 200, "the applet page\n"),
                // A path the document root holds nothing at.
                ("/absent.html", 404, ""),
            ],
            holds_what_it_serves: true,
        }),
    },
    Row {
        case: "the same applet through the multi-call binary, with a second document beside the \
               page",
        pod: "serves-multi-call",
        command: &[
            "sh",
            "-c",
            "mkdir -p /srv/site && printf '%s\\n' 'the site page' > /srv/site/index.html && \
             printf '%s\\n' 'ok' > /srv/site/status.txt && \
             exec busybox httpd -f -p 80 -h /srv/site",
        ],
        served: Some(Served {
            port: 80,
            answers: &[
                ("/", 200, "the site page\n"),
                ("/status.txt", 200, "ok\n"),
                ("/deeper/page.html", 404, ""),
            ],
            holds_what_it_serves: true,
        }),
    },
    Row {
        case: "an interpreter's own HTTP server module on the port and directory it names",
        pod: "serves-module",
        command: &[
            "sh",
            "-c",
            "mkdir -p /pages && printf '%s\\n' 'the module page' > /pages/index.html && \
             exec python3 -m http.server 8000 --directory /pages",
        ],
        served: Some(Served {
            port: 8000,
            answers: &[("/", 200, "the module page\n"), ("/other", 404, "")],
            holds_what_it_serves: true,
        }),
    },
    Row {
        case: "the full server under the foreground command its image declares, over a document \
               root its container wrote nothing in",
        pod: "serves-foreground",
        command: &["httpd-foreground"],
        served: Some(Served {
            // The port the server's own shipped configuration listens on, which the invocation
            // names none of its own.
            port: 80,
            answers: &[("/", 404, "")],
            holds_what_it_serves: false,
        }),
    },
    Row {
        case: "a program that starts no server at all",
        pod: "serves-nothing",
        command: &["sh", "-c", "echo done"],
        served: None,
    },
];

/// A port no server of any row listens on, which nothing answers at.
const UNSERVED_PORT: i32 = 9099;

/// The manifest `row` is created from.
fn manifest(row: &Row) -> Value {
    json!({
        "metadata": { "name": row.pod },
        "spec": {
            "restartPolicy": "Always",
            "containers": [{
                "name": "web",
                "image": IMAGE,
                "command": row.command,
            }],
        },
    })
}

/// The pod `pod` read back, polled until it holds the address its node's plugin owes it and its
/// containers have been reported on.
fn addressed_pod(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    case: &str,
    pod: &str,
) -> ApiAnswer {
    for _ in 0..POLLS {
        let read = k8s(
            runtime,
            endpoint,
            case,
            "GET",
            &format!("/api/v1/namespaces/default/pods/{pod}"),
            None,
        );
        let settled = read.body["status"]["podIP"].is_string()
            && read.body["status"]["containerStatuses"][0]["state"]["waiting"] == Value::Null;
        if settled {
            return read;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    panic!("case {case:?}: expected the pod {pod:?} to be addressed and its containers reported");
}

#[test]
fn a_pods_container_serves_what_its_program_wrote_at_the_pods_own_address() {
    std::thread::Builder::new()
        .name("eks-pod-serves".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let addresses = ServedAddresses::of(&*engine)
                .expect("the shared engine vends the register of served addresses");
            let mut router = build_router(Arc::clone(&engine));
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            let subnets = default_subnets(&router, &runtime);
            let role = node_role(&router, &runtime, "eksPodServerNodeRole");
            let endpoint =
                cluster_with_a_node(&router, &runtime, "pod-servers", &role, &subnets);

            for row in ROWS {
                let Row {
                    case, pod, served, ..
                } = row;
                let created = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "POST",
                    "/api/v1/namespaces/default/pods",
                    Some(&manifest(row)),
                );
                assert_eq!(
                    created.status, 201,
                    "case {case:?}: the pod must be created, got {created:?}"
                );
                let read = addressed_pod(&runtime, &endpoint, case, pod);
                let address = read.body["status"]["podIP"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: the pod must report an address, got {read:?}")
                    })
                    .to_string();

                let Some(served) = served else {
                    // A program that started no server leaves nothing listening at the pod's
                    // address, on the ports the rows above serve or on any other.
                    for port in [80, 8080, 8000, UNSERVED_PORT] {
                        let answered = addresses.serve(&address, port, "GET", "/");
                        assert!(
                            answered.is_none(),
                            "case {case:?}: nothing listens at {address}:{port}, got \
                             {answered:?}"
                        );
                    }
                    continue;
                };

                for (path, status, body) in served.answers {
                    let answered = addresses
                        .serve(&address, served.port, "GET", path)
                        .unwrap_or_else(|| {
                            panic!(
                                "case {case:?}: the pod's server must answer {path:?} at \
                                 {address}:{}",
                                served.port
                            )
                        });
                    assert_eq!(
                        answered.status, *status,
                        "case {case:?}: expected {status} for {path:?}, got {answered:?}"
                    );
                    let served_body = String::from_utf8_lossy(&answered.body).to_string();
                    assert_eq!(
                        served_body, *body,
                        "case {case:?}: expected {body:?} for {path:?}, got {served_body:?}"
                    );
                }
                let (_, holds) = addresses
                    .served(&address, served.port, "GET", "/")
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: the pod's server must answer its root")
                    });
                assert_eq!(
                    holds, served.holds_what_it_serves,
                    "case {case:?}: expected the server to report holding what it serves = {}, \
                     got {holds}",
                    served.holds_what_it_serves
                );
                // A port no server of this pod listens on is answered by nothing.
                let unserved = addresses.serve(&address, UNSERVED_PORT, "GET", "/");
                assert!(
                    unserved.is_none(),
                    "case {case:?}: nothing listens at {address}:{UNSERVED_PORT}, got \
                     {unserved:?}"
                );

                // The server is the POD's: giving the pod up stops it, so its address answers
                // nothing afterwards.
                let deleted = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "DELETE",
                    &format!("/api/v1/namespaces/default/pods/{pod}"),
                    None,
                );
                assert_eq!(
                    deleted.status, 200,
                    "case {case:?}: the pod must be given up, got {deleted:?}"
                );
                let mut still = addresses.serve(&address, served.port, "GET", "/");
                for _ in 0..POLLS {
                    if still.is_none() {
                        break;
                    }
                    std::thread::sleep(POLL_INTERVAL);
                    still = addresses.serve(&address, served.port, "GET", "/");
                }
                assert!(
                    still.is_none(),
                    "case {case:?}: a pod that is gone leaves nothing listening at \
                     {address}:{}, got {still:?}",
                    served.port
                );
            }
        })
        .expect("the suite's thread")
        .join()
        .expect("the suite's thread must not panic");
}
