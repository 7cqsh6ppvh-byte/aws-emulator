// SPDX-License-Identifier: CC0-1.0

//! The `log` SUBRESOURCE of a pod, read over the address the cluster itself publishes.
//!
//! The RULE under test: **a client reads a workload's output through the pod's `log`
//! subresource. `GET /api/v1/namespaces/{namespace}/pods/{name}/log` answers HTTP 200
//! with the lines the node's log file holds for one container of that pod, written as
//! `text/plain` rather than as an object — so GET is a verb that subresource routes and
//! a method-level refusal is never the answer. WHICH container is asked for is the
//! `container` parameter, which a pod declaring exactly one container needs not; a
//! request naming none on a pod that declares several, and one naming a container the
//! pod does not declare, are refused `400 BadRequest` with a `Status` object in the API
//! server's own wording. A container whose log file does not exist yet is refused with
//! the state that container is waiting in, and `tailLines` and `limitBytes` bound what
//! the answer carries.**
//!
//! The rows differ along what the rule generalises over: how much the container's
//! program wrote (one line, several, none at all), whether its last write ended with a
//! newline, which STREAM it wrote on, how many containers the pod declares and whether
//! the request names one, and the bounds the request asked for (`tailLines`,
//! `limitBytes`, both, and neither).
//!
//! The client is the raw, kubeconfig-built one `kubernetes_api.rs` dials with, and the
//! node the pods are scheduled onto is the one `kubernetes_cluster_resources.rs`
//! registers on a node group of the cluster. Every wait is for a CONDITION, re-read
//! until it holds or a generous deadline passes; nothing here measures elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::kubernetes_api::{dial, ApiAnswer, Kubeconfig};
use crate::kubernetes_cluster_resources::{
    active_nodegroup, instance, published_cluster, register_nodes,
};

/// How long a polled condition is given before the case fails. Generous: the spans
/// these cases wait out are the service's own pod-start and container-run spans, and
/// nothing here measures elapsed time.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often a polled condition is looked at again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The image every pod of this suite runs: a reference no registry this emulator holds
/// answers for, so nothing is decided about the pull and what is under test is what the
/// container's own program wrote.
const IMAGE: &str = "registry.example.com/probe:1";

/// The namespace every pod of this suite is created in.
const NAMESPACE: &str = "default";

/// The media type a container's log is written in.
const LOG_MEDIA_TYPE: &str = "text/plain; charset=utf-8";

/// One row: the pod, the programs its containers run, the parameters the read asks for,
/// and the text the log must answer.
struct Row {
    case: &'static str,
    pod: &'static str,
    /// One entry per container of the pod: its name and the program it runs.
    containers: &'static [(&'static str, &'static [&'static str])],
    /// The query the log is read with, and the empty string for a read that asks for
    /// nothing.
    query: &'static str,
    /// The whole text the answer must carry.
    expected: &'static str,
}

/// The rows. The programs are written out of the catalog the shared session performs,
/// the same one `kubernetes_container_run.rs` drives.
const ROWS: &[Row] = &[
    Row {
        case: "one container writing one line, read with no parameters at all",
        pod: "log-one-line",
        containers: &[("app", &["sh", "-c", "echo sentinel-one"])],
        query: "",
        expected: "sentinel-one\n",
    },
    Row {
        case: "one container writing several lines, in the order it wrote them",
        pod: "log-many-lines",
        containers: &[("app", &["sh", "-c", "echo first; echo second; echo third"])],
        query: "",
        expected: "first\nsecond\nthird\n",
    },
    Row {
        case: "the same container asked for the last line only",
        pod: "log-tail-one",
        containers: &[("app", &["sh", "-c", "echo first; echo second; echo third"])],
        query: "?tailLines=1",
        expected: "third\n",
    },
    Row {
        case: "asked for more lines than the file holds",
        pod: "log-tail-beyond",
        containers: &[("app", &["sh", "-c", "echo only"])],
        query: "?tailLines=9",
        expected: "only\n",
    },
    Row {
        case: "asked for a byte ceiling that cuts the answer short",
        pod: "log-limit-bytes",
        containers: &[("app", &["sh", "-c", "echo abcdef"])],
        query: "?limitBytes=3",
        expected: "abc",
    },
    Row {
        case: "asked for both bounds at once",
        pod: "log-tail-and-limit",
        containers: &[("app", &["sh", "-c", "echo first; echo second"])],
        query: "?tailLines=1&limitBytes=4",
        expected: "seco",
    },
    Row {
        case: "a program that wrote its word without a newline after it",
        pod: "log-no-trailing-newline",
        containers: &[("app", &["sh", "-c", "printf '%s' sentinel-bare"])],
        query: "",
        expected: "sentinel-bare",
    },
    Row {
        case: "a program that wrote a line and then a word without one",
        pod: "log-newline-then-bare",
        containers: &[(
            "app",
            &["sh", "-c", "echo first; printf '%s' second"],
        )],
        query: "",
        expected: "first\nsecond",
    },
    Row {
        case: "the unterminated last line asked for on its own",
        pod: "log-tail-bare",
        containers: &[(
            "app",
            &["sh", "-c", "echo first; printf '%s' second"],
        )],
        query: "?tailLines=1",
        expected: "second",
    },
    Row {
        case: "a program that wrote nothing at all",
        pod: "log-silent",
        containers: &[("app", &["/bin/true"])],
        query: "",
        expected: "",
    },
    Row {
        case: "a program whose words came out on standard error",
        pod: "log-standard-error",
        containers: &[("app", &["sh", "-c", "cat /absent-file"])],
        query: "",
        expected: "cat: /absent-file: No such file or directory\n",
    },
    Row {
        case: "a pod of two containers, with the read naming the first",
        pod: "log-two-containers-first",
        containers: &[
            ("one", &["sh", "-c", "echo from-one"]),
            ("two", &["sh", "-c", "echo from-two"]),
        ],
        query: "?container=one",
        expected: "from-one\n",
    },
    Row {
        case: "the same pod, with the read naming the second",
        pod: "log-two-containers-second",
        containers: &[
            ("one", &["sh", "-c", "echo from-one"]),
            ("two", &["sh", "-c", "echo from-two"]),
        ],
        query: "?container=two",
        expected: "from-two\n",
    },
];

/// The manifest `row` is created from.
fn manifest(row: &Row) -> Value {
    let containers: Vec<Value> = row
        .containers
        .iter()
        .map(|(name, command)| {
            json!({ "name": name, "image": IMAGE, "command": command })
        })
        .collect();
    json!({
        "metadata": { "name": row.pod },
        "spec": { "restartPolicy": "Never", "containers": containers },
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

/// Read the log of the pod `pod`, with `query` appended to the subresource's path.
async fn read_log(config: &Kubeconfig, case: &str, pod: &str, query: &str) -> ApiAnswer {
    dial(
        config,
        case,
        "GET",
        &format!("/api/v1/namespaces/{NAMESPACE}/pods/{pod}/log{query}"),
        None,
    )
    .await
}

/// Poll the pod `pod` until its containers have been started and it has reached a
/// terminal phase, so the node's log file for them is there to be read.
async fn until_concluded(config: &Kubeconfig, case: &str, pod: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = read_pod(config, case, pod).await;
        let phase = read.body["status"]["phase"].clone();
        if phase == json!("Succeeded") || phase == json!("Failed") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the pod to terminate; the last answer was {read:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A cluster with one node, which is where every pod of this suite runs. The router
/// and the engine come back with the kubeconfig so the caller HOLDS them: the
/// published address is served by this emulator's own listener, which lives as long as
/// they do.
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

#[tokio::test]
async fn a_pods_log_answers_the_lines_its_container_wrote() {
    let (_router, _engine, config) =
        cluster_with_a_node("pod-log-cluster", "i-0ccc3333ccc3333cc", "10.0.3.33").await;

    for row in ROWS {
        let Row {
            case,
            pod,
            query,
            expected,
            ..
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
        until_concluded(&config, case, pod).await;

        let read = read_log(&config, case, pod, query).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the log subresource routes GET, got {read:?}"
        );
        assert_eq!(
            read.content_type.as_deref(),
            Some(LOG_MEDIA_TYPE),
            "case {case:?}: a log is text rather than an object, got {read:?}"
        );
        assert_eq!(
            read.text, *expected,
            "case {case:?}: expected the lines the container wrote, got {:?}",
            read.text
        );
    }
}

/// A read the API server cannot serve is refused with the `Status` object and the
/// sentence the API server refuses it with — never with a method-level refusal.
#[tokio::test]
async fn a_log_read_the_server_cannot_serve_is_refused_in_its_own_wording() {
    let (_router, _engine, config) =
        cluster_with_a_node("pod-log-refusal-cluster", "i-0ddd4444ddd4444dd", "10.0.4.44").await;

    // A pod of two containers, so a read that names none addresses no one log file, and
    // a pod of one, so the valid-container refusal is shown on a pod whose only
    // container has a log.
    for (pod, containers) in [
        (
            "refused-two",
            vec![("one", "echo from-one"), ("two", "echo from-two")],
        ),
        ("refused-one", vec![("only", "echo from-only")]),
    ] {
        let declared: Vec<Value> = containers
            .iter()
            .map(|(name, program)| {
                json!({ "name": name, "image": IMAGE, "command": ["sh", "-c", program] })
            })
            .collect();
        let created = dial(
            &config,
            pod,
            "POST",
            &format!("/api/v1/namespaces/{NAMESPACE}/pods"),
            Some(&json!({
                "metadata": { "name": pod },
                "spec": { "restartPolicy": "Never", "containers": declared },
            })),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "setup {pod:?}: the pod must be created, got {created:?}"
        );
        until_concluded(&config, pod, pod).await;
    }

    // The rows differ along WHAT the server cannot serve: a pod it holds none of, a
    // container the pod does not declare, a read that names no container on a pod with
    // several, a previous instance of a container started once, and a parameter whose
    // value is not of the parameter's own type.
    let rows: &[(&str, &str, &str, u16, &str, &str)] = &[
        (
            "a pod this cluster holds none of",
            "absent-pod",
            "",
            404,
            "NotFound",
            "pods \"absent-pod\" not found",
        ),
        (
            "a container the pod does not declare",
            "refused-one",
            "?container=absent",
            400,
            "BadRequest",
            "container absent is not valid for pod refused-one",
        ),
        (
            "no container named on a pod that declares several",
            "refused-two",
            "",
            400,
            "BadRequest",
            "a container name must be specified for pod refused-two, choose one of: [one two]",
        ),
        (
            "a previous instance of a container started once",
            "refused-one",
            "?previous=true",
            400,
            "BadRequest",
            "previous terminated container \"only\" in pod \"default/refused-one\" not found",
        ),
        (
            "a line count that is not a number",
            "refused-one",
            "?tailLines=many",
            400,
            "BadRequest",
            "unable to parse query parameter \"tailLines\": many",
        ),
    ];

    for (case, pod, query, status, reason, message) in rows {
        let read = read_log(&config, case, pod, query).await;
        assert_eq!(
            read.status, *status,
            "case {case:?}: expected HTTP {status}, got {read:?}"
        );
        assert_eq!(
            read.body["reason"],
            json!(reason),
            "case {case:?}: expected the reason the API server answers, got {read:?}"
        );
        assert_eq!(
            read.body["message"],
            json!(message),
            "case {case:?}: expected the API server's own sentence, got {read:?}"
        );
        assert_eq!(
            read.body["kind"],
            json!("Status"),
            "case {case:?}: a refusal is a Status object, got {read:?}"
        );
    }
}

/// A container of an ADD-ON's own workload runs software Amazon EKS ships, whose program
/// this emulator performs none of: its log file holds nothing, so the read answers the
/// empty log rather than a line nothing produced.
#[tokio::test]
async fn the_log_of_an_addon_workloads_container_holds_nothing() {
    let cluster = "pod-log-addon-cluster";
    let (router, _engine, config) =
        cluster_with_a_node(cluster, "i-0bbb8888bbb8888bb", "10.0.8.66").await;

    // An add-on whose workload runs one pod per node, installed through the control
    // plane; its pods are the pods of the add-on namespace.
    let installed = crate::addon_lifecycle::create_addon(
        &router,
        cluster,
        &json!({ "addonName": "eks-pod-identity-agent" }),
    )
    .await;
    assert_eq!(
        installed.status, 200,
        "the add-on must install, got {installed:?}"
    );

    // Poll until one of those pods has had its containers STARTED: a container the node
    // has not created yet is refused rather than answered, which the case above pins.
    let case = "an add-on workload's container";
    let deadline = Instant::now() + DEADLINE;
    let (pod, container) = loop {
        let listed = dial(
            &config,
            case,
            "GET",
            "/api/v1/namespaces/kube-system/pods",
            None,
        )
        .await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: the add-on namespace's pods must be served, got {listed:?}"
        );
        let started = listed.body["items"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .find_map(|held| {
                let running = held["status"]["containerStatuses"]
                    .as_array()
                    .and_then(|statuses| statuses.first())
                    .filter(|status| status["state"]["running"].is_object())?;
                Some((
                    held["metadata"]["name"].as_str()?.to_string(),
                    running["name"].as_str()?.to_string(),
                ))
            });
        if let Some(started) = started {
            break started;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the cluster owes the add-on's workload its pods, got {listed:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };

    let read = dial(
        &config,
        case,
        "GET",
        &format!("/api/v1/namespaces/kube-system/pods/{pod}/log?container={container}"),
        None,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the log of a started container is served, got {read:?}"
    );
    assert_eq!(
        read.content_type.as_deref(),
        Some(LOG_MEDIA_TYPE),
        "case {case:?}: a log is text rather than an object, got {read:?}"
    );
    assert_eq!(
        read.text, "",
        "case {case:?}: nothing of its program was performed here, so no line is claimed \
         for it, got {:?}",
        read.text
    );
}

/// The log of a container the node has not CREATED is refused with the state that
/// container is waiting in: a pod no node has taken yet has no log file to read, and
/// answering an empty one would read as a program that wrote nothing.
#[tokio::test]
async fn the_log_of_a_container_that_has_not_been_created_names_what_it_waits_for() {
    let (_router, _engine, config) =
        cluster_with_a_node("pod-log-waiting-cluster", "i-0eee5555eee5555ee", "10.0.5.55").await;

    let pod = "log-waiting";
    let created = dial(
        &config,
        pod,
        "POST",
        &format!("/api/v1/namespaces/{NAMESPACE}/pods"),
        Some(&json!({
            "metadata": { "name": pod },
            "spec": {
                "restartPolicy": "Never",
                "containers": [{ "name": "app", "image": IMAGE, "command": ["sh", "-c", "echo late"] }],
            },
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "the pod must be created, got {created:?}"
    );
    // Read at once: the move the node is owed is a non-zero span away, so the container
    // has not been created yet.
    let waiting = read_log(&config, "a container the node has not created", pod, "").await;
    assert_eq!(
        waiting.status, 400,
        "a container with no log file yet is refused, got {waiting:?}"
    );
    assert_eq!(
        waiting.body["message"],
        json!(format!(
            "container \"app\" in pod \"{NAMESPACE}/{pod}\" is waiting to start: ContainerCreating"
        )),
        "the refusal names the state the container waits in, got {waiting:?}"
    );

    // And once the node has taken it, the same read answers what the program wrote.
    until_concluded(&config, "the pod's containers run", pod).await;
    let read = read_log(&config, "the same container once it ran", pod, "").await;
    assert_eq!(read.status, 200, "the log is served, got {read:?}");
    assert_eq!(
        read.text, "late\n",
        "expected the line the container wrote, got {:?}",
        read.text
    );
}
