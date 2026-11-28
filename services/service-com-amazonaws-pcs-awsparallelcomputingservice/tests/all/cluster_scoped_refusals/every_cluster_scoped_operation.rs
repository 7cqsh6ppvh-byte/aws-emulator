// SPDX-License-Identifier: CC0-1.0

//! The refusal an unresolvable `clusterIdentifier` earns, pinned over EVERY cluster-scoped
//! child operation against one source of truth.
//!
//! The sibling suites state the rule over the two forms `ClusterIdentifier` admits, but each
//! covers only part of the operations that ask it: the reads, lists, creates and deletes in
//! one file, the two updates in two others. This suite drives all ten in one place and
//! compares what they answer against EACH OTHER, so a refusal that is built differently for
//! one operation — a different resource kind, a resolved id in place of the identifier the
//! request sent, a hard-coded action, or a denial that names no caller — fails here even
//! though the operation it belongs to is refused with the right CLASS.
//!
//! The rule: which refusal an unresolvable `clusterIdentifier` earns, and what that refusal
//! carries, follow the identifier and the operation's own name alone — the generated-id form
//! earns the service's cluster not-found (its fixed sentence, the identifier as supplied in
//! `resourceId`, the kind of identifier in `resourceType`), identical for every operation;
//! the NAME form earns the IAM denial, identical for every operation apart from the
//! `pcs:<Operation>` action it names.
//!
//! Driven over the awsJson1_0 wire through the router the emulator serves from, on the
//! harness [`crate::cluster_lifecycle`] builds.

use serde_json::{json, Value};
use service_com_amazonaws_pcs_awsparallelcomputingservice::service::wire::CLIENT_ERROR_STATUS;

use super::{create_cluster, create_compute_node_group, error_code, not_authorized};
use crate::cluster_lifecycle::{call, emulator};

/// The sentence PCS states a cluster it cannot find with: fixed text throughout, echoing no
/// value the caller sent.
const CLUSTER_NOT_FOUND: &str = "AWS PCS couldn't find the cluster you specified.";

/// What a cluster not-found reports in `resourceType`: the kind of IDENTIFIER that did not
/// resolve, as the service names it.
const CLUSTER_IDENTIFIER_KIND: &str = "Cluster ID";

/// The member a refusal of the CALLER states the IAM sentence in.
const SENTENCE_MEMBER: &str = "Message";

/// EVERY operation whose subject lives inside a cluster, as `(operation, the request naming
/// `cluster`)`: the read, list, create, delete and UPDATE of both kinds of resource a cluster
/// holds — the ten that ask what an unresolvable `clusterIdentifier` earns.
fn every_cluster_scoped_call(cluster: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "GetQueue",
            json!({"clusterIdentifier": cluster, "queueIdentifier": "work"}),
        ),
        ("ListQueues", json!({"clusterIdentifier": cluster})),
        (
            // A queue associates at least one compute node group, so the row names the
            // `nodes` group its sibling row creates; what this call is refused about is the
            // cluster it is scoped to, not the group.
            "CreateQueue",
            json!({
                "clusterIdentifier": cluster,
                "queueName": "work",
                "computeNodeGroupConfigurations": [{"computeNodeGroupId": "nodes"}],
            }),
        ),
        (
            // An update carrying no configuration member asks for no change, which is a
            // valid request: this row is refused about the cluster alone.
            "UpdateQueue",
            json!({"clusterIdentifier": cluster, "queueIdentifier": "work"}),
        ),
        (
            "DeleteQueue",
            json!({"clusterIdentifier": cluster, "queueIdentifier": "work"}),
        ),
        (
            "GetComputeNodeGroup",
            json!({
                "clusterIdentifier": cluster,
                "computeNodeGroupIdentifier": "nodes",
            }),
        ),
        (
            "ListComputeNodeGroups",
            json!({"clusterIdentifier": cluster}),
        ),
        (
            "CreateComputeNodeGroup",
            create_compute_node_group(cluster, "nodes"),
        ),
        (
            "UpdateComputeNodeGroup",
            json!({
                "clusterIdentifier": cluster,
                "computeNodeGroupIdentifier": "nodes",
            }),
        ),
        (
            "DeleteComputeNodeGroup",
            json!({
                "clusterIdentifier": cluster,
                "computeNodeGroupIdentifier": "nodes",
            }),
        ),
    ]
}

/// `refused` without the member that carries the IAM sentence, so what every operation
/// states the SAME way can be compared whole.
fn without_the_sentence(refused: &Value) -> Value {
    let mut stripped = refused.clone();
    if let Some(object) = stripped.as_object_mut() {
        object.remove(SENTENCE_MEMBER);
    }
    stripped
}

/// RULE: the generated-id form of a `clusterIdentifier` that resolves to nothing earns the
/// service's cluster not-found, and every cluster-scoped operation answers the SAME payload
/// for the same identifier — the fixed cluster sentence, the identifier exactly as supplied,
/// and the kind of identifier that did not resolve.
#[tokio::test]
async fn every_cluster_scoped_operation_reports_one_not_found_for_an_absent_cluster_id() {
    let router = emulator();

    // Rows span the widths and the character class the generated-id alternative admits
    // (`smithy_query(query="shape",shape="ClusterIdentifier")`:
    // `^(pcs_[a-zA-Z0-9]+|[A-Za-z][A-Za-z0-9-]{2,40})$`), none of which names a cluster here.
    let minted_width = format!("pcs_{}", "0123456789abcdef");
    let wider_than_minted = format!("pcs_{}", "4".repeat(24));
    let rows: [(&str, &str); 4] = [
        ("one character past the prefix", "pcs_7"),
        ("the width this service mints", minted_width.as_str()),
        ("letters and digits mixed", "pcs_aB3zZ9"),
        ("wider than minted", wider_than_minted.as_str()),
    ];

    for (shape, identifier) in rows {
        // What the FIRST operation answered: every other operation is compared to it, so a
        // copy that fills the refusal differently cannot hide behind the right class.
        let mut one_source_of_truth: Option<(&str, Value)> = None;

        for (operation, request) in every_cluster_scoped_call(identifier) {
            let case = format!("{operation} naming {shape} ({identifier})");
            let (status, refused) = call(&router, operation, &request).await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                (CLIENT_ERROR_STATUS, "ResourceNotFoundException"),
                "case {case}: expected the cluster not-found, got {status} with {refused}"
            );
            assert_eq!(
                (
                    refused["message"].as_str(),
                    refused["resourceId"].as_str(),
                    refused["resourceType"].as_str()
                ),
                (
                    Some(CLUSTER_NOT_FOUND),
                    Some(identifier),
                    Some(CLUSTER_IDENTIFIER_KIND)
                ),
                "case {case}: expected the fixed cluster sentence with the identifier as \
                 supplied and its kind, got {refused}"
            );
            assert!(
                refused.get(SENTENCE_MEMBER).is_none(),
                "case {case}: a not-found carries no IAM sentence, got {refused}"
            );
            match &one_source_of_truth {
                None => one_source_of_truth = Some((operation, refused)),
                Some((first, expected)) => assert_eq!(
                    &refused, expected,
                    "case {case}: expected the same not-found {first} answered ({expected}), \
                     got {refused}"
                ),
            }
        }
    }
}

/// RULE: the NAME form of a `clusterIdentifier` that resolves to nothing earns the IAM
/// denial, and every cluster-scoped operation answers the same refusal — the caller, the
/// identifier as supplied and nothing of a not-found — differing only in the
/// `pcs:<Operation>` action it names, which is the operation's own.
#[tokio::test]
async fn every_cluster_scoped_operation_states_one_denial_for_an_absent_cluster_name() {
    let router = emulator();

    // Rows span the NAME alternative of the pattern at each end of the lengths it allows,
    // in both cases and hyphenated: the shortest name it admits, a hyphenated one, a
    // mixed-case one, and the longest (41 characters: a leading letter and 40 more).
    let longest = format!("c{}", "x".repeat(40));
    let rows: [(&str, &str); 4] = [
        ("the shortest name the pattern admits", "abc"),
        ("a hyphenated name", "no-such-cluster"),
        ("a mixed-case name", "AnotherMissingOne"),
        ("the longest name the pattern admits", longest.as_str()),
    ];

    for (shape, identifier) in rows {
        // Every operation's refusal, apart from the sentence naming its own action, is the
        // same payload: the first answer is what the rest are held to.
        let mut one_source_of_truth: Option<(&str, Value)> = None;

        for (operation, request) in every_cluster_scoped_call(identifier) {
            let case = format!("{operation} naming {shape} ({identifier})");
            let (status, refused) = call(&router, operation, &request).await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                (CLIENT_ERROR_STATUS, "AccessDeniedException"),
                "case {case}: expected the permissions failure, got {status} with {refused}"
            );
            assert_eq!(
                refused[SENTENCE_MEMBER].as_str(),
                Some(not_authorized(operation, identifier).as_str()),
                "case {case}: expected the IAM sentence naming this caller, pcs:{operation} \
                 and the identifier as supplied, got {refused}"
            );
            // Nothing of a not-found travels with it: the refusal does not claim the
            // resource was looked for, and discloses nothing about whether it exists.
            for member in ["message", "resourceId", "resourceType", "resourceArn"] {
                assert!(
                    refused.get(member).is_none(),
                    "case {case}: a refusal of the caller must carry no {member}, got {refused}"
                );
            }
            let shared = without_the_sentence(&refused);
            match &one_source_of_truth {
                None => one_source_of_truth = Some((operation, shared)),
                Some((first, expected)) => assert_eq!(
                    &shared, expected,
                    "case {case}: expected the same denial {first} answered apart from the \
                     action ({expected}), got {shared}"
                ),
            }
        }
    }
}

/// RULE: the refusal is about the identifier the request named, not about the operation or
/// the caller — so a cluster-scoped call that NAMES a cluster this account holds is served by
/// every one of the ten, and the refusals above left nothing behind.
#[tokio::test]
async fn a_cluster_scoped_operation_is_served_once_its_cluster_resolves() {
    let router = emulator();

    // The refusals of both forms, over every operation, come first: whatever they answer,
    // none of them may have stored anything or changed what the caller may do next.
    for identifier in ["pcs_0123456789abcdef", "no-such-cluster"] {
        for (operation, request) in every_cluster_scoped_call(identifier) {
            let (status, refused) = call(&router, operation, &request).await;
            assert_eq!(
                status, CLIENT_ERROR_STATUS,
                "case {operation} naming {identifier}: expected the client-error status, got \
                 {status} with {refused}"
            );
        }
    }

    let (status, created) = call(&router, "CreateCluster", &create_cluster("held-cluster")).await;
    assert_eq!(status, 200, "setup: CreateCluster: got {status} with {created}");
    let cluster_id = created["cluster"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // The cluster holds neither child the refused calls named: nothing was persisted under
    // an identifier that resolved to no cluster.
    for (operation, member) in [
        ("ListQueues", "queues"),
        ("ListComputeNodeGroups", "computeNodeGroups"),
    ] {
        let (status, listed) = call(
            &router,
            operation,
            &json!({"clusterIdentifier": &cluster_id}),
        )
        .await;
        assert_eq!(
            (status, listed[member].as_array().map(Vec::len)),
            (200, Some(0)),
            "case {operation} on the cluster created after the refusals: expected no child \
             persisted, got {status} with {listed}"
        );
    }

    // And the create of each child kind, scoped to a cluster that DOES resolve, is served:
    // the shared refusal is reached only when the identifier resolves to nothing.
    for (operation, request, member) in [
        (
            "CreateComputeNodeGroup",
            create_compute_node_group(&cluster_id, "nodes"),
            "computeNodeGroup",
        ),
        (
            "CreateQueue",
            json!({
                "clusterIdentifier": &cluster_id,
                "queueName": "work",
                "computeNodeGroupConfigurations": [{"computeNodeGroupId": "nodes"}],
            }),
            "queue",
        ),
    ] {
        let (status, answered) = call(&router, operation, &request).await;
        assert_eq!(
            (status, answered[member]["clusterId"].as_str()),
            (200, Some(cluster_id.as_str())),
            "case {operation} on the cluster it resolves to: expected the child created in \
             it, got {status} with {answered}"
        );
    }
}
