// SPDX-License-Identifier: CC0-1.0

//! A pod whose container's program is a SERVER: the container runs it, so the pod reports the
//! phase a pod whose containers are running reports, and what the program wrote before starting
//! the server is the whole of that container's log.
//!
//! The RULE under test: **a container's declared program is "the entrypoint array" plus its
//! "arguments to the entrypoint", and a program that runs a web SERVER in the foreground does
//! not return — so the container is running that server rather than having exited. Such a
//! container reports `state.running` with no exit status at all, is ready (it declares no
//! readiness probe), and the pod reports `Running` with `Initialized`, `ContainersReady` and
//! `Ready` true and reaches no terminal phase for as long as it holds the server, whatever its
//! `restartPolicy` would do to a container that terminated. The log of that container is what
//! its own program WROTE — the lines the program printed before the server took over, and the
//! lines the server itself writes as it starts — and nothing else.**
//!
//! The rows differ along what the rule generalises over: WHICH server of the catalog the
//! program runs (the small server's own invocation of a port and a directory, the same applet
//! through the multi-call binary, the full server under the foreground command its image
//! declares, and an interpreter's own HTTP server module), HOW the program names it (as the
//! container's whole argument vector, and as the last command of a shell program that writes
//! the page first and then REPLACES itself with the server), what the program WROTE before
//! starting it, and the `restartPolicy` the pod was admitted under — beside a program that
//! starts no server at all, which still terminates with the status it exited with.
//!
//! The client is the raw, kubeconfig-built one `kubernetes_api.rs` dials with. Where a server is
//! REACHED is not asserted here: no Amazon EC2 service is mounted in this crate's harness, so
//! the cluster's networking plugin holds no address for a pod, and a pod this emulator has no
//! address for publishes its server nowhere. That half of the rule is asserted over the whole
//! emulator in `core/router/tests/all/eks_pod_container_serves_what_its_program_wrote.rs`.
//! Every wait is for a CONDITION, re-read until it holds or a generous deadline passes; nothing
//! here measures elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::kubernetes_api::{dial, ApiAnswer, Kubeconfig};
use crate::kubernetes_cluster_resources::{
    active_nodegroup, instance, published_cluster, register_nodes,
};

/// How long a polled condition is given before the case fails. Generous: the spans these cases
/// wait out are the service's own pod-start and container-run spans.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often a polled condition is looked at again. Nothing inside the emulator sleeps for a due
/// instant, so the condition is polled rather than waited for.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The namespace every pod of this suite is created in.
const NAMESPACE: &str = "default";

/// The image every pod of this suite runs: a reference no registry this emulator holds answers
/// for, so nothing is decided about the pull and what is under test is what the container's own
/// program did.
const IMAGE: &str = "registry.example.com/serving:1";

/// The container every pod of this suite declares.
const CONTAINER: &str = "web";

/// What a pod's one container must have come to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ran {
    /// Its program started a server, so the container is running it and the pod reaches no
    /// terminal phase.
    Serving,
    /// Its program started none and ran to its end, exiting with this status.
    Exited(i32),
}

/// One row: the pod, the program its container declares, the policy it was admitted under, what
/// the container came to, and the log its program left.
struct Row {
    case: &'static str,
    pod: &'static str,
    /// `spec.containers[0].command`.
    command: &'static [&'static str],
    /// `spec.restartPolicy`.
    restart_policy: &'static str,
    ran: Ran,
    /// The whole of what the container's log must answer — the lines its own program wrote. A
    /// line the SERVER writes as it starts is one of them; `""` is a program that wrote none.
    log: &'static str,
}

/// The rows. The server invocations are written out of the catalog of static web servers this
/// workspace holds (`service_common::static_web_servers::WEB_SERVER_PACKAGES` and
/// `IMAGE_WEB_SERVERS`, whose ports and document roots are each server's shipped
/// configuration's own).
const ROWS: &[Row] = &[
    Row {
        case: "the small server's own invocation, as the container's whole argument vector",
        pod: "serve-applet",
        command: &["httpd", "-f", "-p", "8080", "-h", "/www"],
        restart_policy: "Always",
        ran: Ran::Serving,
        log: "",
    },
    Row {
        case: "a shell program that writes the page and then replaces itself with the server",
        pod: "serve-exec",
        command: &[
            "sh",
            "-c",
            "mkdir -p /www && printf '%s\\n' 'the page' > /www/index.html && \
             printf 'serving %s\\n' \"$SENTINEL\" && exec httpd -f -p 8080 -h /www",
        ],
        restart_policy: "Always",
        ran: Ran::Serving,
        // Only what the program itself printed: the server it exec'd is the small one, which
        // writes nothing as it starts.
        log: "serving pinned-page\n",
    },
    Row {
        case: "the same applet invoked through the multi-call binary",
        pod: "serve-multi-call",
        command: &[
            "sh",
            "-c",
            "mkdir -p /srv/site && echo listed > /srv/site/index.html && \
             exec busybox httpd -f -p 80 -h /srv/site",
        ],
        restart_policy: "OnFailure",
        ran: Ran::Serving,
        log: "",
    },
    Row {
        case: "the full server under the foreground command its own image declares",
        pod: "serve-foreground",
        command: &["httpd-foreground"],
        restart_policy: "Always",
        ran: Ran::Serving,
        // The full server logs the notice it writes when its configuration names no
        // `ServerName`, which is one line of the container's log and the only one.
        log: "AH00558",
    },
    Row {
        case: "an interpreter's own HTTP server module",
        pod: "serve-module",
        command: &[
            "sh",
            "-c",
            "mkdir -p /pages && echo module-page > /pages/index.html && \
             exec python3 -m http.server 8000 --directory /pages",
        ],
        restart_policy: "Never",
        ran: Ran::Serving,
        log: "Serving HTTP on 0.0.0.0 port 8000 (http://0.0.0.0:8000/) ...\n",
    },
    Row {
        case: "a program that starts no server at all",
        pod: "serve-nothing",
        command: &["sh", "-c", "echo done; exit 3"],
        restart_policy: "Never",
        ran: Ran::Exited(3),
        log: "done\n",
    },
];

/// The value the rows' programs read, declared on the container the way `Container.env` declares
/// one — so the line a program writes is one it computed from its own environment.
const SENTINEL: (&str, &str) = ("SENTINEL", "pinned-page");

/// The manifest `row` is created from.
fn manifest(row: &Row) -> Value {
    json!({
        "metadata": { "name": row.pod },
        "spec": {
            "restartPolicy": row.restart_policy,
            "containers": [{
                "name": CONTAINER,
                "image": IMAGE,
                "command": row.command,
                "env": [{ "name": SENTINEL.0, "value": SENTINEL.1 }],
            }],
        },
    })
}

/// Read the pod `pod` back.
async fn read_pod(config: &Kubeconfig, case: &str, pod: &str) -> ApiAnswer {
    dial(
        config,
        case,
        "GET",
        &format!("/api/v1/namespaces/{NAMESPACE}/pods/{pod}"),
        None,
    )
    .await
}

/// Poll the pod `pod` until `holds` answers true, and answer the last read; fail naming `what`
/// when the deadline passes first.
async fn pod_until(
    config: &Kubeconfig,
    case: &str,
    pod: &str,
    what: &str,
    holds: impl Fn(&ApiAnswer) -> bool,
) -> ApiAnswer {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = read_pod(config, case, pod).await;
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

/// The condition `condition` of the pod `read` reports.
fn condition(read: &ApiAnswer, condition: &str) -> Value {
    read.body["status"]["conditions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|held| held["type"] == json!(condition))
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_pod_whose_container_runs_a_server_keeps_running_and_logs_what_its_program_wrote() {
    let cluster = "pod-server-cluster";
    let (router, engine, config) = published_cluster(cluster).await;
    active_nodegroup(&router, cluster, "runners").await;
    register_nodes(
        &engine,
        cluster,
        "runners",
        std::slice::from_ref(&instance(
            "i-0eee5555eee5555ee",
            "us-west-2a",
            "t3.medium",
            "10.0.5.55",
        )),
    );

    for row in ROWS {
        let Row {
            case, pod, ran, log, ..
        } = row;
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

        match ran {
            Ran::Serving => {
                let running = pod_until(&config, case, pod, "the pod to run", |read| {
                    read.body["status"]["phase"] == json!("Running")
                })
                .await;
                let held = running.body["status"]["containerStatuses"][0].clone();
                assert!(
                    held["state"]["running"]["startedAt"].is_string(),
                    "case {case:?}: a container running a server reports when it started, got \
                     {held}"
                );
                assert_eq!(
                    held["state"]["terminated"],
                    Value::Null,
                    "case {case:?}: a program that has not returned claims no exit status, got \
                     {held}"
                );
                assert_eq!(
                    (held["started"].clone(), held["ready"].clone()),
                    (json!(true), json!(true)),
                    "case {case:?}: a running container with no readiness probe is ready, got \
                     {held}"
                );
                for name in ["Initialized", "ContainersReady", "Ready"] {
                    let held = condition(&running, name);
                    assert_eq!(
                        held["status"],
                        json!("True"),
                        "case {case:?}: the pod's {name} condition holds while its containers \
                         run, got {held}"
                    );
                }
                // It reaches NO terminal phase: the server holds the container, so every later
                // read answers the same running pod.
                for look in 0..4 {
                    let read = read_pod(&config, case, pod).await;
                    assert_eq!(
                        read.body["status"]["phase"],
                        json!("Running"),
                        "case {case:?}: read {look}: a pod holding a server reaches no terminal \
                         phase, got {read:?}"
                    );
                    tokio::time::sleep(POLL_INTERVAL).await;
                }
            }
            Ran::Exited(status) => {
                let concluded = pod_until(&config, case, pod, "the pod to terminate", |read| {
                    read.body["status"]["phase"] == json!("Succeeded")
                        || read.body["status"]["phase"] == json!("Failed")
                })
                .await;
                let held = concluded.body["status"]["containerStatuses"][0].clone();
                assert_eq!(
                    held["state"]["terminated"]["exitCode"],
                    json!(status),
                    "case {case:?}: a program that started no server exits with its own status, \
                     got {held}"
                );
            }
        }

        let read = dial(
            &config,
            case,
            "GET",
            &format!("/api/v1/namespaces/{NAMESPACE}/pods/{pod}/log"),
            None,
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the log subresource routes GET, got {read:?}"
        );
        // The log is the lines the container's OWN program wrote: the row that names a server
        // whose startup notice carries this run's own address is asserted on the notice's
        // identifier, which is that server's own, and every other row on the whole text.
        if log.starts_with("AH00558") {
            assert!(
                read.text.starts_with(log) && read.text.lines().count() == 1,
                "case {case:?}: expected the one notice the server logs as it starts, got {:?}",
                read.text
            );
        } else {
            assert_eq!(
                read.text, *log,
                "case {case:?}: expected the lines the container's program wrote, got {:?}",
                read.text
            );
        }
    }
}
