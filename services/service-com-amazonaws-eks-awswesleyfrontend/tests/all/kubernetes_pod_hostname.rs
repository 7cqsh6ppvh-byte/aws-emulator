// SPDX-License-Identifier: CC0-1.0

//! The HOSTNAME a pod's containers report, read over the address the cluster itself
//! publishes.
//!
//! The RULE under test: **a pod has a hostname its containers can ask for.
//! `PodSpec.hostname` "specifies the hostname of the Pod. If not specified, the pod's
//! hostname will be set to a system-defined value" — the pod's own name — so the program
//! a container runs to ask for its hostname answers that name, and the kubelet puts the
//! same name in the container's environment under `HOSTNAME`. The fully qualified name is
//! the pod's only where it has a subdomain: `PodSpec.subdomain` "if specified, the fully
//! qualified Pod hostname will be `<hostname>.<subdomain>.<pod namespace>.svc.<cluster
//! domain>`. If not specified, the pod will not have a domainname at all", so the long
//! form answers that name for a pod with a subdomain and the hostname itself for one
//! without, and the short form answers the hostname either way.**
//!
//! The rows differ along what the rule generalises over: whether the pod states a
//! hostname of its own, whether it states a subdomain, which form of the program the
//! container's program asks for (the plain one, the short one and the long one) and
//! whether the name is read through the program or through the environment the container
//! runs with.
//!
//! The client is the raw, kubeconfig-built one `kubernetes_api.rs` dials with, and the
//! node the pods are scheduled onto is the one `kubernetes_cluster_resources.rs` registers
//! on a node group of the cluster. Every wait is for a CONDITION, re-read until it holds
//! or a generous deadline passes; nothing here measures elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_cluster_dns::{
    CLUSTER_DOMAIN, SERVICE_SUBDOMAIN,
};

use crate::kubernetes_api::{dial, ApiAnswer, Kubeconfig};
use crate::kubernetes_cluster_resources::{
    active_nodegroup, instance, published_cluster, register_nodes,
};

/// How long a polled condition is given before the case fails. Generous: the spans these
/// cases wait out are the service's own pod-start and container-run spans, and nothing
/// here measures elapsed time.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often a polled condition is looked at again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The image every pod of this suite runs: a reference no registry this emulator holds
/// answers for, so nothing is decided about the pull and what is under test is what the
/// container's own program reported.
const IMAGE: &str = "registry.example.com/probe:1";

/// The namespace the pods are created in, which is the one Kubernetes creates with the
/// cluster.
const NAMESPACE: &str = "default";

/// One row: the pod, what its spec states about its name, the program its container runs,
/// and the line that program must write.
struct Row {
    case: &'static str,
    pod: &'static str,
    /// `spec.hostname`, and `None` for a pod that states none.
    hostname: Option<&'static str>,
    /// `spec.subdomain`, and `None` for a pod that states none.
    subdomain: Option<&'static str>,
    /// The program the container runs.
    program: &'static str,
    /// The line it must write, which is computed from the row rather than written out:
    /// `{pod}` stands for the pod's name and `{fqdn}` for the fully qualified name the
    /// rule composes.
    expected: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a pod that states no hostname reports its own name",
        pod: "host-default",
        hostname: None,
        subdomain: None,
        program: "hostname",
        expected: "{pod}",
    },
    Row {
        case: "the same pod's environment carries that name",
        pod: "host-environment",
        hostname: None,
        subdomain: None,
        program: "echo \"$HOSTNAME\"",
        expected: "{pod}",
    },
    Row {
        case: "a pod that states a hostname of its own",
        pod: "host-stated",
        hostname: Some("stated-host"),
        subdomain: None,
        program: "hostname",
        expected: "stated-host",
    },
    Row {
        case: "the short form of a pod that states a hostname",
        pod: "host-short",
        hostname: Some("short-host"),
        subdomain: None,
        program: "hostname -s",
        expected: "short-host",
    },
    Row {
        case: "the long form of a pod with a subdomain",
        pod: "host-fqdn",
        hostname: Some("fqdn-host"),
        subdomain: Some("workers"),
        program: "hostname -f",
        expected: "{fqdn}",
    },
    Row {
        case: "the long form of a pod with no subdomain, which has no domain name at all",
        pod: "host-no-domain",
        hostname: Some("lonely-host"),
        subdomain: None,
        program: "hostname --long",
        expected: "lonely-host",
    },
    Row {
        case: "the long form of a pod that states neither, through the second spelling",
        pod: "host-fqdn-default",
        hostname: None,
        subdomain: Some("peers"),
        program: "hostname --fqdn",
        expected: "{fqdn}",
    },
];

/// The line `row` must report: the row's own text, with the pod's name and the fully
/// qualified name the rule composes filled in.
fn expected_line(row: &Row) -> String {
    let hostname = row.hostname.unwrap_or(row.pod);
    let fqdn = row.subdomain.map(|subdomain| {
        format!("{hostname}.{subdomain}.{NAMESPACE}.{SERVICE_SUBDOMAIN}.{CLUSTER_DOMAIN}")
    });
    row.expected
        .replace("{pod}", row.pod)
        .replace("{fqdn}", fqdn.as_deref().unwrap_or(hostname))
}

/// The manifest `row` is created from.
fn manifest(row: &Row) -> Value {
    let mut spec = json!({
        "restartPolicy": "Never",
        "containers": [{
            "name": "app",
            "image": IMAGE,
            "command": ["sh", "-c", row.program],
        }],
    });
    if let Some(hostname) = row.hostname {
        spec["hostname"] = json!(hostname);
    }
    if let Some(subdomain) = row.subdomain {
        spec["subdomain"] = json!(subdomain);
    }
    json!({ "metadata": { "name": row.pod }, "spec": spec })
}

/// Poll the pod `pod` until `holds` answers true, and answer the last read; fail naming
/// `what` when the deadline passes first.
async fn pod_until(
    config: &Kubeconfig,
    case: &str,
    pod: &str,
    what: &str,
    holds: impl Fn(&ApiAnswer) -> bool,
) -> ApiAnswer {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = dial(
            config,
            case,
            "GET",
            &format!("/api/v1/namespaces/{NAMESPACE}/pods/{pod}"),
            None,
        )
        .await;
        if holds(&read) {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what}; the last answer was {read:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

#[tokio::test]
async fn a_pods_container_reports_the_pods_own_hostname() {
    let cluster = "pod-hostname-cluster";
    let (router, engine, config) = published_cluster(cluster).await;
    active_nodegroup(&router, cluster, "runners").await;
    register_nodes(
        &engine,
        cluster,
        "runners",
        std::slice::from_ref(&instance(
            "i-0ccc3333ccc3333cc",
            "us-west-2a",
            "t3.medium",
            "10.0.3.33",
        )),
    );

    for row in ROWS {
        let case = row.case;
        let created = dial(
            &config,
            case,
            "POST",
            &format!("/api/v1/namespaces/{NAMESPACE}/pods"),
            Some(&manifest(row)),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: the pod must be created, got {created:?}"
        );
        // The spec reads back as it was declared: the hostname is the client's member,
        // not one the server rewrites.
        assert_eq!(
            (
                created.body["spec"]["hostname"].clone(),
                created.body["spec"]["subdomain"].clone(),
            ),
            (
                row.hostname.map(Value::from).unwrap_or(Value::Null),
                row.subdomain.map(Value::from).unwrap_or(Value::Null),
            ),
            "case {case:?}: the pod is admitted with what it stated, got {created:?}"
        );

        let concluded = pod_until(&config, case, row.pod, "the pod to terminate", |read| {
            matches!(
                read.body["status"]["phase"].as_str(),
                Some("Succeeded") | Some("Failed")
            )
        })
        .await;
        assert_eq!(
            concluded.body["status"]["phase"],
            json!("Succeeded"),
            "case {case:?}: the program must run to completion, got {concluded:?}"
        );
        let log = dial(
            &config,
            case,
            "GET",
            &format!("/api/v1/namespaces/{NAMESPACE}/pods/{}/log", row.pod),
            None,
        )
        .await;
        assert_eq!(
            log.text,
            format!("{}\n", expected_line(row)),
            "case {case:?}: expected the name the pod reports, got {:?}",
            log.text
        );
    }
}
