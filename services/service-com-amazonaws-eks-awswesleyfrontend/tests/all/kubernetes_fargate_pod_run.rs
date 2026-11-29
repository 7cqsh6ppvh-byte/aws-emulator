// SPDX-License-Identifier: CC0-1.0

//! What a pod an ACTIVE Fargate profile selects COMES TO on the capacity that profile
//! provides, read over the address the cluster itself publishes.
//!
//! The RULE under test: **a pod a cluster's ACTIVE Fargate profile selects is placed on the
//! capacity that profile provides and its containers are STARTED there — the Pod execution
//! role "allows Fargate infrastructure to register with your cluster as a node"
//! (`CreateFargateProfileRequest$podExecutionRoleArn`) — so such a pod leaves the phase a
//! pod nothing has started is in and reaches the phase its containers' exit statuses and its
//! own `restartPolicy` decide, exactly as a pod on a node group's node does: `Running` while
//! a container of it is running, `Succeeded` where every container terminated in success,
//! `Failed` where one terminated in failure, and no terminal phase at all under a policy
//! that starts a terminated container again. It reports when the capacity took it
//! (`status.startTime`) and one container status per container, carrying what that
//! container's program did.**
//!
//! The rows differ along what the rule generalises over: the program the container declares
//! (a one-shot program, one that exits with a status of its own, one this emulator performs
//! none of), the status it exits with, the `restartPolicy` the pod was admitted under (all
//! three Kubernetes defines), and how many containers one pod declares. Every pod of the
//! table is created on ONE cluster whose only capacity is one Fargate profile, in the order
//! the table states them, so a pod created after an earlier one has already concluded is
//! started too.
//!
//! The programs are written out of the catalog the shared session performs
//! (`service_common::posix_shell_session`), and the statuses they exit with are the shell's
//! own. Every wait is for a CONDITION, re-read until it holds or a generous deadline passes;
//! nothing here measures elapsed time.

use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_fargate::{
    fargate_node_name, FARGATE_SCHEDULER_NAME,
};
use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_objects::{
    POD_NO_CONTAINER_RUNTIME_MESSAGE, POD_PHASE_FAILED, POD_PHASE_PENDING, POD_PHASE_RUNNING,
    POD_PHASE_SUCCEEDED, POD_START_ERROR_REASON,
};

use crate::kubernetes_api::{dial, ApiAnswer, Kubeconfig};
use crate::kubernetes_cluster_resources::published_cluster;
use crate::kubernetes_fargate_scheduling::active_profile;
use crate::wire::{POLL_DEADLINE, POLL_INTERVAL};

/// The namespace the profile of this suite selects: the one every cluster holds from the
/// start, so no namespace of the table's own has to be created for the pods to be selected.
const NAMESPACE: &str = "default";

/// The profile that provides this cluster's ONLY capacity.
const PROFILE: &str = "selected-pods";

/// The image every container of this suite runs: a reference no registry this emulator holds
/// answers for, so nothing is decided about the pull and what is under test is what the
/// pod came to on the capacity it was placed on.
const IMAGE: &str = "registry.example.com/probe:1";

/// What one container of a row's pod is expected to have come to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// Its program ran and exited with this status.
    Exited(i64),
    /// Nothing was performed for it, so it claims no exit status at all and reports the
    /// runtime's own reason for a container it could not start.
    NeverStarted,
    /// Its program ran and the pod's policy starts a terminated container again, so the
    /// container keeps reporting that it runs.
    KeptRunning,
}

/// One row: the pod, the program each of its containers declares, the policy it was admitted
/// under, and the phase it has to reach.
struct Row {
    case: &'static str,
    pod: &'static str,
    /// One entry per container: its name and the `command` it declares.
    containers: &'static [(&'static str, &'static [&'static str])],
    /// `spec.restartPolicy`.
    restart_policy: &'static str,
    /// What each container of the pod came to, in the pod's own order.
    ended: &'static [Ended],
    /// The `status.phase` the pod has to reach on the capacity it was placed on.
    phase: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a one-shot program that writes a line and exits zero",
        pod: "fargate-echo",
        containers: &[("app", &["sh", "-c", "echo on-fargate"])],
        restart_policy: "Never",
        ended: &[Ended::Exited(0)],
        phase: POD_PHASE_SUCCEEDED,
    },
    Row {
        case: "a program that exits with a status of its own choosing",
        pod: "fargate-exit-5",
        containers: &[("app", &["sh", "-c", "echo before; exit 5"])],
        restart_policy: "Never",
        ended: &[Ended::Exited(5)],
        phase: POD_PHASE_FAILED,
    },
    Row {
        case: "two containers of one pod, both of which complete",
        pod: "fargate-two-containers",
        containers: &[
            ("app", &["sh", "-c", "echo app-line"]),
            ("sidecar", &["sh", "-c", "echo sidecar-line"]),
        ],
        restart_policy: "Never",
        ended: &[Ended::Exited(0), Ended::Exited(0)],
        phase: POD_PHASE_SUCCEEDED,
    },
    Row {
        case: "a succeeding program under the policy that always starts it again",
        pod: "fargate-always",
        containers: &[("app", &["sh", "-c", "echo served"])],
        restart_policy: "Always",
        ended: &[Ended::KeptRunning],
        phase: POD_PHASE_RUNNING,
    },
    Row {
        case: "a failing program under a policy that starts only failures again",
        pod: "fargate-on-failure",
        containers: &[("app", &["sh", "-c", "exit 3"])],
        restart_policy: "OnFailure",
        ended: &[Ended::KeptRunning],
        phase: POD_PHASE_RUNNING,
    },
    Row {
        case: "a program this emulator performs none of",
        pod: "fargate-unknown-program",
        containers: &[("app", &["/usr/local/bin/probe-agent", "--serve"])],
        restart_policy: "Never",
        ended: &[Ended::NeverStarted],
        phase: POD_PHASE_FAILED,
    },
];

/// The manifest `row` is created from.
fn manifest(row: &Row) -> serde_json::Value {
    let declared: Vec<serde_json::Value> = row
        .containers
        .iter()
        .map(|(name, command)| {
            serde_json::json!({ "name": name, "image": IMAGE, "command": command })
        })
        .collect();
    serde_json::json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": { "name": row.pod },
        "spec": { "restartPolicy": row.restart_policy, "containers": declared },
    })
}

/// Read the pod `pod` back over the published address.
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

/// Poll the pod until `holds` answers true of what it reports, and answer that read; fail
/// naming `what` when the deadline passes first.
async fn pod_until(
    config: &Kubeconfig,
    case: &str,
    pod: &str,
    what: &str,
    holds: impl Fn(&ApiAnswer) -> bool,
) -> ApiAnswer {
    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    loop {
        let read = read_pod(config, case, pod).await;
        if holds(&read) {
            return read;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected {what}; the last answer was {read:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The container statuses of an answered pod.
fn container_statuses(case: &str, read: &ApiAnswer, expected: usize) -> Vec<serde_json::Value> {
    let statuses = read.body["status"]["containerStatuses"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        statuses.len(),
        expected,
        "case {case:?}: one status per container, got {read:?}"
    );
    statuses
}

#[tokio::test]
async fn a_pod_a_fargate_profile_selects_is_started_on_that_capacity_and_reports_what_it_did() {
    let cluster = "fargate-pod-run-cluster";
    let (router, _engine, config) = published_cluster(cluster).await;
    // The cluster's ONLY capacity: one profile selecting the namespace below, so a pod that
    // runs here ran on Fargate capacity and on nothing else.
    active_profile(
        &router,
        cluster,
        PROFILE,
        &serde_json::json!([{ "namespace": NAMESPACE }]),
    )
    .await;

    for row in ROWS {
        let Row {
            case,
            pod,
            containers,
            ended,
            phase,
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
            "case {case:?}: expected HTTP 201 from the pod create, got {created:?}"
        );
        // It was placed on the capacity the profile provides, by the scheduler Amazon EKS
        // runs for the pods a profile selects.
        assert_eq!(
            (
                created.body["spec"]["nodeName"].clone(),
                created.body["spec"]["schedulerName"].clone(),
            ),
            (
                serde_json::json!(fargate_node_name(NAMESPACE, pod)),
                serde_json::json!(FARGATE_SCHEDULER_NAME),
            ),
            "case {case:?}: the pod must be placed on the profile's own capacity, got \
             {created:?}"
        );
        // The capacity has not taken it yet, so it is still the pod a client that reads
        // straight after creating one sees: nothing of it has been started.
        assert_eq!(
            created.body["status"]["phase"],
            serde_json::json!(POD_PHASE_PENDING),
            "case {case:?}: a pod the capacity has not taken yet reports \
             {POD_PHASE_PENDING}, got {created:?}"
        );

        // RULE: the capacity STARTS its containers, so the pod leaves that phase and
        // reaches the one its containers and its policy decide.
        let read = pod_until(&config, case, pod, &format!("the phase {phase}"), |read| {
            read.body["status"]["phase"] == serde_json::json!(phase)
        })
        .await;
        assert!(
            read.body["status"]["startTime"].is_string(),
            "case {case:?}: the pod reports when the capacity took it, got {read:?}"
        );

        // And each container reports what its own program did there.
        let statuses = container_statuses(case, &read, containers.len());
        for ((container, _), (status, expected)) in containers.iter().zip(statuses.iter().zip(*ended))
        {
            let what = format!("{case} / container {container:?}");
            assert_eq!(
                status["name"],
                serde_json::json!(container),
                "case {what:?}: the statuses are in the pod's own order, got {status:?}"
            );
            match expected {
                Ended::Exited(code) => assert_eq!(
                    status["state"]["terminated"]["exitCode"],
                    serde_json::json!(code),
                    "case {what:?}: expected the status its program exited with, got {status:?}"
                ),
                Ended::KeptRunning => assert!(
                    status["state"]["running"]["startedAt"].is_string(),
                    "case {what:?}: a container its policy starts again keeps running, got \
                     {status:?}"
                ),
                Ended::NeverStarted => assert_eq!(
                    (
                        status["state"]["terminated"]["reason"].clone(),
                        read.body["status"]["reason"].clone(),
                    ),
                    (
                        serde_json::json!(POD_START_ERROR_REASON),
                        serde_json::json!(POD_START_ERROR_REASON),
                    ),
                    "case {what:?}: a container nothing was performed for reports the \
                     runtime's reason for one it could not start, got {status:?} on {read:?}"
                ),
            }
        }
        if ended.contains(&Ended::NeverStarted) {
            assert_eq!(
                read.body["status"]["message"],
                serde_json::json!(POD_NO_CONTAINER_RUNTIME_MESSAGE),
                "case {case:?}: the pod names the condition that stopped it, got {read:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_pod_created_again_under_a_name_that_has_run_is_started_on_capacity_of_its_own() {
    let cluster = "fargate-pod-rerun-cluster";
    let (router, _engine, config) = published_cluster(cluster).await;
    active_profile(
        &router,
        cluster,
        PROFILE,
        &serde_json::json!([{ "namespace": NAMESPACE }]),
    )
    .await;

    let row = Row {
        case: "the same name, created again",
        pod: "fargate-recreated",
        containers: &[("app", &["sh", "-c", "echo once-more"])],
        restart_policy: "Never",
        ended: &[Ended::Exited(0)],
        phase: POD_PHASE_SUCCEEDED,
    };
    // The SAME name is created, run, given up and created again: each is a pod of its own,
    // so the second one is placed on capacity provisioned for it and its containers are
    // started there too — a name that has already run is not a name that stays Pending.
    let mut uids: Vec<String> = Vec::new();
    for round in ["the first pod of this name", "the pod created again"] {
        let created = dial(
            &config,
            round,
            "POST",
            &format!("/api/v1/namespaces/{NAMESPACE}/pods"),
            Some(&manifest(&row)),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {round:?}: expected HTTP 201 from the pod create, got {created:?}"
        );
        assert_eq!(
            created.body["spec"]["nodeName"],
            serde_json::json!(fargate_node_name(NAMESPACE, row.pod)),
            "case {round:?}: the pod must be placed on the profile's capacity, got {created:?}"
        );
        let read = pod_until(
            &config,
            round,
            row.pod,
            &format!("the phase {}", row.phase),
            |read| read.body["status"]["phase"] == serde_json::json!(row.phase),
        )
        .await;
        let statuses = container_statuses(round, &read, row.containers.len());
        assert_eq!(
            statuses[0]["state"]["terminated"]["exitCode"],
            serde_json::json!(0),
            "case {round:?}: the container's program ran and completed, got {statuses:?}"
        );
        uids.push(
            read.body["metadata"]["uid"]
                .as_str()
                .unwrap_or_else(|| panic!("case {round:?}: the pod reports a uid, got {read:?}"))
                .to_string(),
        );
        let deleted = dial(
            &config,
            round,
            "DELETE",
            &format!("/api/v1/namespaces/{NAMESPACE}/pods/{}", row.pod),
            None,
        )
        .await;
        assert_eq!(
            deleted.status, 200,
            "case {round:?}: the pod must be given up again, got {deleted:?}"
        );
    }
    assert_ne!(
        uids[0], uids[1],
        "each create is a pod of its own, so the two carry distinct uids, got {uids:?}"
    );
}
