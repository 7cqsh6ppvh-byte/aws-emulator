// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for WHICH refusal an ARN-addressed HyperPod cluster lookup answers:
//! the one the directory that resolved the ARN states.
//!
//! RULE: a request that addresses a HyperPod cluster by ARN is resolved in the account's
//! cluster directory, and the refusal of an ARN that resolves to no cluster is worded by what
//! the directory did. A directory holding clusters of the account resolves the ARN to none of
//! them, and the refusal is the condition's fixed sentence alone, `Specified cluster not
//! found`; a directory holding no cluster of the account at all resolves nothing, and states
//! that as its own class in front of that same condition, `ClusterNotExistsException:
//! Specified cluster not found`. Either way the code is the modelled `ResourceNotFound` (HTTP
//! 400, the only error these operations model: smithy_query query="operation"
//! operation="DescribeCluster,AttachClusterNodeVolume"), nothing of the request is echoed into
//! the sentence, and the class frames NO other sentence of this plane: the NAME form names the
//! identifier the request carried, a node reference that resolves to no node states the node
//! lookup's own sentence, and a cluster that is only a request PARAMETER is refused the
//! condition alone.
//!
//! Why it matters on the wire: SageMaker reuses the one code `ResourceNotFound` for every
//! missing subject, so a client tells "no such cluster" from "no such node" by the MESSAGE. A
//! client that equality- or prefix-matches the service's sentence to decide whether to retry
//! against another cluster or to re-enumerate a cluster's nodes matches neither when the
//! wording differs, and falls through to generic error handling; the same sentence reaches
//! user-facing error text and logs.
//!
//! The rows span what the rule generalises over: whether the account's directory holds a
//! cluster, the operation resolving the reference, the identifier's FORM, and — within the ARN
//! form — the partition, the Region, the account and the shape of the 12-character cluster id,
//! none of which the wording may vary with.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`, `awsJson1_1`)
//! on the harness the `inference_deployment_lifecycle` suite stands up, and the held cluster
//! comes from the node suites' own fixture, which polls for the CONDITION the clock owes
//! rather than waiting a span out.

use serde_json::{json, Value};

use crate::hyperpod_cluster_node_replacement::in_service_cluster;
use crate::inference_deployment_lifecycle::{error_code, message, str_field, Emulator, ACCOUNT};

/// The region every call below signs for.
const REGION: &str = "us-east-1";

/// The name of the cluster the account holds in the second half of each case, so the same
/// rows are answered once against an empty directory and once against a populated one.
const HELD: &str = "hyperpod-directory";

/// The condition's fixed sentence, which the account holding a cluster makes the WHOLE
/// message. Spelled out here rather than read off the crate under test, so the rows assert
/// the wording AWS uses.
const CONDITION: &str = "Specified cluster not found";

/// The sentence a directory holding no cluster of the account states instead: its own class,
/// a colon and a space, then the same condition.
const DIRECTORY_CLASS_CONDITION: &str = "ClusterNotExistsException: Specified cluster not found";

/// The sentence the NODE lookup states, which neither cluster sentence may be confused with
/// and which the directory's class never frames.
const NODE_NOT_FOUND: &str = "Specified cluster node not found";

/// A well-formed `VolumeId` (pattern `^vol-[a-f0-9]{8}(?:[a-f0-9]{9})?$`).
const VOLUME: &str = "vol-0123456789abcdef0";

/// A well-formed `NodeId` (pattern `^i-[a-f0-9]{8}(?:[a-f0-9]{9})?$`).
const NODE: &str = "i-0123456789abcdef0";

/// Every implemented operation that resolves a HyperPod cluster IDENTIFIER, with the body each
/// takes for `identifier`: the three whose subject is the cluster itself, the four node-batch
/// operations (each carrying the smallest well-formed work item it models, so the cluster is
/// the only thing the request can miss on) and the node-volume attachment, whose required
/// `ClusterArn` admits the ARN form alone.
///
/// `DeleteCluster` is left out so a row cannot release the cluster the account holds; the
/// `cluster_lookup_refusal_sentence` suite covers it on the same lookup.
fn cluster_operations(identifier: &str) -> Vec<(&'static str, Value)> {
    let mut operations: Vec<(&'static str, Value)> = vec![
        ("DescribeCluster", json!({ "ClusterName": identifier })),
        ("ListClusterNodes", json!({ "ClusterName": identifier })),
        (
            "BatchAddClusterNodes",
            json!({
                "ClusterName": identifier,
                "NodesToAdd": [{ "InstanceGroupName": "workers", "IncrementTargetCountBy": 1 }],
            }),
        ),
        (
            "BatchDeleteClusterNodes",
            json!({ "ClusterName": identifier, "NodeIds": ["i-0abcdef1"] }),
        ),
        (
            "BatchRebootClusterNodes",
            json!({ "ClusterName": identifier, "NodeIds": ["i-0abcdef1"] }),
        ),
        (
            "BatchReplaceClusterNodes",
            json!({ "ClusterName": identifier, "NodeIds": ["i-0abcdef1"] }),
        ),
    ];
    if identifier.starts_with("arn:") {
        operations.push((
            "AttachClusterNodeVolume",
            json!({
                "ClusterArn": identifier,
                "NodeId": NODE,
                "VolumeId": VOLUME,
            }),
        ));
    }
    operations
}

/// Well-formed `ClusterArn`s (pattern
/// `^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:cluster/[a-z0-9]{12}$`, smithy_query
/// query="operation" operation="AttachClusterNodeVolume") that name no cluster, differing
/// along every part the pattern leaves free: the partition, the Region, the account and the
/// 12-character cluster id.
fn absent_cluster_arns() -> Vec<(&'static str, String)> {
    vec![
        (
            "an id nothing holds",
            format!("arn:aws:sagemaker:{REGION}:{ACCOUNT}:cluster/0a1b2c3d4e5f"),
        ),
        (
            "an all-digit id",
            format!("arn:aws:sagemaker:{REGION}:{ACCOUNT}:cluster/000000000000"),
        ),
        (
            "an ARN of another Region",
            format!("arn:aws:sagemaker:eu-west-1:{ACCOUNT}:cluster/abcdef012345"),
        ),
        (
            "an ARN of another account",
            format!("arn:aws:sagemaker:{REGION}:210987654321:cluster/9f8e7d6c5b4a"),
        ),
        (
            "an ARN of another partition",
            format!("arn:aws-us-gov:sagemaker:us-gov-west-1:{ACCOUNT}:cluster/beefbeefbeef"),
        ),
    ]
}

/// Assert `operation` refused `body` with the modelled not-found carrying exactly `expected`.
async fn assert_refused(
    emulator: &Emulator,
    case: &str,
    operation: &str,
    body: &Value,
    expected: &str,
) {
    let (status, refused) = emulator.call(operation, body).await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "ResourceNotFound"),
        "case {case}/{operation}: expected 400 ResourceNotFound, got {status} with {refused}"
    );
    let reported = message(&refused);
    assert_eq!(
        reported, expected,
        "case {case}/{operation}: expected {expected:?}, got {reported:?}"
    );
}

/// THE RULE: the same ARN, resolved by the same operations, is answered the directory's class
/// in front of the condition while the account holds no cluster and the condition alone once
/// it holds one — whatever partition, Region, account or cluster id the ARN carries.
#[tokio::test]
async fn an_arn_is_refused_as_the_directory_that_resolved_it_states_it() {
    let emulator = Emulator::new();

    // Phase one: the account's directory holds nothing, so there is no cluster for any of
    // these ARNs to be resolved against.
    for (case, identifier) in absent_cluster_arns() {
        let case = format!("{case}, an empty directory");
        for (operation, body) in cluster_operations(&identifier) {
            assert_refused(
                &emulator,
                &case,
                operation,
                &body,
                DIRECTORY_CLASS_CONDITION,
            )
            .await;
        }
    }

    // Phase two: the account now holds a cluster, so the very same ARNs resolve to none of
    // the clusters the directory holds.
    let (held_arn, nodes) = in_service_cluster(&emulator, HELD, &[("workers", "ml.m5.large", 1)]).await;
    for (case, identifier) in absent_cluster_arns() {
        let case = format!("{case}, a populated directory");
        for (operation, body) in cluster_operations(&identifier) {
            assert_refused(&emulator, &case, operation, &body, CONDITION).await;
        }
    }

    // Neither phase's refusals are the lookup refusing everything: the cluster the account
    // holds is still served by either form of its identifier, and nothing above released it.
    for identifier in [HELD.to_string(), held_arn.clone()] {
        let described = emulator
            .ok("DescribeCluster", &json!({ "ClusterName": identifier }))
            .await;
        assert_eq!(
            str_field(&described, "ClusterArn"),
            held_arn,
            "case the held cluster by {identifier:?}: it must be served, got {described}"
        );
    }

    // And the node half of the one request that carries both keeps the node lookup's own
    // sentence, unframed, now that its cluster resolves: the two conditions of one request
    // stay tellable apart by the message.
    let node = nodes
        .first()
        .expect("the fixture's cluster holds one node")
        .clone();
    assert_refused(
        &emulator,
        "the node half of a resolved cluster",
        "AttachClusterNodeVolume",
        &json!({ "ClusterArn": &held_arn, "NodeId": NODE, "VolumeId": VOLUME }),
        NODE_NOT_FOUND,
    )
    .await;
    let described = emulator
        .ok(
            "DescribeClusterNode",
            &json!({ "ClusterName": HELD, "NodeId": &node.instance_id }),
        )
        .await;
    assert_eq!(
        str_field(&described["NodeDetails"], "InstanceId"),
        node.instance_id,
        "case the held node: the reader answers the node the cluster owns, got {described}"
    );
}

/// THE RULE's limit: an empty directory frames the ARN form's condition and NOTHING else —
/// not the name form, which names the identifier the request carried; not a node reference
/// that resolves to no node, which states the node lookup's sentence; and not a cluster that
/// is merely a request PARAMETER, which is refused the condition alone under the
/// request-validation code its own operation models.
#[tokio::test]
async fn an_empty_directory_frames_no_other_sentence_of_the_cluster_plane() {
    let emulator = Emulator::new();
    let absent_arn = format!("arn:aws:sagemaker:{REGION}:{ACCOUNT}:cluster/0a1b2c3d4e5f");

    // The NAME form, over the same operations: `ClusterName` is
    // `^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$` (smithy_query query="operation"
    // operation="DescribeCluster"), so the shortest name, the longest one, a digit-leading
    // one and a mixed-case one stand for its shape.
    let longest = format!("c{}", "a".repeat(62));
    let names: Vec<(&str, String)> = vec![
        ("the shortest name", "c".to_string()),
        ("the longest name", longest),
        ("a digit-leading name", "9thcluster".to_string()),
        ("a mixed-case name", "Absent-Cluster-9".to_string()),
    ];
    for (case, identifier) in names {
        let expected = format!("Cluster with name {identifier} not found");
        for (operation, body) in cluster_operations(&identifier) {
            assert_refused(&emulator, case, operation, &body, &expected).await;
        }
    }

    // A node REFERENCE whose cluster half is an ARN nothing resolves: the node reader
    // resolves the whole reference, so what it could not find is a node, under the node
    // lookup's own sentence — whichever half was wrong and however empty the directory is.
    for (case, body) in [
        (
            "the reader, a cluster ARN nothing resolves",
            json!({ "ClusterName": &absent_arn, "NodeId": NODE }),
        ),
        (
            "the reader, a cluster name nothing resolves",
            json!({ "ClusterName": "no-such-cluster", "NodeId": NODE }),
        ),
        (
            "the reader, a logical id of a cluster nothing resolves",
            json!({ "ClusterName": &absent_arn, "NodeLogicalId": "no-such-node" }),
        ),
    ] {
        assert_refused(&emulator, case, "DescribeClusterNode", &body, NODE_NOT_FOUND).await;
    }

    // The cluster as a request PARAMETER of an operation whose subject hangs off it: the
    // scheduling policy's create models no not-found of its own, so an unresolvable cluster
    // fails its documented precondition — the condition's sentence alone, under
    // `ValidationException`, with no class framing it either.
    let (status, refused) = emulator
        .call(
            "CreateClusterSchedulerConfig",
            &json!({ "Name": "orphan", "ClusterArn": &absent_arn, "SchedulerConfig": {} }),
        )
        .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "ValidationException"),
        "case the cluster as a parameter: expected 400 ValidationException, got {status} with \
         {refused}"
    );
    let reported = message(&refused);
    assert_eq!(
        reported, CONDITION,
        "case the cluster as a parameter: expected {CONDITION:?}, got {reported:?}"
    );
}
