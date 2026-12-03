// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the window a HyperPod cluster is being TORN DOWN in.
//!
//! The RULE under test: `DeleteCluster` only ADMITS the teardown — SageMaker then
//! terminates the cluster's instances — so the cluster stays readable in `ClusterStatus`'s
//! `Deleting` member, holding the instances it realised and the name it took, until the
//! removal the clock owes it falls due (`state::CLUSTER_RELEASED_AFTER`); only past that
//! instant does every operation addressing the cluster answer the modelled
//! `ResourceNotFound`. A client that does the documented thing — delete, then poll the
//! reader until the cluster is not found — can therefore tell "teardown in progress" from
//! "never existed" on its first probe, and the refusals that state exists for are
//! reachable.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so what
//! these tests exercise is what a real SDK client gets. The harness is the one
//! `inference_deployment_lifecycle` declares, and the clock seam the one
//! `hyperpod_cluster_clock` declares.
//!
//! The tables span what the rule generalises over rather than one recorded call: the
//! cluster's shape (how many groups, how many instances each declares, which
//! orchestrator), the `ClusterNameOrArn` form the request names it by, and the operation
//! that addresses it inside the window and after it.
//!
//! Nothing sleeps for a transition and nothing is written to disk.

use serde_json::{json, Value};
use service_com_amazonaws_sagemaker_sagemaker::state as sm;

use crate::hyperpod_cluster_clock::{complete_teardown, owe_removal_at, FAR_FROM_DUE};
use crate::inference_deployment_lifecycle::{error_code, message, str_field, Emulator};

/// An IAM role ARN inside `RoleArn`'s modelled pattern, which every instance group's
/// `ExecutionRole` must satisfy.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/HyperPodClusterRole";

/// One row of the teardown table: the cluster's shape, as `(group name, declared instance
/// count, instance type)` rows plus the orchestrator the cluster runs.
struct Row {
    case: &'static str,
    name: &'static str,
    groups: Vec<(&'static str, i64, &'static str)>,
    orchestrator: Option<Value>,
}

/// The rows the rule is asserted over: they differ along the number of groups, the
/// instance counts they declare (including the modelled lower bound of zero) and the
/// orchestrator, none of which the rule depends on.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one group of one instance",
            name: "solo",
            groups: vec![("workers", 1, "ml.m5.large")],
            orchestrator: None,
        },
        Row {
            case: "a group that declares no instance",
            name: "empty-group",
            groups: vec![("idle", 0, "ml.t3.medium")],
            orchestrator: None,
        },
        Row {
            case: "three groups of different types",
            name: "trio",
            groups: vec![
                ("alpha", 2, "ml.c5.large"),
                ("beta", 1, "ml.m5.large"),
                ("gamma", 3, "ml.g5.xlarge"),
            ],
            orchestrator: None,
        },
        Row {
            case: "a Slurm-orchestrated cluster",
            name: "slurm",
            groups: vec![("compute", 2, "ml.c5.large")],
            orchestrator: Some(json!({ "Slurm": { "SlurmConfigStrategy": "Managed" } })),
        },
    ]
}

impl Row {
    /// The `CreateCluster` body for this row: the members
    /// `ClusterInstanceGroupSpecification` marks required, plus the orchestrator when the
    /// row names one.
    fn create_body(&self) -> Value {
        let groups: Vec<Value> = self
            .groups
            .iter()
            .map(|(group, count, instance_type)| {
                json!({
                    "InstanceGroupName": group,
                    "InstanceCount": count,
                    "InstanceType": instance_type,
                    "ExecutionRole": EXECUTION_ROLE,
                })
            })
            .collect();
        let mut body = json!({ "ClusterName": self.name, "InstanceGroups": groups });
        if let Some(orchestrator) = &self.orchestrator {
            body["Orchestrator"] = orchestrator.clone();
        }
        body
    }

    /// How many instances this row's groups declare in total, i.e. how many nodes the
    /// provisioned cluster holds.
    fn declared_instances(&self) -> usize {
        self.groups
            .iter()
            .map(|(_, count, _)| usize::try_from(*count).unwrap_or_default())
            .sum()
    }

    /// The `(group name, CurrentCount, TargetCount, Status)` rows a reader must report for
    /// this cluster once it holds the instances its groups declared.
    fn expected_groups(&self, status: &str) -> Vec<(String, i64, i64, String)> {
        self.groups
            .iter()
            .map(|(group, count, _)| ((*group).to_string(), *count, *count, status.to_string()))
            .collect()
    }
}

/// The `InstanceGroups` of a `DescribeCluster` answer, as `(name, CurrentCount,
/// TargetCount, Status)` rows in the order the reader reported them.
fn group_counts(described: &Value) -> Vec<(String, i64, i64, String)> {
    described
        .get("InstanceGroups")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected InstanceGroups in {described}"))
        .iter()
        .map(|group| {
            (
                str_field(group, "InstanceGroupName"),
                group
                    .get("CurrentCount")
                    .and_then(Value::as_i64)
                    .unwrap_or_else(|| panic!("expected CurrentCount in {group}")),
                group
                    .get("TargetCount")
                    .and_then(Value::as_i64)
                    .unwrap_or_else(|| panic!("expected TargetCount in {group}")),
                str_field(group, "Status"),
            )
        })
        .collect()
}

/// The number of nodes `ListClusterNodes` reports for `cluster`.
async fn node_count(emulator: &Emulator, cluster: &str) -> usize {
    let listed = emulator
        .ok("ListClusterNodes", &json!({ "ClusterName": cluster }))
        .await;
    listed
        .get("ClusterNodeSummaries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected ClusterNodeSummaries in {listed}"))
        .len()
}

/// The `(ClusterName, ClusterStatus)` pairs `ListClusters` reports.
async fn listed(emulator: &Emulator) -> Vec<(String, String)> {
    let listed = emulator.ok("ListClusters", &json!({})).await;
    listed
        .get("ClusterSummaries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected ClusterSummaries in {listed}"))
        .iter()
        .map(|summary| {
            (
                str_field(summary, "ClusterName"),
                str_field(summary, "ClusterStatus"),
            )
        })
        .collect()
}

/// Create the row's cluster and read it provisioned, answering its `ClusterArn`.
async fn provisioned(emulator: &Emulator, row: &Row) -> String {
    let created = emulator.ok("CreateCluster", &row.create_body()).await;
    let arn = str_field(&created, "ClusterArn");
    let described = emulator
        .ok("DescribeCluster", &json!({ "ClusterName": row.name }))
        .await;
    assert_eq!(
        str_field(&described, "ClusterStatus"),
        "InService",
        "case {:?}: the cluster must be provisioned before its teardown, got {described}",
        row.case
    );
    arn
}

/// RULE, on the real clock: the read that FOLLOWS an accepted `DeleteCluster` answers 200
/// for the cluster, in `Deleting`, with the instances it realised still projected — the
/// delete may not make the cluster un-readable at the instant it answers.
#[tokio::test]
async fn the_read_that_follows_a_delete_reports_the_teardown() {
    for row in rows() {
        // Both `ClusterNameOrArn` forms address the one record, so the window is the same
        // whichever the client names the cluster by.
        for by_arn in [false, true] {
            let emulator = Emulator::new();
            let arn = provisioned(&emulator, &row).await;
            let identifier = if by_arn {
                arn.clone()
            } else {
                row.name.to_string()
            };

            let deleted = emulator
                .ok("DeleteCluster", &json!({ "ClusterName": identifier }))
                .await;
            assert_eq!(
                str_field(&deleted, "ClusterArn"),
                arn,
                "case {:?} by_arn={by_arn}: the delete answers the cluster's own ARN, got \
                 {deleted}",
                row.case
            );

            // The very next request, with no wait of any length.
            let described = emulator
                .ok("DescribeCluster", &json!({ "ClusterName": identifier }))
                .await;
            assert_eq!(
                str_field(&described, "ClusterStatus"),
                "Deleting",
                "case {:?} by_arn={by_arn}: the read after the delete must report the \
                 teardown, got {described}",
                row.case
            );
            assert_eq!(
                group_counts(&described),
                row.expected_groups("Deleting"),
                "case {:?} by_arn={by_arn}: the instances the cluster realised are still \
                 its own while it tears down, got {described}",
                row.case
            );
        }
    }
}

/// RULE: inside that window the cluster is a cluster — it is listed, it holds its nodes
/// and its name, a second delete is the modelled conflict, and a node change is refused
/// for the termination it is in. No read moves the removal the clock owes it.
#[tokio::test]
async fn the_teardown_window_answers_for_the_cluster_it_holds() {
    for row in rows() {
        let emulator = Emulator::new();
        let arn = provisioned(&emulator, &row).await;
        emulator
            .ok("DeleteCluster", &json!({ "ClusterName": row.name }))
            .await;
        // The window this case is about must hold for every call it makes, so the instant
        // the clock owes the removal is put far out rather than raced for.
        owe_removal_at(
            &emulator.engine,
            row.name,
            std::time::SystemTime::now() + FAR_FROM_DUE,
        );

        // Reading it, repeatedly and through every reader, leaves the cluster tearing down:
        // no read decides a transition whose instant has not passed.
        for read in 0..3 {
            let described = emulator
                .ok("DescribeCluster", &json!({ "ClusterName": &arn }))
                .await;
            assert_eq!(
                str_field(&described, "ClusterStatus"),
                "Deleting",
                "case {:?} read {read}: a cluster whose removal is not due stays Deleting, \
                 got {described}",
                row.case
            );
            assert_eq!(
                group_counts(&described),
                row.expected_groups("Deleting"),
                "case {:?} read {read}: the groups must report the same counts, got \
                 {described}",
                row.case
            );
            assert_eq!(
                listed(&emulator).await,
                vec![(row.name.to_string(), "Deleting".to_string())],
                "case {:?} read {read}: a cluster tearing down is still listed",
                row.case
            );
            assert_eq!(
                node_count(&emulator, row.name).await,
                row.declared_instances(),
                "case {:?} read {read}: the cluster still holds its nodes",
                row.case
            );
        }

        // A second delete is refused for the status the record carries, and names it.
        let (status, conflict) = emulator
            .call("DeleteCluster", &json!({ "ClusterName": row.name }))
            .await;
        assert_eq!(
            status, 400,
            "case {:?}: a repeat delete must be refused, got {status} with {conflict}",
            row.case
        );
        assert_eq!(
            error_code(&conflict),
            "ConflictException",
            "case {:?}: expected ConflictException, got {conflict}",
            row.case
        );
        assert!(
            message(&conflict).contains("Deleting"),
            "case {:?}: the conflict must name the status that blocks it, got {:?}",
            row.case,
            message(&conflict)
        );

        // Every node change is refused for the termination the cluster is in — the one
        // refusal that exists only while the cluster is readable in that state.
        let group = row.groups[0].0;
        let changes = [
            (
                "BatchAddClusterNodes",
                json!({
                    "ClusterName": row.name,
                    "NodesToAdd": [{
                        "InstanceGroupName": group,
                        "IncrementTargetCountBy": 1,
                    }],
                }),
            ),
            (
                "BatchDeleteClusterNodes",
                json!({ "ClusterName": row.name, "NodeIds": ["i-0123456789abcdef0"] }),
            ),
        ];
        for (target, body) in changes {
            let (status, refused) = emulator.call(target, &body).await;
            assert_eq!(
                status, 400,
                "case {:?} {target}: a terminating cluster takes no node change, got \
                 {status} with {refused}",
                row.case
            );
            assert_eq!(
                error_code(&refused),
                "ValidationException",
                "case {:?} {target}: expected ValidationException, got {refused}",
                row.case
            );
            assert_eq!(
                message(&refused),
                sm::cluster_rejects_node_change(&arn),
                "case {:?} {target}: termination refusal message, got {refused}",
                row.case
            );
        }

        // And the name is still this cluster's: a create under it is the modelled conflict.
        let (status, in_use) = emulator.call("CreateCluster", &row.create_body()).await;
        assert_eq!(
            status, 400,
            "case {:?}: the name of a terminating cluster is still held, got {status} with \
             {in_use}",
            row.case
        );
        assert_eq!(
            error_code(&in_use),
            "ResourceInUse",
            "case {:?}: expected ResourceInUse, got {in_use}",
            row.case
        );
    }
}

/// RULE: past the instant the clock owes the removal, the cluster is gone — every operation
/// that addresses it answers the modelled `ResourceNotFound` with the sentence this service
/// words that fact in, by either identifier form, and the name is free for a NEW cluster.
#[tokio::test]
async fn a_completed_teardown_leaves_nothing_to_address() {
    for row in rows() {
        let emulator = Emulator::new();
        let arn = provisioned(&emulator, &row).await;
        emulator
            .ok("DeleteCluster", &json!({ "ClusterName": row.name }))
            .await;
        // The teardown the clock owed is made due, rather than waited out.
        complete_teardown(&emulator.engine, row.name);

        for by_arn in [false, true] {
            let identifier = if by_arn {
                arn.clone()
            } else {
                row.name.to_string()
            };
            let group = row.groups[0].0;
            let addressed = [
                ("DescribeCluster", json!({ "ClusterName": identifier })),
                ("DeleteCluster", json!({ "ClusterName": identifier })),
                ("ListClusterNodes", json!({ "ClusterName": identifier })),
                (
                    "BatchAddClusterNodes",
                    json!({
                        "ClusterName": identifier,
                        "NodesToAdd": [{
                            "InstanceGroupName": group,
                            "IncrementTargetCountBy": 1,
                        }],
                    }),
                ),
            ];
            for (target, body) in addressed {
                let (status, refused) = emulator.call(target, &body).await;
                assert_eq!(
                    status, 400,
                    "case {:?} by_arn={by_arn} {target}: a cluster whose teardown completed \
                     must be gone, got {status} with {refused}",
                    row.case
                );
                assert_eq!(
                    error_code(&refused),
                    "ResourceNotFound",
                    "case {:?} by_arn={by_arn} {target}: expected ResourceNotFound, got \
                     {refused}",
                    row.case
                );
                assert_eq!(
                    message(&refused),
                    // The torn-down cluster was the only one this account held, so the
                    // directory an ARN is resolved in now holds none.
                    sm::cluster_not_found(&identifier, false),
                    "case {:?} by_arn={by_arn} {target}: refusal message, got {refused}",
                    row.case
                );
            }
        }

        assert_eq!(
            listed(&emulator).await,
            Vec::<(String, String)>::new(),
            "case {:?}: a cluster whose teardown completed is listed by nothing",
            row.case
        );

        // The name it held is free: a create under it mints a DIFFERENT cluster.
        let recreated = emulator.ok("CreateCluster", &row.create_body()).await;
        assert_ne!(
            str_field(&recreated, "ClusterArn"),
            arn,
            "case {:?}: the freed name must mint a new cluster, got {recreated}",
            row.case
        );
    }
}
